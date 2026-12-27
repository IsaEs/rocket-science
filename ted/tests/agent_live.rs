//! Verified live-state evidence over synthetic sessions and real throwaway
//! child processes. CLI, STDIO MCP and authenticated HTTP must agree. No
//! provider process, company system or remote call.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};
use ted::{
    agent_live::{self, Spec},
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const T: &str = "2026-12-27T08:00:00Z";
const U_LIVE: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const U_EXITED: &str = "aaaaaaaa-0000-4000-8000-000000000002";
const U_REUSED: &str = "aaaaaaaa-0000-4000-8000-000000000003";
const U_OTHER: &str = "aaaaaaaa-0000-4000-8000-000000000004";
const U_ENDED: &str = "aaaaaaaa-0000-4000-8000-000000000005";
const U_DUP: &str = "aaaaaaaa-0000-4000-8000-000000000006";
const U_TWIN_A: &str = "aaaaaaaa-0000-4000-8000-000000000007";
const U_TWIN_B: &str = "aaaaaaaa-0000-4000-8000-000000000008";
const U_SHARE_A: &str = "aaaaaaaa-0000-4000-8000-000000000009";
const U_SHARE_B: &str = "aaaaaaaa-0000-4000-8000-00000000000a";
const U_BAD: &str = "aaaaaaaa-0000-4000-8000-00000000000b";
const U_NONE: &str = "aaaaaaaa-0000-4000-8000-00000000000c";
const U_PROVIDER: &str = "aaaaaaaa-0000-4000-8000-00000000000d";

fn sleeper() -> Child {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("ping");
        c.args(["-n", "120", "127.0.0.1"]);
        c
    } else {
        let mut c = Command::new("sleep");
        c.arg("120");
        c
    };
    cmd.stdout(Stdio::null()).spawn().unwrap()
}

fn session(id: &str, agent: &str, uuid: &str, cwd: &Path) -> Value {
    json!({"id":id,"agent":agent,"external_id":uuid,"started_at":T,"cwd":cwd,"repo":"DEMO/svc","branch":"feature/x","cli_prepared":false,"analysis_session":{"stage":"development","launched":true}})
}

fn save(state: &Path, key: &str, sessions: Vec<Value>) {
    let path = state.join("work").join(key).join("work.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, json!({"key":key,"sessions":sessions}).to_string()).unwrap();
}

fn spec(uuid: &str, issue: &str, record: &str, cwd: &Path) -> Spec {
    Spec {
        native_session_id: uuid.into(),
        provider: "claude".into(),
        kind: "workspace_session".into(),
        record_id: record.into(),
        issue: Some(issue.into()),
        cwd: cwd.to_string_lossy().into_owned(),
    }
}

fn evidence_path(state: &Path, uuid: &str) -> std::path::PathBuf {
    state.join(agent_live::DIR).join(format!("{uuid}.json"))
}

struct Fixture {
    children: Vec<Child>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn start(
    children: &mut Vec<Child>,
    state: &Path,
    uuid: &str,
    issue: &str,
    record: &str,
    cwd: &Path,
) -> usize {
    let child = sleeper();
    agent_live::register(state, &spec(uuid, issue, record, cwd), child.id()).unwrap();
    children.push(child);
    children.len() - 1
}

fn fixture(root: &Path) -> Fixture {
    let state = root.join("state");
    let tree = |name: &str| {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    };
    let (w1, w2, w3, w4, share) = (
        tree("w1"),
        tree("w2"),
        tree("w3"),
        tree("w4"),
        tree("share"),
    );
    let mut children = Vec::new();
    save(
        &state,
        "DEMO-1",
        vec![
            session("s1", "Claude", U_LIVE, &w1),
            session("s2", "Claude", U_EXITED, &w2),
            session("s3", "Claude", U_REUSED, &w3),
            session("s4", "Claude", U_OTHER, &w4),
            session("s5", "Claude", U_ENDED, &w1),
            session("s6", "Claude", U_DUP, &w2),
            session("s7", "Claude", U_TWIN_A, &w3),
            session("s8", "Claude", U_TWIN_B, &w4),
            session("s9", "Claude", U_SHARE_A, &share),
            session("s10", "Claude", U_SHARE_B, &share),
            session("s11", "Claude", U_BAD, &w1),
            session("s12", "Claude", U_NONE, &w2),
            session("s13", "Copilot", U_PROVIDER, &w3),
        ],
    );
    save(&state, "DEMO-2", vec![session("s1", "Claude", U_DUP, &w2)]);

    start(&mut children, &state, U_LIVE, "DEMO-1", "s1", &w1);
    // Exited: evidence for a process that is gone.
    let gone = start(&mut children, &state, U_EXITED, "DEMO-1", "s2", &w2);
    children[gone].kill().unwrap();
    children[gone].wait().unwrap();
    // Reused pid: a live process whose creation token differs from the saved one.
    start(&mut children, &state, U_REUSED, "DEMO-1", "s3", &w3);
    let path = evidence_path(&state, U_REUSED);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["process_token"] = json!(saved["process_token"].as_u64().unwrap().wrapping_add(1));
    std::fs::write(&path, saved.to_string()).unwrap();
    // Evidence from another project/issue for the same UUID and worktree.
    start(&mut children, &state, U_OTHER, "OTHER-9", "s4", &w4);
    // Ended by TED while the sleeper keeps running: an ended file is never live.
    let ended = start(&mut children, &state, U_ENDED, "DEMO-1", "s5", &w1);
    agent_live::mark_ended(&state, U_ENDED, children[ended].id()).unwrap();
    // Duplicate UUID across two issues, both with evidence.
    start(&mut children, &state, U_DUP, "DEMO-1", "s6", &w2);
    // One process claimed by two different UUIDs.
    let twin = start(&mut children, &state, U_TWIN_A, "DEMO-1", "s7", &w3);
    let mut copy: Value =
        serde_json::from_slice(&std::fs::read(evidence_path(&state, U_TWIN_A)).unwrap()).unwrap();
    copy["native_session_id"] = json!(U_TWIN_B);
    copy["record_id"] = json!("s8");
    copy["cwd"] = json!(w4.to_string_lossy());
    std::fs::write(evidence_path(&state, U_TWIN_B), copy.to_string()).unwrap();
    assert!(twin < children.len());
    // Two different verified processes in one worktree.
    start(&mut children, &state, U_SHARE_A, "DEMO-1", "s9", &share);
    start(&mut children, &state, U_SHARE_B, "DEMO-1", "s10", &share);
    // Corrupt evidence.
    std::fs::write(evidence_path(&state, U_BAD), "{not json").unwrap();
    // Provider mismatch: evidence says claude, the record says Copilot.
    start(&mut children, &state, U_PROVIDER, "DEMO-1", "s13", &w3);
    Fixture { children }
}

fn config(root: &Path, port: u16) -> (std::path::PathBuf, String) {
    let text = format!(
        "version=1\n[radar]\nexecutable='unavailable-agent-live-radar'\n[workflows]\ndirectory='workflows'\nrunner=false\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[deploy]\nenabled=false\n[jenkins]\nenabled=false\n[pr_gate]\nenabled=false\n"
    );
    let path = root.join("ted.toml");
    std::fs::write(&path, &text).unwrap();
    (path, text)
}

fn cli(config: &Path, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["agent", "inventory", "--config"])
        .arg(config)
        .args(args)
        .env(
            "TED_TOOLS_LOG_DIR",
            config.parent().unwrap().join("error-logs"),
        )
        .output()
        .unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn mcp(config: &Path, args: Value) -> Result<Value, String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .arg("mcp")
        .arg("--config")
        .arg(config)
        .arg("--cwd")
        .arg(config.parent().unwrap())
        .env(
            "TED_TOOLS_LOG_DIR",
            config.parent().unwrap().join("error-logs"),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ted_agent_inventory","arguments":args}});
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let response = serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone();
    let text = response["content"][0]["text"].as_str().unwrap();
    if response["isError"] == true {
        Err(text.into())
    } else {
        Ok(serde_json::from_str(text).unwrap())
    }
}

async fn http(port: u16, token: &str, uri: &str) -> String {
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let req = format!(
        "GET {uri} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nConnection: close\r\n\r\n"
    );
    socket.write_all(req.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), socket.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8(bytes).unwrap()
}

fn body(response: String) -> Value {
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

/// Per-call observation time is the only field allowed to differ.
fn stable(mut value: Value) -> Value {
    if let Some(rows) = value["rows"].as_array_mut() {
        for row in rows {
            row["liveness"]["observed_at"] = Value::Null;
        }
    }
    value
}

fn live<'a>(inv: &'a Value, issue: &str, id: &str) -> &'a Value {
    let row = inv["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "workspace_session" && r["issue"] == issue && r["id"] == id)
        .unwrap_or_else(|| panic!("{issue}/{id} missing"));
    &row["liveness"]
}

#[test]
fn evidence_is_verified_against_the_os_and_never_trusts_a_stale_identity() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let _processes = fixture(root);
    let (config, _) = config(root, 1);
    let before: Vec<_> = std::fs::read_dir(root.join("state").join(agent_live::DIR))
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            (p.clone(), std::fs::read(p).unwrap())
        })
        .collect();

    let inv = cli(&config, &["--kind", "workspace_session"]).unwrap();
    assert_eq!(inv["schema_version"], 2);
    let expect = |issue: &str, id: &str, state: &str, reason: &str| {
        let l = live(&inv, issue, id);
        assert_eq!(
            (l["state"].as_str(), l["reason"].as_str()),
            (Some(state), Some(reason)),
            "{issue}/{id}: {l}"
        );
    };
    expect("DEMO-1", "s1", "live", "process_verified");
    expect("DEMO-1", "s2", "recorded", "process_not_found");
    expect("DEMO-1", "s3", "recorded", "pid_reused");
    expect("DEMO-1", "s4", "unknown", "evidence_mismatch");
    expect("DEMO-1", "s5", "recorded", "ended_by_ted");
    expect("DEMO-1", "s6", "unknown", "ambiguous_native_uuid");
    expect("DEMO-2", "s1", "unknown", "ambiguous_native_uuid");
    expect("DEMO-1", "s7", "unknown", "process_claimed_twice");
    expect("DEMO-1", "s9", "live", "live_shared_worktree");
    expect("DEMO-1", "s10", "live", "live_shared_worktree");
    expect("DEMO-1", "s11", "unknown", "evidence_unreadable");
    expect("DEMO-1", "s12", "recorded", "no_process_evidence");
    expect("DEMO-1", "s13", "unknown", "evidence_mismatch");
    // Only the verified rows carry an observation time and pid evidence.
    assert!(live(&inv, "DEMO-1", "s1")["observed_at"].is_string());
    assert!(live(&inv, "DEMO-1", "s1")["evidence"]["pid"].is_u64());
    assert!(live(&inv, "DEMO-1", "s12")["observed_at"].is_null());
    assert!(live(&inv, "DEMO-1", "s12")["evidence"].is_null());
    assert!(
        inv["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("share one worktree"))
    );

    // The filter sees every observed row, not only the first page.
    let only_live = cli(&config, &["--state", "live", "--limit", "1"]).unwrap();
    assert_eq!(only_live["rows"].as_array().unwrap().len(), 1);
    assert_eq!(only_live["rows"][0]["liveness"]["state"], "live");
    let all_live = cli(&config, &["--state", "live"]).unwrap();
    assert_eq!(all_live["rows"].as_array().unwrap().len(), 3);
    assert_eq!(
        cli(&config, &["--state", "unknown"]).unwrap()["rows"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    assert!(cli(&config, &["--state", "running"]).is_err());
    assert_eq!(
        stable(all_live.clone()),
        stable(mcp(&config, json!({"state":"live"})).unwrap())
    );
    assert!(mcp(&config, json!({"state":"running"})).is_err());

    // Reading is read-only.
    let after: Vec<_> = std::fs::read_dir(root.join("state").join(agent_live::DIR))
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            (p.clone(), std::fs::read(p).unwrap())
        })
        .collect();
    assert_eq!(before.len(), after.len());
    for (path, bytes) in &before {
        assert_eq!(&std::fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn killed_process_stops_being_live_without_any_write() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let state = root.join("state");
    let cwd = root.join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "Claude", U_LIVE, &cwd)],
    );
    let mut child = sleeper();
    agent_live::register(&state, &spec(U_LIVE, "DEMO-1", "s1", &cwd), child.id()).unwrap();
    let (config, _) = config(root, 1);
    assert_eq!(
        cli(&config, &[]).unwrap()["rows"][0]["liveness"]["state"],
        "live"
    );
    child.kill().unwrap();
    child.wait().unwrap();
    let row = &cli(&config, &[]).unwrap()["rows"][0]["liveness"];
    assert_eq!(
        (row["state"].as_str(), row["reason"].as_str()),
        (Some("recorded"), Some("process_not_found"))
    );
}

#[test]
fn registration_fails_closed_for_unverifiable_process_or_id() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let cwd = temp.path().join("w");
    let mut child = sleeper();
    let pid = child.id();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(agent_live::register(&state, &spec(U_LIVE, "DEMO-1", "s1", &cwd), pid).is_err());
    let bad = spec("../escape", "DEMO-1", "s1", &cwd);
    let mut other = sleeper();
    assert!(agent_live::register(&state, &bad, other.id()).is_err());
    other.kill().unwrap();
    other.wait().unwrap();
    assert!(
        !state.join(agent_live::DIR).exists()
            || std::fs::read_dir(state.join(agent_live::DIR))
                .unwrap()
                .next()
                .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_matches_cli_and_mcp_for_verified_state() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let _processes = fixture(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let (config_path, text) = config(root, port);
    let direct = cli(&config_path, &["--state", "live"]).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&text).unwrap(),
            config_path: config_path.clone(),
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
    assert!(
        http(port, "bad", "/api/agent/inventory?state=live")
            .await
            .starts_with("HTTP/1.1 401")
    );
    assert!(
        http(port, token, "/api/agent/inventory?state=running")
            .await
            .starts_with("HTTP/1.1 400")
    );
    assert_eq!(
        stable(direct),
        stable(body(
            http(port, token, "/api/agent/inventory?state=live").await
        ))
    );
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
