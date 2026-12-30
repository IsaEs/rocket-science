//! SearchText through the authenticated HTTP daemon, typed CLI and MCP: the
//! three entry points must return identical results. Synthetic repo only.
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

fn cli_once(cfg: &Path, cwd: &Path, key: &str, args: &[&str]) -> Result<Value, String> {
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
fn mcp_once(cfg: &Path, cwd: &Path, name: &str, args: Value) -> Result<Value, String> {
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

/// These tests compare entrypoints on tiny fixtures; they prove identical results, not latency.
/// A freshly started CLI/MCP process on a loaded machine can spend the production two-second search
/// budget before it finishes and then correctly reports a `time` partial result. Repeat such a
/// run (each attempt is a full fresh run) until it is not time-limited; a result that is still
/// time-limited after every attempt is returned unchanged and fails the comparison.
fn time_limited(result: &Result<Value, String>) -> bool {
    matches!(result, Ok(v) if v["partial_reasons"].to_string().contains("\"time\""))
}
fn settled(mut run: impl FnMut() -> Result<Value, String>) -> Result<Value, String> {
    let mut last = run();
    for _ in 0..7 {
        if !time_limited(&last) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        last = run();
    }
    last
}
fn cli(cfg: &Path, cwd: &Path, key: &str, args: &[&str]) -> Result<Value, String> {
    settled(|| cli_once(cfg, cwd, key, args))
}
fn mcp(cfg: &Path, cwd: &Path, name: &str, args: Value) -> Result<Value, String> {
    settled(|| mcp_once(cfg, cwd, name, args.clone()))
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
async fn search_text_is_identical_over_http_cli_and_mcp() {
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
    std::fs::write(
        repo.join("Demo.java"),
        "class Demo {\n  int needle;\n  void findDemo() {}\n}\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("Service.ts"),
        "class Service { \"pay-now\"() {} [Symbol.iterator]() {} }\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("Order.java"),
        "record Order(int id) { Order { if (id < 0) throw new IllegalStateException(); } }\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("Cafe.java"),
        "class Cafe\u{301} { void pay() {} }\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("Dynamic.ts"),
        "class Test {\n  [lookup(\"SYNTHETIC_PRIVATE_LITERAL_A\")]() { return 1 }\n}\nconst {hidden = \"SYNTHETIC_PRIVATE_LITERAL_C\"} = () => 1;\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("Trivia.ts"),
        "class Service {\n  [Symbol /* SYNTHETIC_PRIVATE_COMMENT */ .iterator]() {}\n}\n",
    )
    .unwrap();
    std::fs::write(repo.join("lib.rs"), "fn needle() {}\n").unwrap();
    std::fs::write(repo.join(".env"), "needle=1\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "fixture"]);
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
    std::fs::write(tree.join("Dirty.ts"), "export const needle = 1;\n").unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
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
            state_dir: tmp.path().join("state"),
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
    let list = parse(
        http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-12","action":"list"})),
        )
        .await,
    );
    let id = list["trees"][0]["id"].as_str().unwrap();

    let body =
        json!({"key":"DEMO-12","action":"search_text","tree":id,"query":"needle","limit":10});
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
    let over_http = parse(http(port, token, &origin, "/api/project", Some(body)).await);
    let paths: Vec<_> = over_http["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        ["Demo.java", "Dirty.ts", "lib.rs"],
        "dirty untracked included, .env never"
    );
    assert_eq!(over_http["partial"], false);
    let over_cli = cli(
        &cfg_path,
        tmp.path(),
        "DEMO-12",
        &[
            "search-text",
            "--tree",
            id,
            "--query",
            "needle",
            "--limit",
            "10",
        ],
    )
    .unwrap();
    let over_mcp = mcp(
        &cfg_path,
        tmp.path(),
        "ted_project_search_text",
        json!({"key":"DEMO-12","tree":id,"query":"needle","limit":10}),
    )
    .unwrap();
    assert_eq!(over_http, over_cli);
    assert_eq!(over_http, over_mcp);
    // Defaults (no limit) also agree across entry points.
    let default_http = parse(
        http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-12","action":"search_text","tree":id,"query":"needle"})),
        )
        .await,
    );
    assert_eq!(
        default_http,
        cli(
            &cfg_path,
            tmp.path(),
            "DEMO-12",
            &["search-text", "--tree", id, "--query", "needle"]
        )
        .unwrap()
    );
    // Same refusals everywhere: wrong tree, bad query, smuggled path field.
    let wrong = "0".repeat(64);
    let http_wrong = http(
        port,
        token,
        &origin,
        "/api/project",
        Some(json!({"key":"DEMO-12","action":"search_text","tree":wrong,"query":"needle"})),
    )
    .await;
    assert!(!http_wrong.starts_with("HTTP/1.1 200"), "{http_wrong}");
    assert!(
        cli(
            &cfg_path,
            tmp.path(),
            "DEMO-12",
            &["search-text", "--tree", &wrong, "--query", "needle"]
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_project_search_text",
            json!({"key":"DEMO-12","tree":wrong,"query":"needle"})
        )
        .is_err()
    );
    let long = "x".repeat(257);
    assert!(
        cli(
            &cfg_path,
            tmp.path(),
            "DEMO-12",
            &["search-text", "--tree", id, "--query", &long]
        )
        .is_err()
    );
    assert!(
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_project_search_text",
            json!({"key":"DEMO-12","tree":id,"query":long})
        )
        .is_err()
    );
    assert!(
        !http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-12","action":"search_text","tree":id,"query":long}))
        )
        .await
        .starts_with("HTTP/1.1 200")
    );
    assert!(
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_project_search_text",
            json!({"key":"DEMO-12","tree":id,"query":"needle","path":"/etc"})
        )
        .is_err()
    );
    assert!(
        !http(port, token, &origin, "/api/project", Some(json!({"key":"DEMO-12","action":"search_text","tree":id,"query":"needle","path":"/etc"})))
            .await
            .starts_with("HTTP/1.1 200")
    );
    // SearchSymbols: same data over HTTP, CLI and MCP; dirty file flagged.
    let sym_http = parse(
        http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-12","action":"search_symbols","tree":id,"query":"demo","kind":"class","limit":10})),
        )
        .await,
    );
    let names: Vec<_> = sym_http["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["name"].as_str().unwrap(),
                m["kind"].as_str().unwrap(),
                m["dirty"].clone(),
            )
        })
        .collect();
    assert_eq!(names, [("Demo", "class", json!(false))]);
    let sym_cli = cli(
        &cfg_path,
        tmp.path(),
        "DEMO-12",
        &[
            "search-symbols",
            "--tree",
            id,
            "--query",
            "demo",
            "--kind",
            "class",
            "--limit",
            "10",
        ],
    )
    .unwrap();
    let sym_mcp = mcp(
        &cfg_path,
        tmp.path(),
        "ted_project_search_symbols",
        json!({"key":"DEMO-12","tree":id,"query":"demo","kind":"class","limit":10}),
    )
    .unwrap();
    assert_eq!(sym_http, sym_cli);
    assert_eq!(sym_http, sym_mcp);
    // Impact candidates: same data over HTTP, CLI and MCP; read-only.
    let imp_http = parse(
        http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-12","action":"impact","tree":id,"symbol":"Demo","limit":10})),
        )
        .await,
    );
    assert_eq!(imp_http["status"], "candidates");
    assert_eq!(imp_http["matches"][0]["role"], "definition");
    let imp_cli = cli(
        &cfg_path,
        tmp.path(),
        "DEMO-12",
        &["impact", "--tree", id, "--symbol", "Demo", "--limit", "10"],
    )
    .unwrap();
    let imp_mcp = mcp(
        &cfg_path,
        tmp.path(),
        "ted_project_impact",
        json!({"key":"DEMO-12","tree":id,"symbol":"Demo","limit":10}),
    )
    .unwrap();
    assert_eq!(imp_http, imp_cli);
    assert_eq!(imp_http, imp_mcp);
    assert!(
        !http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-12","action":"impact","tree":id,"symbol":"a b"}))
        )
        .await
        .starts_with("HTTP/1.1 200")
    );
    // Unusual-but-valid declaration shapes agree over all three entry points.
    for (query, kind, expect_name, expect_container) in [
        ("iterator", "method", "[Symbol.iterator]", json!("Service")),
        ("pay-now", "method", "pay-now", json!("Service")),
        ("Order", "constructor", "Order", json!("Order")),
        ("pay", "method", "pay", json!("Cafe\u{301}")),
    ] {
        let over_http = parse(
            http(
                port,
                token,
                &origin,
                "/api/project",
                Some(json!({"key":"DEMO-12","action":"search_symbols","tree":id,"query":query,"kind":kind})),
            )
            .await,
        );
        let over_cli = cli(
            &cfg_path,
            tmp.path(),
            "DEMO-12",
            &[
                "search-symbols",
                "--tree",
                id,
                "--query",
                query,
                "--kind",
                kind,
            ],
        )
        .unwrap();
        let over_mcp = mcp(
            &cfg_path,
            tmp.path(),
            "ted_project_search_symbols",
            json!({"key":"DEMO-12","tree":id,"query":query,"kind":kind}),
        )
        .unwrap();
        assert_eq!(over_http, over_cli);
        assert_eq!(over_http, over_mcp);
        let hit = &over_http["matches"][0];
        assert_eq!(hit["name"], expect_name, "{query}");
        assert_eq!(hit["container"], expect_container, "{query}");
    }
    // Dynamic names: no source fragment on any entry point, explicitly unresolved.
    for query in ["lookup", "hidden", "iterator", "SYNTHETIC_PRIVATE_COMMENT"] {
        let over_http = http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-12","action":"search_symbols","tree":id,"query":query})),
        )
        .await;
        let over_cli = cli(
            &cfg_path,
            tmp.path(),
            "DEMO-12",
            &["search-symbols", "--tree", id, "--query", query],
        )
        .unwrap();
        let over_mcp = mcp(
            &cfg_path,
            tmp.path(),
            "ted_project_search_symbols",
            json!({"key":"DEMO-12","tree":id,"query":query}),
        )
        .unwrap();
        for body in [over_http, over_cli.to_string(), over_mcp.to_string()] {
            assert!(
                !body.contains("SYNTHETIC_PRIVATE_LITERAL")
                    && !body.contains("SYNTHETIC_PRIVATE_COMMENT"),
                "{query}"
            );
        }
        match query {
            "lookup" | "hidden" => {
                assert_eq!(over_cli["complete"], false);
                assert!(over_cli["skipped"]["unresolved"].as_u64().unwrap() >= 1);
                assert!(over_cli["matches"].as_array().unwrap().is_empty());
            }
            // Comment text is no symbol; the computed name is rebuilt canonically.
            "iterator" => {
                for m in over_cli["matches"].as_array().unwrap() {
                    assert_eq!(m["name"], "[Symbol.iterator]");
                }
            }
            _ => assert!(over_cli["matches"].as_array().unwrap().is_empty()),
        }
    }
    let dirty = parse(
        http(
            port,
            token,
            &origin,
            "/api/project",
            Some(json!({"key":"DEMO-12","action":"search_symbols","tree":id,"query":"needle"})),
        )
        .await,
    );
    assert!(
        dirty["matches"].as_array().unwrap().is_empty(),
        "a const is not a function symbol"
    );
    assert_eq!(dirty["snapshot"]["dirty_known"], true);
    assert_eq!(
        dirty["unsupported_language_files"], 1,
        "lib.rs is counted, not hidden"
    );
    for bad in [
        json!({"key":"DEMO-12","action":"search_symbols","tree":id,"query":"two words"}),
        json!({"key":"DEMO-12","action":"search_symbols","tree":id,"query":"x","kind":"struct"}),
        json!({"key":"DEMO-12","action":"search_symbols","tree":id,"query":"x","path":"/etc"}),
    ] {
        assert!(
            !http(port, token, &origin, "/api/project", Some(bad))
                .await
                .starts_with("HTTP/1.1 200")
        );
    }
    assert!(
        mcp(
            &cfg_path,
            tmp.path(),
            "ted_project_search_symbols",
            json!({"key":"DEMO-12","tree":id,"query":"x","path":"/etc"})
        )
        .is_err()
    );
    stop_tx.send(()).ok();
    let _ = tokio::time::timeout(Duration::from_secs(10), daemon).await;
}
