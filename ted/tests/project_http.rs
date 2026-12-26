//! Synthetic loopback Explorer regression. No actual company repo, Jira or
//! credentials. Exercises the authenticated dashboard entry point on Windows.
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn git(path: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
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
async fn project_http_verifies_scope_origin_and_revision() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    let repo = root.join("repos/service");
    let tree = root.join(".worktrees/DEMO-12/service");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "user.name", "Fixture"]);
    git(&repo, &["config", "user.email", "fixture@example.invalid"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    std::fs::write(repo.join("file.txt"), "fixture\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "fixture"]);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-qb",
            "feature/DEMO-22-continuation",
            tree.to_str().unwrap(),
        ],
    );
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let state = tmp.path().join("state");
    let cfg_path = tmp.path().join("ted.toml");
    let radar = tmp
        .path()
        .join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        std::process::Command::new("rustc")
            .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
            .arg(&radar)
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(tmp.path().join("project-parent"), "").unwrap();
    let config = format!(
        "version=1\n[radar]\nexecutable={}\n[workflows]\ndirectory='workflows'\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[agent]\nsession_root={}\n",
        serde_json::to_string(&radar.to_string_lossy()).unwrap(),
        serde_json::to_string(&root.to_string_lossy()).unwrap()
    );
    std::fs::write(&cfg_path, &config).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&config).unwrap(),
            config_path: cfg_path,
            radar_cwd: tmp.path().to_path_buf(),
            state_dir: state,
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
    let page = http(port, token, &origin, "/", None).await;
    let nonce = page
        .split("name=\"ted-style-nonce\" content=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert_eq!(nonce.len(), 32);
    assert!(page.contains(&format!("'nonce-{nonce}'")));
    assert!(page.contains("script-src 'self'"));
    let body = json!({"key":"DEMO-12","action":"list"});
    assert!(
        http(port, "bad", &origin, "/api/project", Some(body.clone()))
            .await
            .starts_with("HTTP/1.1 401")
    );
    assert!(
        http(
            port,
            token,
            "https://example.invalid",
            "/api/project",
            Some(body.clone())
        )
        .await
        .starts_with("HTTP/1.1 403")
    );
    let list = parse(http(port, token, &origin, "/api/project", Some(body)).await);
    assert_eq!(list["trees"].as_array().unwrap().len(), 1);
    assert_eq!(list["trees"][0]["profile"], "DEMO-12");
    assert_eq!(list["trees"][0]["branch"], "feature/DEMO-22-continuation");
    let id = list["trees"][0]["id"].as_str().unwrap();
    let file = parse(
        http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-12","action":"read","tree":id,"path":"file.txt"})),
        )
        .await,
    );
    let save = json!({"key":"DEMO-12","action":"save","tree":id,"path":"file.txt","expected_revision":file["revision"],"content":"manual\n","confirmed":true});
    assert!(
        http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-123","action":"read","tree":id,"path":"file.txt"}))
        )
        .await
        .starts_with("HTTP/1.1 409")
    );
    assert!(
        http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-12","action":"read","tree":id,"path":"../outside"}))
        )
        .await
        .starts_with("HTTP/1.1 409")
    );
    let saved = parse(http(port, token, &origin, "/api/project", Some(save.clone())).await);
    assert_ne!(saved["revision"], file["revision"]);
    assert!(
        http(port, token, &origin, "/api/project", Some(save))
            .await
            .starts_with("HTTP/1.1 409")
    );
    assert_eq!(
        std::fs::read_to_string(tree.join("file.txt")).unwrap(),
        "manual\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("file.txt")).unwrap(),
        "fixture\n"
    );
    let _ = stop_tx.send(());
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

/// The new MCP routes use the same real worktree verification and a child
/// process only fixture LIVE_VERSIONS_FILE. No machine-wide env or Jira calls.
#[test]
fn project_mcp_history_uses_exact_live_ref_and_never_mutates_worktree() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    let repo = root.join("service");
    let tree = root.join(".worktrees/DEMO-12/service");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "user.name", "Fixture"]);
    git(&repo, &["config", "user.email", "fixture@example.invalid"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://example.invalid/scm/PROJ/service.git",
        ],
    );
    std::fs::write(repo.join("file.txt"), "live\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "live"]);
    git(&repo, &["tag", "live"]);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-qb",
            "feature/DEMO-12",
            tree.to_str().unwrap(),
        ],
    );
    std::fs::write(tree.join("file.txt"), "committed\n").unwrap();
    git(&tree, &["add", "file.txt"]);
    git(&tree, &["commit", "-qm", "change"]);
    std::fs::write(tree.join("file.txt"), "local\n").unwrap();
    let live = tmp.path().join("fixture-live.toml");
    std::fs::write(
        &live,
        "version=1\n[services]\nservice='refs/tags/live'\nservice-other='main'\n",
    )
    .unwrap();
    let cfg = tmp.path().join("ted.toml");
    let config = format!(
        "version=1\n[radar]\nexecutable='radar'\n[workflows]\ndirectory='workflows'\n[daemon]\nstate_dir='state'\n[agent]\nsession_root={}\n",
        serde_json::to_string(&root.to_string_lossy()).unwrap()
    );
    std::fs::write(&cfg, config).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["mcp", "--config"])
        .arg(&cfg)
        .arg("--cwd")
        .arg(tmp.path())
        .env("LIVE_VERSIONS_FILE", &live)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut call = |id: u64, name: &str, args: Value| -> Value {
        let request = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        reply["result"].clone()
    };
    let parse = |value: Value| -> Value {
        assert_eq!(value["isError"], false, "{value}");
        serde_json::from_str(value["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let listed = parse(call(1, "ted_project_list", json!({"key":"DEMO-12"})));
    let id = listed["trees"][0]["id"].as_str().unwrap();
    let baselines = parse(call(
        2,
        "ted_project_baselines",
        json!({"key":"DEMO-12","tree":id}),
    ));
    assert_eq!(baselines["baselines"].as_array().unwrap().len(), 1);
    let history = parse(call(
        3,
        "ted_project_history",
        json!({"key":"DEMO-12","tree":id,"baseline":"service"}),
    ));
    assert_eq!(history["commits"].as_array().unwrap().len(), 1);
    assert_eq!(history["changes"][0]["path"], "file.txt");
    let args = json!({"key":"DEMO-12","tree":id,"baseline":"service","base_sha":history["base_sha"],"head_sha":history["head_sha"],"path":"file.txt"});
    let diff = parse(call(4, "ted_project_history_diff", args.clone()));
    assert!(diff["text"].as_str().unwrap().contains("+committed"));
    assert!(!diff["text"].as_str().unwrap().contains("+local"));
    let mut invalid = args.clone();
    invalid["baseline"] = json!("service-other");
    assert_eq!(
        call(5, "ted_project_history_diff", invalid)["isError"],
        true
    );
    let mut stale = args;
    stale["head_sha"] = json!("0".repeat(40));
    assert_eq!(call(6, "ted_project_history_diff", stale)["isError"], true);
    drop(input);
    drop(output);
    assert!(child.wait().unwrap().success());
    assert_eq!(
        std::fs::read_to_string(tree.join("file.txt")).unwrap(),
        "local\n"
    );
}
