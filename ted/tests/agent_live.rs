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
const U_HIDDEN_CLAIM: &str = "aaaaaaaa-0000-4000-8000-00000000000e";
const U_SHADOWED: &str = "aaaaaaaa-0000-4000-8000-00000000000f";
const U_LONG: &str = "aaaaaaaa-0000-4000-8000-000000000010";
const U_STAMP: &str = "aaaaaaaa-0000-4000-8000-000000000011";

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

fn long_cwd() -> String {
    format!(
        "{}/{}",
        if cfg!(windows) {
            "C:/fixture"
        } else {
            "/fixture"
        },
        "d".repeat(1200)
    )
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
            session("s14", "Claude", U_SHADOWED, &tree("w5")),
            session("s15", "Claude", U_LONG, Path::new(&long_cwd())),
            session("s16", "Claude", U_STAMP, &w1),
        ],
    );
    save(&state, "DEMO-2", vec![session("s1", "Claude", U_DUP, &w2)]);
    // A live process claimed by a second evidence file that has no inventory
    // row at all: hidden from every filter, still a collision.
    let w5 = root.join("w5");
    let shadowed = start(&mut children, &state, U_SHADOWED, "DEMO-1", "s14", &w5);
    let mut ghost: Value =
        serde_json::from_slice(&std::fs::read(evidence_path(&state, U_SHADOWED)).unwrap()).unwrap();
    ghost["native_session_id"] = json!(U_HIDDEN_CLAIM);
    ghost["record_id"] = json!("s99");
    std::fs::write(evidence_path(&state, U_HIDDEN_CLAIM), ghost.to_string()).unwrap();
    assert!(shadowed < children.len());
    // Display text is masked/truncated, identity is the exact recorded path.
    start(
        &mut children,
        &state,
        U_LONG,
        "DEMO-1",
        "s15",
        Path::new(&long_cwd()),
    );
    // Untrusted timestamp text is rejected, not echoed.
    start(&mut children, &state, U_STAMP, "DEMO-1", "s16", &w1);
    let stamp = evidence_path(&state, U_STAMP);
    let mut bad: Value = serde_json::from_slice(&std::fs::read(&stamp).unwrap()).unwrap();
    bad["registered_at"] = json!("<script>alert(1)</script>");
    std::fs::write(&stamp, bad.to_string()).unwrap();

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
    let mut child = sleeper();
    let handle =
        agent_live::register(&state, &spec(U_ENDED, "DEMO-1", "s5", &w1), child.id()).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(agent_live::mark_ended(&state, &handle).unwrap());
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
    mcp_tool(config, "ted_agent_inventory", args)
}

fn mcp_tool(config: &Path, tool: &str, args: Value) -> Result<Value, String> {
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
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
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
    // A UUID recorded twice: only the record TED actually launched matches.
    expect("DEMO-1", "s6", "live", "process_verified");
    expect("DEMO-2", "s1", "unknown", "evidence_mismatch");
    expect("DEMO-1", "s7", "unknown", "process_claimed_twice");
    expect("DEMO-1", "s9", "live", "live_shared_worktree");
    expect("DEMO-1", "s10", "live", "live_shared_worktree");
    expect("DEMO-1", "s11", "unknown", "evidence_unreadable");
    expect("DEMO-1", "s12", "recorded", "no_process_evidence");
    expect("DEMO-1", "s13", "unknown", "evidence_mismatch");
    expect("DEMO-1", "s14", "unknown", "process_claimed_twice");
    expect("DEMO-1", "s15", "live", "process_verified");
    expect("DEMO-1", "s16", "unknown", "evidence_unreadable");
    // Ownership is derived evidence: only verified/ended TED sessions are managed,
    // only real exit evidence supports handoff, nothing unproven does.
    let own = |id: &str, issue: &str| -> Vec<String> {
        let row = inv["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["kind"] == "workspace_session" && r["issue"] == issue && r["id"] == id)
            .unwrap();
        [
            "control",
            "writer_exclusivity",
            "release_evidence",
            "handoff_basis",
        ]
        .iter()
        .map(|k| row["ownership"][*k].as_str().unwrap().to_string())
        .collect()
    };
    // This directory holds a corrupt evidence file, so no positive ownership claim can
    // be proven: every row stays conservative while `control` still tells managed from not.
    for (id, control, writer) in [
        ("s1", "managed", "not_claimed"),
        ("s2", "managed", "not_claimed"),
        ("s3", "managed", "not_claimed"),
        ("s5", "managed", "not_claimed"),
        ("s9", "managed", "shared_worktree"),
        ("s12", "uncontrolled", "not_claimed"),
        ("s4", "uncontrolled", "not_claimed"),
        ("s7", "uncontrolled", "not_claimed"),
        ("s11", "uncontrolled", "not_claimed"),
    ] {
        let o = own(id, "DEMO-1");
        assert_eq!((o[0].as_str(), o[1].as_str()), (control, writer), "{id}");
        assert_eq!(o[2], "none", "{id}");
        assert!(o[3] == "no_evidence" || o[3] == "contested", "{id}: {o:?}");
    }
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
    assert_eq!(all_live["rows"].as_array().unwrap().len(), 5);
    assert_eq!(
        cli(&config, &["--state", "unknown"]).unwrap()["rows"]
            .as_array()
            .unwrap()
            .len(),
        8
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

fn states(inv: &Value) -> std::collections::BTreeMap<String, String> {
    inv["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"] == "workspace_session")
        .map(|r| {
            (
                format!(
                    "{}/{}",
                    r["issue"].as_str().unwrap(),
                    r["id"].as_str().unwrap()
                ),
                format!("{}:{}", r["liveness"]["state"], r["liveness"]["reason"]),
            )
        })
        .collect()
}

#[test]
fn verified_state_does_not_depend_on_page_filter_or_scope() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let _processes = fixture(root);
    let (config, _) = config(root, 1);
    let full = states(&cli(&config, &["--kind", "workspace_session"]).unwrap());
    assert_eq!(full["DEMO-1/s7"], "\"unknown\":\"process_claimed_twice\"");
    // Hidden evidence file with no row at all still collides with s14.
    assert_eq!(full["DEMO-1/s14"], "\"unknown\":\"process_claimed_twice\"");
    let views: Vec<Vec<&str>> = vec![
        vec!["--limit", "1"],
        vec!["--limit", "2"],
        vec!["--issue", "DEMO-1"],
        vec!["--issue", "DEMO-1", "--kind", "workspace_session"],
        vec!["--issue", "DEMO-2"],
        vec!["--kind", "workspace_session", "--limit", "5"],
        vec!["--state", "live", "--limit", "1"],
        vec!["--state", "unknown"],
    ];
    for args in views {
        let page = states(&cli(&config, &args).unwrap());
        assert!(!page.is_empty(), "{args:?}");
        for (row, state) in page {
            assert_eq!(full[&row], state, "{args:?}: {row} changed with the view");
        }
    }
}

#[cfg(unix)]
#[test]
fn registration_never_writes_through_links() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cwd = root.join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let sentinel = root.join("sentinel");
    std::fs::write(&sentinel, "SENTINEL").unwrap();
    let child = sleeper();
    let mut child = child;

    // Linked evidence directory is refused; nothing lands in its target.
    let linked = root.join("linked-state");
    std::fs::create_dir_all(&linked).unwrap();
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    symlink(&outside, linked.join(agent_live::DIR)).unwrap();
    assert!(
        agent_live::register(&linked, &spec(U_LIVE, "DEMO-1", "s1", &cwd), child.id()).is_err()
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

    // A symlink or hardlink at the final name is replaced, never written through.
    let state = root.join("state");
    let dir = state.join(agent_live::DIR);
    std::fs::create_dir_all(&dir).unwrap();
    symlink(&sentinel, dir.join(format!("{U_LIVE}.json"))).unwrap();
    agent_live::register(&state, &spec(U_LIVE, "DEMO-1", "s1", &cwd), child.id()).unwrap();
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "SENTINEL");
    assert!(
        !std::fs::symlink_metadata(dir.join(format!("{U_LIVE}.json")))
            .unwrap()
            .is_symlink()
    );
    std::fs::remove_file(dir.join(format!("{U_LIVE}.json"))).unwrap();
    std::fs::hard_link(&sentinel, dir.join(format!("{U_LIVE}.json"))).unwrap();
    agent_live::register(&state, &spec(U_LIVE, "DEMO-1", "s1", &cwd), child.id()).unwrap();
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "SENTINEL");

    // Pre-created hardlinks at guessable temp names are irrelevant: temp names are random.
    for entry in std::fs::read_dir(&dir).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        assert!(!name.ends_with(".tmp"), "{name}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn stale_owner_cannot_end_a_newer_registration() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let cwd = temp.path().join("w");
    let (mut first, mut second) = (sleeper(), sleeper());
    let old =
        agent_live::register(&state, &spec(U_LIVE, "DEMO-1", "s1", &cwd), first.id()).unwrap();
    let new =
        agent_live::register(&state, &spec(U_LIVE, "DEMO-1", "s1", &cwd), second.id()).unwrap();
    // The old tab's Drop arrives late: the file belongs to the new process now.
    assert!(!agent_live::mark_ended(&state, &old).unwrap());
    let saved: Value =
        serde_json::from_slice(&std::fs::read(evidence_path(&state, U_LIVE)).unwrap()).unwrap();
    assert!(saved["ended_at"].is_null());
    assert_eq!(saved["pid"], second.id());
    // A tampered token (pid reuse) is not the registered identity either.
    let mut tampered = saved.clone();
    tampered["process_token"] = json!(saved["process_token"].as_u64().unwrap().wrapping_add(1));
    std::fs::write(evidence_path(&state, U_LIVE), tampered.to_string()).unwrap();
    assert!(!agent_live::mark_ended(&state, &new).unwrap());
    std::fs::write(evidence_path(&state, U_LIVE), saved.to_string()).unwrap();
    // The exact owner, after the OS confirmed exit, closes it once.
    second.kill().unwrap();
    second.wait().unwrap();
    assert!(agent_live::mark_ended(&state, &new).unwrap());
    assert!(!agent_live::mark_ended(&state, &new).unwrap());
    first.kill().unwrap();
    first.wait().unwrap();
}

#[test]
fn oversized_evidence_directory_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let state = root.join("state");
    let cwd = root.join("w");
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
    for n in 0..1100 {
        std::fs::write(
            state.join(agent_live::DIR).join(format!("junk-{n}.txt")),
            "",
        )
        .unwrap();
    }
    let row = &cli(&config, &[]).unwrap()["rows"][0]["liveness"];
    assert_eq!(
        (row["state"].as_str(), row["reason"].as_str()),
        (Some("unknown"), Some("uniqueness_unverified"))
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[cfg(unix)]
#[test]
fn linked_state_root_is_refused_and_unsafe_directory_is_unknown() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cwd = root.join("w");
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let mut child = sleeper();
    // The state directory itself is a link: nothing is created behind it.
    let alias = root.join("state-alias");
    symlink(&outside, &alias).unwrap();
    assert!(agent_live::register(&alias, &spec(U_LIVE, "DEMO-1", "s1", &cwd), child.id()).is_err());
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

    // A linked evidence directory is unsafe (unknown), not "no evidence".
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "Claude", U_LIVE, &cwd)],
    );
    let (config, _) = config(root, 1);
    let absent = &cli(&config, &[]).unwrap()["rows"][0]["liveness"];
    assert_eq!(absent["reason"], "no_process_evidence");
    symlink(&outside, state.join(agent_live::DIR)).unwrap();
    let unsafe_dir = &cli(&config, &[]).unwrap()["rows"][0]["liveness"];
    assert_eq!(
        (unsafe_dir["state"].as_str(), unsafe_dir["reason"].as_str()),
        (Some("unknown"), Some("evidence_directory_unsafe"))
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// No positive claim: nothing owned, nothing released, handoff basis only `no_evidence`
/// or `contested` (unverifiable directory or another managed claim on the worktree).
fn assert_conservative(o: &[String], what: &str) {
    assert_eq!(o[1], "not_claimed", "{what}: {o:?}");
    assert_eq!(o[2], "none", "{what}: {o:?}");
    assert!(
        o[3] == "no_evidence" || o[3] == "contested",
        "{what}: {o:?}"
    );
}

fn own_of(state: &Path, issue: &str, id: &str) -> Vec<String> {
    let inv = serde_json::to_value(
        ted::agent_inventory::inventory(state, &ted::agent_inventory::Request::default()).unwrap(),
    )
    .unwrap();
    let row = inv["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "workspace_session" && r["issue"] == issue && r["id"] == id)
        .unwrap_or_else(|| panic!("{issue}/{id} missing"));
    [
        "control",
        "writer_exclusivity",
        "release_evidence",
        "handoff_basis",
    ]
    .iter()
    .map(|k| row["ownership"][*k].as_str().unwrap().to_string())
    .collect()
}

fn clean(root: &Path, rows: &[(&str, &str, &Path)]) -> std::path::PathBuf {
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        rows.iter()
            .map(|(id, uuid, cwd)| session(id, "Claude", uuid, cwd))
            .collect(),
    );
    state
}

fn tree(root: &Path, name: &str) -> std::path::PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn kill(mut child: Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

fn copy_evidence(state: &Path, from: &str, to: &str, record: &str, cwd: &Path, ended: bool) {
    let mut copy: Value =
        serde_json::from_slice(&std::fs::read(evidence_path(state, from)).unwrap()).unwrap();
    copy["native_session_id"] = json!(to);
    copy["record_id"] = json!(record);
    copy["cwd"] = json!(cwd.to_string_lossy());
    if ended {
        copy["ended_at"] = json!("2026-12-27T08:30:00Z");
    }
    std::fs::write(evidence_path(state, to), copy.to_string()).unwrap();
}

#[test]
fn ownership_positive_evidence_needs_os_exit_and_an_uncontested_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (w1, w2, w3) = (tree(root, "w1"), tree(root, "w2"), tree(root, "w3"));
    let state = clean(
        root,
        &[
            ("s1", U_LIVE, &w1),
            ("s2", U_EXITED, &w2),
            ("s3", U_ENDED, &w3),
        ],
    );
    let mut children = Vec::new();
    start(&mut children, &state, U_LIVE, "DEMO-1", "s1", &w1);
    let gone = start(&mut children, &state, U_EXITED, "DEMO-1", "s2", &w2);
    kill(children.remove(gone));
    // Forged end: TED records an end while the exact process still runs.
    let child = sleeper();
    let handle =
        agent_live::register(&state, &spec(U_ENDED, "DEMO-1", "s3", &w3), child.id()).unwrap();
    assert!(agent_live::mark_ended(&state, &handle).unwrap());

    let want = |a: &str, b: &str, c: &str, d: &str| -> Vec<String> {
        vec![a.into(), b.into(), c.into(), d.into()]
    };
    assert_eq!(
        own_of(&state, "DEMO-1", "s1"),
        want("managed", "single_managed_writer", "none", "live_owner")
    );
    assert_eq!(
        own_of(&state, "DEMO-1", "s2"),
        want(
            "managed",
            "not_claimed",
            "os_process_absent",
            "released_evidence"
        )
    );
    // The end timestamp is history: the exact process is still alive, so no release.
    assert_eq!(
        own_of(&state, "DEMO-1", "s3"),
        want("managed", "not_claimed", "none", "no_evidence")
    );
    // The same record once the process really exited.
    kill(child);
    assert_eq!(
        own_of(&state, "DEMO-1", "s3"),
        want(
            "managed",
            "not_claimed",
            "os_process_absent",
            "released_evidence"
        )
    );
    // Read-only: inspecting changed no evidence file.
    let before = std::fs::read(evidence_path(&state, U_LIVE)).unwrap();
    own_of(&state, "DEMO-1", "s1");
    assert_eq!(
        before,
        std::fs::read(evidence_path(&state, U_LIVE)).unwrap()
    );
    for child in children {
        kill(child);
    }
}

#[test]
fn ownership_never_promotes_duplicate_tampered_or_capped_evidence() {
    // (a) A second UUID claims the same live pid/token while it carries a forged end.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (w1, w2) = (tree(root, "w1"), tree(root, "w2"));
    let state = clean(root, &[("s1", U_LIVE, &w1), ("s2", U_DUP, &w2)]);
    let mut children = Vec::new();
    start(&mut children, &state, U_LIVE, "DEMO-1", "s1", &w1);
    copy_evidence(&state, U_LIVE, U_DUP, "s2", &w2, true);
    for id in ["s1", "s2"] {
        let o = own_of(&state, "DEMO-1", id);
        assert_conservative(&o, id);
    }
    for child in children {
        kill(child);
    }

    // (b) Two UUIDs claim one genuinely exited pid/token: neither is released.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (w1, w2) = (tree(root, "w1"), tree(root, "w2"));
    let state = clean(root, &[("s1", U_LIVE, &w1), ("s2", U_DUP, &w2)]);
    let mut children = Vec::new();
    let one = start(&mut children, &state, U_LIVE, "DEMO-1", "s1", &w1);
    copy_evidence(&state, U_LIVE, U_DUP, "s2", &w2, false);
    kill(children.remove(one));
    for id in ["s1", "s2"] {
        let o = own_of(&state, "DEMO-1", id);
        assert_conservative(&o, id);
    }

    // (c) A live pid whose stored token was edited reads as reuse: observation only.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let w1 = tree(root, "w1");
    let state = clean(root, &[("s1", U_LIVE, &w1)]);
    let mut children = Vec::new();
    start(&mut children, &state, U_LIVE, "DEMO-1", "s1", &w1);
    let path = evidence_path(&state, U_LIVE);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["process_token"] = json!(saved["process_token"].as_u64().unwrap().wrapping_add(1));
    std::fs::write(&path, saved.to_string()).unwrap();
    assert_conservative(&own_of(&state, "DEMO-1", "s1"), "tampered token");
    for child in children {
        kill(child);
    }

    // (e) Two distinct live processes share one cwd and only the second has a forged end:
    // the end timestamp cannot hide it, so the first is no single writer either.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let w1 = tree(root, "w1");
    let state = clean(root, &[("s1", U_LIVE, &w1), ("s2", U_DUP, &w1)]);
    let mut children = Vec::new();
    start(&mut children, &state, U_LIVE, "DEMO-1", "s1", &w1);
    let second = sleeper();
    let handle =
        agent_live::register(&state, &spec(U_DUP, "DEMO-1", "s2", &w1), second.id()).unwrap();
    assert!(agent_live::mark_ended(&state, &handle).unwrap());
    for id in ["s1", "s2"] {
        let o = own_of(&state, "DEMO-1", id);
        assert_conservative(&o, id);
    }
    // After the second process really exits, the first is a verified single claim again
    // and the second has exit proof but its worktree is still used by the first (contested).
    kill(second);
    assert_eq!(
        own_of(&state, "DEMO-1", "s1"),
        ["managed", "single_managed_writer", "none", "live_owner"]
    );
    assert_eq!(
        own_of(&state, "DEMO-1", "s2")[2..],
        ["os_process_absent", "contested"]
    );
    for child in children {
        kill(child);
    }

    // (d) Incomplete coverage (more evidence names than the index reads): nothing
    // positive, neither an exited process nor a live single claim.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (w1, w2) = (tree(root, "w1"), tree(root, "w2"));
    let state = clean(root, &[("s1", U_LIVE, &w1), ("s2", U_EXITED, &w2)]);
    let mut live = Vec::new();
    start(&mut live, &state, U_LIVE, "DEMO-1", "s1", &w1);
    let gone = start(&mut live, &state, U_EXITED, "DEMO-1", "s2", &w2);
    kill(live.remove(gone));
    for n in 0..1100 {
        std::fs::write(
            state
                .join(agent_live::DIR)
                .join(format!("bbbbbbbb-0000-4000-8000-{n:012}.json")),
            "{}",
        )
        .unwrap();
    }
    for id in ["s1", "s2"] {
        let o = own_of(&state, "DEMO-1", id);
        assert_conservative(&o, id);
    }
    for child in live {
        kill(child);
    }
}

fn git_init(dir: &Path) {
    for args in [
        vec!["init", "-q"],
        vec![
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    ] {
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}

#[test]
fn handoff_refuses_a_verified_live_source_and_binds_approval_to_the_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let w1 = tree(root, "w1");
    git_init(&w1);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &w1)],
    );
    let store = ted::work::Store::new(&state);
    let mut spec = spec(U_LIVE, "DEMO-1", "s1", &w1);
    spec.provider = "copilot".into();
    let child = sleeper();
    agent_live::register(&state, &spec, child.id()).unwrap();

    let preview = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    let hash = preview["approval"]["token"].as_str().unwrap().to_string();
    assert_eq!(
        preview["snapshot"]["source"]["ownership"]["handoff_basis"],
        "live_owner"
    );
    let path = state.join("work").join("DEMO-1").join("work.json");
    let before = std::fs::read(&path).unwrap();
    // A verified live source is refused, with zero writes.
    assert!(
        store
            .handoff_create("DEMO-1", "s1", "summary", true, &hash)
            .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);

    // After a real exit the evidence changes, so the old approval is stale (zero writes);
    // a fresh preview binds a new approval that works and bumps the generation once.
    kill(child);
    assert!(
        store
            .handoff_create("DEMO-1", "s1", "summary", true, &hash)
            .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let fresh = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    assert_eq!(
        fresh["snapshot"]["source"]["ownership"]["handoff_basis"],
        "released_evidence"
    );
    let hash = fresh["approval"]["token"].as_str().unwrap().to_string();
    let (work, id) = store
        .handoff_create("DEMO-1", "s1", "summary", true, &hash)
        .unwrap();
    assert_eq!(work.owner_generation, 1);
    // Replay of the same approval is the same target; another generation never reuses it.
    let (again, same) = store
        .handoff_create("DEMO-1", "s1", "summary", true, &hash)
        .unwrap();
    assert_eq!((same, again.owner_generation), (id, 1));
    // The source record is kept as it was: not ended by the handoff.
    assert!(work.sessions[0].ended_at.is_none());
}

#[test]
fn handoff_refuses_a_worktree_another_managed_claim_still_uses() {
    // The source itself has no evidence (legacy) or has exited; either way another live
    // managed claim on the same worktree makes a same-cwd handoff unsafe.
    for exited_source in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let w1 = tree(root, "w1");
        git_init(&w1);
        let state = root.join("state");
        save(
            &state,
            "DEMO-1",
            vec![
                session("s1", "GitHub Copilot", U_LIVE, &w1),
                session("s2", "Claude", U_DUP, &w1),
            ],
        );
        let store = ted::work::Store::new(&state);
        let mut children = Vec::new();
        start(&mut children, &state, U_DUP, "DEMO-1", "s2", &w1);
        if exited_source {
            let mut spec = spec(U_LIVE, "DEMO-1", "s1", &w1);
            spec.provider = "copilot".into();
            let child = sleeper();
            agent_live::register(&state, &spec, child.id()).unwrap();
            kill(child);
        }
        let preview = store
            .handoff_preview("DEMO-1", "s1", Some("summary"))
            .unwrap();
        assert_eq!(
            preview["snapshot"]["source"]["ownership"]["handoff_basis"], "contested",
            "exited_source={exited_source}"
        );
        let token = preview["approval"]["token"].as_str().unwrap().to_string();
        let path = state.join("work").join("DEMO-1").join("work.json");
        let before = std::fs::read(&path).unwrap();
        assert!(
            store
                .handoff_create("DEMO-1", "s1", "summary", true, &token)
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // When that other process really exits the same source can be handed off.
        for child in children {
            kill(child);
        }
        let fresh = store
            .handoff_preview("DEMO-1", "s1", Some("summary"))
            .unwrap();
        let token = fresh["approval"]["token"].as_str().unwrap().to_string();
        assert!(
            store
                .handoff_create("DEMO-1", "s1", "summary", true, &token)
                .is_ok()
        );
    }
}

#[test]
fn handoff_refuses_contradictory_evidence_with_the_same_native_id() {
    // Evidence for the same UUID but another provider/record is not "no evidence": it is a
    // contradictory live claim and must contest the handoff with zero writes.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let w1 = tree(root, "w1");
    git_init(&w1);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &w1)],
    );
    let store = ted::work::Store::new(&state);
    let mut children = Vec::new();
    start(&mut children, &state, U_LIVE, "DEMO-1", "s2", &w1);
    let preview = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    assert_eq!(
        preview["snapshot"]["source"]["ownership"]["handoff_basis"],
        "contested"
    );
    let token = preview["approval"]["token"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let path = state.join("work").join("DEMO-1").join("work.json");
    let before = std::fs::read(&path).unwrap();
    assert!(
        store
            .handoff_create("DEMO-1", "s1", "summary", true, &token)
            .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    for child in children {
        kill(child);
    }
}

#[cfg(unix)]
#[test]
fn handoff_refuses_a_worktree_reached_through_a_symlink_alias() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let w1 = tree(root, "w1");
    git_init(&w1);
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&w1, &alias).unwrap();
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![
            session("s1", "GitHub Copilot", U_LIVE, &w1),
            session("s2", "Claude", U_DUP, &alias),
        ],
    );
    let store = ted::work::Store::new(&state);
    let mut children = Vec::new();
    start(&mut children, &state, U_DUP, "DEMO-1", "s2", &alias);
    let preview = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    assert_eq!(
        preview["snapshot"]["source"]["ownership"]["handoff_basis"],
        "contested"
    );
    let token = preview["approval"]["token"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let path = state.join("work").join("DEMO-1").join("work.json");
    let before = std::fs::read(&path).unwrap();
    assert!(
        store
            .handoff_create("DEMO-1", "s1", "summary", true, &token)
            .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    for child in children {
        kill(child);
    }
}

/// Handoff basis for source `s1` (Copilot, no own evidence) whose worktree is `source_cwd`
/// while a live managed claim runs in `other_cwd`.
fn basis_with_other_claim(root: &Path, source_cwd: &Path, other_cwd: &Path) -> String {
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![
            session("s1", "GitHub Copilot", U_LIVE, source_cwd),
            session("s2", "Claude", U_DUP, other_cwd),
        ],
    );
    let store = ted::work::Store::new(&state);
    let mut children = Vec::new();
    start(&mut children, &state, U_DUP, "DEMO-1", "s2", other_cwd);
    let preview = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    let basis = preview["snapshot"]["source"]["ownership"]["handoff_basis"]
        .as_str()
        .unwrap()
        .to_string();
    for child in children {
        kill(child);
    }
    basis
}

#[test]
fn nested_directories_contest_only_within_one_git_checkout() {
    // Descendant of the source worktree: the same working tree, contested.
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let inner = tree(&repo, "pkg");
    assert_eq!(
        basis_with_other_claim(temp.path(), &repo, &inner),
        "contested"
    );

    // Source inside a subdirectory, other claim at the checkout root: same checkout.
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let sub = tree(&repo, "pkg");
    assert_eq!(
        basis_with_other_claim(temp.path(), &sub, &repo),
        "contested"
    );

    // Sibling packages of one checkout share one working tree: contested.
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let pkg_a = tree(&repo, "pkg-a");
    let pkg_b = tree(&repo, "pkg-b");
    assert_eq!(
        basis_with_other_claim(temp.path(), &pkg_a, &pkg_b),
        "contested"
    );

    // A sibling worktree/checkout is a different working tree: allowed (positive control).
    let temp = tempfile::tempdir().unwrap();
    let a = tree(temp.path(), "a");
    let b = tree(temp.path(), "b");
    git_init(&a);
    git_init(&b);
    assert_eq!(basis_with_other_claim(temp.path(), &a, &b), "no_evidence");

    // A plain (non-Git) ancestor folder holding the repo is not the same working tree.
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "plain/repo");
    git_init(&repo);
    let plain = temp.path().join("plain");
    assert_eq!(
        basis_with_other_claim(temp.path(), &repo, &plain),
        "no_evidence"
    );
}

fn handoff_cli(config: &Path, sub: &str, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["agent", "handoff", sub, "--config"])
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

#[test]
fn typed_handoff_cli_uses_the_same_gates_as_the_other_entry_points() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let (cfg, _) = config(root, 45999);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let text = root.join("reviewed.txt");
    std::fs::write(&text, "Reviewed summary").unwrap();
    let text_arg = text.to_str().unwrap();
    let base = ["--issue", "DEMO-1", "--source", "s1"];
    let with_text: Vec<&str> = base
        .iter()
        .copied()
        .chain(["--context-file", text_arg])
        .collect();
    let preview = handoff_cli(&cfg, "preview", &with_text).unwrap();
    let token = preview["approval"]["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 64);
    let path = state.join("work").join("DEMO-1").join("work.json");
    let before = std::fs::read(&path).unwrap();
    let create = |token: &str, yes: bool| {
        let mut args: Vec<&str> = with_text.clone();
        args.extend(["--approval", token]);
        if yes {
            args.push("--yes");
        }
        handoff_cli(&cfg, "create", &args)
    };
    assert!(create(&token, false).is_err(), "no --yes");
    assert!(create(&"0".repeat(64), true).is_err(), "wrong token");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let created = create(&token, true).unwrap();
    assert_eq!(created["launched"], false);
    let id = created["id"].as_str().unwrap().to_string();
    let info = handoff_cli(&cfg, "resume-info", &["--issue", "DEMO-1", "--id", &id]).unwrap();
    assert_eq!(info["new_session"], true);
    assert_eq!(info["can_launch"], false);
    assert_eq!(info["args"], json!([]));
    // Drift after approval stops the launch information, as on every other entry point.
    std::fs::write(repo.join("late.txt"), "changed").unwrap();
    assert!(handoff_cli(&cfg, "resume-info", &["--issue", "DEMO-1", "--id", &id]).is_err());
}

fn claim_current_handoff(
    store: &ted::work::Store,
    key: &str,
    id: &str,
) -> anyhow::Result<ted::work::LaunchClaim> {
    let work = store.load(key)?;
    let expected = work
        .sessions
        .iter()
        .find(|s| s.id == id)
        .and_then(|s| s.handoff.as_ref())
        .map(|h| h.approved_target_identity.as_str());
    store.handoff_claim_launch(key, id, expected)
}

#[test]
fn first_handoff_launch_revalidates_the_complete_approval_not_only_head_and_dirty() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let (cfg, _) = config(root, 45999);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let preview = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    let token = preview["approval"]["token"].as_str().unwrap();
    let (_, id) = store
        .handoff_create("DEMO-1", "s1", "summary", true, token)
        .unwrap();
    let path = state.join("work/DEMO-1/work.json");
    let pristine = std::fs::read(&path).unwrap();
    let saved: Value = serde_json::from_slice(&pristine).unwrap();
    assert_eq!(
        saved["sessions"][1]["handoff"]["approved_snapshot_v2"],
        token
    );
    assert!(
        saved["sessions"][1]["handoff"]["approved_snapshot"].is_null(),
        "old first-launch reader must see a missing legacy token and refuse"
    );
    let assert_refused = || {
        let before = std::fs::read(&path).unwrap();
        assert!(handoff_cli(&cfg, "resume-info", &["--issue", "DEMO-1", "--id", &id]).is_err());
        assert!(claim_current_handoff(&store, "DEMO-1", &id).is_err());
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "a failed check must not write"
        );
    };
    // A new branch pointing at the identical commit has identical HEAD and dirty hash.
    let old_branch = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["branch", "--show-current"])
        .output()
        .unwrap();
    assert!(old_branch.status.success());
    let old_branch = String::from_utf8(old_branch.stdout).unwrap();
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["checkout", "-q", "-b", "same-head-other-branch"])
            .status()
            .unwrap()
            .success()
    );
    assert_refused();
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["checkout", "-q", old_branch.trim()])
            .status()
            .unwrap()
            .success()
    );
    // A metadata-only change to approved context/source/target is not covered by HEAD/dirty.
    let nested = tree(&repo, "nested");
    for (row, field, value) in [
        (0, "checkpoint", json!("different checkpoint")),
        (0, "repo", json!("DEMO/other")),
        (0, "branch", json!("feature/other")),
        (0, "external_id", json!(U_OTHER)),
        (1, "cwd", json!(nested)),
        (1, "repo", json!("DEMO/other")),
        (1, "external_id", json!(U_DUP)),
        (1, "agent", json!("Copilot")),
        (1, "package", json!("other-scope")),
        (1, "branch", json!("feature/other")),
    ] {
        let mut changed: Value = serde_json::from_slice(&pristine).unwrap();
        changed["sessions"][row][field] = value;
        std::fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert_refused();
    }
    let mut changed: Value = serde_json::from_slice(&pristine).unwrap();
    changed["sessions"][1]["handoff"]["context"] = json!("a different summary");
    std::fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
    assert_refused();

    // Neither an old-token record nor a mixed old+new record may authorize a start.
    for mixed in [false, true] {
        let mut old: Value = serde_json::from_slice(&pristine).unwrap();
        let h = old["sessions"][1]["handoff"].as_object_mut().unwrap();
        h.insert("approved_snapshot".into(), json!(token));
        if !mixed {
            h.remove("approved_snapshot_v2");
            h.remove("approved_target_identity");
        }
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert_refused();
        assert!(
            store
                .handoff_create("DEMO-1", "s1", "summary", true, token)
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    // Restoring the exact approved evidence makes one real native claim possible; no
    // provider process is launched by this test.
    std::fs::write(&path, pristine).unwrap();
    assert!(handoff_cli(&cfg, "resume-info", &["--issue", "DEMO-1", "--id", &id]).is_ok());
    assert!(matches!(
        claim_current_handoff(&store, "DEMO-1", &id).unwrap(),
        ted::work::LaunchClaim::Claimed(_)
    ));
    assert!(matches!(
        claim_current_handoff(&store, "DEMO-1", &id).unwrap(),
        ted::work::LaunchClaim::AlreadyLaunched
    ));
}

#[cfg(any(unix, windows))]
#[test]
fn first_handoff_launch_rejects_alias_retarget_even_at_identical_head() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let clone = root.join("clone");
    assert!(
        Command::new("git")
            .args(["clone", "-q", "--local"])
            .arg(&repo)
            .arg(&clone)
            .status()
            .unwrap()
            .success()
    );
    let alias = root.join("reviewed-alias");
    let link = |target: &Path| {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, &alias).unwrap();
        #[cfg(windows)]
        assert!(
            Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&alias)
                .arg(target)
                .output()
                .unwrap()
                .status
                .success(),
            "junction fixture creation failed"
        );
    };
    let unlink = || {
        #[cfg(unix)]
        std::fs::remove_file(&alias).unwrap();
        #[cfg(windows)]
        std::fs::remove_dir(&alias).unwrap();
    };
    link(&repo);
    let (cfg, _) = config(root, 45999);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &alias)],
    );
    let store = ted::work::Store::new(&state);
    let preview = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    let token = preview["approval"]["token"].as_str().unwrap();
    // A legitimate attachment using an equivalent canonical spelling preserves the
    // existing reviewed launch spelling. It must not invalidate the approval.
    store
        .attach_copilot("DEMO-1", U_LIVE, &repo, Some("s1"))
        .unwrap();
    let same = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    assert_eq!(same["approval"]["token"], token);
    assert_eq!(same["cwd"], json!(alias));
    let (_, id) = store
        .handoff_create("DEMO-1", "s1", "summary", true, token)
        .unwrap();
    assert!(handoff_cli(&cfg, "resume-info", &["--issue", "DEMO-1", "--id", &id]).is_ok());
    let path = state.join("work/DEMO-1/work.json");
    let before = std::fs::read(&path).unwrap();
    let post_create = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    unlink();
    link(&clone);
    let retarget = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    assert_eq!(
        preview["snapshot"]["worktree_head"],
        retarget["snapshot"]["worktree_head"]
    );
    assert_eq!(
        preview["snapshot"]["dirty_fingerprint"],
        retarget["snapshot"]["dirty_fingerprint"]
    );
    assert_ne!(
        retarget["approval"]["token"],
        post_create["approval"]["token"]
    );
    assert!(handoff_cli(&cfg, "resume-info", &["--issue", "DEMO-1", "--id", &id]).is_err());
    assert!(claim_current_handoff(&store, "DEMO-1", &id).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    unlink();
    link(&repo);
    assert!(matches!(
        claim_current_handoff(&store, "DEMO-1", &id).unwrap(),
        ted::work::LaunchClaim::Claimed(_)
    ));
}

#[cfg(unix)]
#[test]
fn canonical_checkout_does_not_trim_meaningful_path_whitespace() {
    let temp = tempfile::tempdir().unwrap();
    let ordinary = tree(temp.path(), "repo");
    let spaced = tree(temp.path(), "repo ");
    git_init(&ordinary);
    git_init(&spaced);
    assert_eq!(
        ted::handoff_snapshot::canonical_toplevel(&spaced),
        Some(spaced.canonicalize().unwrap())
    );
}

#[test]
fn stale_native_selection_cannot_claim_recreated_target_after_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let (cfg, _) = config(root, 45999);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let first = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    let token = first["approval"]["token"].as_str().unwrap();
    let (_, id) = store
        .handoff_create("DEMO-1", "s1", "summary", true, token)
        .unwrap();
    let selected = ted::workspace::resume_spec(&state, "DEMO-1", &id).unwrap();
    assert!(selected.native_handoff_identity.is_some());
    let public = handoff_cli(&cfg, "resume-info", &["--issue", "DEMO-1", "--id", &id]).unwrap();
    assert!(public.get("native_handoff_identity").is_none());
    // Pending was never launched: normal rollback is allowed. The next approved
    // generation has the same local record id but a different approval epoch/UUID.
    rollback(&store, &state, 1, true).unwrap();
    let second = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    let next_token = second["approval"]["token"].as_str().unwrap();
    assert_ne!(token, next_token);
    let (_, fresh_id) = store
        .handoff_create("DEMO-1", "s1", "summary", true, next_token)
        .unwrap();
    assert_eq!(fresh_id, id);
    let fresh = ted::workspace::resume_spec(&state, "DEMO-1", &fresh_id).unwrap();
    assert_ne!(selected.session_id, fresh.session_id);
    assert_ne!(
        selected.native_handoff_identity,
        fresh.native_handoff_identity
    );
    let path = state.join("work/DEMO-1/work.json");
    let before = std::fs::read(&path).unwrap();
    assert!(
        store
            .handoff_claim_launch("DEMO-1", &id, selected.native_handoff_identity.as_deref())
            .is_err()
    );
    assert!(store.handoff_claim_launch("DEMO-1", &id, None).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(matches!(
        store
            .handoff_claim_launch("DEMO-1", &id, fresh.native_handoff_identity.as_deref())
            .unwrap(),
        ted::work::LaunchClaim::Claimed(_)
    ));
}

#[test]
fn opaque_provider_ids_are_legacy_sources_not_unknown_evidence() {
    // Copilot ids are opaque, not UUIDs: no TED evidence can exist for them, which is
    // the explicit legacy `no_evidence` case, never `contested`/unknown.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session(
            "s1",
            "GitHub Copilot",
            "copilot-opaque-fixture",
            &repo,
        )],
    );
    let store = ted::work::Store::new(&state);
    let preview = store
        .handoff_preview("DEMO-1", "s1", Some("summary"))
        .unwrap();
    assert_eq!(
        preview["snapshot"]["source"]["ownership"]["handoff_basis"],
        "no_evidence"
    );
}

#[test]
fn concurrent_handoff_creates_commit_once_and_keep_the_generation_fence() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let first = store.handoff_preview("DEMO-1", "s1", Some("one")).unwrap()["approval"]["token"]
        .as_str()
        .unwrap()
        .to_string();
    let second = store.handoff_preview("DEMO-1", "s1", Some("two")).unwrap()["approval"]["token"]
        .as_str()
        .unwrap()
        .to_string();
    // Eight racing creates: four with the first reviewed text, four with the second.
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let (text, token) = if i % 2 == 0 {
                    ("one", first.clone())
                } else {
                    ("two", second.clone())
                };
                let state = state.clone();
                scope.spawn(move || {
                    ted::work::Store::new(&state)
                        .handoff_create("DEMO-1", "s1", text, true, &token)
                        .map(|(_, id)| (text, id))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let won: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    assert!(!won.is_empty());
    // Exactly one target and one generation bump, whichever text won the race; the loser
    // text is refused (a different context is not a replay) and never writes.
    let w = store.load("DEMO-1").unwrap();
    assert_eq!(w.sessions.len(), 2, "one target only");
    assert_eq!(w.owner_generation, 1);
    assert!(won.iter().all(|(t, id)| *t == won[0].0 && *id == won[0].1));
}

#[test]
fn handoff_rollback_restores_exact_bytes_keeps_the_new_record_and_is_fenced() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let (cfg, _) = config(root, 45998);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let path = state.join("work").join("DEMO-1").join("work.json");
    let original = std::fs::read(&path).unwrap();
    // No handoff yet: nothing to restore.
    let none = handoff_cli(&cfg, "rollback-plan", &["--issue", "DEMO-1"]).unwrap();
    assert_eq!(none["available"], false);
    let store = ted::work::Store::new(&state);
    let token = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap()["approval"]["token"]
        .as_str()
        .unwrap()
        .to_string();
    store
        .handoff_create("DEMO-1", "s1", "text", true, &token)
        .unwrap();
    let after = std::fs::read(&path).unwrap();
    let plan = handoff_cli(&cfg, "rollback-plan", &["--issue", "DEMO-1"]).unwrap();
    assert_eq!(plan["available"], true);
    assert_eq!(plan["owner_generation"], 1);
    assert_eq!(
        plan["sessions_removed_by_restore"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let digest = plan["digest"].as_str().unwrap().to_string();
    let args = |generation: &'static str, yes: bool| {
        let mut v = vec![
            "--issue",
            "DEMO-1",
            "--expected-generation",
            generation,
            "--expected-digest",
            digest.as_str(),
        ];
        if yes {
            v.push("--yes");
        }
        handoff_cli(&cfg, "rollback", &v)
    };
    assert!(args("1", false).is_err(), "needs --yes");
    assert!(args("2", true).is_err(), "stale generation");
    assert!(args("0", true).is_err(), "generation 0 is not a handoff");
    assert_eq!(std::fs::read(&path).unwrap(), after);
    // A different record with the same generation must not be authorized by this plan.
    assert!(
        handoff_cli(
            &cfg,
            "rollback",
            &[
                "--issue",
                "DEMO-1",
                "--expected-generation",
                "1",
                "--expected-digest",
                &"0".repeat(64),
                "--yes"
            ],
        )
        .is_err()
    );
    args("1", true).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let kept = path.with_file_name(format!("work.post-handoff-1-{}.json", &digest[..12]));
    assert_eq!(std::fs::read(&kept).unwrap(), after);
    assert_eq!(store.load("DEMO-1").unwrap().owner_generation, 0);
    assert!(!path.with_file_name("work.pre-handoff.json").exists());
    // A second rollback has nothing to do and never overwrites the kept record.
    assert!(args("1", true).is_err());
    assert_eq!(std::fs::read(&kept).unwrap(), after);
    // The restored record repeats generation 0, but an approval taken before the rollback can
    // never be replayed against it (monotonic epoch).
    assert!(
        store
            .handoff_create("DEMO-1", "s1", "text", true, &token)
            .is_err(),
        "stale approval must not survive a rollback"
    );
    let fresh = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap()["approval"]["token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(fresh, token);
    store
        .handoff_create("DEMO-1", "s1", "text", true, &fresh)
        .unwrap();
}

#[test]
fn interrupted_handoff_leaves_a_recovery_point_but_no_writer_authority() {
    // Crash window: the recovery point exists but work.json was never advanced.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let path = state.join("work").join("DEMO-1").join("work.json");
    let pre = path.with_file_name("work.pre-handoff.json");
    std::fs::copy(&path, &pre).unwrap();
    let original = std::fs::read(&path).unwrap();
    let store = ted::work::Store::new(&state);
    // The leftover recovery point grants nothing: no target, generation still 0, and the
    // old owner can still be previewed (no half-applied transition is visible).
    let w = store.load("DEMO-1").unwrap();
    assert_eq!(w.owner_generation, 0);
    assert_eq!(w.sessions.len(), 1);
    // A later retry commits normally and leaves the existing recovery point untouched.
    let token = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap()["approval"]["token"]
        .as_str()
        .unwrap()
        .to_string();
    store
        .handoff_create("DEMO-1", "s1", "text", true, &token)
        .unwrap();
    assert_eq!(std::fs::read(&pre).unwrap(), original);
    assert_eq!(store.load("DEMO-1").unwrap().owner_generation, 1);
    // A stale temp file from an interrupted atomic write is not a record.
    std::fs::write(path.with_extension("tmp"), b"{ truncated").unwrap();
    assert_eq!(store.load("DEMO-1").unwrap().owner_generation, 1);
}

// Real native child with uncontested evidence across all three public surfaces.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verified_resource_snapshot_only_for_exact_registered_process() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let state = root.join("state");
    let cwd = root.join("fixture");
    std::fs::create_dir_all(&cwd).unwrap();
    save(
        &state,
        "DEMO-1",
        vec![
            session("s1", "Claude", U_LIVE, &cwd),
            session("s2", "Claude", U_NONE, &cwd),
        ],
    );
    let mut processes = Fixture { children: vec![] };
    start(
        &mut processes.children,
        &state,
        U_LIVE,
        "DEMO-1",
        "s1",
        &cwd,
    );
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let (config_path, text) = config(root, port);
    let assert_metrics = |value: &Value| {
        let rows = value["rows"].as_array().unwrap();
        let live = rows.iter().find(|r| r["id"] == "s1").unwrap();
        let none = rows.iter().find(|r| r["id"] == "s2").unwrap();
        assert_eq!(live["liveness"]["state"], "live");
        assert!(
            matches!(
                live["resources"]["status"].as_str(),
                Some("sampled" | "partial")
            ),
            "{live}"
        );
        assert!(live["resources"]["cpu_time_ms"].is_u64(), "{live}");
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert!(
            live["resources"]["resident_bytes"]
                .as_u64()
                .is_some_and(|n| n > 0),
            "{live}"
        );
        assert!(live["resources"]["observed_at"].is_string());
        assert_eq!(none["resources"]["status"], "unverified_process");
        assert!(none["resources"]["cpu_time_ms"].is_null());
        assert!(none["resources"]["resident_bytes"].is_null());
        assert!(none["resources"]["observed_at"].is_null());
        assert!(!value.to_string().contains("process_token"));
    };
    let evidence_path = evidence_path(&state, U_LIVE);
    let original = std::fs::read(&evidence_path).unwrap();
    assert_metrics(&cli(&config_path, &["--issue", "DEMO-1"]).unwrap());
    assert_metrics(&mcp(&config_path, json!({"issue":"DEMO-1"})).unwrap());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&text).unwrap(),
            config_path: config_path.clone(),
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
    assert!(
        http(port, "bad", "/api/agent/inventory?issue=DEMO-1")
            .await
            .starts_with("HTTP/1.1 401")
    );
    assert_metrics(&body(
        http(port, token, "/api/agent/inventory?issue=DEMO-1").await,
    ));
    assert_eq!(std::fs::read(&evidence_path).unwrap(), original);
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    // An altered creation token makes the same PID a reused identity, never sampled.
    let mut bad: Value = serde_json::from_slice(&original).unwrap();
    bad["process_token"] = json!(bad["process_token"].as_u64().unwrap() ^ 1);
    std::fs::write(&evidence_path, serde_json::to_vec(&bad).unwrap()).unwrap();
    let reused = cli(&config_path, &["--issue", "DEMO-1"]).unwrap();
    let row = reused["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "s1")
        .unwrap();
    assert_eq!(row["liveness"]["reason"], "pid_reused");
    assert!(row["resources"]["cpu_time_ms"].is_null());
    assert!(row["resources"]["resident_bytes"].is_null());
    // Exited child is not sampled, even with the original token restored.
    std::fs::write(&evidence_path, original).unwrap();
    processes.children[0].kill().unwrap();
    processes.children[0].wait().unwrap();
    let ended = cli(&config_path, &["--issue", "DEMO-1"]).unwrap();
    let row = ended["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "s1")
        .unwrap();
    assert_eq!(row["liveness"]["reason"], "process_not_found");
    assert!(row["resources"]["cpu_time_ms"].is_null());
    assert!(row["resources"]["resident_bytes"].is_null());
}

#[test]
fn mcp_and_cli_agree_on_every_handoff_gate() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let (cfg, _) = config(root, 45997);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let path = state.join("work").join("DEMO-1").join("work.json");
    let preview = mcp_tool(
        &cfg,
        "ted_workspace_handoff_preview",
        json!({"key":"DEMO-1","source_id":"s1","context":"text"}),
    )
    .unwrap();
    let token = preview["approval"]["token"].as_str().unwrap().to_string();
    let before = std::fs::read(&path).unwrap();
    let create = |token: &str, confirmed: bool| {
        mcp_tool(
            &cfg,
            "ted_workspace_handoff_create",
            json!({"key":"DEMO-1","source_id":"s1","context":"text","confirmed":confirmed,"approval":token}),
        )
    };
    assert!(create(&token, false).is_err(), "not confirmed");
    assert!(create(&"0".repeat(64), true).is_err(), "wrong token");
    assert!(
        mcp_tool(
            &cfg,
            "ted_workspace_handoff_create",
            json!({"key":"DEMO-1","source_id":"s1","context":"other text","confirmed":true,"approval":token}),
        )
        .is_err(),
        "token bound to the exact text"
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let created = create(&token, true).unwrap();
    let id = created["id"]
        .as_str()
        .or_else(|| created["target_id"].as_str())
        .or_else(|| created["work"]["sessions"][1]["id"].as_str())
        .unwrap()
        .to_string();
    let via_mcp = |id: &str| {
        mcp_tool(
            &cfg,
            "ted_workspace_resume_info",
            json!({"key":"DEMO-1","id":id}),
        )
    };
    let via_cli = |id: &str| handoff_cli(&cfg, "resume-info", &["--issue", "DEMO-1", "--id", id]);
    assert_eq!(
        via_mcp(&id).unwrap()["new_session"],
        via_cli(&id).unwrap()["new_session"]
    );
    // Drift: both surfaces refuse the launch information.
    std::fs::write(repo.join("late.txt"), "changed").unwrap();
    assert!(via_mcp(&id).is_err());
    assert!(via_cli(&id).is_err());
}

#[test]
fn two_issues_cannot_claim_one_checkout_and_a_pending_handoff_holds_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    for (key, uuid) in [("DEMO-1", U_LIVE), ("DEMO-2", U_OTHER)] {
        save(
            &state,
            key,
            vec![session("s1", "GitHub Copilot", uuid, &repo)],
        );
    }
    let store = ted::work::Store::new(&state);
    let token = |key: &str| {
        store.handoff_preview(key, "s1", Some("text")).unwrap()["approval"]["token"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (t1, t2) = (token("DEMO-1"), token("DEMO-2"));
    // Racing claimants on different issues: exactly one wins.
    let results: Vec<bool> = std::thread::scope(|scope| {
        let handles: Vec<_> = [("DEMO-1", t1.clone()), ("DEMO-2", t2.clone())]
            .into_iter()
            .map(|(key, t)| {
                let state = state.clone();
                scope.spawn(move || {
                    ted::work::Store::new(&state)
                        .handoff_create(key, "s1", "text", true, &t)
                        .is_ok()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|ok| **ok).count(), 1, "{results:?}");
    let (winner, loser) = if results[0] {
        ("DEMO-1", "DEMO-2")
    } else {
        ("DEMO-2", "DEMO-1")
    };
    // The pending target keeps holding the checkout until it is launched or ended.
    let fresh = token(loser);
    assert!(
        store
            .handoff_create(loser, "s1", "text", true, &fresh)
            .is_err()
    );
    let w = store.load(winner).unwrap();
    let target = w.sessions.iter().find(|s| s.handoff.is_some()).unwrap();
    store
        .end_session(winner, &target.id, Some("abandoned before launch"))
        .unwrap();
    let fresh = token(loser);
    assert!(
        store
            .handoff_create(loser, "s1", "text", true, &fresh)
            .is_ok()
    );
}

#[test]
fn snapshot_hashes_repository_files_even_when_the_source_cwd_is_a_subdirectory() {
    // `git status` paths are relative to the repository root. A subdirectory cwd must still
    // bind the approval to the bytes of files elsewhere in the same checkout.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let sub = tree(&repo, "pkg");
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &sub)],
    );
    let store = ted::work::Store::new(&state);
    let hash = |store: &ted::work::Store| {
        store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap()["approval"]["token"]
            .as_str()
            .map(str::to_string)
    };
    std::fs::write(repo.join("outside-cwd.txt"), "one").unwrap();
    let first = hash(&store).unwrap();
    std::fs::write(repo.join("outside-cwd.txt"), "two").unwrap();
    let second = hash(&store).unwrap();
    assert_ne!(
        first, second,
        "same status line, different bytes elsewhere in the checkout"
    );
    assert!(
        store
            .handoff_create("DEMO-1", "s1", "text", true, &first)
            .is_err()
    );
}

#[cfg(unix)]
#[test]
fn snapshot_fails_closed_when_a_changed_file_sits_behind_a_symlinked_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let outside = tree(root, "outside");
    std::fs::write(outside.join("secret.txt"), "x").unwrap();
    // A tracked file path whose parent directory becomes a link that leaves the checkout.
    std::fs::create_dir(repo.join("dir")).unwrap();
    std::fs::write(repo.join("dir").join("f.txt"), "tracked").unwrap();
    for args in [
        vec!["add", "dir/f.txt"],
        vec![
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "-m",
            "x",
        ],
    ] {
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    std::fs::remove_dir_all(repo.join("dir")).unwrap();
    std::os::unix::fs::symlink(&outside, repo.join("dir")).unwrap();
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let preview = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    // Either the link itself is hashed as a link (typechange) or the snapshot is unknown;
    // it never follows the link to read bytes outside the checkout.
    let outside_bytes_used = preview["snapshot"]["unknown_reason"].is_null()
        && preview["snapshot"]["dirty_files"].as_u64() == Some(0);
    assert!(!outside_bytes_used);
}

async fn post(port: u16, token: &str, uri: &str, body: &Value) -> (u16, Value) {
    let payload = body.to_string();
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let req = format!(
        "POST {uri} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    socket.write_all(req.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), socket.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let json = text
        .split_once("\r\n\r\n")
        .and_then(|(_, b)| serde_json::from_str(b).ok())
        .unwrap_or(Value::Null);
    (status, json)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_handoff_applies_the_same_gates_as_cli_and_mcp() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let (config_path, text) = config(root, port);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&text).unwrap(),
            config_path: config_path.clone(),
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
    let token = url.split_once("#token=").unwrap().1.to_string();
    let call = |body: Value| {
        let token = token.clone();
        async move { post(port, &token, "/api/workspace", &body).await }
    };
    let (status, preview) =
        call(json!({"action":"handoff_preview","key":"DEMO-1","source_id":"s1","context":"text"}))
            .await;
    assert_eq!(status, 200, "{preview}");
    let approval = preview["approval"]["token"].as_str().unwrap().to_string();
    let path = state.join("work").join("DEMO-1").join("work.json");
    let before = std::fs::read(&path).unwrap();
    let create = |context: &'static str, approval: String, confirmed: bool| {
        call(
            json!({"action":"handoff_create","key":"DEMO-1","source_id":"s1","context":context,"confirmed":confirmed,"approval":approval}),
        )
    };
    assert_ne!(
        create("text", approval.clone(), false).await.0,
        200,
        "not confirmed"
    );
    assert_ne!(
        create("text", "0".repeat(64), true).await.0,
        200,
        "wrong token"
    );
    assert_ne!(
        create("other text", approval.clone(), true).await.0,
        200,
        "other text"
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let (status, created) = create("text", approval, true).await;
    assert_eq!(status, 200, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    let (status, info) = call(json!({"action":"resume_info","key":"DEMO-1","id":id})).await;
    assert_eq!(status, 200, "{info}");
    assert_eq!(info["new_session"], true);
    // Drift after approval: HTTP refuses exactly like the CLI.
    std::fs::write(repo.join("late.txt"), "changed").unwrap();
    assert_ne!(
        call(json!({"action":"resume_info","key":"DEMO-1","id":id}))
            .await
            .0,
        200
    );
    assert!(
        handoff_cli(
            &config_path,
            "resume-info",
            &["--issue", "DEMO-1", "--id", &id]
        )
        .is_err()
    );
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[test]
fn handoff_current_native_registration_is_the_only_rollback_exit_evidence() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let preview = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let (work, target) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            preview["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let uuid = work.sessions[1].external_id.clone();
    let LaunchClaim::Claimed(token) = claim_current_handoff(&store, "DEMO-1", &target).unwrap()
    else {
        panic!("claim");
    };
    // Synthetic child only: exact claim must register this native PID.
    let child = sleeper();
    let registration = agent_live::register_handoff(
        &state,
        &spec(&uuid, "DEMO-1", &target, &repo),
        child.id(),
        &token,
    )
    .unwrap();
    assert!(
        store
            .handoff_complete_launch("DEMO-1", &target, &uuid, "forged", &registration)
            .is_err()
    );
    assert!(
        store
            .handoff_release_claim("DEMO-1", &target, &uuid, &token)
            .is_err()
    );
    assert!(rollback(&store, &state, 1, true).is_err());
    store
        .handoff_complete_launch("DEMO-1", &target, &uuid, &token, &registration)
        .unwrap();
    assert!(rollback(&store, &state, 1, true).is_err());
    kill(child);
    // The exact process exit is verified: a native resume may claim (fenced), and a claim that
    // never spawned goes back to the previous live record.
    let LaunchClaim::Claimed(resume_token) =
        claim_current_handoff(&store, "DEMO-1", &target).unwrap()
    else {
        panic!("verified exit permits a native resume claim");
    };
    assert_eq!(
        claim_current_handoff(&store, "DEMO-1", &target).unwrap(),
        LaunchClaim::AlreadyLaunched,
        "second resume claim while the first is starting"
    );
    assert!(
        store
            .handoff_release_claim("DEMO-1", &target, &uuid, "forged")
            .is_err()
    );
    store
        .handoff_release_claim("DEMO-1", &target, &uuid, &resume_token)
        .unwrap();
    // A different issue can reserve the checkout after the exact exit.
    // The old owner cannot resume or restore its source into that claim.
    save(
        &state,
        "DEMO-2",
        vec![session("s1", "GitHub Copilot", U_OTHER, &repo)],
    );
    let preview2 = store
        .handoff_preview("DEMO-2", "s1", Some("other"))
        .unwrap();
    let (_, target2) = store
        .handoff_create(
            "DEMO-2",
            "s1",
            "other",
            true,
            preview2["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    assert!(
        claim_current_handoff(&store, "DEMO-1", &target).is_err(),
        "the checkout is held by another issue; resume cannot claim it"
    );
    assert!(
        rollback(&store, &state, 1, true).is_err(),
        "another issue holds checkout"
    );
    store.end_session("DEMO-2", &target2, None).unwrap();
    rollback(&store, &state, 1, true).unwrap();
    assert_eq!(store.load("DEMO-1").unwrap().owner_generation, 0);
}

#[test]
fn handoff_starting_rollback_and_unbound_legacy_exit_fail_closed() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let preview = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let (work, target) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            preview["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let uuid = work.sessions[1].external_id.clone();
    let LaunchClaim::Claimed(token) = claim_current_handoff(&store, "DEMO-1", &target).unwrap()
    else {
        panic!("claim");
    };
    // Unbound historical process proof cannot complete a new generation.
    let child = sleeper();
    let old =
        agent_live::register(&state, &spec(&uuid, "DEMO-1", &target, &repo), child.id()).unwrap();
    assert!(
        store
            .handoff_complete_launch("DEMO-1", &target, &uuid, &token, &old)
            .is_err()
    );
    kill(child);
    assert!(
        rollback(&store, &state, 1, true).is_err(),
        "Starting never rolls back on an old exit"
    );
    assert!(
        store
            .handoff_release_claim("DEMO-1", &target, &uuid, &token)
            .is_err(),
        "existing evidence holds claim"
    );
    store.end_session("DEMO-1", &target, None).unwrap();
    assert!(rollback(&store, &state, 1, true).is_err());
    // Simulate an older persisted unbound Live record, not a launch path.
    let path = state.join("work").join("DEMO-1").join("work.json");
    let mut raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    raw["sessions"][1]["handoff"]["launch_state"] = json!("live");
    raw["sessions"][1]["handoff"]["launched"] = json!(true);
    raw["sessions"][1]["handoff"]["claim_token"] = json!("");
    std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
    assert!(
        rollback(&store, &state, 1, true).is_err(),
        "legacy Live has no bound completed process"
    );
    assert_eq!(
        claim_current_handoff(&store, "DEMO-1", &target).unwrap(),
        LaunchClaim::AlreadyLaunched
    );
}

/// Rolls back against the digest of the record as it is now (what `rollback-plan` reports).
fn rollback(
    store: &ted::work::Store,
    state: &Path,
    generation: u64,
    confirmed: bool,
) -> anyhow::Result<()> {
    // Use exactly the same versioned record+epoch digest as the CLI.
    let _ = state;
    let plan = store.handoff_rollback_plan("DEMO-1")?;
    let digest = plan["digest"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("No active rollback plan"))?;
    store.handoff_rollback("DEMO-1", generation, digest, confirmed)
}

#[cfg(unix)]
#[test]
fn staged_sibling_blob_and_inherited_git_env_cannot_redirect_the_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let sub = tree(&repo, "pkg");
    let sibling = tree(&repo, "other");
    std::fs::write(sibling.join("f.txt"), "v1").unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "{args:?}");
    };
    git(&repo, &["add", "other/f.txt"]);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &sub)],
    );
    let store = ted::work::Store::new(&state);
    let token = |store: &ted::work::Store| {
        store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap()["approval"]["token"]
            .as_str()
            .map(str::to_string)
    };
    let first = token(&store).unwrap();
    // Same worktree bytes and same status line, different staged blob in a sibling directory.
    std::fs::write(sibling.join("f.txt"), "v2").unwrap();
    git(&repo, &["add", "other/f.txt"]);
    std::fs::write(sibling.join("f.txt"), "v1").unwrap();
    let second = token(&store).unwrap();
    assert_ne!(
        first, second,
        "staged sibling blob must change the snapshot"
    );
    // An inherited GIT_DIR pointing at another repository must not select the evidence.
    let decoy = tree(root, "decoy");
    git_init(&decoy);
    let (cfg, _) = config(root, 45998);
    let run = |env: bool| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ted"));
        c.args(["agent", "handoff", "preview", "--config"])
            .arg(&cfg)
            .args(["--issue", "DEMO-1", "--source", "s1"])
            .env("TED_TOOLS_LOG_DIR", root.join("error-logs"));
        if env {
            c.env("GIT_DIR", decoy.join(".git"))
                .env("GIT_WORK_TREE", &decoy);
        }
        let out = c.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        v["approval"]["token"].as_str().map(str::to_string)
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn corrupt_handoff_epoch_is_an_error_not_zero() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    assert!(store.handoff_preview("DEMO-1", "s1", Some("text")).is_ok());
    std::fs::write(
        state.join("work").join("DEMO-1").join("handoff-epoch"),
        "garbage",
    )
    .unwrap();
    assert!(store.handoff_preview("DEMO-1", "s1", Some("text")).is_err());
    assert!(
        store
            .handoff_create("DEMO-1", "s1", "text", true, &"0".repeat(64))
            .is_err()
    );
}

#[test]
fn records_without_a_launch_state_read_conservatively_and_plain_sessions_are_unchanged() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    // A session that never had a handoff: no claim, nothing changes.
    assert_eq!(
        claim_current_handoff(&store, "DEMO-1", "s1").unwrap(),
        LaunchClaim::NotHandoff
    );
    let token = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap()["approval"]["token"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, target) = store
        .handoff_create("DEMO-1", "s1", "text", true, &token)
        .unwrap();
    let path = state.join("work").join("DEMO-1").join("work.json");
    let rewrite = |launched: bool| {
        let mut v: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for s in v["sessions"].as_array_mut().unwrap() {
            if let Some(h) = s.get_mut("handoff").and_then(Value::as_object_mut) {
                h.remove("launch_state");
                h.remove("claim_token");
                h.insert("launched".into(), Value::Bool(launched));
            }
        }
        std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    };
    // Old record, launched=true: read as live; a claim for another start is refused.
    rewrite(true);
    assert_eq!(
        claim_current_handoff(&store, "DEMO-1", &target).unwrap(),
        LaunchClaim::AlreadyLaunched
    );
    // Old record, launched=false: pending; exactly one claim wins.
    rewrite(false);
    assert!(matches!(
        claim_current_handoff(&store, "DEMO-1", &target).unwrap(),
        LaunchClaim::Claimed(_)
    ));
    assert_eq!(
        claim_current_handoff(&store, "DEMO-1", &target).unwrap(),
        LaunchClaim::AlreadyLaunched
    );
}

#[test]
fn assume_unchanged_index_entries_fail_closed_and_other_issue_cannot_attach_the_target_uuid() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    std::fs::write(repo.join("tracked.txt"), "one").unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["add", "tracked.txt"]);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    save(&state, "DEMO-2", vec![]);
    let store = ted::work::Store::new(&state);
    let preview = || store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    assert!(preview()["approval"]["token"].is_string());
    git(&["update-index", "--assume-unchanged", "tracked.txt"]);
    let p = preview();
    assert!(p["approval"]["token"].is_null(), "{p}");
    git(&["update-index", "--no-assume-unchanged", "tracked.txt"]);
    git(&["update-index", "--skip-worktree", "tracked.txt"]);
    assert!(preview()["approval"]["token"].is_null());
    git(&["update-index", "--no-skip-worktree", "tracked.txt"]);
    // A handoff target's UUID cannot be attached from another issue.
    let token = preview()["approval"]["token"].as_str().unwrap().to_string();
    let (work, _) = store
        .handoff_create("DEMO-1", "s1", "text", true, &token)
        .unwrap();
    let uuid = work.sessions[1].external_id.clone();
    assert!(
        store
            .attach_claude("DEMO-2", &uuid, &repo, None, None, None)
            .is_err()
    );
}

#[test]
fn handoff_uuid_alias_attach_and_unknown_inventory_fail_closed() {
    use ted::work::LaunchState;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    save(&state, "DEMO-2", vec![]);
    save(&state, "DEMO-3", vec![]);
    let store = ted::work::Store::new(&state);
    let token = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap()["approval"]["token"]
        .as_str()
        .unwrap()
        .to_string();
    let (work, target) = store
        .handoff_create("DEMO-1", "s1", "text", true, &token)
        .unwrap();
    let uuid = work.sessions[1].external_id.clone();
    // Same-issue and cross-issue case aliases cannot create plain records.
    let alias = uuid.to_ascii_uppercase();
    for case in [&uuid, &alias] {
        assert!(
            store
                .attach_claude("DEMO-1", case, &repo, None, None, None)
                .is_err()
        );
        assert!(
            store
                .attach_claude("DEMO-2", case, &repo, None, None, None)
                .is_err()
        );
    }
    store.end_session("DEMO-1", &target, None).unwrap();
    assert_eq!(
        store.load("DEMO-1").unwrap().sessions[1]
            .handoff
            .as_ref()
            .unwrap()
            .state(),
        LaunchState::Ended
    );
    assert!(
        store
            .attach_claude("DEMO-1", &alias, &repo, None, None, None)
            .is_err()
    );
    // A corrupt unrelated record never blocks ordinary work...
    std::fs::write(
        state.join("work").join("DEMO-3").join("work.json"),
        "{ not json",
    )
    .unwrap();
    let other = "8bafb3ab-7ab1-4cd6-b0f4-000000000001";
    assert!(
        store
            .attach_claude("DEMO-2", other, &repo, None, None, None)
            .is_ok()
    );
    // ...but a handoff UUID already recorded elsewhere is still refused.
    assert!(
        store
            .attach_claude("DEMO-2", &uuid, &repo, None, None, None)
            .is_err()
    );
    // A handoff start needs a complete ownership inventory: it refuses, names the file and
    // says how to fix it.
    let repo2 = tree(root, "repo2");
    git_init(&repo2);
    save(
        &state,
        "DEMO-4",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo2)],
    );
    let token4 = store
        .handoff_preview("DEMO-4", "s1", Some("other text"))
        .unwrap()["approval"]["token"]
        .as_str()
        .unwrap()
        .to_string();
    let err = store
        .handoff_create("DEMO-4", "s1", "other text", true, &token4)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("DEMO-3") && err.contains("work.json") && err.contains("onar"),
        "{err}"
    );
}

#[test]
fn native_resume_needs_verified_exit_and_replaces_the_process_proof() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let preview = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let (work, target) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            preview["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let uuid = work.sessions[1].external_id.clone();
    let start = |first: bool| {
        let LaunchClaim::Claimed(token) = claim_current_handoff(&store, "DEMO-1", &target).unwrap()
        else {
            panic!("claim expected (first={first})");
        };
        let child = sleeper();
        let registration = if first {
            agent_live::register_handoff(
                &state,
                &spec(&uuid, "DEMO-1", &target, &repo),
                child.id(),
                &token,
            )
        } else {
            let previous = store.handoff_completed_process("DEMO-1", &target).unwrap();
            agent_live::register_handoff_resume(
                &state,
                &spec(&uuid, "DEMO-1", &target, &repo),
                child.id(),
                &token,
                &previous,
            )
        }
        .unwrap();
        store
            .handoff_complete_launch("DEMO-1", &target, &uuid, &token, &registration)
            .unwrap();
        (child, registration)
    };
    let (first, first_registration) = start(true);
    // A resume registration while the earlier process is still alive is refused.
    let previous = store.handoff_completed_process("DEMO-1", &target).unwrap();
    let stray = sleeper();
    assert!(
        agent_live::register_handoff_resume(
            &state,
            &spec(&uuid, "DEMO-1", &target, &repo),
            stray.id(),
            "11111111-2222-4333-8444-555555555555",
            &previous,
        )
        .is_err()
    );
    kill(stray);
    // The first process is alive: no resume spec, no claim, no second writer.
    assert!(ted::workspace::resume_spec(&state, "DEMO-1", &target).is_err());
    assert_eq!(
        claim_current_handoff(&store, "DEMO-1", &target).unwrap(),
        LaunchClaim::AlreadyLaunched
    );
    kill(first);
    // TED's terminal records a normal exit in the evidence (`ended_at`) before the next start.
    assert!(agent_live::mark_ended(&state, &first_registration).unwrap());
    // Exact exit verified: the native resume is `--resume UUID` and takes a fresh claim.
    let spec_now = ted::workspace::resume_spec(&state, "DEMO-1", &target).unwrap();
    assert!(!spec_now.new_session);
    assert_eq!(spec_now.args, vec!["--resume".to_string(), uuid.clone()]);
    let (second, _) = start(false);
    // The new process replaced the proof: alive again, rollback refused, no third claim.
    assert!(ted::workspace::resume_spec(&state, "DEMO-1", &target).is_err());
    assert!(rollback(&store, &state, 1, true).is_err());
    assert_eq!(
        claim_current_handoff(&store, "DEMO-1", &target).unwrap(),
        LaunchClaim::AlreadyLaunched
    );
    kill(second);
    rollback(&store, &state, 1, true).unwrap();
}

#[test]
fn failed_resume_releases_only_after_the_exact_child_exited() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let preview = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let (work, target) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            preview["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let uuid = work.sessions[1].external_id.clone();
    let LaunchClaim::Claimed(token) = claim_current_handoff(&store, "DEMO-1", &target).unwrap()
    else {
        panic!("claim expected");
    };
    let first = sleeper();
    let registration = agent_live::register_handoff(
        &state,
        &spec(&uuid, "DEMO-1", &target, &repo),
        first.id(),
        &token,
    )
    .unwrap();
    store
        .handoff_complete_launch("DEMO-1", &target, &uuid, &token, &registration)
        .unwrap();
    kill(first);
    assert!(agent_live::mark_ended(&state, &registration).unwrap());
    // Resume claim, then the spawned child "fails": it is still running at first.
    let LaunchClaim::Claimed(token2) = claim_current_handoff(&store, "DEMO-1", &target).unwrap()
    else {
        panic!("resume claim expected");
    };
    let child = sleeper();
    let pid = child.id();
    let process_token = match agent_live::probe(pid) {
        agent_live::Probe::Present(t) => t,
        other => panic!("child must be present: {other:?}"),
    };
    assert!(
        store
            .handoff_release_resume_after_exit(
                "DEMO-1",
                &target,
                &uuid,
                &token2,
                pid,
                process_token
            )
            .is_err(),
        "a running child never releases the claim"
    );
    // A foreign token never releases either.
    assert!(
        store
            .handoff_release_resume_after_exit(
                "DEMO-1",
                &target,
                &uuid,
                "not-the-token",
                pid,
                process_token
            )
            .is_err()
    );
    assert_eq!(
        claim_current_handoff(&store, "DEMO-1", &target).unwrap(),
        LaunchClaim::AlreadyLaunched
    );
    kill(child);
    store
        .handoff_release_resume_after_exit("DEMO-1", &target, &uuid, &token2, pid, process_token)
        .unwrap();
    // Back to live with the earlier proof: resume is possible again, exactly once.
    let spec_now = ted::workspace::resume_spec(&state, "DEMO-1", &target).unwrap();
    assert_eq!(spec_now.args, vec!["--resume".to_string(), uuid.clone()]);
    // A first launch (no earlier proof) is never released this way.
    assert!(
        store
            .handoff_release_resume_after_exit(
                "DEMO-1",
                &target,
                &uuid,
                &token2,
                pid,
                process_token
            )
            .is_err()
    );
}

#[test]
fn one_session_can_belong_to_two_stories_unless_a_handoff_is_involved() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    let shared = "bbbbbbbb-0000-4000-8000-000000000001";
    let store = ted::work::Store::new(&state);
    // Ordinary attach of one Claude session to two stories keeps working (as on main), and
    // so does resuming either row.
    save(&state, "DEMO-5", vec![]);
    save(&state, "DEMO-6", vec![]);
    store
        .attach_claude("DEMO-5", shared, &repo, None, None, None)
        .unwrap();
    store
        .attach_claude("DEMO-6", shared, &repo, None, None, None)
        .unwrap();
    let rows5 = store.load("DEMO-5").unwrap().sessions;
    ted::workspace::resume_spec(&state, "DEMO-5", &rows5[0].id).unwrap();
    let rows6 = store.load("DEMO-6").unwrap().sessions;
    ted::workspace::resume_spec(&state, "DEMO-6", &rows6[0].id).unwrap();

    // A handoff target's UUID recorded by another story afterwards: the target is refused
    // (claim and resume), the ordinary record elsewhere is untouched.
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    save(&state, "DEMO-2", vec![]);
    let preview = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let (work, target) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            preview["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let uuid = work.sessions[1].external_id.clone();
    // Direction 1: a handoff owns the UUID, so no other story can attach it.
    assert!(
        store
            .attach_claude("DEMO-2", &uuid, &repo, None, None, None)
            .is_err()
    );
    // Direction 2: an ordinary record elsewhere already holds the handoff target's UUID
    // (written by an older TED or by hand): the handoff cannot claim or resume.
    save(
        &state,
        "DEMO-2",
        vec![session("x1", "Claude", &uuid, &repo)],
    );
    assert!(claim_current_handoff(&store, "DEMO-1", &target).is_err());
    assert!(ted::workspace::resume_spec(&state, "DEMO-1", &target).is_err());
    // A UUID owned by a handoff cannot be resumed under another story either.
    assert!(ted::workspace::resume_spec(&state, "DEMO-2", "x1").is_err());
    // Remove the conflict: the handoff claims again.
    save(&state, "DEMO-2", vec![]);
    assert!(matches!(
        claim_current_handoff(&store, "DEMO-1", &target).unwrap(),
        LaunchClaim::Claimed(_)
    ));
}

// Independent review of 8c037fc, synthetic only.
#[test]
fn review_resume_refuses_another_verified_ordinary_owner_on_same_checkout() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let (work, id) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let uuid = work.sessions[1].external_id.clone();
    let LaunchClaim::Claimed(token) = claim_current_handoff(&store, "DEMO-1", &id).unwrap() else {
        panic!("first claim")
    };
    let mut fixture = Fixture {
        children: vec![sleeper()],
    };
    let registration = agent_live::register_handoff(
        &state,
        &spec(&uuid, "DEMO-1", &id, &repo),
        fixture.children[0].id(),
        &token,
    )
    .unwrap();
    store
        .handoff_complete_launch("DEMO-1", &id, &uuid, &token, &registration)
        .unwrap();
    kill(fixture.children.pop().unwrap());
    agent_live::mark_ended(&state, &registration).unwrap();
    // An ordinary, independently managed Claude session later starts in the same checkout.
    save(
        &state,
        "DEMO-2",
        vec![session("s1", "Claude", U_OTHER, &repo)],
    );
    fixture.children.push(sleeper());
    agent_live::register(
        &state,
        &spec(U_OTHER, "DEMO-2", "s1", &repo),
        fixture.children[0].id(),
    )
    .unwrap();
    let ordinary = store.load("DEMO-2").unwrap();
    assert_eq!(
        ted::agent_inventory::session_liveness(&state, "DEMO-2", &ordinary.sessions[0]).state,
        agent_live::LiveState::Live
    );
    let current = store.load("DEMO-1").unwrap();
    let row = current.sessions.iter().find(|s| s.id == id).unwrap();
    let ownership = ted::agent_inventory::source_ownership(&state, "DEMO-1", row);
    assert_eq!(ownership.handoff_basis, "contested");
    let before = std::fs::read(state.join("work/DEMO-1/work.json")).unwrap();
    assert!(
        ted::workspace::resume_spec(&state, "DEMO-1", &id).is_err(),
        "resume spec must not advertise contended checkout"
    );
    let resume = claim_current_handoff(&store, "DEMO-1", &id);
    assert!(
        resume.is_err(),
        "resume claimed a checkout with another verified live owner: {resume:?}"
    );
    assert_eq!(
        std::fs::read(state.join("work/DEMO-1/work.json")).unwrap(),
        before
    );
    // Once the exact ordinary owner exits, the handoff may resume.
    kill(fixture.children.pop().unwrap());
    let spec_now = ted::workspace::resume_spec(&state, "DEMO-1", &id).unwrap();
    assert!(!spec_now.new_session);
    assert!(matches!(
        claim_current_handoff(&store, "DEMO-1", &id).unwrap(),
        LaunchClaim::Claimed(_)
    ));
}

#[test]
fn review_resume_refuses_stale_owner_generation_before_spawn() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    let other = tree(temp.path(), "other");
    git_init(&repo);
    git_init(&other);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![
            session("s1", "GitHub Copilot", U_LIVE, &repo),
            session("s2", "GitHub Copilot", U_OTHER, &other),
        ],
    );
    let store = ted::work::Store::new(&state);
    let p = store
        .handoff_preview("DEMO-1", "s1", Some("first"))
        .unwrap();
    let (w, id) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "first",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let uuid = w
        .sessions
        .iter()
        .find(|s| s.id == id)
        .unwrap()
        .external_id
        .clone();
    let LaunchClaim::Claimed(token) = claim_current_handoff(&store, "DEMO-1", &id).unwrap() else {
        panic!("first claim")
    };
    let mut fixture = Fixture {
        children: vec![sleeper()],
    };
    let registration = agent_live::register_handoff(
        &state,
        &spec(&uuid, "DEMO-1", &id, &repo),
        fixture.children[0].id(),
        &token,
    )
    .unwrap();
    store
        .handoff_complete_launch("DEMO-1", &id, &uuid, &token, &registration)
        .unwrap();
    kill(fixture.children.pop().unwrap());
    agent_live::mark_ended(&state, &registration).unwrap();
    let p2 = store
        .handoff_preview("DEMO-1", "s2", Some("second"))
        .unwrap();
    store
        .handoff_create(
            "DEMO-1",
            "s2",
            "second",
            true,
            p2["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let before = std::fs::read(state.join("work/DEMO-1/work.json")).unwrap();
    assert!(ted::workspace::resume_spec(&state, "DEMO-1", &id).is_err());
    let result = claim_current_handoff(&store, "DEMO-1", &id);
    assert!(
        matches!(result,Err(ref e) if e.to_string().contains("generation changed")),
        "{result:?}"
    );
    assert_eq!(
        std::fs::read(state.join("work/DEMO-1/work.json")).unwrap(),
        before
    );
}

#[test]
fn ordinary_launch_refuses_checkout_reserved_by_pending_or_starting_handoff() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let nested = repo.join("nested");
    std::fs::create_dir(&nested).unwrap();
    let other = tree(temp.path(), "other");
    git_init(&other);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![
            session("s1", "GitHub Copilot", U_LIVE, &repo),
            session("s2", "Claude", U_OTHER, &nested),
        ],
    );
    save(
        &state,
        "DEMO-2",
        vec![session("s1", "GitHub Copilot", U_EXITED, &nested)],
    );
    save(
        &state,
        "DEMO-3",
        vec![session(
            "s1",
            "Claude",
            "11111111-1111-4111-8111-111111112222",
            &other,
        )],
    );
    let store = ted::work::Store::new(&state);
    assert_eq!(
        claim_current_handoff(&store, "DEMO-2", "s1").unwrap(),
        LaunchClaim::NotHandoff
    );
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let (_, target) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let refuse = || {
        for (key, id) in [("DEMO-1", "s2"), ("DEMO-2", "s1")] {
            let before = std::fs::read(state.join("work").join(key).join("work.json")).unwrap();
            assert!(
                store.verify_ordinary_launch(key, id).is_err(),
                "external ordinary launch allowed"
            );
            assert!(
                claim_current_handoff(&store, key, id).is_err(),
                "native ordinary launch allowed"
            );
            assert_eq!(
                std::fs::read(state.join("work").join(key).join("work.json")).unwrap(),
                before
            );
        }
        assert!(store.verify_ordinary_launch("DEMO-3", "s1").is_ok());
        assert_eq!(
            claim_current_handoff(&store, "DEMO-3", "s1").unwrap(),
            LaunchClaim::NotHandoff
        );
    };
    refuse();
    let LaunchClaim::Claimed(token) = claim_current_handoff(&store, "DEMO-1", &target).unwrap()
    else {
        panic!("claim")
    };
    refuse();
    let uuid = store
        .load("DEMO-1")
        .unwrap()
        .sessions
        .into_iter()
        .find(|s| s.id == target)
        .unwrap()
        .external_id;
    let mut fixture = Fixture {
        children: vec![sleeper()],
    };
    let reg = agent_live::register_handoff(
        &state,
        &spec(&uuid, "DEMO-1", &target, &repo),
        fixture.children[0].id(),
        &token,
    )
    .unwrap();
    store
        .handoff_complete_launch("DEMO-1", &target, &uuid, &token, &reg)
        .unwrap();
    refuse();
    kill(fixture.children.pop().unwrap());
    agent_live::mark_ended(&state, &reg).unwrap();
    assert!(store.verify_ordinary_launch("DEMO-2", "s1").is_ok());
    assert_eq!(
        claim_current_handoff(&store, "DEMO-2", "s1").unwrap(),
        LaunchClaim::NotHandoff
    );
}

#[test]
fn ordinary_guard_holds_same_checkout_lock_until_native_evidence_exists() {
    use sha2::{Digest, Sha256};
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let mut ordinary = session("s1", "Claude", U_OTHER, &repo);
    ordinary.as_object_mut().unwrap().remove("analysis_session");
    save(&state, "DEMO-2", vec![ordinary]);
    let store = ted::work::Store::new(&state);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let selected = ted::workspace::resume_spec(&state, "DEMO-2", "s1").unwrap();
    let before = std::fs::read(state.join("work/DEMO-2/work.json")).unwrap();
    assert!(
        store
            .guard_ordinary_launch(
                "DEMO-2",
                "s1",
                Some((U_EXITED, selected.program, selected.cwd.as_deref().unwrap()))
            )
            .is_err()
    );
    assert_eq!(
        std::fs::read(state.join("work/DEMO-2/work.json")).unwrap(),
        before
    );
    let guard = store
        .guard_ordinary_launch(
            "DEMO-2",
            "s1",
            Some((
                &selected.session_id,
                selected.program,
                selected.cwd.as_deref().unwrap(),
            )),
        )
        .unwrap()
        .expect("verified Git checkout guard");
    // The very same kernel lock that handoff_create/claim take is held.
    let top = ted::handoff_snapshot::canonical_toplevel(&repo).unwrap();
    let digest = Sha256::digest(top.to_string_lossy().to_lowercase().as_bytes());
    let name: String = digest.iter().take(12).map(|b| format!("{b:02x}")).collect();
    let lock_path = state.join("handoff-locks").join(format!("{name}.lock"));
    assert!(
        ted::file_lock::FileLock::try_acquire(&lock_path)
            .unwrap()
            .is_none()
    );
    let mut fixture = Fixture {
        children: vec![sleeper()],
    };
    let reg = agent_live::register(
        &state,
        &spec(U_OTHER, "DEMO-2", "s1", &repo),
        fixture.children[0].id(),
    )
    .unwrap();
    drop(guard);
    assert!(
        ted::file_lock::FileLock::try_acquire(&lock_path)
            .unwrap()
            .is_some()
    );
    let before = std::fs::read(state.join("work/DEMO-1/work.json")).unwrap();
    // A handoff created from the earlier preview cannot proceed now: the
    // synchronous ordinary launch has registered actual live evidence.
    assert!(
        store
            .handoff_create(
                "DEMO-1",
                "s1",
                "text",
                true,
                p["approval"]["token"].as_str().unwrap()
            )
            .is_err()
    );
    assert_eq!(
        std::fs::read(state.join("work/DEMO-1/work.json")).unwrap(),
        before
    );
    kill(fixture.children.pop().unwrap());
    agent_live::mark_ended(&state, &reg).unwrap();
    let fresh = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    assert!(
        store
            .handoff_create(
                "DEMO-1",
                "s1",
                "text",
                true,
                fresh["approval"]["token"].as_str().unwrap()
            )
            .is_ok()
    );
}

// Compare all direct recovery artifacts, not just work.json: a refusal must
// not leave an archive behind, advance a fence or overwrite a backup.
fn handoff_files(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.file_type().unwrap().is_file())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn handoff_rollback_rejects_stale_epoch_plan_without_writes() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let preview = store
        .handoff_preview("DEMO-1", "s1", Some("synthetic text"))
        .unwrap();
    store
        .handoff_create(
            "DEMO-1",
            "s1",
            "synthetic text",
            true,
            preview["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let plan = store.handoff_rollback_plan("DEMO-1").unwrap();
    let epoch = state.join("work/DEMO-1/handoff-epoch");
    // A crash after advancing the fence but before restoring work.json can
    // leave exactly these same work/backup bytes under a newer epoch.
    std::fs::write(&epoch, "1").unwrap();
    let dir = epoch.parent().unwrap();
    let before = handoff_files(dir);
    assert!(
        store
            .handoff_rollback("DEMO-1", 1, plan["digest"].as_str().unwrap(), true)
            .is_err(),
        "rollback from a previous epoch must never succeed"
    );
    assert_eq!(handoff_files(dir), before);
}

#[test]
fn handoff_rollback_corrupt_epoch_refuses_before_archive() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let preview = store
        .handoff_preview("DEMO-1", "s1", Some("synthetic text"))
        .unwrap();
    store
        .handoff_create(
            "DEMO-1",
            "s1",
            "synthetic text",
            true,
            preview["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let plan = store.handoff_rollback_plan("DEMO-1").unwrap();
    let epoch = state.join("work/DEMO-1/handoff-epoch");
    std::fs::write(&epoch, "garbage").unwrap();
    let dir = epoch.parent().unwrap();
    let before = handoff_files(dir);
    assert!(
        store
            .handoff_rollback("DEMO-1", 1, plan["digest"].as_str().unwrap(), true)
            .is_err()
    );
    assert_eq!(
        handoff_files(dir),
        before,
        "refusal must not create post-handoff archive or other file"
    );
}

#[test]
fn handoff_create_refuses_stale_crash_backup_without_overwriting() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let dir = state.join("work/DEMO-1");
    let path = dir.join("work.json");
    std::fs::copy(&path, dir.join("work.pre-handoff.json")).unwrap();
    // Crash left a recovery point but no handoff. A new source checkpoint
    // is now the current work. Reusing old recovery bytes would lose it.
    let mut w: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    w["sessions"][0]["checkpoint"] = json!("new synthetic checkpoint");
    std::fs::write(&path, w.to_string()).unwrap();
    let p = store
        .handoff_preview("DEMO-1", "s1", Some("synthetic text"))
        .unwrap();
    // Existing issue lock can be created by the refusal; it conveys no
    // durable work/owner authority. Pre-create it for a byte-only assertion.
    drop(ted::file_lock::FileLock::acquire(&dir.join(".work.lock")).unwrap());
    let before = handoff_files(&dir);
    assert!(
        store
            .handoff_create(
                "DEMO-1",
                "s1",
                "synthetic text",
                true,
                p["approval"]["token"].as_str().unwrap()
            )
            .is_err(),
        "old recovery point no longer matches current record"
    );
    assert_eq!(handoff_files(&dir), before);
}

#[test]
fn handoff_rollback_epoch_exhaustion_blocks_archive_and_recovery_point() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let dir = state.join("work/DEMO-1");
    let epoch = u64::from(u32::MAX);
    std::fs::write(dir.join("handoff-epoch"), epoch.to_string()).unwrap();
    let before = handoff_files(&dir);
    let digest = ted::work::rollback_digest(
        &before["work.json"],
        &before["work.pre-handoff.json"],
        epoch,
    );
    assert!(
        store.handoff_rollback_plan("DEMO-1").is_err(),
        "no unusable rollback plan at fence limit"
    );
    assert!(store.handoff_rollback("DEMO-1", 1, &digest, true).is_err());
    assert_eq!(
        handoff_files(&dir),
        before,
        "exhausted epoch is a deterministic refusal before copying anything"
    );
}

#[test]
fn handoff_generation_exhaustion_never_writes_unusable_target() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let dir = state.join("work/DEMO-1");
    let path = dir.join("work.json");
    let mut w: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    // A fixture simulating a corrupted or exhausted monotonic generation.
    w["owner_generation"] = json!(u32::MAX);
    std::fs::write(&path, w.to_string()).unwrap();
    let store = ted::work::Store::new(&state);
    drop(ted::file_lock::FileLock::acquire(&dir.join(".work.lock")).unwrap());
    let before = handoff_files(&dir);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    assert!(
        store
            .handoff_create(
                "DEMO-1",
                "s1",
                "text",
                true,
                p["approval"]["token"].as_str().unwrap()
            )
            .is_err()
    );
    assert_eq!(handoff_files(&dir), before);
}

#[test]
fn handoff_claim_and_rollback_race_admits_at_most_one_and_preserves_fences() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let dir = state.join("work/DEMO-1");
    let original = std::fs::read(dir.join("work.json")).unwrap();
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let (w, target) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let identity = w.sessions[1]
        .handoff
        .as_ref()
        .unwrap()
        .approved_target_identity
        .clone();
    let uuid = w.sessions[1].external_id.clone();
    let plan = store.handoff_rollback_plan("DEMO-1").unwrap();
    let digest = plan["digest"].as_str().unwrap().to_string();
    let gate = std::sync::Barrier::new(2);
    let (claimed, restored) = std::thread::scope(|scope| {
        let claim = scope.spawn(|| {
            gate.wait();
            store.handoff_claim_launch("DEMO-1", &target, Some(&identity))
        });
        let rollback = scope.spawn(|| {
            gate.wait();
            store.handoff_rollback("DEMO-1", 1, &digest, true)
        });
        (claim.join().unwrap(), rollback.join().unwrap())
    });
    let has_claim = matches!(claimed, Ok(LaunchClaim::Claimed(_)));
    assert_ne!(
        has_claim,
        restored.is_ok(),
        "exactly one managed checkout operation may win"
    );
    let after = store.load("DEMO-1").unwrap();
    if let Ok(LaunchClaim::Claimed(token)) = claimed {
        assert_eq!(after.owner_generation, 1);
        assert_eq!(
            after.sessions[1].handoff.as_ref().unwrap().state(),
            ted::work::LaunchState::Starting
        );
        assert!(!dir.join("handoff-epoch").exists());
        assert!(
            !handoff_files(&dir)
                .keys()
                .any(|s| s.starts_with("work.post-handoff-"))
        );
        // Caller holding the exact claim releases before any process exists;
        // no provider was spawned or registered in this fixture.
        store
            .handoff_release_claim("DEMO-1", &target, &uuid, &token)
            .unwrap();
        let p = store.handoff_rollback_plan("DEMO-1").unwrap();
        store
            .handoff_rollback("DEMO-1", 1, p["digest"].as_str().unwrap(), true)
            .unwrap();
    } else {
        assert_eq!(after.owner_generation, 0);
    }
    assert_eq!(std::fs::read(dir.join("work.json")).unwrap(), original);
    assert_eq!(
        std::fs::read_to_string(dir.join("handoff-epoch")).unwrap(),
        "1"
    );
    let before = handoff_files(&dir);
    assert!(
        store
            .handoff_claim_launch("DEMO-1", &target, Some(&identity))
            .is_err()
    );
    assert_eq!(
        handoff_files(&dir),
        before,
        "stale native selection cannot write in restored generation"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handoff_recovery_read_only_parity_redacts_and_denies_stale_generation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = tree(root, "repo");
    git_init(&repo);
    let state = root.join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let p = store
        .handoff_preview("DEMO-1", "s1", Some("synthetic private handoff text"))
        .unwrap();
    let (w, id) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "synthetic private handoff text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let uuid = &w.sessions[1].external_id;
    let dir = state.join("work/DEMO-1");
    let before = handoff_files(&dir);
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (cfg, raw) = config(root, port);
    let cli = || {
        handoff_cli(
            &cfg,
            "recovery",
            &["--issue", "DEMO-1", "--expected-generation", "1"],
        )
        .unwrap()
    };
    let args = json!({"key":"DEMO-1","expected_generation":1});
    let initial = cli();
    assert_eq!(initial["owner_generation"], 1);
    assert_eq!(initial["epoch"], 0);
    assert_eq!(initial["backup_status"], "baseline_present");
    assert_eq!(initial["targets"][0]["record_id"], id);
    assert_eq!(
        initial["targets"][0]["pending_snapshot_observation"],
        "observed"
    );
    assert_eq!(
        initial["rollback_observation"],
        "requires_locked_admission_and_human_review"
    );
    assert_eq!(initial["write_authorized"], false);
    assert_eq!(initial["launch_authorized"], false);
    assert_eq!(
        mcp_tool(&cfg, "ted_workspace_handoff_recovery", args.clone()).unwrap(),
        initial
    );
    let raw_json = initial.to_string();
    for secret in [
        uuid.as_str(),
        U_LIVE,
        "synthetic private handoff text",
        repo.to_str().unwrap(),
        p["approval"]["token"].as_str().unwrap(),
    ] {
        assert!(
            !raw_json.contains(secret),
            "read-only projection leaked a private field"
        );
    }
    assert!(initial.get("digest").is_none());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&raw).unwrap(),
            config_path: cfg.clone(),
            radar_cwd: root.into(),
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
    let request = json!({"action":"handoff_recovery","key":"DEMO-1","expected_generation":1});
    assert_ne!(post(port, "bad", "/api/workspace", &request).await.0, 200);
    assert_eq!(
        post(port, token, "/api/workspace", &request).await,
        (200, initial)
    );
    assert!(
        handoff_cli(
            &cfg,
            "recovery",
            &["--issue", "DEMO-1", "--expected-generation", "0"]
        )
        .is_err()
    );
    assert!(
        mcp_tool(
            &cfg,
            "ted_workspace_handoff_recovery",
            json!({"key":"DEMO-1","expected_generation":0})
        )
        .is_err()
    );
    assert_ne!(
        post(
            port,
            token,
            "/api/workspace",
            &json!({"action":"handoff_recovery","key":"DEMO-1","expected_generation":0})
        )
        .await
        .0,
        200
    );
    assert_ne!(
        post(
            port,
            token,
            "/api/workspace",
            &json!({"action":"handoff_recovery","key":"DEMO-1","confirmed":true})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        handoff_files(&dir),
        before,
        "read-only surfaces or refusal changed recovery artifacts"
    );
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    // A corrupted enum in a local record must not echo the original string
    // through anyhow's error chain (MCP serializes that chain).
    let path = dir.join("work.json");
    let mut corrupt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    corrupt["sessions"][1]["handoff"]["launch_state"] = json!("SECRET-INVALID-LAUNCH-STATE");
    std::fs::write(&path, serde_json::to_vec(&corrupt).unwrap()).unwrap();
    let err = ted::handoff_recovery::inspect(&state, "DEMO-1", None).unwrap_err();
    assert!(!format!("{err:#}").contains("SECRET-INVALID-LAUNCH-STATE"));
}

#[test]
fn handoff_recovery_does_not_follow_linked_state_files() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let dir = state.join("work/DEMO-1");
    let outside = temp.path().join("outside.json");
    std::fs::hard_link(dir.join("work.json"), &outside).unwrap();
    let before = std::fs::read(&outside).unwrap();
    assert!(
        ted::handoff_recovery::inspect(&state, "DEMO-1", None).is_err(),
        "hardlinked work state denied"
    );
    assert_eq!(std::fs::read(&outside).unwrap(), before);
    std::fs::remove_file(&outside).unwrap();
    #[cfg(unix)]
    {
        let link = dir.join("work.pre-handoff.json");
        std::fs::write(&outside, b"not a recovery point").unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(ted::handoff_recovery::inspect(&state, "DEMO-1", None).is_err());
        assert_eq!(std::fs::read(&outside).unwrap(), b"not a recovery point");
        std::fs::remove_file(&link).unwrap();
        let alias = temp.path().join("linked-state");
        std::os::unix::fs::symlink(&state, &alias).unwrap();
        assert!(ted::handoff_recovery::inspect(&alias, "DEMO-1", None).is_err());
    }
}

#[test]
fn rollback_refuses_to_orphan_post_handoff_ordinary_writer_without_writes() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    let other = tree(temp.path(), "other");
    git_init(&repo);
    git_init(&other);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let (w, id) = store
        .start_session_with_launch(
            "DEMO-1",
            "Claude",
            U_OTHER,
            "",
            "",
            "",
            Some(other.clone()),
            None,
        )
        .unwrap();
    let mut fixture = Fixture { children: vec![] };
    start(
        &mut fixture.children,
        &state,
        U_OTHER,
        "DEMO-1",
        &id,
        &other,
    );
    let ordinary = w.sessions.iter().find(|s| s.id == id).unwrap();
    assert_eq!(
        ted::agent_inventory::source_ownership(&state, "DEMO-1", ordinary).handoff_basis,
        "live_owner"
    );
    let plan = store.handoff_rollback_plan("DEMO-1").unwrap();
    assert_eq!(plan["ordinary_session_scope_matches"], false);
    let observation = ted::handoff_recovery::inspect(&state, "DEMO-1", Some(1)).unwrap();
    assert_eq!(
        observation["ordinary_session_scope"],
        "blocked_changed_or_multiple_sessions"
    );
    assert_eq!(
        observation["rollback_observation"],
        "blocked_by_observed_evidence"
    );
    let dir = state.join("work/DEMO-1");
    let before = handoff_files(&dir);
    let evidence = std::fs::read(evidence_path(&state, U_OTHER)).unwrap();
    assert!(
        store
            .handoff_rollback("DEMO-1", 1, plan["digest"].as_str().unwrap(), true)
            .is_err(),
        "rollback orphaned an unrelated verified running session"
    );
    assert_eq!(handoff_files(&dir), before);
    assert_eq!(
        std::fs::read(evidence_path(&state, U_OTHER)).unwrap(),
        evidence
    );
    assert!(fixture.children[0].try_wait().unwrap().is_none());
}

#[test]
fn rollback_refuses_changed_source_generation_and_live_source_without_writes() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let dir = state.join("work/DEMO-1");
    let path = dir.join("work.json");
    let valid = std::fs::read(&path).unwrap();
    let refuse = || {
        let plan = store.handoff_rollback_plan("DEMO-1").unwrap();
        let before = handoff_files(&dir);
        assert!(
            store
                .handoff_rollback("DEMO-1", 1, plan["digest"].as_str().unwrap(), true)
                .is_err()
        );
        assert_eq!(handoff_files(&dir), before);
    };
    let mut row: Value = serde_json::from_slice(&valid).unwrap();
    row["sessions"][1]["handoff"]["approved_generation"] = json!(0);
    std::fs::write(&path, row.to_string()).unwrap();
    refuse();
    row = serde_json::from_slice(&valid).unwrap();
    row["sessions"][0]["checkpoint"] = json!("new ordinary source checkpoint");
    std::fs::write(&path, row.to_string()).unwrap();
    refuse();
    std::fs::write(&path, &valid).unwrap();
    let mut fixture = Fixture {
        children: vec![sleeper()],
    };
    let mut source_spec = spec(U_LIVE, "DEMO-1", "s1", &repo);
    source_spec.provider = "copilot".into();
    agent_live::register(&state, &source_spec, fixture.children[0].id()).unwrap();
    let w = store.load("DEMO-1").unwrap();
    assert_eq!(
        ted::agent_inventory::source_ownership(&state, "DEMO-1", &w.sessions[0]).handoff_basis,
        "live_owner"
    );
    refuse();
    let observation = ted::handoff_recovery::inspect(&state, "DEMO-1", Some(1)).unwrap();
    assert_eq!(observation["source_ownership_observation"], "live_owner");
    assert_eq!(
        observation["rollback_observation"],
        "blocked_by_observed_evidence"
    );
    assert!(fixture.children[0].try_wait().unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn rollback_never_writes_through_predictable_old_temp_links() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let dir = state.join("work/DEMO-1");
    let original = std::fs::read(dir.join("work.json")).unwrap();
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let outside_epoch = temp.path().join("epoch-sentinel");
    let outside_work = temp.path().join("work-sentinel");
    std::fs::write(&outside_epoch, "epoch sentinel").unwrap();
    std::fs::write(&outside_work, "work sentinel").unwrap();
    std::os::unix::fs::symlink(&outside_epoch, dir.join("handoff-epoch.tmp")).unwrap();
    std::fs::hard_link(&outside_work, dir.join("work.tmp")).unwrap();
    let p = store.handoff_rollback_plan("DEMO-1").unwrap();
    store
        .handoff_rollback("DEMO-1", 1, p["digest"].as_str().unwrap(), true)
        .unwrap();
    assert_eq!(std::fs::read(&outside_epoch).unwrap(), b"epoch sentinel");
    assert_eq!(std::fs::read(&outside_work).unwrap(), b"work sentinel");
    assert!(
        std::fs::symlink_metadata(dir.join("handoff-epoch.tmp"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read(dir.join("work.tmp")).unwrap(),
        b"work sentinel"
    );
    assert_eq!(std::fs::read(dir.join("work.json")).unwrap(), original);
    assert_eq!(std::fs::read(dir.join("handoff-epoch")).unwrap(), b"1");
}

#[test]
fn rollback_archive_collision_and_linked_timeline_never_write_outside_state() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let dir = state.join("work/DEMO-1");
    let original = std::fs::read(dir.join("work.json")).unwrap();
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let p = store.handoff_rollback_plan("DEMO-1").unwrap();
    let digest = p["digest"].as_str().unwrap();
    let archive = dir.join(format!("work.post-handoff-1-{}.json", &digest[..12]));
    let outside = temp.path().join("archive-sentinel");
    std::fs::write(&outside, "untouched").unwrap();
    std::fs::hard_link(&outside, &archive).unwrap();
    let before = handoff_files(&dir);
    assert!(store.handoff_rollback("DEMO-1", 1, digest, true).is_err());
    assert_eq!(handoff_files(&dir), before);
    assert_eq!(std::fs::read(&outside).unwrap(), b"untouched");
    std::fs::remove_file(&archive).unwrap();
    std::fs::hard_link(&outside, dir.join("work.tmp")).unwrap();
    std::fs::remove_file(dir.join("events.jsonl")).unwrap();
    std::fs::hard_link(&outside, dir.join("events.jsonl")).unwrap();
    store.handoff_rollback("DEMO-1", 1, digest, true).unwrap();
    assert_eq!(std::fs::read(&outside).unwrap(), b"untouched");
    assert_eq!(std::fs::read(dir.join("work.tmp")).unwrap(), b"untouched");
    assert_eq!(
        std::fs::read(dir.join("events.jsonl")).unwrap(),
        b"untouched"
    );
    assert_eq!(std::fs::read(dir.join("work.json")).unwrap(), original);
    assert_eq!(std::fs::read(dir.join("handoff-epoch")).unwrap(), b"1");
    assert!(!dir.join("work.pre-handoff.json").exists());
    assert!(archive.is_file());
    assert!(!std::fs::read_dir(&dir).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".ted-state-")
    }));
}

#[test]
fn unresolved_git_checkout_cannot_bypass_durable_handoff_reservation() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    let outside = tree(temp.path(), "outside");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    let mut ordinary = session("s1", "Claude", U_OTHER, &repo);
    ordinary.as_object_mut().unwrap().remove("analysis_session");
    save(&state, "DEMO-2", vec![ordinary]);
    let store = ted::work::Store::new(&state);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let selected = ted::workspace::resume_spec(&state, "DEMO-2", "s1").unwrap();
    assert!(store.verify_ordinary_launch("DEMO-2", "s1").is_err());
    let before1 = handoff_files(&state.join("work/DEMO-1"));
    let before2 = handoff_files(&state.join("work/DEMO-2"));
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["config", "core.worktree"])
            .arg(&outside)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        ted::handoff_snapshot::canonical_toplevel(&repo).is_none(),
        "Git identity must be unresolved"
    );
    assert!(
        store
            .guard_ordinary_launch(
                "DEMO-2",
                "s1",
                Some((&selected.session_id, selected.program, &repo))
            )
            .is_err(),
        "ordinary launch admission failed open for an unresolved Git checkout with an existing durable reservation"
    );
    assert_eq!(before1, handoff_files(&state.join("work/DEMO-1")));
    assert_eq!(before2, handoff_files(&state.join("work/DEMO-2")));
}

#[test]
fn ordinary_non_git_admission_requires_disjoint_verified_reservations() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    let outside = tree(temp.path(), "outside");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![session("s1", "GitHub Copilot", U_LIVE, &repo)],
    );
    save(
        &state,
        "DEMO-2",
        vec![session("s1", "GitHub Copilot", U_OTHER, &outside)],
    );
    save(
        &state,
        "DEMO-3",
        vec![session("s1", "GitHub Copilot", U_EXITED, temp.path())],
    );
    save(
        &state,
        "DEMO-4",
        vec![session("s1", "GitHub Copilot", U_REUSED, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    assert!(
        store
            .guard_ordinary_launch("DEMO-2", "s1", None)
            .unwrap()
            .is_none(),
        "genuine disjoint non-Git path remains usable"
    );
    assert!(
        store.guard_ordinary_launch("DEMO-3", "s1", None).is_err(),
        "non-Git ancestor contains the reserved checkout"
    );
    // Removing the .git marker cannot transform a previously reserved
    // directory into an allowed ordinary non-Git launch.
    std::fs::rename(repo.join(".git"), repo.join(".git-away")).unwrap();
    assert!(ted::handoff_snapshot::canonical_toplevel(&repo).is_none());
    assert!(
        store.guard_ordinary_launch("DEMO-4", "s1", None).is_err(),
        "reservation survives unresolved Git metadata"
    );
    assert!(
        store.guard_ordinary_launch("DEMO-2", "s1", None).is_err(),
        "cannot prove disjointness from unresolved reservation"
    );
    std::fs::rename(repo.join(".git-away"), repo.join(".git")).unwrap();
    assert!(
        store
            .guard_ordinary_launch("DEMO-2", "s1", None)
            .unwrap()
            .is_none()
    );
}

fn external_session(id: &str, uuid: &str, cwd: &Path) -> Value {
    let mut row = session(id, "GitHub Copilot", uuid, cwd);
    row.as_object_mut().unwrap().remove("analysis_session");
    row
}

#[test]
fn external_ordinary_spawn_without_native_registration_blocks_future_handoff() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![external_session("s1", U_LIVE, &repo)],
    );
    save(
        &state,
        "DEMO-2",
        vec![external_session("s1", U_OTHER, &repo)],
    );
    let store = ted::work::Store::new(&state);
    // Simulate external Windows spawn's lifecycle: checkout admission during
    // dispatch, then no native registration and no process handle retained.
    let spec = ted::workspace::resume_spec(&state, "DEMO-2", "s1").unwrap();
    let selected = (
        &*spec.session_id,
        spec.program,
        spec.cwd.as_deref().unwrap(),
    );
    // Crash after marker persistence but before spawn: no positive process
    // evidence, nevertheless no future handoff authority.
    drop(
        store
            .begin_external_dispatch("DEMO-2", "s1", selected)
            .unwrap(),
    );
    let marker_dir = state.join("handoff-external-attempts");
    let attempts = handoff_files(&marker_dir);
    assert_eq!(attempts.len(), 1);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    assert!(
        store
            .handoff_create(
                "DEMO-1",
                "s1",
                "text",
                true,
                p["approval"]["token"].as_str().unwrap()
            )
            .is_err()
    );
    // Synchronous failure/ordinary repeated dispatch does not erase or
    // multiply the same exact marker.
    drop(
        store
            .begin_external_dispatch("DEMO-2", "s1", selected)
            .unwrap(),
    );
    assert_eq!(handoff_files(&marker_dir), attempts);
    let guard = store
        .begin_external_dispatch("DEMO-2", "s1", selected)
        .unwrap();
    let mut fixture = Fixture {
        children: vec![sleeper()],
    };
    drop(guard);
    assert!(fixture.children[0].try_wait().unwrap().is_none());
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let dir = state.join("work/DEMO-1");
    // Existing issue lock carries no durable writer evidence.
    drop(ted::file_lock::FileLock::acquire(&dir.join(".work.lock")).unwrap());
    let before = handoff_files(&dir);
    assert!(
        store
            .handoff_create(
                "DEMO-1",
                "s1",
                "text",
                true,
                p["approval"]["token"].as_str().unwrap()
            )
            .is_err(),
        "external ordinary process can still write, but another handoff was admitted"
    );
    assert_eq!(handoff_files(&dir), before);
    assert_eq!(handoff_files(&marker_dir), attempts);
    // Record ended does not prove an external wrapper/provider exit.
    store.end_session("DEMO-2", "s1", None).unwrap();
    assert_eq!(handoff_files(&marker_dir), attempts);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    assert!(
        store
            .handoff_create(
                "DEMO-1",
                "s1",
                "text",
                true,
                p["approval"]["token"].as_str().unwrap()
            )
            .is_err()
    );
    assert!(fixture.children[0].try_wait().unwrap().is_none());
}

#[test]
fn external_attempt_disjoint_checkout_allowed_and_corrupt_or_moved_scope_refuses() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    let other = tree(temp.path(), "other");
    let third = tree(temp.path(), "third");
    git_init(&repo);
    git_init(&other);
    git_init(&third);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![external_session("s1", U_LIVE, &repo)],
    );
    save(
        &state,
        "DEMO-2",
        vec![external_session("s1", U_OTHER, &other)],
    );
    save(
        &state,
        "DEMO-3",
        vec![external_session("s1", U_EXITED, &third)],
    );
    let store = ted::work::Store::new(&state);
    let spec = ted::workspace::resume_spec(&state, "DEMO-1", "s1").unwrap();
    drop(
        store
            .begin_external_dispatch(
                "DEMO-1",
                "s1",
                (&spec.session_id, spec.program, spec.cwd.as_deref().unwrap()),
            )
            .unwrap(),
    );
    let marker_dir = state.join("handoff-external-attempts");
    let marker = std::fs::read_dir(&marker_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let p = store.handoff_preview("DEMO-2", "s1", Some("text")).unwrap();
    store
        .handoff_create(
            "DEMO-2",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    // An unresolved marker must not look disjoint merely because its
    // original checkout changed or vanished.
    std::fs::rename(&repo, temp.path().join("moved")).unwrap();
    let p = store.handoff_preview("DEMO-3", "s1", Some("text")).unwrap();
    let dir = state.join("work/DEMO-3");
    drop(ted::file_lock::FileLock::acquire(&dir.join(".work.lock")).unwrap());
    let before = handoff_files(&dir);
    assert!(
        store
            .handoff_create(
                "DEMO-3",
                "s1",
                "text",
                true,
                p["approval"]["token"].as_str().unwrap()
            )
            .is_err()
    );
    assert_eq!(handoff_files(&dir), before);
    std::fs::rename(temp.path().join("moved"), &repo).unwrap();
    // Crash left partial/corrupt marker. Never discard it automatically.
    std::fs::write(&marker, b"{").unwrap();
    let marker_before = handoff_files(&marker_dir);
    assert!(
        store
            .handoff_create(
                "DEMO-3",
                "s1",
                "text",
                true,
                p["approval"]["token"].as_str().unwrap()
            )
            .is_err()
    );
    assert_eq!(handoff_files(&dir), before);
    assert_eq!(handoff_files(&marker_dir), marker_before);
}

#[test]
fn external_dispatch_and_handoff_admission_cannot_both_win() {
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![external_session("s1", U_LIVE, &repo)],
    );
    save(
        &state,
        "DEMO-2",
        vec![external_session("s1", U_OTHER, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let token = p["approval"]["token"].as_str().unwrap();
    let spec = ted::workspace::resume_spec(&state, "DEMO-2", "s1").unwrap();
    let gate = std::sync::Barrier::new(2);
    let (external, handoff) = std::thread::scope(|scope| {
        let ext = scope.spawn(|| {
            gate.wait();
            store
                .begin_external_dispatch(
                    "DEMO-2",
                    "s1",
                    (&spec.session_id, spec.program, spec.cwd.as_deref().unwrap()),
                )
                .map(drop)
        });
        let handoff = scope.spawn(|| {
            gate.wait();
            store.handoff_create("DEMO-1", "s1", "text", true, token)
        });
        (ext.join().unwrap(), handoff.join().unwrap())
    });
    assert_ne!(external.is_ok(), handoff.is_ok());
    if external.is_ok() {
        assert_eq!(
            handoff_files(&state.join("handoff-external-attempts")).len(),
            1
        );
        assert_eq!(store.load("DEMO-1").unwrap().owner_generation, 0);
    } else {
        assert!(!state.join("handoff-external-attempts").exists());
        assert_eq!(store.load("DEMO-1").unwrap().owner_generation, 1);
    }
}

#[test]
fn external_attempt_after_verified_target_exit_blocks_resume_and_rollback() {
    use ted::work::LaunchClaim;
    let temp = tempfile::tempdir().unwrap();
    let repo = tree(temp.path(), "repo");
    git_init(&repo);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![external_session("s1", U_LIVE, &repo)],
    );
    save(
        &state,
        "DEMO-2",
        vec![external_session("s1", U_OTHER, &repo)],
    );
    let store = ted::work::Store::new(&state);
    let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
    let (w, target) = store
        .handoff_create(
            "DEMO-1",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
    let uuid = w
        .sessions
        .iter()
        .find(|s| s.id == target)
        .unwrap()
        .external_id
        .clone();
    let LaunchClaim::Claimed(token) = claim_current_handoff(&store, "DEMO-1", &target).unwrap()
    else {
        panic!("claim")
    };
    let child = sleeper();
    let registration = agent_live::register_handoff(
        &state,
        &spec(&uuid, "DEMO-1", &target, &repo),
        child.id(),
        &token,
    )
    .unwrap();
    store
        .handoff_complete_launch("DEMO-1", &target, &uuid, &token, &registration)
        .unwrap();
    kill(child);
    let other = ted::workspace::resume_spec(&state, "DEMO-2", "s1").unwrap();
    drop(
        store
            .begin_external_dispatch(
                "DEMO-2",
                "s1",
                (
                    &other.session_id,
                    other.program,
                    other.cwd.as_deref().unwrap(),
                ),
            )
            .unwrap(),
    );
    let dir = state.join("work/DEMO-1");
    let before = handoff_files(&dir);
    assert!(claim_current_handoff(&store, "DEMO-1", &target).is_err());
    let plan = store.handoff_rollback_plan("DEMO-1").unwrap();
    assert!(
        store
            .handoff_rollback("DEMO-1", 1, plan["digest"].as_str().unwrap(), true)
            .is_err()
    );
    assert_eq!(handoff_files(&dir), before);
}

#[test]
fn external_non_git_ancestor_attempt_blocks_nested_handoff_but_not_disjoint() {
    let temp = tempfile::tempdir().unwrap();
    let parent = tree(temp.path(), "workspace");
    let nested = tree(&parent, "repo");
    let disjoint = tree(temp.path(), "other");
    git_init(&nested);
    git_init(&disjoint);
    let state = temp.path().join("state");
    save(
        &state,
        "DEMO-1",
        vec![external_session("s1", U_LIVE, &parent)],
    );
    save(
        &state,
        "DEMO-2",
        vec![external_session("s1", U_OTHER, &nested)],
    );
    save(
        &state,
        "DEMO-3",
        vec![external_session("s1", U_EXITED, &disjoint)],
    );
    let store = ted::work::Store::new(&state);
    let spec = ted::workspace::resume_spec(&state, "DEMO-1", "s1").unwrap();
    drop(
        store
            .begin_external_dispatch(
                "DEMO-1",
                "s1",
                (&spec.session_id, spec.program, spec.cwd.as_deref().unwrap()),
            )
            .unwrap(),
    );
    let p = store.handoff_preview("DEMO-2", "s1", Some("text")).unwrap();
    assert!(
        store
            .handoff_create(
                "DEMO-2",
                "s1",
                "text",
                true,
                p["approval"]["token"].as_str().unwrap()
            )
            .is_err()
    );
    let p = store.handoff_preview("DEMO-3", "s1", Some("text")).unwrap();
    store
        .handoff_create(
            "DEMO-3",
            "s1",
            "text",
            true,
            p["approval"]["token"].as_str().unwrap(),
        )
        .unwrap();
}

#[test]
fn existing_handoff_denies_overlapping_external_nested_git_before_attempt_record() {
    for reverse in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let parent = tree(temp.path(), "parent-repo");
        let nested = tree(&parent, "nested");
        let disjoint = tree(temp.path(), "disjoint");
        git_init(&parent);
        git_init(&nested);
        git_init(&disjoint);
        // Keep the parent clean while a distinct Git checkout lives below it.
        std::fs::write(parent.join(".gitignore"), "nested/\n").unwrap();
        for args in [
            vec!["add", ".gitignore"],
            vec![
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-qm",
                "ignore nested",
            ],
        ] {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&parent)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let (target, other) = if reverse {
            (&nested, &parent)
        } else {
            (&parent, &nested)
        };
        let state = temp.path().join("state");
        save(
            &state,
            "DEMO-1",
            vec![external_session("s1", U_LIVE, target)],
        );
        save(
            &state,
            "DEMO-2",
            vec![external_session("s1", U_OTHER, other)],
        );
        save(
            &state,
            "DEMO-3",
            vec![external_session("s1", U_EXITED, &disjoint)],
        );
        let store = ted::work::Store::new(&state);
        let p = store.handoff_preview("DEMO-1", "s1", Some("text")).unwrap();
        let (_, target_id) = store
            .handoff_create(
                "DEMO-1",
                "s1",
                "text",
                true,
                p["approval"]["token"].as_str().unwrap(),
            )
            .unwrap();
        let spec = ted::workspace::resume_spec(&state, "DEMO-2", "s1").unwrap();
        assert_ne!(
            ted::handoff_snapshot::canonical_toplevel(target),
            ted::handoff_snapshot::canonical_toplevel(other)
        );
        for starting in [false, true] {
            if starting {
                // No provider process: the durable Starting claim alone reserves scope.
                assert!(matches!(
                    claim_current_handoff(&store, "DEMO-1", &target_id).unwrap(),
                    ted::work::LaunchClaim::Claimed(_)
                ));
            }
            let baseline = handoff_files(&state.join("work/DEMO-1"));
            assert!(
                store
                    .begin_external_dispatch(
                        "DEMO-2",
                        "s1",
                        (&spec.session_id, spec.program, spec.cwd.as_deref().unwrap())
                    )
                    .is_err(),
                "overlapping external Git checkout admitted before spawn, reverse={reverse}, starting={starting}"
            );
            assert_eq!(handoff_files(&state.join("work/DEMO-1")), baseline);
            assert!(
                !state.join("handoff-external-attempts").exists(),
                "denied external admission must not create marker"
            );
        }
        let spec = ted::workspace::resume_spec(&state, "DEMO-3", "s1").unwrap();
        drop(
            store
                .begin_external_dispatch(
                    "DEMO-3",
                    "s1",
                    (&spec.session_id, spec.program, spec.cwd.as_deref().unwrap()),
                )
                .unwrap(),
        );
        assert_eq!(
            handoff_files(&state.join("handoff-external-attempts")).len(),
            1
        );
    }
}
