//! Actual CLI, STDIO MCP and authenticated HTTP over synthetic local metadata.
//! No Radar executable, provider process, task contents or remote calls.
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

fn save(root: &Path, file: &str, value: &Value) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}
fn fixture(root: &Path) {
    let state = root.join("state");
    let cwd = root.join("not-opened-private-cwd");
    let timestamp = "2026-12-27T08:00:00Z";
    let uuid = "11111111-1111-4111-8111-111111111111";
    let copilot = "22222222-2222-4222-8222-222222222222";
    let duplicate = "33333333-3333-4333-8333-333333333333";
    let oversized = format!("DEMO-{}", "1".repeat(120));
    save(
        &state,
        "work/DEMO-1/work.json",
        &json!({
            "key":"DEMO-1","packages":[{"id":"p1","title":"Payments task","repo":"DEMO/payments","branch":"feature/DEMO-2","status":"doing","subtask":"DEMO-2","note":"PACKAGE-PRIVATE"},{"id":"p2","title":"Oversized issue fixture","repo":"","branch":"","status":"todo","subtask":oversized,"note":""}],
            "sessions":[
                {"id":"s1","agent":"Claude","external_id":uuid,"package":"p1","started_at":timestamp,"cwd":cwd,"repo":"DEMO/payments","branch":"feature/DEMO-2","analysis_session":{"stage":"analysis","launched":false},"checkpoint":"Done password=secret-fixture","next_action":"Confirm requirements","last_seen_at":"2026-12-27T09:00:00Z","note":"SESSION-PRIVATE","url":"https://private.invalid"},
                {"id":"s2","agent":"Copilot","external_id":copilot,"started_at":timestamp,"cwd":cwd,"cli_prepared":true,"analysis_session":{"stage":"development","launched":true},"run_id":"legacy-run","handoff":{"source_provider":"copilot","source_record_id":"s99","source_external_id":"ignored","context":"HANDOFF-PRIVATE","launched":true}},
                {"id":"s3","agent":"External custom agent","external_id":"token=OPAQUE-SECRET","started_at":timestamp},
                {"id":"s4","agent":"Claude","external_id":duplicate,"started_at":timestamp,"cwd":cwd,"ended_at":"2026-12-27T08:30:00Z"},
                {"id":"s5","agent":"Claude","external_id":"44444444-4444-4444-8444-444444444444","started_at":timestamp,"cwd":cwd,"cli_prepared":false},
            {"id":"s6","agent":"Claude","external_id":"77777777-7777-4777-8777-777777777777","started_at":timestamp,"cwd":cwd,"package":"p2","cli_prepared":false,"analysis_session":{"stage":"analysis","launched":true}},
            ],
            "analysis":{"revision":2,"draft":{"problem":"DRAFT-PRIVATE","requirements":"DRAFT-PRIVATE","assumptions":"","acceptance_criteria":"DRAFT-PRIVATE","open_questions":"DRAFT-PRIVATE","decisions_risks":""},"updated_at":timestamp,"approval":null}
        }),
    );
    save(
        &state,
        "work/DEMO-2/work.json",
        &json!({"key":"DEMO-2","sessions":[{"id":"s1","agent":"Claude","external_id":duplicate,"started_at":timestamp,"cwd":cwd}]}),
    );
    // Mismatched source identity must not appear under the directory key.
    save(
        &state,
        "work/DEMO-9/work.json",
        &json!({"key":"OTHER-9","sessions":[{"id":"s1","agent":"Claude","started_at":timestamp}]}),
    );
    let run = "20261227-080000-payments-7";
    save(
        &state,
        &format!("review-tasks/{run}/state.json"),
        &json!({"id":run,"project":"DEMO","repo":"payments","pr":7,"head":"abc123","status":"done","created_at":timestamp,"submitted_at":"2026-12-27T08:20:00Z","drafts":2,"dir":"C:/wrong/raw-path"}),
    );
    save(
        &state,
        &format!("review-tasks/{run}/claude-session.json"),
        &json!({"run":run,"project":"DEMO","repo":"payments","pr":7,"head":"abc123","uuid":"55555555-5555-4555-8555-555555555555","launched":true}),
    );
    // Neither prompt, review input nor result contents are read by inventory.
    std::fs::write(
        state.join("review-tasks").join(run).join("input.json"),
        "NOT-JSON-REVIEW-INPUT-PRIVATE",
    )
    .unwrap();
    std::fs::write(
        state.join("review-tasks").join(run).join("TASK.md"),
        "TASK-PRIVATE",
    )
    .unwrap();
    std::fs::write(
        state.join("review-tasks").join(run).join("result.json"),
        "RESULT-PRIVATE",
    )
    .unwrap();
    let invalid = "20261227-080001-payments-8";
    save(
        &state,
        &format!("review-tasks/{invalid}/state.json"),
        &json!({"id":invalid,"project":"DEMO","repo":"payments","pr":8,"head":"abc123","status":"waiting","created_at":timestamp,"drafts":0,"dir":"C:/wrong/raw-path"}),
    );
    save(
        &state,
        &format!("review-tasks/{invalid}/claude-session.json"),
        &json!({"run":invalid,"project":"DEMO","repo":"payments","pr":8,"head":"another","uuid":"66666666-6666-4666-8666-666666666666","launched":true}),
    );
    save(
        &state,
        "agent-runs/legacy-run.json",
        &json!({"id":"legacy-run","name":"legacy","mode":"background","dir":cwd,"command":["COMMAND-PRIVATE"],"status":"launched","started_at":timestamp,"log":"LOG-PATH-PRIVATE","story":"DEMO-1","work_session_id":"s2"}),
    );
    save(
        &state,
        "runs/workflow-run/state.json",
        &json!({"id":"workflow-run","workflow":"recorded-workflow","trigger":"manual","dedupe_key":"DEDUPE-PRIVATE","status":"awaiting_approval","created_at":timestamp,"updated_at":timestamp,"dir":state.join("runs/workflow-run")}),
    );
    save(
        &state,
        "agent-runs/legacy-oversized.json",
        &json!({"id":"legacy-oversized","name":"legacy","mode":"background","dir":cwd,"command":[],"status":"launched","started_at":timestamp,"story":oversized}),
    );
    save(
        &state,
        "runs/bad-workflow-path/state.json",
        &json!({"id":"bad-workflow-path","workflow":"wrong-path","trigger":"manual","dedupe_key":"DEDUPE-PRIVATE","status":"done","created_at":timestamp,"updated_at":timestamp,"dir":cwd}),
    );
    #[cfg(unix)]
    {
        let outside = root.join("outside");
        std::fs::write(&outside, r#"{"key":"DEMO-8","sessions":[{"id":"s1","agent":"Claude","started_at":"2026-12-27T08:00:00Z","checkpoint":"SYMLINK-PRIVATE"}]}"#).unwrap();
        std::fs::create_dir_all(state.join("work/DEMO-8")).unwrap();
        std::os::unix::fs::symlink(outside, state.join("work/DEMO-8/work.json")).unwrap();
    }
}

fn cli(config: &Path, args: &[&str]) -> Result<Value, String> {
    let result = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["agent", "inventory", "--config"])
        .arg(config)
        .args(args)
        .env(
            "TED_TOOLS_LOG_DIR",
            config.parent().unwrap().join("error-logs"),
        )
        .output()
        .unwrap();
    if result.status.success() {
        Ok(serde_json::from_slice(&result.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&result.stderr).into_owned())
    }
}
fn rpc(config: &Path, request: Value) -> Value {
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
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let out = child.wait_with_output().unwrap();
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
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ted_agent_inventory","arguments":args}}),
    );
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
fn row<'a>(inv: &'a Value, kind: &str, id: &str, issue: Option<&str>) -> &'a Value {
    inv["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == kind && r["id"] == id && r["issue"].as_str() == issue)
        .unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recorded_agent_inventory_parity_read_only_and_bounded() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fixture(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let config = root.join("ted.toml");
    let text = format!(
        "version=1\n[radar]\nexecutable='unavailable-agent-inventory-radar'\n[workflows]\ndirectory='workflows'\nrunner=false\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[deploy]\nenabled=false\n[jenkins]\nenabled=false\n[pr_gate]\nenabled=false\n"
    );
    std::fs::write(&config, &text).unwrap();
    let saved = std::fs::read(root.join("state/work/DEMO-1/work.json")).unwrap();

    let tools = rpc(
        &config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    );
    let inventory_tool = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "ted_agent_inventory")
        .unwrap();
    assert_eq!(inventory_tool["annotations"]["readOnlyHint"], true);
    assert_eq!(inventory_tool["inputSchema"]["additionalProperties"], false);
    let direct = cli(&config, &[]).unwrap();
    assert_eq!(direct, mcp(&config, json!({})).unwrap());
    assert_eq!(direct["live_process_state"], "verified_per_row");
    assert!(
        direct["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["liveness"]["state"] != "live"
                && r["liveness"]["evidence"].is_null()
                && r["liveness"]["observed_at"].is_null())
    );
    assert_eq!(direct["resource_usage"], "verified_native_process_snapshot");
    assert_eq!(direct["native_uuid_uniqueness"], "not_globally_verified");
    assert_eq!(direct["terminal_controls"], "unavailable_in_inventory");
    assert!(
        direct["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r.get("terminal_target").is_none())
    );
    assert_eq!(direct["rows"].as_array().unwrap().len(), 12);
    assert_eq!(
        direct["partial"], true,
        "bad identity / binding flagged, not silently omitted"
    );
    let a = row(&direct, "workspace_session", "s1", Some("DEMO-1"));
    assert_eq!(a["recorded_provider"], "claude");
    assert_eq!(a["role"], "analysis");
    assert_eq!(a["record_status"], "prepared");
    assert_eq!(a["package"]["subtask"], "DEMO-2");
    assert!(a.get("checkpoint").is_none());
    assert!(a.get("next_action").is_none());
    assert_eq!(
        a["untrusted_data"]["trust"],
        "agent_authored_untrusted_text"
    );
    assert_eq!(a["untrusted_data"]["checkpoint"], "Done password=***");
    assert_eq!(a["untrusted_data"]["next_action"], "Confirm requirements");
    assert_eq!(a["analysis"]["current_approval"], false);
    assert!(a.get("terminal_target").is_none());
    let copilot = row(&direct, "workspace_session", "s2", Some("DEMO-1"));
    assert_eq!(copilot["recorded_provider"], "copilot");
    assert_eq!(copilot["role"], "development");
    assert_eq!(copilot["record_status"], "launch_recorded");
    assert!(
        copilot.get("terminal_target").is_none(),
        "no unapproved development navigation"
    );
    let opaque = row(&direct, "workspace_session", "s3", Some("DEMO-1"));
    assert!(opaque["recorded_provider"].is_null());
    assert!(opaque["role"].is_null());
    assert!(opaque["native_session_id"].is_null());
    assert!(opaque.get("terminal_target").is_none());
    let conflict = row(&direct, "workspace_session", "s6", Some("DEMO-1"));
    assert_eq!(conflict["record_status"], "record_conflict");
    assert!(conflict.get("terminal_target").is_none());
    assert!(conflict["package"]["subtask"].is_null());
    assert!(row(&direct, "legacy_run", "legacy-oversized", None)["issue"].is_null());
    let closed = row(&direct, "workspace_session", "s4", Some("DEMO-1"));
    assert_eq!(closed["record_status"], "record_closed");
    assert_eq!(closed["identity"], "ambiguous_native_uuid");
    assert!(closed.get("terminal_target").is_none());
    assert_eq!(
        row(&direct, "workspace_session", "s1", Some("DEMO-2"))["identity"],
        "ambiguous_native_uuid"
    );
    assert!(
        row(&direct, "workspace_session", "s1", Some("DEMO-2"))
            .get("terminal_target")
            .is_none()
    );
    let review = row(&direct, "review_task", "20261227-080000-payments-7", None);
    assert_eq!(review["role"], "reviewer");
    assert_eq!(review["review"]["drafts"], 2);
    assert_eq!(review["task_result"], "local_drafts_submitted");
    assert!(
        review["recorded_cwd"]
            .as_str()
            .unwrap()
            .contains("review-tasks")
    );
    let invalid = row(&direct, "review_task", "20261227-080001-payments-8", None);
    assert_eq!(invalid["identity"], "unverified_binding");
    assert!(invalid.get("terminal_target").is_none());
    let legacy = row(&direct, "legacy_run", "legacy-run", Some("DEMO-1"));
    assert_eq!(legacy["record_status"], "recorded_launched");
    assert_eq!(legacy["linked_workspace_record_id"], "s2");
    assert!(
        direct["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["id"] != "bad-workflow-path")
    );
    assert!(
        direct["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("mismatched workflow identity"))
    );
    let workflow = row(&direct, "workflow_context", "workflow-run", None);
    assert_eq!(workflow["record_status"], "awaiting_approval");
    assert!(workflow["recorded_provider"].is_null());
    for secret in [
        "PACKAGE-PRIVATE",
        "SESSION-PRIVATE",
        "HANDOFF-PRIVATE",
        "DRAFT-PRIVATE",
        "OPAQUE-SECRET",
        "secret-fixture",
        "REVIEW-INPUT-PRIVATE",
        "TASK-PRIVATE",
        "RESULT-PRIVATE",
        "COMMAND-PRIVATE",
        "LOG-PATH-PRIVATE",
        "DEDUPE-PRIVATE",
        "SYMLINK-PRIVATE",
        "C:/wrong/raw-path",
        "OTHER-9",
    ] {
        assert!(!direct.to_string().contains(secret), "{secret}");
    }

    // An exact issue filter can hide the other record with the same UUID and
    // cwd. No navigation/control is returned even for a seemingly unique
    // record, and changing it after a read cannot leave an actionable target.
    let filtered_duplicate = mcp(
        &config,
        json!({"issue":"DEMO-2","kind":"workspace_session"}),
    )
    .unwrap();
    let observed = row(
        &filtered_duplicate,
        "workspace_session",
        "s1",
        Some("DEMO-2"),
    );
    assert_eq!(
        observed["native_session_id"],
        "33333333-3333-4333-8333-333333333333"
    );
    assert_eq!(
        filtered_duplicate["native_uuid_uniqueness"],
        "not_globally_verified"
    );
    assert!(observed.get("terminal_target").is_none());
    let changed_path = root.join("state/work/DEMO-2/work.json");
    let original = std::fs::read(&changed_path).unwrap();
    let mut changed: Value = serde_json::from_slice(&original).unwrap();
    changed["sessions"][0]["external_id"] = json!("88888888-8888-4888-8888-888888888888");
    std::fs::write(&changed_path, serde_json::to_vec(&changed).unwrap()).unwrap();
    let latest = mcp(
        &config,
        json!({"issue":"DEMO-2","kind":"workspace_session"}),
    )
    .unwrap();
    let updated = row(&latest, "workspace_session", "s1", Some("DEMO-2"));
    assert_ne!(observed["native_session_id"], updated["native_session_id"]);
    assert!(updated.get("terminal_target").is_none());
    std::fs::write(&changed_path, original).unwrap();

    let filt = cli(
        &config,
        &[
            "--issue",
            "DEMO-1",
            "--kind",
            "workspace_session",
            "--limit",
            "2",
        ],
    )
    .unwrap();
    assert_eq!(
        filt,
        mcp(
            &config,
            json!({"issue":"DEMO-1","kind":"workspace_session","limit":2})
        )
        .unwrap()
    );
    assert_eq!(filt["rows"].as_array().unwrap().len(), 2);
    assert!(
        filt["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["issue"] == "DEMO-1" && r["kind"] == "workspace_session")
    );
    assert_eq!(filt["partial"], true);
    for args in [
        json!({"issue":"../DEMO-1"}),
        json!({"kind":"shell"}),
        json!({"limit":0}),
        json!({"limit":301}),
        json!({"cwd":"private"}),
        json!([]),
    ] {
        assert!(mcp(&config, args.clone()).is_err(), "{args}");
    }
    assert!(cli(&config, &["--limit", "301"]).is_err());
    assert_eq!(
        std::fs::read(root.join("state/work/DEMO-1/work.json")).unwrap(),
        saved
    );
    assert!(!root.join("not-opened-private-cwd").exists());

    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&text).unwrap(),
            config_path: config.clone(),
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
        http(port, "bad", "/api/agent/inventory")
            .await
            .starts_with("HTTP/1.1 401")
    );
    assert!(
        http(port, token, "/api/agent/inventory?limit=301")
            .await
            .starts_with("HTTP/1.1 400")
    );
    assert_eq!(
        direct,
        body(http(port, token, "/api/agent/inventory").await)
    );
    assert_eq!(
        filt,
        body(
            http(
                port,
                token,
                "/api/agent/inventory?issue=DEMO-1&kind=workspace_session&limit=2"
            )
            .await
        )
    );
    assert_eq!(
        std::fs::read(root.join("state/work/DEMO-1/work.json")).unwrap(),
        saved
    );
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[test]
fn large_legacy_source_prioritizes_recent_records_without_starving_other_sources() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let state = root.join("state");
    let config = root.join("ted.toml");
    std::fs::write(
        &config,
        "version=1
[radar]
executable='unavailable-radar'
[workflows]
directory='workflows'
[daemon]
state_dir='state'
",
    )
    .unwrap();
    let base = chrono::NaiveDate::from_ymd_opt(2025, 1, 1)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let updated_old = "20250101-000140-1";
    for n in 0..1100 {
        let time = base + chrono::Duration::seconds(n);
        let id = format!("{}-1", time.format("%Y%m%d-%H%M%S"));
        // An earlier-created record inside the selected window has the most
        // recent observed update; source row cap must keep it too.
        let finished = if id == updated_old {
            Some("2027-01-01T00:00:00Z")
        } else {
            None
        };
        save(
            &state,
            &format!("agent-runs/{id}.json"),
            &json!({"id":id,"name":"old","mode":"background","dir":"C:/not-read","command":[],"status":"done","started_at":time.and_utc().to_rfc3339(),"finished_at":finished}),
        );
    }
    let newest = "20261228-120000-1";
    save(
        &state,
        &format!("agent-runs/{newest}.json"),
        &json!({"id":newest,"name":"newest","mode":"background","dir":"C:/not-read","command":[],"status":"launched","started_at":"2026-12-28T12:00:00Z"}),
    );
    save(
        &state,
        "work/DEMO-1/work.json",
        &json!({"key":"DEMO-1","sessions":[{"id":"s1","agent":"Copilot","started_at":"2026-12-27T10:00:00Z"}]}),
    );
    save(
        &state,
        "runs/20261227-110000-aaaaaaaa/state.json",
        &json!({"id":"20261227-110000-aaaaaaaa","workflow":"fixture","trigger":"manual","dedupe_key":"opaque","status":"awaiting_approval","created_at":"2026-12-27T11:00:00Z","updated_at":"2026-12-27T11:00:00Z","dir":state.join("runs/20261227-110000-aaaaaaaa")}),
    );
    let actual = cli(&config, &[]).unwrap();
    assert_eq!(actual, mcp(&config, json!({})).unwrap());
    assert_eq!(actual["rows"][0]["id"], updated_old);
    assert_eq!(actual["rows"][1]["id"], newest);
    assert!(
        actual["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "workspace_session")
    );
    assert!(
        actual["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "workflow_context")
    );
    assert_eq!(actual["latest_records_complete"], false);
    let scope = |kind: &str| {
        actual["coverage"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["kind"] == kind)
            .unwrap()
    };
    let legacy = scope("legacy_run");
    assert_eq!(legacy["enumerated"], 1101);
    assert_eq!(legacy["selected_records"], 1024);
    assert_eq!(legacy["record_cap_reached"], true);
    assert_eq!(legacy["row_cap_reached"], true);
    assert_eq!(legacy["enumeration_capped"], false);
    assert_eq!(scope("workflow_context")["selected_records"], 1);
    assert_eq!(scope("workspace_session")["selected_records"], 1);
    assert!(actual["warnings"].as_array().unwrap().iter().any(|w| {
        w.as_str()
            .unwrap()
            .contains("newest records not guaranteed")
    }));
}
