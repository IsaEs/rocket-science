//! Actual Radar CLI source metadata and provenanced absolute search against
//! an isolated loopback HTTP fixture. No company data or external network.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    process::{Command, Output},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
const QUERY: &str = "level:3";
const FROM: &str = "2026-12-15T10:00:00.000Z";
const TO: &str = "2026-12-15T10:01:00.000Z";
const TOKEN: &str = "SYNTHETIC_PRIVATE_TOKEN";
fn cfg(path: &Path, url: &str, token: &str) {
    std::fs::write(path,json!({
        "active_profile":"fixture","profiles":{"fixture":{"graylog_environments":{"test":{"url":url,"token":token}}}},
        "network":{"accept_invalid_certs":false,"timeout_seconds":3,"bypass_proxy":true},
        "cache":{"enabled":false}
    }).to_string()).unwrap();
}
async fn cli(settings: &Path, args: Vec<&str>) -> Output {
    let settings = settings.to_owned();
    let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
    tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_radar"))
            .current_dir(settings.parent().unwrap())
            .env("HOME", settings.parent().unwrap())
            .env("USERPROFILE", settings.parent().unwrap())
            .env("RADAR_SETTINGS_PATH", settings)
            .args([
                "--json",
                "--no-daemon",
                "--graylog-environment",
                "test",
                "graylog",
            ])
            .args(args)
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}
fn ok(o: Output) -> Value {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap()
}
fn search() -> Vec<&'static str> {
    vec![
        "search",
        "--query",
        QUERY,
        "--from",
        FROM,
        "--to",
        TO,
        "--limit",
        "5",
        "--stream-id",
        "s1",
        "--provenance",
    ]
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_digest_is_local_and_window_marker_is_stamped_by_exact_search() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = tmp.path().join("settings.json");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    // Source-id must not resolve the missing token or contact Graylog.
    cfg(&settings, &url, "ENV:RADAR_PROVENANCE_TEST_UNSET_SECRET");
    let source = ok(cli(&settings, vec!["source-id"]).await);
    let source_id = source["source_id"].as_str().unwrap();
    assert_eq!(source["version"], 1);
    assert_eq!(source_id.len(), 64);
    assert!(!source.to_string().contains(&url));
    assert!(!source.to_string().contains("UNSET_SECRET"));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), listener.accept())
            .await
            .is_err()
    );
    cfg(&settings, &url, TOKEN);
    assert_eq!(ok(cli(&settings, vec!["source-id"]).await), source);
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = hits.clone();
    let server = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut read = BufReader::new(read);
            let mut first = String::new();
            read.read_line(&mut first).await.unwrap();
            loop {
                let mut line = String::new();
                read.read_line(&mut line).await.unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            seen.fetch_add(1, Ordering::SeqCst);
            assert!(
                first.starts_with("GET /api/search/universal/absolute?"),
                "{first}"
            );
            assert!(first.contains("filter=streams%3As1"), "{first}");
            let body=json!({"messages":[],"_radar_provenance":{"version":0,"source_id":"forged","window_id":"forged"}}).to_string();
            write.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        }
    });
    let data = ok(cli(&settings, search()).await);
    let expected = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!([
                "radar-graylog-window-v1",
                QUERY,
                FROM,
                TO,
                5,
                "s1"
            ]))
            .unwrap()
        )
    );
    assert_eq!(
        data["_radar_provenance"],
        json!({"version":1,"source_id":source_id,"window_id":expected})
    );
    assert!(!data.to_string().contains(TOKEN));
    assert!(!data.to_string().contains(&url));
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    // Unfiltered and clamped scans cannot mint a marker.
    assert!(!cli(
        &settings,
        vec![
            "search",
            "--query",
            QUERY,
            "--from",
            FROM,
            "--to",
            TO,
            "--provenance"
        ]
    )
    .await
    .status
    .success());
    assert!(!cli(
        &settings,
        vec![
            "search",
            "--query",
            QUERY,
            "--from",
            FROM,
            "--to",
            TO,
            "--limit",
            "301",
            "--stream-id",
            "s1",
            "--provenance"
        ]
    )
    .await
    .status
    .success());
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    server.abort();

    // A changed endpoint must be a different configured source identity.
    let redirect = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let next = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect_url = format!("http://{}", redirect.local_addr().unwrap());
    let next_url = format!("http://{}/other", next.local_addr().unwrap());
    cfg(&settings, &redirect_url, TOKEN);
    assert_ne!(ok(cli(&settings, vec!["source-id"]).await), source);
    let task = tokio::spawn(async move {
        let (stream, _) = redirect.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut read = BufReader::new(read);
        loop {
            let mut line = String::new();
            read.read_line(&mut line).await.unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
        }
        write.write_all(format!("HTTP/1.1 302 Found\r\nLocation: {next_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    });
    assert!(
        !cli(&settings, search()).await.status.success(),
        "redirect must fail rather than stamp a different endpoint"
    );
    task.await.unwrap();
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), next.accept())
            .await
            .is_err()
    );
}
