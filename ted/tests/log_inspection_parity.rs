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
    cmd.arg("--cwd").arg(cwd);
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
            "ted_analyzer_report_inventory",
            "ted_analyzer_report_summary"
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
        assert_eq!(
            summary,
            parse(
                http(
                    port,
                    token,
                    &origin,
                    &format!("/api/log-inspect/{operation}"),
                    Some(json!({}))
                )
                .await
            )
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
    assert_eq!(
        summary,
        parse(
            http(
                port,
                token,
                &origin,
                "/api/log-inspect/trace-search",
                Some(request.clone())
            )
            .await
        )
    );
    assert_eq!(
        summary,
        cli(
            &cfg_path,
            root,
            "log-inspect",
            &[
                "trace-search",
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
    let summary = mcp(&cfg_path, root, "ted_analyzer_run", scan.clone()).unwrap();
    assert_eq!(
        summary,
        parse(
            http(
                port,
                token,
                &origin,
                "/api/log-inspect/analyzer-run",
                Some(scan.clone())
            )
            .await
        )
    );
    assert_eq!(
        summary,
        cli(
            &cfg_path,
            root,
            "log-inspect",
            &[
                "analyzer-run",
                "--query",
                &query.id,
                "--env",
                "Fixture",
                "--stream",
                "s1",
                "--from",
                from,
                "--to",
                to
            ]
        )
        .unwrap()
    );
    assert_eq!(summary["scanned"], ui["scanned"]);
    assert_eq!(summary["partial"], true);
    assert_eq!(summary["requests"], 1);
    assert_eq!(summary["groups"], 1);
    assert!(!summary.to_string().contains("Duplicate"));
    assert!(!summary.to_string().contains("/orders"));
    assert!(!summary.to_string().contains("FIXTURE_SECRET"));
    assert_eq!(summary.as_object().unwrap().len(), 8);

    // A complete collection can contain a transaction without its expected
    // response event. This is a semantic trace outcome, not partial collection.
    let incomplete = json!({"value":"abc-1","field":"correlationId","environment":"Fixture","streams":["s1"],"range_seconds":900});
    let outcome = mcp(&cfg_path, root, "ted_trace_search", incomplete.clone()).unwrap();
    assert_eq!(outcome["total"], 1);
    assert_eq!(outcome["groups"], 1);
    assert_eq!(outcome["complete_groups"], 0);
    assert_eq!(outcome["truncated"], false);
    assert_eq!(outcome["warning_count"], 0);
    assert_eq!(outcome["partial"], false);
    assert_eq!(
        outcome,
        parse(
            http(
                port,
                token,
                &origin,
                "/api/log-inspect/trace-search",
                Some(incomplete)
            )
            .await
        )
    );
    assert_eq!(
        outcome,
        cli(
            &cfg_path,
            root,
            "log-inspect",
            &[
                "trace-search",
                "--field",
                "correlationId",
                "--env",
                "Fixture",
                "--stream",
                "s1",
                "--range",
                "900",
                "abc-1"
            ]
        )
        .unwrap()
    );

    // Empty stream selection means precisely the configured allowlist,
    // never an unfiltered/default-environment query; each adapter bypasses the daemon.
    std::fs::write(root.join("capture-graylog-audit"), "").unwrap();
    let default_scope = json!({"value":"abc-1","field":"correlationId","environment":"Fixture","range_seconds":900});
    let expected = mcp(&cfg_path, root, "ted_trace_search", default_scope.clone()).unwrap();
    assert_eq!(
        expected,
        cli(
            &cfg_path,
            root,
            "log-inspect",
            &[
                "trace-search",
                "--field",
                "correlationId",
                "--env",
                "Fixture",
                "--range",
                "900",
                "abc-1"
            ]
        )
        .unwrap()
    );
    assert_eq!(
        expected,
        parse(
            http(
                port,
                token,
                &origin,
                "/api/log-inspect/trace-search",
                Some(default_scope)
            )
            .await
        )
    );
    let audit = std::fs::read_to_string(root.join("graylog-audit")).unwrap();
    let lines = audit.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 9);
    for row in &lines {
        assert!(row.contains("--graylog-environment test"));
        assert!(row.contains("--no-daemon"));
        assert!(
            row.contains("--stream-id s1")
                || row.contains("--stream-id s2")
                || row.contains("--stream-id bad")
        );
    }
    for stream in ["s1", "s2", "bad"] {
        assert_eq!(
            lines
                .iter()
                .filter(|row| row.contains(&format!("--stream-id {stream}")))
                .count(),
            3
        );
    }
    std::fs::remove_file(root.join("capture-graylog-audit")).unwrap();

    // Malformed upstream can exceed its requested page limit; aggregate caps
    // still hold, and hitting the Analyzer message limit reports partial.
    std::fs::write(root.join("graylog-overfull"), "").unwrap();
    let trace_budget = json!({"value":"fixture","field":"correlationId","environment":"Fixture","streams":["s1"],"range_seconds":900});
    let trace_summary = mcp(&cfg_path, root, "ted_trace_search", trace_budget.clone()).unwrap();
    assert_eq!(trace_summary["total"], 2);
    assert_eq!(trace_summary["partial"], true);
    assert_eq!(
        trace_summary,
        parse(
            http(
                port,
                token,
                &origin,
                "/api/log-inspect/trace-search",
                Some(trace_budget)
            )
            .await
        )
    );
    let budget_cfg = root.join("budget.toml");
    std::fs::write(
        &budget_cfg,
        toml.replace("max_requests=1", "max_requests=1\nmax_messages=3"),
    )
    .unwrap();
    let bounded = mcp(&budget_cfg, root, "ted_analyzer_run", scan.clone()).unwrap();
    assert_eq!(bounded["scanned"], 3);
    assert_eq!(bounded["partial"], true);
    assert_eq!(
        bounded,
        cli(
            &budget_cfg,
            root,
            "log-inspect",
            &[
                "analyzer-run",
                "--query",
                &query.id,
                "--env",
                "Fixture",
                "--stream",
                "s1",
                "--from",
                from,
                "--to",
                to
            ]
        )
        .unwrap()
    );
    std::fs::remove_file(root.join("graylog-overfull")).unwrap();

    // None of the three aggregate read surfaces creates a saved report.
    assert!(!state.join("analyzer-reports.json").exists());
    assert!(
        http(
            port,
            token,
            &origin,
            "/api/log-inspect/analyzer-reports",
            Some(json!({}))
        )
        .await
        .starts_with("HTTP/1.1 404")
    );
    assert!(cli(&cfg_path, root, "log-inspect", &["reports"]).is_err());

    let marker = root.join("graylog-args");
    if marker.exists() {
        std::fs::remove_file(&marker).unwrap();
    }
    assert!(
        http(
            port,
            "bad-token",
            &origin,
            "/api/log-inspect/trace-search",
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
            "/api/log-inspect/analyzer-run",
            Some(scan.clone())
        )
        .await
        .starts_with("HTTP/1.1 403")
    );
    assert!(
        http(
            port,
            token,
            &origin,
            "/api/log-inspect/unknown",
            Some(json!({}))
        )
        .await
        .starts_with("HTTP/1.1 404")
    );

    let disabled = root.join("disabled.toml");
    std::fs::write(
        &disabled,
        toml.replace("mcp_summary=true", "mcp_summary=false"),
    )
    .unwrap();
    assert!(mcp(&disabled, root, "ted_trace_search", request.clone()).is_err());
    assert!(mcp(&disabled, root, "ted_analyzer_run", scan.clone()).is_err());
    assert!(
        cli(
            &disabled,
            root,
            "log-inspect",
            &[
                "trace-search",
                "--field",
                "correlationId",
                "--env",
                "Fixture",
                "abc"
            ]
        )
        .is_err()
    );
    assert!(
        cli(
            &disabled,
            root,
            "log-inspect",
            &[
                "analyzer-run",
                "--query",
                &query.id,
                "--env",
                "Fixture",
                "--days",
                "1"
            ]
        )
        .is_err()
    );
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
    for (label, broken) in [
        (
            "no-environment",
            toml.replace("graylog_environment=\"test\"", "graylog_environment=\"\""),
        ),
        (
            "duplicate-stream",
            toml.replace("{id=\"s2\",label=\"Two\"}", "{id=\"s1\",label=\"Two\"}"),
        ),
    ] {
        let cfg = root.join(format!("{label}.toml"));
        std::fs::write(&cfg, &broken).unwrap();
        assert_ne!(broken, toml);
        assert!(mcp(&cfg, root, "ted_trace_search", request.clone()).is_err());
        assert!(
            cli(
                &cfg,
                root,
                "log-inspect",
                &[
                    "trace-search",
                    "--field",
                    "correlationId",
                    "--env",
                    "Fixture",
                    "abc"
                ]
            )
            .is_err()
        );
    }
    for invalid in [
        json!({"value":"abc","field":"correlationId","environment":"Production"}),
        json!({"value":"abc","field":"correlationId","environment":"Fixture","range_seconds":59}),
        json!({"value":"abc","field":"correlationId","environment":"Fixture","streams":["unknown"]}),
        json!({"value":"abc","field":"correlationId","environment":"Fixture","streams":["s1","s1"]}),
        json!({"value":"abc","environment":"Fixture"}),
        json!({"value":"abc","field":"correlationId","environment":"Fixture","url":"https://fixture.invalid"}),
        json!({"value":"abc","field":"correlationId","environment":"Fixture","argv":["jira","comment"]}),
    ] {
        assert!(mcp(&cfg_path, root, "ted_trace_search", invalid.clone()).is_err());
        assert!(
            http(
                port,
                token,
                &origin,
                "/api/log-inspect/trace-search",
                Some(invalid)
            )
            .await
            .starts_with("HTTP/1.1 400")
        );
    }
    for invalid in [
        json!({"query_id":query.id,"environment":"Production","days":1}),
        json!({"query_id":query.id,"environment":"Fixture","streams":["unknown"]}),
        json!({"query_id":"missing","environment":"Fixture","days":1}),
        json!({"query_id":query.id,"environment":"Fixture","from":from}),
        json!({"query_id":query.id,"environment":"Fixture","days":32}),
        json!({"query_id":query.id,"environment":"Fixture","from":from,"to":to,"days":1}),
        json!({"query_id":query.id,"environment":"Fixture","query":"*","days":1}),
    ] {
        assert!(mcp(&cfg_path, root, "ted_analyzer_run", invalid.clone()).is_err());
        assert!(
            http(
                port,
                token,
                &origin,
                "/api/log-inspect/analyzer-run",
                Some(invalid)
            )
            .await
            .starts_with("HTTP/1.1 400")
        );
    }
    assert!(
        cli(
            &cfg_path,
            root,
            "log-inspect",
            &[
                "analyzer-run",
                "--query",
                &query.id,
                "--env",
                "Fixture",
                "--from",
                from
            ]
        )
        .is_err()
    );
    assert!(
        cli(
            &cfg_path,
            root,
            "log-inspect",
            &[
                "trace-search",
                "--field",
                "correlationId",
                "--env",
                "Fixture",
                "--range",
                "59",
                "abc"
            ]
        )
        .is_err()
    );
    assert!(mcp(&cfg_path, root, "ted_analyzer_reports", json!({})).is_err());
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report_delete",
            json!({"id":"1"})
        )
        .is_err()
    );
    assert!(!marker.exists(), "invalid calls reached Radar");

    // Wrong typed strings and unknown keys must not be reflected in
    // MCP/HTTP error text. Test both Serde error shapes for all four operations.
    const INPUT_SECRET: &str = "FIXTURE_SECRET_INPUT_FIELD_OR_VALUE";
    let unknown = json!({(INPUT_SECRET): true});
    for (operation, tool, invalid) in [
        ("trace-config", "ted_trace_config", unknown.clone()),
        ("analyzer-config", "ted_analyzer_config", unknown.clone()),
        ("trace-search", "ted_trace_search", unknown.clone()),
        ("analyzer-run", "ted_analyzer_run", unknown.clone()),
        (
            "trace-search",
            "ted_trace_search",
            json!({"value":"abc","field":"correlationId","environment":"Fixture","range_seconds":INPUT_SECRET}),
        ),
        (
            "analyzer-run",
            "ted_analyzer_run",
            json!({"query_id":query.id,"environment":"Fixture","days":INPUT_SECRET}),
        ),
    ] {
        let mcp_error = mcp(&cfg_path, root, tool, invalid.clone()).unwrap_err();
        assert!(mcp_error.contains("Invalid log inspection arguments"));
        assert!(!mcp_error.contains(INPUT_SECRET));
        let response = http(
            port,
            token,
            &origin,
            &format!("/api/log-inspect/{operation}"),
            Some(invalid),
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 400"));
        assert!(response.contains("Invalid log inspection arguments"));
        assert!(!response.contains(INPUT_SECRET));
    }
    // CLI has named arguments rather than a JSON decoder. Its shared
    // semantic rejection paths must likewise not reflect invalid field/query/time.
    for args in [
        vec![
            "trace-search",
            "--field",
            INPUT_SECRET,
            "--env",
            "Fixture",
            "abc-1",
        ],
        vec![
            "trace-search",
            "--field",
            "correlationId",
            "--env",
            INPUT_SECRET,
            "abc-1",
        ],
        vec![
            "analyzer-run",
            "--query",
            INPUT_SECRET,
            "--env",
            "Fixture",
            "--days",
            "1",
        ],
        vec![
            "analyzer-run",
            "--query",
            &query.id,
            "--env",
            "Fixture",
            "--from",
            INPUT_SECRET,
            "--to",
            to,
        ],
    ] {
        let cli_error = cli(&cfg_path, root, "log-inspect", &args).unwrap_err();
        assert!(!cli_error.contains(INPUT_SECRET));
    }
    assert!(
        !marker.exists(),
        "invalid secret-bearing calls reached Radar"
    );

    // Corrupt, oversized or linked query store must fail closed without leaking its contents.
    let query_path = state.join("analyzer-queries.json");
    let before = std::fs::read(&query_path).unwrap();
    for bad in [
        b"FIXTURE_SECRET_MALFORMED".to_vec(),
        vec![b' '; 512 * 1024 + 1],
    ] {
        std::fs::write(&query_path, bad).unwrap();
        let e = mcp(&cfg_path, root, "ted_analyzer_config", json!({})).unwrap_err();
        assert!(!e.contains("FIXTURE_SECRET"));
        assert!(cli(&cfg_path, root, "log-inspect", &["analyzer-config"]).is_err());
        assert!(
            http(
                port,
                token,
                &origin,
                "/api/log-inspect/analyzer-config",
                Some(json!({}))
            )
            .await
            .starts_with("HTTP/1.1 400")
        );
        assert!(mcp(&cfg_path, root, "ted_analyzer_run", scan.clone()).is_err());
    }
    std::fs::write(&query_path, &before).unwrap();
    let linked = root.join("linked-queries");
    std::fs::hard_link(&query_path, &linked).unwrap();
    assert!(mcp(&cfg_path, root, "ted_analyzer_config", json!({})).is_err());
    assert!(cli(&cfg_path, root, "log-inspect", &["analyzer-config"]).is_err());
    std::fs::remove_file(&linked).unwrap();
    assert_eq!(before, std::fs::read(&query_path).unwrap());
    #[cfg(unix)]
    {
        std::fs::rename(&query_path, &linked).unwrap();
        std::os::unix::fs::symlink(&linked, &query_path).unwrap();
        assert!(mcp(&cfg_path, root, "ted_analyzer_config", json!({})).is_err());
        assert!(cli(&cfg_path, root, "log-inspect", &["analyzer-config"]).is_err());
        std::fs::remove_file(&query_path).unwrap();
        std::fs::rename(&linked, &query_path).unwrap();
    }
    assert!(!marker.exists(), "invalid store reached Radar");
    assert_eq!(before, std::fs::read(&query_path).unwrap());
    assert!(!state.join("analyzer-reports.json").exists());
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}
