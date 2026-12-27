//! Loopback-only exact Radar worklog transport contract.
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

#[derive(serde::Serialize)]
struct Context<'a> {
    profile: &'a str,
    site: &'a str,
    actor: &'a str,
}
#[derive(serde::Serialize)]
struct Payload<'a> {
    backend: &'a str,
    context: Context<'a>,
    issue: &'a str,
    date: &'a str,
    start: &'a str,
    utc_offset: &'a str,
    minutes: u64,
    comment: &'a str,
    attributes: Vec<(&'a str, &'a str)>,
    marker: &'a str,
}
fn token(backend: &str, url: &str, scenario: &str) -> String {
    use sha2::{Digest, Sha256};
    let site = format!("{url}/rest/api/2");
    let payload = Payload {
        backend,
        context: Context {
            profile: "fixture",
            site: &site,
            actor: "me",
        },
        issue: "DEMO-1",
        date: "2026-12-15",
        start: "09:00",
        utc_offset: if backend == "jira" { "+00:00" } else { "" },
        minutes: 60,
        comment: "fixture",
        attributes: if matches!(
            scenario,
            "attrs"
                | "wrong_attr"
                | "duplicate_attr"
                | "trim_attr"
                | "catalog_duplicate"
                | "retry_catalog"
        ) {
            vec![("_Account_", "a")]
        } else {
            vec![]
        },
        marker: if backend == "tempo" {
            "[ted:2026-12-15:DEMO-1]"
        } else {
            ""
        },
    };
    if scenario == "wrong_token" {
        "a".repeat(64)
    } else {
        format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&payload).unwrap())
        )
    }
}
async fn run(backend: &str, scenario: &str) -> (Option<Value>, usize) {
    let temp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let settings = temp.path().join("settings.json");
    std::fs::write(&settings,json!({"active_profile":"fixture","profiles":{"fixture":{"jira":{"url":url,"token":"synthetic"}}},"network":{"accept_invalid_certs":false,"timeout_seconds":3,"bypass_proxy":true},"cache":{"enabled":false}}).to_string()).unwrap();
    let context = json!({"profile":"fixture","site":format!("{url}/rest/api/2"),"actor":"me"});
    let token = token(backend, &url, scenario);
    let test_scenario = scenario;
    let scenario = scenario.to_owned();
    let cmd_scenario = scenario.clone();
    let writes = Arc::new(AtomicUsize::new(0));
    let seen = writes.clone();
    let first_writes = writes.clone();
    let alias_posts = Arc::new(AtomicUsize::new(0));
    let aliases = alias_posts.clone();
    let issue_gets = Arc::new(AtomicUsize::new(0));
    let gets = issue_gets.clone();
    let detail_gets = Arc::new(AtomicUsize::new(0));
    let details = detail_gets.clone();
    let server = tokio::spawn(async move {
        let mut failed = false;
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (r, mut w) = stream.into_split();
            let mut r = BufReader::new(r);
            let mut first = String::new();
            r.read_line(&mut first).await.unwrap();
            let parts: Vec<_> = first.split_whitespace().collect();
            let (method, path) = (parts[0], parts[1]);
            let mut len = 0;
            loop {
                let mut l = String::new();
                r.read_line(&mut l).await.unwrap();
                if l == "\r\n" || l.is_empty() {
                    break;
                }
                if let Some(v) = l.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).await.unwrap();
            let mut status = "200 OK";
            let mut extra = "";
            let data = if path.ends_with("/myself") {
                if scenario == "redirect_read" && !path.starts_with("/other/") {
                    status = "307 Temporary Redirect";
                    extra = "Location: /other/rest/api/2/myself\r\n";
                }
                json!({"key":if scenario=="actor"{"other"}else{"me"}})
            } else if path.contains("/worklogs/search") {
                if matches!(scenario.as_str(), "retry_search" | "retry_read_429") && !failed {
                    failed = true;
                    status = if scenario == "retry_read_429" {
                        "429 Too Many Requests"
                    } else {
                        "503 Service Unavailable"
                    };
                    json!({"message":"Synthetic preflight only"})
                } else if matches!(
                    scenario.as_str(),
                    "marker"
                        | "exact_marker"
                        | "wrong_worker"
                        | "observe_exact"
                        | "observe_conflict"
                        | "observed_format"
                        | "observe_wrong_nested_id"
                        | "observe_wrong_nested_alias"
                        | "observe_wrong_top_id"
                        | "observe_malformed_id"
                        | "observe_matching_ids"
                        | "observe_lookup_failure"
                        | "observe_lookup_wrong_key"
                        | "observe_lookup_bad_id"
                ) {
                    let mut rows = json!([{"issue":{"key":"DEMO-1"},"comment":if matches!(scenario.as_str(),"marker"|"observe_conflict"){"wrong\n\n[ted:2026-12-15:DEMO-1]"}else{"fixture\n\n[ted:2026-12-15:DEMO-1]"},"worker":if scenario=="wrong_worker"{"other"}else{"me"},"attributes":{},"tempoWorklogId":9,"started":if scenario=="observed_format"{"2026-12-15 09:00:00.0"}else{"2026-12-15T09:00:00.000"},"timeSpentSeconds":3600}]);
                    match scenario.as_str() {
                        "observe_wrong_nested_id" => rows[0]["issue"]["id"] = json!("99"),
                        "observe_wrong_nested_alias" => rows[0]["issue"]["issueId"] = json!("99"),
                        "observe_wrong_top_id" => {
                            rows[0]["issue"]["id"] = json!("42");
                            rows[0]["originTaskId"] = json!(99);
                        }
                        "observe_malformed_id" => rows[0]["issueId"] = Value::Null,
                        "observe_matching_ids" => {
                            rows[0]["issue"]["id"] = json!("42");
                            rows[0]["issueId"] = json!(42);
                            rows[0]["originTaskId"] = json!("42");
                        }
                        _ => {}
                    }
                    rows
                } else if scenario.starts_with("detail_") {
                    let mut row = json!({"tempoWorklogId":9,"worker":"me","issue":{"key":"DEMO-1","id":"42"},"started":"2026-12-15T09:00:00.000","timeSpentSeconds":3600,"attributes":{}});
                    if scenario != "detail_missing_empty" {
                        row["comment"] = Value::Null;
                    }
                    if scenario == "detail_budget" {
                        json!([row.clone(), row.clone(), row.clone(), row])
                    } else if scenario == "detail_mixed_marker" {
                        let mut other = row.clone();
                        other["tempoWorklogId"] = json!(10);
                        json!([row, other])
                    } else {
                        json!([row])
                    }
                } else if scenario == "missing_comment" {
                    json!([{"worker":"me","issue":{"key":"DEMO-1"},"started":"2026-12-15T09:00:00.000"}])
                } else if scenario == "null_comment" {
                    json!([{"worker":"me","issue":{"key":"DEMO-1"},"started":"2026-12-15T09:00:00.000","comment":null}])
                } else if scenario == "empty_comment" {
                    json!([{"worker":"me","issue":{"key":"DEMO-1"},"started":"2026-12-15 09:00:00.000","comment":""}])
                } else if scenario == "mixed_marker_null" {
                    json!([{"worker":"me","issue":{"key":"DEMO-1"},"started":"2026-12-15T09:00:00","comment":"wrong\n\n[ted:2026-12-15:DEMO-1]"},{"worker":"me","issue":{"key":"DEMO-1"},"started":"2026-12-15T09:00:00","comment":null}])
                } else if scenario == "bad_comment" {
                    json!([{"worker":"me","issue":{"key":"DEMO-1"},"started":"2026-12-15T09:00:00.000","comment":42}])
                } else {
                    json!([])
                }
            } else if method == "GET" && path.ends_with("/worklogs/9") {
                details.fetch_add(1, Ordering::SeqCst);
                if scenario == "detail_failure" {
                    status = "503 Service Unavailable";
                }
                let mut detail = json!({"tempoWorklogId":if scenario=="detail_wrong_id"{99}else{9},"worker":if scenario=="detail_wrong_worker"{"other"}else{"me"},"issue":{"key":if scenario=="detail_wrong_key"{"OTHER-1"}else{"DEMO-1"},"id":if matches!(scenario.as_str(),"detail_wrong_issue"|"detail_wrong_marker_issue"){99}else{42}},"started":if scenario=="detail_wrong_start"{"2026-12-15T10:00:00.000"}else{"2026-12-15 09:00:00"},"timeSpentSeconds":3600,"attributes":{}});
                if scenario != "detail_missing" {
                    detail["comment"] = match scenario.as_str() {
                        "detail_null" => Value::Null,
                        "detail_marker"
                        | "detail_marker_alias_changed"
                        | "detail_wrong_marker_issue"
                        | "detail_mixed_marker"
                        | "detail_conflict" => {
                            json!(if scenario != "detail_conflict" {
                                "fixture\n\n[ted:2026-12-15:DEMO-1]"
                            } else {
                                "wrong\n\n[ted:2026-12-15:DEMO-1]"
                            })
                        }
                        _ => json!(""),
                    };
                }
                detail
            } else if method == "GET"
                && path.ends_with("/worklogs/10")
                && scenario == "detail_mixed_marker"
            {
                details.fetch_add(1, Ordering::SeqCst);
                json!({"tempoWorklogId":10,"worker":"me","issue":{"key":"DEMO-1","id":"42"},"started":"2026-12-15 09:00:00","timeSpentSeconds":3600,"attributes":{},"comment":null})
            } else if method == "GET" && path.ends_with("/work-attribute") {
                if scenario == "retry_catalog" && !failed {
                    failed = true;
                    status = "503 Service Unavailable";
                    json!({"message":"Synthetic catalog read failure"})
                } else if scenario == "catalog_duplicate" {
                    json!([{"key":"_Account_","id":1},{"key":"_Account_","id":2}])
                } else {
                    json!([{"key":"_Account_","id":1}])
                }
            } else if method == "GET" && path.contains("/issue/") {
                assert_eq!(path, "/rest/api/2/issue/DEMO-1?fields=summary");
                let issue_read_number = gets.fetch_add(1, Ordering::SeqCst) + 1;
                if scenario == "retry_issue" && !failed {
                    failed = true;
                    status = "503 Service Unavailable";
                }
                if scenario == "observe_lookup_failure" {
                    status = "503 Service Unavailable";
                }
                json!({"id":if matches!(scenario.as_str(),"noncanonical_id"|"observe_lookup_bad_id"){"+42"}else if matches!(scenario.as_str(),"detail_alias_changed"|"detail_marker_alias_changed")&&issue_read_number>1{"99"}else{"42"},"key":if matches!(scenario.as_str(),"wrong_issue"|"observe_lookup_wrong_key"){"OTHER-1"}else{"DEMO-1"}})
            } else if method == "POST"
                && (path.contains("/worklog?") || path.ends_with("/worklogs"))
            {
                seen.fetch_add(1, Ordering::SeqCst);
                if path.contains("/worklog?")
                    && path != "/rest/api/2/issue/42/worklog?adjustEstimate=leave"
                {
                    aliases.fetch_add(1, Ordering::SeqCst);
                }
                let _: Value = serde_json::from_slice(&body).unwrap();
                match scenario.as_str() {
                    "429" => {
                        status = "429 Too Many Requests";
                        extra = "Retry-After: 120\r\n";
                        json!({"message":"limited"})
                    }
                    "forged" => {
                        status = "500 Internal Server Error";
                        json!({"message":"HTTP 429 [Retry-After: 1]"})
                    }
                    "redirect_write" | "redirect_308" if !path.starts_with("/other/") => {
                        status = if scenario == "redirect_write" {
                            "307 Temporary Redirect"
                        } else {
                            "308 Permanent Redirect"
                        };
                        extra = if path.ends_with("/worklogs") {
                            "Location: /other/rest/tempo-timesheets/4/worklogs\r\n"
                        } else {
                            "Location: /other/rest/api/2/issue/DEMO-1/worklog?adjustEstimate=leave\r\n"
                        };
                        json!({})
                    }
                    "contradictory" if path.ends_with("/worklogs") => {
                        json!([{"tempoWorklogId":17,"worker":"other","timeSpentSeconds":3600}])
                    }
                    "contradictory" => {
                        json!({"id":"17","author":{"key":"other"},"timeSpentSeconds":3600})
                    }
                    "wrong_seconds" if path.ends_with("/worklogs") => {
                        json!([{"tempoWorklogId":17,"timeSpentSeconds":999}])
                    }
                    "wrong_seconds" => json!({"id":"17","timeSpentSeconds":999}),
                    "equiv_started" if path.ends_with("/worklogs") => {
                        json!([{"tempoWorklogId":17,"started":"2026-12-15 09:00:00.0"}])
                    }
                    "equiv_started" => json!({"id":"17","started":"2026-12-15T12:00:00+03:00"}),
                    "equiv_compact" if path.ends_with("/worklogs") => {
                        json!([{"tempoWorklogId":17,"started":"2026-12-15T09:00:00.000000"}])
                    }
                    "equiv_compact" => json!({"id":"17","started":"2026-12-15T04:00:00.0000-0500"}),
                    "bad_zone" if path.ends_with("/worklogs") => {
                        json!([{"tempoWorklogId":17,"started":"2026-12-15T09:00:00Z"}])
                    }
                    "bad_zone" => json!({"id":"17","started":"2026-12-15T09:00:00"}),
                    "bad_fraction" if path.ends_with("/worklogs") => {
                        json!([{"tempoWorklogId":17,"started":"2026-12-15T09:00:00.0000000001"}])
                    }
                    "bad_fraction" => {
                        json!({"id":"17","started":"2026-12-15T09:00:00.0000000001Z"})
                    }
                    "wrong_started" if path.ends_with("/worklogs") => {
                        json!([{"tempoWorklogId":17,"started":"2026-12-15T10:00:00.000"}])
                    }
                    "wrong_started" => json!({"id":"17","started":"2026-12-15T10:00:00.000+0000"}),
                    "wrong_receipt_issue" if path.ends_with("/worklogs") => {
                        json!([{"tempoWorklogId":17,"issue":{"key":"OTHER-1"}}])
                    }
                    "wrong_receipt_issue" => json!({"id":"17","issueId":"99"}),
                    // Server has reassigned the original key after the fresh
                    // preflight. It would accept POST to the old alias on a
                    // different issue; only ID-addressed transport is safe.
                    "renamed_alias" if !path.contains("/issue/42/") => {
                        json!({"id":"17","issueId":"99"})
                    }
                    "renamed_alias" => json!({"id":"17","issueId":"42","issue":{"key":"DEMO-1"}}),
                    "malformed" => json!({}),
                    "lost" => {
                        drop(w);
                        continue;
                    }
                    _ if path.ends_with("/worklogs") => json!([{"tempoWorklogId":17}]),
                    _ => json!({"id":"17"}),
                }
            } else {
                panic!("unexpected {method} {path}")
            };
            let body = data.to_string();
            w.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",body.len()).as_bytes()).await.unwrap();
        }
    });
    let backend = backend.to_owned();
    let out = timeout(
        Duration::from_secs(20),
        tokio::task::spawn_blocking(move || {
            let mut c = Command::new(env!("CARGO_BIN_EXE_radar"));
            c.current_dir(temp.path())
                .env("RADAR_SETTINGS_PATH", settings)
                .args([
                    "--json",
                    "--fresh",
                    "--no-daemon",
                    &backend,
                    "worklog-add",
                    "--date",
                    "2026-12-15",
                    "--start",
                    "09:00",
                    "--time",
                    "60m",
                    "--comment",
                    "fixture",
                    "--exact-context",
                    &context.to_string(),
                    "--exact-token",
                    &token,
                ]);
            if backend == "tempo" {
                c.args(["--idempotency-key", "[ted:2026-12-15:DEMO-1]"]);
                if cmd_scenario.starts_with("observe_") {
                    c.arg("--exact-observe-only");
                }
                match cmd_scenario.as_str() {
                    "attrs" | "catalog_duplicate" | "retry_catalog" => {
                        c.args(["--attr", "_Account_=a"]);
                    }
                    "wrong_attr" => {
                        c.args(["--attr", "_Account_=b"]);
                    }
                    "trim_attr" => {
                        c.args(["--attr", " _Account_=a"]);
                    }
                    "duplicate_attr" => {
                        c.args(["--attr", "_Account_=a", "--attr", "_Account_=a"]);
                    }
                    _ => {}
                }
            } else {
                c.args(["--utc-offset", "+00:00"]);
            }
            c.arg("DEMO-1");
            let first = c.output().unwrap();
            if cmd_scenario.starts_with("retry_") {
                assert!(
                    first.status.success(),
                    "{}",
                    String::from_utf8_lossy(&first.stderr)
                );
                let report: Value = serde_json::from_slice(&first.stdout).unwrap();
                assert_eq!(
                    report["outcome"],
                    if cmd_scenario == "retry_read_429" {
                        "rate_limited"
                    } else {
                        "not_dispatched"
                    }
                );
                assert_eq!(
                    first_writes.load(Ordering::SeqCst),
                    0,
                    "preflight failure must send no outward POST"
                );
                c.output().unwrap()
            } else {
                first
            }
        }),
    )
    .await
    .unwrap()
    .unwrap();
    if matches!(
        test_scenario,
        "exact_marker"
            | "observe_exact"
            | "observed_format"
            | "observe_wrong_nested_id"
            | "observe_wrong_nested_alias"
            | "observe_wrong_top_id"
            | "observe_malformed_id"
            | "observe_matching_ids"
            | "observe_lookup_failure"
            | "observe_lookup_wrong_key"
            | "observe_lookup_bad_id"
    ) {
        assert_eq!(
            issue_gets.load(Ordering::SeqCst),
            1,
            "observed candidate must perform one fresh issue identity GET"
        );
    }
    if test_scenario.starts_with("detail_") {
        assert_eq!(
            detail_gets.load(Ordering::SeqCst),
            if test_scenario == "detail_budget" {
                0
            } else if test_scenario == "detail_mixed_marker" {
                2
            } else {
                1
            },
            "bounded exact detail lookup"
        );
    }
    server.abort();
    assert_eq!(
        alias_posts.load(Ordering::SeqCst),
        0,
        "exact Jira POST must use verified numeric ID, never alias"
    );
    let result = if out.status.success() {
        Some(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        eprintln!("{}", String::from_utf8_lossy(&out.stderr));
        None
    };
    (result, writes.load(Ordering::SeqCst))
}
#[tokio::test]
async fn exact_actual_http_receipt_and_429_not_error_text() {
    for backend in ["jira", "tempo"] {
        for (case, outcome, count) in [
            ("ok", Some("confirmed"), 1),
            ("429", Some("rate_limited"), 1),
            ("forged", None, 1),
            ("malformed", None, 1),
            ("lost", None, 1),
            ("actor", Some("not_dispatched"), 0),
            ("wrong_token", None, 0),
            ("redirect_read", Some("not_dispatched"), 0),
            ("redirect_write", None, 1),
            ("redirect_308", None, 1),
            ("contradictory", None, 1),
            ("wrong_seconds", None, 1),
            ("wrong_started", None, 1),
            ("equiv_started", Some("confirmed"), 1),
            ("equiv_compact", Some("confirmed"), 1),
            ("bad_zone", None, 1),
            ("bad_fraction", None, 1),
            ("wrong_receipt_issue", None, 1),
        ] {
            let (result, writes) = run(backend, case).await;
            assert_eq!(writes, count, "{backend}/{case}");
            assert_eq!(
                result.as_ref().and_then(|r| r["outcome"].as_str()),
                outcome,
                "{backend}/{case}"
            );
            if case == "redirect_read" {
                assert!(result.as_ref().unwrap()["message"]
                    .as_str()
                    .unwrap()
                    .contains("refuses HTTP redirects"));
            }
            if case == "429" {
                assert_eq!(result.unwrap()["retry_after"], "120");
            }
        }
    }
    let (result, writes) = run("jira", "wrong_issue").await;
    assert_eq!(writes, 0);
    assert_eq!(result.unwrap()["outcome"], "not_dispatched");
    let (_, writes) = run("tempo", "wrong_issue").await;
    assert_eq!(writes, 0);
    for scenario in ["missing_comment", "null_comment", "bad_comment"] {
        let (result, writes) = run("tempo", scenario).await;
        assert_eq!(writes, 0);
        let report = result.unwrap();
        assert_eq!(report["outcome"], "blocked");
        assert_eq!(report["blocked_reason"], "ambiguous_search");
    }
    let (result, writes) = run("tempo", "empty_comment").await;
    assert_eq!(writes, 1);
    assert_eq!(result.unwrap()["outcome"], "confirmed");
    let (result, writes) = run("tempo", "mixed_marker_null").await;
    assert_eq!(writes, 0);
    assert_eq!(
        result.unwrap()["blocked_reason"],
        "existing_marker_conflict"
    );
    for scenario in ["wrong_attr", "trim_attr", "duplicate_attr"] {
        let (result, writes) = run("tempo", scenario).await;
        assert_eq!(writes, 0);
        assert!(result.is_none());
    }
    let (result, writes) = run("tempo", "catalog_duplicate").await;
    assert_eq!(writes, 0);
    assert_eq!(result.unwrap()["outcome"], "not_dispatched");
    let (result, writes) = run("tempo", "attrs").await;
    assert_eq!(writes, 1);
    assert_eq!(result.unwrap()["outcome"], "confirmed");
    let (result, writes) = run("tempo", "marker").await;
    assert_eq!(writes, 0);
    assert_eq!(result.unwrap()["outcome"], "blocked");
    let (result, writes) = run("tempo", "wrong_worker").await;
    assert_eq!(writes, 0);
    assert_eq!(result.unwrap()["outcome"], "blocked");
    let (result, writes) = run("tempo", "exact_marker").await;
    assert_eq!(writes, 0);
    assert_eq!(result.unwrap()["outcome"], "observed");
}

#[tokio::test]
async fn exact_jira_uses_verified_numeric_issue_id_not_mutable_key() {
    let (result, writes) = run("jira", "renamed_alias").await;
    assert_eq!(writes, 1);
    let result = result.unwrap();
    assert_eq!(result["outcome"], "confirmed");
    assert_eq!(result["issue"], "DEMO-1"); // immutable reviewed key in receipt
    assert_eq!(result["receipt_id"], "17");
    for scenario in ["wrong_issue", "noncanonical_id"] {
        let (result, writes) = run("jira", scenario).await;
        assert_eq!(writes, 0);
        assert_eq!(result.unwrap()["outcome"], "not_dispatched");
    }
}

#[tokio::test]
async fn tempo_preflight_read_failures_prove_no_dispatch_and_same_token_retry() {
    for scenario in [
        "retry_search",
        "retry_issue",
        "retry_catalog",
        "retry_read_429",
    ] {
        let (result, writes) = run("tempo", scenario).await;
        assert_eq!(writes, 1, "{scenario}");
        assert_eq!(result.unwrap()["outcome"], "confirmed");
    }
}

#[tokio::test]
async fn conflict_recheck_never_creates_even_if_existing_marker_disappears() {
    for scenario in ["observe_absent", "observe_conflict"] {
        let (result, writes) = run("tempo", scenario).await;
        assert_eq!(writes, 0);
        let report = result.unwrap();
        assert_eq!(report["outcome"], "blocked");
        assert_eq!(report["blocked_reason"], "existing_marker_conflict");
    }
    for scenario in ["observe_exact", "observed_format"] {
        let (result, writes) = run("tempo", scenario).await;
        assert_eq!(writes, 0);
        assert_eq!(result.unwrap()["outcome"], "observed");
    }
}

#[tokio::test]
async fn observed_marker_requires_fresh_exact_issue_id_and_no_conflicting_optional_ids() {
    for scenario in [
        "observe_wrong_nested_id",
        "observe_wrong_nested_alias",
        "observe_wrong_top_id",
        "observe_malformed_id",
        "observe_lookup_failure",
        "observe_lookup_wrong_key",
        "observe_lookup_bad_id",
    ] {
        let (result, writes) = run("tempo", scenario).await;
        assert_eq!(writes, 0, "{scenario}");
        let report = result.unwrap();
        assert_eq!(report["outcome"], "blocked", "{scenario}");
        assert_eq!(report["blocked_reason"], "existing_marker_conflict");
    }
    for scenario in ["observe_exact", "observe_matching_ids"] {
        let (result, writes) = run("tempo", scenario).await;
        assert_eq!(writes, 0);
        let report = result.unwrap();
        assert_eq!(report["outcome"], "observed");
        assert_eq!(report["receipt_id"], "9");
    }
}

#[tokio::test]
async fn exact_tempo_missing_comment_requires_bounded_identity_checked_detail() {
    for scenario in ["detail_null_empty", "detail_missing_empty"] {
        let (report, writes) = run("tempo", scenario).await;
        assert_eq!(writes, 1);
        assert_eq!(report.unwrap()["outcome"], "confirmed");
    }
    for scenario in [
        "detail_null",
        "detail_missing",
        "detail_wrong_id",
        "detail_wrong_issue",
        "detail_wrong_key",
        "detail_wrong_worker",
        "detail_wrong_start",
        "detail_failure",
        "detail_budget",
    ] {
        let (report, writes) = run("tempo", scenario).await;
        assert_eq!(writes, 0, "{scenario}");
        assert_eq!(report.unwrap()["outcome"], "blocked", "{scenario}");
    }
    let (report, writes) = run("tempo", "detail_alias_changed").await;
    assert_eq!(writes, 0);
    assert_eq!(report.unwrap()["outcome"], "not_dispatched");
    let (report, writes) = run("tempo", "detail_marker_alias_changed").await;
    assert_eq!(writes, 0);
    assert_eq!(
        report.unwrap()["blocked_reason"],
        "existing_marker_conflict"
    );
    let (report, writes) = run("tempo", "detail_marker").await;
    assert_eq!(writes, 0);
    assert_eq!(report.unwrap()["outcome"], "observed");
    let (report, writes) = run("tempo", "detail_wrong_marker_issue").await;
    assert_eq!(writes, 0);
    assert_eq!(
        report.unwrap()["blocked_reason"],
        "existing_marker_conflict"
    );
    let (report, writes) = run("tempo", "detail_mixed_marker").await;
    assert_eq!(writes, 0);
    assert_eq!(
        report.unwrap()["blocked_reason"],
        "existing_marker_conflict"
    );
    let (report, writes) = run("tempo", "detail_conflict").await;
    assert_eq!(writes, 0);
    assert_eq!(
        report.unwrap()["blocked_reason"],
        "existing_marker_conflict"
    );
}
