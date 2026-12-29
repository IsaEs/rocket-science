//! Local test-only evidence for the opt-in read-ahead (`Limits::read_workers`): the real
//! `search_text` and `search_symbols` entry points, sequential against two (and four)
//! workers, on synthetic worktrees. Production never sets `read_workers`, so the default
//! stays the sequential path.
use super::parent_pilot::{Fixture, corpus, process_cpu_ms};
use super::{Limits, search_text};
use crate::project_workspace::symbols::search_symbols;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};

fn digest(value: &Value) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(value).unwrap()))
}

#[cfg(windows)]
fn rss_bytes() -> u64 {
    use windows_sys::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    // SAFETY: zeroed output struct with its size set, current-process pseudo handle.
    let mut c: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0 {
        c.WorkingSetSize as u64
    } else {
        0
    }
}

#[cfg(not(windows))]
fn rss_bytes() -> u64 {
    0
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Text,
    Symbol,
}

async fn call(
    tree: &crate::project_workspace::Verified,
    kind: Kind,
    query: &str,
    limits: Limits,
) -> Value {
    match kind {
        Kind::Text => search_text(tree, query.into(), None, limits).await.unwrap(),
        Kind::Symbol => search_symbols(tree, query.into(), None, None, limits)
            .await
            .unwrap(),
    }
}

fn with(workers: usize, f: impl FnOnce(&mut Limits)) -> Limits {
    let mut limits = Limits {
        read_workers: workers,
        ..Limits::default()
    };
    f(&mut limits);
    limits
}

struct Measured {
    value: Value,
    wall_ms: f64,
    cpu_ms: f64,
    rss_peak_mb: f64,
}

async fn measure(
    tree: &crate::project_workspace::Verified,
    kind: Kind,
    query: &str,
    limits: Limits,
) -> Measured {
    let done = std::sync::Arc::new(AtomicBool::new(false));
    let peak = std::sync::Arc::new(AtomicU64::new(rss_bytes()));
    let sampler = {
        let (done, peak) = (done.clone(), peak.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                peak.fetch_max(rss_bytes(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };
    let cpu = process_cpu_ms().unwrap();
    let start = Instant::now();
    let value = call(tree, kind, query, limits).await;
    let wall = start.elapsed();
    let cpu = process_cpu_ms().unwrap() - cpu;
    done.store(true, Ordering::Relaxed);
    sampler.join().unwrap();
    Measured {
        value,
        wall_ms: (wall.as_secs_f64() * 10000.0).round() / 10.0,
        cpu_ms: (cpu * 10.0).round() / 10.0,
        rss_peak_mb: (peak.load(Ordering::Relaxed) as f64 / 1048576.0 * 10.0).round() / 10.0,
    }
}

fn matches(value: &Value) -> Vec<Value> {
    value["matches"].as_array().cloned().unwrap_or_default()
}

fn assert_never_partial_as_complete(value: &Value) {
    let partial = value["partial"].as_bool().unwrap_or(false);
    let complete = value["complete"].as_bool().unwrap_or(false);
    let reasons = value["partial_reasons"].as_array().map_or(0, Vec::len);
    assert!(!(partial && complete), "partial reported as complete");
    assert_eq!(partial, reasons > 0, "partial flag and reasons disagree");
}

/// Same results through the real entry points under tight limits: byte budget, output,
/// file count, hits per file, hit limit and a deadline that is generous enough not to bind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn read_ahead_gives_identical_results_under_every_limit() {
    let expected = corpus(2000);
    let fixture = Fixture::new(&expected);
    let tree = fixture.verified().await;
    let big = Duration::from_secs(120);
    type Tweak = fn(&mut Limits);
    let tweaks: [(&str, Tweak); 7] = [
        ("default", |_| {}),
        ("tiny byte budget", |l| l.max_bytes = 600 * 1024),
        ("small output", |l| l.max_output = 6 * 1024),
        ("few files", |l| l.max_files = 700),
        ("one hit per file", |l| l.max_per_file = 1),
        ("zero byte budget", |l| l.max_bytes = 0),
        ("generous deadline", |l| l.budget = Duration::from_secs(120)),
    ];
    for kind in [Kind::Text, Kind::Symbol] {
        for query in [
            "zzRareNeedle",
            "ZzRareSymbol",
            "no_such_text_anywhere",
            "type7",
        ] {
            for (name, tweak) in &tweaks {
                let mk = |workers| {
                    with(workers, |l| {
                        l.budget = big;
                        tweak(l);
                    })
                };
                let base = call(&tree, kind, query, mk(1)).await;
                assert_never_partial_as_complete(&base);
                for workers in [2, 3, 4] {
                    let other = call(&tree, kind, query, mk(workers)).await;
                    assert_eq!(
                        base, other,
                        "{kind:?} {query:?} {name} workers {workers} differs from sequential"
                    );
                }
            }
        }
    }
}

/// Deadline: both modes report `time`, never complete; the parallel hits extend the
/// sequential ones in the same order (it only scans further), never reorder or invent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn read_ahead_deadline_is_partial_and_ordered() {
    let expected = corpus(20000);
    let fixture = Fixture::new(&expected);
    let tree = fixture.verified().await;
    for kind in [Kind::Text, Kind::Symbol] {
        for budget_ms in [300u64, 900] {
            let mk = |workers| {
                with(workers, |l| {
                    l.budget = Duration::from_millis(budget_ms);
                    l.max_per_file = 20;
                })
            };
            for query in ["zzRareNeedle", "no_such_text_anywhere"] {
                let seq = call(&tree, kind, query, mk(1)).await;
                let par = call(&tree, kind, query, mk(2)).await;
                for value in [&seq, &par] {
                    assert_never_partial_as_complete(value);
                }
                println!(
                    "deadline {kind:?} {query} {budget_ms} ms: seq complete={} reasons={} scanned={} hits={} | par complete={} reasons={} scanned={} hits={}",
                    seq["complete"],
                    seq["partial_reasons"],
                    seq["scanned"],
                    matches(&seq).len(),
                    par["complete"],
                    par["partial_reasons"],
                    par["scanned"],
                    matches(&par).len()
                );
                let (a, b) = (matches(&seq), matches(&par));
                assert!(b.len() >= a.len().min(b.len()));
                let common = a.len().min(b.len());
                assert_eq!(
                    a[..common],
                    b[..common],
                    "parallel hits must extend the sequential order"
                );
            }
        }
    }
}

/// Dropped request stops the symbol scan at the next file in both modes.
///
/// Ignored in the normal suite: it samples whole-process CPU, which also counts every other test
/// running in parallel threads (on the Windows runner it measured 250 ms for the unchanged
/// sequential path). Run it alone: `cargo test two_worker_pilot::read_ahead_stops -- --ignored --test-threads=1`.
#[ignore = "whole-process CPU sampling; run alone with --test-threads=1"]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn read_ahead_stops_when_the_request_is_dropped() {
    let expected = corpus(20000);
    let fixture = Fixture::new(&expected);
    let tree = fixture.verified().await;
    // Warm Git and the file cache: a cold first inventory waits on child processes without using our CPU.
    let _ = search_symbols(
        &tree,
        "NoSuchSymbolAnywhere".into(),
        None,
        None,
        with(4, |l| l.budget = Duration::from_secs(120)),
    )
    .await
    .unwrap();
    for workers in [1usize, 2, 4] {
        let limits = with(workers, |l| l.budget = Duration::from_secs(120));
        let started = process_cpu_ms().unwrap();
        let t0 = Instant::now();
        let mut search = Box::pin(search_symbols(
            &tree,
            "NoSuchSymbolAnywhere".into(),
            None,
            None,
            limits,
        ));
        let mut timeline = Vec::new();
        for _ in 0..10 {
            tokio::select! {
                _ = &mut search => panic!("the search must still be running when dropped"),
                _ = tokio::time::sleep(Duration::from_millis(250)) => {
                    timeline.push((process_cpu_ms().unwrap() - started).round());
                }
            }
        }
        drop(search);
        let dropped = Instant::now();
        // CPU used in the window 150..450 ms after the drop: a scan that keeps going shows ~100% of a core per worker.
        tokio::time::sleep(Duration::from_millis(150)).await;
        let c0 = process_cpu_ms().unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let busy = process_cpu_ms().unwrap() - c0;
        println!(
            "cancel workers {workers}: cumulative CPU every 250 ms before drop {timeline:?}; dropped at {:.0} ms; CPU in 150-450 ms after drop {busy:.0} ms",
            (dropped - t0).as_secs_f64() * 1000.0,
        );
        assert!(
            timeline[9] > 1000.0,
            "the scan was not running before the drop: {timeline:?}"
        );
        assert!(busy < 100.0, "scan still burning CPU after drop: {busy} ms");
    }
}
#[cfg(windows)]
fn junction(link: &Path, target: &Path) -> bool {
    crate::background_process::command("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link.to_string_lossy().replace('/', "\\"))
        .arg(target.to_string_lossy().replace('/', "\\"))
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(unix)]
fn junction(link: &Path, target: &Path) -> bool {
    // POSIX directory symlink exercises the corresponding no-follow boundary.
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn unlink_junction(link: &Path) -> bool {
    crate::background_process::command("cmd")
        .args(["/C", "rmdir"])
        .arg(link.to_string_lossy().replace('/', "\\"))
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(unix)]
fn unlink_junction(link: &Path) -> bool {
    std::fs::remove_file(link).is_ok()
}

/// Through the real entry points with workers: a tracked directory replaced by a junction (Windows) or symlink (Unix),
/// and parents swapped while the search runs, never return bytes from outside the tree.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn read_ahead_never_follows_junctions_or_swapped_parents() {
    let expected = corpus(600);
    let fixture = Fixture::new(&expected);
    let tree = fixture.verified().await;
    let worktree = fixture.root.join(".worktrees/DEMO-12/service");
    let outside = fixture.tmp.path().join("outside");
    for k in 0..40 {
        for j in 0..7 {
            let dir = outside.join(format!("pkg{k}/sub{j}"));
            std::fs::create_dir_all(&dir).unwrap();
            for i in (0..600).filter(|i| i % 40 == k && i % 7 == j) {
                std::fs::write(
                    dir.join(format!("Type{i}.java")),
                    format!("package x;\nclass Type{i} {{ int OUTSIDE_SECRET = 1; /* synthetic filler line */ }}\n"),
                )
                .unwrap();
            }
        }
    }
    let secret_free = |value: &Value| {
        !serde_json::to_string(value)
            .unwrap()
            .contains("OUTSIDE_SECRET")
    };
    // 1) static: a tracked directory becomes a junction to the outside tree
    std::fs::rename(worktree.join("src/pkg3"), worktree.join("src/away3")).unwrap();
    assert!(junction(&worktree.join("src/pkg3"), &outside.join("pkg3")));
    for workers in [1usize, 2, 4] {
        for kind in [Kind::Text, Kind::Symbol] {
            let query = if matches!(kind, Kind::Text) {
                "synthetic filler"
            } else {
                "Type3"
            };
            let value = call(
                &tree,
                kind,
                query,
                with(workers, |l| l.budget = Duration::from_secs(120)),
            )
            .await;
            assert!(
                secret_free(&value),
                "{kind:?} workers {workers} returned outside bytes"
            );
            if workers > 1 {
                let seq = call(
                    &tree,
                    kind,
                    query,
                    with(1, |l| l.budget = Duration::from_secs(120)),
                )
                .await;
                assert_eq!(
                    seq, value,
                    "static junction: {kind:?} differs between sequential and {workers} workers"
                );
            }
            println!(
                "junction {kind:?} workers {workers}: matches {} skipped {}",
                matches(&value).len(),
                value["skipped"]
            );
        }
    }
    let seq = call(
        &tree,
        Kind::Text,
        "synthetic filler",
        with(1, |l| l.max_per_file = 1),
    )
    .await;
    let par = call(
        &tree,
        Kind::Text,
        "synthetic filler",
        with(2, |l| l.max_per_file = 1),
    )
    .await;
    assert_eq!(seq, par, "static junction: same result in both modes");
    // 2) race: swap parents while searching with workers
    let stop = AtomicBool::new(false);
    let swaps = std::sync::atomic::AtomicUsize::new(0);
    let restore_failed = AtomicBool::new(false);
    let mut searched = 0usize;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let t0 = Instant::now();
            let mut k = 0usize;
            while t0.elapsed() < Duration::from_secs(8) {
                let n = 10 + k % 20;
                let live = worktree.join(format!("src/pkg{n}"));
                let away = worktree.join(format!("src/away{n}"));
                if std::fs::rename(&live, &away).is_ok() {
                    if junction(&live, &outside.join(format!("pkg{n}"))) {
                        swaps.fetch_add(1, Ordering::Relaxed);
                        std::thread::sleep(Duration::from_millis(10));
                        // Concurrent readers can hold handles briefly on Windows.
                        let until = Instant::now() + Duration::from_secs(1);
                        while !unlink_junction(&live) {
                            if Instant::now() >= until {
                                restore_failed.store(true, Ordering::Relaxed);
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                    if restore_failed.load(Ordering::Relaxed) {
                        break;
                    }
                    let until = Instant::now() + Duration::from_secs(1);
                    while std::fs::rename(&away, &live).is_err() {
                        if Instant::now() >= until {
                            restore_failed.store(true, Ordering::Relaxed);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    if restore_failed.load(Ordering::Relaxed) {
                        break;
                    }
                }
                k += 1;
            }
            stop.store(true, Ordering::Relaxed);
        });
        let handle = tokio::runtime::Handle::current();
        while !stop.load(Ordering::Relaxed) {
            for (workers, kind) in [(2usize, Kind::Text), (4, Kind::Text), (2, Kind::Symbol)] {
                let query = if matches!(kind, Kind::Text) {
                    "synthetic filler"
                } else {
                    "Type1"
                };
                let value = tokio::task::block_in_place(|| {
                    handle.block_on(call(&tree, kind, query, with(workers, |_| {})))
                });
                assert!(secret_free(&value), "race returned outside bytes");
                searched += 1;
            }
        }
    });
    println!(
        "race: searches {searched}, swaps to junction {}",
        swaps.load(Ordering::Relaxed)
    );
    assert!(
        !restore_failed.load(Ordering::Relaxed),
        "could not restore swapped fixture"
    );
    assert!(
        swaps.load(Ordering::Relaxed) > 0,
        "no test directory link was installed"
    );
    assert!(searched > 0, "no searches overlapped the swap experiment");
}

/// Measurements: A/A then ABBA with two workers at 500, 2,000 and 20,000 files for text and
/// symbol search, plus 4 workers when 2 was neither unsafe nor a regression.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "local experiment: sequential against bounded read-ahead on synthetic worktrees"]
async fn read_ahead_measurements() {
    let sizes: Vec<usize> = std::env::var("TED_RA_SIZES")
        .unwrap_or_else(|_| "500,2000,20000".into())
        .split(',')
        .map(|s| s.parse().unwrap())
        .collect();
    let rows = std::cell::RefCell::new(Vec::<Value>::new());
    for files in sizes {
        let expected = corpus(files);
        let fixture = Fixture::new(&expected);
        let tree = fixture.verified().await;
        for (kind, query) in [
            (Kind::Text, "no_such_text_anywhere"),
            (Kind::Text, "zzRareNeedle"),
            (Kind::Symbol, "NoSuchSymbolAnywhere"),
            (Kind::Symbol, "ZzRareSymbol"),
        ] {
            // identical results need the whole scan to finish: a generous budget on every arm
            let mk = |workers| with(workers, |l| l.budget = Duration::from_secs(300));
            let _ = call(&tree, kind, query, mk(1)).await;
            let reference = measure(&tree, kind, query, mk(1)).await;
            let fingerprint = digest(&reference.value);
            let count = matches(&reference.value).len();
            let run = |label: &str, workers: usize, m: Measured| {
                let same = digest(&m.value) == fingerprint;
                let row = json!({
                    "files": files, "kind": format!("{kind:?}"), "query": query, "label": label, "workers": workers,
                    "wall_ms": m.wall_ms, "cpu_ms": m.cpu_ms, "rss_peak_mb": m.rss_peak_mb,
                    "matches": matches(&m.value).len(), "identical_to_sequential": same,
                    "complete": m.value["complete"], "partial_reasons": m.value["partial_reasons"],
                });
                println!("{row}");
                assert!(same, "result differs: {row}");
                assert_never_partial_as_complete(&m.value);
                rows.borrow_mut().push(row);
            };
            run("A/A", 1, reference);
            run("A/A", 1, measure(&tree, kind, query, mk(1)).await);
            for workers in [2usize, 4] {
                if workers == 4 {
                    let med = |label: &str, key: &str, rows: &Vec<Value>| {
                        let mut v: Vec<f64> = rows
                            .iter()
                            .filter(|r| {
                                r["files"] == files
                                    && r["query"] == query
                                    && r["label"] == label
                                    && r["workers"] == 2
                            })
                            .map(|r| r[key].as_f64().unwrap())
                            .collect();
                        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
                        v[v.len() / 2]
                    };
                    let seq_wall = rows
                        .borrow()
                        .iter()
                        .filter(|r| {
                            r["files"] == files && r["query"] == query && r["label"] == "A w2"
                        })
                        .map(|r| r["wall_ms"].as_f64().unwrap())
                        .fold(f64::MAX, f64::min);
                    if med("B w2", "wall_ms", &rows.borrow()) > seq_wall * 1.05 {
                        println!("4 workers skipped for {files} {query}: 2 workers regressed");
                        continue;
                    }
                }
                for (label, w) in [("A", 1usize), ("B", workers), ("B", workers), ("A", 1)] {
                    let name = format!("{label} w{workers}");
                    run(&name, w, measure(&tree, kind, query, mk(w)).await);
                }
            }
            println!("{files} {kind:?} {query}: reference matches {count}");
        }
    }
    if let Some(path) = std::env::var_os("TED_RA_OUT") {
        std::fs::write(path, serde_json::to_string_pretty(&*rows.borrow()).unwrap()).unwrap();
    }
}

/// Normal-CI cancel evidence: counts files the read-ahead workers read after the request is
/// dropped, instead of sampling CPU. The consumer sees the cancel flag at its next file and stops
/// the workers, so at most the window plus the in-flight reads may still complete.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn read_ahead_reads_stay_bounded_after_the_request_is_dropped() {
    use std::sync::{Arc, atomic::AtomicUsize};
    let expected = corpus(20000);
    let fixture = Fixture::new(&expected);
    let tree = fixture.verified().await;
    for workers in [2usize, 4] {
        let reads = Arc::new(AtomicUsize::new(0));
        let counter = reads.clone();
        let limits = with(workers, |l| {
            l.budget = Duration::from_secs(120);
            l.ahead_read = Some(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(2));
            }));
        });
        let search = Box::pin(search_symbols(
            &tree,
            "NoSuchSymbolAnywhere".into(),
            None,
            None,
            limits,
        ));
        let mut search = search;
        let started = Instant::now();
        loop {
            tokio::select! {
                _ = &mut search => panic!("the search must still be running when dropped"),
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
            if reads.load(Ordering::SeqCst) >= 40 {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "no reads started"
            );
        }
        drop(search);
        let at_drop = reads.load(Ordering::SeqCst);
        // Wait until the count is stable for a while: the scan has stopped.
        let mut last = at_drop;
        let mut stable = 0;
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let now = reads.load(Ordering::SeqCst);
            stable = if now == last { stable + 1 } else { 0 };
            last = now;
            if stable >= 10 {
                break;
            }
        }
        assert!(stable >= 10, "reads never settled after the drop: {last}");
        let after = last - at_drop;
        // Window is 2 files per worker; each worker may also finish the file it holds.
        let bound = workers * 3 + 2;
        println!(
            "cancel workers {workers}: reads at drop {at_drop}, after drop {after}, bound {bound}"
        );
        assert!(
            after <= bound,
            "{after} files read after the drop (bound {bound})"
        );
        assert!(last < 20000, "the whole corpus was read: {last}");
    }
}
