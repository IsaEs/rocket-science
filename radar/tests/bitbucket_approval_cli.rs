//! Exact Radar participant write contract against a local synthetic Bitbucket.
use serde_json::{json, Value};
use std::{
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TARGET: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
async fn check(mode: &str, scenario: &str, dry: bool) -> (Option<Value>, usize) {
    let fixture = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let settings = fixture.path().join("settings.json");
    std::fs::write(&settings,json!({"active_profile":"fixture","profiles":{"fixture":{"bitbucket":{"url":url,"token":"synthetic"}}},"network":{"accept_invalid_certs":false,"timeout_seconds":3,"bypass_proxy":true},"cache":{"enabled":false}}).to_string()).unwrap();
    let scenario = scenario.to_owned();
    let writes = Arc::new(AtomicUsize::new(0));
    let seen = writes.clone();
    let server = tokio::spawn(async move {
        let mut reads = 0;
        let mut build_scans = 0;
        let mut merge_reads = 0;
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (r, mut w) = stream.into_split();
            let mut reader = BufReader::new(r);
            let mut first = String::new();
            reader.read_line(&mut first).await.unwrap();
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                headers.push_str(&line.to_ascii_lowercase());
            }
            assert!(headers.contains("authorization: bearer synthetic"));
            let mut parts = first.split_whitespace();
            let method = parts.next().unwrap();
            let path = parts.next().unwrap();
            let mut status = "200 OK";
            let payload = if path.ends_with("/whoami") {
                if scenario == "actor" {
                    "other".to_owned()
                } else {
                    "me".to_owned()
                }
            } else if path.ends_with("/merge") {
                merge_reads += 1;
                if scenario == "late_merge_5xx" && merge_reads > 1 {
                    status = "503 Service Unavailable";
                }
                json!({"conflicted":scenario=="conflict"||scenario=="late_conflict"&&merge_reads>1})
                    .to_string()
            } else if path.contains("/activities") {
                let url = reqwest::Url::parse(&format!("http://fixture{path}")).unwrap();
                let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
                let start = query
                    .get("start")
                    .map(|n| n.parse::<u64>().unwrap())
                    .unwrap_or_default();
                let mut page = json!({"start":start,"size":1,"limit":100,"isLastPage":start!=0,
                    "values":[{"id":if start==0 {1}else{2},"action":"COMMENTED"}]});
                if start == 0 {
                    page["nextPageStart"] = json!(9);
                }
                if scenario == "activities_incomplete" {
                    page.as_object_mut().unwrap().remove("isLastPage");
                }
                page.to_string()
            } else if path.contains("/build-status/") {
                let url = reqwest::Url::parse(&format!("http://fixture{path}")).unwrap();
                let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
                let start = query
                    .get("start")
                    .map(|n| n.parse::<u64>().unwrap())
                    .unwrap_or_default();
                if start == 0 {
                    build_scans += 1;
                }
                if scenario == "late_build_5xx" && build_scans > 1 {
                    status = "503 Service Unavailable";
                }
                let mut page = json!({"values":[{"key":format!("build-{start}"),"state":if scenario=="build" || scenario=="page2_failed" && start==7 || scenario=="late_build_failed"&&build_scans>1 {"FAILED"}else if scenario=="unknown_state"{"UNKNOWN"}else{"SUCCESSFUL"}}],
                    "start":start,"size":1,"limit":100,"isLastPage":true});
                if scenario == "empty_builds" || scenario == "late_empty" && build_scans > 1 {
                    page["size"] = json!(0);
                    page["values"] = json!([]);
                }
                if scenario == "late_build_changed" && build_scans > 1 {
                    page["values"][0]["name"] = json!("new build fact");
                }
                match scenario.as_str() {
                    "page2_failed" | "page2_pass" | "duplicate" if start == 0 => {
                        page["isLastPage"] = json!(false);
                        page["nextPageStart"] = json!(7);
                    }
                    "duplicate" => page["values"][0]["key"] = json!("build-0"),
                    "missing_paging" => {
                        page.as_object_mut().unwrap().remove("isLastPage");
                    }
                    "missing_start" => {
                        page.as_object_mut().unwrap().remove("start");
                    }
                    "malformed_size" => page["size"] = json!(2),
                    "stale_page" => page["_radar_cache"] = json!({"status":"stale"}),
                    "nonadvancing" => {
                        page["isLastPage"] = json!(false);
                        page["nextPageStart"] = json!(start);
                    }
                    "never_last" => {
                        page["isLastPage"] = json!(false);
                        page["nextPageStart"] = json!(start + 1);
                    }
                    _ => {}
                }
                page.to_string()
            } else if method == "PUT" {
                assert!(path.ends_with("/participants/me"));
                let len = headers
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .unwrap()
                    .trim()
                    .parse::<usize>()
                    .unwrap();
                let mut body = vec![0; len];
                reader.read_exact(&mut body).await.unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({"status":"APPROVED"})
                );
                seen.fetch_add(1, Ordering::SeqCst);
                if scenario == "lost" {
                    w.shutdown().await.unwrap();
                    continue;
                }
                let mut receipt = json!({"status":"APPROVED","user":{"slug":if scenario=="response_actor"{"other"}else{"me"}},"lastReviewedCommit":if scenario=="response_head"{TARGET}else{HEAD}});
                if scenario == "response_malformed_approved" {
                    receipt["approved"] = json!("true");
                }
                if scenario == "response_conflicting_approved" {
                    receipt["approved"] = json!(false);
                }
                if scenario == "response_malformed_commit" {
                    receipt["lastReviewedCommit"] = json!(42);
                }
                receipt.to_string()
            } else {
                assert!(path.ends_with("/pull-requests/42"), "{path}");
                reads += 1;
                if scenario == "final_get_5xx" && reads > 1 || scenario == "initial_get_5xx" {
                    status = "503 Service Unavailable";
                }
                let mut pr = json!({"id":42,"state":if scenario=="closed"{"MERGED"}else{"OPEN"},"draft":scenario=="draft","author":{"user":{"slug":if scenario=="own"{"me"}else{"dev"}}},
                 "fromRef":{"displayId":"feature/x","latestCommit":if scenario=="head"||scenario=="late_head"&&reads>1{TARGET}else{HEAD}},
                 "toRef":{"displayId":"main","latestCommit":if scenario=="target"||scenario=="late_target"&&reads>1{HEAD}else{TARGET},"repository":{"project":{"key":"CORE"},"slug":"svc"}},
                 "reviewers":[{"user":{"slug":if scenario=="not_reviewer"{"other"}else{"me"}},"status":if scenario=="already"{"APPROVED"}else{"UNAPPROVED"}}]});
                let reviewer = &mut pr["reviewers"][0];
                match scenario.as_str() {
                    "legacy_waiting"
                    | "legacy_already"
                    | "legacy_late_approved"
                    | "legacy_missing" => {
                        reviewer.as_object_mut().unwrap().remove("status");
                        if scenario != "legacy_missing" {
                            reviewer["approved"] = json!(
                                scenario == "legacy_already"
                                    || scenario == "legacy_late_approved" && reads > 1
                            );
                        }
                    }
                    "unknown_review" => {
                        reviewer["status"] = json!("SOMETHING_ELSE");
                        reviewer["approved"] = json!(false);
                    }
                    "conflicting_review" => reviewer["approved"] = json!(true),
                    "late_duplicate" if reads > 1 => {
                        let duplicate = reviewer.clone();
                        pr["reviewers"].as_array_mut().unwrap().push(duplicate);
                    }
                    "initial_alias_after_canonical" | "late_alias_after_canonical"
                        if scenario == "initial_alias_after_canonical" || reads > 1 =>
                    {
                        pr["reviewers"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"user":{"slug":"other","name":"me"},"status":"APPROVED"}))
                    }
                    "initial_alias_before_canonical" | "late_alias_before_canonical"
                        if scenario == "initial_alias_before_canonical" || reads > 1 =>
                    {
                        pr["reviewers"].as_array_mut().unwrap().insert(
                            0,
                            json!({"user":{"slug":"other","name":"me"},"status":"APPROVED"}),
                        )
                    }
                    "stale_identity" => pr["_radar_cache"] = json!({"status":"stale"}),
                    _ => {}
                }
                pr.to_string()
            };
            w.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",payload.len()).as_bytes()).await.unwrap();
            w.shutdown().await.unwrap();
        }
    });
    let mode = mode.to_owned();
    let out = timeout(
        Duration::from_secs(15),
        tokio::task::spawn_blocking(move || {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_radar"));
            cmd.current_dir(fixture.path())
                .env("RADAR_SETTINGS_PATH", settings)
                .args(["--json", "--fresh", "--no-daemon", "bb"]);
            if mode == "activities" || mode == "legacy_activities" {
                cmd.args([
                    "pr-comments",
                    "--project",
                    "CORE",
                    "--repo",
                    "svc",
                    "--pr",
                    "42",
                ]);
                if mode == "activities" {
                    cmd.arg("--complete");
                }
            } else {
                cmd.args([
                    "approve",
                    "--project",
                    "CORE",
                    "--repo",
                    "svc",
                    "--pr",
                    "42",
                    "--user-slug",
                    "me",
                    "--exact-mode",
                    &mode,
                    "--expected-source",
                    HEAD,
                    "--expected-target",
                    TARGET,
                    "--expected-from",
                    "feature/x",
                    "--expected-to",
                    "main",
                ]);
            }
            if dry {
                cmd.arg("--dry-run");
            }
            cmd.output().unwrap()
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let count = writes.load(Ordering::SeqCst);
    server.abort();
    let report = serde_json::from_slice(&out.stdout).ok();
    (report, count)
}
#[tokio::test]
async fn exact_approval_validates_actor_refs_live_and_never_retries_lost_write() {
    for scenario in [
        "actor",
        "head",
        "target",
        "late_head",
        "late_target",
        "closed",
        "draft",
        "own",
        "not_reviewer",
        "already",
    ] {
        let (report, writes) = check("manual", scenario, false).await;
        assert_eq!(writes, 0, "{scenario}");
        if let Some(r) = report {
            assert_eq!(r["dispatched"], false, "{scenario}");
        }
    }
    let (r, n) = check("manual", "build", true).await;
    assert_eq!(n, 0);
    assert_eq!(r.unwrap()["eligible"], true);
    for scenario in ["build", "conflict"] {
        assert_eq!(check("automatic", scenario, false).await.1, 0);
        let (r, n) = check("manual", scenario, false).await;
        assert_eq!(n, 1);
        assert_eq!(r.unwrap()["dispatched"], true);
    }
    let (r, n) = check("automatic", "pass", false).await;
    assert_eq!(n, 1);
    assert_eq!(r.unwrap()["revision_verified"], true);
    for scenario in ["response_actor", "response_head", "lost"] {
        let (report, n) = check("manual", scenario, false).await;
        assert_eq!(n, 1);
        assert!(report.is_none(), "{scenario}");
    }
}

#[tokio::test]
async fn exact_approval_reads_complete_build_pages_or_denies_automatic() {
    for scenario in [
        "page2_failed",
        "missing_paging",
        "missing_start",
        "malformed_size",
        "unknown_state",
        "duplicate",
        "stale_page",
        "nonadvancing",
        "never_last",
    ] {
        let (report, n) = check("automatic", scenario, false).await;
        let report = report.unwrap_or_else(|| panic!("missing exact report for {scenario}"));
        assert_eq!(n, 0, "{scenario}");
        assert_eq!(report["eligible"], false, "{scenario}");
        assert_eq!(report["dispatched"], false, "{scenario}");
        assert!(
            report["validation"]["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["name"] == "builds" && c["status"] == "fail"),
            "{scenario}"
        );
    }
    let (r, n) = check("automatic", "page2_pass", false).await;
    assert_eq!(n, 1);
    assert_eq!(r.unwrap()["dispatched"], true);
    // Manual does not hide the incomplete check nor impose the automatic
    // build gate on human review.
    let (r, n) = check("manual", "missing_paging", true).await;
    let r = r.unwrap();
    assert_eq!(n, 0);
    assert_eq!(r["eligible"], true);
    assert!(r["validation"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "builds" && c["status"] == "fail"));
    let (r, n) = check("manual", "page2_failed", false).await;
    assert_eq!(n, 1);
    assert_eq!(r.unwrap()["dispatched"], true);
}

#[tokio::test]
async fn exact_activity_paging_is_complete_and_legacy_mode_unchanged() {
    let (r, n) = check("activities", "activities_pass", false).await;
    assert_eq!(n, 0);
    let r = r.unwrap();
    assert_eq!(r["exact_complete"], true);
    assert_eq!(r["activities"].as_array().unwrap().len(), 2);
    let (r, n) = check("activities", "activities_incomplete", false).await;
    assert_eq!(n, 0);
    assert!(r.is_none());
    let (r, n) = check("legacy_activities", "activities_incomplete", false).await;
    assert_eq!(n, 0);
    let r = r.unwrap();
    assert!(r.get("exact_complete").is_none());
    assert_eq!(r["activities"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn exact_automatic_rechecks_nonempty_green_builds_and_merge_and_preserves_known_no_dispatch()
{
    for scenario in [
        "late_conflict",
        "late_merge_5xx",
        "late_build_failed",
        "late_build_5xx",
        "late_empty",
        "late_build_changed",
        "final_get_5xx",
    ] {
        let (preview, n) = check("automatic", scenario, true).await;
        assert_eq!(n, 0);
        assert_eq!(preview.unwrap()["eligible"], true, "{scenario} preview");
        let (result, n) = check("automatic", scenario, false).await;
        let result =
            result.unwrap_or_else(|| panic!("{scenario} lacks exact typed no-dispatch report"));
        assert_eq!(n, 0, "{scenario}");
        assert_eq!(result["exact_contract"], 1);
        assert_eq!(result["source_commit"], HEAD);
        assert_eq!(result["target_commit"], TARGET);
        assert_eq!(result["user_slug"], "me");
        assert_eq!(result["eligible"], false, "{scenario}");
        assert_eq!(result["dispatched"], false);
        assert!(result.get("result").is_none());
    }
    for scenario in ["initial_get_5xx", "final_get_5xx"] {
        let (result, n) = check("manual", scenario, false).await;
        let r = result.unwrap();
        assert_eq!(n, 0);
        assert_eq!(r["eligible"], false);
        assert_eq!(r["dispatched"], false);
        assert!(r.get("result").is_none());
    }
    let (r, n) = check("automatic", "empty_builds", false).await;
    assert_eq!(n, 0);
    let r = r.unwrap();
    assert_eq!(r["eligible"], false);
    assert!(r["validation"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "builds_required" && c["status"] == "fail"));
    let (r, n) = check("manual", "empty_builds", false).await;
    assert_eq!(n, 1);
    let r = r.unwrap();
    assert_eq!(r["dispatched"], true);
    assert!(r["validation"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "builds" && c["status"] == "warn"));
    let (r, n) = check("automatic", "page2_pass", false).await;
    assert_eq!(n, 1);
    assert_eq!(r.unwrap()["dispatched"], true);
}

#[tokio::test]
async fn manual_accepts_explicit_legacy_reviewer_flag_and_explains_blockers() {
    // A verified reviewer with a genuine legacy boolean response is not an
    // unknown reviewer, but the automatic gate still requires explicit status.
    let (preview, n) = check("manual", "legacy_waiting", true).await;
    assert_eq!(n, 0);
    assert_eq!(preview.unwrap()["eligible"], true);
    let (sent, n) = check("manual", "legacy_waiting", false).await;
    assert_eq!(n, 1);
    assert_eq!(sent.unwrap()["dispatched"], true);
    assert_eq!(check("automatic", "legacy_waiting", false).await.1, 0);
    for scenario in ["legacy_already", "legacy_late_approved"] {
        let (seen, n) = check("manual", scenario, false).await;
        assert_eq!(n, 0);
        let r = seen.unwrap();
        assert_eq!(r["approved"], true);
        assert_eq!(r["dispatched"], false);
    }
    for (scenario, reason) in [
        ("actor", "reviewer"),
        ("not_reviewer", "reviewer"),
        ("head", "source"),
        ("late_head", "source"),
        ("target", "target"),
        ("late_target", "target"),
        ("draft", "draft"),
        ("closed", "state"),
        ("own", "author"),
        ("legacy_missing", "reviewer_status"),
        ("unknown_review", "reviewer_status"),
        ("conflicting_review", "reviewer_status"),
        ("late_duplicate", "reviewer"),
        ("stale_identity", "identity"),
    ] {
        let (denied, writes) = check("manual", scenario, false).await;
        assert_eq!(writes, 0, "{scenario}");
        let r = denied.unwrap_or_else(|| panic!("missing report: {scenario}"));
        assert_eq!(r["eligible"], false, "{scenario}: {r}");
        assert_eq!(r["dispatched"], false, "{scenario}");
        assert!(
            r["validation"]["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["name"] == reason
                    && c["status"] == "fail"
                    && c["detail"].as_str().is_some_and(|v| !v.is_empty())),
            "{scenario}: {r}"
        );
    }
}

#[tokio::test]
async fn exact_alias_duplicates_must_not_dispatch() {
    for mode in ["manual", "automatic"] {
        for scenario in [
            "initial_alias_after_canonical",
            "initial_alias_before_canonical",
            "late_alias_after_canonical",
            "late_alias_before_canonical",
        ] {
            let (r, writes) = check(mode, scenario, false).await;
            assert_eq!(writes, 0, "{mode}/{scenario}");
            let r = r.unwrap();
            assert_eq!(r["eligible"], false, "{mode}/{scenario}");
            assert_eq!(r["dispatched"], false, "{mode}/{scenario}");
            if scenario.starts_with("initial") {
                let (r, writes) = check(mode, scenario, true).await;
                assert_eq!(writes, 0);
                assert_eq!(r.unwrap()["eligible"], false);
            }
        }
    }
}

#[tokio::test]
async fn exact_bad_write_receipts_must_remain_uncertain() {
    for mode in ["manual", "automatic"] {
        for scenario in [
            "response_conflicting_approved",
            "response_malformed_commit",
            "response_malformed_approved",
        ] {
            let (r, writes) = check(mode, scenario, false).await;
            assert_eq!(writes, 1, "{mode}/{scenario}");
            assert!(r.is_none(), "{mode}/{scenario}: ambiguous receipt accepted");
        }
    }
}

#[tokio::test]
async fn review_status_is_a_write_on_both_direct_surfaces_not_a_read() {
    // No production address, auth, settings or user state: exactly two PUTs to
    // a disposable loopback fixture after two non-dispatching dry-runs.
    let temp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::fs::write(temp.path().join("settings.json"), json!({
        "active_profile":"fixture","profiles":{"fixture":{"bitbucket":{"url":url,"token":"synthetic"}}},
        "network":{"accept_invalid_certs":false,"timeout_seconds":3,"bypass_proxy":true},
        "cache":{"enabled":false}
    }).to_string()).unwrap();
    let puts = Arc::new(AtomicUsize::new(0));
    let seen = puts.clone();
    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let (r, mut w) = stream.into_split();
            let mut reader = BufReader::new(r);
            let mut first = String::new();
            reader.read_line(&mut first).await.unwrap();
            assert!(first.starts_with("PUT /rest/api/1.0/projects/CORE/repos/svc/pull-requests/42/participants/fixture HTTP/"), "{first}");
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                headers.push_str(&line.to_ascii_lowercase());
            }
            assert!(headers.contains("authorization: bearer synthetic"));
            let len = headers
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .unwrap()
                .trim()
                .parse::<usize>()
                .unwrap();
            let mut body = vec![0; len];
            reader.read_exact(&mut body).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"status":"NEEDS_WORK"})
            );
            seen.fetch_add(1, Ordering::SeqCst);
            let body = r#"{"status":"NEEDS_WORK","user":{"slug":"fixture"}}"#;
            w.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    });
    let root = temp.path().to_path_buf();
    let puts_for_client = puts.clone();
    let client = tokio::task::spawn_blocking(move || {
        use std::{io::Write, process::Stdio};
        let cmd = || {
            let mut c = Command::new(env!("CARGO_BIN_EXE_radar"));
            c.current_dir(&root).env_clear();
            for key in ["SystemRoot", "WINDIR", "COMSPEC"] {
                if let Some(v) = std::env::var_os(key) {
                    c.env(key, v);
                }
            }
            for key in [
                "HOME",
                "USERPROFILE",
                "APPDATA",
                "LOCALAPPDATA",
                "XDG_CONFIG_HOME",
                "XDG_CACHE_HOME",
                "TMP",
                "TEMP",
                "TMPDIR",
            ] {
                c.env(key, &root);
            }
            c
        };
        let cli = |dry: bool| {
            let mut c = cmd();
            c.args([
                "--json",
                "--fresh",
                "--no-daemon",
                "bb",
                "review-status",
                "--project",
                "CORE",
                "--repo",
                "svc",
                "--pr",
                "42",
                "--user-slug",
                "fixture",
                "--status",
                "NEEDS_WORK",
            ]);
            if dry {
                c.arg("--dry-run");
            }
            let out = c.output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        };
        let mcp = |dry: bool| {
            let mut c = cmd()
                .args(["mcp", "--cwd"])
                .arg(&root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            writeln!(c.stdin.take().unwrap(), "{}", json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"bitbucket_review_status","arguments":{"project":"CORE","repo":"svc","pr":42,"user_slug":"fixture","status":"NEEDS_WORK","dry_run":dry}}})).unwrap();
            let out = c.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let response: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_ne!(response["result"]["isError"], true, "{response}");
            serde_json::from_str::<Value>(
                response["result"]["content"][0]["text"].as_str().unwrap(),
            )
            .unwrap()
        };
        let cli_preview = cli(true);
        let mcp_preview = mcp(true);
        assert_eq!(cli_preview, mcp_preview);
        assert_eq!(cli_preview["method"], "PUT");
        assert_eq!(cli_preview["body"]["status"], "NEEDS_WORK");
        assert_eq!(puts_for_client.load(Ordering::SeqCst), 0);
        assert_eq!(cli(false)["status"], "NEEDS_WORK");
        assert_eq!(mcp(false)["status"], "NEEDS_WORK");
    });
    timeout(Duration::from_secs(45), client)
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(puts.load(Ordering::SeqCst), 2);
}
