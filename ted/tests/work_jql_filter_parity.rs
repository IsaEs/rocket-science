//! Synthetic configured JQL view parity: actual CLI, MCP, authenticated HTTP.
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
    let binary = dir.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
            .arg(&binary)
            .status()
            .unwrap()
            .success()
    );
    binary
}

fn cli(config: &Path, cwd: &Path, group: &str, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(env!("CARGO_BIN_EXE_ted"))
        .arg(group)
        .arg("--config")
        .arg(config)
        .arg("--cwd")
        .arg(cwd)
        .env("TED_TOOLS_LOG_DIR", cwd.join("error-logs"))
        .args(args)
        .output()
        .unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn rpc(config: &Path, cwd: &Path, request: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .arg("mcp")
        .arg("--config")
        .arg(config)
        .arg("--cwd")
        .arg(cwd)
        .env("TED_TOOLS_LOG_DIR", cwd.join("error-logs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

fn mcp(config: &Path, cwd: &Path, name: &str, args: Value) -> Result<Value, String> {
    let result = rpc(
        config,
        cwd,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
    );
    let payload = result["content"][0]["text"].as_str().unwrap();
    if result["isError"] == true {
        Err(payload.to_string())
    } else {
        Ok(serde_json::from_str(payload).unwrap())
    }
}

async fn http(port: u16, token: &str, origin: &str, method: &str, uri: &str) -> String {
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let req = format!(
        "{method} {uri} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nX-Ted-Token: {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    socket.write_all(req.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(if uri.ends_with("/check") { 40 } else { 15 }),
        socket.read_to_end(&mut bytes),
    )
    .await
    .unwrap()
    .unwrap();
    String::from_utf8(bytes).unwrap()
}
fn body(response: String) -> Value {
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn named_issue_filters_parity_and_default_cache_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let radar = fake_radar(root);
    std::fs::write(root.join("named-filter-fixture"), "").unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let cfg_path = root.join("ted.toml");
    let config = format!(
        r#"version=1
[radar]
executable={}
no_daemon=true
timeout_seconds=10
[workflows]
directory="workflows"
[daemon]
port={port}
state_dir="state"
[worklog]
notify=false
auto_send=false
run_at="23:59"
[update]
enabled=false
[jira]
jql="project = DEFAULTDEMO"
[[jira.filters]]
id="my-development"
label="Testteki işlerim"
enabled=true
jql="project = FILTERDEMO"
parent_jql="status = Test"
[[jira.filters]]
id="partial"
label="Partial"
enabled=true
jql="project = PARTIALDEMO"
[[jira.filters]]
id="disabled"
label="Disabled"
enabled=false
jql="project = FILTERDEMO"
"#,
        serde_json::to_string(&radar.to_string_lossy()).unwrap()
    );
    std::fs::write(&cfg_path, &config).unwrap();
    let queries = || std::fs::read_to_string(root.join("named-filter-queries")).unwrap_or_default();
    let tool = "ted_workspace_issues";
    let names = cli(&cfg_path, root, "issues", &["--list-filters"]).unwrap();
    assert_eq!(
        names,
        mcp(&cfg_path, root, tool, json!({"list_filters":true})).unwrap()
    );
    assert_eq!(
        names,
        json!({"filters":[{"id":"my-development","label":"Testteki işlerim"},{"id":"partial","label":"Partial"}]})
    );
    assert!(queries().is_empty(), "listing filters must not query Jira");
    assert!(mcp(&cfg_path, root, tool, json!({"filter":"disabled"})).is_err());
    assert!(cli(&cfg_path, root, "issues", &["--filter", "unknown"]).is_err());
    assert!(queries().is_empty());
    let view = cli(&cfg_path, root, "issues", &["--filter", "my-development"]).unwrap();
    assert_eq!(
        view,
        mcp(&cfg_path, root, tool, json!({"filter":"my-development"})).unwrap()
    );
    assert_eq!(view["filter"], "my-development");
    assert_eq!(view["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(view["tasks"][0]["key"], "DEMO-1");
    assert_eq!(view["tasks"][0]["status"], "Test");
    assert_eq!(view["tasks"][0]["children"].as_array().unwrap().len(), 1);
    assert_eq!(view["tasks"][0]["children"][0]["key"], "DEMO-3");
    assert_eq!(
        queries()
            .matches("key in (DEMO-1,DEMO-8) AND (status = Test)")
            .count(),
        2
    );
    assert!(cli(&cfg_path, root, "issues", &["--filter", "partial"]).is_err());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&config).unwrap(),
            config_path: cfg_path,
            radar_cwd: root.to_path_buf(),
            state_dir: root.join("state"),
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
    assert_eq!(
        body(http(port, token, &origin, "GET", "/api/issues?list_filters=1").await),
        names
    );
    let default = body(http(port, token, &origin, "GET", "/api/issues").await);
    assert_eq!(default["filters"], names["filters"]);
    assert_eq!(default["tasks"].as_array().unwrap().len(), 2);
    let count_default = queries().matches("project = DEFAULTDEMO").count();
    assert_eq!(
        body(
            http(
                port,
                token,
                &origin,
                "GET",
                "/api/issues?filter=my-development"
            )
            .await
        ),
        view
    );
    assert!(
        http(port, token, &origin, "GET", "/api/issues?filter=partial")
            .await
            .starts_with("HTTP/1.1 502")
    );
    assert_eq!(
        body(http(port, token, &origin, "GET", "/api/issues").await),
        default
    );
    assert_eq!(
        queries().matches("project = DEFAULTDEMO").count(),
        count_default,
        "custom view must not pollute default cache"
    );
    let observed = queries();
    assert!(
        http(port, token, &origin, "GET", "/api/issues?filter=disabled")
            .await
            .starts_with("HTTP/1.1 502")
    );
    assert_eq!(queries(), observed);
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}
