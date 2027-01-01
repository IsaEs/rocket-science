//! Synthetic loopback Explorer regression. No actual company repo, Jira or
//! credentials. Exercises the authenticated dashboard entry point on Windows.
use serde_json::{Value, json};
use std::{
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
fn fake_radar(dir: &Path) -> PathBuf {
    let radar = dir.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
            .arg(&radar)
            .status()
            .unwrap()
            .success()
    );
    radar
}

fn cli(cfg: &Path, cwd: &Path, key: &str, args: &[&str]) -> Result<Value, String> {
    let p = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["project", "--config"])
        .arg(cfg)
        .arg("--cwd")
        .arg(cwd)
        .args(["--key", key])
        .args(args)
        .output()
        .unwrap();
    if p.status.success() {
        Ok(serde_json::from_slice(&p.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&p.stderr).into_owned())
    }
}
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
    // A similar-looking but unrelated child key under the same parent folder
    // is not evidence of a Jira relationship.
    let unrelated = root.join(".worktrees/DEMO-12/unrelated");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-qb",
            "feature/DEMO-222",
            unrelated.to_str().unwrap(),
        ],
    );
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let state = tmp.path().join("state");
    let cfg_path = tmp.path().join("ted.toml");
    let radar = fake_radar(tmp.path());
    std::fs::write(tmp.path().join("project-parent"), "").unwrap();
    let config = format!(
        "version=1\n[radar]\nexecutable={}\n[workflows]\ndirectory='workflows'\n[daemon]\nport={port}\nstate_dir='state'\ncache_seconds=300\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[agent]\nsession_root={}\n",
        serde_json::to_string(&radar.to_string_lossy()).unwrap(),
        serde_json::to_string(&root.to_string_lossy()).unwrap()
    );
    std::fs::write(&cfg_path, &config).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&config).unwrap(),
            config_path: cfg_path.clone(),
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
    assert_eq!(
        list,
        cli(&cfg_path, tmp.path(), "DEMO-12", &["list"]).unwrap()
    );
    assert_eq!(
        list,
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_project_list",
            json!({"key":"DEMO-12"})
        )
        .unwrap()
    );
    let id = list["trees"][0]["id"].as_str().unwrap();
    let reads = || {
        std::fs::read_to_string(tmp.path().join("project-parent-reads"))
            .unwrap()
            .lines()
            .count()
    };
    let before_cached_read = reads();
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
    assert_eq!(
        reads(),
        before_cached_read,
        "HTTP list/read share fresh exact-parent cache"
    );
    let read_args = ["read", "--tree", id, "--path", "file.txt"];
    assert_eq!(
        file,
        cli(&cfg_path, tmp.path(), "DEMO-12", &read_args).unwrap()
    );
    assert_eq!(
        file,
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_project_read",
            json!({"key":"DEMO-12","tree":id,"path":"file.txt"})
        )
        .unwrap()
    );
    let content = tmp.path().join("approved.txt");
    std::fs::write(&content, "manual\n").unwrap();
    let requested_revision = file["revision"].as_str().unwrap();
    let save_args = [
        "save",
        "--tree",
        id,
        "--path",
        "file.txt",
        "--expected-revision",
        requested_revision,
        "--content-file",
        content.to_str().unwrap(),
    ];
    let approved_args = save_args
        .iter()
        .copied()
        .chain(["--approve"])
        .collect::<Vec<_>>();
    let save_mcp = json!({"key":"DEMO-12","tree":id,"path":"file.txt","expected_revision":file["revision"],"content":"manual\n","confirmed":true});
    let save = json!({"key":"DEMO-12","action":"save","tree":id,"path":"file.txt","expected_revision":file["revision"],"content":"manual\n","confirmed":true});
    let mut unconfirmed = save.clone();
    unconfirmed["confirmed"] = json!(false);
    assert!(cli(&cfg_path, tmp.path(), "DEMO-12", &save_args).is_err());
    let mut unconfirmed_mcp = save_mcp.clone();
    unconfirmed_mcp["confirmed"] = json!(false);
    assert!(mcp(&cfg_path, tmp.path(), "ted_project_save", unconfirmed_mcp).is_err());
    assert!(
        http(port, token, &origin, "/api/project", Some(unconfirmed))
            .await
            .starts_with("HTTP/1.1 409")
    );
    assert!(cli(&cfg_path, tmp.path(), "../DEMO-12", &["list"]).is_err());
    assert!(
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_project_list",
            json!({"key":"../DEMO-12"})
        )
        .is_err()
    );
    assert!(
        http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"../DEMO-12","action":"list"}))
        )
        .await
        .starts_with("HTTP/1.1 400")
    );
    for scenario in ["offline", "mismatch", "invalid", "removed", "too-many"] {
        std::fs::write(tmp.path().join("project-parent"), scenario).unwrap();
        assert!(
            cli(&cfg_path, tmp.path(), "DEMO-12", &approved_args).is_err(),
            "{scenario}"
        );
        assert!(
            mcp(&cfg_path, tmp.path(), "ted_project_save", save_mcp.clone()).is_err(),
            "{scenario}"
        );
        assert!(
            http(port, token, &origin, "/api/project", Some(save.clone()))
                .await
                .starts_with("HTTP/1.1 409"),
            "{scenario}"
        );
        assert_eq!(
            std::fs::read_to_string(tree.join("file.txt")).unwrap(),
            "fixture\n",
            "{scenario}"
        );
    }
    std::fs::write(tmp.path().join("project-parent"), "").unwrap();
    // Jira changed since the failed attempt. The normal explicit issue
    // refresh replaces the cached (too-many-children) observation.
    let refreshed = parse(http(port, token, &origin, "/api/issues/DEMO-12?refresh=1", None).await);
    assert_eq!(refreshed["subtasks"][0]["key"], "DEMO-22");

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
    // Approved CLI is identical to the HTTP file-save use case. A second
    // attempt through either other adapter cannot replay the old revision.
    let saved = cli(&cfg_path, tmp.path(), "DEMO-12", &approved_args).unwrap();
    assert!(mcp(&cfg_path, tmp.path(), "ted_project_save", save_mcp).is_err());
    assert_eq!(
        saved["revision"],
        parse(
            http(
                port,
                token,
                &origin,
                "/api/project",
                Some(json!({"key":"DEMO-12","action":"read","tree":id,"path":"file.txt"}))
            )
            .await
        )["revision"]
    );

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
    // Fresh, separately approved revisions can also be written through
    // MCP and HTTP; each adapter returns the same revisioned read response.
    let mcp_saved = mcp(&cfg_path,tmp.path(),"ted_project_save",json!({"key":"DEMO-12","tree":id,"path":"file.txt","expected_revision":saved["revision"],"content":"manual-mcp\n","confirmed":true})).unwrap();
    assert_eq!(
        mcp_saved,
        cli(&cfg_path, tmp.path(), "DEMO-12", &read_args).unwrap()
    );
    let http_saved = parse(http(port,token,&origin,"/api/project",Some(json!({"key":"DEMO-12","action":"save","tree":id,"path":"file.txt","expected_revision":mcp_saved["revision"],"content":"manual-http\n","confirmed":true}))).await);
    assert_eq!(
        http_saved,
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_project_read",
            json!({"key":"DEMO-12","tree":id,"path":"file.txt"})
        )
        .unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(tree.join("file.txt")).unwrap(),
        "manual-http\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("file.txt")).unwrap(),
        "fixture\n"
    );
    assert_eq!(
        std::fs::read_to_string(unrelated.join("file.txt")).unwrap(),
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
fn project_cli_mcp_history_uses_exact_live_ref_and_never_mutates_worktree() {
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
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(
        repo.join("src/A.java"),
        "class A { int pay(int n) { return 1; } void deletedTest() {} int previousName(){return 7;} }\n",
    )
    .unwrap();
    std::fs::write(repo.join("src/Gone.java"), "class Gone {}\n").unwrap();
    std::fs::write(repo.join("src/NewTest.java"), "class NewTest {}\n").unwrap();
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
    std::fs::write(
        tree.join("src/A.java"),
        "class A { int pay(int n) { return 2; } void addedTest() {} int currentName(){return 7;} }\n",
    )
    .unwrap();
    std::fs::remove_file(tree.join("src/Gone.java")).unwrap();
    std::fs::write(tree.join("src/New.java"), "class New {}\n").unwrap();
    std::fs::write(tree.join("src/Broken.java"), "class Broken { void f( {\n").unwrap();
    std::fs::write(tree.join("src/New.txt"), "not parser source\n").unwrap();
    std::fs::write(tree.join("src/ATest.java"), "class ATest { void t() {} }\n").unwrap();
    // Exact Java path components; a different directory with a similar prefix
    // is not a Maven mirror. A direct src/test file is a test even without suffix.
    for (file, body) in [
        ("src/test/Foo.java", "class Foo {}\n"),
        ("src/main/java/a/Bar.java", "class Bar {}\n"),
        ("src/test/java/a/BarITCase.java", "class BarITCase {}\n"),
        ("src/main/javascript/Faux.java", "class Faux {}\n"),
        ("src/test/javascript/FauxTest.java", "class FauxTest {}\n"),
    ] {
        let full = tree.join(file);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, body).unwrap();
    }
    git(&tree, &["add", "-A"]);
    git(&tree, &["commit", "-qm", "change"]);
    std::fs::write(tree.join("file.txt"), "local\n").unwrap();
    let dirty_java = "class A { void uncommittedFixture() {} }\n";
    std::fs::write(tree.join("src/A.java"), dirty_java).unwrap();
    let live = tmp.path().join("fixture-live.toml");
    std::fs::write(
        &live,
        "version=1\n[services]\nservice='refs/tags/live'\nservice-other='main'\n",
    )
    .unwrap();
    let cfg = tmp.path().join("ted.toml");
    let radar = fake_radar(tmp.path());
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let config = format!(
        "version=1\n[radar]\nexecutable={}\n[workflows]\ndirectory='workflows'\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[deploy]\nenabled=false\n[pr_gate]\nenabled=false\n[agent]\nsession_root={}\n",
        serde_json::to_string(&radar.to_string_lossy()).unwrap(),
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
    let cli_history = |args: &[&str]| -> Result<Value, String> {
        let p = Command::new(env!("CARGO_BIN_EXE_ted"))
            .args(["project", "--config"])
            .arg(&cfg)
            .arg("--cwd")
            .arg(tmp.path())
            .args(["--key", "DEMO-12"])
            .args(args)
            .env("LIVE_VERSIONS_FILE", &live)
            .output()
            .unwrap();
        if p.status.success() {
            Ok(serde_json::from_slice(&p.stdout).unwrap())
        } else {
            Err(String::from_utf8_lossy(&p.stderr).into_owned())
        }
    };
    let listed = parse(call(1, "ted_project_list", json!({"key":"DEMO-12"})));
    let id = listed["trees"][0]["id"].as_str().unwrap();
    let baselines = parse(call(
        2,
        "ted_project_baselines",
        json!({"key":"DEMO-12","tree":id}),
    ));
    assert_eq!(baselines["baselines"].as_array().unwrap().len(), 1);
    assert_eq!(
        baselines,
        cli_history(&["baselines", "--tree", id]).unwrap()
    );
    let history = parse(call(
        3,
        "ted_project_history",
        json!({"key":"DEMO-12","tree":id,"baseline":"service"}),
    ));
    assert_eq!(history["commits"].as_array().unwrap().len(), 1);
    assert_eq!(history["changes"][0]["path"], "file.txt");
    assert_eq!(
        history,
        cli_history(&["history", "--tree", id, "--baseline", "service"]).unwrap()
    );
    let base_sha = history["base_sha"].as_str().unwrap();
    let head_sha = history["head_sha"].as_str().unwrap();
    let args = json!({"key":"DEMO-12","tree":id,"baseline":"service","base_sha":history["base_sha"],"head_sha":history["head_sha"],"path":"file.txt"});
    let diff = parse(call(4, "ted_project_history_diff", args.clone()));
    assert!(diff["text"].as_str().unwrap().contains("+committed"));
    assert!(!diff["text"].as_str().unwrap().contains("+local"));
    assert_eq!(
        diff,
        cli_history(&[
            "history-diff",
            "--tree",
            id,
            "--baseline",
            "service",
            "--base-sha",
            base_sha,
            "--head-sha",
            head_sha,
            "--path",
            "file.txt"
        ])
        .unwrap()
    );
    let commit_args = json!({"key":"DEMO-12","tree":id,"baseline":"service","base_sha":base_sha,"head_sha":head_sha,"commit":head_sha});
    let commit = parse(call(7, "ted_project_history_commit", commit_args.clone()));
    assert_eq!(
        commit,
        cli_history(&[
            "history-commit",
            "--tree",
            id,
            "--baseline",
            "service",
            "--base-sha",
            base_sha,
            "--head-sha",
            head_sha,
            "--commit",
            head_sha
        ])
        .unwrap()
    );
    let mut commit_diff_args = commit_args;
    commit_diff_args["path"] = json!("file.txt");
    let commit_diff = parse(call(8, "ted_project_commit_diff", commit_diff_args));
    assert_eq!(
        commit_diff,
        cli_history(&[
            "commit-diff",
            "--tree",
            id,
            "--baseline",
            "service",
            "--base-sha",
            base_sha,
            "--head-sha",
            head_sha,
            "--commit",
            head_sha,
            "--path",
            "file.txt"
        ])
        .unwrap()
    );
    assert!(
        cli_history(&[
            "history-diff",
            "--tree",
            id,
            "--baseline",
            "service-other",
            "--base-sha",
            base_sha,
            "--head-sha",
            head_sha,
            "--path",
            "file.txt"
        ])
        .is_err()
    );

    let mut structural_args = args.clone();
    structural_args["path"] = json!("src/A.java");
    let structural = parse(call(
        9,
        "ted_project_structural_diff",
        structural_args.clone(),
    ));
    assert_eq!(structural["status"], "compared", "{structural}");
    assert_eq!(
        structural["repository"],
        json!({"project":"proj","repo":"service"})
    );
    assert_eq!(structural["uncommitted_excluded"], true);
    assert_eq!(
        structural["source_presence"],
        json!({"before":true,"after":true})
    );
    for (i, path, status, before, after) in [
        (15, "src/New.java", "compared", false, true),
        (16, "src/Gone.java", "compared", true, false),
        (17, "src/Broken.java", "unknown", false, true),
        (18, "src/New.txt", "unsupported", false, true),
    ] {
        let mut request = structural_args.clone();
        request["path"] = json!(path);
        let result = parse(call(i, "ted_project_structural_diff", request));
        assert_eq!(result["status"], status, "{result}");
        assert_eq!(
            result["source_presence"],
            json!({"before":before,"after":after})
        );
        assert_eq!(!result["before_blob"].is_null(), before);
        assert_eq!(!result["after_blob"].is_null(), after);
        assert_eq!(result["rename_candidates"], json!([]));
        assert_eq!(result["rename_candidate_status"], "unavailable");
    }
    assert_eq!(structural["from_sha"], base_sha);
    assert_eq!(structural["to_sha"], head_sha);
    let candidates = structural["rename_candidates"].as_array().unwrap();
    assert_eq!(structural["rename_candidate_status"], "checked");
    assert_eq!(candidates.len(), 1);
    let pair = &candidates[0];
    assert_eq!(pair["before"]["name"], "A.previousName");
    assert_eq!(pair["after"]["name"], "A.currentName");
    assert_eq!(pair["before"]["revision"], base_sha);
    assert_eq!(pair["after"]["revision"], head_sha);
    assert_eq!(pair["before"]["path"], "src/A.java");
    assert_eq!(pair["after"]["path"], "src/A.java");
    assert_eq!(pair["from_sha"], base_sha);
    assert_eq!(pair["to_sha"], head_sha);
    assert_eq!(pair["confidence"], "low");
    assert!(!structural.to_string().contains("uncommittedFixture"));
    assert!(
        structural["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "changed"
                && r["after"]["name"] == "A.pay"
                && r["after"]["path"] == "src/A.java"
                && r["after"]["revision"] == head_sha
                && r["before"]["revision"] == base_sha)
    );
    assert_eq!(
        structural,
        cli_history(&[
            "structural-diff",
            "--tree",
            id,
            "--baseline",
            "service",
            "--base-sha",
            base_sha,
            "--head-sha",
            head_sha,
            "--path",
            "src/A.java"
        ])
        .unwrap()
    );
    let mut commit_structural = structural_args.clone();
    commit_structural["commit"] = json!(head_sha);
    assert_eq!(
        structural,
        parse(call(
            10,
            "ted_project_structural_commit_diff",
            commit_structural.clone()
        ))
    );
    assert_eq!(
        structural,
        cli_history(&[
            "structural-commit-diff",
            "--tree",
            id,
            "--baseline",
            "service",
            "--base-sha",
            base_sha,
            "--head-sha",
            head_sha,
            "--commit",
            head_sha,
            "--path",
            "src/A.java"
        ])
        .unwrap()
    );
    // Review summary: same evidence over the whole change list, identical
    // through MCP and CLI, no source text, explicit partial/unsupported rows.
    let mut review_args = args.clone();
    review_args.as_object_mut().unwrap().remove("path");
    let review = parse(call(19, "ted_project_review_summary", review_args.clone()));
    assert_eq!(review["schema"], "ted.review_summary.v1", "{review}");
    assert_eq!(review["status"], "partial", "{review}"); // Broken.java is unknown
    assert_eq!(review["base_sha"], base_sha);
    assert_eq!(review["head_sha"], head_sha);
    assert_eq!(review["uncommitted_excluded"], true);
    assert_eq!(review["totals"]["tests_changed_in_diff"], 4);
    let file = |path: &str| {
        review["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == path)
            .unwrap_or_else(|| panic!("{path} missing in {review}"))
            .clone()
    };
    let a = file("src/A.java");
    assert_eq!(a["status"], "compared");
    assert!(
        a["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["change"] == "changed" && s["after"]["name"] == "A.pay")
    );
    assert_eq!(a["test_candidates"][0]["path"], "src/ATest.java");
    assert_eq!(a["test_candidates"][0]["evidence"], "changed_in_diff");
    assert_eq!(file("src/test/Foo.java")["is_test"], true);
    assert_eq!(file("src/test/Foo.java")["test_candidates"], json!([]));
    let bar = file("src/main/java/a/Bar.java");
    assert!(bar["test_candidates"].as_array().unwrap().iter().any(|c| {
        c["path"] == "src/test/java/a/BarITCase.java" && c["evidence"] == "changed_in_diff"
    }));
    let faux = file("src/main/javascript/Faux.java");
    assert_eq!(faux["test_candidates"], json!([]));
    assert_eq!(file("src/Broken.java")["status"], "unknown");
    assert_eq!(file("src/New.txt")["status"], "unsupported");
    assert_eq!(file("src/Gone.java")["git_status"], "deleted");
    assert_eq!(file("src/Gone.java")["test_candidates"], json!([]));
    let new = file("src/New.java");
    assert_eq!(new["test_candidates"][0]["path"], "src/NewTest.java");
    assert_eq!(
        new["test_candidates"][0]["evidence"],
        "exists_at_to_revision"
    );
    assert_eq!(new["test_candidates"][0]["revision"], review["to_sha"]);
    assert!(
        review["partial_reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "incomplete_files")
    );
    assert!(!review.to_string().contains("uncommittedFixture"));
    assert!(!review.to_string().contains("return 2"));
    assert_eq!(
        review,
        cli_history(&[
            "review-summary",
            "--tree",
            id,
            "--baseline",
            "service",
            "--base-sha",
            base_sha,
            "--head-sha",
            head_sha,
        ])
        .unwrap()
    );
    let mut commit_review = review_args.clone();
    commit_review["commit"] = json!(head_sha);
    let by_commit = parse(call(20, "ted_project_review_commit_summary", commit_review));
    assert_eq!(by_commit["commit"], head_sha);
    assert_eq!(by_commit["files"], review["files"]);
    let review_http = review_args.clone();
    // A failing candidate lookup is not absence: explicit partial evidence.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let wrapper = tmp.path().join("gitwrap");
        std::fs::create_dir_all(&wrapper).unwrap();
        let orig = std::env::var("PATH").unwrap();
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do last=\"$a\"; done\ncase \"$*\" in *ls-tree*) [ \"$last\" = \"src/NewTest.java\" ] && exit 2;; esac\nPATH='{orig}' exec git \"$@\"\n"
        );
        let bin = wrapper.join("git");
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_ted"))
            .args(["project", "--config"])
            .arg(&cfg)
            .arg("--cwd")
            .arg(tmp.path())
            .args(["--key", "DEMO-12", "review-summary", "--tree", id])
            .args([
                "--baseline",
                "service",
                "--base-sha",
                base_sha,
                "--head-sha",
                head_sha,
            ])
            .env("LIVE_VERSIONS_FILE", &live)
            .env("PATH", format!("{}:{orig}", wrapper.display()))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let degraded: Value = serde_json::from_slice(&out.stdout).unwrap();
        let new = degraded["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "src/New.java")
            .unwrap();
        assert_eq!(new["test_candidates"], json!([]), "{degraded}");
        assert_eq!(new["test_lookup"], "incomplete");
        assert!(
            degraded["partial_reasons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r == "lookup_failed")
        );

        // Slow Git: one hard monotonic budget, never a false "complete".
        let slow = wrapper.join("slow");
        std::fs::create_dir_all(&slow).unwrap();
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do last=\"$a\"; done\ncase \"$*\" in *ls-tree*) case \"$last\" in src/*Test*.java|src/*IT.java) sleep 4;; esac;; esac\nPATH='{orig}' exec git \"$@\"\n"
        );
        let bin = slow.join("git");
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = std::time::Instant::now();
        let out = Command::new(env!("CARGO_BIN_EXE_ted"))
            .args(["project", "--config"])
            .arg(&cfg)
            .arg("--cwd")
            .arg(tmp.path())
            .args(["--key", "DEMO-12", "review-summary", "--tree", id])
            .args([
                "--baseline",
                "service",
                "--base-sha",
                base_sha,
                "--head-sha",
                head_sha,
            ])
            .env("LIVE_VERSIONS_FILE", &live)
            .env("PATH", format!("{}:{orig}", slow.display()))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{:?}",
            started.elapsed()
        );
        let slow_result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(slow_result["status"], "partial");
        assert!(
            slow_result["partial_reasons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r == "time_limit"),
            "{slow_result}"
        );
    }
    let mut stale_review = review_args;
    stale_review["head_sha"] = json!("0".repeat(40));
    assert_eq!(
        call(21, "ted_project_review_summary", stale_review)["isError"],
        true
    );
    assert_eq!(
        parse(call(11, "ted_project_structural_diff", args.clone()))["status"],
        "unsupported"
    );
    let mut escape = structural_args.clone();
    escape["path"] = json!("../outside.java");
    assert_eq!(
        call(12, "ted_project_structural_diff", escape)["isError"],
        true
    );
    let mut wrong_commit = commit_structural;
    wrong_commit["commit"] = json!(base_sha);
    assert_eq!(
        call(13, "ted_project_structural_commit_diff", wrong_commit)["isError"],
        true
    );

    // Actual daemon process with explicit child-only live-file environment;
    // authenticated HTTP response must equal CLI/MCP for the same evidence.
    struct StopChild(std::process::Child);
    impl Drop for StopChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _daemon = StopChild(
        Command::new(env!("CARGO_BIN_EXE_ted"))
            .args(["daemon", "--config"])
            .arg(&cfg)
            .arg("--cwd")
            .arg(tmp.path())
            .arg("--no-open")
            .env("LIVE_VERSIONS_FILE", &live)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let url_file = tmp.path().join("state").join("daemon.url");
    let start = std::time::Instant::now();
    let url = loop {
        if let Ok(url) = std::fs::read_to_string(&url_file)
            && url.starts_with(&format!("http://127.0.0.1:{port}/#token="))
        {
            break url;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "fixture daemon did not start"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let token = url.trim().split_once("#token=").unwrap().1;
    let origin = format!("http://127.0.0.1:{port}");
    let mut body = structural_args.clone();
    body["action"] = json!("structural_diff");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (action, extra, expected) in [
        ("review_summary", None, &review),
        ("review_commit_summary", Some(head_sha), &by_commit),
    ] {
        let mut request = review_http.clone();
        request["action"] = json!(action);
        if let Some(commit) = extra {
            request["commit"] = json!(commit);
        }
        let response = rt.block_on(http(port, token, &origin, "/api/project", Some(request)));
        assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
        let actual: Value =
            serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(expected, &actual, "{action} HTTP parity");
    }
    let response = rt.block_on(http(port, token, &origin, "/api/project", Some(body)));
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    let actual: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(structural, actual);
    let mut line_diff_body = args.clone();
    line_diff_body["action"] = json!("history_diff");
    for _ in 0..2 {
        // Both first and repeat request use fresh exact Git path evidence.
        // Their output matches a fresh CLI process and persistent MCP.
        let response = rt.block_on(http(
            port,
            token,
            &origin,
            "/api/project",
            Some(line_diff_body.clone()),
        ));
        assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
        let actual: Value =
            serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(diff, actual);
    }
    assert_eq!(
        diff,
        parse(call(22, "ted_project_history_diff", args.clone()))
    );
    drop(_daemon);

    // The ids passed to a file-open are immutable, but the configured
    // live tag is mutable. Re-resolve it on every repeat request.
    git(&repo, &["tag", "-f", "live", head_sha]);
    assert_eq!(
        call(24, "ted_project_history_diff", args.clone())["isError"],
        true
    );
    git(&repo, &["tag", "-f", "live", base_sha]);
    assert_eq!(
        diff,
        parse(call(25, "ted_project_history_diff", args.clone()))
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Deterministically retarget the local fixture live tag during the
        // actual authorized line patch read. The patch was computed from
        // immutable SHA values, but final state must not be reported fresh
        // after the configured live revision has changed.
        let wrapper = tmp.path().join("git-move-live-on-patch");
        std::fs::create_dir_all(&wrapper).unwrap();
        let bin = wrapper.join("git");
        std::fs::write(
            &bin,
            r#"#!/bin/sh
diff=no
patch=no
last=
for a in "$@"; do
  [ "$a" = diff ] && diff=yes
  [ "$a" = --no-color ] && patch=yes
  last="$a"
done
if [ "$diff" = yes ] && [ "$patch" = yes ] && [ "$last" = file.txt ]; then
  PATH="$TED_TEST_ORIGINAL_PATH" git -C "$TED_TEST_REPO" tag -f live "$TED_TEST_HEAD" >/dev/null || exit 1
fi
PATH="$TED_TEST_ORIGINAL_PATH" exec git "$@"
"#,
        ).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let orig = std::env::var("PATH").unwrap();
        let response = Command::new(env!("CARGO_BIN_EXE_ted"))
            .args(["project", "--config"])
            .arg(&cfg)
            .arg("--cwd")
            .arg(tmp.path())
            .args([
                "--key",
                "DEMO-12",
                "history-diff",
                "--tree",
                id,
                "--baseline",
                "service",
                "--base-sha",
                base_sha,
                "--head-sha",
                head_sha,
                "--path",
                "file.txt",
            ])
            .env("LIVE_VERSIONS_FILE", &live)
            .env("PATH", format!("{}:{orig}", wrapper.display()))
            .env("TED_TEST_ORIGINAL_PATH", orig)
            .env("TED_TEST_REPO", &repo)
            .env("TED_TEST_HEAD", head_sha)
            .output()
            .unwrap();
        assert!(!response.status.success(), "patch response must be stale");
        assert!(
            String::from_utf8_lossy(&response.stderr)
                .contains("Canlı ref veya branch HEAD değişti")
        );
        let tag = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["rev-parse", "refs/tags/live"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&tag.stdout).trim(), head_sha);
        git(&repo, &["tag", "-f", "live", base_sha]);
    }

    // An actual branch HEAD change, not just a caller's fabricated SHA, must
    // invalidate both structural entrypoints. Dirty source remains untouched.
    git(
        &tree,
        &["commit", "--allow-empty", "-qm", "fixture head moved"],
    );
    assert_eq!(
        call(14, "ted_project_structural_diff", structural_args)["isError"],
        true
    );
    assert_eq!(
        std::fs::read_to_string(tree.join("src/A.java")).unwrap(),
        dirty_java
    );

    // The persistent MCP process served the exact old pair earlier.
    // Moving the actual branch invalidates every repeat request.
    assert_eq!(
        call(23, "ted_project_history_diff", args.clone())["isError"],
        true
    );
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

/// A slow Jira lookup must not block unrelated desktop-local Git/config operations.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_parent_lookup_does_not_hold_desktop_git_lock() {
    use std::sync::Arc;
    use ted::{
        project_workspace::{Action, Request},
        radar_bridge::RadarBridge,
        read_cache::ReadCache,
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    std::fs::create_dir_all(root.join(".worktrees")).unwrap();
    let radar = fake_radar(tmp.path());
    std::fs::write(tmp.path().join("project-parent"), "hold").unwrap();
    let config = TedConfig::parse(&format!(
        "version=1\n[radar]\nexecutable={}\n[workflows]\ndirectory='workflows'\n[agent]\nsession_root={}\n",
        serde_json::to_string(&radar.to_string_lossy()).unwrap(),
        serde_json::to_string(&root.to_string_lossy()).unwrap(),
    )).unwrap();
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    let save = {
        let dir = tmp.path().to_path_buf();
        let lock = Arc::clone(&lock);
        tokio::spawn(async move {
            let cache = ReadCache::new(Duration::from_secs(300));
            let bridge = RadarBridge::new(&config.radar, &dir);
            ted::project_workspace::execute_request(
                &config,
                &bridge,
                &cache,
                &dir.join("state"),
                Request {
                    key: "DEMO-12".into(),
                    action: Action::Save {
                        tree: "0".repeat(64),
                        path: "fixture.txt".into(),
                        expected_revision: "unrelated".into(),
                        content: "approved".into(),
                        confirmed: true,
                    },
                },
                Some(&lock),
            )
            .await
        })
    };
    tokio::time::timeout(Duration::from_secs(3), async {
        while !tmp.path().join("project-parent-reads").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let guard = lock.try_lock();
    std::fs::write(tmp.path().join("project-parent-release"), "").unwrap();
    assert!(guard.is_ok(), "Jira lookup held unrelated desktop Git lock");
    drop(guard);
    let result = tokio::time::timeout(Duration::from_secs(5), save)
        .await
        .unwrap()
        .unwrap();
    assert!(result.is_err()); // nonexistent verified tree, no file writes.
    assert!(!root.join("fixture.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_footer_model_tracks_local_actions_and_pending_approvals() {
    use ted::{approvals::Store, statusbar::StatusSnapshot, workflow_agent::Findings};
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let cfg_path = tmp.path().join("ted.toml");
    let radar = fake_radar(tmp.path());
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let config = format!(
        "version=1\n[radar]\nexecutable={}\n[workflows]\ndirectory='workflows'\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[deploy]\nenabled=false\n[pr_gate]\nenabled=false\n",
        serde_json::to_string(&radar.to_string_lossy()).unwrap(),
    );
    std::fs::write(&cfg_path, &config).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let (status_tx, mut status_rx) = tokio::sync::watch::channel(StatusSnapshot::default());
    let daemon = tokio::spawn(daemon::run_desktop_with_status(
        Options {
            config: TedConfig::parse(&config).unwrap(),
            config_path: cfg_path,
            radar_cwd: tmp.path().to_path_buf(),
            state_dir: state.clone(),
            open_browser: false,
            keep_session: false,
        },
        ready_tx,
        stop_rx,
        status_tx,
    ));
    let url = tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1;
    let origin = format!("http://127.0.0.1:{port}");
    let wait = Duration::from_secs(12);
    tokio::time::timeout(
        wait,
        status_rx.wait_for(|s| s.connected && s.pending_approvals == Some(0)),
    )
    .await
    .unwrap()
    .unwrap();
    let findings = Findings {
        summary: "Fixture".into(),
        risk_level: "low".into(),
        findings: vec![],
        suggested_action: "draft".into(),
        jira_reply_draft: None,
    };
    let store = Store::new(&state);
    // Simulate an interrupted send with no live sender. Merely reading the
    // status endpoint or sampling the native badge cannot write recovery.
    let stuck = store
        .enqueue_jira_comment("fixture", "DEMO-2", "stalled draft", &findings, "draft")
        .unwrap();
    let stalled_path = state.join("approvals").join(format!("{}.json", stuck.id));
    let mut stale = serde_json::to_value(&stuck).unwrap();
    stale["status"] = json!("sending");
    stale["in_flight"] = json!("synthetic Jira comment");
    let stale_bytes = serde_json::to_vec_pretty(&stale).unwrap();
    std::fs::write(&stalled_path, &stale_bytes).unwrap();

    let card = store
        .enqueue_jira_comment(
            "fixture",
            "DEMO-1",
            "fixture-only secret text",
            &findings,
            "draft",
        )
        .unwrap();
    tokio::time::timeout(wait, status_rx.wait_for(|s| s.pending_approvals == Some(1)))
        .await
        .unwrap()
        .unwrap();

    let status = parse(http(port, token, &origin, "/api/status", None).await);
    assert_eq!(status["pending_approvals"], 1);
    assert_eq!(std::fs::read(&stalled_path).unwrap(), stale_bytes);
    assert_eq!(
        store.load(&stuck.id).unwrap().status,
        ted::approvals::Status::Sending
    );
    // Explicitly open the approval queue: the existing recovery path remains
    // and must mark the interrupted external write uncertain, not replay it.
    let recovered = store
        .list()
        .unwrap()
        .into_iter()
        .find(|a| a.id == stuck.id)
        .unwrap();
    assert_eq!(recovered.status, ted::approvals::Status::Failed);
    assert!(recovered.uncertain);

    // Same local output ring feeds the authenticated dashboard and status-only
    // child, but the child only sees a static action name, never issue details.
    let request = http(port, token, &origin, "/api/issues/SLOW-1?refresh=1", None);
    tokio::pin!(request);
    let active = async {
        tokio::time::timeout(
            wait,
            status_rx.wait_for(|s| s.active.contains(&"Jira kayıt ayrıntısı")),
        )
        .await
        .unwrap()
        .unwrap();
        let v = serde_json::to_string(&*status_rx.borrow()).unwrap();
        for sensitive in [token, "DEMO-1", "SLOW-1", "fixture-only secret text"] {
            assert!(!v.contains(sensitive));
        }
        let output = parse(http(port, token, &origin, "/api/output", None).await);
        assert!(!output["active"].as_array().unwrap().is_empty());
    };
    let (_, _) = tokio::join!(request, active);
    tokio::time::timeout(
        wait,
        status_rx.wait_for(|s| !s.active.contains(&"Jira kayıt ayrıntısı")),
    )
    .await
    .unwrap()
    .unwrap();
    store.reject(&card.id).unwrap();
    tokio::time::timeout(wait, status_rx.wait_for(|s| s.pending_approvals == Some(0)))
        .await
        .unwrap()
        .unwrap();
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}
