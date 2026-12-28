//! Local-only analysis approval parity across actual CLI, stdio MCP and authenticated HTTP.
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

fn mcp(cfg: &Path, cwd: &Path, name: &str, args: Value) -> Result<Value, String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["mcp", "--config"])
        .arg(cfg)
        .arg("--cwd")
        .arg(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let req = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
    writeln!(child.stdin.take().unwrap(), "{req}").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    let result = &value["result"];
    let body = result["content"][0]["text"].as_str().unwrap();
    if result["isError"] == true {
        Err(body.into())
    } else {
        Ok(serde_json::from_str(body).unwrap())
    }
}

fn cli(cfg: &Path, cwd: &Path, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["work", "--config"])
        .arg(cfg)
        .arg("--cwd")
        .arg(cwd)
        .arg("analysis")
        .args(args)
        .output()
        .unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

async fn http(port: u16, token: &str, origin: &str, url: &str, body: Option<Value>) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.map(|v| v.to_string()).unwrap_or_default();
    let request = format!(
        "{method} {url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(15), stream.read_to_end(&mut bytes))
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
async fn same_session_approval_matches_cli_http_and_stdio_mcp_without_launch_or_duplicate() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let config = format!(
        r#"version=1
[radar]
executable={}
no_daemon=true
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
"#,
        serde_json::to_string(&root.join("never-run-radar").to_string_lossy()).unwrap()
    );
    let cfg_path = root.join("ted.toml");
    std::fs::write(&cfg_path, &config).unwrap();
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
    let uri = "/api/workspace";
    let key = "DEMO-61";
    let cli_start = cli(&cfg_path, root, &["start", key, "--provider", "copilot"]).unwrap();
    let start = parse(
        http(
            port,
            token,
            &origin,
            uri,
            Some(json!({"action":"analysis_start","key":key,"provider":"copilot"})),
        )
        .await,
    );
    assert_eq!(cli_start, start);
    let id = start["id"].clone();
    let source = start["work"]["sessions"][0].clone();
    let draft = json!({"problem":"Problem","requirements":"Rule","assumptions":"","acceptance_criteria":"Evidence","open_questions":"","decisions_risks":""});
    parse(
        http(
            port,
            token,
            &origin,
            uri,
            Some(json!({"action":"analysis_save","key":key,"expected_revision":0,"draft":draft})),
        )
        .await,
    );
    let work_path = root.join("state/work/DEMO-61/work.json");
    let prior = std::fs::read(&work_path).unwrap();
    let draft_path = root.join("draft.json");
    std::fs::write(&draft_path, serde_json::to_vec(&draft).unwrap()).unwrap();
    let draft_path_str = draft_path.to_str().unwrap();
    let unchanged = cli(
        &cfg_path,
        root,
        &[
            "save",
            key,
            "--expected-revision",
            "1",
            "--draft",
            draft_path_str,
        ],
    )
    .unwrap();
    assert_eq!(unchanged["analysis"]["revision"], 1);
    assert_eq!(std::fs::read(&work_path).unwrap(), prior);
    // Bad file input and missing explicit approval must fail without mutation.
    let oversized = root.join("oversized.json");
    std::fs::write(&oversized, vec![b' '; 256 * 1024 + 1]).unwrap();
    assert!(
        cli(
            &cfg_path,
            root,
            &[
                "save",
                key,
                "--expected-revision",
                "1",
                "--draft",
                oversized.to_str().unwrap()
            ]
        )
        .is_err()
    );
    for args in [
        vec![
            "approve",
            key,
            "--expected-revision",
            "1",
            "--mode",
            "same-session",
        ],
        vec![
            "approve",
            key,
            "--expected-revision",
            "0",
            "--confirmed",
            "--mode",
            "same-session",
        ],
        vec![
            "approve",
            key,
            "--expected-revision",
            "1",
            "--confirmed",
            "--mode",
            "same-session",
            "--provider",
            "claude",
        ],
        vec![
            "approve",
            key,
            "--expected-revision",
            "1",
            "--confirmed",
            "--mode",
            "invalid",
        ],
        vec![
            "save",
            key,
            "--expected-revision",
            "0",
            "--draft",
            draft_path_str,
        ],
    ] {
        assert!(cli(&cfg_path, root, &args).is_err());
        assert_eq!(std::fs::read(&work_path).unwrap(), prior);
    }

    let approval = json!({"key":key,"expected_revision":1,"confirmed":true,"provider":"copilot","mode":"same_session"});
    // Unknown mode, stale revision, missing confirmation and cross-provider same mode all fail before writes.
    for invalid in [
        json!({"key":key,"expected_revision":1,"confirmed":false,"mode":"same_session"}),
        json!({"key":key,"expected_revision":0,"confirmed":true,"mode":"same_session"}),
        json!({"key":key,"expected_revision":1,"confirmed":true,"mode":"invalid"}),
        json!({"key":key,"expected_revision":1,"confirmed":true,"provider":"claude","mode":"same_session"}),
    ] {
        assert!(
            mcp(
                &cfg_path,
                root,
                "ted_workspace_analysis_approve",
                invalid.clone()
            )
            .is_err()
        );
        let mut http_body = invalid;
        http_body["action"] = json!("analysis_approve");
        assert!(
            !http(port, token, &origin, uri, Some(http_body))
                .await
                .starts_with("HTTP/1.1 200")
        );
        assert_eq!(std::fs::read(&work_path).unwrap(), prior);
    }
    let mut http_body = approval.clone();
    http_body["action"] = json!("analysis_approve");
    assert!(
        http(port, "bad", &origin, uri, Some(http_body.clone()))
            .await
            .starts_with("HTTP/1.1 401")
    );
    assert!(
        http(
            port,
            token,
            "https://wrong.invalid",
            uri,
            Some(http_body.clone())
        )
        .await
        .starts_with("HTTP/1.1 403")
    );
    assert_eq!(std::fs::read(&work_path).unwrap(), prior);

    // Agents cannot approve: CLI and MCP fail closed, and HTTP needs a proof that only
    // the desktop window can mint (here the test plays the window, in-process).
    assert!(
        cli(
            &cfg_path,
            root,
            &[
                "approve",
                key,
                "--expected-revision",
                "1",
                "--confirmed",
                "--provider",
                "copilot",
                "--mode",
                "same-session"
            ],
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_workspace_analysis_approve",
            approval.clone()
        )
        .is_err()
    );
    let mut forged = approval.clone();
    forged["proof"] = json!("0123456789abcdef0123456789abcdef");
    assert!(mcp(&cfg_path, root, "ted_workspace_analysis_approve", forged).is_err());
    assert!(
        !http(port, token, &origin, uri, Some(http_body.clone()))
            .await
            .starts_with("HTTP/1.1 200")
    );
    let store = ted::work::Store::new(&root.join("state"));
    let mint = |provider, mode| {
        let binding = store
            .analysis_approval_binding(key, 1, provider, mode, false, "")
            .unwrap();
        ted::approval_proof::mint(binding).unwrap()
    };
    use ted::{analysis_work::DevelopmentMode, workspace::CliProvider};
    for (provider, mode) in [
        (CliProvider::Claude, DevelopmentMode::SameSession),
        (CliProvider::Copilot, DevelopmentMode::NewSession),
    ] {
        let mut wrong = http_body.clone();
        wrong["proof"] = json!(mint(provider, mode));
        assert!(
            !http(port, token, &origin, uri, Some(wrong))
                .await
                .starts_with("HTTP/1.1 200")
        );
        assert_eq!(std::fs::read(&work_path).unwrap(), prior);
    }
    let proof = mint(CliProvider::Copilot, DevelopmentMode::SameSession);
    let mut proven = http_body.clone();
    proven["proof"] = json!(proof);
    let http_approved = parse(http(port, token, &origin, uri, Some(proven.clone())).await);
    assert_eq!(http_approved["id"], id);
    assert_eq!(http_approved["work"]["sessions"], json!([source]));
    let http_info = parse(
        http(
            port,
            token,
            &origin,
            uri,
            Some(json!({"action":"analysis_get","key":key})),
        )
        .await,
    );
    let mcp_info = mcp(
        &cfg_path,
        root,
        "ted_workspace_analysis_get",
        json!({"key":key}),
    )
    .unwrap();
    assert_eq!(http_info, mcp_info);
    assert_eq!(cli(&cfg_path, root, &["get", key]).unwrap(), http_info);

    assert_eq!(http_info["ready"], true);
    assert_eq!(http_info["development_mode"], "same_session");
    assert_eq!(http_info["development_session"], source);
    assert!(http_info["development_prompt"].is_string());
    let context = parse(http(port, token, &origin, "/api/work/DEMO-61", None).await);
    assert_eq!(context["development_ready"], true);
    let mut changed = draft;
    changed["requirements"] = json!("Updated");
    std::fs::write(&draft_path, serde_json::to_vec(&changed).unwrap()).unwrap();
    let updated = cli(
        &cfg_path,
        root,
        &[
            "save",
            key,
            "--expected-revision",
            "1",
            "--draft",
            draft_path_str,
        ],
    )
    .unwrap();
    assert_eq!(updated["analysis"]["revision"], 2);
    let mcp_updated = mcp(
        &cfg_path,
        root,
        "ted_workspace_analysis_save",
        json!({"key":key,"expected_revision":2,"draft":changed}),
    )
    .unwrap();
    assert_eq!(mcp_updated, updated);
    let stale = parse(
        http(
            port,
            token,
            &origin,
            uri,
            Some(json!({"action":"analysis_get","key":key})),
        )
        .await,
    );
    assert_eq!(stale["ready"], false);
    assert_eq!(cli(&cfg_path, root, &["get", key]).unwrap(), stale);
    assert_eq!(stale["development_prompt"], Value::Null);
    assert_eq!(stale["development_session"], Value::Null);
    assert_eq!(stale["analysis_session"], source);
    let spec = mcp(
        &cfg_path,
        root,
        "ted_workspace_resume_info",
        json!({"key":key,"id":id}),
    )
    .unwrap();
    assert_eq!(
        spec["new_session"], true,
        "approval does not launch existing prepared analysis"
    );
    assert_eq!(spec["session_id"], source["external_id"]);
    assert!(
        spec["initial_prompt"]
            .as_str()
            .unwrap()
            .contains("Analiz aşamasında kod değişikliği")
    );
    // Stale approval at r2: replaying the r1 proof or sending none writes nothing.
    let body2 =
        json!({"action":"analysis_approve","key":key,"expected_revision":2,"confirmed":true});
    assert!(
        !http(port, token, &origin, uri, Some(body2.clone()))
            .await
            .starts_with("HTTP/1.1 200")
    );
    let mut replay = body2.clone();
    replay["proof"] = json!(proof);
    assert!(
        !http(port, token, &origin, uri, Some(replay))
            .await
            .starts_with("HTTP/1.1 200")
    );
    let p2 = ted::approval_proof::mint(
        store
            .analysis_approval_binding(
                key,
                2,
                CliProvider::Copilot,
                DevelopmentMode::SameSession,
                false,
                "",
            )
            .unwrap(),
    )
    .unwrap();
    let mut body2 = body2;
    body2["proof"] = json!(p2);
    let reapproved = parse(http(port, token, &origin, uri, Some(body2)).await);
    assert_eq!(reapproved["id"], id);
    assert_eq!(reapproved["work"]["sessions"], json!([source]));
    let retry_args = [
        "retry",
        key,
        "--id",
        id.as_str().unwrap(),
        "--external-id",
        source["external_id"].as_str().unwrap(),
    ];
    let before_retry = std::fs::read(&work_path).unwrap();
    assert!(cli(&cfg_path, root, &retry_args).is_err());
    let mut confirmed_retry = retry_args.to_vec();
    confirmed_retry.push("--confirmed");
    assert_eq!(
        cli(&cfg_path, root, &confirmed_retry).unwrap(),
        json!({"ok":true})
    );
    assert_eq!(
        std::fs::read(&work_path).unwrap(),
        before_retry,
        "retry of unlaunched session is idempotent and never launches"
    );
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
