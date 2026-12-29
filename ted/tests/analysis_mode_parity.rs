//! Local-only analysis approval parity across actual stdio MCP and authenticated HTTP.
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
async fn same_session_approval_matches_http_and_stdio_mcp_without_launch_or_duplicate() {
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
    let preview = mcp(
        &cfg_path,
        root,
        "ted_workspace_analysis_get",
        json!({"key":key}),
    )
    .unwrap();
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ted"))
            .args(["work", "--config"])
            .arg(&cfg_path)
            .arg("--cwd")
            .arg(root)
            .args(args)
            .output()
            .unwrap()
    };
    let out = cli(&["analysis", "get", key]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        preview
    );
    let out = cli(&["analysis", "start", key, "--provider", "copilot"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["id"],
        id
    );
    let draft_path = root.join("draft.json");
    std::fs::write(&draft_path, serde_json::to_vec(&draft).unwrap()).unwrap();
    let out = cli(&[
        "analysis",
        "save",
        key,
        "--expected-revision",
        "1",
        "--draft",
        draft_path.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read(&work_path).unwrap(),
        prior,
        "idempotent CLI save"
    );
    let request_path = root.join("workspace.json");
    std::fs::write(
        &request_path,
        serde_json::to_vec(&json!({"action":"work_get","key":key})).unwrap(),
    )
    .unwrap();
    let generic = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["workspace", "--config"])
        .arg(&cfg_path)
        .arg("--cwd")
        .arg(root)
        .arg("--request")
        .arg(&request_path)
        .output()
        .unwrap();
    assert!(
        generic.status.success(),
        "{}",
        String::from_utf8_lossy(&generic.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&generic.stdout).unwrap(),
        mcp(
            &cfg_path,
            root,
            "ted_workspace_work_get",
            json!({"key":key})
        )
        .unwrap()
    );
    std::fs::write(
        &request_path,
        serde_json::to_vec(
            &json!({"action":"analysis_approve","key":key,"expected_revision":1,"confirmed":true}),
        )
        .unwrap(),
    )
    .unwrap();
    let denied = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["workspace", "--config"])
        .arg(&cfg_path)
        .arg("--cwd")
        .arg(root)
        .arg("--request")
        .arg(&request_path)
        .arg("--yes")
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert_eq!(std::fs::read(&work_path).unwrap(), prior);
    let fingerprint = preview["same_session_candidate"]["fingerprint"]
        .as_str()
        .unwrap();
    assert_eq!(
        preview["same_session_candidate"]["binding"]["external_id"],
        source["external_id"]
    );
    assert_eq!(
        preview["same_session_candidate"]["binding"]["cwd"],
        source["cwd"]
    );
    let approval = json!({"key":key,"expected_revision":1,"confirmed":true,"provider":"copilot","mode":"same_session","expected_same_session":fingerprint});
    // Unknown mode, stale revision, missing confirmation and cross-provider same mode all fail before writes.
    for invalid in [
        json!({"key":key,"expected_revision":1,"confirmed":false,"mode":"same_session","expected_same_session":fingerprint}),
        json!({"key":key,"expected_revision":0,"confirmed":true,"mode":"same_session","expected_same_session":fingerprint}),
        json!({"key":key,"expected_revision":1,"confirmed":true,"mode":"invalid","expected_same_session":fingerprint}),
        json!({"key":key,"expected_revision":1,"confirmed":true,"provider":"claude","mode":"same_session","expected_same_session":fingerprint}),
        json!({"key":key,"expected_revision":1,"confirmed":true,"mode":"same_session"}),
        json!({"key":key,"expected_revision":1,"confirmed":true,"mode":"same_session","expected_same_session":"wrong"}),
        json!({"key":key,"expected_revision":1,"confirmed":true,"mode":"new_session","expected_same_session":fingerprint}),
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

    // Even an exact optimistic fingerprint is not a human proof.
    assert!(mcp(&cfg_path, root, "ted_workspace_analysis_approve", approval).is_err());
    assert!(
        !http(port, token, &origin, uri, Some(http_body))
            .await
            .starts_with("HTTP/1.1 200")
    );
    assert_eq!(std::fs::read(&work_path).unwrap(), prior);
    let output = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["work", "--config"])
        .arg(&cfg_path)
        .arg("--cwd")
        .arg(root)
        .args([
            "analysis",
            "approve",
            key,
            "--expected-revision",
            "1",
            "--confirmed",
            "--mode",
            "same-session",
            "--provider",
            "copilot",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("TED masaüstündeki yerel insan onayı"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read(&work_path).unwrap(), prior);
    let store = ted::work::Store::new(&root.join("state"));
    let w = store.load(key).unwrap();
    let content = ted::analysis_work::NativeContentApproval {
        expected_revision: 1,
        expected_draft_digest: ted::analysis_work::draft_digest(w.analysis.as_ref().unwrap()),
        expected_package_digest: w.package_binding_digest(),
        accept_questions: false,
        question_reason: String::new(),
    };
    let (content_exact, _) = store
        .native_content_approval_prepare(key, &content)
        .unwrap();
    let content_proof =
        ted::approval_proof::mint_in_epoch(content_exact, ted::approval_proof::epoch()).unwrap();
    let after_content = store
        .native_content_approval_apply(key, &content, &content_proof)
        .unwrap();
    assert!(!after_content.development_ready());
    assert_eq!(json!(after_content.sessions), json!([source]));
    let bytes_after_content = std::fs::read(&work_path).unwrap();
    assert!(
        store
            .native_content_approval_apply(key, &content, &content_proof)
            .is_err()
    );
    assert_eq!(std::fs::read(&work_path).unwrap(), bytes_after_content);
    let local = store.analysis_get(key).unwrap();
    let content_digest = local["content_review_digest"].as_str().unwrap().to_owned();
    assert_eq!(local["ready"], false);
    assert_eq!(local["development_prompt"], Value::Null);
    assert_eq!(local["development_session"], Value::Null);
    assert!(local["analysis"]["approval"].is_null());
    assert!(local["analysis"].get("same_session_approval").is_none());
    assert_eq!(
        local["analysis"]["content_approvals"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        local,
        mcp(
            &cfg_path,
            root,
            "ted_workspace_analysis_get",
            json!({"key":key})
        )
        .unwrap()
    );
    assert_eq!(
        local,
        parse(
            http(
                port,
                token,
                &origin,
                uri,
                Some(json!({"action":"analysis_get","key":key}))
            )
            .await
        )
    );
    let cli = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["work", "--config"])
        .arg(&cfg_path)
        .arg("--cwd")
        .arg(root)
        .args(["analysis", "get", key])
        .output()
        .unwrap();
    assert!(cli.status.success());
    assert_eq!(serde_json::from_slice::<Value>(&cli.stdout).unwrap(), local);
    let context = parse(http(port, token, &origin, "/api/work/DEMO-61", None).await);
    assert_eq!(context["content_review_digest"], content_digest);
    assert_eq!(context["development_ready"], false);
    // No MCP/HTTP or CLI write authority for the new native-only operation.
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_workspace_analysis_approve_content",
            json!({"key":key})
        )
        .is_err()
    );
    assert!(
        !http(
            port,
            token,
            &origin,
            uri,
            Some(json!({"action":"analysis_approve_content","key":key}))
        )
        .await
        .starts_with("HTTP/1.1 200")
    );
    assert_eq!(std::fs::read(&work_path).unwrap(), bytes_after_content);
    let review = ted::analysis_work::NativeApproval {
        expected_content_digest: Some(content_digest),
        expected_revision: 1,
        expected_draft_digest: ted::analysis_work::draft_digest(w.analysis.as_ref().unwrap()),
        expected_package_digest: w.package_binding_digest(),
        expected_same_session: Some(fingerprint.into()),
        provider: ted::workspace::CliProvider::Copilot,
        mode: ted::analysis_work::DevelopmentMode::SameSession,
        accept_questions: false,
        question_reason: String::new(),
    };
    // Only the native IPC may call this in the binary, after an OS dialog.
    // This in-process synthetic fixture exercises exact redemption, not the OS dialog.
    let mut stale_review = review.clone();
    stale_review.expected_content_digest = None;
    assert!(store.native_approval_prepare(key, &stale_review).is_err());
    stale_review.expected_content_digest = Some("f".repeat(64));
    assert!(store.native_approval_prepare(key, &stale_review).is_err());
    assert_eq!(std::fs::read(&work_path).unwrap(), bytes_after_content);
    let (exact, _) = store.native_approval_prepare(key, &review).unwrap();
    let proof = ted::approval_proof::mint_in_epoch(exact, ted::approval_proof::epoch()).unwrap();
    let (approved, approved_id) = store.native_approval_apply(key, &review, &proof).unwrap();
    assert!(store.native_approval_apply(key, &review, &proof).is_err());
    let mcp_approved = json!({"id":approved_id,"work":approved});
    assert_eq!(mcp_approved["id"], id);
    assert_eq!(mcp_approved["work"]["sessions"], json!([source]));
    assert!(mcp_approved["work"]["analysis"]["approval"].is_null());
    assert_eq!(
        mcp_approved["work"]["analysis"]["same_session_approval"]["revision"],
        1
    );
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
    assert_eq!(http_info["ready"], true);
    assert_eq!(http_info["development_mode"], "same_session");
    assert_eq!(http_info["development_session"], source);
    assert!(http_info["development_prompt"].is_string());
    let context = parse(http(port, token, &origin, "/api/work/DEMO-61", None).await);
    assert_eq!(context["development_ready"], true);
    let mut changed = draft;
    changed["requirements"] = json!("Updated");
    mcp(
        &cfg_path,
        root,
        "ted_workspace_analysis_save",
        json!({"key":key,"expected_revision":1,"draft":changed}),
    )
    .unwrap();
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
    assert!(!http(port,token,&origin,uri,Some(json!({"action":"analysis_approve","key":key,"expected_revision":2,"confirmed":true,"mode":"same_session","expected_same_session":fingerprint}))).await.starts_with("HTTP/1.1 200"));
    let w = store.load(key).unwrap();
    let review = ted::analysis_work::NativeApproval {
        expected_content_digest: None,
        expected_revision: 2,
        expected_draft_digest: ted::analysis_work::draft_digest(w.analysis.as_ref().unwrap()),
        expected_package_digest: w.package_binding_digest(),
        ..review
    };
    let (exact, _) = store.native_approval_prepare(key, &review).unwrap();
    let proof = ted::approval_proof::mint_in_epoch(exact, ted::approval_proof::epoch()).unwrap();
    let (approved, approved_id) = store.native_approval_apply(key, &review, &proof).unwrap();
    assert_eq!(json!(approved_id), id);
    assert_eq!(json!(approved.sessions), json!([source]));
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
