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
    collections::{BTreeMap, BTreeSet},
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

/// One known hit at most per file for each generated scenario. Verify actual
/// text/coordinates or declaration identity, not just a count. No fixture
/// source or paths are included in the performance sample reports.
fn expected_hits(files: usize, symbols: bool, scenario: &str) -> BTreeMap<String, Value> {
    (0..files)
        .filter(|i| scenario == "common" || (scenario == "rare" && i % 200 == 0))
        .map(|i| {
            let path = format!("src/pkg{}/sub{}/Type{i}.java", i % 40, i % 7);
            let hit = match (symbols, scenario) {
                (true, "rare") => json!({
                    "name": format!("ZzRareSymbol{i}"), "kind": "class", "line": 32,
                    "end_line": 32, "container": null, "language": "java", "match": "prefix"
                }),
                (true, "common") => json!({
                    "name": format!("handle{i}"), "kind": "method", "line": 29,
                    "end_line": 29, "container": format!("Type{i}"), "language": "java",
                    "match": "prefix"
                }),
                (false, "rare") => json!({
                    "line": 30, "col": 9, "masked": false, "text": "    int zzRareNeedle = 1;"
                }),
                (false, "common") => {
                    let text = format!(
                        "    private int field3 = compute(3, {i}); // synthetic filler line"
                    );
                    json!({
                        "line": 7, "col": text.find("compute(3,").unwrap() + 1,
                        "masked": false, "text": text
                    })
                }
                _ => unreachable!("unknown synthetic search scenario"),
            };
            (path, hit)
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleClass {
    Complete,
    LimitReached,
    TimedOut,
    OtherIncomplete,
}

impl SampleClass {
    fn label(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::LimitReached => "limit_reached",
            Self::TimedOut => "timed_out",
            Self::OtherIncomplete => "other_incomplete",
        }
    }
}

/// Report-only classification: incomplete scans are allowed, but false
/// positives, duplicate hits, malformed or internally contradictory evidence
/// are functional failures, not fast results. An empty partial_reasons array
/// does not establish completeness (unreadable/parse-error files, etc.).
fn classify_sample(
    value: &Value,
    files: usize,
    expected: &BTreeMap<String, Value>,
) -> Result<SampleClass, String> {
    let complete = value["complete"].as_bool().ok_or("missing complete flag")?;
    let reasons = value["partial_reasons"]
        .as_array()
        .ok_or("missing partial reasons")?
        .iter()
        .map(|reason| reason.as_str().ok_or("invalid partial reason"))
        .collect::<Result<Vec<_>, _>>()?;
    let partial = value["partial"].as_bool().ok_or("missing partial flag")?;
    if partial == reasons.is_empty() {
        return Err("partial flag does not match partial reasons".into());
    }
    let scanned = value["scanned"]["files"]
        .as_u64()
        .ok_or("missing scanned file count")?;
    if scanned > files as u64 || value["scanned"]["bytes"].as_u64().is_none() {
        return Err("invalid scan counters".into());
    }
    let hits = value["matches"].as_array().ok_or("missing matches")?;
    let limit = value["limit"].as_u64().ok_or("missing limit")?;
    if limit != 50 || hits.len() > limit as usize || hits.len() as u64 > scanned {
        return Err("unexpected synthetic result limit or hit/scan count".into());
    }
    let mut found = BTreeSet::new();
    for hit in hits {
        let path = hit["path"].as_str().ok_or("missing match path")?;
        if !found.insert(path) {
            return Err("duplicate match path".into());
        }
        let want = expected.get(path).ok_or("unexpected match path")?;
        for (key, field) in want.as_object().unwrap() {
            // Require presence even for expected null fields.
            if hit.get(key) != Some(field) {
                return Err(format!("unexpected match field: {key}"));
            }
        }
        if hit["revision"].as_str().is_none_or(str::is_empty) {
            return Err("missing match revision".into());
        }
    }
    let mut skipped = false;
    for key in [
        // Every file in this specific corpus is an eligible, unignored Java file.
        "not_allowlisted",
        "ignored_tracked",
        "not_regular",
        "too_large",
        "binary",
        "non_utf8",
        "changed_during_read",
    ] {
        skipped |= value["skipped"][key]
            .as_u64()
            .ok_or("missing skipped counter")?
            > 0;
    }
    // Symbol-only counters do not exist in text results.
    if let Some(count) = value["skipped"].get("parse_error") {
        skipped |= count.as_u64().ok_or("invalid parse error counter")? > 0;
    }
    if let Some(count) = value["skipped"].get("unresolved") {
        skipped |= count.as_u64().ok_or("invalid unresolved counter")? > 0;
    }
    let stale = value["stale"]["hits"]
        .as_u64()
        .ok_or("missing stale counter")?;
    let unverified = value["unverified"]["hits"]
        .as_u64()
        .ok_or("missing unverified counter")?;
    let truncated = value["inventory_truncated"]
        .as_bool()
        .ok_or("missing inventory flag")?;
    if let Some(count) = value.get("unsupported_language_files") {
        skipped |= count
            .as_u64()
            .ok_or("invalid unsupported language counter")?
            > 0;
    }
    let stale_files = value["stale"]["files"]
        .as_u64()
        .ok_or("missing stale file counter")?;
    let unverified_files = value["unverified"]["files"]
        .as_u64()
        .ok_or("missing unverified file counter")?;
    let all_verified = !skipped
        && stale == 0
        && unverified == 0
        && stale_files == 0
        && unverified_files == 0
        && !truncated;
    if complete {
        if !reasons.is_empty()
            || !all_verified
            || scanned != files as u64
            || found.len() != expected.len()
            || expected.len() > limit as usize
        {
            return Err("claimed complete without exact coverage and matches".into());
        }
        return Ok(SampleClass::Complete);
    }
    // A pure limit cut must have exactly the first N synthetic hits (lexical
    // path order; all the symbol fixture matches have equal prefix rank), and
    // no evidence failures. A combined limit+time/candidates/skip is not this
    // category. A timed-out result may contain a safe subset only.
    if reasons == ["limit"] && all_verified {
        let first: BTreeSet<_> = expected
            .keys()
            .take(limit as usize)
            .map(String::as_str)
            .collect();
        if expected.len() < limit as usize || found != first {
            return Err("pure limit result does not match exact expected prefix".into());
        }
        return Ok(SampleClass::LimitReached);
    }
    if reasons.contains(&"time") {
        Ok(SampleClass::TimedOut)
    } else {
        Ok(SampleClass::OtherIncomplete)
    }
}

fn sample_evidence(value: &Value, class: SampleClass, ms: f64) -> Value {
    json!({
        "classification": class.label(),
        "elapsed_ms": (ms * 10.0).round() / 10.0,
        "complete": value["complete"],
        "partial": value["partial"],
        "partial_reasons": value["partial_reasons"],
        "matches": value["matches"].as_array().map(Vec::len),
        "scanned": value["scanned"],
        "skipped": value["skipped"],
        "stale": value["stale"],
        "unverified": value["unverified"],
        "inventory_truncated": value["inventory_truncated"],
    })
}

fn sample_fixture(
    expected: &BTreeMap<String, Value>,
    count: usize,
    scanned: usize,
    complete: bool,
    reasons: &[&str],
) -> Value {
    let hits: Vec<_> = expected
        .iter()
        .take(count)
        .map(|(path, fields)| {
            let mut hit = fields.clone();
            hit["path"] = json!(path);
            hit["revision"] = json!("synthetic-revision");
            hit
        })
        .collect();
    json!({
        "complete": complete,
        "partial": !reasons.is_empty(),
        "partial_reasons": reasons,
        "limit": 50,
        "matches": hits,
        "scanned": {"files": scanned, "bytes": 1000},
        "skipped": {
            "not_allowlisted": 0, "ignored_tracked": 0, "not_regular": 0,
            "too_large": 0, "binary": 0, "non_utf8": 0, "changed_during_read": 0
        },
        "stale": {"files": 0, "hits": 0},
        "unverified": {"files": 0, "hits": 0},
        "inventory_truncated": false,
    })
}

#[test]
fn report_classification_requires_positive_completeness_and_coverage() {
    for symbols in [false, true] {
        let expected = expected_hits(500, symbols, "rare");
        let mut result = sample_fixture(&expected, 3, 500, true, &[]);
        assert_eq!(
            classify_sample(&result, 500, &expected),
            Ok(SampleClass::Complete)
        );

        // Production may truthfully report complete:false and no partial reasons
        // because a relevant file could not be decoded. Never include it in P95.
        result["complete"] = json!(false);
        result["skipped"]["non_utf8"] = json!(1);
        assert_eq!(
            classify_sample(&result, 500, &expected),
            Ok(SampleClass::OtherIncomplete)
        );
        assert_eq!(
            sample_evidence(&result, SampleClass::OtherIncomplete, 42.0)["complete"],
            false
        );

        // A misleading complete flag cannot override omissions or failed proof.
        result["complete"] = json!(true);
        assert!(classify_sample(&result, 500, &expected).is_err());
        result["skipped"]["non_utf8"] = json!(0);
        result["scanned"]["files"] = json!(499);
        assert!(classify_sample(&result, 500, &expected).is_err());
        result["scanned"]["files"] = json!(500);
        result["matches"].as_array_mut().unwrap().pop();
        assert!(classify_sample(&result, 500, &expected).is_err());

        let miss = expected_hits(20_000, symbols, "miss");
        let mut cut = sample_fixture(&miss, 0, 12_000, false, &["time"]);
        assert_eq!(
            classify_sample(&cut, 20_000, &miss),
            Ok(SampleClass::TimedOut)
        );
        cut["partial_reasons"] = json!(["tree_changed"]);
        cut["stale"]["hits"] = json!(1);
        assert_eq!(
            classify_sample(&cut, 20_000, &miss),
            Ok(SampleClass::OtherIncomplete)
        );
    }
}

#[test]
fn report_limit_requires_exact_prefix_and_partial_hits_must_be_valid() {
    let expected = expected_hits(75, true, "common");
    let result = sample_fixture(&expected, 50, 75, false, &["limit"]);
    assert_eq!(
        classify_sample(&result, 75, &expected),
        Ok(SampleClass::LimitReached)
    );

    let mut cut = result.clone();
    cut["partial_reasons"] = json!(["time", "limit"]);
    assert_eq!(
        classify_sample(&cut, 75, &expected),
        Ok(SampleClass::TimedOut)
    );

    cut["matches"][0]["name"] = json!("not_the_expected_symbol");
    assert!(classify_sample(&cut, 75, &expected).is_err());
    let mut wrong_limit = result.clone();
    wrong_limit["matches"].as_array_mut().unwrap().pop();
    assert!(classify_sample(&wrong_limit, 75, &expected).is_err());
    let mut duplicate = result.clone();
    duplicate["matches"][0] = duplicate["matches"][1].clone();
    assert!(classify_sample(&duplicate, 75, &expected).is_err());

    let mut malformed = result;
    malformed.as_object_mut().unwrap().remove("complete");
    assert!(classify_sample(&malformed, 75, &expected).is_err());
}

#[tokio::test]
async fn report_oracle_matches_actual_fixture_text_and_symbols_and_unreadable_is_incomplete() {
    // Small real fixture covers both a complete rare query and a pure limit
    // common query for text and symbols.
    let files = 75;
    let (_tmp, root) = build(files);
    let state = _tmp.path().join("state");
    let profiles_for = || profiles(&Store::new(&state), "DEMO-12", &[]).unwrap();
    let tree = execute(&state, vec![root.clone()], profiles_for(), Action::List)
        .await
        .unwrap()["trees"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (symbols, scenario, query) in [
        (false, "rare", "zzRareNeedle"),
        (false, "common", "compute(3,"),
        (true, "rare", "ZzRareSymbol"),
        (true, "common", "handle"),
    ] {
        let action = if symbols {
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
        };
        let result = execute(&state, vec![root.clone()], profiles_for(), action)
            .await
            .unwrap();
        let class =
            classify_sample(&result, files, &expected_hits(files, symbols, scenario)).unwrap();
        // The production request has a real deadline. Do not turn a heavily
        // loaded runner's honest timeout into an unintended speed gate.
        if class == SampleClass::TimedOut {
            eprintln!(
                "tiny fixture timed out; exact result not measured ({scenario}, symbols={symbols})"
            );
        } else {
            assert_eq!(
                class,
                if scenario == "rare" {
                    SampleClass::Complete
                } else {
                    SampleClass::LimitReached
                }
            );
        }
    }
    // A tracked relevant source with invalid UTF-8 produces a concrete incomplete
    // response with no explicit deadline/limit reason. Exercise the real path.
    std::fs::write(
        root.join(".worktrees/DEMO-12/service/src/pkg1/sub1/Type1.java"),
        [0xff, 0xfd],
    )
    .unwrap();
    let result = execute(
        &state,
        vec![root.clone()],
        profiles_for(),
        Action::SearchText {
            tree,
            query: "no_such_text_anywhere".into(),
            limit: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(result["complete"], false);
    let class = classify_sample(&result, files, &expected_hits(files, false, "miss")).unwrap();
    if class == SampleClass::TimedOut {
        eprintln!("tiny unreadable fixture timed out; actual skipped-file case not measured");
    } else {
        assert_eq!(result["partial_reasons"], json!([]));
        assert_eq!(result["skipped"]["non_utf8"], 1);
        assert_eq!(class, SampleClass::OtherIncomplete);
    }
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
        let expected = expected_hits(files, symbols, name);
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
            let warmup = run().await.unwrap();
            classify_sample(&warmup, files, &expected).expect("valid synthetic warmup result");
        }
        // No timing gate. Preserve the aggregate cut_short for readers of v1;
        // separately expose timeout/other incomplete timings and raw evidence
        // for every measured sample. Oracle checking is outside the timer.
        let mut complete = Vec::new();
        let mut limit_reached = Vec::new();
        let mut cut_short = Vec::new();
        let mut timed_out = Vec::new();
        let mut other_incomplete = Vec::new();
        let mut samples = Vec::new();
        let mut last = Value::Null;
        for _ in 0..20 {
            let start = Instant::now();
            last = run().await.unwrap();
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            let class =
                classify_sample(&last, files, &expected).expect("valid synthetic search result");
            match class {
                SampleClass::Complete => complete.push(ms),
                SampleClass::LimitReached => limit_reached.push(ms),
                SampleClass::TimedOut => {
                    cut_short.push(ms);
                    timed_out.push(ms);
                }
                SampleClass::OtherIncomplete => {
                    cut_short.push(ms);
                    other_incomplete.push(ms);
                }
            }
            samples.push(sample_evidence(&last, class, ms));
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
        "schema_version": 2,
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
        "schema_version": 2,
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

// Developer-only comparator: same corpus, exact literal path oracle. Git grep
// returns all matching tracked file paths, not capped source snippets. Keep
// its timing separate from TED's first-50 or timed-out results.
fn pilot_git_paths(tree: &Path, query: &str) -> std::collections::BTreeSet<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(tree)
        .args(["grep", "-F", "-l", "-z", "-e", query, "--", "*.java"])
        .output()
        .unwrap();
    assert!(
        output.status.success() || output.status.code() == Some(1),
        "git grep failed"
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn pilot_expected(files: usize, scenario: &str) -> std::collections::BTreeSet<String> {
    (0..files)
        .filter(|i| scenario == "common" || (scenario == "rare" && i % 200 == 0))
        .map(|i| format!("src/pkg{}/sub{}/Type{i}.java", i % 40, i % 7))
        .collect()
}

#[test]
fn pilot_git_oracle_checks_complete_paths_and_dirty_freshness() {
    let (_tmp, root) = build(500);
    let tree = root.join(".worktrees/DEMO-12/service");
    for (scenario, query) in [
        ("rare", "zzRareNeedle"),
        ("common", "compute(3,"),
        ("miss", "no_such_text_anywhere"),
    ] {
        assert_eq!(pilot_git_paths(&tree, query), pilot_expected(500, scenario));
    }
    let file = tree.join("src/pkg1/sub1/Type1.java");
    let original = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{original}\n// fixtureFreshMarker\n")).unwrap();
    assert_eq!(
        pilot_git_paths(&tree, "fixtureFreshMarker"),
        std::collections::BTreeSet::from(["src/pkg1/sub1/Type1.java".into()])
    );
    std::fs::write(file, original).unwrap();
    assert!(pilot_git_paths(&tree, "fixtureFreshMarker").is_empty());
}

#[test]
#[ignore = "report-only complete Git path baseline; explicit developer experiment"]
fn report_git_search_pilot() {
    let mut sizes = Vec::new();
    for files in [500, 2000, 20000] {
        let (_tmp, root) = build(files);
        let tree = root.join(".worktrees/DEMO-12/service");
        let mut scenarios = Vec::new();
        for (scenario, query) in [
            ("rare", "zzRareNeedle"),
            ("common", "compute(3,"),
            ("miss", "no_such_text_anywhere"),
        ] {
            let expected = pilot_expected(files, scenario);
            let first = Instant::now();
            assert_eq!(pilot_git_paths(&tree, query), expected);
            let first_ms = first.elapsed().as_secs_f64() * 1000.0;
            for _ in 0..3 {
                assert_eq!(pilot_git_paths(&tree, query), expected);
            }
            let mut warm = Vec::new();
            for _ in 0..20 {
                let start = Instant::now();
                let paths = pilot_git_paths(&tree, query);
                warm.push(start.elapsed().as_secs_f64() * 1000.0);
                assert_eq!(paths, expected, "complete path oracle");
            }
            scenarios.push(json!({
                "scenario": scenario,
                "expected_paths": expected.len(),
                "first_invocation_ms": (first_ms * 10.0).round() / 10.0,
                "warm": stats(warm),
                "complete": true
            }));
        }
        sizes.push(json!({"files": files, "scenarios": scenarios}));
    }
    let report = json!({
        "schema": "ted.code-intelligence.git-path-pilot.v1",
        "os": std::env::consts::OS,
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "gate": false,
        "scope": "tracked Java literal substring; complete matching paths, no source snippets",
        "first_invocation_not_cold_os_cache": true,
        "candidate_extra_index_bytes": 0,
        "process_tree_peak_rss_mib": null,
        "sizes": sizes
    });
    let text = serde_json::to_string_pretty(&report).unwrap();
    println!("{text}");
    if let Some(out) = std::env::var_os("TED_GIT_PILOT_OUT") {
        std::fs::write(out, &text).unwrap();
    }
}

/// Explicitly retain a synthetic fixture for optional developer-side tools.
/// No adapter is downloaded or invoked; the operator verifies each candidate.
#[test]
#[ignore = "requires explicit TED_PILOT_EXPORT_FILES=500|2000|20000; leaves a synthetic temp dir"]
fn export_code_intelligence_pilot_fixture() {
    let files: usize = std::env::var("TED_PILOT_EXPORT_FILES")
        .expect("set TED_PILOT_EXPORT_FILES and TMPDIR to an approved scratch volume")
        .parse()
        .expect("invalid file count");
    assert!([500, 2000, 20000].contains(&files));
    let (tmp, root) = build(files);
    let oracle = json!({
        "schema": "ted.code-intelligence.pilot-fixture.v1",
        "files": files,
        "relative_tree": "workspace/.worktrees/DEMO-12/service",
        "text_queries": [
            {"query": "zzRareNeedle", "expected_paths": pilot_expected(files, "rare")},
            {"query": "compute(3,", "expected_paths": pilot_expected(files, "common")},
            {"query": "no_such_text_anywhere", "expected_paths": pilot_expected(files, "miss")},
        ],
        "structural_cases": [
            {"before": "structural/before.java", "after": "structural/after.java",
             "expected": "one low-confidence same-scope callable candidate; keep removed and added"},
            {"before": "structural/before.ts", "after": "structural/after.ts",
             "expected": "no candidate: changed literal"},
        ],
    });
    let dir = tmp.path().join("structural");
    std::fs::create_dir(&dir).unwrap();
    for (name, content) in [
        ("before.java", "class Pilot { int previous(){return 7;} }\n"),
        ("after.java", "class Pilot { int current(){return 7;} }\n"),
        ("before.ts", "export function previous(){return 7}\n"),
        ("after.ts", "export function current(){return 8}\n"),
    ] {
        std::fs::write(dir.join(name), content).unwrap();
    }
    std::fs::write(
        tmp.path().join("oracle.json"),
        serde_json::to_vec_pretty(&oracle).unwrap(),
    )
    .unwrap();
    let retained = tmp.keep();
    assert!(root.starts_with(&retained));
    println!("Synthetic pilot retained at {}", retained.display());
}
