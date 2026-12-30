//! Real CLI/MCP/authenticated HTTP parity for local WorkReadModelV1.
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

fn child_command(config: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ted"));
    let root = config.parent().unwrap();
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
fn run(config: &Path, args: &[&str]) -> std::process::Output {
    child_command(config).args(args).output().unwrap()
}
fn cli(config: &Path, key: &str) -> Result<Value, String> {
    let out = run(
        config,
        &[
            "work",
            "--config",
            config.to_str().unwrap(),
            "read-model",
            key,
        ],
    );
    if out.status.success() {
        Ok(normalize(serde_json::from_slice(&out.stdout).unwrap()))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}
fn rpc(config: &Path, request: Value) -> Value {
    let mut p = child_command(config)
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
    let response = rpc(
        config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ted_workspace_read_model","arguments":args}}),
    );
    let text = response["content"][0]["text"].as_str().unwrap();
    if response["isError"] == true {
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
        normalize(serde_json::from_str(body).unwrap_or(Value::Null)),
    )
}

fn normalize(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut()
        && let Some(at) = o.remove("observed_at")
    {
        assert!(chrono::DateTime::parse_from_rfc3339(at.as_str().unwrap()).is_ok());
    }
    if v["schema"] == "ted.today-local-queue" {
        for row in v["rows"].as_array_mut().unwrap() {
            let at = row["evidence"]
                .as_object_mut()
                .unwrap()
                .remove("observed_at")
                .unwrap();
            assert!(chrono::DateTime::parse_from_rfc3339(at.as_str().unwrap()).is_ok());
        }
    }
    v
}
fn fixture() -> Value {
    let draft = json!({"problem":"SECRET-DRAFT","requirements":"SECRET-REQ","acceptance_criteria":"SECRET-AC","assumptions":"","open_questions":"","decisions_risks":"SECRET-DECISIONS"});
    json!({
        "key":"DEMO-1",
        "package_binding_revision":3,
        "packages":[
            {"id":"p1","title":"SECRET-TITLE","status":"doing","repo":"alpha","branch":"feature/DEMO-2-small","subtask":"DEMO-2","pr_url":"https://bitbucket.invalid/projects/CORE/repos/alpha/pull-requests/18/overview","note":"SECRET-NOTE"},
            {"id":"p2","title":"SECRET-PACKAGE","status":"todo"}
        ],
        "sessions":[
            {"id":"s1","agent":"Claude","package":"p1","repo":"alpha","branch":"feature/DEMO-2-small","external_id":"11111111-2222-3333-4444-555555555555","started_at":"2026-12-27T09:00:00Z","url":"SECRET-URL","cwd":"SECRET-CWD","note":"SECRET-TRANSCRIPT","checkpoint":"SECRET-CHECKPOINT","next_action":"SECRET-NEXT"}
        ],
        "analysis":{"revision":2,"updated_at":"2026-12-27T08:30:00Z","draft":draft,
            "approval":{"revision":2,"reviewed_at":"2026-12-27T09:00:00Z","draft":draft,"accepted_questions":false,"question_reason":"SECRET-REASON"}}
    })
}
fn install(state: &Path, record: &Value) {
    save(
        state,
        "work/DEMO-1/work.json",
        &serde_json::to_vec(record).unwrap(),
    );
}
fn assert_bounded_local(v: &Value) {
    assert_eq!(v["authority"], "none");
    assert_eq!(v["scope"], "exact_local_recorded_story");
    assert_eq!(v["schema"], "ted.work-read-model");
    assert_eq!(v["schema_version"], 1);
    for axis in [
        "jira",
        "git_checkout_and_worktree",
        "pr_review",
        "build",
        "deployed_commit",
        "health",
        "test",
        "agent_ownership",
    ] {
        assert_eq!(v["external_facts"][axis]["state"], "unknown");
    }
    let text = v.to_string();
    for denied in ["SECRET-", "bitbucket.invalid", "11111111-2222", "userinfo"] {
        assert!(!text.contains(denied), "{denied} exposed in {text}");
    }
}
fn config_text(port: u16) -> String {
    format!(
        r#"version=1
[radar]
executable='nonexistent-work-read-model-radar'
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
[releases.repos]
alpha='CORE/alpha'
beta='CORE/beta'
alias='CORE/alpha'
[agent.repos.alpha]
path='not-a-real-checkout'
[[epic_integration.allow]]
environment='test'
project='CORE'
repo='alpha'
epic_ref='refs/heads/epic-test'
origin_url='https://bitbucket.invalid/scm/core/alpha.git'
bitbucket_url='https://bitbucket.invalid'
"#
    )
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_model_actual_entrypoints_and_negative_parity() {
    let temp = tempfile::tempdir().unwrap();
    // Git isn't called; canonical path avoids symlink roots in temp.
    let root = temp.path().canonicalize().unwrap();
    let state = root.join("state");
    let record = fixture();
    install(&state, &record);
    let work_path = state.join("work/DEMO-1/work.json");
    save(&state, "work/DEMO-1/plan.md", b"SECRET-PLAN");
    save(&state, "work/DEMO-1/events.jsonl", b"SECRET-EVENT");
    save(&state, "work/DEMO-9/work.json", b"{\"key\":\"DEMO-9\"}");
    let saved = std::fs::read(&work_path).unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let text = config_text(port);
    let config = root.join("ted.toml");
    std::fs::write(&config, &text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A mutation that reintroduces workspace origin hint discovery now
        // attempts Git even though the model itself would still return JSON.
        save(
            &root,
            "fake-bin/git",
            b"#!/bin/sh\nprintf 'unexpected' > git-probe.log\nexit 1\n",
        );
        std::fs::set_permissions(
            root.join("fake-bin/git"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }
    let direct = cli(&config, "DEMO-1").unwrap();
    assert_bounded_local(&direct);
    assert_eq!(direct["source"]["state"], "recorded");
    assert_eq!(direct["source"]["freshness"], "recorded_not_live_verified");
    assert_eq!(
        direct["source"]["record_sha256"].as_str().unwrap().len(),
        64
    );
    assert_eq!(direct["data"]["analysis"]["state"], "current_recorded");
    assert_eq!(direct["data"]["analysis"]["revision"], 2);
    assert_eq!(
        direct["data"]["analysis"]["draft_digest"],
        direct["data"]["analysis"]["approval_draft_digest"]
    );
    assert_eq!(direct["data"]["package_binding_revision"], 3);
    let w: ted::work::Work = serde_json::from_value(record.clone()).unwrap();
    assert_eq!(
        direct["data"]["package_binding_digest"],
        w.package_binding_digest()
    );
    let p = &direct["data"]["packages"][0];
    assert_eq!(p["binding"], "current_recorded");
    assert_eq!(p["service"], "alpha");
    assert_eq!(p["repository"], "CORE/alpha");
    assert_eq!(p["child"], "DEMO-2");
    assert_eq!(p["branch"], "feature/DEMO-2-small");
    assert_eq!(p["pr"]["state"], "recorded_address_only");
    assert_eq!(p["pr"]["number"], 18);
    assert!(p["pr"]["source_sha"].is_null() && p["pr"]["target_sha"].is_null());
    assert_eq!(direct["data"]["packages"][1]["binding"], "planning_only");
    assert_eq!(
        direct["data"]["sessions"][0]["scope_state"],
        "recorded_match_only"
    );
    assert_eq!(
        direct["data"]["sessions"][0]["record_state"],
        "open_recorded"
    );
    assert_eq!(direct, mcp(&config, json!({"key":"DEMO-1"})).unwrap());
    let req = root.join("request.json");
    std::fs::write(&req, br#"{"action":"read_model","key":"DEMO-1"}"#).unwrap();
    let out = run(
        &config,
        &[
            "workspace",
            "--config",
            config.to_str().unwrap(),
            "--request",
            req.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        direct,
        normalize(serde_json::from_slice(&out.stdout).unwrap())
    );
    let tools = rpc(
        &config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    );
    let meta = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "ted_workspace_read_model")
        .unwrap();
    assert_eq!(
        meta["annotations"],
        json!({"readOnlyHint":true,"openWorldHint":false,"destructiveHint":false})
    );
    assert_eq!(meta["inputSchema"]["additionalProperties"], false);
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
    let args = json!({"action":"read_model","key":"DEMO-1"});
    assert_eq!(http(port, "bad", args.clone()).await.0, 401);
    assert_eq!(http(port, token, args.clone()).await, (200, direct.clone()));

    // Stale approval, ambiguous service+child+repo and spoofed address reject positive claims.
    let mut changed = record.clone();
    changed["analysis"]["approval"]["revision"] = json!(1);
    changed["package_binding_pending"] = json!(true);
    let mut duplicate = changed["packages"][0].clone();
    duplicate["id"] = json!("p3");
    duplicate["repo"] = json!("alias");
    duplicate["branch"] = json!("feature/DEMO-2-copy");
    duplicate["pr_url"] = json!(
        "https://userinfo:SECRET-PASS@bitbucket.invalid/projects/CORE/repos/alpha/pull-requests/18"
    );
    changed["packages"].as_array_mut().unwrap().push(duplicate);
    changed["sessions"][0]["branch"] = json!("feature/DEMO-999-other");
    install(&state, &changed);
    let stale = cli(&config, "DEMO-1").unwrap();
    assert_bounded_local(&stale);
    assert_eq!(stale["data"]["analysis"]["state"], "stale");
    assert_eq!(stale["data"]["binding_review_required"], true);
    assert_eq!(stale["data"]["package_coverage"], "partial");
    for i in [0, 2] {
        let p = &stale["data"]["packages"][i];
        assert_eq!(p["binding"], "ambiguous");
        assert!(p["repository"].is_null() && p["child"].is_null() && p["pr"]["number"].is_null());
    }
    assert_ne!(
        direct["source"]["record_sha256"],
        stale["source"]["record_sha256"]
    );
    assert_eq!(mcp(&config, json!({"key":"DEMO-1"})).unwrap(), stale);
    assert_eq!(http(port, token, args.clone()).await, (200, stale));

    // Separate PR address mismatch on an otherwise unique package.
    let mut bad_address = record.clone();
    bad_address["packages"][0]["pr_url"] =
        json!("https://bitbucket.invalid.evil/projects/CORE/repos/alpha/pull-requests/18");
    install(&state, &bad_address);
    let wrong = cli(&config, "DEMO-1").unwrap();
    assert_eq!(
        wrong["data"]["packages"][0]["pr"]["state"],
        "mismatched_or_invalid_address"
    );
    assert!(wrong["data"]["packages"][0]["pr"]["number"].is_null());
    assert_bounded_local(&wrong);

    // Canonical lexical child identities: a leading-zero spelling may alias
    // the parent or another child remotely. Never normalize either spelling.
    let mut parent_alias = record.clone();
    parent_alias["packages"][0]["subtask"] = json!("DEMO-01");
    parent_alias["packages"][0]["branch"] = json!("feature/DEMO-01");
    install(&state, &parent_alias);
    let denied = cli(&config, "DEMO-1").unwrap();
    assert_eq!(denied["data"]["packages"][0]["binding"], "mismatch");
    assert!(denied["data"]["packages"][0]["child"].is_null());
    assert!(denied["data"]["packages"][0]["branch"].is_null());
    assert!(denied["data"]["packages"][0]["pr"]["number"].is_null());
    assert_eq!(mcp(&config, json!({"key":"DEMO-1"})).unwrap(), denied);
    assert_eq!(http(port, token, args.clone()).await, (200, denied));

    let mut sibling_alias = record.clone();
    let mut extra = sibling_alias["packages"][0].clone();
    extra["id"] = json!("p3");
    extra["repo"] = json!("beta");
    extra["subtask"] = json!("DEMO-02");
    extra["branch"] = json!("feature/DEMO-02");
    extra["pr_url"] = json!("");
    sibling_alias["packages"]
        .as_array_mut()
        .unwrap()
        .push(extra);
    install(&state, &sibling_alias);
    let denied = cli(&config, "DEMO-1").unwrap();
    assert_eq!(denied["data"]["binding_review_required"], true);
    assert_eq!(denied["data"]["packages"][0]["binding"], "needs_review");
    assert_eq!(denied["data"]["packages"][2]["binding"], "mismatch");
    assert!(denied["data"]["packages"][2]["child"].is_null());
    assert_eq!(mcp(&config, json!({"key":"DEMO-1"})).unwrap(), denied);
    assert_eq!(http(port, token, args.clone()).await, (200, denied));

    for bad_ref in [
        "feature/.DEMO-2",
        "feature/old.lock/DEMO-2",
        "feature/old./DEMO-2",
    ] {
        let mut bad = record.clone();
        bad["packages"][0]["branch"] = json!(bad_ref);
        install(&state, &bad);
        let denied = cli(&config, "DEMO-1").unwrap();
        assert_eq!(denied["data"]["packages"][0]["binding"], "mismatch");
        assert!(denied["data"]["packages"][0]["branch"].is_null());
        assert!(denied["data"]["packages"][0]["pr"]["number"].is_null());
        assert_eq!(mcp(&config, json!({"key":"DEMO-1"})).unwrap(), denied);
        assert_eq!(http(port, token, args.clone()).await, (200, denied));
    }
    for (end, last) in [
        (Some("2026-12-27T08:59:00Z"), None),
        (None, Some("2026-12-27T10:59:00+02:00")),
        (Some("2026-12-27T09:30:00Z"), Some("2026-12-27T09:31:00Z")),
    ] {
        let mut wrong_time = record.clone();
        wrong_time["sessions"][0]["ended_at"] = json!(end);
        wrong_time["sessions"][0]["last_seen_at"] = json!(last);
        install(&state, &wrong_time);
        let denied = cli(&config, "DEMO-1").unwrap();
        assert_eq!(denied["data"]["sessions"][0]["record_state"], "unknown");
        assert_eq!(
            denied["data"]["sessions"][0]["time_state"],
            "contradictory_chronology"
        );
        assert_eq!(denied["data"]["session_coverage"], "partial");
        assert_eq!(mcp(&config, json!({"key":"DEMO-1"})).unwrap(), denied);
        assert_eq!(http(port, token, args.clone()).await, (200, denied));
    }
    let mut older_review = record.clone();
    // 08:00Z precedes 08:30Z despite the wall-clock display of 10:00.
    older_review["analysis"]["approval"]["reviewed_at"] = json!("2026-12-27T10:00:00+02:00");
    install(&state, &older_review);
    let denied = cli(&config, "DEMO-1").unwrap();
    assert_eq!(denied["data"]["analysis"]["state"], "invalid");
    assert_eq!(
        denied["data"]["analysis"]["reason"],
        "approval_precedes_draft_update"
    );
    assert_eq!(mcp(&config, json!({"key":"DEMO-1"})).unwrap(), denied);
    assert_eq!(http(port, token, args.clone()).await, (200, denied));

    save(&state, "work/DEMO-01/work.json", b"{\"key\":\"DEMO-01\"}");
    save(&state, "work/DEMO-1/work.json", b"{\"key\":\"DEMO-9\"}");
    let invalid = cli(&config, "DEMO-1").unwrap();
    assert_eq!(invalid["source"]["state"], "invalid");
    assert!(invalid["data"].is_null());
    assert_eq!(mcp(&config, json!({"key":"DEMO-1"})).unwrap(), invalid);
    assert_eq!(http(port, token, args.clone()).await, (200, invalid));
    let absent = cli(&config, "DEMO-404").unwrap();
    assert_eq!(absent["source"]["state"], "missing");
    assert!(absent["data"].is_null());
    assert!(!state.join("work/DEMO-404").exists());

    for bad in ["../DEMO-1", "demo-1", "DEMO-0", "DEMO-01"] {
        assert!(cli(&config, bad).is_err());
        assert!(mcp(&config, json!({"key":bad})).is_err());
        assert_eq!(
            http(port, token, json!({"action":"read_model","key":bad}))
                .await
                .0,
            400
        );
    }
    for extra in [
        json!({"key":"DEMO-1","path":"SECRET-CWD"}),
        json!({"key":"DEMO-1","confirmed":true}),
    ] {
        assert!(mcp(&config, extra.clone()).is_err());
        let mut extra = extra;
        extra["action"] = json!("read_model");
        assert_eq!(http(port, token, extra).await.0, 422);
    }
    // Real Today queue: explicit scope, deterministic top five, exact source
    // evidence, all priority classes, no duplicate rows or unrelated discovery.
    let mut blocked = record.clone();
    blocked["key"] = json!("DEMO-10");
    blocked["packages"][0]["status"] = json!("blocked");
    save(
        &state,
        "work/DEMO-10/work.json",
        &serde_json::to_vec(&blocked).unwrap(),
    );
    let mut stale_approval = record.clone();
    stale_approval["key"] = json!("DEMO-11");
    stale_approval["analysis"]["approval"]["revision"] = json!(1);
    save(
        &state,
        "work/DEMO-11/work.json",
        &serde_json::to_vec(&stale_approval).unwrap(),
    );
    let mut review = record.clone();
    review["key"] = json!("DEMO-12");
    save(
        &state,
        "work/DEMO-12/work.json",
        &serde_json::to_vec(&review).unwrap(),
    );
    let mut progress = record.clone();
    progress["key"] = json!("DEMO-13");
    progress["packages"].as_array_mut().unwrap().pop();
    progress["sessions"][0]["started_at"] = json!("2000-01-01T00:00:00Z");
    progress["sessions"][0]["last_seen_at"] = json!("2000-01-01T01:00:00Z");
    save(
        &state,
        "work/DEMO-13/work.json",
        &serde_json::to_vec(&progress).unwrap(),
    );
    let mut next = progress.clone();
    next["key"] = json!("DEMO-14");
    next["packages"][0]["status"] = json!("todo");
    next["packages"][0]["pr_url"] = json!("");
    next["sessions"] = json!([]);
    save(
        &state,
        "work/DEMO-14/work.json",
        &serde_json::to_vec(&next).unwrap(),
    );
    let keys = [
        "DEMO-14", "DEMO-10", "DEMO-12", "DEMO-13", "DEMO-11", "DEMO-10",
    ];
    let queue = |keys: &[&str]| {
        let mut args = vec!["work", "--config", config.to_str().unwrap(), "today-queue"];
        args.extend(keys);
        let out = run(&config, &args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        normalize(serde_json::from_slice(&out.stdout).unwrap())
    };
    let q = queue(&keys);
    assert_eq!(q["schema"], "ted.today-local-queue");
    assert_eq!(q["authority"], "none");
    assert_eq!(q["story_count"], 5);
    assert_eq!(q["omitted_count"], 0);
    let rows = q["rows"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r["priority"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5]
    );
    assert_eq!(rows[0]["state"], "blocked_recorded");
    assert_eq!(rows[1]["state"], "stale");
    assert_eq!(rows[2]["state"], "review_required");
    assert_eq!(rows[3]["state"], "stale");
    assert_eq!(rows[4]["state"], "recorded");
    for (idx, row) in rows.iter().enumerate() {
        assert_eq!(row["link"]["kind"], "local_story");
        assert_eq!(row["link"]["story"], format!("DEMO-{}", 10 + idx));
        assert_eq!(row["evidence"]["remote_progress"], "unknown");
        assert_eq!(row["evidence"]["source_sha256"].as_str().unwrap().len(), 64);
        assert_eq!(row["evidence"]["draft_digest"].as_str().unwrap().len(), 64);
        let exact = cli(&config, row["link"]["story"].as_str().unwrap()).unwrap();
        assert_eq!(
            row["evidence"]["source_sha256"],
            exact["source"]["record_sha256"]
        );
        assert_eq!(
            row["evidence"]["draft_digest"],
            exact["data"]["analysis"]["draft_digest"]
        );
        assert_eq!(
            row["evidence"]["approval_draft_digest"],
            exact["data"]["analysis"]["approval_draft_digest"]
        );
        assert_eq!(
            row["evidence"]["package_binding_digest"],
            exact["data"]["package_binding_digest"]
        );
    }
    assert!(!q.to_string().contains("SECRET-"));
    let reverse = ["DEMO-10", "DEMO-11", "DEMO-12", "DEMO-13", "DEMO-14"];
    assert_eq!(q, queue(&reverse));
    let call_queue = |keys: Value| {
        rpc(
            &config,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ted_workspace_today_queue","arguments":{"keys":keys}}}),
        )
    };
    let response = call_queue(json!(keys));
    assert_ne!(response["isError"], true);
    assert_eq!(
        q,
        normalize(serde_json::from_str(response["content"][0]["text"].as_str().unwrap()).unwrap())
    );
    let queue_req = json!({"action":"today_queue","keys":keys});
    assert_eq!(http(port, "bad", queue_req.clone()).await.0, 401);
    assert_eq!(http(port, token, queue_req.clone()).await, (200, q.clone()));
    std::fs::write(&req, queue_req.to_string()).unwrap();
    let out = run(
        &config,
        &[
            "workspace",
            "--config",
            config.to_str().unwrap(),
            "--request",
            req.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(q, normalize(serde_json::from_slice(&out.stdout).unwrap()));
    let corrupt = queue(&["DEMO-1"]);
    assert_eq!(corrupt["rows"][0]["priority"], 1);
    assert_eq!(corrupt["rows"][0]["state"], "unknown");
    assert_eq!(corrupt["rows"][0]["evidence"]["source_state"], "invalid");
    assert!(corrupt["rows"][0]["evidence"]["source_sha256"].is_null());
    let top = queue(&[
        "DEMO-14", "DEMO-10", "DEMO-11", "DEMO-12", "DEMO-13", "DEMO-404", "DEMO-405",
    ]);
    assert_eq!(top["candidate_count"], 7);
    assert_eq!(top["omitted_count"], 2);
    assert_eq!(top["rows"][2]["link"]["story"], "DEMO-404");
    assert_eq!(top["rows"][2]["state"], "missing");
    assert_eq!(top["rows"][2]["evidence"]["source_state"], "missing");
    assert!(top["rows"][2]["evidence"]["source_sha256"].is_null());
    assert!(!state.join("work/DEMO-404").exists());
    progress["sessions"][0]["last_seen_at"] = json!("2099-01-01T00:00:00Z");
    save(
        &state,
        "work/DEMO-13/work.json",
        &serde_json::to_vec(&progress).unwrap(),
    );
    let unknown = queue(&["DEMO-13"]);
    assert_eq!(unknown["rows"][0]["state"], "unknown");
    assert!(unknown["rows"][0]["evidence"]["local_session_last_recorded_at"].is_null());
    for bad in [json!([]), json!(["DEMO-01"]), json!(vec!["DEMO-1"; 17])] {
        assert_eq!(call_queue(bad.clone())["isError"], true);
        assert_eq!(
            http(port, token, json!({"action":"today_queue","keys":bad}))
                .await
                .0,
            400
        );
    }
    assert_eq!(
        http(
            port,
            token,
            json!({"action":"today_queue","keys":["DEMO-10"],"confirmed":true})
        )
        .await
        .0,
        422
    );
    assert!(
        !run(
            &config,
            &[
                "work",
                "--config",
                config.to_str().unwrap(),
                "today-queue",
                "DEMO-01"
            ]
        )
        .status
        .success()
    );
    // Restore fixture and verify operation never changed the source or ancillary files.
    std::fs::write(&work_path, &saved).unwrap();
    assert_eq!(http(port, token, args).await, (200, direct));
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
    assert_eq!(std::fs::read(&work_path).unwrap(), saved);
    assert_eq!(
        std::fs::read(state.join("work/DEMO-1/plan.md")).unwrap(),
        b"SECRET-PLAN"
    );
    assert_eq!(
        std::fs::read(state.join("work/DEMO-1/events.jsonl")).unwrap(),
        b"SECRET-EVENT"
    );
    assert!(!state.join("work/DEMO-1/.work.lock").exists());
    assert!(
        !root.join("git-probe.log").exists(),
        "read model unexpectedly spawned Git"
    );
}

fn snapshot(state: &Path, cfg: &TedConfig) -> Value {
    normalize(
        serde_json::to_value(ted::work_read_model::read(cfg, state, "DEMO-1").unwrap()).unwrap(),
    )
}

#[test]
fn bounded_projection_does_not_infer_scope_or_follow_links() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let cfg = TedConfig::parse(&config_text(12345)).unwrap();
    let state = root.join("state");
    let mut w = fixture();
    let row = w["packages"][0].clone();
    w["packages"] = json!(vec![row; 129]);
    install(&state, &w);
    let model = snapshot(&state, &cfg);
    assert_eq!(model["data"]["package_count"], 129);
    assert_eq!(model["data"]["package_coverage"], "oversized");
    assert!(model["data"]["packages"].as_array().unwrap().is_empty());
    assert!(model["data"]["sessions"][0]["package"].is_null());
    save(
        &state,
        "work/DEMO-1/work.json",
        &vec![b'x'; 4 * 1024 * 1024 + 1],
    );
    let model = snapshot(&state, &cfg);
    assert_eq!(model["source"]["state"], "oversized");
    assert!(model["data"].is_null());
    let path = state.join("work/DEMO-1/work.json");
    let other = root.join("foreign.json");
    std::fs::write(&other, serde_json::to_vec(&fixture()).unwrap()).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::hard_link(&other, &path).unwrap();
    let model = snapshot(&state, &cfg);
    assert_eq!(model["source"]["state"], "unavailable");
    assert!(model["data"].is_null());
    std::fs::remove_file(&path).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&other, &path).unwrap();
        let model = snapshot(&state, &cfg);
        assert_eq!(model["source"]["state"], "unavailable");
        assert!(model["data"].is_null());
    }
}

#[test]
fn duplicate_records_and_unconfigured_identifiers_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let cfg = TedConfig::parse(&config_text(12345)).unwrap();
    let mut w = fixture();
    let duplicate = w["packages"][0].clone();
    w["packages"].as_array_mut().unwrap().push(duplicate);
    let session = w["sessions"][0].clone();
    w["sessions"].as_array_mut().unwrap().push(session);
    w["analysis"]["same_session_approval"] = w["analysis"]["approval"].clone();
    install(temp.path(), &w);
    let model = snapshot(temp.path(), &cfg);
    assert_eq!(model["data"]["analysis"]["state"], "ambiguous");
    assert!(model["data"]["analysis"]["approval_revision"].is_null());
    for i in [0, 2] {
        let p = &model["data"]["packages"][i];
        assert!(
            p["id"].is_null()
                && p["repository"].is_null()
                && p["child"].is_null()
                && p["branch"].is_null()
        );
        assert_eq!(p["binding"], "ambiguous");
    }
    for i in [0, 1] {
        assert_eq!(model["data"]["sessions"][i]["record_state"], "unknown");
        assert!(model["data"]["sessions"][i]["record_id"].is_null());
    }
    let mut w = fixture();
    w["packages"][0]["repo"] = json!("SECRET-UNCONFIGURED-SERVICE");
    w["packages"][0]["branch"] = json!("unsafe\\SECRET-PATH");
    w["packages"][0]["status"] = json!("SECRET-BAD-STATUS");
    install(temp.path(), &w);
    let model = snapshot(temp.path(), &cfg);
    assert_bounded_local(&model);
    let p = &model["data"]["packages"][0];
    assert_eq!(p["binding"], "mismatch");
    assert!(
        p["service"].is_null()
            && p["repository"].is_null()
            && p["branch"].is_null()
            && p["status_recorded"].is_null()
    );
}

#[cfg(any(unix, windows))]
#[test]
fn exact_issue_directory_link_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let cfg = TedConfig::parse(&config_text(12345)).unwrap();
    // Use the ordinary temp path for native cmd /C mklink, not a Windows
    // extended-length path; existing target dir creation does not need admin.
    let root = temp.path();
    let outside = root.join("outside");
    let state = root.join("state");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(
        outside.join("work.json"),
        serde_json::to_vec(&fixture()).unwrap(),
    )
    .unwrap();
    let link = state.join("work").join("DEMO-1");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // cmd treats a forward slash as a switch even when it occurs inside
        // a path. Use native separators, as the existing Windows search
        // junction fixture does. This is test-only, with no caller input.
        let result = Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(outside.to_string_lossy().replace('/', "\\"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "junction fixture: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_ne!(
            std::fs::symlink_metadata(&link).unwrap().file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
            0,
            "fixture must be a real native reparse point"
        );
    }
    // Prove the fixture really aliases the external work record before the
    // guarded reader refuses it. A nonexistent/misconstructed link must fail.
    assert_eq!(
        std::fs::read(link.join("work.json")).unwrap(),
        std::fs::read(outside.join("work.json")).unwrap()
    );
    let model = snapshot(&state, &cfg);
    assert_eq!(model["source"]["state"], "unavailable");
    assert_eq!(model["source"]["bytes_read"], 0);
    assert!(model["data"].is_null());
    #[cfg(unix)]
    std::fs::remove_file(&link).unwrap();
    #[cfg(windows)]
    std::fs::remove_dir(&link).unwrap();
    assert!(outside.join("work.json").is_file());
}

#[test]
fn enabled_development_mapping_must_match_explicit_release_repository() {
    let temp = tempfile::tempdir().unwrap();
    let mut cfg = TedConfig::parse(&config_text(12345)).unwrap();
    install(temp.path(), &fixture());
    cfg.jira.development.enabled = true;
    cfg.jira.development.project = "DEMO".into();
    let absent = snapshot(temp.path(), &cfg);
    assert_eq!(absent["data"]["packages"][0]["binding"], "mismatch");
    assert!(absent["data"]["packages"][0]["repository"].is_null());
    cfg.jira.development.services.insert(
        "alpha".into(),
        ted::development_preflight::ServiceMapping {
            repo: "CORE/beta".into(),
            service_value: json!({"id":"1"}),
            content_type_id: "2".into(),
            additional_fields: Default::default(),
        },
    );
    let mismatch = snapshot(temp.path(), &cfg);
    assert_eq!(mismatch["data"]["packages"][0]["binding"], "mismatch");
    assert!(mismatch["data"]["packages"][0]["repository"].is_null());
    cfg.jira.development.services.get_mut("alpha").unwrap().repo = "CORE/alpha".into();
    let exact = snapshot(temp.path(), &cfg);
    assert_eq!(exact["data"]["packages"][0]["binding"], "current_recorded");
    assert_eq!(exact["data"]["packages"][0]["repository"], "CORE/alpha");
}
