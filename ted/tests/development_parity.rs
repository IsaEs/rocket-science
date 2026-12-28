//! Synthetic actual TED CLI/MCP/authenticated HTTP, no company endpoints.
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

fn run(config: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(args)
        .current_dir(config.parent().unwrap())
        .env("TED_TOOLS_LOG_DIR", config.parent().unwrap().join("logs"))
        .output()
        .unwrap()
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
fn mcp(config: &Path, name: &str, args: Value) -> Result<Value, String> {
    let response = rpc(
        config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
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

fn cli(config: &Path, apply: bool, revision: &str, confirmed: bool) -> std::process::Output {
    let mut args = vec![
        "work",
        "--config",
        config.to_str().unwrap(),
        if apply {
            "development-apply"
        } else {
            "development-preflight"
        },
        "DEMO-1",
        "--environment",
        "test",
        "--service",
        "alpha",
    ];
    if apply {
        args.extend(["--selected-service", "alpha", "--revision", revision]);
        if confirmed {
            args.push("--confirmed");
        }
    }
    run(config, &args)
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exact_development_preview_parity_and_shared_native_proof() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let state = root.join("state");
    let workdir = state.join("work/DEMO-1");
    std::fs::create_dir_all(&workdir).unwrap();
    let draft = json!({"problem":"fixture","requirements":"fixture","acceptance_criteria":"fixture","assumptions":"","open_questions":"","decisions_risks":""});
    let record = json!({"key":"DEMO-1","analysis":{"revision":1,"draft":draft,"updated_at":null,"approval":{"revision":1,"draft":draft,"reviewed_at":"2026-12-15T09:00:00Z","accepted_questions":true,"question_reason":""}}});
    std::fs::write(workdir.join("work.json"), record.to_string()).unwrap();
    let radar = root.join(format!("development-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args([
                "--edition=2021",
                "tests/fixtures/development-radar.rs",
                "-o"
            ])
            .arg(&radar)
            .status()
            .unwrap()
            .success()
    );
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = root.join("ted.toml");
    let raw = format!(
        r#"version=1
[radar]
executable={}
no_daemon=true
[daemon]
port={port}
state_dir="state"
[worklog]
auto_send=false
notify=false
run_at="23:59"
[workflows]
directory="workflows"
runner=false
[deploy]
enabled=false
repos=["BT/alpha"]
[[deploy.environments]]
name="test"
jql="project = DEMO"
auto=false
[jenkins]
enabled=false
[pr_gate]
enabled=false
[update]
enabled=false
[releases.repos]
alpha="BT/alpha"
[jira.development]
enabled=true
service_field="customfield_1"
content_type_field="customfield_2"
[jira.development.services.alpha]
service_match={{id="10"}}
content_type_match={{id="20"}}
deployment_service="Alpha"
create_fields={{customfield_1={{id="10"}},customfield_2={{id="20"}}}}
[jira.development.services.alpha.live.test]
key="alpha-test"
kind="branch"
"#,
        serde_json::to_string(&radar.to_string_lossy()).unwrap()
    );
    std::fs::write(&config, &raw).unwrap();
    let out = cli(&config, false, "", false);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let preview: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(preview["local_authority_ready"], false);
    let denied = cli(&config, true, preview["revision"].as_str().unwrap(), true);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("authority not enrolled"));
    // Simulate operator enrollment on this isolated synthetic fixture only.
    let site = "http://127.0.0.1:1/rest/api/2";
    let fp = ted::development::authority_fingerprint(&state, site, "DEMO").unwrap();
    let raw = format!(
        "{raw}\n[jira.development.authority]\nsingle_writer=true\nsite='{}'\nproject='DEMO'\nfingerprint='{}'\n",
        site, fp
    );
    std::fs::write(&config, &raw).unwrap();
    let out = cli(&config, false, "", false);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let preview: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(preview["local_authority_ready"], true);
    assert_eq!(preview["rows"][0]["baseline_sha"], "a".repeat(40));
    assert_eq!(preview["rows"][0]["target_branch"], "epic/DEMO-9_test");
    let args = json!({"key":"DEMO-1","environment":"test","services":["alpha"]});
    assert_eq!(
        mcp(&config, "ted_workspace_development_preflight", args.clone()).unwrap(),
        preview
    );
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&raw).unwrap(),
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
    let mut pre = args.clone();
    pre["action"] = json!("development_preflight");
    assert_eq!(http(port, "bad", pre.clone()).await.0, 401);
    assert_eq!(http(port, token, pre.clone()).await, (200, preview.clone()));
    let revision = preview["revision"].as_str().unwrap();
    assert!(!cli(&config, true, revision, false).status.success());
    assert!(!cli(&config, true, &"0".repeat(64), true).status.success());
    let mut apply = args;
    apply["action"] = json!("development_apply");
    apply["service"] = json!("alpha");
    apply["confirmed"] = json!(false);
    apply["revision"] = json!(revision);
    assert_ne!(http(port, token, apply.clone()).await.0, 200);
    assert!(!root.join("attempted").exists());
    apply["confirmed"] = json!(true);
    let (status, error) = http(port, token, apply.clone()).await;
    assert_ne!(status, 200);
    assert!(
        error.to_string().contains("human approval proof"),
        "{error}"
    );
    apply["proof"] = json!("00000000000000000000000000000000");
    assert_ne!(http(port, token, apply.clone()).await.0, 200);
    assert!(!root.join("attempted").exists());
    let mut ma = apply.clone();
    ma.as_object_mut().unwrap().remove("action");
    let error = mcp(&config, "ted_workspace_development_apply", ma.clone()).unwrap_err();
    assert!(error.contains("human approval proof"), "{error}");
    let error = cli(&config, true, revision, true);
    assert!(!error.status.success());
    assert!(String::from_utf8_lossy(&error.stderr).contains("human approval proof"));
    assert_eq!(preview["local_authority_ready"], true);
    assert_eq!(preview["human_approval_required"], true);
    assert!(!root.join("attempted").exists());
    assert_eq!(
        std::fs::read_to_string(workdir.join("work.json")).unwrap(),
        record.to_string()
    );
    // The daemon runs in this test process, so only this synthetic test can
    // mint the same shared proof that the trusted desktop IPC would mint.
    let cfg = TedConfig::parse(&raw).unwrap();
    let (binding, summary) = ted::development::approval_prepare(
        &cfg,
        &root,
        &state,
        "DEMO-1",
        "test",
        &["alpha".into()],
        "alpha",
        revision,
    )
    .await
    .unwrap();
    assert!(summary.contains("POST /issue"));
    let proof = ted::approval_proof::mint(binding).unwrap();
    ma["proof"] = json!(proof);
    assert!(mcp(&config, "ted_workspace_development_apply", ma).is_err());
    assert!(!root.join("attempted").exists());
    apply["proof"] = json!(proof);
    apply["confirmed"] = json!(false);
    let (status, response) = http(port, token, apply.clone()).await;
    assert_eq!(status, 200, "{response}");
    assert_eq!(response["task"], "DEMO-2");
    assert!(!response.to_string().contains(&proof));
    assert_ne!(http(port, token, apply).await.0, 200);
    assert_eq!(
        std::fs::read_to_string(root.join("attempted"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}
