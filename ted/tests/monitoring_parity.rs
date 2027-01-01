//! The actual CLI, stdio MCP and authenticated HTTP entry points share the
//! configured read-only Deploy/Jenkins semantics. Everything is synthetic.
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn fake_radar(dir: &Path) -> PathBuf {
    let binary = dir.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
            .arg(&binary)
            .status()
            .unwrap()
            .success()
    );
    binary
}

fn cli(config: &Path, cwd: &Path, group: &str, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(env!("CARGO_BIN_EXE_ted"))
        .arg(group)
        .arg("--config")
        .arg(config)
        .arg("--cwd")
        .arg(cwd)
        .env("TED_TOOLS_LOG_DIR", cwd.join("error-logs"))
        .args(args)
        .output()
        .unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn rpc(config: &Path, cwd: &Path, request: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .arg("mcp")
        .arg("--config")
        .arg(config)
        .arg("--cwd")
        .arg(cwd)
        .env("TED_TOOLS_LOG_DIR", cwd.join("error-logs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

fn mcp(config: &Path, cwd: &Path, name: &str, args: Value) -> Result<Value, String> {
    let result = rpc(
        config,
        cwd,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
    );
    let payload = result["content"][0]["text"].as_str().unwrap();
    if result["isError"] == true {
        Err(payload.to_string())
    } else {
        Ok(serde_json::from_str(payload).unwrap())
    }
}

async fn http(port: u16, token: &str, origin: &str, method: &str, uri: &str) -> String {
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let req = format!(
        "{method} {uri} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nX-Ted-Token: {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    socket.write_all(req.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(if uri.ends_with("/check") { 40 } else { 15 }),
        socket.read_to_end(&mut bytes),
    )
    .await
    .unwrap()
    .unwrap();
    String::from_utf8(bytes).unwrap()
}
fn body(response: String) -> Value {
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

// Timestamp differences between independent fresh observations are expected.
fn without_times(mut value: Value) -> Value {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(map) => {
                // Scope revisions bind the observation timestamp as well as
                // all scope fields. Independently verify the complete hash
                // before normalizing only its timestamp-dependent value.
                if let Some(revision) = map.get("evidence_scope_revision") {
                    use sha2::{Digest, Sha256};
                    let marker = |field: &str| {
                        let value = &map[field];
                        if value.is_null() {
                            Value::Null
                        } else {
                            json!([value["target"], value["at"]])
                        }
                    };
                    let expected = format!(
                        "{:x}",
                        Sha256::digest(
                            serde_json::to_vec(&json!([
                                "deploy-card-scope-v1",
                                map["env"],
                                map["key"],
                                map["service"],
                                map["repo"],
                                map["branch"],
                                map["checked_at"],
                                map["head"],
                                map["deployed"],
                                marker("attempt"),
                                marker("last")
                            ]))
                            .unwrap()
                        )
                    );
                    assert_eq!(revision, &json!(expected));
                    map.insert(
                        "evidence_scope_revision".into(),
                        json!("verified_timestamp_bound_revision"),
                    );
                }
                for name in ["checked_at", "verified_at", "head_seen_at"] {
                    map.remove(name);
                }
                for v in map.values_mut() {
                    strip(v);
                }
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    strip(&mut value);
    value
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configured_read_contract_across_entrypoints() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let radar = fake_radar(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let cfg_path = root.join("ted.toml");
    let config = format!(
        r#"version=1
[radar]
executable={}
no_daemon=true
timeout_seconds=10
[workflows]
directory="workflows"
[daemon]
port={port}
state_dir="state"
[worklog]
notify=false
auto_send=false
run_at="23:59"
[update]
enabled=false
[deploy]
enabled=true
auto=true
settle_seconds=0
repos=["DEMO/payments"]
version_field="customfield_1"
build_status_field="customfield_2"
build_url_field="customfield_3"
commit_source="jenkins_tag"
[[deploy.environments]]
name="dev"
label="DEV"
jql="type = Deployment"
auto=true
jenkins_target="app-dev"
[jenkins]
enabled=true
jobs=["team","known/app"]
auto_poll=false
notify_failure=false
notify_recovery=false
"#,
        serde_json::to_string(&radar.to_string_lossy()).unwrap()
    );
    std::fs::write(&cfg_path, &config).unwrap();
    let write = |name: &str, contents: &str| std::fs::write(root.join(name), contents).unwrap();
    let deployed = "aaaaaaa000000000000000000000000000000000";
    let head = "bbbbbbb111111111111111111111111111111111";
    write("deploy-head", head);
    write("deploy-version", "app-1.2-deadbee");
    write("deploy-build-url", "https://ci.example/job/deploy/123/");
    write("deploy-tag-commit", deployed);
    write("jenkins-result", "BUILDING");
    // Deliberately include extra lines; fake Radar may return too much.
    write(
        "jenkins-console-fixture",
        "first\npassword=fixture-secret\nBUILD FAILED",
    );

    let contract: Value =
        serde_json::from_str(include_str!("../docs/contracts/deploy-jenkins-read.json")).unwrap();
    let local_contract: Value = serde_json::from_str(include_str!(
        "../docs/contracts/deploy-evidence-summary.json"
    ))
    .unwrap();
    let operations: Vec<_> = contract["operations"]
        .as_array()
        .unwrap()
        .iter()
        .chain(local_contract["operations"].as_array().unwrap())
        .collect();
    let tools = rpc(
        &cfg_path,
        root,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    );
    let all = tools["tools"].as_array().unwrap();
    let actual: BTreeSet<_> = all
        .iter()
        .filter_map(|t| t["name"].as_str())
        .filter(|s| s.starts_with("ted_deploy_") || s.starts_with("ted_jenkins_"))
        .collect();
    let expected: BTreeSet<_> = operations
        .iter()
        .map(|op| op["mcp"].as_str().unwrap())
        .collect();
    assert_eq!(actual, expected);
    for tool in all
        .iter()
        .filter(|t| expected.contains(t["name"].as_str().unwrap()))
    {
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["annotations"]["destructiveHint"], false);
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        let op = operations
            .iter()
            .find(|op| op["mcp"] == tool["name"])
            .unwrap();
        assert_eq!(tool["annotations"]["openWorldHint"], op["remote_read"]);
        assert_eq!(
            tool["inputSchema"]
                .get("required")
                .cloned()
                .unwrap_or_else(|| json!([])),
            op["mcp_required"]
        );
    }

    let deploy_cli = cli(&cfg_path, root, "deploy", &["status", "--json"]).unwrap();
    let deploy_mcp = mcp(&cfg_path, root, "ted_deploy_status", json!({})).unwrap();
    assert_eq!(
        without_times(deploy_cli.clone()),
        without_times(deploy_mcp.clone())
    );
    let item = &deploy_mcp["items"][0];
    assert_eq!(item["phase"], "pending");
    assert_eq!(item["deployed"], deployed);
    assert_eq!(item["head"], head);
    assert_eq!(item["deploy_tag"], "deployto-demo-5-run1_app-dev");
    assert_eq!(
        item["jenkins_evidence"]["url"],
        "https://ci.example/job/deploy/123"
    );
    assert_eq!(item["jenkins_evidence"]["commit"], deployed);
    write("deploy-build", "In Progress");
    let running = mcp(&cfg_path, root, "ted_deploy_status", json!({})).unwrap();
    assert_eq!(running["items"][0]["linked_build"]["number"], 123);
    assert_eq!(running["items"][0]["linked_build"]["result"], "SUCCESS");
    assert_ne!(running["items"][0]["phase"], "up_to_date");
    write("deploy-build", "SUCCESS");

    let jenkins_cli = cli(&cfg_path, root, "jenkins", &["status", "--json"]).unwrap();
    let jenkins_mcp = mcp(&cfg_path, root, "ted_jenkins_status", json!({})).unwrap();
    assert_eq!(
        without_times(jenkins_cli.clone()),
        without_times(jenkins_mcp.clone())
    );
    assert_eq!(jenkins_mcp["jobs"][1]["name"], "team/api");
    assert_eq!(jenkins_mcp["jobs"][1]["builds"][0]["outcome"], "building");
    assert!(jenkins_mcp["jobs"][1]["verified_at"].is_number());

    let log_cli = cli(
        &cfg_path,
        root,
        "jenkins",
        &["log", "team/api", "5", "--lines", "2", "--json"],
    )
    .unwrap();
    let log_mcp = mcp(
        &cfg_path,
        root,
        "ted_jenkins_log",
        json!({"job":"team/api","build":5,"lines":2}),
    )
    .unwrap();
    assert_eq!(log_cli, log_mcp);
    assert_eq!(log_mcp["log"], "password=***\nBUILD FAILED");
    assert_eq!(log_mcp["truncated"], true);
    assert_eq!(
        mcp(
            &cfg_path,
            root,
            "ted_jenkins_log",
            json!({"job":"known/app","build":5,"lines":2})
        )
        .unwrap(),
        log_mcp
    );
    let log_requests = || {
        std::fs::read_to_string(root.join("jenkins-requests"))
            .unwrap()
            .lines()
            .filter(|l| l.contains("jenkins log"))
            .count()
    };
    let before = log_requests();
    for (name, args) in [
        ("ted_jenkins_status", json!({"refresh":true})),
        ("ted_deploy_status", json!({"auto":true})),
        ("ted_deploy_status", json!([])),
        ("ted_deploy_run", json!({})),
        ("ted_jenkins_log", json!({"job":"team/old","build":5})),
        ("ted_jenkins_log", json!({"job":"team/unknown","build":5})),
        ("ted_jenkins_log", json!({"job":"other/app","build":5})),
        (
            "ted_jenkins_log",
            json!({"job":"team/api/branch","build":5}),
        ),
        ("ted_jenkins_log", json!({"job":"team/../api","build":5})),
        ("ted_jenkins_log", json!({"job":"team\\api","build":5})),
        ("ted_jenkins_log", json!({"job":"team/%2e%2e","build":5})),
        ("ted_jenkins_log", json!({"job":"team/api","build":0})),
        (
            "ted_jenkins_log",
            json!({"job":"team/api","build":5,"lines":0}),
        ),
        (
            "ted_jenkins_log",
            json!({"job":"team/api","build":5,"lines":2001}),
        ),
        (
            "ted_jenkins_log",
            json!({"job":"team/api","build":5,"url":"https://elsewhere.invalid"}),
        ),
    ] {
        assert!(
            mcp(&cfg_path, root, name, args.clone()).is_err(),
            "{name} {args}"
        );
    }
    assert_eq!(
        log_requests(),
        before,
        "invalid or out-of-scope inputs never reach console endpoint"
    );
    assert!(
        cli(
            &cfg_path,
            root,
            "jenkins",
            &["log", "other/app", "5", "--json"]
        )
        .is_err()
    );
    assert!(
        cli(
            &cfg_path,
            root,
            "jenkins",
            &["log", "team/api", "5", "--lines", "2001", "--json"]
        )
        .is_err()
    );

    write("jenkins-wrong-log-identity", "");
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_jenkins_log",
            json!({"job":"known/app","build":5})
        )
        .is_err()
    );
    std::fs::remove_file(root.join("jenkins-wrong-log-identity")).unwrap();
    write(
        "jenkins-console-fixture",
        &format!("{}\nlast line", "x".repeat(70 * 1024)),
    );
    let bounded = mcp(
        &cfg_path,
        root,
        "ted_jenkins_log",
        json!({"job":"known/app","build":5}),
    )
    .unwrap();
    assert_eq!(bounded["log"], "last line");
    assert_eq!(bounded["truncated"], true);
    write(
        "jenkins-console-fixture",
        "first\npassword=fixture-secret\nBUILD FAILED",
    );

    // Real CLI/MCP status must also fail closed when the configured folder
    // metadata is not its own, or attempts to grant non-direct descendants.
    for mode in ["wrong-root", "malformed", "wrong-child", "ambiguous-colors"] {
        write("jenkins-folder-mode", mode);
        write("jenkins-requests", "");
        let status = cli(&cfg_path, root, "jenkins", &["status", "--json"]).unwrap();
        let actual = mcp(&cfg_path, root, "ted_jenkins_status", json!({})).unwrap();
        assert_eq!(without_times(status), without_times(actual.clone()));
        let requests = std::fs::read_to_string(root.join("jenkins-requests")).unwrap();
        if mode == "wrong-root" {
            assert!(
                actual["errors"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e.as_str().unwrap().contains("different job"))
            );
            assert!(!requests.contains("--job team/api"));
        } else if mode == "wrong-child" {
            let child = &actual["jobs"][1];
            assert_eq!(child["name"], "team/api");
            assert!(child["verified_at"].is_null());
            assert!(child["error"].is_string());
            assert_eq!(child["builds"], json!([]));
        } else if mode == "ambiguous-colors" {
            assert_eq!(actual["jobs"][1]["name"], "team/good");
            assert!(
                actual["errors"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e.as_str().unwrap().contains("duplicate"))
            );
            for invalid in ["api", "dup", "nocolor", "empty", "odd", "grey"] {
                assert!(!requests.contains(&format!("--job team/{invalid}")));
            }
        } else {
            assert!(
                actual["errors"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e.as_str().unwrap().contains("invalid child"))
            );
            assert!(!requests.contains("nested/escape"));
            assert!(!requests.contains("nested\\escape"));
            assert!(!requests.contains("%2e"));
            assert!(!requests.contains("team/subfolder/escape"));
            assert!(!requests.contains("team/old"));
        }
        let job = if mode == "malformed" {
            "team/subfolder"
        } else {
            "team/api"
        };
        assert!(
            mcp(
                &cfg_path,
                root,
                "ted_jenkins_log",
                json!({"job":job,"build":5})
            )
            .is_err()
        );
        assert_eq!(log_requests(), 0);
    }
    std::fs::remove_file(root.join("jenkins-folder-mode")).unwrap();

    assert!(!root.join("state/deploy.json").exists());
    assert!(!root.join("state/jenkins.json").exists());
    assert!(
        !root.join("deploy-writes").exists(),
        "even with auto=true, fresh status never triggers"
    );

    // Pre-existing persisted tails must not leak or be rewritten by status.
    std::fs::create_dir_all(root.join("state")).unwrap();
    let mut old_state = jenkins_cli.clone();
    old_state["jobs"][0]["failure_log"] = json!({"build":4,"lines":"password=legacy-secret"});
    let saved = serde_json::to_string(&old_state).unwrap();
    std::fs::write(root.join("state/jenkins.json"), &saved).unwrap();
    let refreshed = mcp(&cfg_path, root, "ted_jenkins_status", json!({})).unwrap();
    assert_eq!(refreshed["jobs"][0]["failure_log"]["lines"], "password=***");
    assert_eq!(
        std::fs::read_to_string(root.join("state/jenkins.json")).unwrap(),
        saved
    );
    std::fs::remove_file(root.join("state/jenkins.json")).unwrap();

    // Disabled monitoring refuses reads, including logs; no Radar process.
    let disabled = root.join("disabled.toml");
    std::fs::write(&disabled, config.replace("enabled=true", "enabled=false")).unwrap();
    std::fs::remove_file(root.join("executed")).unwrap();
    assert!(mcp(&disabled, root, "ted_deploy_status", json!({})).is_err());
    assert!(mcp(&disabled, root, "ted_jenkins_status", json!({})).is_err());
    assert!(
        mcp(
            &disabled,
            root,
            "ted_jenkins_log",
            json!({"job":"known/app","build":5})
        )
        .is_err()
    );
    assert!(!root.join("executed").exists());

    // The real authenticated daemon refreshes state intentionally. Disable
    // scheduled auto-deploy before starting it, and compare the observation.
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let mut daemon_cfg = TedConfig::parse(&config).unwrap();
    daemon_cfg.deploy.auto = false;
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: daemon_cfg,
            config_path: cfg_path.clone(),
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
    let origin = format!("http://127.0.0.1:{port}");
    assert!(
        http(
            port,
            "bad",
            &origin,
            "GET",
            "/api/jenkins/log?job=known%2Fapp&build=5"
        )
        .await
        .starts_with("HTTP/1.1 401")
    );
    assert!(
        http(
            port,
            token,
            "https://wrong.invalid",
            "POST",
            "/api/deploy/refresh"
        )
        .await
        .starts_with("HTTP/1.1 403")
    );
    let deploy_http = body(http(port, token, &origin, "POST", "/api/deploy/refresh").await);
    assert_eq!(
        without_times(deploy_http["state"].clone()),
        without_times(deploy_mcp)
    );
    let jenkins_http = body(http(port, token, &origin, "POST", "/api/jenkins/refresh").await);
    assert_eq!(
        without_times(jenkins_http["state"].clone()),
        without_times(jenkins_mcp)
    );
    let log_http = body(
        http(
            port,
            token,
            &origin,
            "GET",
            "/api/jenkins/log?job=team%2Fapi&build=5&lines=2",
        )
        .await,
    );
    assert_eq!(log_http, log_mcp);
    assert!(
        http(
            port,
            token,
            &origin,
            "GET",
            "/api/jenkins/log?job=other%2Fapp&build=5"
        )
        .await
        .starts_with("HTTP/1.1 404")
    );
    assert!(
        http(
            port,
            token,
            &origin,
            "GET",
            "/api/jenkins/log?job=team%2Fapi&build=5&lines=2001"
        )
        .await
        .starts_with("HTTP/1.1 400")
    );
    assert!(
        http(
            port,
            token,
            &origin,
            "GET",
            "/api/jenkins/log?job=team%2F..%2Fapi&build=5"
        )
        .await
        .starts_with("HTTP/1.1 400")
    );
    assert!(!root.join("deploy-writes").exists());
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_deploy_task_checked_across_entrypoints_without_touching_other_tasks() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let radar = fake_radar(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let cfg_path = root.join("ted.toml");
    let config = format!(
        r#"version=1
[radar]
executable={}
no_daemon=true
timeout_seconds=40
[workflows]
directory="workflows"
[daemon]
port={port}
state_dir="state"
[worklog]
notify=false
auto_send=false
run_at="23:59"
[update]
enabled=false
[deploy]
enabled=true
auto=true
interval_seconds=86400
settle_seconds=0
repos=["DEMO/payments"]
version_field="customfield_1"
build_status_field="customfield_2"
build_url_field="customfield_3"
commit_source="jenkins_tag"
[[deploy.environments]]
name="dev"
jenkins_target="app-dev"
jql='type = Deployment OR summary ~ "ORDER BY" ORDER BY updated DESC'
[[deploy.environments]]
name="test"
jql="type = Deployment AND project = DEMO"
"#,
        serde_json::to_string(&radar.to_string_lossy()).unwrap()
    );
    std::fs::write(&cfg_path, &config).unwrap();
    std::fs::create_dir_all(root.join("state")).unwrap();
    let baseline = ted::deploy::now() - 10;
    let old = |env: &str, key: &str| ted::deploy::Item {
        env: env.into(),
        key: key.into(),
        service: "old".into(),
        checked_at: Some(baseline),
        ..Default::default()
    };
    let prior = ted::deploy::State {
        checked_at: Some(baseline),
        errors: vec!["old full scan warning".into()],
        items: vec![
            old("dev", "DEMO-5"),
            old("test", "DEMO-5"),
            old("dev", "DEMO-9"),
        ],
        ..Default::default()
    };
    let store = ted::deploy::Store::new(&root.join("state"));
    let state_path = root.join("state/deploy.json");
    std::fs::write(&state_path, serde_json::to_vec_pretty(&prior).unwrap()).unwrap();
    let initial_state_bytes = std::fs::read(&state_path).unwrap();
    let request_log_path = root.join("deploy-task-requests");
    let requests = || std::fs::read_to_string(&request_log_path).unwrap();
    let reset = || std::fs::write(&request_log_path, "").unwrap();
    let assert_one_search = || {
        let log = requests();
        let searches: Vec<_> = log.lines().filter(|l| l.contains("jira search")).collect();
        assert_eq!(searches.len(), 1, "{log}");
        assert!(
            searches[0]
                .contains(r#"(type = Deployment OR summary ~ "ORDER BY") AND key = "DEMO-5""#)
        );
        assert!(
            !log.contains("DEMO-9") && !log.contains("jira transition"),
            "{log}"
        );
        assert!(!root.join("deploy-writes").exists());
    };
    std::fs::write(
        root.join("deploy-head"),
        "bbbbbbb111111111111111111111111111111111",
    )
    .unwrap();
    std::fs::write(
        root.join("deploy-build-url"),
        "https://ci.example/job/deploy/123/",
    )
    .unwrap();
    std::fs::write(
        root.join("deploy-tag-commit"),
        "aaaaaaa000000000000000000000000000000000",
    )
    .unwrap();
    reset();
    let cli_value = cli(
        &cfg_path,
        root,
        "deploy",
        &["check", "dev", "DEMO-5", "--json"],
    )
    .unwrap();
    assert_eq!(cli_value["items"].as_array().unwrap().len(), 1);
    assert_eq!(cli_value["items"][0]["env"], "dev");
    assert_eq!(cli_value["items"][0]["key"], "DEMO-5");
    assert_eq!(cli_value["items"][0]["phase"], "pending");
    assert_eq!(
        cli_value["items"][0]["deploy_tag"],
        "deployto-demo-5-run1_app-dev"
    );
    assert_eq!(
        cli_value["items"][0]["deployed"],
        "aaaaaaa000000000000000000000000000000000"
    );
    assert_one_search();
    reset();
    let mcp_value = mcp(
        &cfg_path,
        root,
        "ted_deploy_check",
        json!({"env":"dev","key":"DEMO-5"}),
    )
    .unwrap();
    assert_eq!(without_times(cli_value), without_times(mcp_value.clone()));
    assert_one_search();
    assert_eq!(std::fs::read(&state_path).unwrap(), initial_state_bytes);
    reset();
    assert!(
        cli(
            &cfg_path,
            root,
            "deploy",
            &["check", "missing", "DEMO-5", "--json"]
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_deploy_check",
            json!({"env":"dev","key":"DEMO-5 OR project = DEMO"})
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_deploy_check",
            json!({"env":"dev","key":"DEMO-5","auto":true})
        )
        .is_err()
    );
    assert_eq!(requests(), "");

    for mode in ["missing", "wrong-key", "duplicate", "bad-fields", "failure"] {
        std::fs::write(root.join("deploy-task-mode"), mode).unwrap();
        reset();
        let failed = mcp(
            &cfg_path,
            root,
            "ted_deploy_check",
            json!({"env":"dev","key":"DEMO-5"}),
        )
        .unwrap();
        assert!(!failed["errors"].as_array().unwrap().is_empty(), "{mode}");
        assert_eq!(failed["items"][0]["phase"], "error");
        assert_eq!(failed["items"][0]["stale"], true);
        assert_eq!(failed["items"][0]["checked_at"], baseline);
        assert!(failed["items"][0]["head"].is_null());
        assert_one_search();
        assert!(
            !requests().contains("bb ") && !requests().contains("jenkins "),
            "{mode}"
        );
        assert_eq!(std::fs::read(&state_path).unwrap(), initial_state_bytes);
    }
    std::fs::remove_file(root.join("deploy-task-mode")).unwrap();

    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&config).unwrap(),
            config_path: cfg_path.clone(),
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
    let origin = format!("http://127.0.0.1:{port}");
    let uri = "/api/deploy/dev/DEMO-5/check";
    reset();
    assert!(
        http(port, "bad", &origin, "POST", uri)
            .await
            .starts_with("HTTP/1.1 401")
    );
    assert!(
        http(port, token, "https://wrong.invalid", "POST", uri)
            .await
            .starts_with("HTTP/1.1 403")
    );
    assert!(
        http(
            port,
            token,
            &origin,
            "POST",
            "/api/deploy/missing/DEMO-5/check"
        )
        .await
        .starts_with("HTTP/1.1 400")
    );
    assert_eq!(requests(), "");
    let scoped = body(http(port, token, &origin, "POST", uri).await);
    assert_eq!(
        without_times(scoped["checked"].clone()),
        without_times(mcp_value)
    );
    assert_one_search();
    let saved = serde_json::to_value(store.load().unwrap()).unwrap();
    let original = serde_json::to_value(&prior).unwrap();
    assert_eq!(saved["checked_at"], original["checked_at"]);
    assert_eq!(saved["errors"], original["errors"]);
    assert_eq!(saved["items"][1], original["items"][1]);
    assert_eq!(saved["items"][2], original["items"][2]);
    // The typed status projection includes advisory fields not persisted
    // in the deployment state. Verify both views and original raw rows.
    let projected = ted::deploy::status_projection(
        &TedConfig::parse(&config).unwrap(),
        &store.load().unwrap(),
        ted::deploy::now(),
    );
    assert_eq!(projected["items"][0], scoped["checked"]["items"][0]);
    assert_eq!(projected["items"][0], scoped["state"]["items"][0]);
    let mut checked_row = scoped["checked"]["items"][0].clone();
    checked_row
        .as_object_mut()
        .unwrap()
        .remove("evidence_scope_revision");
    checked_row
        .as_object_mut()
        .unwrap()
        .remove("expected_intent");
    assert_eq!(saved["items"][0], checked_row);
    // A missing/nonmember task is not a stale successful observation.
    std::fs::write(root.join("deploy-task-mode"), "missing").unwrap();
    reset();
    let failed = body(http(port, token, &origin, "POST", uri).await);
    assert_eq!(failed["checked"]["items"][0]["phase"], "error");
    assert_eq!(failed["checked"]["items"][0]["stale"], true);
    assert_eq!(
        failed["checked"]["items"][0]["checked_at"],
        saved["items"][0]["checked_at"]
    );
    assert!(failed["checked"]["items"][0]["head"].is_null());
    assert_eq!(failed["state"]["checked_at"], original["checked_at"]);
    assert_eq!(failed["state"]["items"][1], original["items"][1]);
    assert_eq!(failed["state"]["items"][2], original["items"][2]);
    assert_eq!(
        store.load().unwrap().items[0].phase,
        ted::deploy::Phase::Error
    );
    assert_one_search();
    assert!(!requests().contains("bb ") && !requests().contains("jenkins "));
    std::fs::write(root.join("deploy-task-mode"), "slow").unwrap();
    reset();
    let origin_for_first = origin.clone();
    let token_for_first = token.to_string();
    let first =
        tokio::spawn(
            async move { http(port, &token_for_first, &origin_for_first, "POST", uri).await },
        );
    tokio::time::timeout(Duration::from_secs(3), async {
        while requests().is_empty() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let began = std::time::Instant::now();
    assert!(
        http(port, token, &origin, "POST", uri)
            .await
            .starts_with("HTTP/1.1 409")
    );
    assert!(began.elapsed() < Duration::from_secs(3));
    assert!(first.await.unwrap().starts_with("HTTP/1.1 200"));
    assert_one_search();
    std::fs::remove_file(root.join("deploy-task-mode")).unwrap();
    assert!(
        http(port, token, &origin, "POST", uri)
            .await
            .starts_with("HTTP/1.1 200"),
        "lock released after first observation"
    );
    std::fs::write(root.join("deploy-task-mode"), "deadline").unwrap();
    reset();
    let began = std::time::Instant::now();
    let deadline = body(http(port, token, &origin, "POST", uri).await);
    assert!(began.elapsed() < Duration::from_secs(34));
    assert_eq!(deadline["checked"]["items"][0]["stale"], true);
    assert!(
        deadline["checked"]["errors"][0]
            .as_str()
            .unwrap()
            .contains("30 saniyelik")
    );
    assert!(deadline["checked"]["items"][0]["head"].is_null());
    assert_one_search();
    assert!(!requests().contains("bb ") && !requests().contains("jenkins "));
    std::fs::remove_file(root.join("deploy-task-mode")).unwrap();
    assert!(
        http(port, token, &origin, "POST", uri)
            .await
            .starts_with("HTTP/1.1 200"),
        "deadline releases lock"
    );
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
