//! Actual TED CLI/MCP/authenticated HTTP over a disposable synthetic Radar.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Duration,
};
use ted::{
    analysis_work::draft_digest,
    config::TedConfig,
    daemon::{self, Options},
    work::Work,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn run(config: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(args)
        .current_dir(config.parent().unwrap())
        .env("TED_TOOLS_LOG_DIR", config.parent().unwrap().join("logs"))
        .output()
        .unwrap()
}
fn mcp(config: &Path, name: &str, args: Value) -> Result<Value, String> {
    let mut p = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["mcp", "--config", config.to_str().unwrap()])
        .current_dir(config.parent().unwrap())
        .env("TED_TOOLS_LOG_DIR", config.parent().unwrap().join("logs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(p.stdin.take().unwrap(),"{}",json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap();
    let out = p.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let response: Value = serde_json::from_slice(&out.stdout).unwrap();
    let result = &response["result"];
    let text = result["content"][0]["text"].as_str().unwrap();
    if result["isError"] == true {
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
    let req = format!(
        "POST /api/workspace HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
        data.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut response = String::new();
    tokio::time::timeout(
        Duration::from_secs(30),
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
struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    config: PathBuf,
    work_path: PathBuf,
    raw: String,
    port: u16,
    args: Value,
}
impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let workdir = root.join("state/work/DEMO-1");
        std::fs::create_dir_all(&workdir).unwrap();
        let work_path = workdir.join("work.json");
        let draft = json!({"problem":"fixture","requirements":"fixture","acceptance_criteria":"fixture","assumptions":"","open_questions":"","decisions_risks":""});
        let record = json!({"key":"DEMO-1","package_binding_revision":3,
            "packages":[{"id":"p1","repo":"BT/alpha","title":"Alpha task","status":"todo"},
                {"id":"p2","repo":"BT/beta","title":"Beta task","status":"todo","subtask":"DEMO-2","branch":"feature/DEMO-2"}],
            "analysis":{"revision":2,"draft":draft,"updated_at":null,
              "approval":{"revision":2,"draft":draft,"reviewed_at":"2026-12-15T09:00:00Z","accepted_questions":true,"question_reason":""}}});
        std::fs::write(&work_path, record.to_string()).unwrap();
        let work: Work = serde_json::from_value(record).unwrap();
        let args = json!({"key":"DEMO-1","services":["alpha","beta"],"expected_revision":2,
            "expected_draft_digest":draft_digest(work.analysis.as_ref().unwrap()),"expected_binding":work.package_binding_digest()});
        let radar = root.join(format!(
            "development-preflight-radar{}",
            std::env::consts::EXE_SUFFIX
        ));
        assert!(
            Command::new("rustc")
                .args([
                    "--edition=2021",
                    "tests/fixtures/development-preflight-radar.rs",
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
[jenkins]
enabled=false
[pr_gate]
enabled=false
[update]
enabled=false
[releases.repos]
alpha="BT/alpha"
beta="BT/beta"
[jira.development]
enabled=true
site="http://127.0.0.1:1/rest/api/2"
project="DEMO"
issue_type="Development Task"
issue_type_id="101"
service_field="customfield_1"
content_type_field="customfield_2"
[jira.development.services.alpha]
repo="BT/alpha"
service_value={{id="10"}}
content_type_id="20"
additional_fields={{customfield_3=false}}
[jira.development.services.beta]
repo="BT/beta"
service_value={{id="11"}}
content_type_id="21"
"#,
            serde_json::to_string(&radar.to_string_lossy()).unwrap()
        );
        std::fs::write(&config, &raw).unwrap();
        Self {
            _temp: tmp,
            root,
            config,
            work_path,
            raw,
            port,
            args,
        }
    }
    fn cli(&self, args: &Value) -> Output {
        let mut cli = vec![
            "work",
            "--config",
            self.config.to_str().unwrap(),
            "--cwd",
            self.root.to_str().unwrap(),
            "development-preflight",
            args["key"].as_str().unwrap(),
            "--expected-revision",
        ];
        let rev = args["expected_revision"].as_u64().unwrap().to_string();
        cli.push(&rev);
        cli.extend([
            "--expected-draft-digest",
            args["expected_draft_digest"].as_str().unwrap(),
            "--expected-binding",
            args["expected_binding"].as_str().unwrap(),
        ]);
        for s in args["services"].as_array().unwrap() {
            cli.extend(["--service", s.as_str().unwrap()]);
        }
        run(&self.config, &cli)
    }
    fn calls(&self) -> String {
        std::fs::read_to_string(self.root.join("development-calls")).unwrap_or_default()
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn exact_read_only_plan_across_cli_mcp_http_and_legacy_denied() {
    let f = Fixture::new();
    let before = std::fs::read(&f.work_path).unwrap();
    let out = f.cli(&f.args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["apply_supported"], false);
    assert_eq!(plan["write_authorized"], false);
    assert_eq!(plan["package_binding_revision"], 3);
    assert_eq!(plan["services"][0]["action"], "missing_child_preview_only");
    assert_eq!(
        plan["services"][0]["creation_preview"]["body"]["fields"]["customfield_2"],
        json!({"id":"20"})
    );
    assert_eq!(plan["services"][1]["action"], "reuse_existing_child");
    assert_eq!(plan["services"][1]["child"], "DEMO-2");
    assert_eq!(plan["services"][1]["local_binding_matches"], true);
    assert_eq!(plan["services"][1]["creation_preview"], Value::Null);
    assert_eq!(
        mcp(
            &f.config,
            "ted_workspace_development_preflight",
            f.args.clone()
        )
        .unwrap(),
        plan
    );
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&f.raw).unwrap(),
            config_path: f.config.clone(),
            radar_cwd: f.root.clone(),
            state_dir: f.root.join("state"),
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
    let mut request = f.args.clone();
    request["action"] = json!("development_preflight");
    assert_eq!(http(f.port, "bad", request.clone()).await.0, 401);
    assert_eq!(http(f.port, token, request.clone()).await, (200, plan));
    request["confirmed"] = json!(true);
    assert_ne!(http(f.port, token, request).await.0, 200);
    let _ = stop_tx.send(());
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let calls = f.calls();
    assert_eq!(
        calls.lines().filter(|s| *s == "create --dry-run").count(),
        3
    );
    let denied = run(
        &f.config,
        &[
            "work",
            "--config",
            f.config.to_str().unwrap(),
            "subtasks",
            "DEMO-1",
            "--approve",
        ],
    );
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("development-preflight"));
    assert_eq!(std::fs::read(&f.work_path).unwrap(), before);
    assert_eq!(f.calls(), calls);
    assert!(!f.root.join("unexpected-jira-write").exists());
}
#[test]
fn stale_local_and_invalid_selection_deny_before_radar_and_remote_mismatch_denies() {
    let f = Fixture::new();
    let before = std::fs::read(&f.work_path).unwrap();
    for (field, value) in [
        ("expected_revision", json!(3)),
        ("expected_binding", json!("bogus")),
        ("expected_draft_digest", json!("bogus")),
        ("services", json!(["alpha", "alpha"])),
        ("services", json!(["unconfigured"])),
        ("key", json!("OTHER-1")),
    ] {
        let mut args = f.args.clone();
        args[field] = value;
        assert!(!f.cli(&args).status.success(), "{field}");
        assert!(f.calls().is_empty(), "{field}");
    }
    for scenario in [
        "site",
        "stale",
        "duplicate_child",
        "duplicate_service",
        "wrong_parent",
        "wrong_self",
        "parent_changed",
        "context_changed",
        "unknown_service",
        "wrong_content",
        "old_radar",
        "bad_option",
        "required",
    ] {
        std::fs::write(f.root.join("scenario"), scenario).unwrap();
        let out = f.cli(&f.args);
        assert!(
            !out.status.success(),
            "{scenario}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(!f.root.join("unexpected-jira-write").exists());
    }
    // A concurrent local file edit must invalidate the result, even if the
    // semantic snapshot digest still matches (whitespace only).
    std::fs::write(f.root.join("scenario"), "local_changed").unwrap();
    let out = f.cli(&f.args);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Local work snapshot changed"));
    let mut changed = before.clone();
    changed.push(b' ');
    assert_eq!(std::fs::read(&f.work_path).unwrap(), changed);
    // Restore only the synthetic fixture, not an actual user work record.
    std::fs::write(&f.work_path, &before).unwrap();
    assert_eq!(std::fs::read(&f.work_path).unwrap(), before);
}

#[test]
fn explicit_mapping_rejects_duplicate_repo_or_service_value() {
    let f = Fixture::new();
    let duplicate_service = f
        .raw
        .replace("service_value={id=\"11\"}", "service_value={id=\"10\"}");
    assert!(
        TedConfig::parse(&duplicate_service)
            .unwrap()
            .validate()
            .is_err()
    );
    let duplicate_repo = f.raw.replace("BT/beta", "BT/alpha");
    assert!(
        TedConfig::parse(&duplicate_repo)
            .unwrap()
            .validate()
            .is_err()
    );
    let invalid_option = f
        .raw
        .replace("content_type_id=\"20\"", "content_type_id=\"not-an-id\"");
    assert!(
        TedConfig::parse(&invalid_option)
            .unwrap()
            .validate()
            .is_err()
    );
}
