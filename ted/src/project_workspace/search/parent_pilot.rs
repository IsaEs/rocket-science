//! Local synthetic profiling pilot; compiled only in test builds.
use super::{Limits, Loaded, inventory, load};
use crate::{
    project_workspace::{Verified, candidates, profiles, safe_path, verify},
    work::Store,
};
use anyhow::{Context, Result, ensure};
use cap_fs_ext::DirExt;
use cap_std::fs::Dir;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

type Parent = fn(&Dir, &str) -> Result<(Dir, String)>;

// Historical exact implementation, kept only as the paired benchmark reference.
fn reference(dir: &Dir, path: &str) -> Result<(Dir, String)> {
    ensure!(safe_path(path), "Geçersiz dosya yolu");
    let mut parts: Vec<_> = path.split('/').collect();
    let name = parts.pop().context("Dosya adı yok")?.to_owned();
    let mut dir = dir.try_clone()?;
    for segment in parts {
        dir = dir
            .open_dir_nofollow(segment)
            .context("Bağlantı veya izin dışı klasör")?;
    }
    Ok((dir, name))
}

// Candidate: no duplicate root handle for nested files, and no temporary
// path-component Vec. Every component is still freshly opened no-follow.
fn candidate(dir: &Dir, path: &str) -> Result<(Dir, String)> {
    ensure!(safe_path(path), "Geçersiz dosya yolu");
    let Some((ancestors, name)) = path.rsplit_once('/') else {
        return Ok((dir.try_clone()?, path.to_owned()));
    };
    let mut segments = ancestors.split('/');
    let mut child = dir
        .open_dir_nofollow(segments.next().context("Dosya üst dizini yok")?)
        .context("Bağlantı veya izin dışı klasör")?;
    for segment in segments {
        child = child
            .open_dir_nofollow(segment)
            .context("Bağlantı veya izin dışı klasör")?;
    }
    Ok((child, name.to_owned()))
}

#[test]
fn candidate_matches_reference_and_reopens_replaced_parents() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("tree");
    std::fs::create_dir_all(root.join("nested/sub")).unwrap();
    std::fs::write(root.join("Root.java"), "root source").unwrap();
    std::fs::write(root.join("nested/sub/File.java"), "old source").unwrap();
    let dir = Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap();
    let read = |open: Parent, path: &str| {
        let (d, name) = open(&dir, path).unwrap();
        let (file, _) = load(&d, &name, Limits::default().max_bytes);
        let Loaded::File(file) = file else {
            panic!("normal fixture source")
        };
        file.bytes
    };
    for open in [reference as Parent, candidate] {
        assert_eq!(read(open, "Root.java"), b"root source");
        assert_eq!(read(open, "nested/sub/File.java"), b"old source");
        for bad in [
            "",
            "../outside",
            "nested/../Root.java",
            "nested//File.java",
            "/Root.java",
            "nested/.ssh/File.java",
            "nested/NUL.java",
        ] {
            assert!(open(&dir, bad).is_err(), "invalid path unexpectedly opened");
        }
    }
    // A new directory at the same relative location must be opened freshly,
    // not via a retained parent descriptor after rename.
    std::fs::rename(root.join("nested"), root.join("old")).unwrap();
    std::fs::create_dir_all(root.join("nested/sub")).unwrap();
    std::fs::write(root.join("nested/sub/File.java"), "new source").unwrap();
    for open in [reference as Parent, candidate] {
        assert_eq!(read(open, "nested/sub/File.java"), b"new source");
    }
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("Private.java"), "outside secret").unwrap();
    // Parent opener does not alter existing regular/nlink checks.
    std::fs::hard_link(outside.join("Private.java"), root.join("Hard.java")).unwrap();
    for open in [reference as Parent, candidate] {
        let (parent, name) = open(&dir, "Hard.java").unwrap();
        assert!(matches!(
            load(&parent, &name, Limits::default().max_bytes).0,
            Loaded::NotRegular
        ));
    }
    #[cfg(unix)]
    {
        std::fs::rename(root.join("nested"), root.join("replaced")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("nested")).unwrap();
        for open in [reference as Parent, candidate] {
            assert!(open(&dir, "nested/Private.java").is_err());
        }
    }
}

pub(super) fn corpus(files: usize) -> BTreeMap<String, Vec<u8>> {
    (0..files)
        .map(|i| {
            let path = format!("src/pkg{}/sub{}/Type{i}.java", i % 40, i % 7);
            let mut text = format!("package demo.pkg{};\n\npublic class Type{i} {{\n", i % 40);
            for j in 0..25 {
                text.push_str(&format!(
                    "    private int field{j} = compute({j}, {i}); // synthetic filler line\n"
                ));
            }
            text.push_str(&format!("    void handle{i}() {{}}\n"));
            if i % 200 == 0 {
                text.push_str("    int zzRareNeedle = 1;\n");
            }
            text.push_str("}\n");
            if i % 200 == 0 {
                text.push_str(&format!("class ZzRareSymbol{i} {{}}\n"));
            }
            (path, text.into_bytes())
        })
        .collect()
}

pub(super) struct Fixture {
    pub(super) tmp: tempfile::TempDir,
    pub(super) root: PathBuf,
}

fn fixture_git(path: &Path, args: &[&str]) {
    let mut command = crate::background_process::command("git");
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(key);
        }
    }
    let result = command
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "synthetic fixture git {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

impl Fixture {
    pub(super) fn new(expected: &BTreeMap<String, Vec<u8>>) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        let repo = root.join("repos/service");
        let tree = root.join(".worktrees/DEMO-12/service");
        let empty = tmp.path().join("empty-hooks-template");
        let excludes = tmp.path().join("empty-excludes");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(&excludes, "").unwrap();
        fixture_git(
            &repo,
            &["init", "-q", "--template", empty.to_str().unwrap()],
        );
        for (name, value) in [
            ("user.name", "Fixture"),
            ("user.email", "fixture@example.invalid"),
            ("core.autocrlf", "false"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", empty.to_str().unwrap()),
            ("core.excludesFile", excludes.to_str().unwrap()),
        ] {
            fixture_git(&repo, &["config", "--local", name, value]);
        }
        for (path, bytes) in expected {
            let full = repo.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, bytes).unwrap();
        }
        fixture_git(&repo, &["add", "."]);
        fixture_git(&repo, &["commit", "-qm", "synthetic"]);
        fixture_git(
            &repo,
            &[
                "worktree",
                "add",
                "-qb",
                "feature/DEMO-12",
                tree.to_str().unwrap(),
            ],
        );
        Self { tmp, root }
    }

    pub(super) async fn verified(&self) -> Verified {
        let state = self.tmp.path().join("state");
        let p = profiles(&Store::new(&state), "DEMO-12", &[]).unwrap();
        verify(
            candidates(std::slice::from_ref(&self.root), &p)
                .unwrap()
                .remove(0),
        )
        .await
        .unwrap()
    }
}

pub(super) fn process_cpu_ms() -> Option<f64> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        // SAFETY: zeroed rusage is writable and passed only as an output struct.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } == 0 {
            let ms = |t: libc::timeval| t.tv_sec as f64 * 1000.0 + t.tv_usec as f64 / 1000.0;
            return Some(ms(usage.ru_utime) + ms(usage.ru_stime));
        }
        None
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Foundation::FILETIME,
            System::Threading::{GetCurrentProcess, GetProcessTimes},
        };
        let mut created = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exited = created;
        let mut kernel = created;
        let mut user = created;
        // SAFETY: current-process pseudo-handle and valid output structs.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        } != 0;
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        ok.then_some((ticks(kernel) + ticks(user)) as f64 / 10_000.0)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        None
    }
}

fn ms(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 10000.0).round() / 10.0
}

async fn profile(
    tree: &Verified,
    expected: &BTreeMap<String, Vec<u8>>,
    open: Parent,
    label: &str,
) -> Value {
    let start = Instant::now();
    let listed = inventory(tree, false).await.unwrap();
    let inventory_ms = ms(start.elapsed());
    let start = Instant::now();
    let with_status = inventory(tree, true).await.unwrap();
    let inventory_with_status_ms = ms(start.elapsed());
    // The production NUL split retains one empty sentinel when Git's ignored
    // output is empty. It can never match a safe nonempty file path.
    assert!(listed.ignored.iter().all(String::is_empty));
    assert!(with_status.ignored.iter().all(String::is_empty));
    assert!(
        with_status
            .dirty
            .as_ref()
            .is_some_and(std::collections::BTreeSet::is_empty)
    );
    assert_eq!(listed.files, with_status.files);
    // Explicit exact fixture inventory, no extra or excluded files.
    // Full per-file and byte-budget validation retained; the stage diagnostic
    // deliberately observes all files even if the production timer would stop.
    assert_eq!(listed.files.len(), expected.len());
    assert_eq!(
        listed.files.iter().map(String::as_str).collect::<Vec<_>>(),
        expected.keys().map(String::as_str).collect::<Vec<_>>()
    );
    let mut parent_time = Duration::ZERO;
    let mut read_time = Duration::ZERO;
    let mut match_time = Duration::ZERO;
    let mut symbol_prefilter_time = Duration::ZERO;
    let mut bytes = 0;
    let budget = Limits::default().max_bytes;
    let scan_start = Instant::now();
    let cpu_start = process_cpu_ms();
    for path in &listed.files {
        let start = Instant::now();
        let (dir, name) = open(&tree.dir, path).expect("fixture parent");
        parent_time += start.elapsed();
        let start = Instant::now();
        let (file, consumed) = load(&dir, &name, budget.saturating_sub(bytes));
        read_time += start.elapsed();
        bytes += consumed;
        let Loaded::File(file) = file else {
            panic!("expected exact fixture file");
        };
        assert_eq!(file.bytes, expected[path.as_str()]);
        let start = Instant::now();
        assert!(!file.bytes.contains(&0));
        let text = std::str::from_utf8(&file.bytes).unwrap();
        assert!(!text.contains("no_such_text_anywhere"));
        match_time += start.elapsed();
        let start = Instant::now();
        assert!(!text.to_ascii_lowercase().contains("nosuchsymbolanywhere"));
        symbol_prefilter_time += start.elapsed();
    }
    assert_eq!(
        bytes,
        expected.values().map(|v| v.len() as u64).sum::<u64>()
    );
    json!({
        "label":label,
        "files":expected.len(),
        "read_bytes":bytes,
        "inventory_ms":inventory_ms,
        "inventory_with_status_ms":inventory_with_status_ms,
        "parent_open_ms":ms(parent_time),
        "load_regular_file_ms":ms(read_time),
        "text_miss_ms":ms(match_time),
        "symbol_miss_prefilter_ms":ms(symbol_prefilter_time),
        "stage_wall_including_oracle_ms":ms(scan_start.elapsed()),
        "stage_process_cpu_including_oracle_ms":cpu_start.zip(process_cpu_ms()).map(|(a,b)| ((b-a)*10.0).round()/10.0)
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "developer-only synthetic full-scan stage profile; not a production latency assertion"]
async fn parent_open_stage_profile() {
    let files: usize = std::env::var("TED_SEARCH_PARENT_PILOT_FILES")
        .unwrap_or_else(|_| "20000".into())
        .parse()
        .unwrap();
    assert!([500, 2000, 20000].contains(&files));
    let expected = corpus(files);
    let fixture = Fixture::new(&expected);
    let tree = fixture.verified().await;
    // Identical binary A/A observations followed by alternating pairs.
    let _ = profile(&tree, &expected, reference, "warmup").await;
    let mut samples = Vec::new();
    for (label, open) in [
        ("A/A", reference as Parent),
        ("A/A", reference),
        ("A", reference),
        ("B", candidate),
        ("B", candidate),
        ("A", reference),
        ("B", candidate),
        ("A", reference),
        ("A", reference),
        ("B", candidate),
    ] {
        samples.push(profile(&tree, &expected, open, label).await);
    }
    let report = json!({
        "schema":"ted.search-parent-stage-pilot.v1",
        "report_only":true,
        "production_deadline_unchanged":true,
        "scope":"same full synthetic Java file reads, exact content and unchanged byte budget; stage diagnostic bypasses only scan-stop time to observe full cost",
        "platform":std::env::consts::OS,
        "arch":std::env::consts::ARCH,
        "release":!cfg!(debug_assertions),
        "included_ast":false,
        "samples":samples
    });
    let text = serde_json::to_string_pretty(&report).unwrap();
    println!("{text}");
    if let Some(path) = std::env::var_os("TED_SEARCH_PARENT_PILOT_OUT") {
        std::fs::write(path, text).unwrap();
    }
}
