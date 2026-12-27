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

async fn run(backend: &str, scenario: &str) -> (Option<Value>, usize) {
    let temp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let settings = temp.path().join("settings.json");
    std::fs::write(&settings,json!({"active_profile":"fixture","profiles":{"fixture":{"jira":{"url":url,"token":"synthetic"}}},"network":{"accept_invalid_certs":false,"timeout_seconds":3,"bypass_proxy":true},"cache":{"enabled":false}}).to_string()).unwrap();
    let context = json!({"profile":"fixture","site":format!("{url}/rest/api/2"),"actor":"me"});
    let scenario = scenario.to_owned();
    let writes = Arc::new(AtomicUsize::new(0));
    let seen = writes.clone();
    let server = tokio::spawn(async move {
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
                json!({"key":if scenario=="actor"{"other"}else{"me"}})
            } else if path.contains("/worklogs/search") {
                if matches!(
                    scenario.as_str(),
                    "marker" | "exact_marker" | "wrong_worker"
                ) {
                    json!([{"issue":{"key":"DEMO-1"},"comment":if scenario=="marker"{"wrong\n\n[ted:2026-12-15:DEMO-1]"}else{"fixture\n\n[ted:2026-12-15:DEMO-1]"},"worker":if scenario=="wrong_worker"{"other"}else{"me"},"attributes":{},"tempoWorklogId":9,"started":"2026-12-15T09:00:00.000","timeSpentSeconds":3600}])
                } else {
                    json!([])
                }
            } else if method == "GET" && path.contains("/issue/") {
                json!({"id":"42","key":"DEMO-1"})
            } else if method == "POST"
                && (path.contains("/worklog?") || path.ends_with("/worklogs"))
            {
                seen.fetch_add(1, Ordering::SeqCst);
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
                    &"a".repeat(64),
                ]);
            if backend == "tempo" {
                c.args(["--idempotency-key", "[ted:2026-12-15:DEMO-1]"]);
            } else {
                c.args(["--utc-offset", "+00:00"]);
            }
            c.arg("DEMO-1").output().unwrap()
        }),
    )
    .await
    .unwrap()
    .unwrap();
    server.abort();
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
        ] {
            let (result, writes) = run(backend, case).await;
            assert_eq!(writes, count, "{backend}/{case}");
            assert_eq!(
                result.as_ref().and_then(|r| r["outcome"].as_str()),
                outcome,
                "{backend}/{case}"
            );
            if case == "429" {
                assert_eq!(result.unwrap()["retry_after"], "120");
            }
        }
    }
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
