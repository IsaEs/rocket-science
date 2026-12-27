//! Read-only literal text search inside one verified worktree.
//!
//! Safety model: the inventory is the same single `git ls-files` result the
//! Explorer uses (already `safe_path`-filtered), every file is opened through
//! the capability `Dir` (no symlink or hardlink following, regular files only),
//! nothing is written, no index or cache exists, and no content is logged.
//! Every hit is re-read and its revision re-checked before it is returned.
use super::{
    Bytes, MAX_FILES, MAX_TEXT, Tree, Verified, files, parent, read_existing, regular, revision,
    same_id,
};
use anyhow::{Result, ensure};
use cap_std::fs::Dir;
use serde_json::{Value, json};
use std::{
    io::Read,
    sync::LazyLock,
    time::{Duration, Instant},
};

pub const MAX_QUERY: usize = 256;
pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 200;
/// Deliberately narrow: only source languages the pilot targets.
const ALLOWED_EXTENSIONS: [&str; 4] = ["java", "rs", "ts", "tsx"];
const MAX_LINE_CHARS: usize = 200;

#[derive(Clone)]
pub(super) struct Limits {
    pub(super) max_files: usize,
    pub(super) max_bytes: u64,
    pub(super) max_output: usize,
    pub(super) max_per_file: usize,
    pub(super) budget: Duration,
    /// Test seam: runs after the scan and before hits are revalidated.
    #[cfg(test)]
    pub(super) before_revalidate: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_files: MAX_FILES,
            max_bytes: 64 * 1024 * 1024,
            max_output: 128 * 1024,
            max_per_file: 20,
            budget: Duration::from_secs(2),
            #[cfg(test)]
            before_revalidate: None,
        }
    }
}

/// Values of secret-looking keys never leave TED, even inside source code.
static SECRET: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r#"(?i)((?:pass(?:word|wd)?|secret|token|api[_-]?key|authorization|credentials?|private[_-]?key)\w*["']?\s*[:=]\s*)("[^"]*"|'[^']*'|[^\s,;]+)"#,
    )
    .expect("static regex")
});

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

enum Loaded {
    File(Box<Bytes>),
    NotRegular,
    TooLarge,
    Changed,
}
/// Same capability checks as `read_existing`, but keeps the reason apart so
/// the response can say exactly what was skipped.
fn load(dir: &Dir, name: &str) -> Loaded {
    let Ok((mut file, meta)) = regular(dir, name) else {
        return Loaded::NotRegular;
    };
    if meta.len() > MAX_TEXT as u64 {
        return Loaded::TooLarge;
    }
    let mut bytes = Vec::new();
    if (&mut file)
        .take((MAX_TEXT + 1) as u64)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Loaded::NotRegular;
    }
    let Ok(after) = file.metadata() else {
        return Loaded::NotRegular;
    };
    if !same_id(&meta, &after)
        || meta.len() != after.len()
        || meta.modified().ok() != after.modified().ok()
    {
        return Loaded::Changed;
    }
    if bytes.len() > MAX_TEXT {
        return Loaded::TooLarge;
    }
    Loaded::File(Box::new(Bytes { bytes, meta }))
}

#[derive(Default)]
struct Skipped {
    not_allowlisted: usize,
    not_regular: usize,
    too_large: usize,
    binary: usize,
    non_utf8: usize,
    changed_during_read: usize,
}

struct Hit {
    path: String,
    line: usize,
    col: usize,
    text: String,
    masked: bool,
    revision: String,
}

fn snippet(line: &str, col: usize) -> (String, bool) {
    let masked = SECRET.is_match(line);
    let line = if masked {
        SECRET.replace_all(line, "${1}***")
    } else {
        line.into()
    };
    let total = line.chars().count();
    if total <= MAX_LINE_CHARS {
        return (line.into_owned(), masked);
    }
    let start = (col - 1).saturating_sub(80).min(total - MAX_LINE_CHARS);
    let body: String = line.chars().skip(start).take(MAX_LINE_CHARS).collect();
    let head = if start > 0 { "…" } else { "" };
    let tail = if start + MAX_LINE_CHARS < total {
        "…"
    } else {
        ""
    };
    (format!("{head}{body}{tail}"), masked)
}

pub(super) async fn search_text(
    tree: &Verified,
    query: String,
    limit: Option<usize>,
    limits: Limits,
) -> Result<Value> {
    let limit = validate(&query, limit)?;
    let started = Instant::now();
    let inventory = files(tree, None).await?;
    let dir = tree.dir.try_clone()?;
    let info = tree.tree.clone();
    tokio::task::spawn_blocking(move || scan(info, dir, inventory, &query, limit, &limits, started))
        .await?
}

fn scan(
    tree: Tree,
    dir: Dir,
    inventory: Vec<String>,
    query: &str,
    limit: usize,
    limits: &Limits,
    started: Instant,
) -> Result<Value> {
    let deadline = started + limits.budget;
    let inventory_truncated = inventory.len() > limits.max_files;
    let mut skipped = Skipped::default();
    let mut partial: Vec<&str> = Vec::new();
    let add = |reason: &'static str, list: &mut Vec<&str>| {
        if !list.contains(&reason) {
            list.push(reason)
        }
    };
    if inventory_truncated {
        add("inventory", &mut partial);
    }
    let mut hits: Vec<Hit> = Vec::new();
    let mut out_bytes = 0usize;
    let (mut scanned_files, mut scanned_bytes) = (0usize, 0u64);
    'files: for path in inventory.iter().take(limits.max_files) {
        if !allowed(path) {
            skipped.not_allowlisted += 1;
            continue;
        }
        if Instant::now() >= deadline {
            add("time", &mut partial);
            break;
        }
        let Ok((directory, name)) = parent(&dir, path) else {
            skipped.not_regular += 1;
            continue;
        };
        let file = match load(&directory, &name) {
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
        };
        if scanned_bytes + file.bytes.len() as u64 > limits.max_bytes {
            add("bytes", &mut partial);
            break;
        }
        scanned_bytes += file.bytes.len() as u64;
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
        for (index, line) in text.lines().enumerate() {
            let Some(at) = line.find(query) else { continue };
            if in_file == limits.max_per_file {
                add("per_file", &mut partial);
                break;
            }
            let col = line[..at].chars().count() + 1;
            let (text, masked) = snippet(line, col);
            out_bytes += path.len() + text.len() + 96;
            if out_bytes > limits.max_output {
                add("output", &mut partial);
                break 'files;
            }
            let revision = rev.get_or_insert_with(|| revision(&tree, &file)).clone();
            hits.push(Hit {
                path: path.clone(),
                line: index + 1,
                col,
                text,
                masked,
                revision,
            });
            in_file += 1;
            if hits.len() == limit {
                add("limit", &mut partial);
                break 'files;
            }
        }
    }
    #[cfg(test)]
    if let Some(hook) = &limits.before_revalidate {
        hook();
    }
    // Revalidate: re-read each hit's file through the same capability path and
    // drop hits whose content revision changed since the scan.
    let (mut stale_files, mut stale_hits) = (0usize, 0usize);
    let mut checked: Vec<(String, bool)> = Vec::new();
    hits.retain(|hit| {
        if let Some((_, ok)) = checked.iter().find(|(p, _)| *p == hit.path) {
            if !ok {
                stale_hits += 1;
            }
            return *ok;
        }
        let ok = parent(&dir, &hit.path)
            .and_then(|(directory, name)| read_existing(&directory, &name))
            .is_ok_and(|file| revision(&tree, &file) == hit.revision);
        checked.push((hit.path.clone(), ok));
        if !ok {
            stale_files += 1;
            stale_hits += 1;
        }
        ok
    });
    if stale_hits > 0 {
        add("stale", &mut partial);
    }
    let matches: Vec<Value> = hits
        .iter()
        .map(|h| {
            json!({"path":h.path,"line":h.line,"col":h.col,"text":h.text,"masked":h.masked,"revision":h.revision})
        })
        .collect();
    Ok(json!({
        "tree": tree,
        "query": query,
        "limit": limit,
        "matches": matches,
        "partial": !partial.is_empty(),
        "partial_reasons": partial,
        "stale": {"files": stale_files, "hits": stale_hits},
        "skipped": {
            "not_allowlisted": skipped.not_allowlisted,
            "not_regular": skipped.not_regular,
            "too_large": skipped.too_large,
            "binary": skipped.binary,
            "non_utf8": skipped.non_utf8,
            "changed_during_read": skipped.changed_during_read
        },
        "scanned": {"files": scanned_files, "bytes": scanned_bytes},
        "inventory_truncated": inventory_truncated
    }))
}

#[cfg(test)]
mod tests {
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
    struct Fx {
        tmp: tempfile::TempDir,
        root: PathBuf,
        repo: PathBuf,
        tree: PathBuf,
    }
    impl Fx {
        fn new(files: &[(&str, &[u8])]) -> Self {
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
        fn profiles(&self) -> Profiles {
            profiles(&Store::new(&self.tmp.path().join("state")), "DEMO-12", &[]).unwrap()
        }
        async fn tree_id(&self) -> String {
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
        fn snapshot(&self) -> Vec<(PathBuf, u64)> {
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

    #[tokio::test]
    async fn secret_looking_values_are_masked_in_text() {
        let fx = Fx::new(&[(
            "Cfg.java",
            b"class Cfg {\n  String password = \"hunter2\";\n  String apiKey = 'k-123';\n  int ok = 1;\n}\n",
        )]);
        let found = fx.search("hunter2", None).await.unwrap();
        let hit = &found["matches"][0];
        assert_eq!(hit["masked"], true);
        assert!(!hit["text"].as_str().unwrap().contains("hunter2"));
        assert!(hit["text"].as_str().unwrap().contains("password = ***"));
        let found = fx.search("apiKey", None).await.unwrap();
        assert!(!found.to_string().contains("k-123"));
        let plain = fx.search("int ok", None).await.unwrap();
        assert_eq!(plain["matches"][0]["masked"], false);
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
                    max_output: 300,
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
}
