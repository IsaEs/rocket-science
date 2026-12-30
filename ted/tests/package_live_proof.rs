//! Shipped CLI, STDIO MCP and loopback HTTP exact baseline proof; only local
//! synthetic bare Git remote, no Radar/company calls or worktree writes.
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};
use ted::{
    analysis_work::{AnalysisApproval, AnalysisDraft, AnalysisState},
    work::{Package, Work},
};
use tempfile::TempDir;

fn git(path: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            cmd.env_remove(k);
        }
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let o = cmd
        .current_dir(path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_SYSTEM", null)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().to_owned()
}
fn toml_path(path: &Path) -> String {
    toml::Value::String(path.to_string_lossy().into_owned()).to_string()
}
struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
    clone: PathBuf,
    seed: PathBuf,
    live: PathBuf,
    state: PathBuf,
    cfg: PathBuf,
    request: Value,
    first: String,
}
impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let origin = root.join("remote.git");
        let seed = root.join("seed");
        let clone = root.join("repos/svc");
        std::fs::create_dir_all(&seed).unwrap();
        std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
        git(
            &root,
            &["init", "--bare", "-b", "main", origin.to_str().unwrap()],
        );
        git(&seed, &["init", "-b", "main"]);
        git(&seed, &["config", "user.email", "fixture@example.invalid"]);
        git(&seed, &["config", "user.name", "fixture"]);
        std::fs::write(seed.join("f"), "first").unwrap();
        git(&seed, &["add", "f"]);
        git(&seed, &["commit", "-qm", "first"]);
        let first = git(&seed, &["rev-parse", "HEAD"]);
        git(&seed, &["branch", "release/live"]);
        git(&seed, &["tag", "-a", "v1", "-m", "fixture"]);
        git(
            &seed,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(&seed, &["push", "origin", "main", "release/live", "v1"]);
        git(
            &root,
            &["clone", origin.to_str().unwrap(), clone.to_str().unwrap()],
        );
        let expected_origin = git(&clone, &["remote", "get-url", "origin"]);
        let pist = root.join("pist");
        std::fs::create_dir_all(&pist).unwrap();
        std::fs::write(
            pist.join("pist.toml"),
            format!(
                "workspace={}\nrepos='repos'\n[services.svc]\nport=12345\n",
                toml_path(&root)
            ),
        )
        .unwrap();
        let live = root.join("live.toml");
        std::fs::write(
            &live,
            "version=1\n[services]\nsvc='origin/release/live'\nother='v1'\n",
        )
        .unwrap();
        let state = root.join("state");
        let work_path = state.join("work/DEMO-1/work.json");
        std::fs::create_dir_all(work_path.parent().unwrap()).unwrap();
        let draft = AnalysisDraft {
            problem: "fixture".into(),
            requirements: "fixture".into(),
            acceptance_criteria: "fixture".into(),
            ..Default::default()
        };
        let work = Work {
            key: "DEMO-1".into(),
            packages: vec![Package {
                id: "p1".into(),
                title: "fixture".into(),
                repo: "svc".into(),
                branch: "feature/DEMO-2".into(),
                subtask: "DEMO-2".into(),
                status: "todo".into(),
                note: String::new(),
                pr_url: String::new(),
            }],
            analysis: Some(AnalysisState {
                revision: 1,
                draft: draft.clone(),
                updated_at: None,
                approval: Some(AnalysisApproval {
                    revision: 1,
                    reviewed_at: "2026-12-29T00:00:00Z".into(),
                    draft,
                    accepted_questions: false,
                    question_reason: String::new(),
                    same_session: None,
                }),
                same_session_approval: None,
                content_approvals: vec![],
            }),
            ..Default::default()
        };
        assert!(work.development_ready());
        std::fs::write(&work_path, serde_json::to_vec(&work).unwrap()).unwrap();
        let cfg = root.join("ted.toml");
        std::fs::create_dir(root.join("workflows")).unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let other_day =
            (chrono::Datelike::weekday(&chrono::Local::now()).num_days_from_monday() + 3) % 7 + 1;
        std::fs::write(&cfg,format!("version=1\n[radar]\nexecutable={}\n[daemon]\nport={port}\nstate_dir='state'\n[workflows]\ndirectory='workflows'\nrunner=false\n[worklog]\nworkdays=[{other_day}]\nauto_send=false\nnotify=false\n[update]\nenabled=false\n[deploy]\nenabled=false\n[pr_gate]\nenabled=false\n[jenkins]\nenabled=false\n[agent.repos.svc]\npath={}\norigin_url={}\n",
            toml_path(&root.join("no-radar-fixture")),toml_path(&clone),toml::Value::String(expected_origin))).unwrap();
        let request = json!({"action":"package_live_proof","key":"DEMO-1","package":"p1","expected_revision":1,
            "expected_binding":work.package_binding_digest(),"live_key":"svc"});
        Self {
            _tmp: tmp,
            root,
            clone,
            seed,
            live,
            state,
            cfg,
            request,
            first,
        }
    }
    fn cmd(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
        cmd.current_dir(&self.root)
            .env("PIST_HOME", self.root.join("pist"))
            .env("LIVE_VERSIONS_FILE", &self.live)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("TED_TOOLS_LOG_DIR", self.root.join("fixture-logs"))
            // Must not redirect a checkout or inject a Git config.
            .env("GIT_DIR", self.root.join("wrong-repo"))
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "remote.origin.url")
            .env("GIT_CONFIG_VALUE_0", "wrong-origin-fixture");
        cmd
    }
    fn cli(&self, req: &Value) -> Output {
        let mut c = self
            .cmd()
            .args(["workspace", "--config"])
            .arg(&self.cfg)
            .args(["--request", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin
            .take()
            .unwrap()
            .write_all(req.to_string().as_bytes())
            .unwrap();
        c.wait_with_output().unwrap()
    }
    fn cli_ok(&self, req: &Value) -> Value {
        let o = self.cli(req);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice(&o.stdout).unwrap()
    }
    fn rpc(&self, req: &Value) -> Value {
        let mut args = req.clone();
        args.as_object_mut().unwrap().remove("action");
        let call = json!({"jsonrpc":"2.0","method":"tools/call","id":1,"params":{"name":"ted_workspace_package_live_proof","arguments":args}});
        let mut c = self
            .cmd()
            .args(["mcp", "--config"])
            .arg(&self.cfg)
            .arg("--cwd")
            .arg(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(c.stdin.take().unwrap(), "{call}").unwrap();
        let o = c.wait_with_output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        v["result"].clone()
    }
    fn snapshot(&self) -> (String, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
        (
            git(
                &self.clone,
                &["for-each-ref", "--format=%(refname) %(objectname)"],
            ),
            std::fs::read(self.clone.join(".git/config")).unwrap(),
            std::fs::read(self.clone.join(".git/index")).unwrap(),
            std::fs::read(self.state.join("work/DEMO-1/work.json")).unwrap(),
            std::fs::read(&self.live).unwrap(),
        )
    }
}
fn stable(mut value: Value) -> Value {
    assert!(value["checked_at"].is_string());
    value.as_object_mut().unwrap().remove("checked_at");
    value
}
struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
fn exact_branch_and_annotated_tag_cli_mcp_http_parity_without_checkout_writes() {
    let f = Fixture::new();
    let before = f.snapshot();
    let cli = f.cli_ok(&f.request);
    assert_eq!(cli["commit_sha"], f.first);
    assert_eq!(cli["remote_ref"], "refs/heads/release/live");
    assert_eq!(cli["remote_object_sha"], f.first);
    assert_eq!(cli["origin_verified"], true);
    assert_eq!(cli["worktree_preparation_authorized"], false);
    assert_eq!(cli["write_authorized"], false);
    assert_eq!(cli["deploy_proven"], false);
    assert_eq!(cli["writes"], "none");
    let rpc = f.rpc(&f.request);
    assert_eq!(rpc["isError"], false, "{rpc}");
    let mcp: Value = serde_json::from_str(rpc["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(stable(cli.clone()), stable(mcp));
    assert_eq!(before, f.snapshot());
    assert!(!f.root.join(".worktrees").exists());

    // Real authenticated loopback daemon on this fixture; no browser, model,
    // real Radar, or real provider process. The daemon's own state is expected.
    let mut daemon = Daemon(
        f.cmd()
            .args(["daemon", "--config"])
            .arg(&f.cfg)
            .arg("--cwd")
            .arg(&f.root)
            .arg("--no-open")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    let url = loop {
        assert!(
            daemon.0.try_wait().unwrap().is_none(),
            "fixture daemon exited"
        );
        if let Ok(url) = std::fs::read_to_string(f.state.join("daemon.url")) {
            break url;
        }
        assert!(Instant::now() < deadline, "fixture daemon startup timeout");
        std::thread::sleep(Duration::from_millis(50));
    };
    let (address, token) = url.trim().split_once("/#token=").unwrap();
    let address = address.strip_prefix("http://").unwrap();
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(65)))
        .unwrap();
    let body = f.request.to_string();
    write!(stream,"POST /api/workspace HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let http: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(stable(cli), stable(http));
    drop(daemon);
    assert_eq!(before, f.snapshot());
    std::fs::write(&f.live, "version=1\n[services]\nsvc='refs/tags/v1'\n").unwrap();
    let tag = f.cli_ok(&f.request);
    assert_eq!(tag["remote_ref"], "refs/tags/v1");
    assert_eq!(tag["commit_sha"], f.first);
    assert_ne!(
        tag["remote_object_sha"], tag["commit_sha"],
        "annotated object != commit"
    );
    assert_eq!(
        tag["remote_object_sha"],
        git(&f.clone, &["rev-parse", "refs/tags/v1"])
    );
}
#[test]
fn stale_remote_collision_missing_map_or_binding_fail_without_fallback_or_mutation() {
    let f = Fixture::new();
    let mut invalid = f.request.clone();
    invalid["expected_binding"] = json!("a".repeat(64));
    assert!(!f.cli(&invalid).status.success());
    invalid = f.request.clone();
    invalid["expected_revision"] = json!(2);
    assert!(!f.cli(&invalid).status.success());
    invalid = f.request.clone();
    invalid["live_key"] = json!("other");
    assert!(!f.cli(&invalid).status.success(), "no guessed mapping");
    invalid = f.request.clone();
    invalid["package"] = json!("p2");
    assert!(!f.cli(&invalid).status.success());
    git(
        &f.clone,
        &[
            "symbolic-ref",
            "refs/remotes/origin/release/live",
            "refs/remotes/origin/main",
        ],
    );
    assert!(
        !f.cli(&f.request).status.success(),
        "symbolic tracking ref must not stand in for exact ref"
    );
    git(
        &f.clone,
        &[
            "symbolic-ref",
            "--delete",
            "refs/remotes/origin/release/live",
        ],
    );
    git(
        &f.clone,
        &["update-ref", "refs/remotes/origin/release/live", &f.first],
    );
    git(&f.clone, &["branch", "feature/DEMO-2"]);
    assert!(
        !f.cli(&f.request).status.success(),
        "existing branch not new work"
    );
    git(&f.clone, &["branch", "-D", "feature/DEMO-2"]);
    let existing = f.root.join(".worktrees/DEMO-2/svc");
    std::fs::create_dir_all(&existing).unwrap();
    assert!(
        !f.cli(&f.request).status.success(),
        "old child-profile worktree not overwritten/adopted"
    );
    std::fs::remove_dir_all(f.root.join(".worktrees")).unwrap();
    git(&f.seed, &["checkout", "release/live"]);
    std::fs::write(f.seed.join("f"), "second").unwrap();
    git(&f.seed, &["commit", "-qam", "second"]);
    git(&f.seed, &["push", "origin", "release/live"]);
    let stale = f.snapshot();
    assert!(
        !f.cli(&f.request).status.success(),
        "local remote tracking stale"
    );
    assert_eq!(stale, f.snapshot());
    assert_eq!(f.rpc(&f.request)["isError"], true);
    // An explicitly authorized fetch outside this adapter proves the next
    // call uses new remote evidence, not cached SHA or local branches.
    git(&f.clone, &["fetch", "origin"]);
    let after = f.cli_ok(&f.request);
    assert_ne!(after["commit_sha"], f.first);
    git(&f.seed, &["tag", "release/live"]);
    git(&f.seed, &["push", "origin", "refs/tags/release/live"]);
    git(&f.clone, &["fetch", "origin", "--tags"]);
    std::fs::write(&f.live, "version=1\n[services]\nsvc='release/live'\n").unwrap();
    let before = f.snapshot();
    assert!(
        !f.cli(&f.request).status.success(),
        "ambiguous branch/tag—even same commit—refused"
    );
    assert_eq!(before, f.snapshot());
    std::fs::write(&f.live, "version=1\n[services]\nsvc='origin/HEAD'\n").unwrap();
    assert!(!f.cli(&f.request).status.success());
    std::fs::write(
        &f.live,
        "version=1\n[services]\nsvc='origin/release/live'\n",
    )
    .unwrap();
    // The remote can advertise an annotated tag which peels to a blob.
    // Even fresh matching tag identity is not proof of a commit.
    let blob = git(&f.seed, &["rev-parse", "HEAD:f"]);
    git(&f.seed, &["tag", "-a", "blobtag", "-m", "fixture", &blob]);
    git(&f.seed, &["push", "origin", "refs/tags/blobtag"]);
    git(&f.clone, &["fetch", "origin", "--tags"]);
    std::fs::write(&f.live, "version=1\n[services]\nsvc='refs/tags/blobtag'\n").unwrap();
    let before = f.snapshot();
    assert!(
        !f.cli(&f.request).status.success(),
        "annotated tag target cannot be a blob"
    );
    assert_eq!(before, f.snapshot());
    std::fs::write(
        &f.live,
        "version=1\n[services]\nsvc='origin/release/live'\n",
    )
    .unwrap();
    git(&f.seed, &["checkout", "main"]);
    git(
        &f.seed,
        &["push", "origin", "--delete", "refs/heads/release/live"],
    );
    let before = f.snapshot();
    assert!(
        !f.cli(&f.request).status.success(),
        "deleted ref cannot use old local tracking ref"
    );
    assert_eq!(before, f.snapshot());
    git(
        &f.clone,
        &[
            "remote",
            "set-url",
            "origin",
            f.root.join("wrong.git").to_str().unwrap(),
        ],
    );
    assert!(
        !f.cli(&f.request).status.success(),
        "wrong origin rejected before network"
    );
    assert!(!f.root.join(".worktrees").exists());
}

#[test]
fn existing_remote_task_branch_must_not_prove_new_package() {
    let f = Fixture::new();
    git(&f.seed, &["branch", "feature/DEMO-2"]);
    git(&f.seed, &["push", "origin", "feature/DEMO-2"]);
    let before = f.snapshot();
    let out = f.cli(&f.request);
    assert_eq!(before, f.snapshot());
    assert!(
        !out.status.success(),
        "remote task branch should deny new package evidence: {}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[cfg(unix)]
#[test]
fn live_proof_never_passes_inherited_askpass_to_git() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let bin = f.root.join("probe-bin");
    std::fs::create_dir(&bin).unwrap();
    let marker = f.root.join("askpass-was-called");
    let askpass = bin.join("askpass");
    let wrapper = bin.join("git");
    std::fs::write(
        &askpass,
        r#"#!/bin/sh
printf fixture > "$TED_TEST_ASKPASS_MARKER"
"#,
    )
    .unwrap();
    std::fs::write(
        &wrapper,
        r#"#!/bin/sh
if [ "${SSH_ASKPASS+x}" = x ] || [ "${SSH_ASKPASS_REQUIRE+x}" = x ]; then
  "$SSH_ASKPASS" fixture >/dev/null
  exit 88
fi
exec "$TED_TEST_REAL_GIT" "$@"
"#,
    )
    .unwrap();
    for path in [&askpass, &wrapper] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let real_git = Command::new("which").arg("git").output().unwrap();
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout).unwrap();
    let mut paths = vec![bin.clone()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let mut c = f
        .cmd()
        .args(["workspace", "--config"])
        .arg(&f.cfg)
        .args(["--request", "-"])
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("SSH_ASKPASS", &askpass)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env("TED_TEST_ASKPASS_MARKER", &marker)
        .env("TED_TEST_REAL_GIT", real_git.trim())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(f.request.to_string().as_bytes())
        .unwrap();
    let out = c.wait_with_output().unwrap();
    assert!(!marker.exists(), "inherited askpass reached spawned Git");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(unix)]
#[test]
fn task_branch_appearing_between_remote_reads_denies_new_package_proof() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let bin = f.root.join("late-probe-bin");
    std::fs::create_dir(&bin).unwrap();
    let marker = f.root.join("first-advertisement");
    let wrapper = bin.join("git");
    // Execute the real Git command. Only the first completed advertisement
    // advances our synthetic bare remote, never the inspected checkout.
    std::fs::write(&wrapper, r#"#!/bin/sh
for arg in "$@"; do
  if [ "$arg" = ls-remote ] && [ ! -e "$TED_TEST_MARKER" ]; then
    "$TED_TEST_REAL_GIT" "$@" || exit $?
    "$TED_TEST_REAL_GIT" --git-dir="$TED_TEST_REMOTE" update-ref refs/heads/feature/DEMO-2 "$TED_TEST_SHA" || exit $?
    printf x > "$TED_TEST_MARKER"
    exit 0
  fi
done
exec "$TED_TEST_REAL_GIT" "$@"
"#).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let real_git = Command::new("which").arg("git").output().unwrap();
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout).unwrap();
    let mut paths = vec![bin.clone()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let before = f.snapshot();
    let mut c = f
        .cmd()
        .args(["workspace", "--config"])
        .arg(&f.cfg)
        .args(["--request", "-"])
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("TED_TEST_MARKER", &marker)
        .env("TED_TEST_REAL_GIT", real_git.trim())
        .env("TED_TEST_REMOTE", f.root.join("remote.git"))
        .env("TED_TEST_SHA", &f.first)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(f.request.to_string().as_bytes())
        .unwrap();
    let out = c.wait_with_output().unwrap();
    assert!(marker.exists(), "first synthetic advertisement completed");
    assert!(!out.status.success(), "late remote task branch must deny");
    assert_eq!(before, f.snapshot());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Uzak görev branch'i zaten var"));
}
