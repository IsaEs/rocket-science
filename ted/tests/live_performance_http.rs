// Actual token-protected loopback entry point on a disposable TED instance.
// Only its own process counters; no arbitrary process selection or workload.
use serde_json::Value;
use std::time::Duration;
use ted::{
    config::TedConfig,
    daemon::{self, Exit, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn sample(port: u16, token: &str, origin: &str, method: &str) -> (u16, Value) {
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let req = format!(
        "{method} /api/performance/sample HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nX-Ted-Token: {token}\r\nConnection: close\r\n\r\n"
    );
    socket.write_all(req.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), socket.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    let response = String::from_utf8(bytes).unwrap();
    let (header, body) = response.split_once("\r\n\r\n").unwrap();
    (
        header.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(body).unwrap_or(Value::Null),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_authenticated_loopback_gets_own_process_metadata() {
    let root = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let cfg_path = root.path().join("ted.toml");
    let raw = format!(
        "version=1\n[radar]\nexecutable='fixture-unavailable'\nno_daemon=true\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nauto_send=false\nnotify=false\nrun_at='23:59'\n[workflows]\ndirectory='workflows'\nrunner=false\n[deploy]\nenabled=false\n[jenkins]\nenabled=false\n[pr_gate]\nenabled=false\n[update]\nenabled=false\n"
    );
    std::fs::write(&cfg_path, &raw).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&raw).unwrap(),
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
    let token = url.split_once("#token=").unwrap().1;
    let origin = format!("http://127.0.0.1:{port}");
    assert_eq!(sample(port, "wrong", &origin, "GET").await.0, 401);
    assert_eq!(
        sample(port, token, "http://invalid.invalid", "GET").await.0,
        403
    );
    assert_eq!(sample(port, token, &origin, "POST").await.0, 405);
    let (code, first) = sample(port, token, &origin, "GET").await;
    assert_eq!(code, 200);
    assert_eq!(first["schema_version"], 1);
    assert_eq!(first["scope"], "ted_daemon_process_only");
    assert_eq!(first.as_object().unwrap().len(), 5);
    assert_eq!(first["resources"].as_object().unwrap().len(), 4);
    assert!(first.get("pid").is_none());
    assert!(first.get("process_token").is_none());
    let (code, second) = sample(port, token, &origin, "GET").await;
    assert_eq!(code, 200);
    assert!(second["elapsed_ms"].as_u64().unwrap() >= first["elapsed_ms"].as_u64().unwrap());
    stop_tx.send(()).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        Exit::Stopped
    );
}
