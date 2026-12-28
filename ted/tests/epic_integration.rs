//! Epic integration check against real local Git repositories (synthetic, no
//! network): separate states, no writes, CLI and MCP agree, unknown is never a
//! conflict.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}
fn write(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
}
fn ted() -> Command {
    Command::new(env!("CARGO_BIN_EXE_ted"))
}

struct Fx {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    work: PathBuf,
    base: String,
    epic: String,
    clean: String,
    conflict: String,
}

/// base -> epic edits pom.xml; `clean` edits another file; `conflict` edits pom.xml differently.
fn fixture() -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    // Not canonicalized: on Windows that yields a `\\?\` path Git reads as a host name.
    let root = tmp.path().to_path_buf();
    let remote = root.join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    git(
        &work,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    write(&work, "pom.xml", "<version>1.0</version>\n");
    write(&work, "app.txt", "a\n");
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "base"]);
    let base = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["push", "-q", "origin", "main"]);
    git(&work, &["checkout", "-q", "-b", "epic/example"]);
    write(&work, "pom.xml", "<version>1.0-EPIC</version>\n");
    git(&work, &["commit", "-qam", "epic"]);
    let epic = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["push", "-q", "origin", "epic/example"]);
    git(&work, &["checkout", "-q", "-b", "feature/clean", &base]);
    write(&work, "app.txt", "b\n");
    git(&work, &["commit", "-qam", "clean"]);
    let clean = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["push", "-q", "origin", "feature/clean"]);
    git(&work, &["checkout", "-q", "-b", "feature/conflict", &base]);
    write(&work, "pom.xml", "<version>1.0-FEATURE</version>\n");
    git(&work, &["commit", "-qam", "conflict"]);
    let conflict = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["checkout", "-q", "feature/clean"]);
    Fx {
        _tmp: tmp,
        root,
        work,
        base,
        epic,
        clean,
        conflict,
    }
}

fn args(fx: &Fx, branch: &str, sha: &str) -> Value {
    json!({"repo":fx.work,"remote":"origin","environment":"test",
        "feature_ref":format!("refs/heads/{branch}"),"feature_sha":sha,
        "epic_ref":"refs/heads/epic/example"})
}
fn cli(a: &Value) -> (bool, Value) {
    let mut c = ted();
    c.args(["epic-integration", "check"]);
    for (k, v) in a.as_object().unwrap() {
        let v = v
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v.to_string());
        c.arg(format!("--{}", k.replace('_', "-"))).arg(v);
    }
    let o = c.output().unwrap();
    (
        o.status.success(),
        serde_json::from_slice(&o.stdout).unwrap_or(Value::Null),
    )
}
fn tool_ok(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn strip(mut v: Value) -> Value {
    v.as_object_mut().unwrap().remove("checked_at");
    v
}
/// Everything that must not change: refs, objects, index, HEAD.
fn snapshot(work: &Path) -> String {
    format!(
        "{}\n{}\n{}\n{}",
        git(work, &["for-each-ref"]),
        git(work, &["count-objects", "-v"]),
        git(work, &["status", "--porcelain=v2", "--branch"]),
        git(work, &["rev-parse", "HEAD"]),
    )
}

#[test]
fn clean_conflict_and_missing_evidence_stay_separate_and_nothing_is_written() {
    let fx = fixture();
    let before = snapshot(&fx.work);

    let (_, clean) = cli(&args(&fx, "feature/clean", &fx.clean));
    assert_eq!(clean["source_push"]["state"], "pushed");
    assert_eq!(clean["epic"]["state"], "resolved");
    assert_eq!(clean["epic_sha"], fx.epic);
    assert_eq!(clean["conflict"]["state"], "clean");
    assert_eq!(clean["integration_proposal"]["state"], "not_needed");
    assert_eq!(clean["pr_lookup"]["state"], "not_requested");
    assert_eq!(clean["merge_permitted"], false);
    assert_eq!(clean["writes"], "none");

    let (_, conflict) = cli(&args(&fx, "feature/conflict", &fx.conflict));
    assert_eq!(conflict["source_push"]["state"], "not_pushed");
    assert_eq!(conflict["conflict"]["state"], "conflict");
    assert_eq!(conflict["conflicted_files"], json!(["pom.xml"]));
    assert_eq!(conflict["integration_proposal"]["state"], "proposed");
    assert!(conflict["proposed_steps"].as_array().unwrap().len() >= 5);
    assert_eq!(conflict["merge_permitted"], false);

    // A different commit on the pushed feature ref is reported, not hidden.
    let (_, moved) = cli(&args(&fx, "feature/clean", &fx.conflict));
    assert_eq!(moved["source_push"]["state"], "different");

    // Stale: the caller expected an older epic commit.
    let mut stale = args(&fx, "feature/clean", &fx.clean);
    stale["expected_epic_sha"] = json!(fx.base);
    let (_, stale) = cli(&stale);
    assert_eq!(stale["epic"]["state"], "stale");
    assert_eq!(stale["conflict"]["state"], "unknown");
    assert_eq!(stale["integration_proposal"]["state"], "blocked");

    // Epic ref absent on the remote: not found, never a conflict.
    let mut gone = args(&fx, "feature/clean", &fx.clean);
    gone["epic_ref"] = json!("refs/heads/epic/missing");
    let (_, gone) = cli(&gone);
    assert_eq!(gone["epic"]["state"], "not_found");
    assert_eq!(gone["conflict"]["state"], "unknown");

    // Unreadable remote: unresolved/unknown, blocked, never a conflict.
    git(
        &fx.work,
        &[
            "remote",
            "set-url",
            "origin",
            fx.root.join("nope.git").to_str().unwrap(),
        ],
    );
    let (_, down) = cli(&args(&fx, "feature/clean", &fx.clean));
    assert_eq!(down["source_push"]["state"], "unknown");
    assert_eq!(down["epic"]["state"], "unresolved");
    assert_eq!(down["conflict"]["state"], "unknown");
    assert_eq!(down["integration_proposal"]["state"], "blocked");
    assert_eq!(down["merge_permitted"], false);
    git(
        &fx.work,
        &[
            "remote",
            "set-url",
            "origin",
            fx.root.join("remote.git").to_str().unwrap(),
        ],
    );

    // Nothing changed locally: refs, object count, index, HEAD.
    assert_eq!(snapshot(&fx.work), before);
}

#[test]
fn missing_local_commit_and_bad_input_are_evidence_errors_or_refusals() {
    let fx = fixture();
    // A clone that never fetched the epic: the commit is remote-only.
    let lone = fx.root.join("lone");
    std::fs::create_dir_all(&lone).unwrap();
    git(&lone, &["init", "-q", "-b", "main"]);
    git(
        &lone,
        &[
            "remote",
            "add",
            "origin",
            fx.root.join("remote.git").to_str().unwrap(),
        ],
    );
    git(&lone, &["fetch", "-q", "origin", "feature/clean"]);
    let mut a = args(&fx, "feature/clean", &fx.clean);
    a["repo"] = json!(lone);
    let (_, r) = cli(&a);
    assert_eq!(r["epic"]["state"], "resolved");
    assert_eq!(r["conflict"]["state"], "unknown");
    assert!(
        r["conflict"]["detail"]
            .as_str()
            .unwrap()
            .contains("nothing was fetched")
    );

    for bad in [
        json!({"environment":"prod"}),
        json!({"environment":"live-eu"}),
        json!({"feature_ref":"feature/clean"}),
        json!({"epic_ref":"refs/tags/v1"}),
        json!({"remote":"https://example.invalid/x.git"}),
        json!({"remote":"nothere"}),
        json!({"feature_sha":"abc"}),
    ] {
        let mut a = args(&fx, "feature/clean", &fx.clean);
        a.as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        let (ok, _) = cli(&a);
        assert!(!ok, "{bad}");
    }
    // PR lookup needs Radar: without config it is unknown, not a guess.
    let mut a = args(&fx, "feature/clean", &fx.clean);
    a.as_object_mut().unwrap().extend(
        json!({"pr_project":"DEMO","pr_repo":"svc","pr":7})
            .as_object()
            .unwrap()
            .clone(),
    );
    let (_, r) = cli(&a);
    assert_eq!(r["pr_lookup"]["state"], "unknown");
    assert_eq!(r["conflict"]["state"], "clean");
}

#[test]
fn mcp_matches_cli_and_is_limited_to_configured_roots() {
    let fx = fixture();
    let cfg = format!(
        "version=1\n[radar]\nexecutable='nonexistent-fixture'\n[workflows]\ndirectory='workflows'\n[agent]\nsession_root={}\n",
        toml::Value::String(fx.root.to_string_lossy().into_owned())
    );
    std::fs::write(fx.root.join("ted.toml"), &cfg).unwrap();
    let call = |a: Value| {
        let mut child = ted()
            .args(["mcp", "--config"])
            .arg(fx.root.join("ted.toml"))
            .arg("--cwd")
            .arg(&fx.root)
            .current_dir(&fx.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let mut p = child.stdin.take().unwrap();
            for m in [
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ted_epic_integration_check","arguments":a}}),
            ] {
                writeln!(p, "{m}").unwrap();
            }
        }
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        serde_json::from_str::<Value>(text.lines().last().unwrap()).unwrap()["result"].clone()
    };
    let a = args(&fx, "feature/conflict", &fx.conflict);
    let (_, from_cli) = cli(&a);
    let from_mcp = tool_ok(call(a.clone()));
    assert_eq!(strip(from_cli), strip(from_mcp));
    // Outside the configured root: refused before any Git runs.
    let outside = tempfile::tempdir().unwrap();
    let mut b = a.clone();
    b["repo"] = json!(outside.path());
    assert_eq!(call(b)["isError"], true);
    // Unknown fields and production are errors on MCP too.
    let mut c = a.clone();
    c["merge"] = json!(true);
    assert_eq!(call(c)["isError"], true);
    let mut d = a.clone();
    d["environment"] = json!("production");
    assert_eq!(call(d)["isError"], true);
}
