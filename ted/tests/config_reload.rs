use serde_json::{Value, json};
use std::time::Duration;
use ted::{
    config::TedConfig,
    daemon::{self, Exit, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn request(
    port: u16,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Option<Value> {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .ok()?;
    let body = body.map(|v| v.to_string()).unwrap_or_default();
    let req = format!(
        "{method} /api{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).await.ok()?;
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut bytes))
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    if !text.starts_with("HTTP/1.1 200 ") {
        return None;
    }
    serde_json::from_str(text.split_once("\r\n\r\n")?.1).ok()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn config_save_reloads_owned_daemon_twice_with_same_token_and_clean_stop() {
    let root = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let cfg_path = root.path().join("ted.toml");
    let state = root.path().join("state");
    let original = format!(
        "version=1\n[radar]\nexecutable='radar'\n[workflows]\ndirectory='workflows'\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nauto_send=false\nnotify=false\nrun_at='23:59'\n[update]\nenabled=false\nrepo='fixture/repo'\nbase='https://invalid.invalid'\n"
    );
    std::fs::write(&cfg_path, &original).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&original).unwrap(),
            config_path: cfg_path.clone(),
            radar_cwd: root.path().to_owned(),
            state_dir: state.clone(),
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
    assert!(
        request(port, "invalid", "GET", "/output", None)
            .await
            .is_none()
    );
    let output = request(port, token, "GET", "/output", None).await.unwrap();
    assert!(output["active"].is_array() && output["history"].is_array());
    // Installing names a release that the last check found; nothing was checked,
    // so neither a real tag nor a malformed one is accepted, and nothing changes.
    for tag in ["v2026.12.99", "../x"] {
        assert!(
            request(
                port,
                token,
                "POST",
                "/update/install",
                Some(json!({ "tag": tag, "manifest_sha256":"a".repeat(64), "source_id":"b".repeat(64) }))
            )
            .await
            .is_none()
        );
    }
    let stored = request(port, token, "GET", "/update", None).await.unwrap();
    assert_eq!(stored["state"], "unknown");
    assert!(stored["latest"].is_null());
    // Seed only synthetic read-only status. A valid tag with a different
    // manifest or source must be refused before any release network request.
    let checked = json!({
        "installed_version":"fixture", "installed_tag":"v1",
        "running_version":"fixture", "running_tag":"v1",
        "latest":"v2", "manifest_sha256":"a".repeat(64), "source_id":"b".repeat(64), "target_digest":"d".repeat(64),
        "state":"available", "detail":null, "notes_url":null, "checked_at":null, "tools":[]
    });
    let status_path = state.join("update-status.json");
    std::fs::write(&status_path, serde_json::to_vec(&checked).unwrap()).unwrap();
    for body in [
        json!({"tag":"v2","manifest_sha256":"c".repeat(64),"source_id":"b".repeat(64),"target_digest":"d".repeat(64)}),
        json!({"tag":"v2","manifest_sha256":"a".repeat(64),"source_id":"c".repeat(64),"target_digest":"d".repeat(64)}),
        json!({"tag":"v3","manifest_sha256":"a".repeat(64),"source_id":"b".repeat(64),"target_digest":"d".repeat(64)}),
        json!({"tag":"v2","manifest_sha256":"a".repeat(64),"source_id":"b".repeat(64),"target_digest":"e".repeat(64)}),
        json!({"tag":"v2","manifest_sha256":"a".repeat(64),"source_id":"b".repeat(64)}),
        json!({"tag":"v2"}),
    ] {
        assert!(
            request(port, token, "POST", "/update/install", Some(body))
                .await
                .is_none()
        );
    }
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(&status_path).unwrap()).unwrap(),
        checked
    );
    // Actual CLI: stale explicit digest is rejected before any release source
    // request. --status exposes the exact currently recorded digest.
    let mut cli = std::process::Command::new(env!("CARGO_BIN_EXE_ted"));
    let cli_status = cli
        .current_dir(root.path())
        .args(["update", "--status", "--config"])
        .arg(&cfg_path)
        .output()
        .unwrap();
    assert!(cli_status.status.success(), "{:?}", cli_status);
    let cli_status: Value = serde_json::from_slice(&cli_status.stdout).unwrap();
    assert_eq!(cli_status["target_digest"], "d".repeat(64));
    for digest in ["e".repeat(64), "invalid".into()] {
        let cli = std::process::Command::new(env!("CARGO_BIN_EXE_ted"))
            .current_dir(root.path())
            .args(["update", "--config"])
            .arg(&cfg_path)
            .args(["--target-digest", &digest])
            .output()
            .unwrap();
        assert!(!cli.status.success());
        assert!(
            String::from_utf8_lossy(&cli.stderr).contains("hedef özeti son denetimle eşleşmiyor")
        );
    }
    let same = std::process::Command::new(env!("CARGO_BIN_EXE_ted"))
        .current_dir(root.path())
        .args(["update", "--config"])
        .arg(&cfg_path)
        .args(["--target-digest", &"d".repeat(64)])
        .output()
        .unwrap();
    assert!(!same.status.success());
    // Source ID is deliberately synthetic; accepted digest reaches the existing
    // source validation, which refuses before any network request.
    assert!(
        String::from_utf8_lossy(&same.stderr).contains("sürüm/kaynak/manifest geçersiz"),
        "{:?}",
        same
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(&status_path).unwrap()).unwrap(),
        checked
    );
    std::fs::remove_file(status_path).unwrap();
    let mut runtime =
        request(port, token, "GET", "/config", None).await.unwrap()["runtime_id"].clone();
    for run_at in ["23:58", "23:57"] {
        let text = original.replace("23:59", run_at);
        let saved = request(
            port,
            token,
            "PUT",
            "/config",
            Some(json!({"text":text,"restart":true})),
        )
        .await
        .unwrap();
        assert_eq!(saved["restarting"], true);
        assert_eq!(saved["runtime_id"], runtime);
        let fresh = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(status) = request(port, token, "GET", "/status", None).await
                    && status["runtime_id"] != runtime
                {
                    break status;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(fresh["run_at"], run_at);
        assert!(request(port, token, "GET", "/output", None).await.unwrap()["history"].is_array());
        runtime = fresh["runtime_id"].clone();
        assert_eq!(
            std::fs::read_to_string(state.join("daemon.url")).unwrap(),
            url
        );
        assert!(
            !server.is_finished(),
            "the desktop daemon worker survives config reload"
        );
    }
    let identity = original.replace("state_dir='state'", "state_dir='other'");
    let saved = request(
        port,
        token,
        "PUT",
        "/config",
        Some(json!({"text":identity,"restart":true})),
    )
    .await
    .unwrap();
    assert_eq!(saved["requires_reopen"], true);
    assert_eq!(saved["restarting"], false);
    assert_eq!(
        request(port, token, "GET", "/status", None).await.unwrap()["runtime_id"],
        runtime
    );
    assert!(!root.path().join("other").exists());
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
