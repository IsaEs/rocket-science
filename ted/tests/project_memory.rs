//! Actual CLI/MCP/HTTP parity, bounded manual metadata read. No Radar/provider.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn save(dir: &Path, name: &str, bytes: &[u8]) {
    let file = dir.join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, bytes).unwrap();
}

fn fixture(state: &Path) {
    let draft = json!({
        "problem":"SECRET-DRAFT","requirements":"SECRET-REQUIREMENT","assumptions":"",
        "acceptance_criteria":"SECRET-ACCEPT","open_questions":"SECRET-QUESTION","decisions_risks":"SECRET-DECISION"
    });
    let work = json!({
        "key":"DEMO-1","plan_updated_at":"2026-12-27T11:00:00+03:00",
        "packages":[
            {"id":"p1","title":"SECRET-PACKAGE","status":"doing","repo":"SECRET-REPO","branch":"SECRET-BRANCH",
             "subtask":"DEMO-3","note":"SECRET-NOTE","pr_url":"https://private.invalid/SECRET-PR"},
            {"id":"p2","title":"SECRET-DUPLICATE","status":"done"},
            {"id":"p2","title":"SECRET-DUPLICATE","status":"done"},
            {"id":"token-SECRET-ID","title":"SECRET-TITLE","status":"done"}],
        "sessions":[
            {"id":"s1","agent":"Copilot","external_id":"SECRET-PROVIDER","url":"SECRET-URL","package":"p1","cwd":"SECRET-CWD",
             "started_at":"2026-12-27T08:00:00Z","last_seen_at":"2026-12-27T08:15:00Z",
             "note":"SECRET-SESSION","checkpoint":"SECRET-CHECKPOINT","next_action":"SECRET-NEXT",
             "handoff":{"source_provider":"copilot","source_record_id":"s0","source_external_id":"SECRET-SOURCE","context":"SECRET-HANDOFF","launched":true},
             "analysis_session":{"stage":"development","launched":true}},
            {"id":"s2","agent":"Claude","external_id":"SECRET-PROVIDER2","started_at":"not-a-time","ended_at":"not-a-time"}
        ],
        "analysis":{"revision":2,"updated_at":"2026-12-27T08:30:00Z","draft":draft,
             "approval":{"revision":1,"reviewed_at":"2026-12-27T08:00:00Z","draft":draft,"accepted_questions":true,"question_reason":"SECRET-REASON"}}
    });
    save(
        state,
        "work/DEMO-1/work.json",
        &serde_json::to_vec(&work).unwrap(),
    );
    let mut log = String::new();
    for kind in ["note", "session", "analysis", "SECRET-KIND"] {
        log += &format!(
            "{}\n",
            json!({"at":"2026-12-27T10:30:00+03:00","kind":kind,"text":"SECRET-EVENT"})
        );
    }
    log += "bad SECRET-LINE\n";
    log += &json!({"at":"2026-12-27T07:01:00Z","kind":"checkpoint","text":"SECRET-UNTERMINATED"})
        .to_string();
    save(state, "work/DEMO-1/events.jsonl", log.as_bytes());
    save(state, "work/DEMO-1/plan.md", b"SECRET-PLAN");
    save(
        state,
        "work/DEMO-2/work.json",
        &serde_json::to_vec(&json!({"key":"DEMO-2"})).unwrap(),
    );
    save(state, "work/DEMO-2/events.jsonl", b"SECRET-OTHER-ISSUE");
}

fn run(config: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(args)
        .current_dir(config.parent().unwrap())
        .env("TED_TOOLS_LOG_DIR", config.parent().unwrap().join("logs"))
        .output()
        .unwrap()
}
fn cli(config: &Path, key: &str, limit: &str) -> Result<Value, String> {
    let out = run(
        config,
        &[
            "work",
            "--config",
            config.to_str().unwrap(),
            "memory",
            key,
            "--limit",
            limit,
        ],
    );
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}
fn rpc(config: &Path, request: Value) -> Value {
    let mut p = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["mcp", "--config", config.to_str().unwrap()])
        .current_dir(config.parent().unwrap())
        .env("TED_TOOLS_LOG_DIR", config.parent().unwrap().join("logs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(p.stdin.take().unwrap(), "{request}").unwrap();
    let out = p.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
}
fn mcp(config: &Path, args: Value) -> Result<Value, String> {
    let response = rpc(
        config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ted_workspace_project_memory","arguments":args}}),
    );
    let text = response["content"][0]["text"].as_str().unwrap();
    if response["isError"] == true {
        Err(text.into())
    } else {
        Ok(serde_json::from_str(text).unwrap())
    }
}
async fn http(port: u16, token: &str, args: Value) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let data = args.to_string();
    let origin = format!("http://127.0.0.1:{port}");
    let req = format!(
        "POST /api/workspace HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
        data.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut response = String::new();
    tokio::time::timeout(
        Duration::from_secs(15),
        stream.read_to_string(&mut response),
    )
    .await
    .unwrap()
    .unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(body).unwrap_or(Value::Null),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_issue_memory_entrypoint_parity() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let state = root.join("state");
    fixture(&state);
    let saved = std::fs::read(state.join("work/DEMO-1/work.json")).unwrap();
    let log = std::fs::read(state.join("work/DEMO-1/events.jsonl")).unwrap();
    let config = root.join("ted.toml");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let text = format!(
        "version=1\n[radar]\nexecutable='nonexistent-project-memory-radar'\n[workflows]\ndirectory='workflows'\nrunner=false\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[deploy]\nenabled=false\n[jenkins]\nenabled=false\n[pr_gate]\nenabled=false\n"
    );
    std::fs::write(&config, &text).unwrap();
    let direct = cli(&config, "DEMO-1", "2").unwrap();
    assert_eq!(
        direct,
        mcp(&config, json!({"key":"DEMO-1","limit":2})).unwrap()
    );
    let tools = rpc(
        &config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    );
    let tool = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "ted_workspace_project_memory")
        .unwrap();
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    assert_eq!(tool["annotations"]["openWorldHint"], false);
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    assert_eq!(direct["partial"], true);
    assert_eq!(direct["live_process_state"], "not_checked");
    assert_eq!(direct["git_revision"], "not_checked");
    assert_eq!(
        direct["work"]["data"]["analysis"]["current_approval"],
        false
    );
    assert_eq!(direct["work"]["data"]["analysis"]["revision"], 2);
    assert_eq!(direct["work"]["data"]["analysis"]["approval_revision"], 1);
    assert_eq!(direct["work"]["data"]["package_records"], 4);
    assert_eq!(
        direct["work"]["data"]["packages"].as_array().unwrap().len(),
        1
    );
    assert_eq!(direct["work"]["data"]["packages"][0]["id"], "p1");
    assert_eq!(
        direct["work"]["data"]["sessions"][0]["record_status"],
        "unknown"
    );
    assert_eq!(
        direct["work"]["data"]["sessions"][1]["checkpoint_recorded"],
        true
    );
    assert_eq!(direct["history"]["data"]["events"][0]["kind"], "unknown");
    assert_eq!(direct["history"]["data"]["events"][1]["kind"], "analysis");
    assert_eq!(direct["history"]["data"]["invalid_rows"], 1);
    assert_eq!(direct["history"]["data"]["incomplete_last_line"], true);
    assert_eq!(direct["history"]["data"]["omitted_rows"], 2);
    assert_eq!(direct["history"]["data"]["unknown_kinds"], 1);
    assert_eq!(
        direct["work"]["data"]["record_sha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert!(!direct.to_string().contains("SECRET"));
    // Change the authoritative analysis approval; previously returned revision is only observation.
    let mut changed: Value = serde_json::from_slice(&saved).unwrap();
    changed["analysis"]["approval"]["revision"] = json!(2);
    std::fs::write(
        state.join("work/DEMO-1/work.json"),
        serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();
    let reloaded = mcp(&config, json!({"key":"DEMO-1","limit":2})).unwrap();
    assert_eq!(
        reloaded["work"]["data"]["analysis"]["current_approval"],
        true
    );
    assert_ne!(
        direct["work"]["data"]["record_sha256"],
        reloaded["work"]["data"]["record_sha256"]
    );
    std::fs::write(state.join("work/DEMO-1/work.json"), &saved).unwrap();
    for args in [
        json!({"key":"../DEMO-1"}),
        json!({"key":"DEMO-1","limit":0}),
        json!({"key":"DEMO-1","limit":101}),
        json!({"key":"DEMO-1","path":"SECRET-CWD"}),
    ] {
        assert!(mcp(&config, args).is_err());
    }
    assert!(cli(&config, "../DEMO-1", "2").is_err());
    assert!(cli(&config, "DEMO-1", "101").is_err());
    assert_eq!(
        cli(&config, "DEMO-9", "2").unwrap()["work"]["state"],
        "missing"
    );
    assert!(!state.join("work/DEMO-9").exists());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&text).unwrap(),
            config_path: config.clone(),
            radar_cwd: root.to_path_buf(),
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
    let args = json!({"action":"project_memory","key":"DEMO-1","limit":2});
    assert_eq!(http(port, "bad", args.clone()).await.0, 401);
    assert_eq!(http(port, token, args).await, (200, direct));
    assert_eq!(
        http(
            port,
            token,
            json!({"action":"project_memory","key":"DEMO-1","limit":0})
        )
        .await
        .0,
        400
    );
    assert_eq!(
        http(
            port,
            token,
            json!({"action":"project_memory","key":"DEMO-1","path":"SECRET"})
        )
        .await
        .0,
        422
    );
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
    assert_eq!(
        std::fs::read(state.join("work/DEMO-1/work.json")).unwrap(),
        saved
    );
    assert_eq!(
        std::fs::read(state.join("work/DEMO-1/events.jsonl")).unwrap(),
        log
    );
    assert!(!state.join("work/DEMO-1/.work.lock").exists());
}

fn snapshot(state: &Path, key: &str, limit: usize) -> Value {
    serde_json::to_value(ted::project_memory::snapshot(state, key, limit).unwrap()).unwrap()
}

#[test]
fn tail_and_invalid_sources_remain_bounded() {
    let t = tempfile::tempdir().unwrap();
    let state = t.path();
    let mut log = Vec::new();
    // A single large older row and a small complete new one. Never read or parse
    // the first long row from its suffix, even if it contains JSON-looking text.
    log.extend(std::iter::repeat_n(b'x', 300_000));
    log.extend_from_slice(b"\n");
    let offset = log.len();
    writeln!(
        &mut log,
        "{}",
        json!({"at":"2026-12-27T08:00:00Z","kind":"note","text":"SECRET"})
    )
    .unwrap();
    save(state, "work/DEMO-1/events.jsonl", &log);
    save(
        state,
        "work/DEMO-1/work.json",
        &vec![b' '; 4 * 1024 * 1024 + 1],
    );
    let r = snapshot(state, "DEMO-1", 3);
    assert_eq!(r["work"]["state"], "oversized");
    assert_eq!(r["work"]["bytes_read"], 0);
    assert_eq!(r["history"]["data"]["older_bytes_omitted"], true);
    assert!(r["history"]["bytes_read"].as_u64().unwrap() <= 256 * 1024 + 1);
    assert_eq!(r["history"]["data"]["events"].as_array().unwrap().len(), 1);
    assert_eq!(r["history"]["data"]["events"][0]["byte_offset"], offset);
    assert_eq!(r["partial"], true);
    save(state, "work/DEMO-1/work.json", b"{\"key\":\"DEMO-2\"}");
    assert_eq!(snapshot(state, "DEMO-1", 3)["work"]["state"], "invalid");
    let missing = state.join("absent");
    assert_eq!(snapshot(&missing, "DEMO-1", 3)["work"]["state"], "missing");
    assert!(!missing.exists());
}

#[test]
fn refuses_linked_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    save(state, "outside.json", b"{\"key\":\"DEMO-1\"}");
    std::fs::create_dir_all(state.join("work/DEMO-1")).unwrap();
    std::fs::hard_link(
        state.join("outside.json"),
        state.join("work/DEMO-1/work.json"),
    )
    .unwrap();
    let r = snapshot(state, "DEMO-1", 3);
    assert_eq!(r["work"]["state"], "unavailable");
    assert_eq!(r["work"]["bytes_read"], 0);
    assert_eq!(r["partial"], true);
}

#[cfg(unix)]
#[test]
fn refuses_symlinked_issue_directory_and_file() {
    use std::os::unix::fs::symlink;
    let t = tempfile::tempdir().unwrap();
    let state = t.path();
    save(state, "outside/work.json", b"{\"key\":\"DEMO-1\"}");
    std::fs::create_dir(state.join("work")).unwrap();
    symlink(state.join("outside"), state.join("work/DEMO-1")).unwrap();
    let r = snapshot(state, "DEMO-1", 3);
    assert_eq!(r["work"]["state"], "unavailable");
    assert!(r["work"]["data"].is_null());
    std::fs::remove_file(state.join("work/DEMO-1")).unwrap();
    std::fs::create_dir(state.join("work/DEMO-1")).unwrap();
    symlink(
        state.join("outside/work.json"),
        state.join("work/DEMO-1/work.json"),
    )
    .unwrap();
    let r = snapshot(state, "DEMO-1", 3);
    assert_eq!(r["work"]["state"], "unavailable");
    assert_eq!(r["work"]["bytes_read"], 0);
}
