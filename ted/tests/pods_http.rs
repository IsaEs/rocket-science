//! Synthetic authenticated loopback, CLI and MCP pod log regressions.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn fake_radar(dir: &Path) -> PathBuf {
    let radar = dir.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args(["--edition=2021", "tests/fixtures/fake-pod-radar.rs", "-o"])
            .arg(&radar)
            .status()
            .unwrap()
            .success()
    );
    radar
}

fn cli(cfg: &Path, cwd: &Path, args: &[&str]) -> Result<Value, String> {
    let p = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["pods", args[0], "--config"])
        .arg(cfg)
        .arg("--cwd")
        .arg(cwd)
        .args(&args[1..])
        .output()
        .unwrap();
    if p.status.success() {
        Ok(serde_json::from_slice(&p.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&p.stderr).into_owned())
    }
}
fn mcp(cfg: &Path, cwd: &Path, name: &str, args: Value) -> Result<Value, String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["mcp", "--config"])
        .arg(cfg)
        .arg("--cwd")
        .arg(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let req = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
    writeln!(child.stdin.take().unwrap(), "{req}").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    let result = &value["result"];
    let body = result["content"][0]["text"].as_str().unwrap();
    if result["isError"] == true {
        Err(body.into())
    } else {
        Ok(serde_json::from_str(body).unwrap())
    }
}

async fn http(port: u16, token: &str, origin: &str, url: &str, body: Option<Value>) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.map(|v| v.to_string()).unwrap_or_default();
    let request = format!(
        "{method} {url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(15), stream.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8(bytes).unwrap()
}
fn parse(response: String) -> Value {
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pod_container_and_namespace_are_consistent_and_auth_errors_are_visible() {
    let tmp = tempfile::tempdir().unwrap();
    let radar = fake_radar(tmp.path());
    let cfg_path = tmp.path().join("ted.toml");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let config = format!(
        "version=1\n[radar]\nexecutable={}\n[workflows]\ndirectory='workflows'\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n",
        serde_json::to_string(&radar.to_string_lossy()).unwrap(),
    );
    std::fs::write(&cfg_path, &config).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&config).unwrap(),
            config_path: cfg_path.clone(),
            radar_cwd: tmp.path().to_path_buf(),
            state_dir: tmp.path().join("state"),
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
    let list = parse(http(port, token, &origin, "/api/pods?namespace=demo", None).await);
    assert_eq!(list["pods"][0]["containers"], json!(["app", "sidecar"]));
    assert_eq!(
        list["pods"][0]["optional_containers"],
        json!(["init", "debugger"])
    );
    assert_eq!(list["complete"], true);
    assert_eq!(list["warnings"], json!([]));
    assert_eq!(
        list,
        cli(&cfg_path, tmp.path(), &["list", "--namespace", "demo"]).unwrap()
    );
    assert_eq!(
        list,
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_pods_list",
            json!({"namespace":"demo"})
        )
        .unwrap()
    );

    std::fs::write(tmp.path().join("pod-partial-list"), "").unwrap();
    let partial = parse(http(port, token, &origin, "/api/pods?namespace=demo", None).await);
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["pods"], list["pods"]);
    assert_eq!(partial["warnings"].as_array().unwrap().len(), 1);
    assert_eq!(
        partial,
        cli(&cfg_path, tmp.path(), &["list", "--namespace", "demo"]).unwrap()
    );
    assert_eq!(
        partial,
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_pods_list",
            json!({"namespace":"demo"})
        )
        .unwrap()
    );

    let base = "/api/pods/logs?namespace=demo&tail=100&pod=demo-pod";
    let selected = format!("{base}&container=sidecar");
    let log = parse(http(port, token, &origin, &selected, None).await);
    assert_eq!(log["logs"], "SIDECAR");
    assert_eq!(
        log,
        cli(
            &cfg_path,
            tmp.path(),
            &[
                "logs",
                "demo-pod",
                "--namespace",
                "demo",
                "--tail",
                "100",
                "--container",
                "sidecar"
            ]
        )
        .unwrap()
    );
    assert_eq!(
        log,
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_pods_logs",
            json!({"namespace":"demo","tail":100,"pod":"demo-pod","container":"sidecar"})
        )
        .unwrap()
    );
    assert_eq!(
        parse(http(port, token, &origin, base, None).await)["logs"],
        "DEFAULT"
    );
    let optional = parse(
        http(
            port,
            token,
            &origin,
            &format!("{base}&container=init"),
            None,
        )
        .await,
    );
    assert_eq!(optional["logs"], "INIT");
    assert_eq!(
        optional,
        cli(
            &cfg_path,
            tmp.path(),
            &[
                "logs",
                "demo-pod",
                "--namespace",
                "demo",
                "--tail",
                "100",
                "--container",
                "init"
            ]
        )
        .unwrap()
    );
    assert_eq!(
        optional,
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_pods_logs",
            json!({"namespace":"demo","tail":100,"pod":"demo-pod","container":"init"})
        )
        .unwrap()
    );

    let path = tmp.path().join("pod-requests");
    let before = std::fs::read_to_string(&path).unwrap();
    assert!(
        http(port, "invalid-token", &origin, &selected, None)
            .await
            .starts_with("HTTP/1.1 401")
    );
    assert!(
        http(port, token, "https://fixture.invalid", &selected, None)
            .await
            .starts_with("HTTP/1.1 403")
    );
    assert_eq!(
        before
            .lines()
            .filter(|line| line.contains("--container sidecar"))
            .count(),
        3
    );
    let denied = http(
        port,
        token,
        &origin,
        &format!("{base}&container=--tail"),
        None,
    )
    .await;
    assert!(denied.starts_with("HTTP/1.1 400"));
    assert!(
        cli(
            &cfg_path,
            tmp.path(),
            &[
                "logs",
                "demo-pod",
                "--namespace",
                "demo",
                "--tail",
                "100",
                "--container=--tail"
            ]
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_pods_logs",
            json!({"namespace":"demo","tail":100,"pod":"demo-pod","container":"--tail"})
        )
        .is_err()
    );
    assert!(
        http(
            port,
            token,
            &origin,
            "/api/pods/logs?namespace=demo&tail=100&pod=bad..pod",
            None
        )
        .await
        .starts_with("HTTP/1.1 400")
    );
    assert!(
        cli(
            &cfg_path,
            tmp.path(),
            &["logs", "bad..pod", "--namespace", "demo", "--tail", "100"]
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_pods_logs",
            json!({"namespace":"demo","tail":100,"pod":"bad..pod"})
        )
        .is_err()
    );
    assert_eq!(
        before,
        std::fs::read_to_string(&path).unwrap(),
        "invalid container never dispatched"
    );

    std::fs::write(tmp.path().join("pod-auth-failure"), "").unwrap();
    let auth = http(port, token, &origin, "/api/pods?namespace=demo", None).await;
    assert!(auth.starts_with("HTTP/1.1 400"), "{auth}");
    assert!(auth.contains("403 Forbidden"), "{auth}");
    assert!(auth.contains("SSO/MFA"), "{auth}");
    assert!(
        cli(&cfg_path, tmp.path(), &["list", "--namespace", "demo"])
            .unwrap_err()
            .contains("403 Forbidden")
    );
    assert!(
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_pods_list",
            json!({"namespace":"demo"})
        )
        .unwrap_err()
        .contains("403 Forbidden")
    );
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}
