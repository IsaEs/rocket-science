//! Report-only performance measurement for `project search_text` on a
//! synthetic worktree (500 / 2000 / 20000 Java files, ~2 KiB each). No company
//! data, Jira or credentials. Nothing is asserted about speed: targets
//! (p95 <= 800 ms at 20000 files, extra RSS <= 100 MiB) are printed next to
//! the measurement so they can be revised from real numbers.
//!
//! cargo test --release --test project_search_perf -- --ignored --nocapture
//! TED_SEARCH_PERF_OUT=path.json writes the same report as JSON.
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use ted::{
    project_workspace::{Action, execute, profiles},
    work::Store,
};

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

/// Current resident/working-set bytes of this process, if the platform has a cheap way.
fn rss_bytes() -> Option<usize> {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Counters {
            cb: u32,
            page_faults: u32,
            peak_working_set: usize,
            working_set: usize,
            rest: [usize; 6],
        }
        unsafe extern "system" {
            fn GetCurrentProcess() -> isize;
            fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
        }
        let mut c = Counters {
            cb: std::mem::size_of::<Counters>() as u32,
            page_faults: 0,
            peak_working_set: 0,
            working_set: 0,
            rest: [0; 6],
        };
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        (ok != 0).then_some(c.working_set)
    }
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let kb: usize = status
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()?;
        Some(kb * 1024)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let rank = ((sorted.len() as f64) * p).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

fn stats(mut ms: Vec<f64>) -> Value {
    if ms.is_empty() {
        return json!({"runs": 0});
    }
    ms.sort_by(f64::total_cmp);
    let r = |v: f64| (v * 10.0).round() / 10.0;
    json!({
        "runs": ms.len(),
        "p50_ms": r(percentile(&ms, 0.5)),
        "p95_ms": r(percentile(&ms, 0.95)),
        "max_ms": r(ms[ms.len() - 1]),
    })
}

fn build(files: usize) -> (tempfile::TempDir, std::path::PathBuf) {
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
    for i in 0..files {
        let dir = repo.join(format!("src/pkg{}/sub{}", i % 40, i % 7));
        std::fs::create_dir_all(&dir).unwrap();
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
        std::fs::write(dir.join(format!("Type{i}.java")), text).unwrap();
    }
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "synthetic"]);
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
    (tmp, root)
}

async fn measure(files: usize, symbols: bool) -> Value {
    let (tmp, root) = build(files);
    let state = tmp.path().join("state");
    let profiles_for = || profiles(&Store::new(&state), "DEMO-12", &[]).unwrap();
    let list = execute(&state, vec![root.clone()], profiles_for(), Action::List)
        .await
        .unwrap();
    let tree = list["trees"][0]["id"].as_str().unwrap().to_owned();
    let mut scenarios = Vec::new();
    let scenario_list: [(&str, &str); 3] = if symbols {
        [
            ("rare", "ZzRareSymbol"),
            ("common", "handle"),
            ("miss", "NoSuchSymbolAnywhere"),
        ]
    } else {
        [
            ("rare", "zzRareNeedle"),
            ("common", "compute(3,"),
            ("miss", "no_such_text_anywhere"),
        ]
    };
    for (name, query) in scenario_list {
        let run = || {
            execute(
                &state,
                vec![root.clone()],
                profiles_for(),
                if symbols {
                    Action::SearchSymbols {
                        tree: tree.clone(),
                        query: query.into(),
                        kind: None,
                        limit: None,
                    }
                } else {
                    Action::SearchText {
                        tree: tree.clone(),
                        query: query.into(),
                        limit: None,
                    }
                },
            )
        };
        let baseline = rss_bytes();
        let peak = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let sampler = {
            let (peak, stop) = (peak.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if let Some(v) = rss_bytes() {
                        peak.fetch_max(v, Ordering::Relaxed);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        for _ in 0..3 {
            run().await.unwrap();
        }
        // Complete scans, early stops at the result limit and cut-short (partial)
        // scans are reported apart: a fast partial answer is not a fast search.
        let mut complete = Vec::new();
        let mut limit_reached = Vec::new();
        let mut cut_short = Vec::new();
        let mut last = Value::Null;
        for _ in 0..20 {
            let start = Instant::now();
            last = run().await.unwrap();
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            let reasons: Vec<&str> = last["partial_reasons"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            if reasons.is_empty() {
                complete.push(ms)
            } else if reasons == ["limit"] {
                limit_reached.push(ms)
            } else {
                cut_short.push(ms)
            }
        }
        stop.store(true, Ordering::Relaxed);
        sampler.join().unwrap();
        let extra_mib =
            baseline.map(|b| peak.load(Ordering::Relaxed).saturating_sub(b) as f64 / 1048576.0);
        scenarios.push(json!({
            "scenario": name,
            "complete": stats(complete),
            "limit_reached": stats(limit_reached),
            "cut_short": stats(cut_short),
            "extra_rss_mib": extra_mib.map(|v| (v * 10.0).round() / 10.0),
            "last_complete_flag": last["complete"],
            "matches": last["matches"].as_array().map(Vec::len),
            "last_partial_reasons": last["partial_reasons"],
            "scanned_files": last["scanned"]["files"],
            "scanned_mib": last["scanned"]["bytes"].as_f64().map(|b| (b / 1048576.0 * 10.0).round() / 10.0),
        }));
    }
    json!({"files": files, "scenarios": scenarios})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "report-only measurement; run explicitly with --ignored"]
async fn report_search_text_timings() {
    let mut sizes = Vec::new();
    for files in [500, 2000, 20000] {
        sizes.push(measure(files, false).await);
    }
    let report = json!({
        "schema": "ted.search-text-perf",
        "os": std::env::consts::OS,
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "targets": {"p95_ms_at_20000_files": 800, "applies_to": "complete runs only", "extra_rss_mib": 100, "gate": false},
        "sizes": sizes,
    });
    let text = serde_json::to_string_pretty(&report).unwrap();
    println!("{text}");
    if let Some(out) = std::env::var_os("TED_SEARCH_PERF_OUT") {
        std::fs::write(out, &text).unwrap();
    }
}

/// Same synthetic corpus, symbol search. Tree-sitter parses every file whose
/// text contains the name, so "common" (every file) is the worst case.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "report-only measurement; run explicitly with --ignored"]
async fn report_search_symbols_timings() {
    let mut sizes = Vec::new();
    for files in [500, 2000, 20000] {
        sizes.push(measure(files, true).await);
    }
    let report = json!({
        "schema": "ted.search-symbols-perf",
        "os": std::env::consts::OS,
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "targets": {"gate": false, "note": "report-only; 2 s budget makes huge scans partial, never wrong"},
        "sizes": sizes,
    });
    let text = serde_json::to_string_pretty(&report).unwrap();
    println!("{text}");
    if let Some(out) = std::env::var_os("TED_SYMBOL_PERF_OUT") {
        std::fs::write(out, &text).unwrap();
    }
}
