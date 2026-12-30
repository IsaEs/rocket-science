//! Read-only literal text search inside one verified worktree.
//!
//! Safety model: the inventory is the same single `git ls-files` result the
//! Explorer uses (already `safe_path`-filtered, minus tracked-but-gitignored
//! files), every file is opened through the capability `Dir` (no symlink or
//! hardlink following, regular files only), nothing is written, no index or
//! cache exists, and no content is logged. Every hit is re-read and its
//! revision re-checked, and the worktree identity (directory, HEAD, branch)
//! is checked once more before anything is returned. The whole path is bounded
//! by one time budget and by byte budgets for scanning and for re-reading.
use super::{
    Bytes, MAX_FILES, MAX_TEXT, Tree, Verified, files, git, parent, regular, revision, same_id,
};
use anyhow::{Result, ensure};
use cap_std::{ambient_authority, fs::Dir};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    io::Read,
    sync::{Condvar, LazyLock, Mutex},
    time::{Duration, Instant},
};

pub const MAX_QUERY: usize = 256;
pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 200;
/// Deliberately narrow: only source languages the pilot targets.
const ALLOWED_EXTENSIONS: [&str; 4] = ["java", "rs", "ts", "tsx"];
const MAX_LINE_CHARS: usize = 200;
const HIDDEN: &str = "[satır gizlendi: secret benzeri içerik]";
/// Room kept for the fixed fields around `matches` when capping output size.
const ENVELOPE: usize = 2048;

#[derive(Clone)]
pub(super) struct Limits {
    pub(super) max_files: usize,
    /// Bytes read while scanning.
    pub(super) max_bytes: u64,
    /// Bytes read again while revalidating hits.
    pub(super) max_revalidate_bytes: u64,
    /// Serialized size of the whole response.
    pub(super) max_output: usize,
    pub(super) max_per_file: usize,
    /// One budget for inventory + scan + revalidation. The scan stops at 3/4
    /// of it so revalidation always has time left.
    pub(super) budget: Duration,
    /// Bounded read-ahead workers for the scan (opening and reading files only).
    /// 1 keeps the sequential reads and is the default; 2 and above overlap file
    /// reads while the same single consumer applies every rule in inventory order.
    pub(super) read_workers: usize,
    /// Test seam: runs after the scan and before hits are revalidated.
    #[cfg(test)]
    pub(super) before_revalidate: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Test seam: runs before the final identity check.
    #[cfg(test)]
    pub(super) before_final: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Test seam: runs on a read-ahead worker after each file it read.
    #[cfg(test)]
    pub(super) ahead_read: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}
/// Production wall-clock budget for one search: two seconds.
#[cfg(not(test))]
const DEFAULT_BUDGET: Duration = Duration::from_secs(2);
/// Unit tests establish semantics, not latency. Under a loaded machine (parallel
/// test threads, other builds) two seconds is routinely exhausted and a search
/// correctly reports `time`/empty, which made those tests flaky. Tests that prove the
/// time rules set an explicit budget (zero, a few milliseconds), so they are unaffected.
#[cfg(test)]
const DEFAULT_BUDGET: Duration = Duration::from_secs(120);
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_files: MAX_FILES,
            max_bytes: 48 * 1024 * 1024,
            max_revalidate_bytes: 16 * 1024 * 1024,
            max_output: 128 * 1024,
            max_per_file: 20,
            budget: DEFAULT_BUDGET,
            read_workers: 1,
            #[cfg(test)]
            before_revalidate: None,
            #[cfg(test)]
            before_final: None,
            #[cfg(test)]
            ahead_read: None,
        }
    }
}

/// Lines that look like they carry a credential are never returned. This is
/// best-effort redaction, not a guarantee that source code is secret-free.
static SENSITIVE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)(pass(?:word|wd|phrase)?|secret|token|api[_-]?key|authorization|bearer|credential|private[_-]?key|access[_-]?key)",
    )
    .expect("static regex")
});
const ASSIGNMENT_MARKS: [char; 6] = [':', '=', '(', '"', '\'', '`'];
const CONTINUATION: [char; 6] = ['=', ':', '+', '\\', '(', ','];

fn sensitive_line(line: &str) -> bool {
    line.contains("PRIVATE KEY") || (SENSITIVE.is_match(line) && line.contains(ASSIGNMENT_MARKS))
}

fn allowed(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ALLOWED_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn validate(query: &str, limit: Option<usize>) -> Result<usize> {
    // Messages never echo the query: it may contain a secret.
    ensure!(!query.is_empty(), "Arama metni boş");
    ensure!(
        query.len() <= MAX_QUERY,
        "Arama metni en çok {MAX_QUERY} bayt olabilir"
    );
    ensure!(
        !query.chars().any(char::is_control),
        "Arama metni tek satır ve kontrol karakterisiz olmalı"
    );
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    ensure!(
        (1..=MAX_LIMIT).contains(&limit),
        "Sonuç limiti 1 ile {MAX_LIMIT} arasında olmalı"
    );
    Ok(limit)
}

pub(super) enum Loaded {
    File(Box<Bytes>),
    NotRegular,
    TooLarge,
    Changed,
    /// The file needs more bytes than the remaining budget allows.
    OverBudget,
}
/// Same capability checks as `read_existing`, but keeps the reason apart so
/// the response can say exactly what was skipped. Never reads more than
/// `budget + 1` bytes; returns the bytes really read (also when it fails),
/// so callers can charge them against their budget.
pub(super) fn load(dir: &Dir, name: &str, budget: u64) -> (Loaded, u64) {
    let Ok((mut file, meta)) = regular(dir, name) else {
        return (Loaded::NotRegular, 0);
    };
    if meta.len() > MAX_TEXT as u64 {
        return (Loaded::TooLarge, 0);
    }
    if meta.len() > budget {
        return (Loaded::OverBudget, 0);
    }
    let mut bytes = Vec::new();
    let cap = (MAX_TEXT as u64 + 1).min(budget.saturating_add(1));
    let read = (&mut file).take(cap).read_to_end(&mut bytes);
    let used = bytes.len() as u64;
    if read.is_err() {
        return (Loaded::NotRegular, used);
    }
    if used > budget {
        return (Loaded::OverBudget, used);
    }
    let Ok(after) = file.metadata() else {
        return (Loaded::NotRegular, used);
    };
    if !same_id(&meta, &after)
        || meta.len() != after.len()
        || meta.modified().ok() != after.modified().ok()
    {
        return (Loaded::Changed, used);
    }
    if bytes.len() > MAX_TEXT {
        return (Loaded::TooLarge, used);
    }
    (Loaded::File(Box::new(Bytes { bytes, meta })), used)
}

#[derive(Default)]
pub(super) struct Skipped {
    pub(super) not_allowlisted: usize,
    pub(super) ignored_tracked: usize,
    pub(super) not_regular: usize,
    pub(super) too_large: usize,
    pub(super) binary: usize,
    pub(super) non_utf8: usize,
    pub(super) changed_during_read: usize,
    /// Symbol search only: files tree-sitter could not parse cleanly.
    pub(super) parse_error: usize,
    /// Symbol search: declarations or files that could not be resolved
    /// (unnameable, over-long scope, too complex); counted, never dropped.
    pub(super) unresolved: usize,
}

pub(super) struct Hit {
    pub(super) path: String,
    pub(super) revision: String,
    pub(super) json: Value,
}

pub(super) struct Scan {
    pub(super) tree: Tree,
    pub(super) hits: Vec<Hit>,
    pub(super) partial: Vec<&'static str>,
    pub(super) stale: (usize, usize),
    pub(super) unverified: (usize, usize),
    pub(super) skipped: Skipped,
    pub(super) scanned: (usize, u64),
    pub(super) revalidated: (usize, u64),
    pub(super) inventory_truncated: bool,
    /// Extra top-level response fields (symbol search only).
    pub(super) extra: serde_json::Map<String, Value>,
    /// Symbol search: `parse_error` is part of `skipped` and `complete`.
    pub(super) symbols: bool,
}
pub(super) struct Fetched {
    /// False when the parent directory could not be opened without following links.
    pub(super) parent_ok: bool,
    pub(super) loaded: Loaded,
    pub(super) used: u64,
}

pub(super) enum Take {
    Got(Fetched),
    /// The scan deadline or a cancel arrived first: nothing may be trusted as read.
    Halt,
    /// The slot does not belong to this path: the caller reads it itself.
    Mismatch,
}

struct AheadState {
    next: usize,
    consumed: usize,
    stop: bool,
    done: HashMap<usize, Fetched>,
}

/// Read-ahead for the scan: workers open and read the eligible files in inventory
/// order, at most `window` files ahead of the single consumer, which still applies
/// every budget, skip, match and limit rule one file at a time in the same order.
/// Memory is bounded by `window` files of at most `MAX_TEXT` bytes each. Every file is
/// opened through the same `parent` + `load` capability path as the sequential scan.
pub(super) struct ReadAhead {
    paths: Vec<String>,
    window: usize,
    state: Mutex<AheadState>,
    wake: Condvar,
    #[cfg(test)]
    on_read: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

impl ReadAhead {
    pub(super) fn new(paths: Vec<String>, workers: usize) -> Self {
        Self {
            paths,
            window: workers.max(1) * 2,
            state: Mutex::new(AheadState {
                next: 0,
                consumed: 0,
                stop: false,
                done: HashMap::new(),
            }),
            wake: Condvar::new(),
            #[cfg(test)]
            on_read: None,
        }
    }

    /// Test seam: observe every file a worker has read.
    #[cfg(test)]
    pub(super) fn with_read_hook(
        mut self,
        hook: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        self.on_read = hook;
        self
    }

    pub(super) fn work(&self, dir: &Dir, max_bytes: u64) {
        loop {
            let index = {
                let mut state = self.state.lock().unwrap();
                while !state.stop
                    && state.next < self.paths.len()
                    && state.next - state.consumed >= self.window
                {
                    state = self.wake.wait(state).unwrap();
                }
                if state.stop || state.next >= self.paths.len() {
                    return;
                }
                state.next += 1;
                state.next - 1
            };
            let fetched = match parent(dir, &self.paths[index]) {
                Ok((directory, name)) => {
                    let (loaded, used) = load(&directory, &name, max_bytes);
                    Fetched {
                        parent_ok: true,
                        loaded,
                        used,
                    }
                }
                Err(_) => Fetched {
                    parent_ok: false,
                    loaded: Loaded::NotRegular,
                    used: 0,
                },
            };
            #[cfg(test)]
            if let Some(hook) = &self.on_read {
                hook();
            }
            let mut state = self.state.lock().unwrap();
            if state.stop {
                return;
            }
            state.done.insert(index, fetched);
            self.wake.notify_all();
        }
    }

    pub(super) fn take(
        &self,
        index: usize,
        path: &str,
        deadline: Instant,
        halted: &dyn Fn() -> bool,
    ) -> Take {
        if self.paths.get(index).map(String::as_str) != Some(path) {
            return Take::Mismatch;
        }
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some(fetched) = state.done.remove(&index) {
                state.consumed = index + 1;
                self.wake.notify_all();
                return Take::Got(fetched);
            }
            if halted() || Instant::now() >= deadline {
                return Take::Halt;
            }
            state = self
                .wake
                .wait_timeout(state, Duration::from_millis(2))
                .unwrap()
                .0;
        }
    }

    pub(super) fn stop(&self) {
        // Poison-tolerant: this also runs while unwinding, and the workers must still be released.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .stop = true;
        self.wake.notify_all();
    }
}

/// Releases the read-ahead workers on every exit from the scan scope, including a panic of the
/// consumer; `thread::scope` would otherwise wait forever for workers parked on the window.
pub(super) struct StopOnDrop<'a>(pub(super) &'a ReadAhead);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Apply the sequential byte-budget rule to a file that was read with the whole budget.
pub(super) fn charge(fetched: Fetched, remaining: u64) -> (Loaded, u64) {
    match fetched.loaded {
        Loaded::File(file) if file.bytes.len() as u64 > remaining => (Loaded::OverBudget, 0),
        loaded => (loaded, fetched.used),
    }
}

pub(super) fn note(list: &mut Vec<&'static str>, reason: &'static str) {
    if !list.contains(&reason) {
        list.push(reason)
    }
}

fn window(line: &str, col: usize) -> String {
    let total = line.chars().count();
    if total <= MAX_LINE_CHARS {
        return line.to_owned();
    }
    let start = (col - 1).saturating_sub(80).min(total - MAX_LINE_CHARS);
    let body: String = line.chars().skip(start).take(MAX_LINE_CHARS).collect();
    let head = if start > 0 { "…" } else { "" };
    let tail = if start + MAX_LINE_CHARS < total {
        "…"
    } else {
        ""
    };
    format!("{head}{body}{tail}")
}

pub(super) struct Inventory {
    pub(super) files: Vec<String>,
    /// Tracked files that `.gitignore` also matches: Git's ignore rules win.
    pub(super) ignored: BTreeSet<String>,
    /// Paths with uncommitted changes; `None` when not requested or unknown.
    pub(super) dirty: Option<BTreeSet<String>>,
}

/// Inventory: one `ls-files` for the Explorer listing, one for tracked files
/// that `.gitignore` also matches (policy-neutral: Git's own ignore rules win)
/// and, when asked, one `status` so hits can say whether their file is dirty.
async fn inventory(tree: &Verified, with_status: bool) -> Result<Inventory> {
    let ignored = async {
        let out = git(
            &tree.tree.path,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--ignored",
                "--exclude-standard",
            ],
            super::MAX_LIST,
        )
        .await?;
        Ok::<_, anyhow::Error>(
            out.split(|b| *b == 0)
                .filter_map(|b| std::str::from_utf8(b).ok())
                .map(str::to_owned)
                .collect::<BTreeSet<_>>(),
        )
    };
    let status = async {
        Ok::<_, anyhow::Error>(if with_status {
            // A failed status is "unknown", never "clean".
            super::changes(tree)
                .await
                .ok()
                .map(|list| list.into_iter().map(|c| c.path).collect::<BTreeSet<_>>())
        } else {
            None
        })
    };
    let (files, ignored, dirty) = tokio::try_join!(files(tree, None), ignored, status)?;
    Ok(Inventory {
        files,
        ignored,
        dirty,
    })
}

/// `Some(true)` when directory identity, HEAD and branch are exactly what
/// `verify` saw; `None` when it could not be checked in time.
pub(super) async fn still_current(tree: &Verified, within: Duration) -> Option<bool> {
    let check = async {
        let now = Dir::open_ambient_dir(&tree.tree.path, ambient_authority()).ok()?;
        if !same_id(&now.dir_metadata().ok()?, &tree.dir.dir_metadata().ok()?) {
            return Some(false);
        }
        let head = git(&tree.tree.path, &["rev-parse", "HEAD"], 256).await.ok();
        let branch = git(&tree.tree.path, &["symbolic-ref", "-q", "HEAD"], 1024)
            .await
            .ok();
        Some(matches!((head, branch), (Some(h), Some(b))
                if String::from_utf8_lossy(&h).trim() == tree.tree.head
                    && String::from_utf8_lossy(&b).trim()
                        == format!("refs/heads/{}", tree.tree.branch)))
    };
    tokio::time::timeout(within, check).await.ok().flatten()
}

pub(super) type Scanner =
    Box<dyn FnOnce(Tree, Dir, Inventory, &Limits, Instant) -> Result<Scan> + Send>;

pub(super) async fn search_text(
    tree: &Verified,
    query: String,
    limit: Option<usize>,
    limits: Limits,
) -> Result<Value> {
    let limit = validate(&query, limit)?;
    run(
        tree,
        limit,
        limits,
        false,
        serde_json::Map::new(),
        Box::new(move |info, dir, inv, limits, started| {
            scan(
                info,
                dir,
                inv.files,
                inv.ignored,
                &query,
                limit,
                limits,
                started,
            )
        }),
    )
    .await
}

/// Shared pipeline of every read-only worktree search: bounded inventory,
/// blocking scan, final identity check, whole-response size cap.
pub(super) async fn run(
    tree: &Verified,
    limit: usize,
    limits: Limits,
    symbols: bool,
    // Response fields for the case that the inventory itself ran out of time:
    // the schema stays the same, unknown values are explicit `null`s.
    fallback: serde_json::Map<String, Value>,
    scanner: Scanner,
) -> Result<Value> {
    let started = Instant::now();
    let Ok(listed) = tokio::time::timeout(limits.budget, inventory(tree, symbols)).await else {
        // Inventory (Git) did not finish inside the budget: nothing was searched.
        return fit(
            render(
                Scan {
                    tree: tree.tree.clone(),
                    hits: Vec::new(),
                    partial: vec!["time"],
                    stale: (0, 0),
                    unverified: (0, 0),
                    skipped: Skipped::default(),
                    scanned: (0, 0),
                    revalidated: (0, 0),
                    inventory_truncated: false,
                    extra: fallback,
                    symbols,
                },
                limit,
            ),
            limits.max_output,
        );
    };
    let listed = listed?;
    let dir = tree.dir.try_clone()?;
    let info = tree.tree.clone();
    let scan_limits = limits.clone();
    let mut scan =
        tokio::task::spawn_blocking(move || scanner(info, dir, listed, &scan_limits, started))
            .await??;
    // Final identity check, once (no per-file Git): a commit or branch switch
    // that left the matching files untouched must not look current.
    // The budget is one total: the final check only gets what is left.
    #[cfg(test)]
    if let Some(hook) = &limits.before_final {
        hook();
    }
    let remaining = limits.budget.saturating_sub(started.elapsed());
    let verdict = if remaining.is_zero() {
        None
    } else {
        still_current(tree, remaining).await
    };
    if verdict != Some(true) {
        let files: BTreeSet<_> = scan.hits.iter().map(|h| &h.path).collect();
        scan.stale.0 += files.len();
        scan.stale.1 += scan.hits.len();
        scan.hits.clear();
        // Facts counted from the discarded hits no longer hold: fail closed.
        for key in ["matched", "definitions", "ambiguous", "name_only_tests"] {
            if let Some(v) = scan.extra.get_mut(key) {
                *v = Value::Null;
            }
        }
        if scan.extra.contains_key("unique_declaration_proven") {
            scan.extra
                .insert("unique_declaration_proven".into(), Value::Bool(false));
            scan.extra.insert("status".into(), Value::from("unknown"));
        }
        note(
            &mut scan.partial,
            if verdict.is_none() {
                "time"
            } else {
                "tree_changed"
            },
        );
    }
    fit(render(scan, limit), limits.max_output)
}

/// The whole serialized response is capped, not only the hits: drop trailing
/// hits until it fits, and fail if even the bare envelope does not.
pub(super) fn fit(mut value: Value, max: usize) -> Result<Value> {
    loop {
        if serde_json::to_vec(&value)?.len() <= max {
            return Ok(value);
        }
        let dropped = value["matches"].as_array_mut().and_then(Vec::pop);
        ensure!(dropped.is_some(), "Yanıt zarfı çıktı sınırını aşıyor");
        value["partial"] = json!(true);
        value["complete"] = json!(false);
        let reasons = value["partial_reasons"].as_array_mut().unwrap();
        if !reasons.contains(&json!("output")) {
            reasons.push(json!("output"));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn scan(
    tree: Tree,
    dir: Dir,
    inventory: Vec<String>,
    ignored: BTreeSet<String>,
    query: &str,
    limit: usize,
    limits: &Limits,
    started: Instant,
) -> Result<Scan> {
    let scan_deadline = started + limits.budget * 3 / 4;
    let final_deadline = started + limits.budget;
    let inventory_truncated = inventory.len() > limits.max_files;
    let mut skipped = Skipped::default();
    let mut partial: Vec<&'static str> = Vec::new();
    if inventory_truncated {
        note(&mut partial, "inventory");
    }
    let mut hits: Vec<Hit> = Vec::new();
    let mut out_bytes = ENVELOPE;
    let (mut scanned_files, mut scanned_bytes) = (0usize, 0u64);
    let workers = limits.read_workers.min(4);
    let ahead = (workers >= 2).then(|| {
        ReadAhead::new(
            inventory
                .iter()
                .take(limits.max_files)
                .filter(|p| allowed(p) && !ignored.contains(*p))
                .cloned()
                .collect(),
            workers,
        )
    });
    #[cfg(test)]
    let ahead = ahead.map(|a| a.with_read_hook(limits.ahead_read.clone()));
    let mut eligible = 0usize;
    let looped: Result<()> = std::thread::scope(|scope| {
        let _release = ahead.as_ref().map(StopOnDrop);
        if let Some(ahead) = &ahead {
            for _ in 0..workers {
                scope.spawn(|| ahead.work(&dir, limits.max_bytes));
            }
        }
        let result = (|| -> Result<()> {
            'files: for path in inventory.iter().take(limits.max_files) {
                if !allowed(path) {
                    skipped.not_allowlisted += 1;
                    continue;
                }
                if ignored.contains(path) {
                    skipped.ignored_tracked += 1;
                    continue;
                }
                let slot = eligible;
                eligible += 1;
                if Instant::now() >= scan_deadline {
                    note(&mut partial, "time");
                    break;
                }
                let remaining = limits.max_bytes.saturating_sub(scanned_bytes);
                let fetched = match &ahead {
                    Some(ahead) => match ahead.take(slot, path, scan_deadline, &|| false) {
                        Take::Got(fetched) => Some(fetched),
                        Take::Halt => {
                            note(&mut partial, "time");
                            break;
                        }
                        Take::Mismatch => None,
                    },
                    None => None,
                };
                let (loaded, used) = match fetched {
                    Some(fetched) if !fetched.parent_ok => {
                        skipped.not_regular += 1;
                        continue;
                    }
                    Some(fetched) => charge(fetched, remaining),
                    None => {
                        let Ok((directory, name)) = parent(&dir, path) else {
                            skipped.not_regular += 1;
                            continue;
                        };
                        load(&directory, &name, remaining)
                    }
                };
                scanned_bytes += used;
                let file = match loaded {
                    Loaded::File(f) => f,
                    Loaded::NotRegular => {
                        skipped.not_regular += 1;
                        continue;
                    }
                    Loaded::TooLarge => {
                        skipped.too_large += 1;
                        continue;
                    }
                    Loaded::Changed => {
                        skipped.changed_during_read += 1;
                        continue;
                    }
                    Loaded::OverBudget => {
                        note(&mut partial, "bytes");
                        break;
                    }
                };
                scanned_files += 1;
                if file.bytes.contains(&0) {
                    skipped.binary += 1;
                    continue;
                }
                let Ok(text) = std::str::from_utf8(&file.bytes) else {
                    skipped.non_utf8 += 1;
                    continue;
                };
                if !text.contains(query) {
                    continue;
                }
                let mut in_file = 0usize;
                let mut rev: Option<String> = None;
                let mut carry = false;
                for (index, line) in text.lines().enumerate() {
                    // A credential assignment can continue on the next line.
                    let hidden = sensitive_line(line) || carry;
                    carry = (SENSITIVE.is_match(line) || carry)
                        && line.trim_end().ends_with(CONTINUATION);
                    let Some(at) = line.find(query) else { continue };
                    if in_file == limits.max_per_file {
                        note(&mut partial, "per_file");
                        break;
                    }
                    let col = line[..at].chars().count() + 1;
                    let shown = if hidden {
                        HIDDEN.to_owned()
                    } else {
                        window(line, col)
                    };
                    let revision = rev.get_or_insert_with(|| revision(&tree, &file)).clone();
                    let json = json!({"path":path,"line":index + 1,"col":col,"text":shown,"masked":hidden,"revision":revision});
                    let size = serde_json::to_string(&json)?.len() + 1;
                    if out_bytes + size > limits.max_output {
                        note(&mut partial, "output");
                        break 'files;
                    }
                    out_bytes += size;
                    hits.push(Hit {
                        path: path.clone(),
                        revision,
                        json,
                    });
                    in_file += 1;
                    if hits.len() == limit {
                        note(&mut partial, "limit");
                        break 'files;
                    }
                }
            }
            Ok(())
        })();
        if let Some(ahead) = &ahead {
            ahead.stop();
        }
        result
    });
    looped?;
    #[cfg(test)]
    if let Some(hook) = &limits.before_revalidate {
        hook();
    }
    let (stale, unverified, reread_files, reread) =
        revalidate(&tree, &dir, &mut hits, limits, final_deadline, &mut partial);
    Ok(Scan {
        tree,
        hits,
        partial,
        stale,
        unverified,
        skipped,
        scanned: (scanned_files, scanned_bytes),
        revalidated: (reread_files, reread),
        inventory_truncated,
        extra: serde_json::Map::new(),
        symbols: false,
    })
}

/// Revalidate under the same time budget and a byte budget: re-read each
/// hit's file through the same capability path. A hit that cannot be
/// verified (changed, unreadable, or out of budget) is never returned.
/// Returns `(stale, unverified, files re-read, bytes re-read)`.
pub(super) fn revalidate(
    tree: &Tree,
    dir: &Dir,
    hits: &mut Vec<Hit>,
    limits: &Limits,
    final_deadline: Instant,
    partial: &mut Vec<&'static str>,
) -> ((usize, usize), (usize, usize), usize, u64) {
    let (mut stale, mut unverified) = ((0usize, 0usize), (0usize, 0usize));
    let mut checked: Vec<(String, Option<bool>)> = Vec::new();
    let (mut reread_files, mut reread) = (0usize, 0u64);
    hits.retain(|hit| {
        let verdict = match checked.iter().find(|(p, _)| *p == hit.path) {
            Some((_, v)) => *v,
            None => {
                let v = if Instant::now() >= final_deadline {
                    note(partial, "time");
                    None
                } else {
                    let remaining = limits.max_revalidate_bytes.saturating_sub(reread);
                    let (loaded, used) = match parent(dir, &hit.path) {
                        Ok((directory, name)) => load(&directory, &name, remaining),
                        Err(_) => (Loaded::NotRegular, 0),
                    };
                    reread += used;
                    reread_files += 1;
                    // A verdict reached after the deadline is not trusted.
                    if matches!(loaded, Loaded::OverBudget) {
                        note(partial, "bytes");
                        None
                    } else if Instant::now() >= final_deadline {
                        note(partial, "time");
                        None
                    } else {
                        Some(
                            matches!(&loaded, Loaded::File(file) if revision(tree, file) == hit.revision),
                        )
                    }
                };
                checked.push((hit.path.clone(), v));
                match v {
                    Some(false) => stale.0 += 1,
                    None => unverified.0 += 1,
                    _ => {}
                }
                v
            }
        };
        match verdict {
            Some(true) => true,
            Some(false) => {
                stale.1 += 1;
                false
            }
            None => {
                unverified.1 += 1;
                false
            }
        }
    });
    if stale.1 > 0 {
        note(partial, "stale");
    }
    (stale, unverified, reread_files, reread)
}

fn render(scan: Scan, limit: usize) -> Value {
    let skipped = &scan.skipped;
    // `complete` is true only when nothing relevant was cut short or skipped.
    // Callers must not treat an incomplete search as proof of absence.
    let complete = scan.partial.is_empty()
        && scan.stale.1 == 0
        && scan.unverified.1 == 0
        && skipped.not_regular
            + skipped.too_large
            + skipped.binary
            + skipped.non_utf8
            + skipped.changed_during_read
            + skipped.parse_error
            + skipped.unresolved
            == 0;
    let mut value = json!({
        "tree": scan.tree,
        "limit": limit,
        "matches": scan.hits.into_iter().map(|h| h.json).collect::<Vec<_>>(),
        "complete": complete,
        "partial": !scan.partial.is_empty(),
        "partial_reasons": scan.partial,
        "stale": {"files": scan.stale.0, "hits": scan.stale.1},
        "unverified": {"files": scan.unverified.0, "hits": scan.unverified.1},
        "skipped": {
            "not_allowlisted": skipped.not_allowlisted,
            "ignored_tracked": skipped.ignored_tracked,
            "not_regular": skipped.not_regular,
            "too_large": skipped.too_large,
            "binary": skipped.binary,
            "non_utf8": skipped.non_utf8,
            "changed_during_read": skipped.changed_during_read
        },
        "scanned": {"files": scan.scanned.0, "bytes": scan.scanned.1},
        "revalidated": {"files": scan.revalidated.0, "bytes": scan.revalidated.1},
        "inventory_truncated": scan.inventory_truncated
    });
    if scan.symbols {
        value["skipped"]["parse_error"] = json!(skipped.parse_error);
        value["skipped"]["unresolved"] = json!(skipped.unresolved);
        for (key, extra) in scan.extra {
            value[key] = extra;
        }
    }
    value
}

#[cfg(test)]
pub(in crate::project_workspace) mod tests {
    use super::super::{Action, Profiles, candidates, execute, profiles, verify};
    use super::*;
    use crate::work::Store;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    fn git(path: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    pub(in crate::project_workspace) struct Fx {
        pub(in crate::project_workspace) tmp: tempfile::TempDir,
        pub(in crate::project_workspace) root: PathBuf,
        pub(in crate::project_workspace) repo: PathBuf,
        pub(in crate::project_workspace) tree: PathBuf,
    }
    impl Fx {
        pub(in crate::project_workspace) fn new(files: &[(&str, &[u8])]) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("workspace");
            let repo = root.join("repos/service");
            let tree = root.join(".worktrees/DEMO-12/service");
            std::fs::create_dir_all(&repo).unwrap();
            std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
            git(&repo, &["init", "-q"]);
            git(&repo, &["config", "user.name", "Fixture"]);
            git(&repo, &["config", "user.email", "fixture@example.invalid"]);
            git(&repo, &["config", "core.autocrlf", "false"]);
            std::fs::write(repo.join(".gitignore"), "build/\ntarget/\n").unwrap();
            for (path, bytes) in files {
                let full = repo.join(path);
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::fs::write(full, bytes).unwrap();
            }
            git(&repo, &["add", "."]);
            git(&repo, &["commit", "-qm", "fixture"]);
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-qb",
                    "feature/DEMO-12",
                    tree.to_str().unwrap(),
                ],
            );
            Self {
                tmp,
                root,
                repo,
                tree,
            }
        }
        pub(in crate::project_workspace) fn profiles(&self) -> Profiles {
            profiles(&Store::new(&self.tmp.path().join("state")), "DEMO-12", &[]).unwrap()
        }
        pub(in crate::project_workspace) async fn tree_id(&self) -> String {
            let list = execute(
                &self.tmp.path().join("state"),
                vec![self.root.clone()],
                self.profiles(),
                Action::List,
            )
            .await
            .unwrap();
            list["trees"][0]["id"].as_str().unwrap().to_owned()
        }
        async fn search(&self, query: &str, limit: Option<usize>) -> Result<Value> {
            execute(
                &self.tmp.path().join("state"),
                vec![self.root.clone()],
                self.profiles(),
                Action::SearchText {
                    tree: self.tree_id().await,
                    query: query.into(),
                    limit,
                },
            )
            .await
        }
        async fn with_limits(&self, query: &str, limits: Limits) -> Value {
            let candidate = candidates(std::slice::from_ref(&self.root), &self.profiles())
                .unwrap()
                .into_iter()
                .next()
                .unwrap();
            let verified = verify(candidate).await.unwrap();
            search_text(&verified, query.into(), None, limits)
                .await
                .unwrap()
        }
        /// Every path under the workspace root, to prove a search writes nothing.
        pub(in crate::project_workspace) fn snapshot(&self) -> Vec<(PathBuf, u64)> {
            fn walk(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
                for entry in std::fs::read_dir(dir).unwrap() {
                    let entry = entry.unwrap();
                    let meta = entry.metadata().unwrap();
                    out.push((entry.path(), if meta.is_file() { meta.len() } else { 0 }));
                    if meta.is_dir() {
                        walk(&entry.path(), out)
                    }
                }
            }
            let mut out = Vec::new();
            walk(self.tmp.path(), &mut out);
            out.sort();
            out
        }
    }
    fn paths(v: &Value) -> Vec<String> {
        v["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["path"].as_str().unwrap().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn finds_java_rust_ts_sorted_with_read_compatible_revision() {
        let fx = Fx::new(&[
            (
                "src/main/java/Order.java",
                b"package demo;\nclass OrderService {\n  int total() { return 1; }\n}\n",
            ),
            (
                "src/lib.rs",
                b"pub struct OrderService;\nimpl OrderService {}\n",
            ),
            ("web/app.ts", b"export class OrderService {}\n"),
            (
                "web/view.tsx",
                "const t = <b>OrderService</b>;\r\nçğ OrderService\r\n".as_bytes(),
            ),
            ("README.md", b"OrderService in docs\n"),
            ("conf/app.properties", b"name=OrderService\n"),
        ]);
        let found = fx.search("OrderService", None).await.unwrap();
        let again = fx.search("OrderService", None).await.unwrap();
        assert_eq!(found, again, "stable and deterministic");
        assert_eq!(
            paths(&found),
            [
                "src/lib.rs",
                "src/lib.rs",
                "src/main/java/Order.java",
                "web/app.ts",
                "web/view.tsx",
                "web/view.tsx"
            ]
        );
        let java = &found["matches"][2];
        assert_eq!(
            (java["line"].as_u64(), java["col"].as_u64()),
            (Some(2), Some(7))
        );
        let view = &found["matches"][5];
        assert_eq!(
            (view["line"].as_u64(), view["col"].as_u64()),
            (Some(2), Some(4)),
            "chars, not bytes"
        );
        assert_eq!(found["partial"], false);
        assert_eq!(
            found["skipped"]["not_allowlisted"], 3,
            "README, properties, .gitignore"
        );
        // The hit revision is exactly the one `read` returns, so a client can chain into save.
        let read = execute(
            &fx.tmp.path().join("state"),
            vec![fx.root.clone()],
            fx.profiles(),
            Action::Read {
                tree: fx.tree_id().await,
                path: "web/app.ts".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(read["revision"], found["matches"][3]["revision"]);
    }

    #[tokio::test]
    async fn secret_build_hidden_and_not_allowlisted_files_never_appear() {
        let fx = Fx::new(&[
            (".env", b"TOKEN_MARK=abc\n"),
            ("keys/server.pem", b"TOKEN_MARK\n"),
            ("node_modules/pkg/x.ts", b"TOKEN_MARK\n"),
            ("build/Gen.java", b"TOKEN_MARK\n"),
            ("target/x.rs", b"TOKEN_MARK\n"),
            (".git-note.java", b"TOKEN_MARK\n"),
            ("src/Ok.java", b"class Ok { String id = \"TOKEN_MARK\"; }\n"),
            ("notes.txt", b"TOKEN_MARK\n"),
        ]);
        let found = fx.search("TOKEN_MARK", None).await.unwrap();
        assert_eq!(paths(&found), [".git-note.java", "src/Ok.java"]);
        // Ignored build output and secret-like names are not even in the inventory.
        assert!(!found.to_string().contains("pem") && !found.to_string().contains("Gen.java"));
    }

    // These tests establish semantics on tiny real worktree fixtures, not latency.
    // Git process startup on a busy Windows CI runner can consume the production
    // two-second wall-clock budget even for an empty query result. Exercise the
    // same search/revalidation pipeline with a generous test-only deadline;
    // dedicated zero/expired-deadline tests independently prove fail-closed behavior.
    fn semantic_limits() -> Limits {
        Limits {
            budget: Duration::from_secs(15),
            ..Limits::default()
        }
    }

    #[tokio::test]
    async fn credential_lines_are_hidden_entirely_even_escaped_or_multiline() {
        let fx = Fx::new(&[(
            "Cfg.java",
            concat!(
                "class Cfg {\n",
                "  String password = \"SYNTH_PASS\";\n",
                "  // Authorization: Bearer SYNTH_BEARER tail\n",
                "  String password = \"abc\\\"SYNTH_ESC\\\" more\";\n",
                "  String token = \"a\" +\n",
                "      \"SYNTH_MULTI\" +\n",
                "      \"SYNTH_MULTI2\";\n",
                "  String secret =\n",
                "      \"SYNTH_NEXT\";\n",
                "  int ok = 1;\n",
                "}\n"
            )
            .as_bytes(),
        )]);
        for needle in [
            "SYNTH_PASS",
            "SYNTH_BEARER",
            "SYNTH_ESC",
            "SYNTH_MULTI",
            "SYNTH_MULTI2",
            "SYNTH_NEXT",
            "Authorization",
        ] {
            let found = fx.with_limits(needle, semantic_limits()).await;
            assert_eq!(
                found["complete"], true,
                "{needle}: search incomplete ({})",
                found["partial_reasons"]
            );
            assert!(!found["matches"].as_array().unwrap().is_empty(), "{needle}");
            for hit in found["matches"].as_array().unwrap() {
                assert_eq!(hit["masked"], true, "{needle}");
                assert_eq!(hit["text"], HIDDEN, "{needle}");
            }
            let full = found.to_string();
            for secret in [
                "SYNTH_PASS",
                "SYNTH_BEARER",
                "SYNTH_ESC",
                "SYNTH_MULTI",
                "SYNTH_NEXT",
            ] {
                assert!(
                    !full.contains(secret),
                    "{secret} leaked for query {needle}: {full}"
                );
            }
            assert!(found.get("query").is_none(), "query is not echoed");
        }
        let plain = fx.with_limits("int ok", semantic_limits()).await;
        assert_eq!(
            plain["complete"], true,
            "plain search incomplete ({})",
            plain["partial_reasons"]
        );
        assert_eq!(plain["matches"][0]["masked"], false);
        assert_eq!(plain["matches"][0]["text"], "  int ok = 1;");
    }

    #[tokio::test]
    async fn rejects_wrong_tree_and_bad_input_without_echoing_the_query() {
        let fx = Fx::new(&[("A.java", b"class A {}\n")]);
        let state = fx.tmp.path().join("state");
        for tree in ["x", &"0".repeat(64), &"g".repeat(64)] {
            let err = execute(
                &state,
                vec![fx.root.clone()],
                fx.profiles(),
                Action::SearchText {
                    tree: tree.to_string(),
                    query: "A".into(),
                    limit: None,
                },
            )
            .await
            .unwrap_err();
            assert!(!format!("{err:#}").contains("class"), "{err:#}");
        }
        let secret = "s3cr3t-value";
        let long = "x".repeat(MAX_QUERY + 1);
        for (query, limit) in [
            ("", None),
            (long.as_str(), None),
            ("two\nlines", None),
            ("nul\0byte", None),
            (secret, Some(0)),
            (secret, Some(MAX_LIMIT + 1)),
        ] {
            let err = fx.search(query, limit).await.unwrap_err();
            assert!(!format!("{err:#}").contains(secret), "{err:#}");
        }
        assert!(fx.search("class", Some(MAX_LIMIT)).await.is_ok());
        // Unknown request fields (a smuggled path) are refused by the protocol.
        assert!(
            serde_json::from_value::<super::super::Request>(
                json!({"key":"DEMO-12","action":"search_text","tree":"t","query":"q","path":"/etc"})
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn dirty_worktree_changes_are_visible_immediately() {
        let fx = Fx::new(&[
            ("A.java", b"class A { int old_marker; }\n"),
            ("Gone.java", b"class Gone { int old_marker; }\n"),
            ("Move.java", b"class Move { int old_marker; }\n"),
        ]);
        assert_eq!(
            paths(&fx.search("old_marker", None).await.unwrap()).len(),
            3
        );
        std::fs::write(fx.tree.join("A.java"), "class A { int new_marker; }\n").unwrap();
        std::fs::remove_file(fx.tree.join("Gone.java")).unwrap();
        git(&fx.tree, &["mv", "Move.java", "Moved.java"]);
        std::fs::write(
            fx.tree.join("Fresh.java"),
            "class Fresh { int new_marker; }\n",
        )
        .unwrap();
        let old = fx.search("old_marker", None).await.unwrap();
        assert_eq!(
            paths(&old),
            ["Moved.java"],
            "edited, deleted and renamed-away files"
        );
        assert_eq!(
            old["skipped"]["not_regular"], 1,
            "deleted tracked file is reported"
        );
        let new = fx.search("new_marker", None).await.unwrap();
        assert_eq!(paths(&new), ["A.java", "Fresh.java"], "dirty and untracked");
    }

    #[tokio::test]
    async fn skips_binary_non_utf8_large_linked_and_symlinked_files_and_says_so() {
        let mut big = b"class Big { int needle; }\n".to_vec();
        big.resize(MAX_TEXT + 10, b' ');
        let latin5 = b"class L { String s = \"\xFD needle\"; }\n".to_vec();
        let fx = Fx::new(&[
            ("Big.java", &big),
            ("Latin5.java", &latin5),
            ("Bin.java", b"needle\0class\n"),
            ("Orig.java", b"class Orig { int needle; }\n"),
            ("Good.java", b"class Good { int needle; }\n"),
        ]);
        std::fs::hard_link(fx.tree.join("Orig.java"), fx.tree.join("Link.java")).unwrap();
        #[cfg(unix)]
        {
            let outside = fx.tmp.path().join("outside.java");
            std::fs::write(&outside, "class Out { int needle; }\n").unwrap();
            std::os::unix::fs::symlink(&outside, fx.tree.join("Sym.java")).unwrap();
            let dir = fx.tmp.path().join("outdir");
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("In.java"), "class In { int needle; }\n").unwrap();
            std::os::unix::fs::symlink(&dir, fx.tree.join("linkdir")).unwrap();
            git(&fx.tree, &["add", "-N", "Sym.java", "linkdir"]);
        }
        let found = fx.search("needle", None).await.unwrap();
        assert_eq!(paths(&found), ["Good.java"]);
        let skipped = &found["skipped"];
        assert_eq!(skipped["too_large"], 1);
        assert_eq!(
            skipped["non_utf8"], 1,
            "encoding is counted, not silently lost"
        );
        assert_eq!(skipped["binary"], 1);
        // Hard-linked pair (Orig/Link) is refused on both names; symlink only on unix.
        let expected_not_regular = if cfg!(unix) { 3 } else { 2 };
        assert_eq!(skipped["not_regular"], expected_not_regular);
        assert!(!found.to_string().contains("Out") && !found.to_string().contains("In.java"));
    }

    #[tokio::test]
    async fn limits_report_partial_and_keep_order() {
        let body = "int hit = 1;\n".repeat(10);
        let fx = Fx::new(&[
            ("A.java", body.as_bytes()),
            ("B.java", body.as_bytes()),
            ("C.java", body.as_bytes()),
        ]);
        let few = fx.search("hit", Some(3)).await.unwrap();
        assert_eq!(few["matches"].as_array().unwrap().len(), 3);
        assert_eq!(few["partial_reasons"], json!(["limit"]));
        assert!(
            few["matches"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["path"] == "A.java")
        );
        let per_file = fx
            .with_limits(
                "hit",
                Limits {
                    max_per_file: 2,
                    ..Limits::default()
                },
            )
            .await;
        assert_eq!(per_file["matches"].as_array().unwrap().len(), 6);
        assert_eq!(per_file["partial_reasons"], json!(["per_file"]));
        let bytes = fx
            .with_limits(
                "hit",
                Limits {
                    max_bytes: body.len() as u64 + 1,
                    ..Limits::default()
                },
            )
            .await;
        assert_eq!(paths(&bytes).iter().filter(|p| *p == "A.java").count(), 10);
        assert!(
            bytes["partial_reasons"]
                .as_array()
                .unwrap()
                .contains(&json!("bytes"))
        );
        let files = fx
            .with_limits(
                "hit",
                Limits {
                    max_files: 2,
                    ..Limits::default()
                },
            )
            .await;
        assert_eq!(files["inventory_truncated"], true);
        assert!(
            files["partial_reasons"]
                .as_array()
                .unwrap()
                .contains(&json!("inventory"))
        );
        let out = fx
            .with_limits(
                "hit",
                Limits {
                    max_output: ENVELOPE + 400,
                    ..Limits::default()
                },
            )
            .await;
        assert!(
            out["partial_reasons"]
                .as_array()
                .unwrap()
                .contains(&json!("output"))
        );
        assert!(out["matches"].as_array().unwrap().len() < 10);
        let timed = fx
            .with_limits(
                "hit",
                Limits {
                    budget: Duration::ZERO,
                    ..Limits::default()
                },
            )
            .await;
        assert_eq!(timed["partial_reasons"], json!(["time"]));
        assert!(timed["matches"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn hit_whose_file_changed_after_scan_is_dropped_and_reported_stale() {
        let fx = Fx::new(&[
            ("A.java", b"class A { int needle; }\n"),
            ("B.java", b"class B { int needle; }\n"),
        ]);
        let victim = fx.tree.join("A.java");
        let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            std::fs::write(&victim, "class A { int needle; int more; }\n").unwrap()
        });
        let found = fx
            .with_limits(
                "needle",
                Limits {
                    before_revalidate: Some(hook),
                    ..Limits::default()
                },
            )
            .await;
        assert_eq!(paths(&found), ["B.java"]);
        assert_eq!(found["stale"], json!({"files":1,"hits":1}));
        assert_eq!(found["partial"], true);
        assert!(
            found["partial_reasons"]
                .as_array()
                .unwrap()
                .contains(&json!("stale"))
        );
    }

    #[tokio::test]
    async fn long_lines_are_windowed_and_search_writes_nothing() {
        let long = format!("// {} needle {}\n", "a".repeat(300), "b".repeat(300));
        let fx = Fx::new(&[("A.java", long.as_bytes())]);
        let before = fx.snapshot();
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&fx.tree)
            .args(["status", "--porcelain=v1", "--ignored"])
            .output()
            .unwrap()
            .stdout;
        let found = fx.search("needle", None).await.unwrap();
        let text = found["matches"][0]["text"].as_str().unwrap();
        assert!(text.contains("needle") && text.chars().count() <= MAX_LINE_CHARS + 2);
        assert!(text.starts_with('…') && text.ends_with('…'));
        let state_dir_created = fx.tmp.path().join("state").exists();
        let after = fx.snapshot();
        let after_status = std::process::Command::new("git")
            .arg("-C")
            .arg(&fx.tree)
            .args(["status", "--porcelain=v1", "--ignored"])
            .output()
            .unwrap()
            .stdout;
        assert_eq!(before, after, "no file or directory created or changed");
        assert_eq!(status, after_status);
        assert!(!state_dir_created);
        let _ = &fx.repo;
    }

    fn reasons(v: &Value) -> Vec<String> {
        v["partial_reasons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().unwrap().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn tracked_but_gitignored_build_output_is_excluded_by_gitignore_rules() {
        let fx = Fx::new(&[("src/Keep.java", b"class Keep { int needle; }\n")]);
        // Force-tracked output under ignored directories (and a package that merely
        // looks like output but is not ignored must stay searchable).
        std::fs::create_dir_all(fx.tree.join("build")).unwrap();
        std::fs::create_dir_all(fx.tree.join("src/outer")).unwrap();
        std::fs::write(
            fx.tree.join("build/Gen.java"),
            "class Gen { int needle; }\n",
        )
        .unwrap();
        std::fs::write(
            fx.tree.join("src/outer/Pkg.java"),
            "class Pkg { int needle; }\n",
        )
        .unwrap();
        git(&fx.tree, &["add", "-f", "build/Gen.java"]);
        git(&fx.tree, &["add", "src/outer/Pkg.java"]);
        let found = fx.search("needle", None).await.unwrap();
        assert_eq!(paths(&found), ["src/Keep.java", "src/outer/Pkg.java"]);
        assert_eq!(found["skipped"]["ignored_tracked"], 1);
        assert_eq!(
            found["complete"], true,
            "ignore policy is not an incompleteness"
        );
    }

    #[tokio::test]
    async fn complete_is_false_when_relevant_files_were_skipped() {
        let fx = Fx::new(&[
            ("A.java", b"class A { int needle; }\n"),
            ("Latin5.java", b"class L { String s = \"\xFD\"; }\n"),
        ]);
        let found = fx.with_limits("needle", semantic_limits()).await;
        assert_eq!(paths(&found), ["A.java"]);
        assert_eq!(found["complete"], false);
        assert_eq!(
            found["partial"], false,
            "must be incomplete only because a relevant file was skipped"
        );
        assert_eq!(found["skipped"]["non_utf8"], 1);
        let clean = Fx::new(&[("A.java", b"class A { int needle; }\n")]);
        for query in ["needle", "absent"] {
            let result = clean.with_limits(query, semantic_limits()).await;
            assert_eq!(
                result["complete"], true,
                "{query}: search incomplete ({})",
                result["partial_reasons"]
            );
            if query == "needle" {
                assert_eq!(paths(&result), ["A.java"]);
            } else {
                assert!(paths(&result).is_empty());
            }
        }
    }

    #[tokio::test]
    async fn head_or_branch_change_with_identical_files_rejects_all_hits() {
        let fx = Fx::new(&[("A.java", b"class A { int needle; }\n")]);
        let tree = fx.tree.clone();
        let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            git(
                &tree,
                &["commit", "-q", "--allow-empty", "-m", "moved head"],
            );
        });
        let found = fx
            .with_limits(
                "needle",
                Limits {
                    before_revalidate: Some(hook),
                    ..Limits::default()
                },
            )
            .await;
        assert!(found["matches"].as_array().unwrap().is_empty());
        assert_eq!(found["complete"], false);
        assert!(reasons(&found).contains(&"tree_changed".to_owned()));
        assert_eq!(found["stale"], json!({"files":1,"hits":1}));
        // Same for a branch switch that keeps the commit.
        let fx = Fx::new(&[("A.java", b"class A { int needle; }\n")]);
        let tree = fx.tree.clone();
        let hook: Arc<dyn Fn() + Send + Sync> =
            Arc::new(move || git(&tree, &["switch", "-q", "-c", "feature/DEMO-12-other"]));
        let found = fx
            .with_limits(
                "needle",
                Limits {
                    before_revalidate: Some(hook),
                    ..Limits::default()
                },
            )
            .await;
        assert!(found["matches"].as_array().unwrap().is_empty());
        assert!(reasons(&found).contains(&"tree_changed".to_owned()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replaced_worktree_directory_rejects_all_hits() {
        let fx = Fx::new(&[("A.java", b"class A { int needle; }\n")]);
        let (tree, moved) = (fx.tree.clone(), fx.tmp.path().join("moved-away"));
        let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            std::fs::rename(&tree, &moved).unwrap();
            std::fs::create_dir_all(&tree).unwrap();
            std::fs::write(tree.join("A.java"), "class A { int needle; }\n").unwrap();
        });
        let found = fx
            .with_limits(
                "needle",
                Limits {
                    before_revalidate: Some(hook),
                    ..Limits::default()
                },
            )
            .await;
        assert!(found["matches"].as_array().unwrap().is_empty());
        assert!(reasons(&found).contains(&"tree_changed".to_owned()));
    }

    #[tokio::test]
    async fn revalidation_respects_time_and_byte_budgets_and_never_returns_unverified_hits() {
        let fx = Fx::new(&[
            ("A.java", b"class A { int needle; }\n"),
            ("B.java", b"class B { int needle; }\n"),
        ]);
        let tiny = fx
            .with_limits(
                "needle",
                Limits {
                    max_revalidate_bytes: 30,
                    ..Limits::default()
                },
            )
            .await;
        assert_eq!(paths(&tiny), ["A.java"], "only what fit the re-read budget");
        assert_eq!(tiny["unverified"], json!({"files":1,"hits":1}));
        assert!(reasons(&tiny).contains(&"bytes".to_owned()));
        assert_eq!(tiny["complete"], false);
        // Scan finishes, then the hook burns more than the whole budget: nothing
        // verifiable. The budget is generous and the hook outlasts it, so a slow
        // runner (Git start-up) cannot spend the budget during the scan; the
        // production 2 s budget and the fail-closed assertions are unchanged.
        let budget = Duration::from_secs(8);
        let slow: Arc<dyn Fn() + Send + Sync> =
            Arc::new(move || std::thread::sleep(budget + Duration::from_millis(500)));
        let late = fx
            .with_limits(
                "needle",
                Limits {
                    budget,
                    before_revalidate: Some(slow),
                    ..Limits::default()
                },
            )
            .await;
        assert!(late["matches"].as_array().unwrap().is_empty());
        assert_eq!(late["unverified"], json!({"files":2,"hits":2}));
        assert!(reasons(&late).contains(&"time".to_owned()));
    }

    #[tokio::test]
    async fn serialized_response_stays_inside_the_output_cap_with_control_characters() {
        let line = format!("needle{}\n", "\u{1}".repeat(190));
        let body = line.repeat(40);
        let names: Vec<String> = (0..12).map(|i| format!("F{i}.java")).collect();
        let files: Vec<(&str, &[u8])> = names
            .iter()
            .map(|n| (n.as_str(), body.as_bytes()))
            .collect();
        let fx = Fx::new(&files);
        let found = fx.search("needle", Some(MAX_LIMIT)).await.unwrap();
        let size = serde_json::to_vec(&found).unwrap().len();
        assert!(size <= 128 * 1024, "{size}");
        assert!(
            reasons(&found).contains(&"output".to_owned()),
            "{:?}",
            reasons(&found)
        );
        assert_eq!(found["complete"], false);
        for m in found["matches"].as_array().unwrap() {
            assert!(!m["text"].as_str().unwrap().is_empty());
        }
    }

    /// Windows junctions must not let the search walk outside the worktree.
    /// The entry is tracked first, then its directory becomes a junction, so
    /// Git still lists `linked/Out.java` and the capability parent walk is what
    /// has to refuse it.
    #[cfg(windows)]
    #[tokio::test]
    async fn tracked_entry_behind_a_junction_is_not_followed() {
        let fx = Fx::new(&[("A.java", b"class A { int needle; }\n")]);
        let outside = fx.tmp.path().join("outside-dir");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("Out.java"), "class Out { int needle; }\n").unwrap();
        std::fs::create_dir(fx.tree.join("linked")).unwrap();
        std::fs::write(
            fx.tree.join("linked/Out.java"),
            "class Out { int needle; }\n",
        )
        .unwrap();
        git(&fx.tree, &["add", "linked/Out.java"]);
        std::fs::remove_dir_all(fx.tree.join("linked")).unwrap();
        // raw_arg: cmd.exe re-parses its command line, so quote the paths ourselves.
        use std::os::windows::process::CommandExt;
        let status = std::process::Command::new("cmd")
            .arg("/C")
            .raw_arg(format!(
                "mklink /J \"{}\" \"{}\"",
                fx.tree.join("linked").display(),
                outside.display()
            ))
            .output()
            .unwrap();
        assert!(status.status.success(), "{status:?}");
        let found = fx.search("needle", None).await.unwrap();
        assert_eq!(paths(&found), ["A.java"], "{found}");
        assert!(!found.to_string().contains("Out.java"));
        assert_eq!(found["complete"], false);
    }

    async fn try_limits(fx: &Fx, query: &str, limits: Limits) -> Result<Value> {
        let candidate = candidates(std::slice::from_ref(&fx.root), &fx.profiles())
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        let verified = verify(candidate).await.unwrap();
        search_text(&verified, query.into(), None, limits).await
    }

    #[tokio::test]
    async fn reread_budget_counts_real_bytes_when_files_grow_after_the_scan() {
        let names: Vec<String> = (0..6).map(|i| format!("G{i}.java")).collect();
        let files: Vec<(&str, &[u8])> = names
            .iter()
            .map(|n| (n.as_str(), b"class G { int needle; }\n".as_slice()))
            .collect();
        let fx = Fx::new(&files);
        let tree = fx.tree.clone();
        let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            for i in 0..6 {
                let mut grown = "class G { int needle; }\n".to_owned();
                grown.push_str(&"// pad\n".repeat(60_000)); // ~420 KiB, still under the file cap
                std::fs::write(tree.join(format!("G{i}.java")), grown).unwrap();
            }
        });
        let budget = 700 * 1024;
        let found = try_limits(
            &fx,
            "needle",
            Limits {
                max_revalidate_bytes: budget,
                before_revalidate: Some(hook),
                ..Limits::default()
            },
        )
        .await
        .unwrap();
        assert!(
            found["matches"].as_array().unwrap().is_empty(),
            "grown files are stale or unverified"
        );
        let reread = found["revalidated"]["bytes"].as_u64().unwrap();
        assert!(
            reread <= budget + 1,
            "reread {reread} exceeds budget {budget}"
        );
        assert!(
            reasons(&found).contains(&"bytes".to_owned()),
            "{:?}",
            reasons(&found)
        );
        assert!(found["stale"]["files"].as_u64().unwrap() >= 1);
        assert!(found["unverified"]["files"].as_u64().unwrap() >= 1);
    }

    #[tokio::test]
    async fn final_identity_check_only_gets_the_remaining_budget() {
        let fx = Fx::new(&[("A.java", b"class A { int needle; }\n")]);
        let burn: Arc<dyn Fn() + Send + Sync> =
            Arc::new(|| std::thread::sleep(Duration::from_millis(350)));
        let started = Instant::now();
        let found = try_limits(
            &fx,
            "needle",
            Limits {
                budget: Duration::from_millis(300),
                before_final: Some(burn),
                ..Limits::default()
            },
        )
        .await
        .unwrap();
        assert!(found["matches"].as_array().unwrap().is_empty());
        assert!(reasons(&found).contains(&"time".to_owned()));
        assert_eq!(found["complete"], false);
        // The deterministic proof is above: the match was withheld and `time` was reported, which
        // a freshly granted budget could not do. Wall-clock is only a loose sanity bound, because a
        // loaded runner can stretch this test far beyond the 300 ms budget.
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the search did not return"
        );
    }

    #[tokio::test]
    async fn whole_serialized_response_is_capped_and_a_too_small_cap_is_a_typed_error() {
        let body = "int needle = 1;\n".repeat(10);
        let fx = Fx::new(&[("A.java", body.as_bytes())]);
        let full = fx.search("needle", None).await.unwrap();
        let size = serde_json::to_vec(&full).unwrap().len();
        // Allow the envelope plus roughly two hits: the rest is dropped and reported.
        let cap = size - 3 * 200;
        let capped = try_limits(
            &fx,
            "needle",
            Limits {
                max_output: cap,
                ..Limits::default()
            },
        )
        .await
        .unwrap();
        assert!(serde_json::to_vec(&capped).unwrap().len() <= cap);
        assert!(capped["matches"].as_array().unwrap().len() < 10);
        assert!(reasons(&capped).contains(&"output".to_owned()));
        assert_eq!(capped["complete"], false);
        let err = try_limits(
            &fx,
            "needle",
            Limits {
                max_output: 200,
                ..Limits::default()
            },
        )
        .await
        .unwrap_err();
        assert!(format!("{err:#}").contains("zarf"), "{err:#}");
    }
}

#[cfg(test)]
mod parent_pilot;
#[cfg(test)]
mod two_worker_pilot;
