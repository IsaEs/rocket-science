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
            "packages":[{"id":"p1","repo":"alpha-app","title":"Alpha task","status":"todo"},
                {"id":"p2","repo":"beta-app","title":"Beta task","status":"todo","subtask":"DEMO-2","branch":"feature/DEMO-2"}],
            "analysis":{"revision":2,"draft":draft,"updated_at":null,
              "approval":{"revision":2,"draft":draft,"reviewed_at":"2026-12-15T09:00:00Z","accepted_questions":true,"question_reason":""}}});
        std::fs::write(&work_path, record.to_string()).unwrap();
        let work: Work = serde_json::from_value(record).unwrap();
        let args = json!({"key":"DEMO-1","services":["alpha-app","beta-app"],"expected_revision":2,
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
alpha-app="BT/alpha"
beta-app="BT/beta"
[jira.development]
enabled=true
site="http://127.0.0.1:1/rest/api/2"
project="DEMO"
issue_type="Development Task"
issue_type_id="101"
service_field="customfield_1"
content_type_field="customfield_2"
[jira.development.services.alpha-app]
repo="BT/alpha"
service_value={{id="10"}}
content_type_id="20"
additional_fields={{customfield_3=false}}
[jira.development.services.beta-app]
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
        if args["require_complete_scope"] == true {
            cli.push("--require-complete-scope");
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
    assert_eq!(
        plan["scope_coverage"],
        json!({"require_complete_scope":false,
        "recorded_service_count":2,"selected_service_count":2,"unselected_services":[],
        "planning_only_package_count":0,"complete_recorded_scope":true,"unrepresented_jira_development_services":[],"jira_development_scope_reconciled":true})
    );
    assert_eq!(plan["inventory"]["parent_type_id_verified"], false);
    assert_eq!(plan["services"][0]["service"], "alpha-app");
    assert_eq!(plan["services"][0]["repo"], "BT/alpha");
    assert_eq!(plan["services"][0]["action"], "missing_child_preview_only");
    assert_eq!(
        plan["services"][0]["creation_preview"]["body"]["fields"]["customfield_2"],
        json!({"id":"20"})
    );
    assert_eq!(plan["services"][1]["service"], "beta-app");
    assert_eq!(plan["services"][1]["repo"], "BT/beta");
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
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn complete_scope_and_parent_identity_parity_without_writes() {
    let f = Fixture::new();
    let raw = f.raw.replace(
        "issue_type_id=\"101\"",
        "issue_type_id=\"101\"\nparent_type_ids={Story=\"1\",Bug=\"2\"}",
    );
    let raw = raw.replace(
        "[jira.development]",
        "gamma-app=\"BT/gamma\"\n[jira.development]",
    ) + "[jira.development.services.gamma-app]\nrepo=\"BT/gamma\"\nservice_value={id=\"12\"}\ncontent_type_id=\"22\"\n";
    std::fs::write(&f.config, &raw).unwrap();
    let before = std::fs::read(&f.work_path).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&raw).unwrap(),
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
    let mut strict = f.args.clone();
    strict["require_complete_scope"] = json!(true);
    let mut omitted = strict.clone();
    omitted["services"] = json!(["beta-app"]);
    let send = |a: &Value| {
        let mut a = a.clone();
        a["action"] = json!("development_preflight");
        a
    };
    let name = "ted_workspace_development_preflight";
    assert!(!f.cli(&omitted).status.success());
    assert!(mcp(&f.config, name, omitted.clone()).is_err());
    assert_ne!(http(f.port, token, send(&omitted)).await.0, 200);
    for selection in [
        json!(["alpha-app", "alpha-app"]),
        json!(["alpha-app", "BETA-APP"]),
        json!(["alpha-app", "unconfigured"]),
    ] {
        let mut invalid = strict.clone();
        invalid["services"] = selection;
        assert!(!f.cli(&invalid).status.success());
        assert!(mcp(&f.config, name, invalid.clone()).is_err());
        assert_ne!(http(f.port, token, send(&invalid)).await.0, 200);
    }
    assert!(
        f.calls().is_empty(),
        "omitted strict scope must not call Radar"
    );
    // An intentional partial plan remains compatible and explicitly incomplete.
    omitted["require_complete_scope"] = json!(false);
    let out = f.cli(&omitted);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let partial: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        partial["scope_coverage"],
        json!({"require_complete_scope":false,
        "recorded_service_count":2,"selected_service_count":1,"unselected_services":["alpha-app"],
        "planning_only_package_count":0,"complete_recorded_scope":false,"unrepresented_jira_development_services":[],"jira_development_scope_reconciled":true})
    );
    assert_eq!(mcp(&f.config, name, omitted.clone()).unwrap(), partial);
    assert_eq!(http(f.port, token, send(&omitted)).await, (200, partial));
    let out = f.cli(&strict);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let full: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(full["scope_coverage"]["complete_recorded_scope"], true);
    assert_eq!(full["scope_coverage"]["require_complete_scope"], true);
    assert_eq!(full["inventory"]["parent_type_id_verified"], true);
    assert_eq!(mcp(&f.config, name, strict.clone()).unwrap(), full);
    assert_eq!(http(f.port, token, send(&strict)).await, (200, full));
    // Same display name but mismatched configured ID is never accepted.
    std::fs::write(f.root.join("scenario"), "wrong_parent_type_id").unwrap();
    assert!(!f.cli(&strict).status.success());
    assert!(mcp(&f.config, name, strict.clone()).is_err());
    assert_ne!(http(f.port, token, send(&strict)).await.0, 200);
    // Existing configured Jira child with no local package is an explicit
    // reconciliation problem, not evidence of a complete story scope.
    std::fs::write(f.root.join("scenario"), "remote_unrepresented").unwrap();
    let old_calls = f.calls();
    assert!(!f.cli(&strict).status.success());
    assert!(mcp(&f.config, name, strict.clone()).is_err());
    assert_ne!(http(f.port, token, send(&strict)).await.0, 200);
    assert!(!f.calls()[old_calls.len()..].contains("create --dry-run"));
    let out = f.cli(&omitted);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let remote_partial: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        remote_partial["scope_coverage"]["unrepresented_jira_development_services"],
        json!(["gamma-app"])
    );
    assert_eq!(
        remote_partial["scope_coverage"]["jira_development_scope_reconciled"],
        false
    );
    assert_eq!(
        mcp(&f.config, name, omitted.clone()).unwrap(),
        remote_partial
    );
    assert_eq!(
        http(f.port, token, send(&omitted)).await,
        (200, remote_partial)
    );
    std::fs::remove_file(f.root.join("scenario")).unwrap();
    let calls = f.calls();
    let original: Value = serde_json::from_slice(&before).unwrap();
    for extra in [
        json!({"id":"p3","title":"Unresolved planning row","status":"todo"}),
        json!({"id":"p3","repo":"alpha-app","title":"Duplicate service","status":"todo"}),
        json!({"id":"p3","repo":"ALPHA-APP","title":"Case mismatch","status":"todo"}),
        json!({"id":"p3","repo":"unconfigured","title":"Unknown service","status":"todo"}),
    ] {
        let mut changed = original.clone();
        changed["packages"].as_array_mut().unwrap().push(extra);
        let w: Work = serde_json::from_value(changed.clone()).unwrap();
        let mut request = strict.clone();
        request["expected_binding"] = json!(w.package_binding_digest());
        let bytes = serde_json::to_vec(&changed).unwrap();
        std::fs::write(&f.work_path, &bytes).unwrap();
        assert!(!f.cli(&request).status.success());
        assert!(mcp(&f.config, name, request.clone()).is_err());
        assert_ne!(http(f.port, token, send(&request)).await.0, 200);
        assert_eq!(f.calls(), calls, "invalid local scope cannot contact Radar");
        assert_eq!(std::fs::read(&f.work_path).unwrap(), bytes);
    }
    let mut planning = original.clone();
    planning["packages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"p3","title":"Unresolved planning row","status":"todo"}));
    let w: Work = serde_json::from_value(planning.clone()).unwrap();
    let mut advisory = omitted.clone();
    advisory["expected_binding"] = json!(w.package_binding_digest());
    std::fs::write(&f.work_path, serde_json::to_vec(&planning).unwrap()).unwrap();
    let out = f.cli(&advisory);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let partial: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(partial["scope_coverage"]["planning_only_package_count"], 1);
    assert_eq!(partial["scope_coverage"]["complete_recorded_scope"], false);
    assert_eq!(mcp(&f.config, name, advisory.clone()).unwrap(), partial);
    assert_eq!(http(f.port, token, send(&advisory)).await, (200, partial));
    std::fs::write(&f.work_path, &before).unwrap();
    assert!(!f.root.join("unexpected-jira-write").exists());
    let _ = stop_tx.send(());
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[test]
fn all_sixteen_recorded_services_are_supported_but_seventeen_rejected() {
    let f = Fixture::new();
    let mut record: Value = serde_json::from_slice(&std::fs::read(&f.work_path).unwrap()).unwrap();
    let mut raw = f.raw.clone();
    let mut more_repos = String::new();
    let mut extra_mappings = String::new();
    let mut args = f.args.clone();
    for i in 3..=16 {
        let name = if i > 13 {
            format!("library-{i}")
        } else {
            format!("service-{i}")
        };
        more_repos.push_str(&format!("{name}=\"BT/{name}\"\n"));
        extra_mappings.push_str(&format!("[jira.development.services.{name}]\nrepo=\"BT/{name}\"\nservice_value={{id=\"{}\"}}\ncontent_type_id=\"{}\"\n",100+i,200+i));
        record["packages"].as_array_mut().unwrap().push(json!({"id":format!("p{i}"),"repo":name,"title":format!("Task {i}"),"status":"todo","subtask":format!("DEMO-{i}"),"branch":format!("feature/DEMO-{i}")}));
        args["services"].as_array_mut().unwrap().push(json!(name));
    }
    raw = raw.replace(
        "[jira.development]",
        &format!("{more_repos}[jira.development]"),
    );
    raw.push_str(&extra_mappings);
    std::fs::write(&f.config, &raw).unwrap();
    let w: Work = serde_json::from_value(record.clone()).unwrap();
    args["expected_binding"] = json!(w.package_binding_digest());
    args["require_complete_scope"] = json!(true);
    let bytes = serde_json::to_vec(&record).unwrap();
    std::fs::write(&f.work_path, &bytes).unwrap();
    std::fs::write(f.root.join("scenario"), "large_scope").unwrap();
    let out = f.cli(&args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["scope_coverage"]["recorded_service_count"], 16);
    assert_eq!(plan["scope_coverage"]["complete_recorded_scope"], true);
    assert_eq!(plan["services"].as_array().unwrap().len(), 16);
    assert_eq!(
        plan["services"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["action"] == "reuse_existing_child")
            .count(),
        15
    );
    let calls = f.calls();
    args["services"]
        .as_array_mut()
        .unwrap()
        .push(json!("service-17"));
    assert!(!f.cli(&args).status.success());
    assert_eq!(f.calls(), calls);
    assert_eq!(std::fs::read(&f.work_path).unwrap(), bytes);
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
        ("services", json!(["alpha-app", "alpha-app"])),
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
    for mapping in [
        "{Story=\"1\"}",
        "{Story=\"1\",Bug=\"1\"}",
        "{Story=\"101\",Bug=\"2\"}",
        "{Story=\"01\",Bug=\"2\"}",
    ] {
        let raw = f.raw.replace(
            "issue_type_id=\"101\"",
            &format!("issue_type_id=\"101\"\nparent_type_ids={mapping}"),
        );
        assert!(
            TedConfig::parse(&raw).unwrap().validate().is_err(),
            "{mapping}"
        );
    }
}

// One approved work record must satisfy both independently guarded operations,
// even when the Pist key is deliberately different from the Bitbucket slug.
#[test]
fn same_approved_package_preflight_and_live_proof_use_exact_pist_key() {
    let f = Fixture::new();
    let mut work: Work = serde_json::from_slice(&std::fs::read(&f.work_path).unwrap()).unwrap();
    work.packages.retain(|p| p.id == "p2");
    assert!(work.development_ready());
    let record = serde_json::to_vec(&work).unwrap();
    std::fs::write(&f.work_path, &record).unwrap();
    let mut args = f.args.clone();
    args["services"] = json!(["beta-app"]);
    args["expected_binding"] = json!(work.package_binding_digest());

    let real_git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|p| p.join(format!("git{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file())
        .expect("Git test dependency");
    let git = |cwd: &Path, argv: &[&str]| {
        let mut command = Command::new(&real_git);
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                command.env_remove(key);
            }
        }
        let output = command
            .current_dir(cwd)
            .args(argv)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env(
                "GIT_CONFIG_SYSTEM",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{argv:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    // The preflight fixture owns a canonical root for no-follow record
    // checks; on Windows that includes a verbatim \?\ prefix. Git for
    // Windows/MSYS rejects that syntax in repository arguments. Use the
    // ordinary absolute TempDir path for the Git fixture/transport only,
    // as package_live_proof.rs does, and verify both identify the same root.
    let git_root = f._temp.path();
    assert!(git_root.is_absolute());
    assert_eq!(git_root.canonicalize().unwrap(), f.root);
    let origin = git_root.join("remote.git");
    let seed = git_root.join("seed");
    let clone = git_root.join("repos/beta-app");
    std::fs::create_dir_all(&seed).unwrap();
    std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
    git(
        git_root,
        &["init", "--bare", "-b", "main", origin.to_str().unwrap()],
    );
    git(&seed, &["init", "-b", "main"]);
    git(&seed, &["config", "user.name", "fixture"]);
    git(&seed, &["config", "user.email", "fixture@example.invalid"]);
    std::fs::write(seed.join("fixture"), "fixture").unwrap();
    git(&seed, &["add", "fixture"]);
    git(&seed, &["commit", "-qm", "fixture"]);
    let expected = git(&seed, &["rev-parse", "HEAD"]);
    git(&seed, &["branch", "release/live"]);
    git(&seed, &["checkout", "-b", "epic/DEMO-99_dev"]);
    std::fs::write(seed.join("epic-fixture"), "epic-only").unwrap();
    git(&seed, &["add", "epic-fixture"]);
    git(&seed, &["commit", "-qm", "epic fixture"]);
    let epic_sha = git(&seed, &["rev-parse", "HEAD"]);
    git(&seed, &["checkout", "main"]);
    git(
        &seed,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(
        &seed,
        &["push", "origin", "main", "release/live", "epic/DEMO-99_dev"],
    );
    git(
        git_root,
        &["clone", origin.to_str().unwrap(), clone.to_str().unwrap()],
    );
    let fictional = "https://fixture.invalid/scm/BT/beta.git";
    git(&clone, &["remote", "set-url", "origin", fictional]);
    let quote = |p: &Path| toml::Value::String(p.to_string_lossy().into_owned()).to_string();
    let pist = git_root.join("pist");
    std::fs::create_dir_all(&pist).unwrap();
    std::fs::write(
        pist.join("pist.toml"),
        format!(
            "workspace={}\nrepos='repos'\n[services.beta-app]\nport=12345\n",
            quote(git_root)
        ),
    )
    .unwrap();
    let live = git_root.join("live.toml");
    std::fs::write(
        &live,
        "version=1\n[services]\nbeta-app='origin/release/live'\n",
    )
    .unwrap();
    let full_config = format!(
        "{}\n[agent.repos.beta-app]\npath={}\norigin_url={fictional:?}\n[[epic_integration.allow]]\nenvironment='dev'\nproject='BT'\nrepo='beta'\nepic_ref='refs/heads/epic/DEMO-99_dev'\norigin_url={fictional:?}\n",
        f.raw.replace(
            "issue_type_id=\"101\"",
            "issue_type_id=\"101\"\nparent_type_ids={Story=\"1\",Bug=\"2\"}"
        ),
        quote(&clone)
    );
    std::fs::write(&f.config, &full_config).unwrap();
    let bin = git_root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let wrapper = bin.join(format!("git{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args([
                "--edition=2021",
                "tests/fixtures/local-live-proof-git.rs",
                "-o"
            ])
            .arg(&wrapper)
            .status()
            .unwrap()
            .success()
    );
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let observations = git_root.join("observations");
    let request = json!({"action":"package_live_proof","key":"DEMO-1","package":"p2","expected_revision":2,"expected_binding":work.package_binding_digest(),"live_key":"beta-app"});
    let request_file = f.root.join("proof.json");
    std::fs::write(&request_file, request.to_string()).unwrap();
    let drift_file = git_root.join("epic-drift");
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
        cmd.current_dir(git_root)
            .env("PATH", &path)
            .env("PIST_HOME", &pist)
            .env("LIVE_VERSIONS_FILE", &live)
            .env("HOME", git_root)
            .env("USERPROFILE", git_root)
            .env("TED_TOOLS_LOG_DIR", git_root.join("fixture-logs"))
            .env("FIXTURE_REAL_GIT", &real_git)
            .env("FIXTURE_LOCAL_REMOTE", &origin)
            .env("FIXTURE_OBSERVATIONS", &observations)
            .env("FIXTURE_EPIC_DRIFT_FILE", &drift_file);
        cmd
    };
    let result = command()
        .args(["workspace", "--config"])
        .arg(&f.config)
        .arg("--request")
        .arg(&request_file)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let proof: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(proof["service"], "beta-app");
    assert_eq!(proof["commit_sha"], expected);
    assert_eq!(proof["package_binding_digest"], args["expected_binding"]);
    assert_eq!(proof["worktree_preparation_authorized"], false);
    assert_eq!(proof["write_authorized"], false);
    assert_eq!(
        std::fs::read_to_string(&observations)
            .unwrap()
            .lines()
            .count(),
        2
    );
    let out = f.cli(&args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["services"][0]["service"], "beta-app");
    assert_eq!(plan["services"][0]["repo"], "BT/beta");
    assert_eq!(plan["services"][0]["package_id"], proof["package"]);
    assert_eq!(
        plan["package_binding_digest"],
        proof["package_binding_digest"]
    );
    assert_eq!(plan["services"][0]["child"], proof["subtask"]);
    assert_eq!(plan["write_authorized"], false);
    assert_eq!(std::fs::read(&f.work_path).unwrap(), record);
    assert!(!f.root.join("unexpected-jira-write").exists());
    // One cross-evidence read joins the previously separate live/Jira
    // observations, plus the configured epic branch. Real CLI, STDIO MCP and
    // authenticated loopback HTTP share exactly the same typed core.
    let readiness = json!({"action":"workflow_readiness","key":"DEMO-1","package":"p2",
        "expected_revision":2,"expected_draft_digest":args["expected_draft_digest"],
        "expected_binding":args["expected_binding"],"live_key":"beta-app","environment":"dev",
        "epic_ref":"refs/heads/epic/DEMO-99_dev","expected_epic_sha":epic_sha});
    let read_cli = |req: &Value| {
        std::fs::write(&request_file, req.to_string()).unwrap();
        command()
            .args(["workspace", "--config"])
            .arg(&f.config)
            .arg("--request")
            .arg(&request_file)
            .output()
            .unwrap()
    };
    let read_mcp = |req: &Value| {
        let mut a = req.clone();
        a.as_object_mut().unwrap().remove("action");
        let rpc = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ted_workspace_workflow_readiness","arguments":a}});
        let mut c = command()
            .args(["mcp", "--config"])
            .arg(&f.config)
            .arg("--cwd")
            .arg(git_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(c.stdin.take().unwrap(), "{rpc}").unwrap();
        let out = c.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let response: Value = serde_json::from_slice(&out.stdout).unwrap();
        response["result"].clone()
    };
    let snap = || {
        (
            git(
                &clone,
                &["for-each-ref", "--format=%(refname) %(objectname)"],
            ),
            git(
                &origin,
                &["for-each-ref", "--format=%(refname) %(objectname)"],
            ),
            std::fs::read(clone.join(".git/config")).unwrap(),
            std::fs::read(clone.join(".git/index")).unwrap(),
            std::fs::read(&f.work_path).unwrap(),
            std::fs::read(&live).unwrap(),
            std::fs::read(pist.join("pist.toml")).unwrap(),
        )
    };
    let before = snap();
    let out = read_cli(&readiness);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let evidence: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(evidence["scope"], "pre_branch_read_only_evidence");
    assert_eq!(evidence["status"], "exact_observations_match");
    assert_eq!(evidence["subtask"], "DEMO-2");
    assert_eq!(evidence["jira_content_type_id"], "21");
    assert_eq!(evidence["jira_exact_child_rechecked"], true);
    assert_eq!(evidence["jira_parent_type_id_verified"], true);
    assert_eq!(evidence["live_commit_sha"], expected);
    assert_eq!(evidence["epic_sha"], epic_sha);
    assert_eq!(evidence["epic_local_object_verified"], false);
    assert_eq!(evidence["epic_environment"], "dev");
    assert_eq!(evidence["evidence_complete"], true);
    for name in [
        "write_authorized",
        "worktree_preparation_authorized",
        "branch_creation_authorized",
        "jira_create_authorized",
        "merge_authorized",
        "deploy_authorized",
        "push_authorized",
        "provider_launch_authorized",
        "deployment_proven",
        "apply_supported",
    ] {
        assert_eq!(evidence[name], false, "{name}");
    }
    let stable = |mut v: Value| {
        assert!(v["live_observed_at"].is_string());
        v.as_object_mut().unwrap().remove("live_observed_at");
        v
    };
    let rpc = read_mcp(&readiness);
    assert_eq!(rpc["isError"], false, "{rpc}");
    assert_eq!(
        stable(evidence.clone()),
        stable(serde_json::from_str(rpc["content"][0]["text"].as_str().unwrap()).unwrap())
    );
    struct Running(std::process::Child);
    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut daemon = Running(
        command()
            .args(["daemon", "--config"])
            .arg(&f.config)
            .arg("--cwd")
            .arg(git_root)
            .arg("--no-open")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let url = loop {
        assert!(
            daemon.0.try_wait().unwrap().is_none(),
            "fixture daemon exited"
        );
        if let Ok(v) = std::fs::read_to_string(f.root.join("state/daemon.url")) {
            break v;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fixture daemon start timeout"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let (address, token) = url.trim().split_once("/#token=").unwrap();
    let address = address.strip_prefix("http://").unwrap();
    let read_http = |req: &Value, auth: &str| {
        use std::io::Read;
        let mut stream = std::net::TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(185)))
            .unwrap();
        let body = req.to_string();
        write!(stream,"POST /api/workspace HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Ted-Token: {auth}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("Invalid HTTP fixture response: {response:?}"));
        (
            head.split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap(),
            serde_json::from_str::<Value>(body).unwrap_or(Value::Null),
        )
    };
    let (status, http_evidence) = read_http(&readiness, token);
    assert_eq!(status, 200, "{http_evidence}");
    assert_eq!(stable(evidence), stable(http_evidence));
    assert_ne!(read_http(&readiness, "wrong-token").0, 200);
    assert_eq!(before, snap());
    for (field, value) in [
        ("environment", json!("prod")),
        ("epic_ref", json!("refs/heads/epic/wrong")),
        ("expected_epic_sha", json!("a".repeat(40))),
        ("expected_draft_digest", json!("b".repeat(64))),
        ("live_key", json!("beta")),
        ("package", json!("p99")),
    ] {
        let mut denied = readiness.clone();
        denied[field] = value;
        let denied_cli = read_cli(&denied);
        assert!(!denied_cli.status.success(), "{field}");
        assert_eq!(read_mcp(&denied)["isError"], true, "{field}");
        assert_ne!(read_http(&denied, token).0, 200, "{field}");
        assert_eq!(before, snap());
    }
    // No expected SHA: a contradictory second observed epic advertisement
    // must be denied by the paired observation itself on all three surfaces.
    let mut changed = readiness.clone();
    changed.as_object_mut().unwrap().remove("expected_epic_sha");
    std::fs::write(&drift_file, "drift").unwrap();
    {
        std::fs::write(&observations, "").unwrap();
        assert!(!read_cli(&changed).status.success());
        assert_eq!(
            std::fs::read_to_string(&observations)
                .unwrap()
                .lines()
                .count(),
            2
        );
        std::fs::write(&observations, "").unwrap();
        assert_eq!(read_mcp(&changed)["isError"], true);
        assert_eq!(
            std::fs::read_to_string(&observations)
                .unwrap()
                .lines()
                .count(),
            2
        );
        std::fs::write(&observations, "").unwrap();
        assert_ne!(read_http(&changed, token).0, 200);
        assert_eq!(
            std::fs::read_to_string(&observations)
                .unwrap()
                .lines()
                .count(),
            2
        );
    }
    std::fs::remove_file(&drift_file).unwrap();
    // A same-name but wrong configured parent type fails before Git on all
    // surfaces, as does a contradictory child; a changed actor after Git
    // must fail the final cross-evidence recheck.
    std::fs::write(f.root.join("scenario"), "wrong_parent_type_id").unwrap();
    std::fs::write(&observations, "").unwrap();
    assert!(!read_cli(&readiness).status.success());
    assert_eq!(read_mcp(&readiness)["isError"], true);
    assert_ne!(read_http(&readiness, token).0, 200);
    assert_eq!(std::fs::read_to_string(&observations).unwrap(), "");
    std::fs::write(f.root.join("scenario"), "wrong_content").unwrap();
    std::fs::write(&observations, "").unwrap();
    assert!(!read_cli(&readiness).status.success());
    assert_eq!(std::fs::read_to_string(&observations).unwrap(), "");
    std::fs::write(f.root.join("scenario"), "context_changed").unwrap();
    let _ = std::fs::remove_file(f.root.join("context-seen"));
    std::fs::write(&observations, "").unwrap();
    assert_eq!(read_mcp(&readiness)["isError"], true);
    assert_eq!(
        std::fs::read_to_string(&observations)
            .unwrap()
            .lines()
            .count(),
        2
    );
    std::fs::remove_file(f.root.join("context-seen")).unwrap();
    std::fs::write(&observations, "").unwrap();
    assert_ne!(read_http(&readiness, token).0, 200);
    assert_eq!(
        std::fs::read_to_string(&observations)
            .unwrap()
            .lines()
            .count(),
        2
    );
    std::fs::remove_file(f.root.join("scenario")).unwrap();
    drop(daemon);
    assert_eq!(before, snap());
    assert!(!git_root.join(".worktrees").exists());
    assert!(!f.root.join("unexpected-jira-write").exists());
    // Slug, remote identity, case aliases and unconfigured keys are never
    // accepted as a substitute for an explicit Pist service key.
    for bad in ["beta", "BT/beta", "Beta-app", "unknown"] {
        let mut malformed = work.clone();
        malformed.packages[0].repo = bad.into();
        let mut changed = args.clone();
        changed["expected_binding"] = json!(malformed.package_binding_digest());
        let bytes = serde_json::to_vec(&malformed).unwrap();
        std::fs::write(&f.work_path, &bytes).unwrap();
        assert!(!f.cli(&changed).status.success(), "{bad}");
        assert_eq!(std::fs::read(&f.work_path).unwrap(), bytes);
        assert!(!f.root.join("unexpected-jira-write").exists());
    }
}
