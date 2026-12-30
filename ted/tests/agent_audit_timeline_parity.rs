//! Actual CLI/MCP/daemon HTTP parity, synthetic saved metadata only.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use ted::{
    agent_audit_timeline,
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const UUID: &str = "11111111-2222-3333-4444-555555555555";
const RUN: &str = "20201230-080000-1";
#[cfg(windows)]
const CWD: &str = r"C:\SECRET-CWD";
#[cfg(not(windows))]
const CWD: &str = "/SECRET-CWD";
const WORK: &str = "work/DEMO-1/work.json";
const EVENTS: &str = "work/DEMO-1/events.jsonl";
fn native_file() -> String {
    format!("agent-live/{UUID}.json")
}
fn run_file() -> String {
    format!("agent-runs/{RUN}.json")
}
fn save(dir: &Path, name: &str, value: &Value) {
    save_bytes(dir, name, &serde_json::to_vec(value).unwrap());
}
fn save_bytes(dir: &Path, name: &str, bytes: &[u8]) {
    let target = dir.join(name);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(target, bytes).unwrap();
}
fn work() -> Value {
    json!({
        "key":"DEMO-1","sessions":[
            {"id":"s1","agent":"Claude","external_id":UUID,"cwd":CWD,"url":"SECRET-URL","note":"SECRET-NOTE",
             "started_at":"2020-12-30T08:00:00+03:00","last_seen_at":"2020-12-30T05:02:00Z","ended_at":"2020-12-30T05:04:00Z",
             "checkpoint":"SECRET-CHECKPOINT","next_action":"SECRET-PROMPT"},
            {"id":"s2","agent":"Legacy","external_id":RUN,"cwd":CWD,"started_at":"2020-12-30T05:00:01Z",
             "run_id":RUN,"note":"SECRET-LEGACY","ended_at":"2020-12-30T05:03:02Z"},
            {"id":"s3","agent":"Other","started_at":"2020-12-30T05:01:00Z","note":"SECRET-LEGACY-UNBOUND"}
        ]
    })
}
fn native() -> Value {
    json!({
        "schema_version":1,"native_session_id":UUID,"provider":"claude","kind":"workspace_session",
        "record_id":"s1","issue":"DEMO-1","cwd":CWD,"pid":987654321,"process_token":876543210,
        "registered_at":"2020-12-30T05:01:00Z","ended_at":"2020-12-30T05:03:00Z"
    })
}
fn legacy() -> Value {
    json!({
        "id":RUN,"name":"SECRET-RUNNAME","mode":"terminal","dir":CWD,"command":["SECRET-CMD"],
        "status":"launched","started_at":"2020-12-30T05:00:00Z","finished_at":"2020-12-30T05:03:00Z",
        "story":"DEMO-1","work_session_id":"s2","log":"SECRET-LOG","error":"SECRET-RUNERROR"
    })
}
fn setup(state: &Path) {
    save(state, WORK, &work());
    save(state, &native_file(), &native());
    save(state, &run_file(), &legacy());
    // Deliberately out-of-order times and free text falsely claiming attribution.
    save_bytes(state,EVENTS,concat!(
        "{\"at\":\"2020-12-30T05:09:00Z\",\"kind\":\"session\",\"text\":\"s2 SECRET-FAKE-OWNER\"}\n",
        "{\"at\":\"2020-12-30T05:07:00Z\",\"kind\":\"checkpoint\",\"text\":\"s1 SECRET-CHECKPOINT\"}\n",
        "not-json SECRET-INVALID\n",
        "{\"at\":\"2020-12-30T05:06:00Z\",\"kind\":\"SECRET-UNKNOWN-KIND\",\"text\":\"SECRET-TEXT\"}\n",
        "{\"at\":\"2020-12-30T05:08:00Z\",\"kind\":\"session\",\"text\":\"s1 SECRET-FAKE-EXIT\"}\n",
        "{\"at\":\"2020-12-30T05:10:00Z\",\"kind\":\"session\",\"text\":\"SECRET-PARTIAL\""
    ).as_bytes());
    save_bytes(state, "work/DEMO-2/work.json", b"SECRET-OTHER-ISSUE");
    save_bytes(state, "work/DEMO-1/plan.md", b"SECRET-PLAN");
    save_bytes(state, "agent-runs/unrelated.json", b"SECRET-UNRELATED");
}
fn normalize(mut value: Value) -> Value {
    if let Some(obj) = value.as_object_mut()
        && let Some(at) = obj.remove("observed_at")
    {
        assert!(chrono::DateTime::parse_from_rfc3339(at.as_str().unwrap()).is_ok());
    }
    value
}
fn direct(state: &Path, key: &str, session: &str, limit: usize) -> Value {
    normalize(
        serde_json::to_value(agent_audit_timeline::read(state, key, session, limit).unwrap())
            .unwrap(),
    )
}
fn safe(value: &Value) {
    assert_eq!(value["schema"], "ted.agent-audit-timeline");
    assert_eq!(value["authority"], "none");
    assert_eq!(value["live_process"], "unknown_not_probed");
    assert_eq!(value["ownership"], "unknown_not_verified");
    assert_eq!(
        value["owner_transaction_receipt"],
        "unavailable_runtime_owner_transaction_not_supported"
    );
    let text = value.to_string();
    for forbidden in ["SECRET-", UUID, RUN, "987654321", "876543210"] {
        assert!(
            !text.contains(forbidden),
            "forbidden metadata {forbidden}: {text}"
        );
    }
    for row in value["issue_context"]["events"].as_array().unwrap() {
        assert_eq!(row["attribution"], "issue_only_session_unknown");
        assert_eq!(row["evidence_kind"], "legacy_issue_jsonl_metadata");
        assert!(row.get("session").is_none());
    }
    assert!(value["session_events"].as_array().unwrap().len() <= 7);
}
fn kinds(value: &Value) -> Vec<&str> {
    value["session_events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect()
}

fn child(config: &Path) -> Command {
    let root = config.parent().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ted"));
    command
        .current_dir(root)
        .env("TED_TOOLS_LOG_DIR", root.join("logs"));
    #[cfg(unix)]
    {
        let paths = std::iter::once(root.join("fake-bin")).chain(
            std::env::var_os("PATH")
                .into_iter()
                .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>()),
        );
        command.env("PATH", std::env::join_paths(paths).unwrap());
    }
    command
}
fn cli(config: &Path, key: &str, session: &str, limit: &str) -> Result<Value, String> {
    let out = child(config)
        .args([
            "work",
            "--config",
            config.to_str().unwrap(),
            "agent-audit-timeline",
            key,
            session,
            "--limit",
            limit,
        ])
        .output()
        .unwrap();
    if out.status.success() {
        Ok(normalize(serde_json::from_slice(&out.stdout).unwrap()))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}
fn rpc(config: &Path, request: Value) -> Value {
    let mut p = child(config)
        .args(["mcp", "--config", config.to_str().unwrap()])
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
    let reply = rpc(
        config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ted_workspace_agent_audit_timeline","arguments":args}}),
    );
    let text = reply["content"][0]["text"].as_str().unwrap();
    if reply["isError"] == true {
        Err(text.into())
    } else {
        Ok(normalize(serde_json::from_str(text).unwrap()))
    }
}
async fn http(port: u16, token: &str, args: Value) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let data = args.to_string();
    let request = format!(
        "POST /api/workspace HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
        data.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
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
        normalize(serde_json::from_str(body).unwrap_or(Value::Null)),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_parity_and_exact_binding_no_disclosures() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let state = root.join("state");
    setup(&state);
    let paths = [WORK.into(), EVENTS.into(), native_file(), run_file()];
    let saved = paths
        .iter()
        .map(|p| std::fs::read(state.join(p)).unwrap())
        .collect::<Vec<_>>();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let text = format!(
        r#"version=1
[radar]
executable='nonexistent-audit-radar'
[workflows]
directory='workflows'
runner=false
[daemon]
port={port}
state_dir='state'
[worklog]
notify=false
auto_send=false
run_at='23:59'
[update]
enabled=false
[deploy]
enabled=false
[jenkins]
enabled=false
[pr_gate]
enabled=false
[agent.repos.fixture]
path='not-a-real-checkout'
"#
    );
    let config = root.join("ted.toml");
    std::fs::write(&config, &text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        save_bytes(
            &root,
            "fake-bin/git",
            b"#!/bin/sh\nprintf unexpected > git-probe.log\nexit 1\n",
        );
        std::fs::set_permissions(
            root.join("fake-bin/git"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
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
    for session in ["s1", "s2", "s3", "s9"] {
        let expected = direct(&state, "DEMO-1", session, 2);
        safe(&expected);
        let args = json!({"key":"DEMO-1","session":session,"limit":2});
        let req =
            json!({"action":"agent_audit_timeline","key":"DEMO-1","session":session,"limit":2});
        assert_eq!(cli(&config, "DEMO-1", session, "2").unwrap(), expected);
        assert_eq!(mcp(&config, args).unwrap(), expected);
        assert_eq!(http(port, token, req).await, (200, expected));
    }
    let default_expected = direct(&state, "DEMO-1", "s1", 30);
    let default_cli = child(&config)
        .args([
            "work",
            "--config",
            config.to_str().unwrap(),
            "agent-audit-timeline",
            "DEMO-1",
            "s1",
        ])
        .output()
        .unwrap();
    assert!(default_cli.status.success());
    assert_eq!(
        normalize(serde_json::from_slice(&default_cli.stdout).unwrap()),
        default_expected
    );
    assert_eq!(
        mcp(&config, json!({"key":"DEMO-1","session":"s1"})).unwrap(),
        default_expected
    );
    assert_eq!(
        http(
            port,
            token,
            json!({"action":"agent_audit_timeline","key":"DEMO-1","session":"s1"})
        )
        .await,
        (200, default_expected)
    );
    let first = direct(&state, "DEMO-1", "s1", 2);
    assert_eq!(
        first["native_registration"]["state"],
        "recorded_exact_binding"
    );
    assert_eq!(first["legacy_run_receipt"]["state"], "no_link_recorded");
    assert_eq!(
        kinds(&first),
        [
            "session_created_recorded",
            "native_registration_recorded",
            "session_activity_recorded",
            "native_registration_ended_recorded",
            "session_closed_recorded"
        ]
    );
    assert_eq!(first["issue_context"]["state"], "partial_recorded");
    assert_eq!(first["issue_context"]["invalid_rows"], 1);
    assert_eq!(first["issue_context"]["unknown_kinds"], 1);
    assert_eq!(first["issue_context"]["omitted_rows"], 2);
    assert_eq!(first["issue_context"]["incomplete_last_line"], true);
    assert_eq!(first["issue_context"]["events"][0]["kind"], "unknown");
    assert_eq!(first["issue_context"]["events"][1]["kind"], "session");
    let second = direct(&state, "DEMO-1", "s2", 2);
    assert_eq!(
        second["native_registration"]["state"],
        "unknown_legacy_or_unbound"
    );
    assert_eq!(
        second["legacy_run_receipt"]["state"],
        "recorded_exact_binding"
    );
    assert_eq!(
        kinds(&second),
        [
            "legacy_run_started_recorded",
            "session_created_recorded",
            "legacy_launcher_returned_recorded",
            "session_closed_recorded"
        ]
    );
    let unbound = direct(&state, "DEMO-1", "s3", 2);
    assert_eq!(kinds(&unbound), ["session_created_recorded"]);
    let missing = direct(&state, "DEMO-1", "s9", 2);
    assert_eq!(missing["selection_state"], "session_missing");
    assert!(missing["session_events"].as_array().unwrap().is_empty());
    assert_eq!(missing["issue_context"]["state"], "not_read");

    let request = json!({"action":"agent_audit_timeline","key":"DEMO-1","session":"s1","limit":2});
    assert_eq!(http(port, "bad", request.clone()).await.0, 401);
    for (key, session, limit) in [
        ("DEMO-01", "s1", 2),
        ("DEMO-1", "s01", 2),
        ("DEMO-1", "../s1", 2),
        ("DEMO-1", "s1", 0),
        ("DEMO-1", "s1", 101),
    ] {
        assert!(cli(&config, key, session, &limit.to_string()).is_err());
        assert!(mcp(&config, json!({"key":key,"session":session,"limit":limit})).is_err());
        let (status, _) = http(
            port,
            token,
            json!({"action":"agent_audit_timeline","key":key,"session":session,"limit":limit}),
        )
        .await;
        assert!(status >= 400, "{key}/{session}/{limit} got {status}");
    }
    assert!(
        mcp(
            &config,
            json!({"key":"DEMO-1","session":"s1","path":"SECRET-PATH"})
        )
        .is_err()
    );
    assert!(http(port,token,json!({"action":"agent_audit_timeline","key":"DEMO-1","session":"s1","path":"SECRET-PATH"})).await.0>=400);
    let request_file = root.join("request.json");
    std::fs::write(&request_file, request.to_string()).unwrap();
    let out = child(&config)
        .args([
            "workspace",
            "--config",
            config.to_str().unwrap(),
            "--request",
            request_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        normalize(serde_json::from_slice(&out.stdout).unwrap()),
        first
    );
    let tools = rpc(
        &config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    );
    let tool = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "ted_workspace_agent_audit_timeline")
        .unwrap();
    assert_eq!(
        tool["annotations"],
        json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false})
    );
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    assert_eq!(tool["inputSchema"]["required"], json!(["key", "session"]));
    // Future timestamps cannot be asserted as history, even if the source
    // fields are internally ordered. One initial observation cutoff applies
    // to all sources; unrelated future issue events are partial context only.
    let mut future_work = work();
    future_work["sessions"][0]["started_at"] = json!("2099-01-01T00:00:00Z");
    future_work["sessions"][0]["last_seen_at"] = json!("2099-01-01T00:01:00Z");
    future_work["sessions"][0]["ended_at"] = json!("2099-01-01T00:02:00Z");
    future_work["sessions"][1]["ended_at"] = json!("2099-01-01T00:03:00Z");
    save(&state, WORK, &future_work);
    let mut future_native = native();
    future_native["registered_at"] = json!("2099-01-01T00:00:00Z");
    future_native["ended_at"] = json!("2099-01-01T00:02:00Z");
    save(&state, &native_file(), &future_native);
    let mut future_run = legacy();
    future_run["finished_at"] = json!("2099-01-01T00:03:00Z");
    save(&state, &run_file(), &future_run);
    save_bytes(
        &state,
        EVENTS,
        concat!(
            "{\"at\":\"2020-12-30T05:00:00Z\",\"kind\":\"session\",\"text\":\"SECRET-PAST\"}\n",
            "{\"at\":\"2099-01-01T00:04:00Z\",\"kind\":\"checkpoint\",\"text\":\"SECRET-FUTURE\"}\n"
        )
        .as_bytes(),
    );
    for session in ["s1", "s2"] {
        let v = cli(&config, "DEMO-1", session, "2").unwrap();
        safe(&v);
        assert_eq!(v["session_facts"]["record_state"], "unknown");
        assert_eq!(
            v["session_facts"]["chronology"],
            "unknown_future_timestamps"
        );
        assert!(kinds(&v).is_empty());
        if session == "s1" {
            assert_eq!(v["native_registration"]["state"], "future_timestamp");
            assert!(v["native_registration"]["sha256"].is_null());
        } else {
            assert_eq!(v["legacy_run_receipt"]["state"], "future_timestamp");
            assert!(v["legacy_run_receipt"]["sha256"].is_null());
        }
        assert_eq!(v["issue_context"]["state"], "partial_recorded");
        assert_eq!(v["issue_context"]["future_rows"], 1);
        assert_eq!(v["issue_context"]["events"].as_array().unwrap().len(), 1);
        assert!(!v.to_string().contains("2099-01-01"));
        assert_eq!(
            mcp(&config, json!({"key":"DEMO-1","session":session,"limit":2})).unwrap(),
            v
        );
        assert_eq!(
            http(
                port,
                token,
                json!({"action":"agent_audit_timeline","key":"DEMO-1","session":session,"limit":2})
            )
            .await,
            (200, v)
        );
    }
    // Legacy JSONL normalizes offsets before this read. Crossing a four-digit
    // RFC3339 UTC year boundary must be invalid/partial, never dropped silently.
    let mut edge_work = work();
    edge_work["sessions"][0]["started_at"] = json!("0000-01-01T00:00:00+01:00");
    edge_work["sessions"][0]["last_seen_at"] = Value::Null;
    edge_work["sessions"][0]["ended_at"] = Value::Null;
    save(&state, WORK, &edge_work);
    let mut edge_native = native();
    edge_native["registered_at"] = json!("9999-12-31T23:59:59-01:00");
    edge_native["ended_at"] = Value::Null;
    save(&state, &native_file(), &edge_native);
    save_bytes(&state,EVENTS,concat!(
        "{\"at\":\"9999-12-31T23:59:59-01:00\",\"kind\":\"session\",\"text\":\"SECRET-EDGE-A\"}\n",
        "{\"at\":\"0000-01-01T00:00:00+01:00\",\"kind\":\"session\",\"text\":\"SECRET-EDGE-B\"}\n",
        "{\"at\":\"2020-12-30T05:00:00Z\",\"kind\":\"checkpoint\",\"text\":\"SECRET-GOOD\"}\n"
    ).as_bytes());
    let edge = cli(&config, "DEMO-1", "s1", "3").unwrap();
    safe(&edge);
    assert_eq!(edge["session_facts"]["record_state"], "unknown");
    assert_eq!(edge["native_registration"]["state"], "invalid_timestamp");
    assert!(kinds(&edge).is_empty());
    assert_eq!(edge["issue_context"]["state"], "partial_recorded");
    assert_eq!(edge["issue_context"]["invalid_rows"], 2);
    assert_eq!(edge["issue_context"]["future_rows"], 0);
    assert_eq!(edge["issue_context"]["events"].as_array().unwrap().len(), 1);
    assert_eq!(
        mcp(&config, json!({"key":"DEMO-1","session":"s1","limit":3})).unwrap(),
        edge
    );
    assert_eq!(
        http(
            port,
            token,
            json!({"action":"agent_audit_timeline","key":"DEMO-1","session":"s1","limit":3})
        )
        .await,
        (200, edge)
    );
    // Restore the synthetic fixture written by this test before preservation check.
    for (i, path) in paths.iter().enumerate() {
        std::fs::write(state.join(path), &saved[i]).unwrap();
    }
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
    for (i, path) in paths.iter().enumerate() {
        assert_eq!(std::fs::read(state.join(path)).unwrap(), saved[i]);
    }
    assert!(!root.join("git-probe.log").exists());
}

#[test]
fn mismatched_duplicate_ambiguous_missing_and_contradictory_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    setup(&state);
    for field in [
        "record_id",
        "issue",
        "provider",
        "cwd",
        "native_session_id",
        "kind",
    ] {
        let mut e = native();
        e[field] = json!("SECRET-MISMATCH");
        save(&state, &native_file(), &e);
        let v = direct(&state, "DEMO-1", "s1", 5);
        safe(&v);
        assert_eq!(
            v["native_registration"]["state"], "binding_mismatch",
            "{field}"
        );
        assert_eq!(
            kinds(&v),
            [
                "session_created_recorded",
                "session_activity_recorded",
                "session_closed_recorded"
            ]
        );
        assert!(v["native_registration"]["sha256"].is_null());
    }
    let mut e = native();
    e["ended_at"] = json!("2020-12-30T04:59:00Z");
    save(&state, &native_file(), &e);
    assert_eq!(
        direct(&state, "DEMO-1", "s1", 5)["native_registration"]["state"],
        "contradictory_timestamps"
    );
    save(&state, &native_file(), &native());
    for field in ["id", "story", "work_session_id", "dir"] {
        let mut run = legacy();
        run[field] = json!("SECRET-MISMATCH");
        save(&state, &run_file(), &run);
        let v = direct(&state, "DEMO-1", "s2", 5);
        safe(&v);
        assert_eq!(
            v["legacy_run_receipt"]["state"], "binding_mismatch",
            "{field}"
        );
        assert_eq!(
            kinds(&v),
            ["session_created_recorded", "session_closed_recorded"]
        );
    }
    let mut run = legacy();
    run["work_session_id"] = Value::Null;
    save(&state, &run_file(), &run);
    assert_eq!(
        direct(&state, "DEMO-1", "s2", 5)["legacy_run_receipt"]["state"],
        "binding_mismatch"
    );
    let mut run = legacy();
    run["status"] = json!("running");
    save(&state, &run_file(), &run);
    assert_eq!(
        direct(&state, "DEMO-1", "s2", 5)["legacy_run_receipt"]["state"],
        "contradictory_record"
    );
    save(&state, &run_file(), &legacy());
    let mut w = work();
    w["sessions"][1]["external_id"] = json!(UUID);
    save(&state, WORK, &w);
    assert_eq!(
        direct(&state, "DEMO-1", "s1", 5)["native_registration"]["state"],
        "ambiguous"
    );
    let mut w = work();
    w["sessions"][2]["run_id"] = json!(RUN);
    save(&state, WORK, &w);
    assert_eq!(
        direct(&state, "DEMO-1", "s2", 5)["legacy_run_receipt"]["state"],
        "ambiguous_or_invalid_link"
    );
    let mut w = work();
    w["sessions"][2]["last_seen_at"] = json!("2020-12-30T05:01:00Z");
    w["sessions"][2]["ended_at"] = json!("2020-12-30T05:01:00Z");
    save(&state, WORK, &w);
    assert_eq!(
        kinds(&direct(&state, "DEMO-1", "s3", 5)),
        [
            "session_created_recorded",
            "session_activity_recorded",
            "session_closed_recorded"
        ]
    );
    let mut w = work();
    w["sessions"][0]["last_seen_at"] = json!("2020-12-30T04:59:00Z");
    save(&state, WORK, &w);
    let invalid = direct(&state, "DEMO-1", "s1", 5);
    safe(&invalid);
    assert_eq!(invalid["session_facts"]["record_state"], "unknown");
    assert_eq!(
        kinds(&invalid),
        [
            "native_registration_recorded",
            "native_registration_ended_recorded"
        ]
    );
    let mut w = work();
    w["sessions"][2]["id"] = json!("s1");
    save(&state, WORK, &w);
    let ambiguous = direct(&state, "DEMO-1", "s1", 5);
    assert_eq!(ambiguous["selection_state"], "session_ambiguous");
    assert!(kinds(&ambiguous).is_empty());
    let mut w = work();
    w["key"] = json!("DEMO-2");
    save(&state, WORK, &w);
    assert_eq!(
        direct(&state, "DEMO-1", "s1", 5)["selection_state"],
        "work_key_mismatch"
    );
    let mut w = work();
    let sessions = w["sessions"].as_array_mut().unwrap();
    let duplicate = sessions[2].clone();
    sessions.resize(129, duplicate);
    save(&state, WORK, &w);
    assert_eq!(
        direct(&state, "DEMO-1", "s1", 5)["selection_state"],
        "oversized_session_scope"
    );
    save(&state, WORK, &work());
    std::fs::remove_file(state.join(native_file())).unwrap();
    assert_eq!(
        direct(&state, "DEMO-1", "s1", 5)["native_registration"]["state"],
        "missing"
    );
    std::fs::remove_file(state.join(run_file())).unwrap();
    assert_eq!(
        direct(&state, "DEMO-1", "s2", 5)["legacy_run_receipt"]["state"],
        "missing"
    );
    std::fs::remove_file(state.join(EVENTS)).unwrap();
    let missing_events = direct(&state, "DEMO-1", "s1", 5);
    assert_eq!(missing_events["issue_context"]["state"], "missing");
    assert!(
        missing_events["issue_context"]["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    save_bytes(&state, WORK, b"not-json SECRET-BAD-WORK");
    let invalid = direct(&state, "DEMO-1", "s1", 5);
    safe(&invalid);
    assert_eq!(invalid["selection_state"], "invalid_work");
    assert!(kinds(&invalid).is_empty());
    std::fs::remove_file(state.join(WORK)).unwrap();
    assert_eq!(
        direct(&state, "DEMO-1", "s1", 5)["selection_state"],
        "missing"
    );
}

#[test]
fn bounded_tail_and_linked_sources_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    setup(&state);
    let mut huge = vec![b'x'; 270_000];
    huge.extend_from_slice(
        b"\n{\"at\":\"2020-12-30T05:05:00Z\",\"kind\":\"checkpoint\",\"text\":\"SECRET-TAIL\"}\n",
    );
    save_bytes(&state, EVENTS, &huge);
    let v = direct(&state, "DEMO-1", "s1", 1);
    safe(&v);
    assert_eq!(v["issue_context"]["older_bytes_omitted"], true);
    assert!(v["issue_context"]["bytes_read"].as_u64().unwrap() <= 256 * 1024 + 1);
    assert_eq!(v["issue_context"]["events"].as_array().unwrap().len(), 1);
    save_bytes(&state, &native_file(), &vec![b'x'; 16 * 1024 + 1]);
    assert_eq!(
        direct(&state, "DEMO-1", "s1", 5)["native_registration"]["state"],
        "oversized"
    );
    save(&state, &native_file(), &native());
    // A valid-looking externally linked receipt must not be consumed.
    let target = state.join(native_file());
    let outside = temp.path().join("outside.json");
    std::fs::write(&outside, serde_json::to_vec(&native()).unwrap()).unwrap();
    std::fs::remove_file(&target).unwrap();
    std::fs::hard_link(&outside, &target).unwrap();
    assert_eq!(
        std::fs::read(&target).unwrap(),
        std::fs::read(&outside).unwrap()
    );
    let v = direct(&state, "DEMO-1", "s1", 5);
    safe(&v);
    assert_eq!(v["native_registration"]["state"], "unavailable");
    assert_eq!(
        kinds(&v),
        [
            "session_created_recorded",
            "session_activity_recorded",
            "session_closed_recorded"
        ]
    );
    std::fs::remove_file(&target).unwrap();
    let legacy_path = state.join(run_file());
    let outside_run = temp.path().join("outside-run.json");
    std::fs::rename(&legacy_path, &outside_run).unwrap();
    std::fs::hard_link(&outside_run, &legacy_path).unwrap();
    assert_eq!(
        std::fs::read(&legacy_path).unwrap(),
        std::fs::read(&outside_run).unwrap()
    );
    let v = direct(&state, "DEMO-1", "s2", 5);
    safe(&v);
    assert_eq!(v["legacy_run_receipt"]["state"], "unavailable");
    assert_eq!(
        kinds(&v),
        ["session_created_recorded", "session_closed_recorded"]
    );
    std::fs::remove_file(&legacy_path).unwrap();
    let event = state.join(EVENTS);
    let outside_event = temp.path().join("external-events.jsonl");
    std::fs::rename(&event, &outside_event).unwrap();
    std::fs::hard_link(&outside_event, &event).unwrap();
    let v = direct(&state, "DEMO-1", "s1", 5);
    assert_eq!(v["issue_context"]["state"], "unavailable");
    assert!(v["issue_context"]["events"].as_array().unwrap().is_empty());
    std::fs::remove_file(event).unwrap();
}

#[test]
fn exact_auxiliary_directory_alias_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    setup(&state);
    let live = state.join("agent-live");
    let outside = temp.path().join("outside-live");
    std::fs::rename(&live, &outside).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &live).unwrap();
    #[cfg(windows)]
    {
        let link = live.to_string_lossy().replace('/', "\\");
        let target = outside.to_string_lossy().replace('/', "\\");
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J", &link, &target])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "junction fixture: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    assert!(
        std::fs::symlink_metadata(&live)
            .unwrap()
            .file_type()
            .is_symlink()
            || {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    std::fs::symlink_metadata(&live).unwrap().file_attributes() & 0x400 != 0
                }
                #[cfg(not(windows))]
                {
                    false
                }
            }
    );
    assert_eq!(
        std::fs::read(live.join(format!("{UUID}.json"))).unwrap(),
        std::fs::read(outside.join(format!("{UUID}.json"))).unwrap()
    );
    let v = direct(&state, "DEMO-1", "s1", 5);
    safe(&v);
    assert_eq!(v["native_registration"]["state"], "unavailable");
    assert_eq!(
        kinds(&v),
        [
            "session_created_recorded",
            "session_activity_recorded",
            "session_closed_recorded"
        ]
    );
    #[cfg(unix)]
    std::fs::remove_file(&live).unwrap();
    #[cfg(windows)]
    std::fs::remove_dir(&live).unwrap();
    assert!(outside.join(format!("{UUID}.json")).exists());
}
