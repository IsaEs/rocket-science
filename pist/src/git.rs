//! Yerel repo işlemleri: sürüm (tag/branch) listesi, canlı kopyası ve mevcut worktree'ler.
//! Kullanıcının reposuna yazan tek işlem `fetch`.

use crate::config::{err, Config, Sort, Versions};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Git'i başka repoya/config'e yönlendiren değişkenler. `GIT_SSH*`, `GIT_ASKPASS`, `GIT_SSL_*`,
/// proxy ve `GIT_TERMINAL_PROMPT` gibi ağ/erişim ayarları şirket ağında gerektiği için korunur.
fn redirects_git(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    matches!(
        name.as_str(),
        "GIT_DIR"
            | "GIT_WORK_TREE"
            | "GIT_INDEX_FILE"
            | "GIT_COMMON_DIR"
            | "GIT_OBJECT_DIRECTORY"
            | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
            | "GIT_NAMESPACE"
            | "GIT_CEILING_DIRECTORIES"
    ) || name.starts_with("GIT_CONFIG")
}

fn scrub_env(command: &mut Command, vars: impl Iterator<Item = std::ffi::OsString>) {
    for key in vars {
        if redirects_git(&key.to_string_lossy()) {
            command.env_remove(key);
        }
    }
}

// Cap direct Git children in this Pist process, including desktop commands,
// the runner and concurrent MCP/control requests. Not a system-wide limit:
// Git may itself start helpers and independent Pist processes are independent.
const GIT_PROCESS_LIMIT: usize = 4;
const GIT_QUEUE_LIMIT: Duration = Duration::from_secs(15);
struct GitSlots {
    active: Mutex<usize>,
    available: Condvar,
    limit: usize,
}
impl GitSlots {
    const fn new(limit: usize) -> Self {
        Self {
            active: Mutex::new(0),
            available: Condvar::new(),
            limit,
        }
    }
    fn acquire(&self, timeout: Duration) -> io::Result<GitSlot<'_>> {
        let active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let (mut active, _) = self
            .available
            .wait_timeout_while(active, timeout, |n| *n >= self.limit)
            .unwrap_or_else(|e| e.into_inner());
        if *active >= self.limit {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Git işlem sırası dolu; yeni işlem başlatılmadı",
            ));
        }
        *active += 1;
        Ok(GitSlot(self))
    }
}
struct GitSlot<'a>(&'a GitSlots);
impl Drop for GitSlot<'_> {
    fn drop(&mut self) {
        let mut active = self.0.active.lock().unwrap_or_else(|e| e.into_inner());
        *active -= 1;
        self.0.available.notify_one();
    }
}
static GIT_SLOTS: GitSlots = GitSlots::new(GIT_PROCESS_LIMIT);

fn git_failure(repo: &Path, operation: &OsStr, stderr: &str) -> io::Error {
    let stderr = mask_urls(stderr.trim());
    // Only the fixed subcommand, never arguments/URL/config/env contents.
    let op = match operation.to_str() {
        Some("fetch") => "fetch",
        Some("for-each-ref") => "for-each-ref",
        Some("rev-parse") => "rev-parse",
        Some("worktree") => "worktree",
        Some("clone") => "clone",
        Some("checkout") => "checkout",
        _ => "other",
    };
    if stderr.contains("Out of memory") && stderr.contains("wchar_t") {
        return err(format!(
            "git ({}): {} [Git {}: Windows bellek ayırma hatası; işlem başarısız. Git sürümünü ve Windows commit belleğini kontrol edin; otomatik tekrar yapılmadı.]",
            repo.display(), stderr, op
        ));
    }
    err(format!("git ({}): {}", repo.display(), stderr))
}

// Local observation is a scoped, cumulative budget, independent of the
// existing explicitly requested remote/start operations. Nested observations
// inherit the earlier deadline. No global Git environment is changed.
thread_local! { static LOCAL_OBSERVATION_DEADLINE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) }; }
const LOCAL_OBSERVATION_LIMIT: Duration = Duration::from_secs(5);
const LOCAL_OBSERVATION_OUTPUT: u64 = 8 * 1024 * 1024;
const LOCAL_RECORD_LIMIT: u64 = 4096;

pub(crate) fn local_observation<T>(work: impl FnOnce() -> T) -> T {
    struct Restore(Option<Instant>);
    impl Drop for Restore {
        fn drop(&mut self) {
            LOCAL_OBSERVATION_DEADLINE.with(|d| d.set(self.0));
        }
    }
    let previous = LOCAL_OBSERVATION_DEADLINE.with(|d| {
        let prior = d.get();
        d.set(prior.or_else(|| Some(Instant::now() + LOCAL_OBSERVATION_LIMIT)));
        prior
    });
    let _restore = Restore(previous);
    work()
}

fn local_deadline() -> Option<Instant> {
    LOCAL_OBSERVATION_DEADLINE.with(|d| d.get())
}

fn local_command(repo: &Path, args: &[&OsStr]) -> Command {
    let mut command = Command::new("git");
    command
        .args([
            "--no-replace-objects",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "credential.helper=",
            "-C",
        ])
        .arg(repo)
        .args(args);
    scrub_env(&mut command, std::env::vars_os().map(|(k, _)| k));
    command
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    crate::runner::hide_window(&mut command);
    command
}

/// Separate strict read-only runner. Pipes are capped and reader/writer joins
/// cannot extend the shared deadline even if a child retains a pipe.
fn local_git(repo: &Path, args: &[&OsStr], input: Option<Vec<u8>>) -> io::Result<String> {
    let failure = || err("yerel Git gözlemi tamamlanamadı");
    let deadline = local_deadline().ok_or_else(failure)?;
    let allowed = match args.first().and_then(|a| a.to_str()) {
        Some("rev-parse" | "status" | "ls-files" | "check-attr") => true,
        Some("worktree") => {
            args == [
                OsStr::new("worktree"),
                OsStr::new("list"),
                OsStr::new("--porcelain"),
            ]
        }
        Some("config") => {
            args == [
                OsStr::new("config"),
                OsStr::new("--null"),
                OsStr::new("--name-only"),
                OsStr::new("--list"),
            ]
        }
        _ => false,
    };
    if !allowed {
        return Err(failure());
    }
    let remaining = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(failure)
    };
    let _slot = GIT_SLOTS.acquire(remaining()?)?;
    remaining()?;
    local_capture(local_command(repo, args), deadline, input)
}

fn local_capture(
    mut command: Command,
    deadline: Instant,
    input: Option<Vec<u8>>,
) -> io::Result<String> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    let failure = || err("yerel Git gözlemi tamamlanamadı");
    let remaining = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(failure)
    };
    remaining()?;
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| failure())?;
    let read = |pipe: Box<dyn Read + Send>| {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = pipe
                .take(LOCAL_OBSERVATION_OUTPUT + 1)
                .read_to_end(&mut bytes)
                .and_then(|_| {
                    if bytes.len() as u64 > LOCAL_OBSERVATION_OUTPUT {
                        Err(err("yerel Git çıktı sınırı"))
                    } else {
                        Ok(bytes)
                    }
                });
            let _ = tx.send(result);
        });
        rx
    };
    let out = read(Box::new(child.stdout.take().expect("piped")));
    let errors = read(Box::new(child.stderr.take().expect("piped")));
    let writer = input.map(|bytes| {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let mut pipe = child.stdin.take().expect("piped");
        std::thread::spawn(move || {
            let result = pipe.write_all(&bytes);
            drop(pipe);
            let _ = tx.send(result);
        });
        rx
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                // Reap asynchronously: an OS wait cannot extend this deadline.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Err(failure());
            }
        }
    };
    if !status.success() {
        return Err(failure());
    }
    if let Some(writer) = writer {
        writer.recv_timeout(remaining()?).map_err(|_| failure())??;
    }
    let bytes = out.recv_timeout(remaining()?).map_err(|_| failure())??;
    errors.recv_timeout(remaining()?).map_err(|_| failure())??;
    remaining()?;
    String::from_utf8(bytes).map_err(|_| failure())
}

fn run(repo: &Path, args: &[&OsStr]) -> io::Result<String> {
    run_timeout(repo, args, None)
}

/// `limit` verilirse süre dolunca git öldürülür ve hata döner.
fn run_timeout(
    repo: &Path,
    args: &[&OsStr],
    limit: Option<std::time::Duration>,
) -> io::Result<String> {
    if local_deadline().is_some() {
        return local_git(repo, args, None);
    }
    use std::io::Read;
    use std::process::Stdio;
    let started = Instant::now();
    let _slot = GIT_SLOTS.acquire(limit.map_or(GIT_QUEUE_LIMIT, |d| d.min(GIT_QUEUE_LIMIT)))?;
    let limit = match limit {
        Some(total) => Some(
            total
                .checked_sub(started.elapsed())
                .filter(|d| !d.is_zero())
                .ok_or_else(|| {
                    err("Git işlem sırası beklerken süre doldu; yeni işlem başlatılmadı")
                })?,
        ),
        None => None,
    };
    let mut command = Command::new("git");
    // refs/replace ve grafts sahte commit geçmişi gösteremesin.
    command
        .arg("--no-replace-objects")
        .arg("-C")
        .arg(repo)
        .args(args);
    scrub_env(&mut command, std::env::vars_os().map(|(k, _)| k));
    // Pencereden çalışırken şifre sorusu cevapsız kalıp asılı durmasın.
    command.env("GIT_TERMINAL_PROMPT", "0");
    crate::runner::hide_window(&mut command);
    let failed = |e: io::Error| err(format!("git çalıştırılamadı: {e}"));
    let (status, stdout, stderr) = if let Some(limit) = limit {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        let read = |pipe: Box<dyn Read + Send>| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.take(OUTPUT_CAP).read_to_end(&mut buf);
                buf
            })
        };
        let out = read(Box::new(child.stdout.take().unwrap()));
        let errs = read(Box::new(child.stderr.take().unwrap()));
        let started = std::time::Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if started.elapsed() > limit {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err(format!(
                    "git ({}): {} sn içinde bitmedi, durduruldu",
                    repo.display(),
                    limit.as_secs()
                )));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        (
            status,
            out.join().unwrap_or_default(),
            errs.join().unwrap_or_default(),
        )
    } else {
        let output = command.output().map_err(failed)?;
        (output.status, output.stdout, output.stderr)
    };
    if status.success() {
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    } else {
        Err(git_failure(
            repo,
            args.first().copied().unwrap_or_else(|| OsStr::new("")),
            &String::from_utf8_lossy(&stderr),
        ))
    }
}

macro_rules! git {
    ($repo:expr, $($arg:expr),+) => {
        run($repo, &[$(AsRef::<OsStr>::as_ref($arg)),+])
    };
}

/// Git'e argüman olarak verilebilecek bir tag/branch adı mı?
pub fn is_ref(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(['-', '/', '.'])
        && !value.contains("..")
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./".contains(c))
}

/// Çalıştırılabilecek sürümler, zamana göre. `prefix` yoksa tag'ler ve ana branch'ler.
pub fn versions(repo: &Path, rules: &Versions) -> io::Result<Vec<String>> {
    let sort = match rules.sort {
        Sort::Newest => "--sort=-creatordate",
        Sort::Oldest => "--sort=creatordate",
    };
    let refs = git!(
        repo,
        "for-each-ref",
        sort,
        "--format=%(refname)",
        "refs/tags",
        "refs/heads",
        "refs/remotes/origin"
    )?;
    let prefix = rules.prefix.as_deref().map(|p| p.trim_end_matches('*'));
    let wanted = |name: &str, branch: bool| match prefix {
        Some(prefix) => name.starts_with(prefix),
        None => {
            !branch || matches!(name, "main" | "master" | "develop") || name.starts_with("release")
        }
    };
    let remote: BTreeSet<&str> = refs
        .lines()
        .filter_map(|r| r.strip_prefix("refs/remotes/origin/"))
        .collect();
    let found = refs.lines().filter_map(|full| {
        if let Some(tag) = full.strip_prefix("refs/tags/") {
            wanted(tag, false).then(|| tag.to_string())
        } else if let Some(branch) = full.strip_prefix("refs/heads/") {
            // origin'deki karşılığı varsa o gösterilir: yerel kopya eski kalmış olabilir.
            (wanted(branch, true) && !remote.contains(branch)).then(|| branch.to_string())
        } else {
            let branch = full.strip_prefix("refs/remotes/origin/")?;
            (branch != "HEAD" && wanted(branch, true)).then(|| format!("origin/{branch}"))
        }
    });
    Ok(found.filter(|r| is_ref(r)).collect())
}

pub fn commit(repo: &Path, reference: &str) -> io::Result<String> {
    if !is_ref(reference) {
        return Err(err(format!("geçersiz sürüm adı: {reference}")));
    }
    let spec = format!("{reference}^{{commit}}");
    git!(repo, "rev-parse", "--verify", &spec)
        .map(|out| out.trim().to_string())
        .map_err(|_| err(format!("'{reference}' bu repoda yok: {}", repo.display())))
}

/// Read-only bounded resolution for a UI preview (not a start check).
pub(crate) fn preview_commit(repo: &Path, reference: &str) -> Option<String> {
    local_observation(|| preview_commit_inner(repo, reference))
}

fn preview_commit_inner(repo: &Path, reference: &str) -> Option<String> {
    if !is_ref(reference) {
        return None;
    }
    let root = run_timeout(
        repo,
        &[OsStr::new("rev-parse"), OsStr::new("--show-toplevel")],
        Some(Duration::from_secs(3)),
    )
    .ok()?;
    if Path::new(root.trim()).canonicalize().ok()? != repo.canonicalize().ok()? {
        return None;
    }
    let spec = format!("{reference}^{{commit}}");
    let args = [
        OsStr::new("rev-parse"),
        OsStr::new("--verify"),
        OsStr::new(&spec),
    ];
    let sha = run_timeout(repo, &args, Some(Duration::from_secs(3)))
        .ok()?
        .trim()
        .to_owned();
    valid_commit_id(&sha).then_some(sha)
}

pub fn fetch(repo: &Path) -> io::Result<()> {
    git!(repo, "fetch", "--tags", "--quiet").map(drop)
}

/// Canlı sürümü build etmek için ayrı bir klon açar; nesneler repodan paylaşılır ve
/// kullanıcının worktree listesine bir şey eklenmez.
pub fn clone_at(repo: &Path, dir: &Path, commit: &str) -> io::Result<()> {
    // Yarıda kalan kopya hazır sayılmasın: yana klonla, bitince adını ver.
    let part = dir.with_extension("part");
    if part.exists() {
        std::fs::remove_dir_all(&part)?;
    }
    git!(
        repo,
        "clone",
        "--quiet",
        "--no-checkout",
        "--shared",
        ".",
        &part
    )?;
    git!(&part, "checkout", "--quiet", "--detach", commit)?;
    std::fs::rename(&part, dir)
}

/// (klasör, branch) listesi; branch'siz olanlar atlanır.
fn worktrees(repo: &Path) -> io::Result<Vec<(PathBuf, String)>> {
    let list = git!(repo, "worktree", "list", "--porcelain")?;
    let mut found = Vec::new();
    let mut path = None;
    for line in list.lines() {
        if let Some(value) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(value));
        } else if let Some(branch) = line.strip_prefix("branch refs/heads/") {
            if let Some(path) = path.take() {
                found.push((path, branch.to_string()));
            }
        }
    }
    Ok(found)
}

/// Snapshot of the actual checkout, not an artifact or deployment attestation.
/// Read-only, bounded Git commands; a non-repository/nested path is unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckoutObservation {
    pub commit: String,
    pub branch: Option<String>,
    pub dirty: bool,
    pub common: PathBuf,
}

pub(crate) fn observe_checkout(dir: &Path) -> Option<CheckoutObservation> {
    local_observation(|| observe_checkout_inner(dir))
}

fn observe_checkout_inner(dir: &Path) -> Option<CheckoutObservation> {
    let query = |args: &[&str]| {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        run_timeout(dir, &args, Some(Duration::from_secs(3))).ok()
    };
    let root_common = query(&["rev-parse", "--show-toplevel", "--git-common-dir"])?;
    let mut paths = root_common.lines();
    let root = paths.next()?;
    let common = dir.join(paths.next()?).canonicalize().ok()?;
    if paths.next().is_some() || Path::new(root).canonicalize().ok()? != dir.canonicalize().ok()? {
        return None;
    }
    // Git status may execute configured clean/process filters or recurse into
    // submodules. Refuse unsupported observations rather than misstate clean.
    // Check attributes only for tracked paths when a filter is configured;
    // unused global LFS filter configuration is not itself a reason to refuse.
    let names = query(&["config", "--null", "--name-only", "--list"])?;
    let filters = names.split('\0').any(|key| {
        let key = key.to_ascii_lowercase();
        key.starts_with("filter.") && (key.ends_with(".clean") || key.ends_with(".process"))
    });
    let entries = query(&["ls-files", "--stage", "-z"])?;
    let mut check_paths = Vec::new();
    let mut count = 0;
    for entry in entries.split('\0').filter(|e| !e.is_empty()) {
        let (metadata, path) = entry.split_once('\t')?;
        if metadata.starts_with("160000 ") {
            return None;
        }
        if filters {
            check_paths.extend_from_slice(path.as_bytes());
            check_paths.push(0);
            count += 1;
        }
    }
    if filters && count > 0 {
        let attrs = local_git(
            dir,
            &[
                OsStr::new("check-attr"),
                OsStr::new("-z"),
                OsStr::new("--stdin"),
                OsStr::new("filter"),
            ],
            Some(check_paths),
        )
        .ok()?;
        let fields: Vec<_> = attrs.split_terminator('\0').collect();
        if fields.len() != count * 3
            || fields.as_chunks::<3>().0.iter().any(|triple| {
                triple[1] != "filter" || !matches!(triple[2], "unspecified" | "unset")
            })
        {
            return None;
        }
    }
    let status = query(&[
        "status",
        "--porcelain=v2",
        "--branch",
        "--untracked-files=normal",
        "--ignore-submodules=all",
        "--no-renames",
        "-z",
    ])?;
    let mut commit = None;
    let mut branch = None;
    let mut saw_head = false;
    let mut dirty = false;
    for item in status.split('\0').filter(|s| !s.is_empty()) {
        if let Some(value) = item.strip_prefix("# branch.oid ") {
            if !valid_commit_id(value) {
                return None;
            }
            commit = Some(value.to_string());
        } else if let Some(value) = item.strip_prefix("# branch.head ") {
            saw_head = true;
            if value != "(detached)" {
                branch = Some(value.to_string());
            }
        } else if !item.starts_with("# ") {
            dirty = true;
        }
    }
    if !saw_head || local_deadline().is_some_and(|d| Instant::now() >= d) {
        return None;
    }
    Some(CheckoutObservation {
        commit: commit?,
        branch,
        dirty,
        common,
    })
}

pub(crate) fn valid_commit_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn current_branch(dir: &Path) -> Option<String> {
    let name = git!(dir, "rev-parse", "--abbrev-ref", "HEAD").ok()?;
    Some(name.trim().to_string())
}

/// "PROJ-12", "feature/PROJ-12-sepet" içinde geçer ama "feature/PROJ-123" içinde geçmez.
fn mentions(branch: &str, profile: &str) -> bool {
    let (branch, profile) = (branch.to_lowercase(), profile.to_lowercase());
    branch.match_indices(&profile).any(|(at, found)| {
        let before = branch[..at].chars().next_back();
        let after = branch[at + found.len()..].chars().next();
        ![before, after]
            .iter()
            .any(|c| c.is_some_and(char::is_alphanumeric))
    })
}

/// Resolve one authorized worktree for a profile/service. An unbound existing
/// folder is never implicitly treated as a legacy profile.
pub fn feature_dir(
    config: &Config,
    profile: &str,
    id: &str,
    repo: &Path,
) -> io::Result<Option<PathBuf>> {
    feature_dir_expect(config, profile, id, repo, None)
}

fn path_present(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[derive(Debug)]
struct UnboundWorktree(String);
impl std::fmt::Display for UnboundWorktree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for UnboundWorktree {}

pub fn is_unbound_error(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<UnboundWorktree>())
}

fn unbound_error(profile: &str, id: &str, adoptable: bool) -> io::Error {
    if !adoptable {
        // The conventional folder is absent, so selected adoption has nothing
        // to inspect. Untyped on purpose: the UI must not offer a dead-end button.
        return err(format!(
            "{profile}/{id}: worktree branch kaydı yok ve geleneksel klasör yok; başka bir worktree otomatik seçilmedi. Katı doğrulama için `pist worktree --from <SHA> --origin-url <URL> --branch <branch>` kullanın."
        ));
    }
    io::Error::other(UnboundWorktree(format!(
        "{profile}/{id}: worktree branch kaydı yok; seçili worktree doğrulanmalı. CLI: `pist worktree-adopt --target {profile}/{id}`, ardından `--only {profile}/{id}=<branch> --confirm`. Katı doğrulama için `pist worktree --from <SHA> --origin-url <URL> --branch <branch>` kullanın."
    )))
}

pub fn feature_dir_expect(
    config: &Config,
    profile: &str,
    id: &str,
    repo: &Path,
    expected: Option<&str>,
) -> io::Result<Option<PathBuf>> {
    let conventional = config.worktree(profile, id);
    let bound = bound_branch(config, profile, id)?;
    let legacy = config.legacy_tree(profile, id);
    if let Some(branch) = bound.as_deref() {
        if legacy.is_some() {
            return Err(err(format!(
                "{profile}/{id}: bağlı branch ve legacy tanımı çelişiyor; kullanılmadı"
            )));
        }
        if !conventional.is_dir() {
            return Err(err(format!(
                "{id}: bağlı/beklenen worktree yok ({}); fallback yapılmadı",
                conventional.display()
            )));
        }
        if let Some(expected) = expected.filter(|e| *e != branch) {
            return Err(err(format!(
                "{id}: bağlı branch '{branch}', istenen '{expected}'; kullanılmadı"
            )));
        }
        let common = common_dir(repo)?;
        confine(config, repo, &conventional, &common)
            .map_err(|e| err(format!("{e}; kullanılmadı")))?;
        verify_registered(repo, &conventional, branch, id)?;
        return Ok(Some(conventional));
    }
    if let Some(legacy) = legacy {
        if expected.is_some_and(|e| e != legacy.branch) {
            return Err(err(format!(
                "{profile}/{id}: legacy branch beklentiyle uyuşmuyor; kullanılmadı"
            )));
        }
        if path_present(&conventional)?
            && conventional.canonicalize()? != legacy.path.canonicalize()?
        {
            return Err(err(format!(
                "{profile}/{id}: geleneksel yol ve açık legacy yol çakışıyor; kullanılmadı"
            )));
        }
        verify_registered(repo, &legacy.path, &legacy.branch, id)?;
        return Ok(Some(legacy.path.clone()));
    }
    // A caller-supplied expectation is additional evidence, not authorization
    // to run an unbound candidate. A prior managed record cannot silently
    // become legacy if both of its markers disappear.
    let present = path_present(&conventional)?;
    if expected.is_some() || present {
        // Adoption inspects only the conventional folder; offer it only if it exists.
        return Err(unbound_error(profile, id, present));
    }
    if !repo.is_dir() {
        return Ok(None);
    }
    // A heuristic is used only to report a possible unbound candidate, never
    // to select one for read/build/run or silently adopt it.
    if worktrees(repo)?
        .into_iter()
        .any(|(dir, branch)| mentions(&branch, profile) && dir.is_dir())
    {
        return Err(unbound_error(profile, id, false));
    }
    Ok(None)
}

/// The two exact branch records live alongside the worktree and in the common
/// Git directory. A surviving record keeps the binding; no records requires
/// explicit legacy authorization or strict adoption.
fn binding_path(config: &Config, profile: &str, id: &str) -> PathBuf {
    config
        .worktree(profile, id)
        .with_file_name(format!(".branch-{id}"))
}

fn common_binding_path(config: &Config, profile: &str, id: &str) -> io::Result<PathBuf> {
    let parent = common_dir(&config.repo(id))?.join("pist-bindings");
    match std::fs::symlink_metadata(&parent) {
        Ok(m) if !m.is_dir() => return Err(err("pist-bindings düzenli bir dizin değil")),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    Ok(parent.join(format!("{profile}--{id}")))
}

/// Kaydı geçici dosyaya yazıp yerine taşır (rename): hedef bir symlink/hardlink ise onun
/// işaret ettiği dosyaya yazılmaz, bağlantının kendisi değiştirilir; yarım yazım görünmez.
fn write_atomic(path: &Path, branch: &str) -> io::Result<()> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(err(format!(
            "{} bir klasör; kayıt yazılamaz",
            path.display()
        )));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(format!("{branch}\n").as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&temp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

fn write_binding(config: &Config, profile: &str, id: &str, branch: &str) -> io::Result<()> {
    write_atomic(&common_binding_path(config, profile, id)?, branch)?;
    write_atomic(&binding_path(config, profile, id), branch)
}

fn remove_binding(config: &Config, profile: &str, id: &str) {
    let _ = std::fs::remove_file(binding_path(config, profile, id));
    if let Ok(path) = common_binding_path(config, profile, id) {
        let _ = std::fs::remove_file(path);
    }
}

/// Bir kayıt dosyası: `None` yalnız "yok" kesinse; düzenli dosya değilse veya okunamıyorsa hata.
fn read_record(path: &Path) -> io::Result<Option<String>> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(m) if !m.is_file() => Err(err(format!(
            "branch kaydı düzenli dosya değil: {}",
            path.display()
        ))),
        Ok(m) if local_deadline().is_some() => {
            use std::io::Read;
            if m.len() > LOCAL_RECORD_LIMIT || local_deadline().is_some_and(|d| Instant::now() >= d)
            {
                return Err(err("branch kaydı yerel gözlem sınırını aşıyor"));
            }
            let mut bytes = Vec::new();
            std::fs::File::open(path)?
                .take(LOCAL_RECORD_LIMIT + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > LOCAL_RECORD_LIMIT {
                return Err(err("branch kaydı yerel gözlem sınırını aşıyor"));
            }
            Ok(Some(
                String::from_utf8(bytes)
                    .map_err(io::Error::other)?
                    .trim()
                    .to_string(),
            ))
        }
        Ok(_) => Ok(Some(std::fs::read_to_string(path)?.trim().to_string())),
    }
}

/// Profil/servis için bağlı branch. `Ok(None)` = hiç bağlanmamış. İki kayıttan biri varsa
/// bağlıdır; ikisi de varsa aynı olmalı; okunamayan kayıt hatadır (kapalı başarısızlık).
fn bound_branch(config: &Config, profile: &str, id: &str) -> io::Result<Option<String>> {
    let side = read_record(&binding_path(config, profile, id))?;
    let common = match common_binding_path(config, profile, id) {
        Ok(path) => read_record(&path)?,
        Err(_) if !path_present(&config.repo(id))? => None,
        Err(e) => return Err(e),
    };
    match (side, common) {
        (None, None) => Ok(None),
        (Some(a), None) | (None, Some(a)) => Ok(Some(a)),
        (Some(a), Some(b)) if a == b => Ok(Some(a)),
        (Some(a), Some(b)) => Err(err(format!(
            "{id}: branch kayıtları çelişiyor ('{a}' ve '{b}'); kullanılmadı"
        ))),
    }
}

/// Kayıt var mı? Okunamayan/çelişen kayıt "var" sayılır (kapalı başarısızlık).
fn has_binding(config: &Config, profile: &str, id: &str) -> bool {
    !matches!(bound_branch(config, profile, id), Ok(None))
}

/// Verify the actual filesystem worktree, repository identity and current branch.
/// Stale Git registration alone is not sufficient.
fn verify_registered(repo: &Path, dir: &Path, expected: &str, id: &str) -> io::Result<()> {
    if !repo.join(".git").exists()
        || !dir.is_dir()
        || std::fs::symlink_metadata(dir)?.file_type().is_symlink()
    {
        return Err(err(format!(
            "{id}: repo/worktree doğrulanamadı; kullanılmadı"
        )));
    }
    if dir.canonicalize()? == repo.canonicalize()? {
        return Err(err(format!(
            "{id}: ana repo çalışma alanı olarak kullanılamaz"
        )));
    }
    let Some(current) = registered(repo, dir)? else {
        return Err(err(format!(
            "{id}: {} bu reponun kayıtlı worktree'si değil; kullanılmadı",
            dir.display()
        )));
    };
    if common_dir(dir)? != common_dir(repo)? {
        return Err(err(format!(
            "{id}: {} bu reponun git dizinine bağlı değil; kullanılmadı",
            dir.display()
        )));
    }
    let actual = current_branch(dir).unwrap_or_default();
    if actual != current || actual != expected {
        return Err(err(format!(
            "{id}: {} fiilen '{actual}' branch'inde, beklenen '{expected}'; kullanılmadı",
            dir.display()
        )));
    }
    Ok(())
}

/// `pist worktree` sonucu.
#[derive(Debug, serde::Serialize)]
pub struct Prepared {
    pub dir: PathBuf,
    pub branch: String,
    /// "found": zaten vardı, "existing": var olan branch açıldı, "new": yeni branch.
    pub how: &'static str,
    /// Worktree'nin HEAD commit'i.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Sessizce geçilen sorun (ör. fetch başarısız, yereldeki eski ref'ten açıldı).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Var olan worktree'de commit edilmemiş değişiklik var (katı mod; dokunulmaz).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dirty: bool,
}

fn head(dir: &Path) -> Option<String> {
    git!(dir, "rev-parse", "HEAD")
        .ok()
        .map(|s| s.trim().to_string())
}

/// Profil için servisin (veya kütüphanenin) worktree'sini `.worktrees/<profil>/<ad>` altına
/// açar. Adında profil geçen bir branch varsa (yerelde veya origin'de) o kullanılır, yoksa
/// base'ten `[worktree] branch` adıyla yeni branch açılır. Zaten varsa dokunmaz.
pub fn prepare(config: &Config, profile: &str, id: &str) -> io::Result<Prepared> {
    let repo = config.repo(id);
    if !repo.is_dir() {
        return Err(err(format!("repo yok: {}", repo.display())));
    }
    let _lock = RepoLock::acquire(&repo)?;
    if let Some(dir) = feature_dir(config, profile, id, &repo)? {
        let branch = current_branch(&dir).unwrap_or_default();
        let commit = head(&dir);
        return Ok(Prepared {
            dir,
            branch,
            how: "found",
            commit,
            warning: None,
            dirty: false,
        });
    }
    if !repo.is_dir() {
        return Err(err(format!("repo yok: {}", repo.display())));
    }
    // Uzaktaki branch'ler ve güncel base için; ağ yoksa yereldekilerle devam edilir.
    let warning = git!(&repo, "fetch", "--quiet", "origin")
        .err()
        .map(|e| format!("fetch başarısız, yereldeki ref'lerle devam edildi (eski olabilir): {e}"));
    let dir = config.worktree(profile, id);
    let common = common_dir(&repo)?;
    confine(config, &repo, &dir, &common)?;
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let refs = git!(
        &repo,
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes/origin"
    )?;
    let mut local = BTreeSet::new();
    let mut names = BTreeSet::new();
    for full in refs.lines() {
        let (name, is_local) = match full.strip_prefix("refs/heads/") {
            Some(name) => (name, true),
            None => match full.strip_prefix("refs/remotes/origin/") {
                Some(name) => (name, false),
                None => continue,
            },
        };
        if name != "HEAD" && mentions(name, profile) && is_ref(name) {
            names.insert(name.to_string());
            if is_local {
                local.insert(name.to_string());
            }
        }
    }
    if names.len() > 1 {
        return Err(err(format!(
            "{id}: adında '{profile}' geçen birden fazla branch var: {names:?}; birini silin veya worktree'yi elle açın"
        )));
    }
    let (branch, how) = match names.pop_first() {
        Some(name) if local.contains(&name) => {
            git!(&repo, "worktree", "add", "--quiet", &dir, &name)?;
            (name, "existing")
        }
        Some(name) => {
            let remote = format!("origin/{name}");
            git!(&repo, "worktree", "add", "--quiet", "--track", "-b", &name, &dir, &remote)?;
            (name, "existing")
        }
        None => {
            let name = config.branch(profile);
            let base = match config.base(id) {
                Some(base) => base.to_string(),
                None => default_base(&repo),
            };
            for value in [&name, &base] {
                if !is_ref(value) {
                    return Err(err(format!("geçersiz branch adı: {value}")));
                }
            }
            git!(
                &repo,
                "worktree",
                "add",
                "--quiet",
                "--no-track",
                "-b",
                &name,
                &dir,
                &base
            )?;
            (name, "new")
        }
    };
    confine(config, &repo, &dir, &common)?;
    verify_registered(&repo, &dir, &branch, id)?;
    let commit = head(&dir);
    if commit.is_none() {
        return Err(err("yeni worktree HEAD doğrulanamadı"));
    }
    write_binding(config, profile, id, &branch)?;
    Ok(Prepared {
        dir,
        branch,
        how,
        commit,
        warning,
        dirty: false,
    })
}

/// Metindeki `scheme://kullanıcı:parola@host` kalıplarından kimlik bilgisini siler.
pub fn mask_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || "/'\"".contains(c))
            .unwrap_or(tail.len());
        let authority = &tail[..end];
        out.push_str(
            authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host),
        );
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Tam commit SHA'sı mı (40 veya 64 onaltılık hane)?
fn is_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.chars().all(|c| c.is_ascii_hexdigit())
}

/// Base yazılmadıysa origin'in varsayılan branch'i, o da yoksa repodaki açık hal.
fn default_base(repo: &Path) -> String {
    let remote = git!(repo, "rev-parse", "--verify", "--quiet", "origin/HEAD");
    if remote.is_ok() {
        "origin/HEAD"
    } else {
        "HEAD"
    }
    .to_string()
}

/// URL'deki `kullanıcı:parola@` kısmını atar: karşılaştırmayı bozmasın, mesajlara sızmasın.
pub fn strip_userinfo(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let rest = rest.split(['?', '#']).next().unwrap_or(rest);
            let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
            let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            if path.is_empty() && !rest.contains('/') {
                format!("{scheme}://{host}")
            } else {
                format!("{scheme}://{host}/{path}")
            }
        }
        None => url.to_string(),
    }
}

fn common_dir(repo: &Path) -> io::Result<PathBuf> {
    let out = git!(repo, "rev-parse", "--git-common-dir")?;
    repo.join(out.trim()).canonicalize()
}

/// Worktree yolu çalışma alanının içinde kalmalı: ara klasörlerden hiçbiri symlink olamaz,
/// var olan klasör kanonik olarak çalışma alanında ve aynı common git dizinine bağlı olmalı.
fn confine(config: &Config, repo: &Path, dir: &Path, common: &Path) -> io::Result<()> {
    for ancestor in dir.ancestors() {
        if !ancestor.starts_with(&config.workspace) {
            break;
        }
        if std::fs::symlink_metadata(ancestor).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(err(format!(
                "{} bir symlink; katı mod bağlantılı yolları izlemez",
                ancestor.display()
            )));
        }
    }
    if dir.exists() {
        let root = config.workspace.canonicalize()?;
        if !dir.canonicalize()?.starts_with(&root) {
            return Err(err(format!(
                "{} çalışma alanının dışına çözülüyor",
                dir.display()
            )));
        }
        if common_dir(dir)? != *common {
            return Err(err(format!(
                "{} bu reponun git dizinine bağlı değil ({})",
                dir.display(),
                repo.display()
            )));
        }
    }
    Ok(())
}

/// `worktree-adopt` listesindeki bir satır. `skip` doluysa kaydedilemez ve nedeni yazılıdır.
#[derive(Debug, serde::Serialize)]
pub struct Unbound {
    pub profile: String,
    pub service: String,
    pub path: PathBuf,
    pub branch: Option<String>,
    pub repository: Option<String>,
    pub dirty: bool,
    pub skip: Option<String>,
}

fn plain_name(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(['.', '-'])
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// Tek aday için yalnız-okuma denetimi (yerel katı kontrollerin ağsız alt kümesi): servis
/// ayarda, repo var, `info/grafts` yok, yol symlink'siz ve aynı git dizininde, repo'nun kayıtlı
/// (detached olmayan) worktree'si, geçerli branch adı. Hiçbir şey yazmaz/taşımaz.
fn inspect_unbound(config: &Config, profile: &str, id: &str) -> Unbound {
    let dir = config.worktree(profile, id);
    let mut row = Unbound {
        profile: profile.into(),
        service: id.into(),
        path: dir.clone(),
        branch: None,
        repository: None,
        dirty: false,
        skip: None,
    };
    let fail = |row: &mut Unbound, why: String| {
        row.skip = Some(why);
    };
    let repo = config.repo(id);
    if !repo.is_dir() {
        fail(&mut row, format!("repo yok: {}", repo.display()));
        return row;
    }
    let result = (|| -> io::Result<()> {
        let common = common_dir(&repo)?;
        if common.join("info/grafts").exists() {
            return Err(err("info/grafts var"));
        }
        confine(config, &repo, &dir, &common)?;
        if std::fs::symlink_metadata(&dir)?.file_type().is_symlink() {
            return Err(err("klasör bir symlink"));
        }
        if dir.canonicalize()? == repo.canonicalize()? {
            return Err(err("ana repo çalışma alanı olamaz"));
        }
        let Some(branch) = registered(&repo, &dir)? else {
            return Err(err(
                "bu reponun kayıtlı worktree'si değil veya detached HEAD",
            ));
        };
        if !is_ref(&branch) || branch.starts_with("refs/") {
            return Err(err(format!("geçersiz branch adı: {branch}")));
        }
        row.branch = Some(branch);
        row.repository = git!(&repo, "remote", "get-url", "origin")
            .ok()
            .map(|u| strip_userinfo(u.trim()));
        row.dirty = !git!(&dir, "--no-optional-locks", "status", "--porcelain")?
            .trim()
            .is_empty();
        Ok(())
    })();
    if let Err(e) = result {
        row.skip = Some(mask_urls(&e.to_string()));
    }
    row
}

/// Inspect only the explicitly selected target. No workspace enumeration and no
/// fallback to a similarly named branch or another repository.
pub fn selected_unbound(config: &Config, profile: &str, id: &str) -> io::Result<Unbound> {
    if !plain_name(profile) || !plain_name(id) {
        return Err(err("geçersiz profil/servis"));
    }
    if !config.services.contains_key(id) && !config.libs.contains_key(id) {
        return Err(err(format!("{id}: pist.toml'da tanımlı değil")));
    }
    if config.legacy_tree(profile, id).is_some() || bound_branch(config, profile, id)?.is_some() {
        return Err(err(format!(
            "{profile}/{id}: zaten kayıtlı veya açık legacy tanımı var"
        )));
    }
    let row = inspect_unbound(config, profile, id);
    if let Some(why) = &row.skip {
        return Err(err(format!("{profile}/{id}: {why}")));
    }
    Ok(row)
}

/// Kaydı olmayan (iki kayıt da yok, açık legacy tanımı yok) tüm `.worktrees/<profil>/<servis>`
/// klasörlerini listeler. Hiçbir şey değiştirmez; anlaşılmayanlar nedenle birlikte atlanır.
pub fn list_unbound(config: &Config) -> io::Result<Vec<Unbound>> {
    let root = config.workspace.join(".worktrees");
    let mut rows = Vec::new();
    let Ok(profiles) = std::fs::read_dir(&root) else {
        return Ok(rows);
    };
    let mut profiles: Vec<_> = profiles.filter_map(Result::ok).collect();
    profiles.sort_by_key(|e| e.file_name());
    for profile in profiles {
        let Some(pname) = profile.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let ppath = profile.path();
        if !plain_name(&pname) || !std::fs::symlink_metadata(&ppath).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let mut entries: Vec<_> = std::fs::read_dir(&ppath)?.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let Some(id) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if id.starts_with('.') {
                continue; // `.branch-<servis>` kayıtları
            }
            let is_dir = std::fs::symlink_metadata(entry.path()).is_ok_and(|m| m.is_dir());
            let known = config.services.contains_key(&id) || config.libs.contains_key(&id);
            if !is_dir || !known || !plain_name(&id) {
                rows.push(Unbound {
                    profile: pname.clone(),
                    service: id,
                    path: entry.path(),
                    branch: None,
                    repository: None,
                    dirty: false,
                    skip: Some(
                        if known && !is_dir {
                            "klasör değil (symlink olabilir)"
                        } else {
                            "pist.toml'da servis/kütüphane olarak tanımlı değil"
                        }
                        .into(),
                    ),
                });
                continue;
            }
            match bound_branch(config, &pname, &id) {
                Ok(Some(_)) => continue, // zaten kayıtlı
                Err(e) => {
                    rows.push(Unbound {
                        profile: pname.clone(),
                        service: id.clone(),
                        path: entry.path(),
                        branch: None,
                        repository: None,
                        dirty: false,
                        skip: Some(mask_urls(&e.to_string())),
                    });
                    continue;
                }
                Ok(None) => {}
            }
            if config.legacy_tree(&pname, &id).is_some() {
                continue; // açık legacy tanımı zaten yetkilendiriyor
            }
            rows.push(inspect_unbound(config, &pname, &id));
        }
    }
    Ok(rows)
}

pub fn selected_unbound_row(config: &Config, profile: &str, id: &str) -> Unbound {
    selected_unbound(config, profile, id).unwrap_or_else(|e| Unbound {
        profile: profile.to_string(),
        service: id.to_string(),
        path: config.worktree(profile, id),
        branch: None,
        repository: None,
        dirty: false,
        skip: Some(mask_urls(&e.to_string())),
    })
}

/// Gösterilen listenin kısa kodu (yol, branch ve atlanma durumuna göre). `--all` bu kodu ister:
/// liste değiştiyse kod değişir ve toplu kayıt reddedilir.
pub fn list_code(rows: &[Unbound]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for r in rows {
        hash.update(format!(
            "{}/{}|{}|{}|{}\n",
            r.profile,
            r.service,
            r.path.display(),
            r.branch.as_deref().unwrap_or(""),
            r.skip.is_some()
        ));
    }
    hash.finalize()
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Geri alma doğrulanamadığında hata metninde geçen işaret (JSON çıktısı bunu ayrıştırır).
pub const ROLLBACK_INCOMPLETE: &str = "GERİ ALMA TAMAMLANAMADI";

#[cfg(test)]
thread_local! {
    /// Yalnız testler: 1 = yazma sonrası doğrulama hatası, 2 = ayrıca yan kaydın silinmesi başarısız.
    static FAULT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// Seçilen kayıtsız worktree'nin branch'ini kaydeder. Taze yeniden denetim yapılır: branch,
/// kullanıcının listede gördüğüyle aynı olmalı; kayıt yazıldıktan sonra HEAD ve branch
/// değişmemiş olmalı, aksi halde kayıt geri alınır. Worktree'ye dokunulmaz, taşınmaz.
pub fn adopt_unbound(
    config: &Config,
    profile: &str,
    id: &str,
    branch: &str,
) -> io::Result<Unbound> {
    adopt_unbound_checked(config, profile, id, branch, None)
}

/// Desktop confirmation binds the exact inspected path and masked repository too.
/// Re-check under the existing repo lock; no launch or checkout is performed here.
pub fn adopt_unbound_checked(
    config: &Config,
    profile: &str,
    id: &str,
    branch: &str,
    expected: Option<(&Path, Option<&str>)>,
) -> io::Result<Unbound> {
    if !plain_name(profile) || !plain_name(id) {
        return Err(err(format!("{profile}/{id}: geçersiz ad; kaydedilmedi")));
    }
    if !config.services.contains_key(id) && !config.libs.contains_key(id) {
        return Err(err(format!(
            "{profile}/{id}: '{id}' pist.toml'da servis/kütüphane olarak tanımlı değil; kaydedilmedi"
        )));
    }
    let repo = config.repo(id);
    if !repo.is_dir() {
        return Err(err(format!("{id}: repo yok: {}", repo.display())));
    }
    let _lock = RepoLock::acquire(&repo)?;
    if config.legacy_tree(profile, id).is_some() {
        return Err(err(format!(
            "{profile}/{id}: açık legacy tanımı var; kaydedilmedi"
        )));
    }
    if bound_branch(config, profile, id)?.is_some() {
        return Err(err(format!(
            "{profile}/{id}: zaten kayıtlı; değiştirilmedi"
        )));
    }
    let row = inspect_unbound(config, profile, id);
    if let Some(why) = &row.skip {
        return Err(err(format!("{profile}/{id}: atlandı: {why}")));
    }
    if row.branch.as_deref() != Some(branch) {
        return Err(err(format!(
            "{profile}/{id}: gerçek branch '{}', istenen '{branch}'; kaydedilmedi",
            row.branch.as_deref().unwrap_or("?")
        )));
    }
    if let Some((path, repository)) = expected {
        if row.path != path || row.repository.as_deref() != repository {
            return Err(err(format!(
                "{profile}/{id}: yol veya repo değişti; yeniden doğrula"
            )));
        }
    }
    // Yazmadan önce: pozitif HEAD kanıtı ve iki kayıt yolu (biri hesaplanamıyorsa hiç yazılmaz).
    let Some(before) = head(&row.path) else {
        return Err(err(format!("{profile}/{id}: HEAD okunamadı; kaydedilmedi")));
    };
    let side = binding_path(config, profile, id);
    let common = common_binding_path(config, profile, id).map_err(|e| {
        err(format!(
            "{profile}/{id}: ortak kayıt yolu belirlenemedi; kaydedilmedi: {e}"
        ))
    })?;
    // Tam yakalanan yollar yazılır, doğrulanır ve temizlenir (yol bir daha hesaplanmaz).
    let written = write_atomic(&common, branch).and_then(|()| write_atomic(&side, branch));
    // Yazma sonrası tam doğrulama: HEAD aynı (pozitif), branch aynı, iki kayıt tam branch adı.
    let checked = written
        .map_err(|e| format!("kayıt yazılamadı: {e}"))
        .and_then(|()| {
            #[cfg(test)]
            if FAULT.with(std::cell::Cell::get) >= 1 {
                return Err("sınama: yazma sonrası doğrulama hatası".to_string());
            }
            let after = head(&row.path).ok_or("HEAD sonradan okunamadı")?;
            if after != before {
                return Err("kayıt sırasında HEAD değişti".to_string());
            }
            match registered(&repo, &row.path) {
                Ok(Some(b)) if b == branch => {}
                Ok(other) => {
                    return Err(format!(
                        "kayıt sırasında worktree branch'i değişti ({other:?})"
                    ))
                }
                Err(e) => return Err(format!("worktree yeniden doğrulanamadı: {e}")),
            }
            for path in [&side, &common] {
                match read_record(path) {
                    Ok(Some(v)) if v == branch => {}
                    other => {
                        return Err(format!(
                            "kayıt doğrulanamadı: {} ({other:?})",
                            path.display()
                        ))
                    }
                }
            }
            Ok(())
        });
    if let Err(why) = checked {
        // Geri alma: iki kaydı da sil, sonra yok olduklarını okuyarak kanıtla.
        let mut left = Vec::new();
        for path in [&side, &common] {
            #[cfg(test)]
            if FAULT.with(std::cell::Cell::get) == 2 && *path == side {
                // sınama: silme başarısız
            } else {
                let _ = std::fs::remove_file(path);
            }
            #[cfg(not(test))]
            let _ = std::fs::remove_file(path);
            match read_record(path) {
                Ok(None) => {}
                Ok(Some(_)) => left.push(format!("{} (kalan kayıt)", path.display())),
                Err(e) => left.push(format!("{} (durum bilinmiyor: {e})", path.display())),
            }
        }
        return Err(err(if left.is_empty() {
            format!("{profile}/{id}: {why}; iki kayıt da silindi (doğrulandı)")
        } else {
            format!(
                "{profile}/{id}: {why}; {ROLLBACK_INCOMPLETE}, elle kontrol edin: {}",
                left.join(", ")
            )
        }));
    }
    Ok(row)
}

/// Eski düzende (alt görev anahtarıyla açılmış) bir worktree'yi ebeveyn profilinin altına
/// Git'in kendi taşımasıyla (`git worktree move`) taşır. Yalnız kullanıcı isteğiyle çalışır:
/// eski klasör kayıtlı olmalı ve tam beklenen branch'te durmalı, hedef boş olmalı. HEAD, index
/// ve izlenmeyen dosyalar korunur; kirli worktree da taşınır ama silinmez/sıfırlanmaz.
pub fn move_worktree(
    config: &Config,
    from_profile: &str,
    to_profile: &str,
    id: &str,
    branch: &str,
) -> io::Result<Prepared> {
    let repo = config.repo(id);
    if !repo.is_dir() {
        return Err(err(format!("repo yok: {}", repo.display())));
    }
    if from_profile == to_profile {
        return Err(err("kaynak ve hedef profil aynı"));
    }
    if !is_ref(branch) || branch.starts_with("refs/") {
        return Err(err(format!("geçersiz branch adı: {branch}")));
    }
    let _lock = RepoLock::acquire(&repo)?;
    if config.legacy_tree(from_profile, id).is_some()
        || config.legacy_tree(to_profile, id).is_some()
    {
        return Err(err("taşıma öncesi açık legacy tanımı kaldırılmalı"));
    }
    if bound_branch(config, from_profile, id)?.is_some_and(|b| b != branch) {
        return Err(err("kaynak branch kaydı ile taşıma beklentisi çelişiyor"));
    }
    let common = common_dir(&repo)?;
    let (old, new) = (
        config.worktree(from_profile, id),
        config.worktree(to_profile, id),
    );
    confine(config, &repo, &old, &common)?;
    if std::fs::symlink_metadata(&old).is_err() {
        return Err(err(format!(
            "{id}: taşınacak worktree yok: {}",
            old.display()
        )));
    }
    if std::fs::symlink_metadata(&new).is_ok() {
        return Err(err(format!(
            "{id}: hedef dolu: {}; hiçbir şey taşınmadı",
            new.display()
        )));
    }
    confine(config, &repo, &new, &common)?;
    match registered(&repo, &old)? {
        Some(current) if current == branch => {}
        Some(current) => {
            return Err(err(format!(
                "{id}: eski worktree '{current}' branch'inde, beklenen '{branch}'"
            )))
        }
        None => {
            return Err(err(format!(
                "{id}: {} bu reponun kayıtlı worktree'si değil",
                old.display()
            )))
        }
    }
    let before = head(&old).ok_or_else(|| err(format!("{id}: eski worktree okunamadı")))?;
    let dirty = !git!(&old, "status", "--porcelain")?.trim().is_empty();
    if let Some(parent) = new.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if has_binding(config, to_profile, id) {
        return Err(err(format!(
            "{id}: hedefte zaten bir branch kaydı var ({}); üzerine yazılmadı",
            binding_path(config, to_profile, id).display()
        )));
    }
    // Önce kaydı yaz (yazılamıyorsa hiçbir şey taşınmaz); taşıma başarısızsa geri al.
    write_binding(config, to_profile, id, branch)?;
    let rollback = || remove_binding(config, to_profile, id);
    if let Err(e) = git!(&repo, "worktree", "move", &old, &new) {
        rollback();
        return Err(e);
    }
    let verified = confine(config, &repo, &new, &common).and_then(|()| {
        let ok = head(&new).as_deref() == Some(before.as_str())
            && registered(&repo, &new)?.as_deref() == Some(branch);
        ok.then_some(())
            .ok_or_else(|| err("taşıma sonrası HEAD/branch/kayıt uyuşmuyor"))
    });
    if let Err(e) = verified {
        // Kısmi durum: worktree zaten taşındı; geri taşımayı dene, olmazsa durumu açıkça bildir.
        let back = git!(&repo, "worktree", "move", &new, &old);
        rollback();
        return Err(err(format!(
            "{id}: {e}; {}",
            if back.is_ok() {
                "taşıma geri alındı".to_string()
            } else {
                format!(
                    "geri alınamadı, worktree şu an {}; gerekirse `git worktree repair` çalıştırın",
                    new.display()
                )
            }
        )));
    }
    let after = head(&new);
    remove_binding(config, from_profile, id);
    Ok(Prepared {
        dir: new,
        branch: branch.to_string(),
        how: "moved",
        commit: after,
        warning: None,
        dirty,
    })
}

/// Katı fetch argümanları: URL içermez, yalnız uzak adı `origin`.
fn fetch_args(ns: &str) -> Vec<String> {
    [
        "fetch".to_string(),
        "--quiet".into(),
        "--no-tags".into(),
        "origin".into(),
        format!("+refs/heads/*:{ns}/heads/*"),
        format!("+refs/tags/*:{ns}/tags/*"),
    ]
    .to_vec()
}

/// Repo başına işletim sistemi dosya kilidi: süreç ölünce kendiliğinden düşer, yaş kuralı yok.
/// Kilit dosyası silinmez; bir çağrı bitince yalnız kilit bırakılır.
struct RepoLock {
    _file: std::fs::File,
}

impl RepoLock {
    fn acquire(repo: &Path) -> io::Result<Self> {
        let common = git!(repo, "rev-parse", "--git-common-dir")?;
        let path = repo.join(common.trim()).join("pist-strict.lock");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        let started = std::time::Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(std::fs::TryLockError::WouldBlock) => {
                    if started.elapsed() > LOCK_WAIT {
                        return Err(err(format!(
                            "{} kilitli: başka bir pist worktree işlemi sürüyor",
                            repo.display()
                        )));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(e),
            }
        }
    }
}

/// Git çıktısı için üst sınır (bayt).
const OUTPUT_CAP: u64 = 8 * 1024 * 1024;
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);
/// Katı modda fetch için üst süre; kilit tutan çağrı bundan uzun asılı kalamaz.
const FETCH_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// `prepare_strict` girdisi.
pub struct Strict<'a> {
    /// Tam SHA, `refs/heads/<ad>` veya `refs/tags/<ad>`. Kısa ad, `origin/HEAD`, `HEAD` yok.
    pub from: &'a str,
    /// `remote.origin.url` ile birebir aynı olmalı (yanlış repodan açmayı önler).
    pub origin_url: &'a str,
    /// Yeni branch adı; yoksa `[worktree] branch` şablonu.
    pub branch: Option<&'a str>,
}

/// Katı çalışma alanı kökü; her çağrı kendi alt klasörünü kullanır ve bitince siler. Yerel branch'ler,
/// eski remote-tracking ref'leri ve yayınlanmamış tag'ler burada yer almaz.
const NS_ROOT: &str = "refs/pist-strict";

/// Çağrı bitince (hata dahil) geçici ref'leri siler.
struct NsGuard {
    repo: PathBuf,
    root: &'static str,
}

impl Drop for NsGuard {
    fn drop(&mut self) {
        if let Ok(list) = git!(&self.repo, "for-each-ref", "--format=%(refname)", self.root) {
            for old in list.lines() {
                let _ = git!(&self.repo, "update-ref", "-d", old);
            }
        }
    }
}

fn is_full_ref(value: &str) -> bool {
    is_ref(value)
        && ["refs/heads/", "refs/tags/"]
            .iter()
            .any(|p| value.strip_prefix(p).is_some_and(|rest| !rest.is_empty()))
}

fn registered(repo: &Path, dir: &Path) -> io::Result<Option<String>> {
    let real = dir.canonicalize()?;
    for (candidate, branch) in worktrees(repo)? {
        if local_deadline().is_some_and(|d| Instant::now() >= d) {
            return Err(err("yerel worktree gözlem süresi doldu"));
        }
        if candidate.canonicalize().is_ok_and(|d| d == real) {
            return Ok(Some(branch));
        }
    }
    Ok(None)
}

/// `prepare`'in katı hali: fallback yok. Doğrulanan her şey o çağrıda uzaktan alınır:
/// - `origin` URL'si beklenenle birebir aynı olmalı;
/// - başlangıç tam SHA veya tam nitelikli uzak ref'tir; `fetch` başarısızsa hata;
/// - SHA, uzakta bugün duyurulan bir branch/tag'den erişilebilir olmalı (yerel commit,
///   silinmiş branch veya yerel tag sayılmaz);
/// - yeni branch zaten varsa hata; var olan worktree kayıtlı, symlink olmayan, tam görev
///   branch'inde ve başlangıçtan türemiş olmalı, yoksa hata (kirli olması `dirty` ile bildirilir,
///   dosyalara dokunulmaz);
/// - açtıktan sonra HEAD/branch/kayıt tekrar doğrulanır. Push yapmaz.
pub fn prepare_strict(
    config: &Config,
    profile: &str,
    id: &str,
    spec: &Strict,
) -> io::Result<Prepared> {
    let repo = config.repo(id);
    if !repo.is_dir() {
        return Err(err(format!("repo yok: {}", repo.display())));
    }
    let _lock = RepoLock::acquire(&repo)?;
    let from = spec.from;
    if !is_sha(from) && !is_full_ref(from) {
        return Err(err(format!(
            "geçersiz başlangıç '{from}': tam SHA, refs/heads/<ad> veya refs/tags/<ad> olmalı"
        )));
    }
    let name = spec
        .branch
        .map_or_else(|| config.branch(profile), str::to_string);
    if !is_ref(&name) || name.starts_with("refs/") {
        return Err(err(format!("geçersiz branch adı: {name}")));
    }
    if config.legacy_tree(profile, id).is_some() {
        return Err(err("katı bağlama öncesi açık legacy tanımı kaldırılmalı"));
    }
    if let Some(bound) = bound_branch(config, profile, id)? {
        if bound != name || !config.worktree(profile, id).is_dir() {
            return Err(err(format!("{id}: mevcut branch kaydı '{bound}', beklenen '{name}' ile çelişiyor veya worktree yok; değiştirilmedi")));
        }
    }
    let url = git!(&repo, "remote", "get-url", "origin")
        .map_err(|_| err(format!("{id}: origin tanımlı değil")))?;
    let (found, expected) = (strip_userinfo(url.trim()), strip_userinfo(spec.origin_url));
    if found != expected {
        return Err(err(format!(
            "{id}: origin URL'si beklenenle uyuşmuyor (bulunan '{found}', beklenen '{expected}')"
        )));
    }
    // Önceki (çökmüş) çağrıların artıklarını temizle; kilit altında olduğumuz için güvenli.
    for old in git!(&repo, "for-each-ref", "--format=%(refname)", NS_ROOT)?.lines() {
        git!(&repo, "update-ref", "-d", old)?;
    }
    let ns = format!(
        "{NS_ROOT}/{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    );
    let _ns_guard = NsGuard {
        repo: repo.clone(),
        root: NS_ROOT,
    };
    // Fetch `origin` adıyla yapılır (URL, süreç listesinde argüman olarak görünmesin); fetch
    // sonrası URL yeniden okunur, doğrulanan değerden farklıysa reddedilir.
    let fetch = fetch_args(&ns);
    let fetch: Vec<&OsStr> = fetch.iter().map(OsStr::new).collect();
    run_timeout(&repo, &fetch, Some(FETCH_LIMIT)).map_err(|e| {
        err(format!(
            "{id}: katı mod, fetch başarısız (fallback yok): {e}"
        ))
    })?;
    let after = git!(&repo, "remote", "get-url", "origin")?;
    if after.trim() != url.trim() {
        return Err(err(format!("{id}: fetch sırasında origin URL'si değişti")));
    }

    let commit = if is_sha(from) {
        // Girdi tam olarak bir commit nesnesinin SHA'sı olmalı; annotated tag nesnesi
        // başka bir commit'e "peel" edilip sessizce kabul edilmez.
        let kind = git!(&repo, "cat-file", "-t", from)
            .map_err(|_| err(format!("{id}: SHA {from} uzaktan alınamadı")))?;
        if kind.trim() != "commit" {
            return Err(err(format!(
                "{id}: {from} bir commit değil ({}); commit SHA'sı verin, tag için refs/tags/<ad> kullanın",
                kind.trim()
            )));
        }
        let commit = git!(&repo, "rev-parse", "--verify", from)?
            .trim()
            .to_string();
        if !commit.eq_ignore_ascii_case(from) {
            return Err(err(format!("{id}: {from} ile çözülen {commit} aynı değil")));
        }
        let seen = git!(
            &repo,
            "for-each-ref",
            "--contains",
            &commit,
            "--count=1",
            "--format=%(refname)",
            &ns
        )?;
        if seen.trim().is_empty() {
            return Err(err(format!(
                "{id}: {commit} uzakta duyurulan hiçbir branch/tag'den erişilebilir değil"
            )));
        }
        commit
    } else {
        let mapped = from.replacen("refs/", &format!("{ns}/"), 1);
        let spec = format!("{mapped}^{{commit}}");
        git!(&repo, "rev-parse", "--verify", "--quiet", &spec)
            .map_err(|_| err(format!("{id}: uzakta '{from}' yok")))?
            .trim()
            .to_string()
    };

    let common = common_dir(&repo)?;
    if common.join("info/grafts").exists() {
        return Err(err(format!("{id}: info/grafts var; katı mod reddeder")));
    }
    if git!(&repo, "cat-file", "-t", &commit)?.trim() != "commit" {
        return Err(err(format!(
            "{id}: {commit} gerçek bir commit nesnesi değil"
        )));
    }

    let dir = config.worktree(profile, id);
    confine(config, &repo, &dir, &common)?;
    if std::fs::symlink_metadata(&dir).is_ok() {
        let Some(current_name) = registered(&repo, &dir)? else {
            return Err(err(format!(
                "{id}: {} bu reponun kayıtlı worktree'si değil (veya detached)",
                dir.display()
            )));
        };
        if current_name != name {
            return Err(err(format!(
                "{id}: mevcut worktree '{current_name}' branch'inde, beklenen '{name}'"
            )));
        }
        verify_registered(&repo, &dir, &name, id)?;
        let current = head(&dir).ok_or_else(|| err(format!("{id}: mevcut worktree okunamadı")))?;
        if git!(&dir, "merge-base", "--is-ancestor", &commit, &current).is_err() {
            return Err(err(format!(
                "{id}: mevcut worktree ({}) '{from}' ({commit}) üzerinden türemiyor; silin veya elle düzeltin",
                dir.display()
            )));
        }
        let dirty = !git!(&dir, "status", "--porcelain")?.trim().is_empty();
        if head(&dir).as_deref() != Some(current.as_str()) {
            return Err(err(format!("{id}: worktree doğrulama sırasında değişti")));
        }
        write_binding(config, profile, id, &current_name)?;
        return Ok(Prepared {
            dir,
            branch: current_name,
            how: "found",
            commit: Some(current),
            warning: None,
            dirty,
        });
    }
    for existing in [format!("refs/heads/{name}"), format!("{ns}/heads/{name}")] {
        if git!(&repo, "rev-parse", "--verify", "--quiet", &existing).is_ok() {
            let elsewhere = worktrees(&repo)?
                .into_iter()
                .find(|(_, branch)| *branch == name)
                .map(|(path, _)| format!(" ve {} klasöründe açık; taşımak için açıkça `pist worktree-move` çalıştırın", path.display()))
                .unwrap_or_default();
            return Err(err(format!(
                "{id}: '{name}' branch'i zaten var ({existing}){elsewhere}; katı mod yalnız yeni branch açar"
            )));
        }
    }
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    git!(
        &repo,
        "worktree",
        "add",
        "--quiet",
        "--no-track",
        "-b",
        &name,
        &dir,
        &commit
    )?;
    confine(config, &repo, &dir, &common)?;
    let opened = head(&dir);
    if opened.as_deref() != Some(commit.as_str())
        || current_branch(&dir).as_deref() != Some(name.as_str())
        || registered(&repo, &dir)?.as_deref() != Some(name.as_str())
    {
        return Err(err(format!(
            "{id}: açılan worktree beklenen {commit}/{name} ile uyuşmuyor"
        )));
    }
    write_binding(config, profile, id, &name)?;
    Ok(Prepared {
        dir,
        branch: name,
        how: "new",
        commit: opened,
        warning: None,
        dirty: false,
    })
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn local_source_observation_deadline_includes_inherited_pipes() {
        // Only this synthetic shell sleeps; no repo, user process or network.
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "(sleep 2) & printf done"]);
        let started = std::time::Instant::now();
        let result = super::local_capture(
            command,
            started + std::time::Duration::from_millis(150),
            None,
        );
        assert!(result.is_err());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "inherited pipe escaped deadline"
        );
    }

    #[test]
    fn local_source_observation_is_scoped_bounded_and_denies_transport() {
        let command = super::local_command(
            std::path::Path::new("fixture"),
            &[std::ffi::OsStr::new("status")],
        );
        let env: std::collections::BTreeMap<_, _> = command.get_envs().collect();
        for (key, value) in [
            ("GIT_NO_LAZY_FETCH", "1"),
            ("GIT_ALLOW_PROTOCOL", ""),
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("GIT_TERMINAL_PROMPT", "0"),
        ] {
            assert_eq!(
                env.get(std::ffi::OsStr::new(key)).copied().flatten(),
                Some(std::ffi::OsStr::new(value))
            );
        }
        let args: Vec<_> = command
            .get_args()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().any(|a| a == "--no-optional-locks"));
        assert!(args.iter().any(|a| a == "core.fsmonitor=false"));
        assert!(args.iter().any(|a| a == "credential.helper="));
        assert!(super::local_deadline().is_none());
        super::local_observation(|| {
            let deadline = super::local_deadline().unwrap();
            super::local_observation(|| assert_eq!(super::local_deadline(), Some(deadline)));
            // No remote or state mutation may enter the scoped runner.
            assert!(super::run(
                std::path::Path::new("nonexistent"),
                &[std::ffi::OsStr::new("fetch")]
            )
            .is_err());
            assert!(super::run(
                std::path::Path::new("nonexistent"),
                &[
                    std::ffi::OsStr::new("worktree"),
                    std::ffi::OsStr::new("add")
                ]
            )
            .is_err());
            let path = std::env::temp_dir().join(format!(
                "pist-local-observation-record-{}",
                std::process::id()
            ));
            std::fs::write(&path, vec![b'x'; super::LOCAL_RECORD_LIMIT as usize + 1]).unwrap();
            assert!(super::read_record(&path).is_err());
            std::fs::remove_file(path).unwrap();
        });
        assert!(super::local_deadline().is_none());
    }

    use super::*;

    #[test]
    fn ticket_numbers_do_not_match_longer_ones() {
        assert!(mentions("feature/PROJ-12-sepet", "proj-12"));
        assert!(mentions("PROJ-12", "PROJ-12"));
        assert!(!mentions("feature/PROJ-123", "PROJ-12"));
        assert!(!mentions("feature/XPROJ-12", "PROJ-12"));
    }

    #[test]
    fn filters_by_prefix_and_sorts_by_time() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let repo = std::env::temp_dir().join(format!("pist-refs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        let at = |date: &str, args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .env("GIT_COMMITTER_DATE", date)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        let commit = ["commit", "-q", "--allow-empty", "-m", "x"];
        at("2026-01-01T00:00:00Z", &["init", "-q", "-b", "main"]);
        at("2026-01-01T00:00:00Z", &commit);
        // Adı büyük ama eski olan sürüm: sıralama ada göre olsaydı başa geçerdi.
        at("2026-01-01T00:00:00Z", &["branch", "release/9"]);
        at("2026-02-01T00:00:00Z", &commit);
        at("2026-02-01T00:00:00Z", &["branch", "release/10"]);
        at("2026-02-01T00:00:00Z", &["tag", "v1"]);
        at(
            "2026-02-01T00:00:00Z",
            &["update-ref", "refs/remotes/origin/release/10", "HEAD"],
        );

        let mut rules = Versions {
            prefix: Some("release/*".into()),
            sort: Sort::Newest,
        };
        assert_eq!(
            versions(&repo, &rules).unwrap(),
            ["origin/release/10", "release/9"]
        );
        rules.sort = Sort::Oldest;
        assert_eq!(
            versions(&repo, &rules).unwrap(),
            ["release/9", "origin/release/10"]
        );
        let all = versions(&repo, &Versions::default()).unwrap();
        assert!(all.contains(&"v1".to_string()) && all.contains(&"main".to_string()));
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn prepares_new_or_existing_branches() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let root = std::env::temp_dir().join(format!("pist-prepare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let origin = root.join("origin");
        std::fs::create_dir_all(&origin).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&origin, &["init", "-q", "-b", "develop"]);
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "base"]);
        git(&origin, &["branch", "feature/PROJ-2-cart"]);
        let repos = root.join("work/repos");
        std::fs::create_dir_all(&repos).unwrap();
        git(&repos, &["clone", "-q", origin.to_str().unwrap(), "shop"]);
        let config = Config::parse(&format!(
            "workspace = '{}'\n[services.shop]\nport = 1\n",
            root.join("work").display()
        ))
        .unwrap();

        let made = prepare(&config, "PROJ-1", "shop").unwrap();
        assert_eq!((made.branch.as_str(), made.how), ("feature/PROJ-1", "new"));
        assert_eq!(made.dir, config.worktree("PROJ-1", "shop"));
        assert!(made.dir.join(".git").exists());
        let again = prepare(&config, "PROJ-1", "shop").unwrap();
        assert_eq!(again.how, "found");

        // Bitbucket'ta açılmış branch kullanılır, yenisi açılmaz.
        let remote = prepare(&config, "PROJ-2", "shop").unwrap();
        assert_eq!(
            (remote.branch.as_str(), remote.how),
            ("feature/PROJ-2-cart", "existing")
        );
        let upstream = Command::new("git")
            .arg("-C")
            .arg(&remote.dir)
            .args(["rev-parse", "--abbrev-ref", "@{u}"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&upstream.stdout).trim(),
            "origin/feature/PROJ-2-cart"
        );

        let named = Config::parse(&format!(
            "workspace = '{}'\n[worktree]\nbranch = 'bugfix/{{profile}}'\nbase = 'origin/develop'\n[services.shop]\nport = 1\n",
            root.join("work").display()
        ))
        .unwrap();
        assert_eq!(
            prepare(&named, "PROJ-3", "shop").unwrap().branch,
            "bugfix/PROJ-3"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn strict_mode_has_no_fallback() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let root = std::env::temp_dir().join(format!("pist-strict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let origin = root.join("origin");
        std::fs::create_dir_all(&origin).unwrap();
        let git = |dir: &Path, args: &[&str]| -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&origin, &["init", "-q", "-b", "develop"]);
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "live"]);
        git(&origin, &["branch", "release/live"]);
        git(&origin, &["branch", "release/gone"]);
        git(&origin, &["tag", "-a", "v-annot", "-m", "annotated"]);
        let live = git(&origin, &["rev-parse", "HEAD"]);
        let repos = root.join("work/repos");
        std::fs::create_dir_all(&repos).unwrap();
        git(&repos, &["clone", "-q", origin.to_str().unwrap(), "shop"]);
        let clone = repos.join("shop");
        let url = origin.to_str().unwrap().to_string();
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "newer"]);
        let newer = git(&origin, &["rev-parse", "HEAD"]);
        let config = Config::parse(&format!(
            "workspace = '{}'\n[services.shop]\nport = 1\n",
            root.join("work").display()
        ))
        .unwrap();
        let spec = |from: &'static str| Strict {
            from,
            origin_url: Box::leak(url.clone().into_boxed_str()),
            branch: None,
        };
        let go = |profile: &str, s: &Strict| prepare_strict(&config, profile, "shop", s);

        // Tam nitelikli ref: fetch yapılır, worktree tam o commit'te; push yok.
        let made = go("PROJ-1", &spec("refs/heads/release/live")).unwrap();
        assert_eq!((made.branch.as_str(), made.how), ("feature/PROJ-1", "new"));
        assert_eq!(made.commit.as_deref(), Some(live.as_str()));
        assert!(git(
            &clone,
            &["ls-remote", "--heads", "origin", "feature/PROJ-1"]
        )
        .is_empty());
        // Aynı başlangıç: kayıtlı, doğru branch'li worktree korunur; kirlilik bildirilir.
        std::fs::write(made.dir.join("scratch.txt"), "x").unwrap();
        let again = go("PROJ-1", &spec("refs/heads/release/live")).unwrap();
        assert_eq!((again.how, again.dirty), ("found", true));
        // Türemeyen worktree, farklı branch adı: hata.
        let wrong = go("PROJ-1", &spec("refs/heads/develop")).unwrap_err();
        assert!(wrong.to_string().contains("türemiyor"), "{wrong}");
        let other = Strict {
            branch: Some("hotfix/baska"),
            ..spec("refs/heads/release/live")
        };
        assert!(go("PROJ-1", &other)
            .unwrap_err()
            .to_string()
            .contains("beklenen"));

        // Tam SHA (uzakta duyurulan develop'tan erişilebilir) + özel branch.
        let by_sha = Strict {
            branch: Some("hotfix/PROJ-2"),
            ..spec(Box::leak(newer.clone().into_boxed_str()))
        };
        let made2 = go("PROJ-2", &by_sha).unwrap();
        assert_eq!(
            (made2.commit.as_deref(), made2.branch.as_str()),
            (Some(newer.as_str()), "hotfix/PROJ-2")
        );

        // Annotated tag nesnesinin SHA'sı commit sayılmaz (peel ile başka commit'e dönmez).
        let tag_obj = git(&origin, &["rev-parse", "refs/tags/v-annot"]);
        assert!(go("PROJ-3", &spec(Box::leak(tag_obj.into_boxed_str())))
            .unwrap_err()
            .to_string()
            .contains("commit değil"));
        // Yanlış origin URL, kısa ad, origin/HEAD, HEAD, yerel branch, sahte SHA: hata.
        git(&clone, &["branch", "only-local"]);
        let wrong_url = Strict {
            origin_url: "https://example.com/other.git",
            ..spec("refs/heads/develop")
        };
        assert!(go("PROJ-3", &wrong_url)
            .unwrap_err()
            .to_string()
            .contains("uyuşmuyor"));
        for bad in [
            "release/live",
            "origin/HEAD",
            "HEAD",
            "origin/release/live",
            "refs/heads/only-local",
            "refs/heads/yok",
            "--x",
        ] {
            assert!(go("PROJ-3", &spec(bad)).is_err(), "{bad}");
        }
        assert!(go("PROJ-3", &spec(Box::leak("0".repeat(40).into_boxed_str()))).is_err());
        // Yayınlanmamış yerel tag ve yerel commit.
        git(&clone, &["tag", "local-only"]);
        assert!(go("PROJ-3", &spec("refs/tags/local-only")).is_err());
        git(&clone, &["commit", "-q", "--allow-empty", "-m", "local"]);
        let local_only = git(&clone, &["rev-parse", "HEAD"]);
        let rejected = go("PROJ-3", &spec(Box::leak(local_only.into_boxed_str()))).unwrap_err();
        assert!(
            rejected.to_string().contains("erişilebilir değil"),
            "{rejected}"
        );
        git(&clone, &["reset", "-q", "--hard", &live]);
        // Uzakta silinen branch: eski remote-tracking ref'e düşmez.
        git(&clone, &["fetch", "-q", "origin"]);
        git(&origin, &["branch", "-q", "-D", "release/gone"]);
        assert!(go("PROJ-3", &spec("refs/heads/release/gone")).is_err());
        // Var olan branch adı reddedilir; başarısız denemeler worktree bırakmaz.
        let taken = Strict {
            branch: Some("release/live"),
            ..spec("refs/heads/develop")
        };
        assert!(go("PROJ-3", &taken)
            .unwrap_err()
            .to_string()
            .contains("zaten var"));
        assert!(!config.worktree("PROJ-3", "shop").exists());
        // Kayıtsız (bağımsız klon) klasör beklenen yerde: kabul edilmez.
        let fake = config.worktree("PROJ-4", "shop");
        std::fs::create_dir_all(fake.parent().unwrap()).unwrap();
        git(
            &root,
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                fake.to_str().unwrap(),
            ],
        );
        let unreg = go("PROJ-4", &spec("refs/heads/develop")).unwrap_err();
        let text = unreg.to_string();
        assert!(
            text.contains("kayıtlı") || text.contains("bağlı değil"),
            "{text}"
        );
        // .worktrees altında symlink: çalışma alanı dışına yönlendirme reddedilir.
        #[cfg(unix)]
        {
            let outside = root.join("outside");
            std::fs::create_dir_all(&outside).unwrap();
            let link = config.worktree("PROJ-6", "shop");
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let linked = go("PROJ-6", &spec("refs/heads/develop")).unwrap_err();
            assert!(linked.to_string().contains("symlink"), "{linked}");
            assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
        }
        // Grafts: sahte geçmiş reddedilir.
        std::fs::write(clone.join(".git/info/grafts"), "").unwrap();
        let grafted = go("PROJ-7", &spec("refs/heads/develop")).unwrap_err();
        assert!(grafted.to_string().contains("grafts"), "{grafted}");
        std::fs::remove_file(clone.join(".git/info/grafts")).unwrap();
        // Strict modda geçici ref'ler kalmaz.
        assert!(git(&clone, &["for-each-ref", NS_ROOT]).is_empty());

        // Kimlik bilgili URL: fetch argümanlarında geçmez, hata mesajına sızmaz.
        assert!(fetch_args("refs/pist-strict/1")
            .iter()
            .all(|a| !a.contains("://")));
        git(
            &clone,
            &[
                "remote",
                "set-url",
                "origin",
                "https://user:s3cret@127.0.0.1:9/x.git",
            ],
        );
        let cred = Strict {
            origin_url: "https://127.0.0.1:9/x.git",
            ..spec("refs/heads/develop")
        };
        let failed = go("PROJ-8", &cred).unwrap_err().to_string();
        assert!(
            failed.contains("fetch başarısız") && !failed.contains("s3cret"),
            "{failed}"
        );
        git(&clone, &["remote", "set-url", "origin", &url]);
        // Fetch başarısızsa strict hata verir (URL aynı kalsın diye uzak klasör taşınır).
        let moved = root.join("origin-moved");
        std::fs::rename(&origin, &moved).unwrap();
        assert!(go("PROJ-5", &spec("refs/heads/develop"))
            .unwrap_err()
            .to_string()
            .contains("fetch başarısız"));
        // Eski mod aynı durumda uyarıyla sürer.
        assert!(prepare(&config, "PROJ-5", "shop")
            .unwrap()
            .warning
            .is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unbound_worktrees_are_listed_read_only_and_adopted_only_when_selected() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let root = std::env::temp_dir().join(format!("pist-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let git = |dir: &Path, args: &[&str]| -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let repos = root.join("work/repos");
        std::fs::create_dir_all(&repos).unwrap();
        let services = ["svc-a", "svc-b", "svc-c", "svc-d", "svc-e", "svc-f"];
        for service in services {
            let origin = root.join("origins").join(service);
            std::fs::create_dir_all(&origin).unwrap();
            git(&origin, &["init", "-q", "-b", "develop"]);
            git(&origin, &["commit", "-q", "--allow-empty", "-m", "base"]);
            git(&repos, &["clone", "-q", origin.to_str().unwrap(), service]);
        }
        let config = Config::parse(&format!(
            "workspace = '{}'\n{}",
            root.join("work").display(),
            services
                .iter()
                .enumerate()
                .map(|(i, s)| format!("[services.{s}]\nport = {}\n", 18101 + i))
                .collect::<String>()
        ))
        .unwrap();
        let add = |profile: &str, service: &str, branch: &str| {
            let dir = config.worktree(profile, service);
            std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
            git(
                &config.repo(service),
                &["worktree", "add", "-q", "-b", branch, dir.to_str().unwrap()],
            );
            dir
        };
        // a: temiz, kayıtsız; b: kirli, kayıtsız; c: detached; e: kayıtlı olmayan bağımsız klon
        let a = add("STORY-9", "svc-a", "feature/CHILD-1");
        let b = add("STORY-9", "svc-b", "feature/CHILD-2");
        std::fs::write(b.join("wip.txt"), "x").unwrap();
        let c = add("STORY-9", "svc-c", "feature/CHILD-3");
        git(&c, &["checkout", "-q", "--detach"]);
        let e = config.worktree("STORY-9", "svc-e");
        git(
            &repos,
            &[
                "clone",
                "-q",
                root.join("origins/svc-e").to_str().unwrap(),
                e.to_str().unwrap(),
            ],
        );
        // Yabancı klasör ve zaten kayıtlı bir worktree.
        std::fs::create_dir_all(config.worktree("STORY-9", "not-a-service")).unwrap();
        let d = add("STORY-9", "svc-d", "feature/CHILD-4");
        write_binding(&config, "STORY-9", "svc-d", "feature/CHILD-4").unwrap();

        let rows = list_unbound(&config).unwrap();
        let row = |svc: &str| rows.iter().find(|r| r.service == svc).unwrap();
        assert_eq!(rows.len(), 5, "{rows:?}");
        assert!(
            rows.iter().all(|r| r.service != "svc-d"),
            "kayıtlı olan listelenmez"
        );
        let (ra, rb) = (row("svc-a"), row("svc-b"));
        assert!(ra.skip.is_none() && ra.branch.as_deref() == Some("feature/CHILD-1"));
        assert!(!ra.dirty && rb.dirty && rb.skip.is_none());
        assert!(ra
            .repository
            .as_deref()
            .is_some_and(|r| r.replace('\\', "/").ends_with("origins/svc-a")));
        for (svc, why) in [
            ("svc-c", "detached"),
            ("svc-e", "bağlı değil"),
            ("not-a-service", "tanımlı değil"),
        ] {
            let r = row(svc);
            assert!(
                r.skip.as_deref().is_some_and(|s| s.contains(why)),
                "{svc}: {r:?}"
            );
        }
        // Liste kodu listeyle birlikte değişir; aynı listede aynıdır.
        let code = list_code(&rows);
        assert_eq!(code.len(), 8);
        assert_eq!(code, list_code(&list_unbound(&config).unwrap()));
        // Listeleme hiçbir şey yazmaz; reddetme mesajı yeni komutu söyler.
        assert!(!has_binding(&config, "STORY-9", "svc-a"));
        let refused = feature_dir(&config, "STORY-9", "svc-a", &config.repo("svc-a")).unwrap_err();
        assert!(
            refused.to_string().contains("pist worktree-adopt"),
            "{refused}"
        );
        assert!(is_unbound_error(&refused));
        // Conventional folder absent but another worktree mentions the profile:
        // still refused, but never offered as selected adoption (dead end).
        let elsewhere = root.join("elsewhere-svc-f");
        git(
            &config.repo("svc-f"),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature/STORY-9-other",
                elsewhere.to_str().unwrap(),
            ],
        );
        assert!(!config.worktree("STORY-9", "svc-f").exists());
        let dead_end = feature_dir(&config, "STORY-9", "svc-f", &config.repo("svc-f")).unwrap_err();
        assert!(!is_unbound_error(&dead_end), "{dead_end}");
        assert!(selected_unbound(&config, "STORY-9", "svc-f").is_err());
        assert!(!has_binding(&config, "STORY-9", "svc-f"));
        let selected = selected_unbound(&config, "STORY-9", "svc-a").unwrap();
        assert_eq!(selected.branch.as_deref(), Some("feature/CHILD-1"));
        assert_eq!(selected.path, a);
        assert!(selected_unbound(&config, "STORY-9", "svc-c").is_err());
        assert!(selected_unbound(&config, "STORY-9", "svc-d").is_err());
        assert!(selected_unbound(&config, "..", "svc-a").is_err());
        assert!(adopt_unbound_checked(
            &config,
            "STORY-9",
            "svc-a",
            "feature/CHILD-1",
            Some((&b, selected.repository.as_deref())),
        )
        .is_err());
        assert!(adopt_unbound_checked(
            &config,
            "STORY-9",
            "svc-a",
            "feature/CHILD-1",
            Some((&a, Some("wrong/repo"))),
        )
        .is_err());
        assert!(!has_binding(&config, "STORY-9", "svc-a"));
        // Yanlış branch, atlanan satır, yabancı klasör ve bağlı satır kaydedilmez.
        for (svc, branch) in [
            ("svc-a", "feature/OTHER"),
            ("svc-c", "feature/CHILD-3"),
            ("svc-e", "develop"),
            ("svc-d", "feature/CHILD-4"),
        ] {
            assert!(
                adopt_unbound(&config, "STORY-9", svc, branch).is_err(),
                "{svc}"
            );
        }
        assert!(!has_binding(&config, "STORY-9", "svc-a"));
        // Seçilen kaydedilir; worktree, dosyalar ve HEAD aynı kalır.
        let head_b = head(&b);
        adopt_unbound_checked(
            &config,
            "STORY-9",
            "svc-a",
            "feature/CHILD-1",
            Some((&a, selected.repository.as_deref())),
        )
        .unwrap();
        adopt_unbound(&config, "STORY-9", "svc-b", "feature/CHILD-2").unwrap();
        assert_eq!(head(&b), head_b);
        assert!(b.join("wip.txt").exists());
        assert!(a.is_dir() && d.is_dir());
        assert_eq!(
            feature_dir(&config, "STORY-9", "svc-a", &config.repo("svc-a"))
                .unwrap()
                .as_deref(),
            Some(a.as_path())
        );
        // Yazma sonrası doğrulama hatası: iki kayıt da silinir ve bu okunarak doğrulanır; worktree aynı.
        let f = add("STORY-9", "svc-f", "feature/CHILD-6");
        std::fs::write(f.join("wip-f.txt"), "f").unwrap();
        let (head_f, wip_f) = (head(&f), std::fs::read(f.join("wip-f.txt")).unwrap());
        let (side_f, common_f) = (
            binding_path(&config, "STORY-9", "svc-f"),
            common_binding_path(&config, "STORY-9", "svc-f").unwrap(),
        );
        FAULT.with(|c| c.set(1));
        let failed = adopt_unbound(&config, "STORY-9", "svc-f", "feature/CHILD-6").unwrap_err();
        FAULT.with(|c| c.set(0));
        assert!(
            failed.to_string().contains("iki kayıt da silindi"),
            "{failed}"
        );
        assert!(!side_f.exists() && !common_f.exists());
        assert!(!has_binding(&config, "STORY-9", "svc-f") && f.is_dir());
        // Silme de başarısızsa kalan kayıt açıkça raporlanır, başarı iddia edilmez.
        FAULT.with(|c| c.set(2));
        let stuck = adopt_unbound(&config, "STORY-9", "svc-f", "feature/CHILD-6").unwrap_err();
        FAULT.with(|c| c.set(0));
        assert!(
            stuck.to_string().contains("GERİ ALMA TAMAMLANAMADI"),
            "{stuck}"
        );
        assert!(stuck.to_string().contains("kalan kayıt"), "{stuck}");
        assert!(stuck.to_string().contains(&side_f.display().to_string()));
        assert!(
            side_f.exists() && !common_f.exists(),
            "kalan tam olarak yan kayıt"
        );
        // Hedef worktree'nin HEAD'i ve içeriği iki başarısızlıkta da aynı.
        assert_eq!(head(&f), head_f);
        assert_eq!(std::fs::read(f.join("wip-f.txt")).unwrap(), wip_f);
        // Yapılandırılmamış servis: kayıtlı ağaç olsa bile hiçbir kayıt yazılmaz.
        git(
            &repos,
            &[
                "clone",
                "-q",
                root.join("origins/svc-a").to_str().unwrap(),
                "svc-x",
            ],
        );
        let x = add("STORY-9", "svc-x", "feature/CHILD-7");
        let unknown = adopt_unbound(&config, "STORY-9", "svc-x", "feature/CHILD-7").unwrap_err();
        assert!(unknown.to_string().contains("tanımlı değil"), "{unknown}");
        assert!(!binding_path(&config, "STORY-9", "svc-x").exists() && x.is_dir());
        assert!(!config.repo("svc-x").join(".git/pist-bindings").exists());
        // Kayıttan sonra yanlış branch'e geçilirse çalıştırma reddedilir; ikinci kayıt denemesi de.
        assert!(adopt_unbound(&config, "STORY-9", "svc-a", "feature/CHILD-1").is_err());
        git(&a, &["checkout", "-q", "-b", "feature/MOVED"]);
        assert!(feature_dir(&config, "STORY-9", "svc-a", &config.repo("svc-a")).is_err());
        assert_ne!(
            code,
            list_code(&list_unbound(&config).unwrap()),
            "liste değişti"
        );
        // svc-c ve svc-e hâlâ kayıtsız ve reddedilir.
        assert!(
            !has_binding(&config, "STORY-9", "svc-c") && !has_binding(&config, "STORY-9", "svc-e")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parent_profile_runs_child_task_branches() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let root = std::env::temp_dir().join(format!("pist-parent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let git = |dir: &Path, args: &[&str]| -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let repos = root.join("work/repos");
        std::fs::create_dir_all(&repos).unwrap();
        let services = ["svc-a", "svc-b", "svc-c", "svc-d"];
        let mut urls = Vec::new();
        for service in services {
            let origin = root.join("origins").join(service);
            std::fs::create_dir_all(&origin).unwrap();
            git(&origin, &["init", "-q", "-b", "develop"]);
            git(&origin, &["commit", "-q", "--allow-empty", "-m", "base"]);
            git(&repos, &["clone", "-q", origin.to_str().unwrap(), service]);
            urls.push(origin.to_str().unwrap().to_string());
        }
        let config = Config::parse(&format!(
            "workspace = '{}'\n{}",
            root.join("work").display(),
            services
                .iter()
                .enumerate()
                .map(|(i, s)| format!("[services.{s}]\nport = {}\n", 18001 + i))
                .collect::<String>()
        ))
        .unwrap();
        let strict = |profile: &str, service: &str, branch: &str, url: &str| {
            let spec = Strict {
                from: "refs/heads/develop",
                origin_url: url,
                branch: Some(branch),
            };
            prepare_strict(&config, profile, service, &spec)
        };
        // Ebeveyn profil altında her servis kendi alt görev branch'iyle açılır ve bulunur.
        for (i, service) in services.iter().enumerate() {
            let branch = format!("feature/CHILD-{}", i + 1);
            let made = strict("STORY-1", service, &branch, &urls[i]).unwrap();
            assert_eq!((made.branch.as_str(), made.how), (branch.as_str(), "new"));
            let found = feature_dir(&config, "STORY-1", service, &config.repo(service)).unwrap();
            assert_eq!(found.as_deref(), Some(made.dir.as_path()));
            assert!(made.dir.starts_with(root.join("work/.worktrees/STORY-1")));
        }
        // Bağlı branch'ten farklı bir branch'e geçilmiş geleneksel yol kullanılmaz.
        let wrong = config.worktree("STORY-1", "svc-a");
        git(&wrong, &["checkout", "-q", "-b", "feature/OTHER"]);
        let refused = feature_dir(&config, "STORY-1", "svc-a", &config.repo("svc-a")).unwrap_err();
        assert!(refused.to_string().contains("beklenen"), "{refused}");
        // Yan kayıt silinse de ortak git dizinindeki kayıt bağlılığı korur (yanlış branch reddedilir).
        std::fs::remove_file(binding_path(&config, "STORY-1", "svc-a")).unwrap();
        assert!(feature_dir(&config, "STORY-1", "svc-a", &config.repo("svc-a")).is_err());
        assert!(has_binding(&config, "STORY-1", "svc-a"));
        // Beklenen branch çağıran tarafından verilirse kayıt olmasa da zorunludur.
        let repo_a = config.repo("svc-a");
        let mismatch = feature_dir_expect(
            &config,
            "STORY-1",
            "svc-a",
            &repo_a,
            Some("feature/CHILD-1"),
        );
        assert!(mismatch.is_err());
        // Even both missing records cannot downgrade a managed candidate.
        std::fs::remove_file(common_binding_path(&config, "STORY-1", "svc-a").unwrap()).unwrap();
        assert!(!has_binding(&config, "STORY-1", "svc-a"));
        assert!(feature_dir(&config, "STORY-1", "svc-a", &repo_a).is_err());
        for branch in ["feature/CHILD-1", "feature/OTHER"] {
            assert!(
                feature_dir_expect(&config, "STORY-1", "svc-a", &repo_a, Some(branch)).is_err()
            );
        }
        assert!(prepare(&config, "STORY-1", "svc-a").is_err());
        // Bağlı kayıtla çelişen beklenti reddedilir; olmayan yol için beklenti fallback yaptırmaz.
        write_binding(&config, "STORY-1", "svc-a", "feature/OTHER").unwrap();
        assert!(feature_dir_expect(
            &config,
            "STORY-1",
            "svc-a",
            &repo_a,
            Some("feature/CHILD-1")
        )
        .is_err());
        let repo_c = config.repo("svc-c");
        assert!(
            feature_dir_expect(&config, "STORY-7", "svc-c", &repo_c, Some("feature/X")).is_err()
        );
        // Bağlı worktree yerinde değilse, profili anan başka bir ağaca düşülmez.
        let away = root.join("away");
        git(
            &config.repo("svc-b"),
            &[
                "worktree",
                "move",
                config.worktree("STORY-1", "svc-b").to_str().unwrap(),
                away.to_str().unwrap(),
            ],
        );
        git(
            &config.repo("svc-b"),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature/STORY-1-guess",
                root.join("guess").to_str().unwrap(),
            ],
        );
        let nofall = feature_dir(&config, "STORY-1", "svc-b", &config.repo("svc-b")).unwrap_err();
        assert!(
            nofall.to_string().contains("fallback yapılmadı"),
            "{nofall}"
        );
        // Bağlı klasör kenara alınıp eski yola ilgisiz bir klon konursa (git kaydı hâlâ eski yolu
        // gösterir) kullanılmaz: ortak git dizini ve fiilen açık branch doğrulanır.
        let bound_dir = config.worktree("STORY-1", "svc-d");
        std::fs::rename(&bound_dir, root.join("aside")).unwrap();
        git(
            &root,
            &["clone", "-q", &urls[3], bound_dir.to_str().unwrap()],
        );
        git(&bound_dir, &["checkout", "-q", "-b", "feature/UNRELATED"]);
        let stale = feature_dir(&config, "STORY-1", "svc-d", &config.repo("svc-d")).unwrap_err();
        assert!(stale.to_string().contains("kullanılmadı"), "{stale}");
        // Düzenli dosya olmayan kayıt (klasör) kapalı başarısızlıktır.
        std::fs::remove_file(binding_path(&config, "STORY-1", "svc-a")).ok();
        std::fs::remove_file(common_binding_path(&config, "STORY-1", "svc-a").unwrap()).ok();
        std::fs::create_dir_all(binding_path(&config, "STORY-1", "svc-a")).unwrap();
        assert!(feature_dir(&config, "STORY-1", "svc-a", &config.repo("svc-a")).is_err());
        std::fs::remove_dir(binding_path(&config, "STORY-1", "svc-a")).unwrap();
        // Kayıt yazımı symlink'i izlemez: dış dosya değişmez, bağlantı yerinden değiştirilir.
        #[cfg(unix)]
        {
            let outside = root.join("outside.txt");
            std::fs::write(&outside, "dokunma").unwrap();
            let path = binding_path(&config, "STORY-1", "svc-c");
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&outside, &path).unwrap();
            write_binding(&config, "STORY-1", "svc-c", "feature/CHILD-3").unwrap();
            assert_eq!(std::fs::read_to_string(&outside).unwrap(), "dokunma");
            assert_eq!(
                std::fs::read_to_string(&path).unwrap().trim(),
                "feature/CHILD-3"
            );
        }
        // Bağımsız klon geleneksel yolda.
        let fake = config.worktree("STORY-2", "svc-b");
        std::fs::create_dir_all(fake.parent().unwrap()).unwrap();
        git(&root, &["clone", "-q", &urls[1], fake.to_str().unwrap()]);
        // Kayıt yokken (elle kurulmuş) kullanılır; branch bağlıysa kayıtlı worktree olmak zorunda.
        assert!(feature_dir(&config, "STORY-2", "svc-b", &config.repo("svc-b")).is_err());
        write_binding(&config, "STORY-2", "svc-b", "develop").unwrap();
        let unreg = feature_dir(&config, "STORY-2", "svc-b", &config.repo("svc-b")).unwrap_err();
        assert!(
            unreg.to_string().contains("kayıtlı") || unreg.to_string().contains("git dizinine"),
            "{unreg}"
        );
        // Aynı serviste iki worktree profili anıyor: belirsiz, hata.
        git(
            &config.repo("svc-c"),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature/STORY-3-a",
                root.join("x1").to_str().unwrap(),
            ],
        );
        git(
            &config.repo("svc-c"),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature/STORY-3-b",
                root.join("x2").to_str().unwrap(),
            ],
        );
        assert!(feature_dir(&config, "STORY-3", "svc-c", &config.repo("svc-c")).is_err());

        // Eski düzen: alt görev anahtarıyla açılmış, kirli worktree.
        let legacy = strict("CHILD-9", "svc-d", "feature/CHILD-9", &urls[3]).unwrap();
        std::fs::write(legacy.dir.join("wip.txt"), "x").unwrap();
        // Ebeveyn altında aynı branch'i açmak engellenir ve taşıma önerilir; hiçbir şey değişmez.
        let blocked = strict("STORY-5", "svc-d", "feature/CHILD-9", &urls[3]).unwrap_err();
        assert!(blocked.to_string().contains("worktree-move"), "{blocked}");
        assert!(legacy.dir.join("wip.txt").exists());
        // Yanlış branch ile taşıma reddedilir.
        assert!(move_worktree(&config, "CHILD-9", "STORY-5", "svc-d", "feature/CHILD-8").is_err());
        assert!(legacy.dir.exists());
        // Hedef dolu: taşıma reddedilir, kaynağa dokunulmaz.
        let occupied = config.worktree("STORY-5", "svc-d");
        std::fs::create_dir_all(&occupied).unwrap();
        let busy =
            move_worktree(&config, "CHILD-9", "STORY-5", "svc-d", "feature/CHILD-9").unwrap_err();
        assert!(busy.to_string().contains("dolu"), "{busy}");
        assert!(legacy.dir.join("wip.txt").exists());
        std::fs::remove_dir(&occupied).unwrap();
        // Kayıt yazılamıyorsa (hedef kayıt yolu klasör) hiçbir şey taşınmaz.
        let blocker = binding_path(&config, "STORY-5", "svc-d");
        std::fs::create_dir_all(&blocker).unwrap();
        assert!(move_worktree(&config, "CHILD-9", "STORY-5", "svc-d", "feature/CHILD-9").is_err());
        assert!(legacy.dir.join("wip.txt").exists());
        std::fs::remove_dir(&blocker).unwrap();
        // Açık taşıma: HEAD ve izlenmeyen dosya korunur, eski yer boşalır, kirlilik bildirilir.
        let moved =
            move_worktree(&config, "CHILD-9", "STORY-5", "svc-d", "feature/CHILD-9").unwrap();
        assert_eq!((moved.how, moved.dirty), ("moved", true));
        assert_eq!(moved.commit, legacy.commit);
        assert!(moved.dir.join("wip.txt").exists() && !legacy.dir.exists());
        let found = feature_dir(&config, "STORY-5", "svc-d", &config.repo("svc-d")).unwrap();
        assert_eq!(found.as_deref(), Some(moved.dir.as_path()));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn userinfo_is_stripped_from_urls() {
        assert_eq!(
            strip_userinfo("https://user:secret@git.example.com/scm/p/r.git"),
            "https://git.example.com/scm/p/r.git"
        );
        assert_eq!(strip_userinfo("https://token@host"), "https://host");
        assert_eq!(
            strip_userinfo("https://host/a@b/r.git"),
            "https://host/a@b/r.git"
        );
        assert_eq!(strip_userinfo("git@host:p/r.git"), "git@host:p/r.git");
        assert_eq!(strip_userinfo("/local/path"), "/local/path");
    }

    #[test]
    fn credentials_are_masked_and_lock_is_exclusive() {
        assert_eq!(
            mask_urls("fatal: unable to access 'https://u:p@host/r.git/': 403 via ssh://k@h:22/x"),
            "fatal: unable to access 'https://host/r.git/': 403 via ssh://h:22/x"
        );
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let repo = std::env::temp_dir().join(format!("pist-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        assert!(Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        let first = RepoLock::acquire(&repo).unwrap();
        // Kilit varken ikinci alıcı bekler; bırakılınca alır, dosya silinmez.
        let waiter = {
            let repo = repo.clone();
            std::thread::spawn(move || RepoLock::acquire(&repo).is_ok())
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!waiter.is_finished());
        drop(first);
        assert!(waiter.join().unwrap());
        assert!(repo.join(".git/pist-strict.lock").exists());
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn only_repository_redirecting_variables_are_cleared() {
        for cleared in [
            "GIT_DIR",
            "git_work_tree",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NAMESPACE",
            "GIT_CEILING_DIRECTORIES",
            "GIT_CONFIG",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_GLOBAL",
        ] {
            assert!(redirects_git(cleared), "{cleared}");
        }
        for kept in [
            "GIT_SSH",
            "GIT_SSH_COMMAND",
            "GIT_ASKPASS",
            "GIT_SSL_CAINFO",
            "GIT_SSL_NO_VERIFY",
            "GIT_TERMINAL_PROMPT",
            "GIT_PROXY_COMMAND",
            "HTTPS_PROXY",
            "GIT_HTTP_PROXY_AUTHMETHOD",
        ] {
            assert!(!redirects_git(kept), "{kept}");
        }
        let mut command = Command::new("git");
        let vars = [
            "GIT_DIR",
            "GIT_SSH_COMMAND",
            "GIT_CONFIG_COUNT",
            "HTTPS_PROXY",
        ];
        scrub_env(&mut command, vars.iter().map(Into::into));
        let mut removed: Vec<String> = command
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        removed.sort();
        assert_eq!(removed, ["GIT_CONFIG_COUNT", "GIT_DIR"]);
    }

    #[test]
    fn refuses_option_like_refs() {
        assert!(is_ref("origin/release-1.2"));
        for bad in ["-x", "--upload-pack=x", "a..b", "a b", ""] {
            assert!(!is_ref(bad), "{bad}");
        }
    }
}

#[cfg(test)]
mod git_pressure_tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Barrier,
    };
    #[test]
    fn slots_bound_parallel_children_and_release_on_drop() {
        let slots = Arc::new(GitSlots::new(3));
        let barrier = Arc::new(Barrier::new(13));
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..12)
            .map(|_| {
                let (slots, barrier, active, peak) =
                    (slots.clone(), barrier.clone(), active.clone(), peak.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    let _slot = slots.acquire(Duration::from_secs(5)).unwrap();
                    let n = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(n, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    active.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        barrier.wait();
        for t in threads {
            t.join().unwrap();
        }
        assert!(peak.load(Ordering::SeqCst) <= 3);
        assert_eq!(*slots.active.lock().unwrap(), 0);
        let _slot = slots.acquire(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn queue_timeout_does_not_acquire_a_slot() {
        let slots = GitSlots::new(1);
        let first = slots.acquire(Duration::from_millis(100)).unwrap();
        assert!(matches!(slots.acquire(Duration::from_millis(10)),
            Err(e) if e.kind() == io::ErrorKind::TimedOut));
        assert_eq!(*slots.active.lock().unwrap(), 1);
        drop(first);
        assert!(slots.acquire(Duration::from_millis(100)).is_ok());
    }

    #[test]
    fn git_oom_diagnostic_preserves_failure_and_masks_credentials() {
        let e = git_failure(Path::new("fixture"), OsStr::new("fetch"),
            "fatal: Out of memory, (tried to allocate 4175 wchar_t's) https://user:secret@host/repo");
        let msg = e.to_string();
        assert!(msg.contains("4175 wchar_t"));
        assert!(msg.contains("Git fetch"));
        assert!(msg.contains("otomatik tekrar yapılmadı"));
        assert!(!msg.contains("user:secret"));
        let normal = git_failure(
            Path::new("fixture"),
            OsStr::new("fetch"),
            "fatal: unknown ref",
        );
        assert!(!normal.to_string().contains("bellek"));
    }
}
