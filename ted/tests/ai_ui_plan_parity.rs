//! Actual stdin CLI, STDIO MCP and authenticated loopback HTTP parity.
//! Only synthetic local configuration; no user, model, provider or process action.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn run(root: &Path, args: &[&str], data: &[u8]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ted"));
    c.args(args).current_dir(root).env_clear();
    for key in ["SystemRoot", "WINDIR", "COMSPEC"] {
        if let Some(value) = std::env::var_os(key) {
            c.env(key, value);
        }
    }
    for key in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TMP",
        "TEMP",
        "XDG_CONFIG_HOME",
    ] {
        c.env(key, root);
    }
    c.env("TED_TOOLS_LOG_DIR", root.join("error-logs"));
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(data);
    child.wait_with_output().unwrap()
}

fn cli(root: &Path, raw: &[u8]) -> Result<Value, String> {
    let out = run(root, &["agent", "ui-plan", "preview"], raw);
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        assert!(out.stdout.is_empty());
        Err(String::from_utf8_lossy(&out.stderr).into())
    }
}

fn rpc(root: &Path, config: &Path, req: Value) -> Value {
    let line = format!("{req}\n");
    let out = run(
        root,
        &[
            "mcp",
            "--config",
            config.to_str().unwrap(),
            "--cwd",
            root.to_str().unwrap(),
        ],
        line.as_bytes(),
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
}
fn mcp(root: &Path, config: &Path, name: &str, args: Value) -> Result<Value, String> {
    let response = rpc(
        root,
        config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
    );
    let body = response["content"][0]["text"].as_str().unwrap();
    if response["isError"] == true {
        Err(body.into())
    } else {
        Ok(serde_json::from_str(body).unwrap())
    }
}
async fn http(port: u16, token: &str, route: &str, raw: &str) -> (u16, String) {
    http_origin(port, token, route, raw, &format!("http://127.0.0.1:{port}")).await
}
async fn http_origin(
    port: u16,
    token: &str,
    route: &str,
    raw: &str,
    origin: &str,
) -> (u16, String) {
    let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let req = format!(
        "POST {route} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{raw}",
        raw.len()
    );
    tcp.write_all(req.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), tcp.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    let response = String::from_utf8(bytes).unwrap();
    let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
    (
        status,
        response.split_once("\r\n\r\n").unwrap().1.to_string(),
    )
}
fn snapshot(root: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    fn visit(root: &Path, dir: &Path, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                visit(root, &path, out);
            } else {
                out.push((
                    path.strip_prefix(root).unwrap().into(),
                    std::fs::read(path).unwrap(),
                ));
            }
        }
    }
    let mut out = Vec::new();
    visit(root, root, &mut out);
    out.sort();
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_preview_parity_no_execution_or_data_reflection() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let state = root.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("sentinel"), "synthetic-local-record").unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let text = format!(
        "version=1\n[radar]\nexecutable='unavailable-ai-ui-radar'\n[workflows]\ndirectory='workflows'\nrunner=false\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[deploy]\nenabled=false\n[jenkins]\nenabled=false\n[pr_gate]\nenabled=false\n"
    );
    let config = root.join("ted.toml");
    std::fs::write(&config, &text).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let running = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&text).unwrap(),
            config_path: config.clone(),
            radar_cwd: root.clone(),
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
    let before = snapshot(&state);
    let registered = rpc(
        &root,
        &config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    );
    let names = registered["tools"].as_array().unwrap();
    let tool = names
        .iter()
        .find(|t| t["name"] == "ted_ai_ui_preview")
        .unwrap();
    assert_eq!(
        tool["annotations"],
        json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false})
    );
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    assert!(!names.iter().any(|t| {
        t["name"]
            .as_str()
            .is_some_and(|n| n.starts_with("ted_ai_ui_") && n != "ted_ai_ui_preview")
    }));

    // Exact upper-limit valid JSON (including escaped transport whitespace).
    let basic = r#"{"schema_version":1,"actions":[{"action":"open_output"},{"action":"open_agent_manager"}]}"#;
    let full = format!("{basic}{}", "\n".repeat(4096 - basic.len()));
    let mut previews = Vec::new();
    for raw in [basic, full.as_str()] {
        let direct = cli(&root, raw.as_bytes()).unwrap();
        let args = json!({"proposal":raw});
        assert_eq!(
            direct,
            mcp(&root, &config, "ted_ai_ui_preview", args.clone()).unwrap()
        );
        let (code, body) = http(port, token, "/api/ai-ui/preview", &args.to_string()).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(direct, serde_json::from_str::<Value>(&body).unwrap());
        assert_eq!(direct["preview_only"], true);
        assert_eq!(direct["automatic_execution"], false);
        assert_eq!(direct["steps"][0]["action"], "open_output");
        previews.push(direct["revision"].clone());
    }
    assert_ne!(previews[0], previews[1]);
    let search = r#"{"schema_version":1,"actions":[{"action":"open_live_agents"},{"action":"search_agent_issue","issue":"DEMO-42"},{"action":"open_output_errors"}]}"#;
    let direct = cli(&root, search.as_bytes()).unwrap();
    let args = json!({"proposal":search});
    assert_eq!(
        direct,
        mcp(&root, &config, "ted_ai_ui_preview", args.clone()).unwrap()
    );
    let (code, body) = http(port, token, "/api/ai-ui/preview", &args.to_string()).await;
    assert_eq!(code, 200);
    assert_eq!(direct, serde_json::from_str::<Value>(&body).unwrap());
    assert_eq!(direct["steps"][1]["issue"], "DEMO-42");
    assert!(direct["steps"][0].get("issue").is_none());

    assert_eq!(
        http_origin(
            port,
            token,
            "/api/ai-ui/preview",
            &json!({"proposal":basic}).to_string(),
            "https://foreign.invalid"
        )
        .await
        .0,
        403
    );
    assert_eq!(
        http(
            port,
            "wrong",
            "/api/ai-ui/preview",
            &json!({"proposal":basic}).to_string()
        )
        .await
        .0,
        401
    );
    let invalid=[
        r#"{"schema_version":1,"actions":[{"action":"open_output","action":"open_agent_manager"}]}"#.to_string(),
        r#"{"schema_version":1,"actions":[{"action":"open_output","command":"PRIVATE-SYNTHETIC"}]}"#.to_string(),
        r#"{"schema_version":1,"actions":[{"action":"open_output"},{"action":"open_output"}]}"#.to_string(),
        r#"{"schema_version":1,"actions":[{"action":"open_terminal"}]}"#.to_string(),
        r#"{"schema_version":1,"actions":[{"action":"approve_pr"}],"confirmed":true}"#.to_string(),
        r#"{"schema_version":1,"actions":[{"action":"search_agent_issue","issue":"PRIVATE-SYNTHETIC&state=live"}]}"#.to_string(),
        r#"{"schema_version":1,"actions":[{"action":"search_agent_issue","issue":"DEMO-42","issue":"DEMO-43"}]}"#.to_string(),
        r#"{"schema_version":1,"actions":[{"action":"open_today","issue":null}]}"#.to_string(),
        format!("{full} "),
    ];
    for raw in invalid {
        let direct = cli(&root, raw.as_bytes()).unwrap_err();
        let args = json!({"proposal":raw});
        let mcp_err = mcp(&root, &config, "ted_ai_ui_preview", args.clone()).unwrap_err();
        let (code, body) = http(port, token, "/api/ai-ui/preview", &args.to_string()).await;
        assert_eq!(code, 400, "{body}");
        for err in [direct, mcp_err, body] {
            assert!(!err.contains("PRIVATE-SYNTHETIC"));
        }
    }
    let extra = json!({"proposal":basic,"confirmed":true});
    assert!(mcp(&root, &config, "ted_ai_ui_preview", extra.clone()).is_err());
    assert_eq!(
        http(port, token, "/api/ai-ui/preview", &extra.to_string())
            .await
            .0,
        400
    );
    let duplicate_envelope = format!(
        r#"{{"proposal":{},"proposal":{}}}"#,
        serde_json::to_string(basic).unwrap(),
        serde_json::to_string(basic).unwrap()
    );
    assert_eq!(
        http(port, token, "/api/ai-ui/preview", &duplicate_envelope)
            .await
            .0,
        400
    );
    assert!(mcp(&root, &config, "ted_ai_ui_apply", extra.clone()).is_err());
    assert_eq!(
        http(port, token, "/api/ai-ui/apply", &extra.to_string())
            .await
            .0,
        404
    );
    assert!(
        !run(&root, &["agent", "ui-plan", "apply"], basic.as_bytes())
            .status
            .success()
    );
    assert_eq!(
        before,
        snapshot(&state),
        "preview cannot alter daemon state"
    );
    for entry in std::fs::read_dir(root.join("error-logs")).unwrap() {
        let log = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!log.contains("PRIVATE-SYNTHETIC"));
    }
    stop_tx.send(()).unwrap();
    running.await.unwrap().unwrap();
}
