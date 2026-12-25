//! The request pist sends when a service crashes, against a real daemon: right token and
//! loopback Origin start exactly one run; a missing token or a foreign Origin is refused.
use serde_json::json;
use std::time::Duration;
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Same bytes as `pist::ted_link::request` (keep in step with pist/src/ted_link.rs).
fn pist_request(port: u16, token: &str, origin: Option<&str>, body: &str) -> String {
    let authority = format!("127.0.0.1:{port}");
    let origin = origin.map_or(String::new(), |o| format!("Origin: {o}\r\n"));
    format!(
        "POST /api/workflow/trigger HTTP/1.1\r\nHost: {authority}\r\n{origin}X-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

async fn send(port: u16, request: String) -> (u16, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, text.split_once("\r\n\r\n").unwrap().1.to_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pist_crash_request_starts_one_run_and_foreign_requests_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let wf = root.path().join("workflows");
    std::fs::create_dir_all(&wf).unwrap();
    std::fs::write(
        wf.join("crash.toml"),
        r#"
version = 1
id = "crash-note"
[[triggers]]
type = "event"
source = "pist.service_crashed"
[[steps]]
id = "name"
action = { type = "extract", from = "${event.service}", pattern = "[a-z-]+" }
"#,
    )
    .unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let cfg = format!(
        "version=1\n[radar]\nexecutable='radar'\n[workflows]\ndirectory='workflows'\nrunner=true\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nauto_send=false\nnotify=false\nrun_at='23:59'\n[update]\nenabled=false\n"
    );
    let cfg_path = root.path().join("ted.toml");
    std::fs::write(&cfg_path, &cfg).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&cfg).unwrap(),
            config_path: cfg_path,
            radar_cwd: root.path().to_owned(),
            state_dir: root.path().join("state"),
            open_browser: false,
            keep_session: false,
        },
        ready_tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1.to_owned();
    let body = json!({"trigger":"pist.service_crashed","inputs":{"profile":"dev","service":"payment-api","detail":"exit 1","at":"1"}}).to_string();
    let origin = format!("http://127.0.0.1:{port}");

    let (status, reply) = send(port, pist_request(port, &token, Some(&origin), &body)).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&reply).unwrap()["runs"][0]["already_ran"],
        false
    );
    // The same crash again does not start a second run.
    let (status, reply) = send(port, pist_request(port, &token, Some(&origin), &body)).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&reply).unwrap()["runs"][0]["already_ran"],
        true
    );
    assert_eq!(
        ted::workflow_run::RunStore::new(&root.path().join("state"))
            .list()
            .unwrap()
            .len(),
        1
    );
    // No Origin on a POST, or someone else's Origin, stays refused (the guard is not loosened).
    assert_eq!(
        send(port, pist_request(port, &token, None, &body)).await.0,
        403
    );
    assert_eq!(
        send(
            port,
            pist_request(port, &token, Some("http://evil.example"), &body)
        )
        .await
        .0,
        403
    );
    assert_eq!(
        send(port, pist_request(port, "wrong", Some(&origin), &body))
            .await
            .0,
        401
    );

    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
