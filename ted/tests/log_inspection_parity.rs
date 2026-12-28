//! Real binary CLI, STDIO MCP and authenticated HTTP log-inspection parity,
//! with a synthetic Radar process and a separate local state directory.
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
    let exe = dir.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    exe
}

fn cli(cfg: &Path, cwd: &Path, group: &str, args: &[&str]) -> Result<Value, String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
    cmd.args([group, "--config"])
        .arg(cfg)
        .env("TED_TOOLS_LOG_DIR", cwd.join("error-logs"));
    if group != "log-inspect" {
        cmd.arg("--cwd").arg(cwd);
    }
    let out = cmd.args(args).output().unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn rpc(cfg: &Path, cwd: &Path, request: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["mcp", "--config"])
        .arg(cfg)
        .arg("--cwd")
        .arg(cwd)
        .env("TED_TOOLS_LOG_DIR", cwd.join("error-logs"))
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

fn mcp(cfg: &Path, cwd: &Path, name: &str, args: Value) -> Result<Value, String> {
    let result = rpc(
        cfg,
        cwd,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
    );
    let body = result["content"][0]["text"].as_str().unwrap();
    if result["isError"] == true {
        Err(body.into())
    } else {
        Ok(serde_json::from_str(body).unwrap())
    }
}

async fn http(port: u16, token: &str, origin: &str, url: &str, body: Option<Value>) -> String {
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let request = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        method,
        url,
        body.len()
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(15), socket.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8(bytes).unwrap()
}
fn parse(response: String) -> Value {
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}
fn strip_timing(mut v: Value) -> Value {
    v["stats"].as_object_mut().unwrap().remove("took_ms");
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trace_and_analyzer_read_contract_across_entrypoints() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let radar = fake_radar(root);
    std::fs::write(root.join("sensitive-graylog-fixture"), "").unwrap();
    let cfg_path = root.join("ted.toml");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let toml = format!(
        r#"version=1
[radar]
executable={}
no_daemon=true
timeout_seconds=5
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
[trace]
limit=2
[[trace.environments]]
name="Fixture"
graylog_environment="test"
mcp_summary=true
streams=[{{id="s1",label="One"}},{{id="s2",label="Two"}},{{id="bad",label="Bad"}}]
[[trace.environments]]
name="Production"
graylog_environment="prod"
streams=[{{id="s1"}}]
[analyzer]
window_seconds=60
min_window_seconds=60
max_requests=1
"#,
        serde_json::to_string(&radar.to_string_lossy()).unwrap()
    );
    std::fs::write(&cfg_path, &toml).unwrap();
    let config = TedConfig::parse(&toml).unwrap();
    let state = root.join("state");
    // Persist a synthetic UI-added query to prove both remote scan entrypoints
    // use the effective query inventory, not just [analyzer] config defaults.
    let query=ted::analyzer::QueryStore::new(&state).upsert(&config.analyzer,serde_json::from_value(json!({
        "id":"","label":"Fixture errors","query":"level:[0 TO 3]","description":"FIXTURE_SECRET_DESCRIPTION"
    })).unwrap()).unwrap();

    let tools = rpc(
        &cfg_path,
        root,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    );
    let specs = tools["tools"].as_array().unwrap();
    let names: BTreeSet<_> = specs
        .iter()
        .filter_map(|t| t["name"].as_str())
        .filter(|n| n.starts_with("ted_trace_") || n.starts_with("ted_analyzer_"))
        .collect();
    assert_eq!(
        names,
        BTreeSet::from([
            "ted_trace_config",
            "ted_trace_search",
            "ted_analyzer_config",
            "ted_analyzer_run",
            "ted_analyzer_reports",
            "ted_analyzer_report"
        ])
    );
    for t in specs
        .iter()
        .filter(|t| names.contains(t["name"].as_str().unwrap()))
    {
        assert_eq!(t["annotations"]["readOnlyHint"], true);
        assert_eq!(t["annotations"]["destructiveHint"], false);
        assert_eq!(t["inputSchema"]["additionalProperties"], false);
    }

    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config,
            config_path: cfg_path.clone(),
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
    let origin = format!("http://127.0.0.1:{port}");

    for (route, operation, name) in [
        ("/api/trace/config", "trace-config", "ted_trace_config"),
        (
            "/api/analyzer/config",
            "analyzer-config",
            "ted_analyzer_config",
        ),
    ] {
        let ui = parse(http(port, token, &origin, route, None).await);
        let summary = mcp(&cfg_path, root, name, json!({})).unwrap();
        assert_eq!(
            summary,
            cli(&cfg_path, root, "log-inspect", &[operation]).unwrap()
        );
        assert_eq!(summary["summary_only"], true);
        assert_eq!(summary["environments"].as_array().unwrap().len(), 1);
        assert_eq!(summary["environments"][0]["name"], "Fixture");
        assert!(!summary.to_string().contains("Production"));
        assert!(!summary.to_string().contains("graylog_environment"));
        assert!(!summary.to_string().contains("FIXTURE_SECRET_DESCRIPTION"));
        if operation == "analyzer-config" {
            assert!(
                ui["queries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|q| q["id"] == query.id && q["user"] == true)
            );
        }
    }

    // Legacy trace CLI/HTTP retain detailed evidence; MCP only exposes safe aggregate counts.
    let request = json!({"value":"abc-1","field":"correlationId","environment":"Fixture","streams":["s1","s2","bad"],"range_seconds":900});
    let ui = parse(
        http(
            port,
            token,
            &origin,
            "/api/trace/search",
            Some(request.clone()),
        )
        .await,
    );
    assert_eq!(ui["total"], 2);
    assert_eq!(ui["truncated"], true);
    assert!(ui["groups"][0]["complete"] == true);
    assert_eq!(ui["warnings"].as_array().unwrap().len(), 2);
    assert!(ui.to_string().contains("FIXTURE_SECRET_WARNING"));
    assert!(ui.to_string().contains("FIXTURE_SECRET_BODY"));
    assert_eq!(
        ui,
        cli(
            &cfg_path,
            root,
            "trace",
            &[
                "--field",
                "correlationId",
                "--env",
                "Fixture",
                "--stream",
                "s1",
                "--stream",
                "s2",
                "--stream",
                "bad",
                "--range",
                "900",
                "abc-1"
            ]
        )
        .unwrap()
    );
    let summary = mcp(&cfg_path, root, "ted_trace_search", request.clone()).unwrap();
    assert_eq!(summary["total"], ui["total"]);
    assert_eq!(summary["warning_count"], 2);
    assert_eq!(summary["complete_groups"], 1);
    assert_eq!(summary["partial"], true);
    assert!(!summary.to_string().contains("abc-1"));
    assert!(!summary.to_string().contains("FIXTURE_SECRET"));
    assert_eq!(summary.as_object().unwrap().len(), 8);

    let from = "2026-12-15T10:00:00Z";
    let to = "2026-12-15T10:02:00Z";
    let scan =
        json!({"query_id":query.id,"environment":"Fixture","streams":["s1"],"from":from,"to":to});
    let job = parse(
        http(
            port,
            token,
            &origin,
            "/api/analyzer/run",
            Some(scan.clone()),
        )
        .await,
    );
    let job_id = job["id"].as_str().unwrap();
    let route = format!("/api/analyzer/jobs/{job_id}");
    let ui = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let job = parse(http(port, token, &origin, &route, None).await);
            if job["done"] == true {
                assert!(job.get("error").is_none(), "{job}");
                break job["result"].clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(ui["stats"]["partial"], true);
    assert_eq!(ui["stats"]["requests"], 1);
    assert_eq!(ui["scanned"], 1);
    assert_eq!(ui["query_id"], query.id);
    assert_eq!(ui["groups"].as_array().unwrap().len(), 1);
    let ui = strip_timing(ui);
    assert_eq!(
        ui,
        strip_timing(
            cli(
                &cfg_path,
                root,
                "analyze",
                &[
                    "--query", &query.id, "--env", "Fixture", "--stream", "s1", "--from", from,
                    "--to", to
                ]
            )
            .unwrap()
        )
    );
    let summary = mcp(&cfg_path, root, "ted_analyzer_run", scan.clone()).unwrap();
    assert_eq!(summary["scanned"], ui["scanned"]);
    assert_eq!(summary["partial"], true);
    assert_eq!(summary["requests"], 1);
    assert_eq!(summary["groups"], 1);
    assert!(!summary.to_string().contains("Duplicate"));
    assert!(!summary.to_string().contains("/orders"));
    assert!(!summary.to_string().contains("FIXTURE_SECRET"));
    assert_eq!(summary.as_object().unwrap().len(), 8);

    // Synchronous CLI/MCP scans never create reports. An authenticated UI save
    // is the only mutation in this fixture; new CLI/MCP return only aggregate metadata.
    assert!(!state.join("analyzer-reports.json").exists());
    let report = parse(
        http(
            port,
            token,
            &origin,
            "/api/analyzer/reports",
            Some(json!({"job":job_id,"name":"FIXTURE_SECRET_REPORT"})),
        )
        .await,
    );
    let id = report["id"].as_str().unwrap();
    let list = parse(http(port, token, &origin, "/api/analyzer/reports", None).await);
    let report_path = state.join("analyzer-reports.json");
    let before = std::fs::read(&report_path).unwrap();
    let summaries = mcp(&cfg_path, root, "ted_analyzer_reports", json!({})).unwrap();
    assert_eq!(
        summaries,
        cli(&cfg_path, root, "log-inspect", &["reports"]).unwrap()
    );
    assert!(list.to_string().contains("FIXTURE_SECRET_REPORT"));
    assert_eq!(summaries[0]["id"], id);
    assert_eq!(summaries[0]["groups"], 1);
    assert!(!summaries.to_string().contains("FIXTURE_SECRET"));
    let details = mcp(&cfg_path, root, "ted_analyzer_report", json!({"id":id})).unwrap();
    assert_eq!(
        details,
        cli(&cfg_path, root, "log-inspect", &["report", id]).unwrap()
    );
    assert!(report.to_string().contains("FIXTURE_SECRET_REPORT"));
    assert_eq!(details["id"], id);
    assert_eq!(details["groups"], 1);
    assert_eq!(details["scanned"], 1);
    assert!(!details.to_string().contains("FIXTURE_SECRET"));
    assert!(!details.to_string().contains("Duplicate"));
    assert!(!details.to_string().contains("/orders"));
    assert_eq!(
        report,
        parse(
            http(
                port,
                token,
                &origin,
                &format!("/api/analyzer/reports/{id}"),
                None
            )
            .await
        )
    );
    assert!(cli(&cfg_path, root, "log-inspect", &["report", "missing"]).is_err());
    assert!(cli(&cfg_path, root, "log-inspect", &["report", id, "--raw"]).is_err());
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report",
            json!({"id":"../ted.toml"})
        )
        .is_err()
    );
    assert_eq!(before, std::fs::read(&report_path).unwrap());

    // Non-opted-in and unknown environment report presence is invisible to new CLI/MCP.
    let mut reports: Value = serde_json::from_slice(&before).unwrap();
    let mut prod = reports[0].clone();
    prod["id"] = json!("99");
    prod["environment"] = json!("Production");
    prod["name"] = json!("FIXTURE_SECRET_PROD");
    reports.as_array_mut().unwrap().push(prod);
    let mut unknown = reports[0].clone();
    unknown["id"] = json!("98");
    unknown["environment"] = json!("NotConfigured");
    unknown["name"] = json!("FIXTURE_SECRET_UNKNOWN");
    reports.as_array_mut().unwrap().push(unknown);
    std::fs::write(&report_path, serde_json::to_vec(&reports).unwrap()).unwrap();
    let summaries = mcp(&cfg_path, root, "ted_analyzer_reports", json!({})).unwrap();
    assert_eq!(summaries.as_array().unwrap().len(), 1);
    assert_eq!(
        summaries,
        cli(&cfg_path, root, "log-inspect", &["reports"]).unwrap()
    );
    let absent_mcp = mcp(&cfg_path, root, "ted_analyzer_report", json!({"id":"97"})).unwrap_err();
    let absent_cli = cli(&cfg_path, root, "log-inspect", &["report", "97"]).unwrap_err();
    for restricted_id in ["99", "98"] {
        assert_eq!(
            absent_mcp,
            mcp(
                &cfg_path,
                root,
                "ted_analyzer_report",
                json!({"id":restricted_id})
            )
            .unwrap_err()
        );
        assert_eq!(
            absent_cli,
            cli(&cfg_path, root, "log-inspect", &["report", restricted_id]).unwrap_err()
        );
    }
    // Oversize store fails closed without exposing raw contents or file path.
    std::fs::OpenOptions::new()
        .write(true)
        .open(&report_path)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    assert!(mcp(&cfg_path, root, "ted_analyzer_reports", json!({})).is_err());
    assert!(cli(&cfg_path, root, "log-inspect", &["reports"]).is_err());
    std::fs::write(&report_path, &before).unwrap();

    // No failed auth, invalid range/selector or extra authority parameter
    // reaches the synthetic Radar process; marker is removed before testing.
    let marker = root.join("graylog-args");
    if marker.exists() {
        std::fs::remove_file(&marker).unwrap();
    }
    assert!(
        http(
            port,
            "bad-token",
            &origin,
            "/api/trace/search",
            Some(request.clone())
        )
        .await
        .starts_with("HTTP/1.1 401")
    );
    assert!(
        http(
            port,
            token,
            "https://fixture.invalid",
            "/api/analyzer/run",
            Some(scan.clone())
        )
        .await
        .starts_with("HTTP/1.1 403")
    );
    // Default config has no opt-in; explicit prod and unknown stream are denied before Radar.
    let disabled = root.join("disabled.toml");
    std::fs::write(
        &disabled,
        toml.replace("mcp_summary=true", "mcp_summary=false"),
    )
    .unwrap();
    assert!(mcp(&disabled, root, "ted_trace_search", request.clone()).is_err());
    assert!(mcp(&disabled, root, "ted_analyzer_run", scan.clone()).is_err());
    assert_eq!(
        mcp(&disabled, root, "ted_analyzer_reports", json!({})).unwrap(),
        json!([])
    );
    assert!(mcp(&disabled, root, "ted_analyzer_report", json!({"id":id})).is_err());
    assert_eq!(
        cli(&disabled, root, "log-inspect", &["reports"]).unwrap(),
        json!([])
    );
    assert!(cli(&disabled, root, "log-inspect", &["report", id]).is_err());
    for (operation, tool) in [
        ("trace-config", "ted_trace_config"),
        ("analyzer-config", "ted_analyzer_config"),
    ] {
        let summary = cli(&disabled, root, "log-inspect", &[operation]).unwrap();
        assert_eq!(summary, mcp(&disabled, root, tool, json!({})).unwrap());
        assert_eq!(summary["environments"], json!([]));
        if operation == "analyzer-config" {
            assert_eq!(summary["query_ids"], json!([]));
        }
    }
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_trace_search",
            json!({"value":"abc","field":"correlationId","environment":"Production"})
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_run",
            json!({"query_id":query.id,"environment":"Production","days":1})
        )
        .is_err()
    );
    assert!(mcp(&cfg_path, root, "ted_trace_search",json!({"value":"abc","field":"correlationId","environment":"Fixture","streams":["unknown"]})).is_err());
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_trace_search",
            json!({"value":"abc","environment":"Fixture"})
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_run",
            json!({"query_id":query.id,"environment":"Fixture","streams":["unknown"]})
        )
        .is_err()
    );
    for invalid in [
        json!({"value":"abc","environment":"unknown"}),
        json!({"value":"abc","range_seconds":59}),
        json!({"value":"abc","streams":["--profile"]}),
        json!({"value":"abc","url":"https://fixture.invalid"}),
        json!({"value":"abc","argv":["jira","comment"]}),
    ] {
        assert!(mcp(&cfg_path, root, "ted_trace_search", invalid).is_err());
    }
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_run",
            json!({"query_id":"missing","days":1})
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_run",
            json!({"query_id":query.id,"from":from})
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_run",
            json!({"query_id":query.id,"days":32})
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_run",
            json!({"query_id":query.id,"query":"*","days":1})
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_reports",
            json!({"delete":true})
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report_delete",
            json!({"id":id})
        )
        .is_err()
    );
    assert!(
        cli(
            &cfg_path,
            root,
            "analyze",
            &["--query", &query.id, "--from", from]
        )
        .is_err()
    );
    assert!(cli(&cfg_path, root, "trace", &["--range", "59", "abc"]).is_err());
    assert!(!marker.exists(), "invalid calls reached Radar");
    assert_eq!(before, std::fs::read(report_path).unwrap());
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_cli_uses_shared_typed_operations_without_launch_or_unconfirmed_mutation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let radar = fake_radar(root);
    let cfg = root.join("ted.toml");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let toml = format!(
        "version=1\n[radar]\nexecutable={}\nno_daemon=true\ntimeout_seconds=5\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[workflows]\nrunner=false\ndirectory='workflows'\n",
        serde_json::to_string(&radar.to_string_lossy()).unwrap()
    );
    std::fs::write(&cfg, &toml).unwrap();
    let state = root.join("state");
    let input = root.join("request.json");
    let send = |request: Value, yes: bool| {
        std::fs::write(&input, serde_json::to_vec(&request).unwrap()).unwrap();
        let mut args = vec!["--request", input.to_str().unwrap()];
        if yes {
            args.push("--yes");
        }
        cli(&cfg, root, "workspace", &args)
    };
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&toml).unwrap(),
            config_path: cfg.clone(),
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
    let origin = format!("http://127.0.0.1:{port}");

    let key = "DEMO-9";
    let focus_file = state.join("workspace-focus.json");
    let focus = json!({"action":"focus_add","key":key});
    assert!(send(focus.clone(), false).is_err());
    assert!(!focus_file.exists());
    assert!(send(focus.clone(), true).is_err());
    assert_eq!(
        parse(http(port, token, &origin, "/api/workspace", Some(focus)).await)["keys"],
        json!([key])
    );
    let request = json!({"action":"overview"});
    let cli_overview = send(request.clone(), false).unwrap();
    assert_eq!(
        cli_overview,
        parse(http(port, token, &origin, "/api/workspace", Some(request)).await)
    );
    assert_eq!(
        cli_overview,
        mcp(&cfg, root, "ted_workspace_overview", json!({})).unwrap()
    );
    assert_eq!(cli_overview["focus"], json!([key]));

    let attach =
        json!({"action":"copilot_attach","key":key,"cwd":root,"external_id":"opaque-fixture-id"});
    assert!(send(attach.clone(), false).is_err());
    assert!(send(attach.clone(), true).is_err());
    let attached = parse(http(port, token, &origin, "/api/workspace", Some(attach)).await);
    let source = attached["id"].as_str().unwrap();
    let info = json!({"action":"work_get","key":key});
    let work = send(info.clone(), false).unwrap();
    assert_eq!(
        work,
        parse(http(port, token, &origin, "/api/workspace", Some(info.clone())).await)
    );
    assert_eq!(
        work,
        mcp(&cfg, root, "ted_workspace_work_get", json!({"key":key})).unwrap()
    );
    assert_eq!(work["work"]["sessions"].as_array().unwrap().len(), 1);

    let preview = json!({"action":"handoff_preview","key":key,"source_id":source});
    let expected = send(preview.clone(), false).unwrap();
    assert_eq!(
        expected,
        parse(http(port, token, &origin, "/api/workspace", Some(preview)).await)
    );
    assert_eq!(
        expected,
        mcp(
            &cfg,
            root,
            "ted_workspace_handoff_preview",
            json!({"key":key,"source_id":source})
        )
        .unwrap()
    );
    assert_eq!(expected["source_external_id"], "opaque-fixture-id");
    let denied = json!({"action":"handoff_create","key":key,"source_id":source,"context":"fixture summary","confirmed":false});
    assert!(
        send(denied, true).is_err(),
        "--yes is not a substitute for domain confirmation"
    );
    let create = json!({"action":"handoff_create","key":key,"source_id":source,"context":"fixture summary","confirmed":true});
    assert!(send(create.clone(), false).is_err());
    assert_eq!(work, send(info.clone(), false).unwrap());
    assert!(send(create.clone(), true).is_err());
    let created = parse(http(port, token, &origin, "/api/workspace", Some(create)).await);
    let id = created["id"].as_str().unwrap();
    let resume = json!({"action":"resume_info","key":key,"id":id});
    let spec = send(resume.clone(), false).unwrap();
    assert_eq!(
        spec,
        parse(http(port, token, &origin, "/api/workspace", Some(resume)).await)
    );
    assert_eq!(
        spec,
        mcp(
            &cfg,
            root,
            "ted_workspace_resume_info",
            json!({"key":key,"id":id})
        )
        .unwrap()
    );
    assert_eq!(spec["program"], "claude");
    assert_eq!(spec["args"][0], "--session-id");

    // CLI now sees the same handoff record as the UI and MCP. Reject even an
    // otherwise-valid native launch with both confirmations; no subprocess.
    let before = send(info.clone(), false).unwrap();
    assert_eq!(before["work"]["sessions"].as_array().unwrap().len(), 2);
    assert!(
        send(
            json!({"action":"resume","key":key,"id":id,"confirmed":true}),
            true
        )
        .is_err()
    );
    assert!(
        send(
            json!({"action":"focus_add","key":"DEMO-8","argv":["shell"]}),
            true
        )
        .is_err()
    );
    assert!(send(json!({"action":"shell","command":"echo wrong"}), true).is_err());
    assert!(
        send(
            json!({"action":"analysis_approve","key":key,"expected_revision":1,"confirmed":true}),
            true
        )
        .is_err()
    );
    std::fs::write(&input, vec![b' '; 65537]).unwrap();
    assert!(
        cli(
            &cfg,
            root,
            "workspace",
            &["--request", input.to_str().unwrap(), "--yes"]
        )
        .is_err()
    );
    assert_eq!(before, send(info, false).unwrap());
    assert_eq!(cli_overview["focus"], json!(["DEMO-9"]));
    let remove = json!({"action":"focus_remove","key":key});
    assert!(send(remove, true).is_err());
    assert!(send(json!({"action":"session_end","key":key,"id":id}), true).is_err());
    assert!(
        send(
            json!({"action":"package_set","key":key,"id":"p1","status":"done"}),
            true
        )
        .is_err()
    );
    assert_eq!(
        before,
        send(json!({"action":"work_get","key":key}), false).unwrap()
    );
    let prepare = json!({"action":"session_prepare","key":key,"provider":"claude","cwd":root});
    assert!(send(prepare.clone(), false).is_err());
    assert!(send(prepare, true).is_ok());
    assert!(!root.join("approval-writes").exists());
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}
