//! Epic PR gate through the actual CLI, STDIO MCP and authenticated HTTP daemon
//! over a synthetic fake Radar: one rule, same verdict, no network.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn radar(root: &Path) -> PathBuf {
    let bin = root.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args(["--edition=2021", "tests/fixtures/fake-epic-radar.rs", "-o"])
            .arg(&bin)
            .status()
            .unwrap()
            .success()
    );
    bin
}
fn ted(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
    cmd.current_dir(root);
    cmd
}
fn cli(root: &Path, extra: &[&str]) -> Output {
    ted(root)
        .args(["pr", "epic-check", "--config"])
        .arg(root.join("ted.toml"))
        .arg("--cwd")
        .arg(root)
        .args([
            "--environment",
            "test",
            "--project",
            "DEMO",
            "--repo",
            "svc",
        ])
        .args([
            "--deployment-key",
            "svc-a",
            "--epic-ref",
            "epic/example",
            "--pr",
            "7",
        ])
        .args(extra)
        .output()
        .unwrap()
}
fn rpc(root: &Path, name: &str, args: Value) -> Value {
    let mut child = ted(root)
        .args(["mcp", "--config"])
        .arg(root.join("ted.toml"))
        .arg("--cwd")
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut pipe = child.stdin.take().unwrap();
        writeln!(
            pipe,
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})
        )
        .unwrap();
        writeln!(
            pipe,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        let call = if name == "tools/list" {
            json!({"jsonrpc":"2.0","id":2,"method":name})
        } else {
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":args}})
        };
        writeln!(pipe, "{call}").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines = String::from_utf8(out.stdout).unwrap();
    serde_json::from_str::<Value>(lines.lines().last().unwrap()).unwrap()["result"].clone()
}
fn tool_ok(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
}
async fn http(port: u16, token: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(format!("{method} /api{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(15), stream.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = text.split_once("\r\n\r\n").unwrap().1;
    (
        status,
        serde_json::from_str(body).unwrap_or_else(|_| json!(body)),
    )
}
fn body(env: &str) -> Value {
    json!({"environment":env,"project":"DEMO","repo":"svc","deployment_key":"svc-a","epic_ref":"epic/example","pr":7})
}
fn calls(root: &Path) -> usize {
    std::fs::read_to_string(root.join("calls"))
        .map(|t| t.lines().count())
        .unwrap_or(0)
}
fn stable(mut v: Value) -> Value {
    for k in ["checked_at", "read_at", "valid_only_for"] {
        v.as_object_mut().unwrap().remove(k);
    }
    v
}
fn names(v: &Value) -> Vec<String> {
    v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["passed"] == false)
        .map(|c| c["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn epic_verdict_is_identical_on_cli_mcp_and_http_and_refuses_safely() {
    use chrono::Datelike;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let fake = radar(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let other_day = (chrono::Local::now().weekday().num_days_from_monday() + 3) % 7 + 1;
    let cfg = format!(
        "version=1\n[radar]\nexecutable={}\n[daemon]\nport={port}\nstate_dir='state'\n[workflows]\ndirectory='workflows'\nrunner=false\n[worklog]\nworkdays=[{other_day}]\nauto_send=false\nnotify=false\n[update]\nenabled=false\n[deploy]\nenabled=false\nrepos=['DEMO/svc']\n[[deploy.environments]]\nname='test'\njql='x'\n[pr_gate]\nenabled=false\n[jenkins]\nenabled=false\n[epic_pr]\nenabled=true\n[[epic_pr.allow]]\nenvironment='test'\nproject='DEMO'\nrepo='svc'\ndeployment_key='svc-a'\nepic_ref='epic/example'\npurpose='test'\n",
        toml::Value::String(fake.to_string_lossy().into_owned())
    );
    let cfg_path = root.join("ted.toml");
    std::fs::write(&cfg_path, &cfg).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&cfg).unwrap(),
            config_path: cfg_path,
            radar_cwd: root.to_owned(),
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
    let tools = rpc(root, "tools/list", json!({}));
    let spec = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "ted_epic_pr_check")
        .unwrap();
    assert_eq!(spec["annotations"]["readOnlyHint"], true);
    assert_eq!(spec["inputSchema"]["additionalProperties"], false);

    // All technical checks passed, but deployment mapping is unknown.
    // Every surface must still refuse eligibility.
    std::fs::write(root.join("scenario"), "ok").unwrap();
    let c = cli(root, &[]);
    assert_eq!(
        c.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&c.stderr)
    );
    let from_cli: Value = serde_json::from_slice(&c.stdout).unwrap();
    assert_eq!(from_cli["allowed"], false, "{from_cli}");
    assert_eq!(from_cli["technical_checks_passed"], true);
    assert_eq!(from_cli["deployment_mapping_status"], "unknown");
    assert!(names(&from_cli).contains(&"deployment_mapping".to_string()));
    assert_eq!(from_cli["reads"], 2);
    assert_eq!(from_cli["git_or_merge_authorized"], false);
    assert_eq!(from_cli["deployment_key_verified"], false);
    assert!(
        from_cli["deployment_key_note"]
            .as_str()
            .unwrap()
            .contains("must check the task itself")
    );
    let source = from_cli["source_commit"].as_str().unwrap();
    assert!(
        from_cli["valid_only_for"]
            .as_str()
            .unwrap()
            .contains(source)
    );
    assert!(from_cli["read_at"].is_string());
    assert_eq!(calls(root), 12);
    let from_mcp = tool_ok(rpc(root, "ted_epic_pr_check", body("test")));
    let (status, from_http) = http(port, token, "/epic-pr/check", Some(body("test"))).await;
    assert_eq!(status, 200);
    assert_eq!(stable(from_cli.clone()), stable(from_mcp));
    assert_eq!(stable(from_cli), stable(from_http));

    // Refusals: one reason each; CLI exits 2, MCP/HTTP answer normally.
    for (scenario, failed) in [
        ("failed", "builds"),
        ("conflict", "merge_status"),
        ("unreviewed", "review"),
        ("draft", "open"),
        ("changing", "stable"),
        ("fork", "source_repo"),
        ("headmismatch", "branch_heads"),
    ] {
        std::fs::write(root.join("scenario"), scenario).unwrap();
        let _ = std::fs::remove_file(root.join("calls"));
        let c = cli(root, &[]);
        assert_eq!(c.status.code(), Some(2), "{scenario}");
        let v: Value = serde_json::from_slice(&c.stdout).unwrap();
        assert_eq!(v["allowed"], false);
        assert_eq!(v["technical_checks_passed"], false);
        assert_eq!(v["deployment_mapping_status"], "unknown");
        assert_eq!(v["git_or_merge_authorized"], false);
        assert!(names(&v).contains(&failed.to_string()), "{scenario}: {v}");
        let _ = std::fs::remove_file(root.join("calls")); // "changing" counts reads
        let m = tool_ok(rpc(root, "ted_epic_pr_check", body("test")));
        assert_eq!(m["allowed"], false);
        assert_eq!(m["technical_checks_passed"], false);
        assert_eq!(m["deployment_mapping_status"], "unknown");
        assert_eq!(names(&m), names(&v), "{scenario}");
        let _ = std::fs::remove_file(root.join("calls"));
        let (s, h) = http(port, token, "/epic-pr/check", Some(body("test"))).await;
        assert_eq!(s, 200);
        assert_eq!(h["allowed"], false);
        assert_eq!(h["technical_checks_passed"], false);
        assert_eq!(h["deployment_mapping_status"], "unknown");
        assert_eq!(names(&h), names(&v), "{scenario}");
    }

    // Production and unknown combinations are refused without any Bitbucket read.
    std::fs::write(root.join("scenario"), "ok").unwrap();
    let _ = std::fs::remove_file(root.join("calls"));
    for env in ["prod", "production", "uat"] {
        let m = tool_ok(rpc(root, "ted_epic_pr_check", body(env)));
        assert_eq!(m["allowed"], false, "{env}");
        assert_eq!(m["reads"], 0);
        let (_, h) = http(port, token, "/epic-pr/check", Some(body(env))).await;
        assert_eq!(h["allowed"], false);
    }
    let c = cli(root, &["--environment", "prod"]);
    assert!(c.status.code().is_some()); // duplicate flag is rejected by clap
    assert_eq!(calls(root), 0);

    // Unknown fields and bad arguments are errors, never a silent yes.
    let mut extra = body("test");
    extra["merge"] = json!(true);
    assert_eq!(
        rpc(root, "ted_epic_pr_check", extra.clone())["isError"],
        true
    );
    assert!(http(port, token, "/epic-pr/check", Some(extra)).await.0 >= 400);
    assert!(
        http(port, token, "/epic-pr/check", Some(json!({"pr":0})))
            .await
            .0
            >= 400
    );
    stop_tx.send(()).ok();
    let _ = server.await;
}
