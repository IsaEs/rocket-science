#![cfg(unix)]

use std::process::Command;

#[test]
fn run_captures_output_and_errors_reports_it() {
    let home = std::env::temp_dir().join(format!("pist-test-{}", std::process::id()));
    let pist = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pist"))
            .env("PIST_HOME", &home)
            .env("LIVE_VERSIONS_FILE", home.join("live.toml"))
            .args(args)
            .output()
            .unwrap()
    };
    // Exception aynı akışta: stdout ile stderr arasındaki sıra garanti değildir.
    let script =
        "echo '2026-12-13T10:00:00Z ERROR 1 --- [main] a.B : boom password=\\\"hunter2\\\"'; \
                  echo 'com.acme.Boom: bad'; echo from-stderr >&2; exit 3";
    let run = pist(&["run", "PROJ-1", "shop", "--", "sh", "-c", script]);
    assert_eq!(run.status.code(), Some(3));

    let out = pist(&["errors", "PROJ-1", "--json"]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["total"], 1);
    assert_eq!(json["errors"][0]["exception"], "com.acme.Boom: bad");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("hunter2"));

    let id = json["errors"][0]["id"].as_str().unwrap();
    assert!(
        String::from_utf8_lossy(&pist(&["show", "PROJ-1", id]).stdout).contains("com.acme.Boom")
    );
    assert!(String::from_utf8_lossy(&pist(&["logs", "PROJ-1"]).stdout).contains("from-stderr"));
    assert!(!pist(&["errors", "../x"]).status.success());

    std::fs::write(home.join("logs/.DS_Store"), "x").unwrap();
    std::fs::write(home.join("logs/PROJ-1/.DS_Store"), "x").unwrap();
    assert!(pist(&["list"]).status.success());
    assert!(pist(&["errors", "PROJ-1", "--all"]).status.success());

    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn window_commands_explain_and_mcp_answers() {
    let home = std::env::temp_dir().join(format!("pist-mcp-{}", std::process::id()));
    let status = Command::new(env!("CARGO_BIN_EXE_pist"))
        .env("PIST_HOME", &home)
        .env("LIVE_VERSIONS_FILE", home.join("live.toml"))
        .arg("status")
        .output()
        .unwrap();
    assert!(!status.status.success());
    assert!(String::from_utf8_lossy(&status.stderr).contains("pencere"));

    use std::io::Write;
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_pist"))
        .env("PIST_HOME", &home)
        .env("LIVE_VERSIONS_FILE", home.join("live.toml"))
        .arg("mcp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list"}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"stop"}}"#,
    ];
    let mut stdin = mcp.stdin.take().unwrap();
    for r in requests {
        writeln!(stdin, "{r}").unwrap();
    }
    drop(stdin);
    let out = mcp.wait_with_output().unwrap();
    assert!(out.status.success());
    let replies: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "pist");
    assert_eq!(replies[1]["result"]["isError"], false, "{}", replies[1]);
    assert_eq!(replies[2]["result"]["isError"], false, "{}", replies[2]);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn strict_worktree_rejects_loose_input_over_cli_and_mcp() {
    use std::io::Write;
    let home = std::env::temp_dir().join(format!("pist-strict-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let pist = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pist"));
        c.env("PIST_HOME", &home)
            .env("LIVE_VERSIONS_FILE", home.join("live.toml"));
        c
    };
    // CLI: --from ile --origin-url birlikte; --branch --from olmadan olmaz.
    let out = pist()
        .args(["worktree", "PROJ-1", "shop", "--from", "refs/heads/x"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let out = pist()
        .args(["worktree", "PROJ-1", "shop", "--branch", "b"])
        .output()
        .unwrap();
    assert!(!out.status.success());

    let mut mcp = pist()
        .arg("mcp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let call = |id: u32, args: &str| {
        format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"worktree","arguments":{args}}}}}"#
        )
    };
    let requests = [
        call(1, r#"{"profile":"PROJ-1","services":["shop"],"from":null}"#),
        call(2, r#"{"profile":"PROJ-1","services":["shop"],"frm":"x"}"#),
        call(
            3,
            r#"{"profile":"PROJ-1","services":["shop"],"from":"refs/heads/x"}"#,
        ),
        call(
            4,
            r#"{"profile":"PROJ-1","services":["shop"],"branch":"b"}"#,
        ),
        call(
            5,
            r#"{"profile":"PROJ-1","services":["shop"],"from":5,"origin_url":"u"}"#,
        ),
    ];
    let mut stdin = mcp.stdin.take().unwrap();
    for r in &requests {
        writeln!(stdin, "{r}").unwrap();
    }
    drop(stdin);
    let out = mcp.wait_with_output().unwrap();
    let replies: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), requests.len());
    for reply in &replies {
        assert_eq!(reply["result"]["isError"], true, "{reply}");
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// CLI/MCP eşitliğinin kayıtlı istisnası: `worktree-move` yalnız CLI'dadır. Taşıma kullanıcının
/// başlattığı bir adımdır; araç açıklamasındaki bir cümle ajanı durdurmaz, bu yüzden MCP'ye
/// konmaz. CLI ise açık onay bayrağı olmadan çalışmaz.
#[test]
fn worktree_move_is_cli_only_and_needs_explicit_confirmation() {
    use std::io::Write;
    let home = std::env::temp_dir().join(format!("pist-move-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let pist = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pist"));
        c.env("PIST_HOME", &home)
            .env("LIVE_VERSIONS_FILE", home.join("live.toml"));
        c
    };
    // --branch yok: reddedilir.
    let out = pist()
        .args(["worktree-move", "CHILD-1", "STORY-1", "shop"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    // Onay bayrağı yok: reddedilir ve nedenini söyler.
    let out = pist()
        .args([
            "worktree-move",
            "CHILD-1",
            "STORY-1",
            "shop",
            "--branch",
            "b",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("confirm-no-resumable-session"));

    let mut mcp = pist()
        .arg("mcp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"worktree_move","arguments":{"from_profile":"CHILD-1","to_profile":"STORY-1","service":"shop","branch":"b"}}}"#,
    ];
    let mut stdin = mcp.stdin.take().unwrap();
    for r in requests {
        writeln!(stdin, "{r}").unwrap();
    }
    drop(stdin);
    let out = mcp.wait_with_output().unwrap();
    let replies: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 2);
    let tools = replies[0]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().all(|t| t["name"] != "worktree_move"));
    assert_eq!(replies[1]["result"]["isError"], true, "{}", replies[1]);
    let _ = std::fs::remove_dir_all(&home);
}

/// CLI/MCP eşitliğinin ikinci kayıtlı istisnası: `worktree-adopt` yalnız CLI'dadır. Varsayılan
/// listeler ve hiçbir şey yazmaz; kayıt için açık seçim ve `--confirm` gerekir.
#[test]
fn worktree_adopt_is_cli_only_and_lists_without_writing() {
    use std::io::Write;
    let home = std::env::temp_dir().join(format!("pist-adopt-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("pist.toml"),
        format!(
            "workspace = '{}'\n[services.shop]\nport = 18000\n",
            home.join("work").display()
        ),
    )
    .unwrap();
    let pist = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pist"));
        c.env("PIST_HOME", &home)
            .env("LIVE_VERSIONS_FILE", home.join("live.toml"));
        c
    };
    let out = pist().arg("worktree-adopt").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("Kayıtsız worktree yok"));
    // Explicit target/only never list unrelated entries; a missing target is
    // diagnostic-only, and target mode cannot be used to write.
    let unrelated = home.join("work/.worktrees/OTHER-1/unknown");
    std::fs::create_dir_all(&unrelated).unwrap();
    for args in [
        vec!["--target", "STORY-1/shop", "--json"],
        vec!["--only", "STORY-1/shop=feature/CHILD-1", "--json"],
    ] {
        let out = pist().arg("worktree-adopt").args(&args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let rows = json["listed"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["profile"], "STORY-1");
        assert_eq!(rows[0]["service"], "shop");
        assert_eq!(json["changed"], false);
    }
    // Seçim yok: --confirm reddedilir. Bozuk seçim ve --all + --only birlikte de reddedilir.
    for args in [
        vec!["--confirm"],
        vec!["--target", "STORY-1/shop", "--confirm"],
        vec!["--target", "STORY-1/shop", "--all"],
        vec!["--only", "bozuk", "--confirm"],
        vec!["--all", "--only", "A-1/svc=b"],
        vec!["--all", "--confirm"],
        vec!["--all", "--code", "deadbeef", "--confirm"],
        vec!["--code", "deadbeef"],
    ] {
        let out = pist().arg("worktree-adopt").args(&args).output().unwrap();
        assert!(!out.status.success(), "{args:?}");
    }
    let mut mcp = pist()
        .arg("mcp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = mcp.stdin.take().unwrap();
    writeln!(stdin, r#"{{"jsonrpc":"2.0","id":1,"method":"tools/list"}}"#).unwrap();
    writeln!(stdin, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"worktree_adopt","arguments":{{}}}}}}"#).unwrap();
    drop(stdin);
    let out = mcp.wait_with_output().unwrap();
    let replies: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let tools = replies[0]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().all(|t| t["name"] != "worktree_adopt"));
    assert_eq!(replies[1]["result"]["isError"], true, "{}", replies[1]);
    let _ = std::fs::remove_dir_all(&home);
}

/// Gerçek CLI: pist.toml'da olmayan servis, repo'su ve kayıtlı worktree'si olsa bile kaydedilmez.
#[test]
fn worktree_adopt_refuses_unconfigured_service_over_real_cli() {
    let home = std::env::temp_dir().join(format!("pist-adopt-unk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let work = home.join("work");
    let repo = work.join("repos/svc-x");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |dir: &std::path::Path, args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    };
    git(&repo, &["init", "-q", "-b", "develop"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let tree = work.join(".worktrees/STORY-1/svc-x");
    std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature/X-1",
            tree.to_str().unwrap(),
        ],
    );
    std::fs::write(
        home.join("pist.toml"),
        format!(
            "workspace = '{}'\n[services.shop]\nport = 18000\n",
            work.display()
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pist"))
        .env("PIST_HOME", &home)
        .env("LIVE_VERSIONS_FILE", home.join("live.toml"))
        .args([
            "worktree-adopt",
            "--only",
            "STORY-1/svc-x=feature/X-1",
            "--confirm",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["changed"], false, "{json}");
    assert!(json["recorded"].as_array().unwrap().is_empty());
    assert!(json["failed"][0]["error"]
        .as_str()
        .unwrap()
        .contains("tanımlı değil"));
    assert!(!work.join(".worktrees/STORY-1/.branch-svc-x").exists());
    assert!(!repo.join(".git/pist-bindings").exists());
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn start_expect_is_validated_over_cli_and_mcp() {
    use std::io::Write;
    let home = std::env::temp_dir().join(format!("pist-expect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let pist = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pist"));
        c.env("PIST_HOME", &home)
            .env("LIVE_VERSIONS_FILE", home.join("live.toml"));
        c
    };
    for bad in ["shop", "shop=--x", "shop=a..b"] {
        let out = pist()
            .args(["start", "PROJ-1", "shop", "--expect", bad])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{bad}");
    }
    // Aynı servis iki kez verilirse "sonuncu kazanır" yerine hata.
    let out = pist()
        .args([
            "start", "PROJ-1", "shop", "--expect", "shop=a", "--expect", "shop=b",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("birden fazla"));
    let mut mcp = pist()
        .arg("mcp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let call = |id: u32, args: &str| {
        format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"start","arguments":{args}}}}}"#
        )
    };
    let requests = [
        call(
            1,
            r#"{"profile":"PROJ-1","services":["shop"],"expectt":{"shop":"b"}}"#,
        ),
        call(
            2,
            r#"{"profile":"PROJ-1","services":["shop"],"expect":"shop=b"}"#,
        ),
        call(
            3,
            r#"{"profile":"PROJ-1","services":["shop"],"expect":{"shop":"--x"}}"#,
        ),
        call(
            4,
            r#"{"profile":"PROJ-1","services":["shop"],"expect":{"other":"b"}}"#,
        ),
        call(
            5,
            r#"{"profile":"PROJ-1","services":["shop"],"expect":null}"#,
        ),
    ];
    let mut stdin = mcp.stdin.take().unwrap();
    for r in &requests {
        writeln!(stdin, "{r}").unwrap();
    }
    drop(stdin);
    let out = mcp.wait_with_output().unwrap();
    let replies: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), requests.len());
    for reply in &replies {
        assert_eq!(reply["result"]["isError"], true, "{reply}");
    }
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn unbound_and_legacy_prepare_cli_mcp_parity() {
    use std::{fs, io::Write, path::Path};
    let home = std::env::temp_dir().join(format!("pist-legacy-cli-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let origin = home.join("origin");
    let repos = home.join("workspace/repos");
    let repo = repos.join("shop");
    fs::create_dir_all(&origin).unwrap();
    fs::create_dir_all(&repos).unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&origin, &["init", "-q", "-b", "main"]);
    git(&origin, &["commit", "-qm", "base", "--allow-empty"]);
    git(&repos, &["clone", "-q", origin.to_str().unwrap(), "shop"]);
    let path = home.join("workspace/.worktrees/STORY-1/shop");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-qb",
            "feature/CHILD-1",
            path.to_str().unwrap(),
            "main",
        ],
    );
    let base = format!(
        "workspace = '{}'\n[services.shop]\nport = 18000\n",
        home.join("workspace").display()
    );
    let pist = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pist"));
        c.env("PIST_HOME", &home)
            .env("LIVE_VERSIONS_FILE", home.join("live.toml"));
        c
    };
    let run_cli = || {
        pist()
            .args(["worktree", "STORY-1", "shop", "--json"])
            .output()
            .unwrap()
    };
    let run_mcp = || {
        let mut child = pist()
            .arg("mcp")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(),r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"worktree","arguments":{{"profile":"STORY-1","services":["shop"]}}}}}}"#).unwrap();
        let out = child.wait_with_output().unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    fs::write(home.join("pist.toml"), &base).unwrap();
    let cli = run_cli();
    assert!(!cli.status.success());
    assert!(String::from_utf8_lossy(&cli.stdout).contains("branch kaydı yok"));
    let mcp = run_mcp();
    assert_eq!(mcp["result"]["isError"], true, "{mcp}");
    assert!(mcp.to_string().contains("branch kaydı yok"), "{mcp}");
    assert!(!path.with_file_name(".branch-shop").exists());
    fs::write(
        home.join("pist.toml"),
        format!(
            "{base}\n[worktree.legacy.STORY-1.shop]\npath = '{}'\nbranch = 'feature/CHILD-1'\n",
            path.display()
        ),
    )
    .unwrap();
    let cli = run_cli();
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    let cli: serde_json::Value = serde_json::from_slice(&cli.stdout).unwrap();
    assert_eq!(cli["shop"]["branch"], "feature/CHILD-1");
    let mcp = run_mcp();
    assert_eq!(mcp["result"]["isError"], false, "{mcp}");
    let result: serde_json::Value =
        serde_json::from_str(mcp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["shop"]["branch"], "feature/CHILD-1");
    assert!(!path.with_file_name(".branch-shop").exists());
    git(&path, &["checkout", "-qb", "feature/OTHER"]);
    let cli = run_cli();
    assert!(!cli.status.success());
    assert_eq!(run_mcp()["result"]["isError"], true);
    let _ = fs::remove_dir_all(&home);
}
