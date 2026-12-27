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
            let payload = if path.ends_with("/whoami") {
                if scenario == "actor" {
                    "other".to_owned()
                } else {
                    "me".to_owned()
                }
            } else if path.ends_with("/merge") {
                json!({"conflicted":scenario=="conflict"}).to_string()
            } else if path.contains("/build-status/") {
                json!({"values":[{"state":if scenario=="build"{"FAILED"}else{"SUCCESSFUL"}}]})
                    .to_string()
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
                json!({"status":"APPROVED","user":{"slug":if scenario=="response_actor"{"other"}else{"me"}},"lastReviewedCommit":if scenario=="response_head"{TARGET}else{HEAD}}).to_string()
            } else {
                assert!(path.ends_with("/pull-requests/42"), "{path}");
                reads += 1;
                json!({"id":42,"state":if scenario=="closed"{"MERGED"}else{"OPEN"},"draft":scenario=="draft","author":{"user":{"slug":if scenario=="own"{"me"}else{"dev"}}},
                 "fromRef":{"displayId":"feature/x","latestCommit":if scenario=="head"||scenario=="late_head"&&reads>1{TARGET}else{HEAD}},
                 "toRef":{"displayId":"main","latestCommit":if scenario=="target"||scenario=="late_target"&&reads>1{HEAD}else{TARGET},"repository":{"project":{"key":"CORE"},"slug":"svc"}},
                 "reviewers":[{"user":{"slug":if scenario=="not_reviewer"{"other"}else{"me"}},"status":if scenario=="already"{"APPROVED"}else{"UNAPPROVED"}}]}).to_string()
            };
            w.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",payload.len()).as_bytes()).await.unwrap();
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
                .args([
                    "--json",
                    "--fresh",
                    "--no-daemon",
                    "bb",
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
