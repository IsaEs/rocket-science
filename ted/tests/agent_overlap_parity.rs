//! Synthetic local Git fixtures through real CLI/MCP/auth HTTP. Never touches an
//! actual project, service configuration, provider session or network endpoint.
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

fn git(path: &Path, args: &[&str]) -> String {
    let mut c = Command::new("git");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            c.env_remove(k);
        }
    }
    let out = c
        .arg("-C")
        .arg(path)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "fixture git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn save(p: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}
fn tree(root: &Path, key: &str) -> PathBuf {
    root.join(".worktrees").join(key).join("alpha")
}
fn linked(root: &Path, clone: &Path, story: &str, branch: &str, force: bool) -> PathBuf {
    let path = tree(root, story);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let s = path.to_str().unwrap();
    if force {
        git(clone, &["worktree", "add", "--force", s, branch]);
    } else {
        git(clone, &["worktree", "add", "-b", branch, s]);
    }
    path
}
fn record(key: &str, child: &str, branch: &str, cwd: &Path) -> Value {
    let session = json!({"id":"s1","agent":"Claude","package":"p1","repo":"alpha","branch":branch,
        "started_at":"2026-12-30T00:00:00Z","external_id":"INJECT-SECRET-UUID","cwd":cwd,"note":"INJECT-SECRET-NOTE","checkpoint":"INJECT-SECRET-TEXT"});
    let mut second = session.clone();
    second["id"] = json!("s2");
    json!({"key":key,"package_binding_revision":1,
       "packages":[{"id":"p1","title":"INJECT-SECRET-PACKAGE","status":"doing","repo":"alpha","branch":branch,"subtask":child}],
       "sessions":[session,second]})
}
fn install(state: &Path, work: &Value) {
    save(
        &state
            .join("work")
            .join(work["key"].as_str().unwrap())
            .join("work.json"),
        &serde_json::to_vec(work).unwrap(),
    )
}
fn sel(key: &str, session: &str) -> Value {
    json!({"key":key,"session":session})
}
fn request(left: Value, right: Value) -> Value {
    json!({"action":"agent_overlap","left":left,"right":right})
}
fn child(config: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ted"));
    c.current_dir(config.parent().unwrap());
    c.env("TED_TOOLS_LOG_DIR", config.parent().unwrap().join("logs"));
    c
}
fn cli(config: &Path, l: &str, ls: &str, r: &str, rs: &str) -> Value {
    let out = child(config)
        .args([
            "work",
            "--config",
            config.to_str().unwrap(),
            "overlap",
            l,
            ls,
            r,
            rs,
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn mcp(config: &Path, method: &str, params: Value) -> Value {
    let mut p = child(config)
        .args(["mcp", "--config", config.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        p.stdin.take().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
    )
    .unwrap();
    let out = p.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
}
fn call(config: &Path, l: Value, r: Value) -> Value {
    let v = mcp(
        config,
        "tools/call",
        json!({"name":"ted_workspace_agent_overlap","arguments":{"left":l,"right":r}}),
    );
    assert_ne!(v["isError"], true, "{v}");
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}
async fn http(port: u16, token: &str, req: Value) -> (u16, Value) {
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let data = req.to_string();
    let req = format!(
        "POST /api/workspace HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
        data.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    tokio::time::timeout(Duration::from_secs(20), s.read_to_string(&mut out))
        .await
        .unwrap()
        .unwrap();
    let (header, body) = out.split_once("\r\n\r\n").unwrap();
    (
        header.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(body).unwrap_or(Value::Null),
    )
}
fn dirname_link(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let native = |p: &Path| p.to_string_lossy().replace('/', "\\");
        let out = Command::new("cmd")
            .args(["/C", "mklink", "/J", &native(link), &native(target)])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "junction fixture: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_ne!(
            std::os::windows::fs::MetadataExt::file_attributes(
                &std::fs::symlink_metadata(link).unwrap()
            ) & 0x400,
            0
        );
    }
    assert_eq!(link.canonicalize().unwrap(), target.canonicalize().unwrap());
}
fn remove_link(link: &Path) {
    #[cfg(unix)]
    std::fs::remove_file(link).unwrap();
    #[cfg(windows)]
    std::fs::remove_dir(link).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_staged_overlap_and_unknowns_across_surfaces() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    let clone = root.join("repos").join("alpha");
    std::fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init"]);
    git(&clone, &["config", "user.name", "Synthetic"]);
    git(
        &clone,
        &["config", "user.email", "synthetic@example.invalid"],
    );
    save(&clone.join("baseline.txt"), b"synthetic");
    git(&clone, &["add", "baseline.txt"]);
    git(&clone, &["commit", "-m", "fixture"]);
    let a = linked(&root, &clone, "DEMO-1", "feature/DEMO-10", false);
    let b = linked(&root, &clone, "DEMO-2", "feature/DEMO-20", false);
    let c = linked(&root, &clone, "DEMO-3", "feature/DEMO-10", true);
    for p in [&a, &b] {
        save(&p.join("INJECT-SECRET-FILE.txt"), b"INJECT-SECRET-CONTENTS");
        git(p, &["add", "INJECT-SECRET-FILE.txt"]);
    }
    // Untracked and unstaged changes intentionally ignored: no safety claim.
    save(&a.join("untracked.txt"), b"untracked");
    save(&b.join("baseline.txt"), b"unstaged");
    let state = tmp.path().join("state");
    let first = record("DEMO-1", "DEMO-10", "feature/DEMO-10", &a);
    let second = record("DEMO-2", "DEMO-20", "feature/DEMO-20", &b);
    let third = record("DEMO-3", "DEMO-10", "feature/DEMO-10", &c);
    for w in [&first, &second, &third] {
        install(&state, w);
    }
    let initial_index_a = std::fs::read(clone.join(".git/worktrees/alpha/index")).ok();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let config = tmp.path().join("ted.toml");
    let text = format!(
        "version=1\n[radar]\nexecutable='nonexistent-overlap-fixture-radar'\n[workflows]\ndirectory='workflows'\nrunner=false\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[deploy]\nenabled=false\n[jenkins]\nenabled=false\n[pr_gate]\nenabled=false\n[daemon]\nport={port}\nstate_dir={:?}\n[agent]\nsession_root={:?}\n[agent.repos.alpha]\npath={:?}\n",
        state.to_string_lossy(),
        root.to_string_lossy(),
        clone.to_string_lossy()
    );
    save(&config, text.as_bytes());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&text).unwrap(),
            config_path: config.clone(),
            radar_cwd: tmp.path().into(),
            state_dir: state.clone(),
            open_browser: false,
            keep_session: false,
        },
        ready_tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(15)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1;
    let l = sel("DEMO-1", "s1");
    let r = sel("DEMO-2", "s1");
    let req = request(l.clone(), r.clone());
    let v = cli(&config, "DEMO-1", "s1", "DEMO-2", "s1");
    assert_eq!(v["state"], "possible_overlap", "{v}");
    assert_eq!(v["reason"], "staged_name_intersection");
    assert_eq!(v["same_verified_worktree"], false);
    assert_eq!(v["staged_overlap_count"], 1);
    assert_eq!(v["staged_overlap_path_sha256"].as_array().unwrap().len(), 1);
    assert_eq!(
        v["unstaged_untracked_and_committed_changes"],
        "not_observed"
    );
    assert_eq!(v["live_process_and_writer_exclusivity"], "unknown");
    assert!(!v.to_string().contains("INJECT-SECRET"));
    assert!(!v.to_string().contains(tmp.path().to_str().unwrap()));
    assert_eq!(v, call(&config, l.clone(), r.clone()));
    assert_eq!(http(port, "bad", req.clone()).await.0, 401);
    assert_eq!(http(port, token, req.clone()).await, (200, v.clone()));
    let req_file = tmp.path().join("request.json");
    save(&req_file, req.to_string().as_bytes());
    let out = child(&config)
        .args([
            "workspace",
            "--config",
            config.to_str().unwrap(),
            "--request",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap(), v);
    let list = mcp(&config, "tools/list", json!({}));
    let tool = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "ted_workspace_agent_overlap")
        .unwrap();
    assert_eq!(
        tool["annotations"],
        json!({"readOnlyHint":true,"openWorldHint":false,"destructiveHint":false})
    );
    // Staged snapshots did not mutate the Git index, records or source files.
    assert_eq!(
        std::fs::read(clone.join(".git/worktrees/alpha/index")).ok(),
        initial_index_a
    );
    assert_eq!(
        serde_json::from_slice::<Value>(
            &std::fs::read(state.join("work/DEMO-1/work.json")).unwrap()
        )
        .unwrap(),
        first
    );
    assert!(!state.join("work/DEMO-1/.work.lock").exists());
    // A staged gitlink is an index change too; no submodule checkout/read is required.
    let head = git(&clone, &["rev-parse", "HEAD"]);
    let cacheinfo = format!("160000,{},dependency", head.trim());
    for tree in [&a, &b] {
        git(tree, &["update-index", "--add", "--cacheinfo", &cacheinfo]);
    }
    let links = cli(&config, "DEMO-1", "s1", "DEMO-2", "s1");
    assert_eq!(links["staged_overlap_count"], 2, "{links}");
    for tree in [&a, &b] {
        git(tree, &["reset", "HEAD", "--", "dependency"]);
    }
    git(&b, &["reset", "HEAD", "--", "INJECT-SECRET-FILE.txt"]);
    save(&b.join("separate.txt"), b"staged");
    git(&b, &["add", "separate.txt"]);
    let v = cli(&config, "DEMO-1", "s1", "DEMO-2", "s1");
    assert_eq!(v["state"], "disjoint_observed", "{v}");
    assert_eq!(v["staged_overlap_count"], 0);
    assert_eq!(v["reason"], "staged_names_only_no_writer_exclusivity");
    assert_eq!(v, call(&config, l.clone(), r.clone()));
    assert_eq!(http(port, token, req.clone()).await, (200, v));
    // Complete identity but an unsupported name encoding is not an empty observation.
    save(&b.join("ç.txt"), b"synthetic non-ASCII path");
    git(&b, &["add", "ç.txt"]);
    let partial = cli(&config, "DEMO-1", "s1", "DEMO-2", "s1");
    assert_eq!(partial["state"], "unknown", "{partial}");
    assert_eq!(partial["right"]["state"], "identity_only");
    assert!(partial["right"]["staged_path_count"].is_null());
    assert!(partial["staged_overlap_count"].is_null());
    assert_eq!(partial, call(&config, l.clone(), r.clone()));
    assert_eq!(http(port, token, req.clone()).await, (200, partial));
    git(&b, &["reset", "HEAD", "--", "ç.txt"]);
    let same = cli(&config, "DEMO-1", "s1", "DEMO-1", "s2");
    assert_eq!(same["reason"], "same_verified_worktree", "{same}");
    let separate = cli(&config, "DEMO-1", "s1", "DEMO-3", "s1");
    assert_eq!(
        separate["reason"], "same_branch_separate_worktrees",
        "{separate}"
    );
    assert_eq!(separate["same_branch_separate_worktrees"], true);

    // Exact child, work record, path and branch identities cannot cross over.
    for (field, value) in [
        ("cwd", json!(a)),
        ("branch", json!("feature/DEMO-10")),
        ("repo", json!("other")),
    ] {
        let mut bad = second.clone();
        bad["sessions"][0][field] = value;
        install(&state, &bad);
        let v = cli(&config, "DEMO-1", "s1", "DEMO-2", "s1");
        assert_eq!(v["state"], "unknown", "{v}");
        assert!(v["staged_overlap_count"].is_null());
        assert_eq!(v, call(&config, l.clone(), r.clone()));
        assert_eq!(http(port, token, req.clone()).await, (200, v));
    }
    let mut bad = second.clone();
    bad["packages"][0]["subtask"] = json!("DEMO-020");
    install(&state, &bad);
    assert_eq!(
        cli(&config, "DEMO-1", "s1", "DEMO-2", "s1")["state"],
        "unknown"
    );
    install(&state, &second);
    let alias_profile = root.join(".worktrees/DEMO-4");
    dirname_link(&alias_profile, b.parent().unwrap());
    let alias = record(
        "DEMO-4",
        "DEMO-20",
        "feature/DEMO-20",
        &tree(&root, "DEMO-4"),
    );
    install(&state, &alias);
    let denied = cli(&config, "DEMO-1", "s1", "DEMO-4", "s1");
    assert_eq!(denied["state"], "unknown", "{denied}");
    assert_eq!(denied["right"]["reason"], "unverified_configured_worktree");
    assert!(denied["right"]["tree_id"].is_null());
    remove_link(&alias_profile);

    // Wrong Git admin marker is rejected without trying the untrusted target.
    let marker = std::fs::read(b.join(".git")).unwrap();
    save(&b.join(".git"), b"gitdir: /not-authorized/INJECT-SECRET\n");
    let denied = cli(&config, "DEMO-1", "s1", "DEMO-2", "s1");
    assert_eq!(denied["state"], "unknown");
    assert_eq!(denied["right"]["reason"], "unverified_configured_worktree");
    save(&b.join(".git"), &marker);
    let local_config = clone.join(".git/config");
    let original = std::fs::read(&local_config).unwrap();
    let mut unsafe_config = original.clone();
    unsafe_config.extend_from_slice(b"\n[include]\n    path = /unapproved/INJECT-SECRET\n");
    save(&local_config, &unsafe_config);
    let denied = cli(&config, "DEMO-1", "s1", "DEMO-2", "s1");
    assert_eq!(denied["state"], "unknown");
    assert_eq!(denied["left"]["reason"], "unverified_configured_worktree");
    save(&local_config, &original);

    let bad = child(&config)
        .args([
            "work",
            "--config",
            config.to_str().unwrap(),
            "overlap",
            "DEMO-01",
            "s1",
            "DEMO-2",
            "s1",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let bad = mcp(
        &config,
        "tools/call",
        json!({"name":"ted_workspace_agent_overlap","arguments":{"left":sel("DEMO-01","s1"),"right":r.clone()}}),
    );
    assert_eq!(bad["isError"], true);
    assert_eq!(
        http(port, token, request(sel("DEMO-01", "s1"), r)).await.0,
        400
    );
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}
