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

/// base -> epic edits pom.xml; `clean` edits another file; `conflict` edits pom.xml
/// differently. The bare remote lives at `DEMO/svc.git` so `origin` names DEMO/svc.
fn fixture() -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    // Not canonicalized: on Windows that yields a `\\?\` path Git reads as a host name.
    let root = tmp.path().to_path_buf();
    let remote = root.join("DEMO").join("svc.git");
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
    // Fake Radar and config.
    let fake = root.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args([
                "--edition=2021",
                "tests/fixtures/fake-integration-radar.rs",
                "-o"
            ])
            .arg(&fake)
            .status()
            .unwrap()
            .success()
    );
    let cfg = format!(
        "version=1\n[radar]\nexecutable={}\n[workflows]\ndirectory='workflows'\n[agent]\nsession_root={}\n[[epic_integration.allow]]\nenvironment='test'\nproject='DEMO'\nrepo='svc'\nepic_ref='refs/heads/epic/example'\norigin_url={}\nbitbucket_url='https://git.example.invalid'\n",
        toml::Value::String(fake.to_string_lossy().into_owned()),
        toml::Value::String(root.to_string_lossy().into_owned()),
        toml::Value::String(remote.to_string_lossy().into_owned())
    );
    std::fs::write(root.join("ted.toml"), cfg).unwrap();
    let fx = Fx {
        _tmp: tmp,
        root,
        work,
        base,
        epic,
        clean,
        conflict,
    };
    set_pr(&fx, "feature/clean", &fx.clean, &fx.epic);
    fx
}

fn set_pr(fx: &Fx, branch: &str, source: &str, target: &str) {
    let repo = json!({"slug":"svc","project":{"key":"DEMO"}});
    std::fs::write(
        fx.root.join("pr.json"),
        json!({"pull_request":{"id":7,"state":"OPEN","draft":false,
            "fromRef":{"id":format!("refs/heads/{branch}"),"latestCommit":source,"repository":repo},
            "toRef":{"id":"refs/heads/epic/example","latestCommit":target,"repository":repo}},
            "changes":[]})
        .to_string(),
    )
    .unwrap();
}

fn args(fx: &Fx, branch: &str, sha: &str) -> Value {
    json!({"repo":fx.work,"environment":"test","project":"DEMO","repo_slug":"svc","pr":7,
        "feature_ref":format!("refs/heads/{branch}"),"feature_sha":sha,
        "epic_ref":"refs/heads/epic/example"})
}
fn cli(fx: &Fx, a: &Value) -> (bool, Value) {
    let mut c = ted();
    c.current_dir(&fx.root)
        .args(["epic-integration", "check", "--config"])
        .arg(fx.root.join("ted.toml"))
        .arg("--cwd")
        .arg(&fx.root);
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
    v.as_object_mut().unwrap().remove("observed_at");
    // The MCP surface canonicalizes the path (a `\\?\` form on Windows); the rest must match.
    v["request"].as_object_mut().unwrap().remove("repo");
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
fn assert_never_permitted(r: &Value) {
    assert_eq!(r["evidence_complete"], false); // the Jira link is never verified here
    assert_eq!(r["integration_proposal"]["state"], "blocked");
    assert_eq!(r["proposed_steps"], json!([]));
    assert!(
        r["blocked_by"]
            .as_array()
            .unwrap()
            .contains(&json!("task_link_unverified"))
    );
    assert_eq!(r["merge_permitted"], false);
    assert_eq!(r["integration_eligible"], false);
    assert_eq!(r["task_link_verified"], false);
    assert_eq!(r["writes"], "none");
}

#[test]
fn exact_evidence_is_needed_for_a_proposal_and_nothing_is_written() {
    let fx = fixture();
    let before = snapshot(&fx.work);

    let (_, clean) = cli(&fx, &args(&fx, "feature/clean", &fx.clean));
    assert_eq!(clean["origin_identity"], "verified");
    assert_eq!(clean["source_push"]["state"], "pushed");
    assert_eq!(clean["epic"]["state"], "resolved");
    assert_eq!(clean["epic_sha"], fx.epic);
    assert_eq!(clean["pr_lookup"]["state"], "found");
    assert_eq!(clean["conflict"]["state"], "clean");
    assert_eq!(clean["observation_complete"], true);
    assert_eq!(clean["recheck"]["state"], "unchanged");
    assert!(clean["observed_at"]["recheck"].is_string());
    assert_never_permitted(&clean);

    // A conflict on an unpushed feature is observed, but no proposal is made.
    set_pr(&fx, "feature/conflict", &fx.conflict, &fx.epic);
    let (_, unpushed) = cli(&fx, &args(&fx, "feature/conflict", &fx.conflict));
    assert_eq!(unpushed["source_push"]["state"], "not_pushed");
    assert_eq!(unpushed["conflict"]["state"], "conflict");
    assert_eq!(unpushed["conflicted_files"], json!(["pom.xml"]));
    assert_eq!(unpushed["observation_complete"], false);
    assert_never_permitted(&unpushed);
    git(&fx.work, &["push", "-q", "origin", "feature/conflict"]);
    let (_, conflict) = cli(&fx, &args(&fx, "feature/conflict", &fx.conflict));
    assert_eq!(conflict["source_push"]["state"], "pushed");
    // Even exact conflict evidence makes no proposal while the Jira link is unverified.
    assert_eq!(conflict["observation_complete"], true);
    assert_eq!(conflict["integration_proposal"]["state"], "blocked");
    assert_never_permitted(&conflict);
    git(
        &fx.work,
        &["push", "-q", "origin", "--delete", "feature/conflict"],
    );

    // PR evidence: a mismatch or a failed lookup blocks the proposal, never guesses.
    set_pr(&fx, "feature/clean", &fx.conflict, &fx.epic); // PR points at another commit
    let (_, mismatch) = cli(&fx, &args(&fx, "feature/clean", &fx.clean));
    assert_eq!(mismatch["pr_lookup"]["state"], "mismatch");
    assert!(
        mismatch["pr_lookup"]["detail"]
            .as_str()
            .unwrap()
            .contains("source_commit")
    );
    assert_eq!(mismatch["integration_proposal"]["state"], "blocked");
    std::fs::remove_file(fx.root.join("pr.json")).unwrap();
    let (_, missing) = cli(&fx, &args(&fx, "feature/clean", &fx.clean));
    assert_eq!(missing["pr_lookup"]["state"], "unknown");
    assert!(
        !missing["pr_lookup"]["detail"]
            .as_str()
            .unwrap()
            .contains("fixture")
    );
    assert_eq!(missing["conflict"]["state"], "clean");
    assert_eq!(missing["integration_proposal"]["state"], "blocked");
    set_pr(&fx, "feature/clean", &fx.clean, &fx.epic);

    // A PR answered from Radar's stale cache is not current: unknown, never found.
    let mut stale = std::fs::read_to_string(fx.root.join("pr.json")).unwrap();
    stale = stale.replacen(
        "\"pull_request\":{",
        "\"pull_request\":{\"_radar_cache\":{\"status\":\"stale\"},",
        1,
    );
    std::fs::write(fx.root.join("pr.json"), &stale).unwrap();
    let (_, stale_pr) = cli(&fx, &args(&fx, "feature/clean", &fx.clean));
    assert_eq!(stale_pr["pr_lookup"]["state"], "unknown");
    assert!(
        stale_pr["pr_lookup"]["detail"]
            .as_str()
            .unwrap()
            .contains("stale")
    );
    assert_eq!(stale_pr["observation_complete"], false);
    set_pr(&fx, "feature/clean", &fx.clean, &fx.epic);

    // A different commit on the pushed feature ref is reported, not hidden.
    let (_, moved) = cli(&fx, &args(&fx, "feature/clean", &fx.conflict));
    assert_eq!(moved["source_push"]["state"], "different");
    assert_eq!(moved["integration_proposal"]["state"], "blocked");

    // Stale epic, absent epic ref and unreadable remote: blocked, never a conflict.
    let mut stale = args(&fx, "feature/clean", &fx.clean);
    stale["expected_epic_sha"] = json!(fx.base);
    let (_, stale) = cli(&fx, &stale);
    assert_eq!(stale["epic"]["state"], "stale");
    assert_eq!(stale["conflict"]["state"], "unknown");
    assert_eq!(stale["integration_proposal"]["state"], "blocked");
    git(
        &fx.work,
        &[
            "remote",
            "set-url",
            "origin",
            fx.root.join("DEMO").join("gone.git").to_str().unwrap(),
        ],
    );
    let (ok, down) = cli(&fx, &args(&fx, "feature/clean", &fx.clean));
    // The origin identity no longer matches DEMO/svc, so the request is refused outright.
    assert!(!ok && down.is_null());
    let moved_remote = fx.root.join("DEMO").join("svc.git");
    std::fs::rename(&moved_remote, fx.root.join("DEMO").join("svc-off")).unwrap();
    git(
        &fx.work,
        &[
            "remote",
            "set-url",
            "origin",
            moved_remote.to_str().unwrap(),
        ],
    );
    let (_, down) = cli(&fx, &args(&fx, "feature/clean", &fx.clean));
    assert_eq!(down["source_push"]["state"], "unknown");
    assert_eq!(down["epic"]["state"], "unresolved");
    assert_eq!(down["conflict"]["state"], "unknown");
    assert_eq!(down["integration_proposal"]["state"], "blocked");
    for field in ["source_push", "epic"] {
        let detail = down[field]["detail"].as_str().unwrap();
        assert!(
            !detail.contains("fatal") && !detail.contains(fx.root.to_str().unwrap()),
            "{detail}"
        );
    }
    assert_never_permitted(&down);
    std::fs::rename(fx.root.join("DEMO").join("svc-off"), &moved_remote).unwrap();

    // Nothing changed locally: refs, object count, index, HEAD.
    assert_eq!(snapshot(&fx.work), before);
}

#[test]
fn local_merge_drivers_never_run_and_missing_objects_are_unknown() {
    let fx = fixture();
    let marker = fx.root.join("driver-ran");
    let marker_sh = marker.to_string_lossy().replace('\\', "/");
    write(&fx.work, ".git/info/attributes", "pom.xml merge=marker\n");
    git(
        &fx.work,
        &[
            "config",
            "merge.marker.driver",
            &format!("echo ran > '{marker_sh}'; exit 1"),
        ],
    );
    // Control: Git itself runs the configured driver on this conflict.
    git(
        &fx.work,
        &["checkout", "-q", "-b", "control", "feature/conflict"],
    );
    let status = Command::new("git")
        .args(["merge", "--no-commit", "--no-ff", "epic/example"])
        .current_dir(&fx.work)
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .status()
        .unwrap();
    let _ = status;
    let _ = Command::new("git")
        .args(["merge", "--abort"])
        .current_dir(&fx.work)
        .status();
    let control_ran = marker.exists();
    let _ = std::fs::remove_file(&marker);
    git(&fx.work, &["checkout", "-q", "feature/clean"]);
    // Same for the checkout's remote settings: an upload-pack command must not run.
    let up_marker = fx.root.join("uploadpack-ran");
    let up_sh = up_marker.to_string_lossy().replace('\\', "/");
    git(
        &fx.work,
        &[
            "config",
            "remote.origin.uploadpack",
            &format!("echo ran > '{up_sh}'; git-upload-pack"),
        ],
    );
    let _ = Command::new("git")
        .args(["ls-remote", "origin"])
        .current_dir(&fx.work)
        .output();
    let up_control = up_marker.exists();
    #[cfg(unix)]
    assert!(
        up_control,
        "control: Git itself must run the configured upload-pack"
    );
    let _ = std::fs::remove_file(&up_marker);
    set_pr(&fx, "feature/conflict", &fx.conflict, &fx.epic);
    git(&fx.work, &["push", "-q", "origin", "feature/conflict"]);
    let (_, r) = cli(&fx, &args(&fx, "feature/conflict", &fx.conflict));
    assert!(
        !up_marker.exists(),
        "checkout upload-pack ran (control ran: {up_control})"
    );
    assert_eq!(r["source_push"]["state"], "pushed");
    assert_eq!(r["conflict"]["state"], "conflict");
    assert!(
        !marker.exists(),
        "an external merge driver ran (control ran: {control_ran})"
    );

    // A clone that never fetched the epic: the commit is remote-only, so unknown.
    let lone = fx.root.join("lone");
    std::fs::create_dir_all(&lone).unwrap();
    git(&lone, &["init", "-q", "-b", "main"]);
    git(
        &lone,
        &[
            "remote",
            "add",
            "origin",
            fx.root.join("DEMO").join("svc.git").to_str().unwrap(),
        ],
    );
    git(&lone, &["fetch", "-q", "origin", "feature/clean"]);
    let mut a = args(&fx, "feature/clean", &fx.clean);
    a["repo"] = json!(lone);
    let (_, r) = cli(&fx, &a);
    assert_eq!(r["epic"]["state"], "resolved");
    assert_eq!(r["conflict"]["state"], "unknown");
    assert!(
        r["conflict"]["detail"]
            .as_str()
            .unwrap()
            .contains("nothing was fetched")
    );
    assert_eq!(r["integration_proposal"]["state"], "blocked");
}

#[test]
fn refusals_are_errors_not_reports() {
    let fx = fixture();
    for bad in [
        json!({"environment":"prod"}),
        json!({"environment":"live-eu"}),
        json!({"environment":"uat"}), // not in the allow-list
        json!({"project":"OTHER"}),
        json!({"feature_ref":"feature/clean"}),
        json!({"epic_ref":"refs/tags/v1"}),
        json!({"epic_ref":"refs/heads/epic/other"}), // not in the allow-list
        json!({"feature_sha":"abc"}),
        json!({"pr":0}),
    ] {
        let mut a = args(&fx, "feature/clean", &fx.clean);
        a.as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        let (ok, out) = cli(&fx, &a);
        assert!(!ok && out.is_null(), "{bad}");
    }
    // Not the Git top-level, and an origin that is another repository.
    let sub = fx.work.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let mut a = args(&fx, "feature/clean", &fx.clean);
    a["repo"] = json!(sub);
    assert!(!cli(&fx, &a).0);
    git(
        &fx.work,
        &[
            "remote",
            "set-url",
            "origin",
            fx.root.join("DEMO").join("other.git").to_str().unwrap(),
        ],
    );
    assert!(!cli(&fx, &args(&fx, "feature/clean", &fx.clean)).0);
    // An empty allow-list refuses everything.
    let text = std::fs::read_to_string(fx.root.join("ted.toml")).unwrap();
    std::fs::write(
        fx.root.join("ted.toml"),
        text.split("[[epic_integration.allow]]").next().unwrap(),
    )
    .unwrap();
    git(
        &fx.work,
        &[
            "remote",
            "set-url",
            "origin",
            fx.root.join("DEMO").join("svc.git").to_str().unwrap(),
        ],
    );
    assert!(!cli(&fx, &args(&fx, "feature/clean", &fx.clean)).0);
}

#[test]
fn mcp_matches_cli_and_is_limited_to_configured_roots() {
    let fx = fixture();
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
    let a = args(&fx, "feature/clean", &fx.clean);
    let (_, from_cli) = cli(&fx, &a);
    let from_mcp = tool_ok(call(a.clone()));
    assert_eq!(strip(from_cli), strip(from_mcp));
    // Outside the configured root: refused before any Git runs.
    let outside = tempfile::tempdir().unwrap();
    let mut b = a.clone();
    b["repo"] = json!(outside.path());
    assert_eq!(call(b)["isError"], true);
    // Unknown fields, production and the removed `remote` field are errors on MCP too.
    for extra in [
        json!({"merge":true}),
        json!({"environment":"production"}),
        json!({"remote":"origin"}),
    ] {
        let mut c = a.clone();
        c.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert_eq!(call(c)["isError"], true, "{extra}");
    }
}

#[test]
fn lookalike_origin_and_annotated_tag_objects_are_not_accepted() {
    let fx = fixture();
    // Same DEMO/svc.git suffix, different place: only the configured origin is trusted.
    let evil = fx.root.join("evil").join("DEMO").join("svc.git");
    std::fs::create_dir_all(evil.parent().unwrap()).unwrap();
    git(
        &fx.root,
        &[
            "clone",
            "-q",
            "--bare",
            fx.root.join("DEMO").join("svc.git").to_str().unwrap(),
            evil.to_str().unwrap(),
        ],
    );
    git(
        &fx.work,
        &["remote", "set-url", "origin", evil.to_str().unwrap()],
    );
    let (ok, out) = cli(&fx, &args(&fx, "feature/clean", &fx.clean));
    assert!(!ok && out.is_null(), "a lookalike origin must be refused");
    git(
        &fx.work,
        &[
            "remote",
            "set-url",
            "origin",
            fx.root.join("DEMO").join("svc.git").to_str().unwrap(),
        ],
    );
    // A helper-transport origin cannot even be configured.
    let text = std::fs::read_to_string(fx.root.join("ted.toml")).unwrap();
    std::fs::write(
        fx.root.join("bad.toml"),
        text.replace(
            &format!(
                "origin_url={}",
                toml::Value::String(
                    fx.root
                        .join("DEMO")
                        .join("svc.git")
                        .to_string_lossy()
                        .into_owned()
                )
            ),
            "origin_url='ext::sh -c id'",
        ),
    )
    .unwrap();
    let o = ted()
        .current_dir(&fx.root)
        .args(["epic-integration", "check", "--config"])
        .arg(fx.root.join("bad.toml"))
        .arg("--cwd")
        .arg(&fx.root)
        .args(["--repo"])
        .arg(&fx.work)
        .args([
            "--environment",
            "test",
            "--project",
            "DEMO",
            "--repo-slug",
            "svc",
            "--pr",
            "7",
            "--feature-ref",
            "refs/heads/feature/clean",
            "--feature-sha",
        ])
        .arg(&fx.clean)
        .args(["--epic-ref", "refs/heads/epic/example"])
        .output()
        .unwrap();
    assert!(!o.status.success());

    // An annotated tag object is not a commit: no peeling, no conflict statement.
    git(&fx.work, &["tag", "-a", "-m", "synthetic", "t1", &fx.clean]);
    let tag = git(&fx.work, &["rev-parse", "t1"]);
    assert_ne!(tag, fx.clean);
    let (_, r) = cli(&fx, &args(&fx, "feature/clean", &tag));
    assert_ne!(r["conflict"]["state"], "clean");
    assert_ne!(r["conflict"]["state"], "conflict");
    assert_eq!(r["observation_complete"], false);
    assert_never_permitted(&r);
}

#[test]
fn a_changed_pr_between_reads_voids_the_conflict_statement() {
    let fx = fixture();
    set_pr(&fx, "feature/conflict", &fx.conflict, &fx.epic);
    git(&fx.work, &["push", "-q", "origin", "feature/conflict"]);
    let merged = std::fs::read_to_string(fx.root.join("pr.json"))
        .unwrap()
        .replace("\"OPEN\"", "\"MERGED\"");
    std::fs::write(fx.root.join("pr2.json"), merged).unwrap();
    let (_, r) = cli(&fx, &args(&fx, "feature/conflict", &fx.conflict));
    assert_eq!(r["recheck"]["state"], "changed");
    assert_eq!(r["conflict"]["state"], "unknown");
    assert_eq!(r["conflicted_files"], json!([]));
    assert_eq!(r["observation_complete"], false);
    assert!(
        r["blocked_by"]
            .as_array()
            .unwrap()
            .contains(&json!("refs_or_pr_changed_during_check"))
    );
    assert_never_permitted(&r);
}

fn set_jira(fx: &Fx, issue: Value, panel: Value) {
    std::fs::write(fx.root.join("issue.json"), issue.to_string()).unwrap();
    std::fs::write(
        fx.root.join("prs.json"),
        json!({"issue":"PROJ-12","pull_requests":panel}).to_string(),
    )
    .unwrap();
}
fn good_issue() -> Value {
    json!({"key":"PROJ-12","fields":{"issuetype":{"subtask":true},
        "parent":{"key":"PROJ-10"},"status":{"statusCategory":{"key":"indeterminate"}}}})
}
fn good_panel() -> Value {
    json!([{"id":7,"project":"DEMO","repo":"svc","status":"OPEN",
        "from":"feature/clean","to":"epic/example",
        "url":"https://git.example.invalid/projects/DEMO/repos/svc/pull-requests/7/overview"}])
}
fn jira_args(fx: &Fx) -> Value {
    let mut a = args(fx, "feature/clean", &fx.clean);
    a["jira_subtask"] = json!("PROJ-12");
    a["jira_story"] = json!("PROJ-10");
    a
}

#[test]
fn task_link_comes_only_from_jira_and_never_enables_a_proposal() {
    let fx = fixture();
    let before = snapshot(&fx.work);

    // No Jira input or unreadable Jira: unknown, never verified.
    let (_, none) = cli(&fx, &args(&fx, "feature/clean", &fx.clean));
    assert_eq!(none["task_link"]["state"], "unknown");
    assert_eq!(none["task_link_verified"], false);
    let (_, down) = cli(&fx, &jira_args(&fx));
    assert_eq!(down["task_link"]["state"], "unknown");
    assert!(
        !down["task_link"]["detail"]
            .as_str()
            .unwrap()
            .contains("fixture")
    );

    // Exact link read from Jira: verified, yet no proposal, no eligibility, no merge.
    set_jira(&fx, good_issue(), good_panel());
    let (_, ok) = cli(&fx, &jira_args(&fx));
    assert_eq!(ok["task_link"]["state"], "verified", "{}", ok["task_link"]);
    assert_eq!(ok["task_link_verified"], true);
    assert_eq!(ok["observation_complete"], true);
    assert_eq!(ok["evidence_complete"], true);
    assert_eq!(ok["integration_proposal"]["state"], "blocked");
    assert_eq!(ok["proposed_steps"], json!([]));
    assert_eq!(ok["integration_eligible"], false);
    assert_eq!(ok["merge_permitted"], false);
    assert_eq!(ok["writes"], "none");

    // Wrong sub-task facts: mismatch, naming fields only.
    for (path, value, field) in [
        ("/fields/issuetype/subtask", json!(false), "not_a_subtask"),
        ("/fields/parent/key", json!("PROJ-99"), "parent_key"),
        (
            "/fields/status/statusCategory/key",
            json!("done"),
            "status_done",
        ),
    ] {
        let mut bad = good_issue();
        *bad.pointer_mut(path).unwrap() = value;
        set_jira(&fx, bad, good_panel());
        let (_, r) = cli(&fx, &jira_args(&fx));
        assert_eq!(r["task_link"]["state"], "mismatch", "{field}");
        assert!(r["task_link"]["detail"].as_str().unwrap().contains(field));
        assert_eq!(r["task_link_verified"], false);
        assert_eq!(r["evidence_complete"], false);
    }
    // Wrong panel entry: another target, repo, source or a merged PR.
    for (key, value, field) in [
        ("to", json!("epic/other"), "target_branch"),
        ("from", json!("feature/x"), "source_branch"),
        ("status", json!("MERGED"), "pr_status"),
    ] {
        let mut panel = good_panel();
        panel[0][key] = value;
        set_jira(&fx, good_issue(), panel);
        let (_, r) = cli(&fx, &jira_args(&fx));
        assert_eq!(r["task_link"]["state"], "mismatch", "{field}");
        assert!(r["task_link"]["detail"].as_str().unwrap().contains(field));
    }
    // Radar's stale cache (or a failed refresh) in either Jira answer is never current.
    let mut stale_issue = good_issue();
    stale_issue["_radar_cache"] = json!({"status": "stale"});
    set_jira(&fx, stale_issue, good_panel());
    let (_, s1) = cli(&fx, &jira_args(&fx));
    assert_eq!(s1["task_link"]["state"], "unknown");
    assert!(
        s1["task_link"]["detail"]
            .as_str()
            .unwrap()
            .contains("stale")
    );
    assert_eq!(s1["task_link_verified"], false);
    std::fs::write(fx.root.join("issue.json"), good_issue().to_string()).unwrap();
    std::fs::write(
        fx.root.join("prs.json"),
        json!({"issue":"PROJ-12","pull_requests":good_panel(),"_radar_cache":{"status":"stale"}})
            .to_string(),
    )
    .unwrap();
    let (_, s2) = cli(&fx, &jira_args(&fx));
    assert_eq!(s2["task_link"]["state"], "unknown");
    assert!(
        s2["task_link"]["detail"]
            .as_str()
            .unwrap()
            .contains("stale")
    );
    assert_eq!(s2["evidence_complete"], false);
    let mut failed_refresh = good_issue();
    failed_refresh["_error"] = json!("refresh failed");
    set_jira(&fx, failed_refresh, good_panel());
    assert_eq!(cli(&fx, &jira_args(&fx)).1["task_link"]["state"], "unknown");

    // Status category must be a known open one: missing or unknown is not verification.
    for cat in [json!("new"), json!("indeterminate")] {
        let mut ok = good_issue();
        ok["fields"]["status"]["statusCategory"]["key"] = cat;
        set_jira(&fx, ok, good_panel());
        assert_eq!(
            cli(&fx, &jira_args(&fx)).1["task_link"]["state"],
            "verified"
        );
    }
    for bad in [None, Some(json!("weird")), Some(json!(null))] {
        let mut issue = good_issue();
        match bad {
            Some(v) => issue["fields"]["status"]["statusCategory"]["key"] = v,
            None => {
                issue["fields"].as_object_mut().unwrap().remove("status");
            }
        }
        set_jira(&fx, issue, good_panel());
        let (_, r) = cli(&fx, &jira_args(&fx));
        assert_eq!(r["task_link"]["state"], "unknown");
        assert_eq!(r["task_link_verified"], false);
    }
    // Bitbucket ids are repository-local: the same id in another repo or on another
    // host decides nothing, and contradictory duplicates are unknown.
    let other_repo = json!({"id":7,"project":"DEMO","repo":"other","status":"MERGED",
        "from":"x","to":"y","url":"https://git.example.invalid/projects/DEMO/repos/other/pull-requests/7"});
    set_jira(
        &fx,
        good_issue(),
        json!([other_repo, good_panel()[0].clone()]),
    );
    assert_eq!(
        cli(&fx, &jira_args(&fx)).1["task_link"]["state"],
        "verified"
    );
    set_jira(&fx, good_issue(), json!([other_repo.clone()]));
    assert_eq!(cli(&fx, &jira_args(&fx)).1["task_link"]["state"], "unknown");
    let mut contradicting = good_panel()[0].clone();
    contradicting["to"] = json!("epic/other");
    set_jira(
        &fx,
        good_issue(),
        json!([good_panel()[0].clone(), contradicting]),
    );
    let (_, dup) = cli(&fx, &jira_args(&fx));
    assert_eq!(dup["task_link"]["state"], "unknown");
    assert!(
        dup["task_link"]["detail"]
            .as_str()
            .unwrap()
            .contains("contradicting")
    );
    set_jira(
        &fx,
        good_issue(),
        json!([good_panel()[0].clone(), good_panel()[0].clone()]),
    );
    assert_eq!(
        cli(&fx, &jira_args(&fx)).1["task_link"]["state"],
        "verified"
    );
    for url in [
        "https://evil.example.invalid/projects/DEMO/repos/svc/pull-requests/7",
        "https://git.example.invalid.evil/projects/DEMO/repos/svc/pull-requests/7",
        "https://git.example.invalid/projects/DEMO/repos/svc/pull-requests/77",
        "https://git.example.invalid/projects/OTHER/repos/svc/pull-requests/7",
        "https://git.example.invalid/projects/DEMO/repos/svc/pull-requests/7/../77/overview",
        "https://git.example.invalid/projects/DEMO/repos/svc/pull-requests/7/%2e%2e/77/overview",
        "https://git.example.invalid/projects/DEMO/repos/svc/pull-requests/7/overview?x=1",
        "https://git.example.invalid/projects/DEMO/repos/svc/pull-requests/7#frag",
        "https://git.example.invalid/projects/DEMO/repos/svc/pull-requests/7/anything",
        "https://git.example.invalid/PROJECTS/DEMO/repos/svc/pull-requests/7",
        "https://git.example.invalid/projects/DEMO/repos/svc/pull-requests/7/OVERVIEW",
        "https://git.example.invalid/projects/DEMO/repos/svc/pull-requests/7/",
    ] {
        let mut e = good_panel()[0].clone();
        e["url"] = json!(url);
        set_jira(&fx, good_issue(), json!([e]));
        let (_, r) = cli(&fx, &jira_args(&fx));
        assert_eq!(r["task_link"]["state"], "mismatch", "{url}");
        assert!(
            r["task_link"]["detail"]
                .as_str()
                .unwrap()
                .contains("pr_address")
        );
    }
    // Without a configured trusted Bitbucket address the link cannot be verified.
    set_jira(&fx, good_issue(), good_panel());
    let text = std::fs::read_to_string(fx.root.join("ted.toml")).unwrap();
    std::fs::write(
        fx.root.join("nobb.toml"),
        text.replace("bitbucket_url='https://git.example.invalid'\n", ""),
    )
    .unwrap();
    let mut c = ted();
    c.current_dir(&fx.root)
        .args(["epic-integration", "check", "--config"])
        .arg(fx.root.join("nobb.toml"))
        .arg("--cwd")
        .arg(&fx.root);
    for (k, v) in jira_args(&fx).as_object().unwrap() {
        c.arg(format!("--{}", k.replace('_', "-"))).arg(
            v.as_str()
                .map(str::to_string)
                .unwrap_or_else(|| v.to_string()),
        );
    }
    let nobb: Value = serde_json::from_slice(&c.output().unwrap().stdout).unwrap();
    assert_eq!(nobb["task_link"]["state"], "unknown");
    assert_eq!(nobb["task_link_verified"], false);

    // The PR is not in the panel (or only another one is): unknown, the panel may lag.
    set_jira(
        &fx,
        good_issue(),
        json!([{"id":8,"project":"DEMO","repo":"svc","status":"OPEN","from":"feature/clean","to":"epic/example"}]),
    );
    let (_, missing) = cli(&fx, &jira_args(&fx));
    assert_eq!(missing["task_link"]["state"], "unknown");

    // A key in the PR title or branch is a hint only, and PROJ-123 is not PROJ-12.
    let repo = json!({"slug":"svc","project":{"key":"DEMO"}});
    let pr_with_title = |title: &str| {
        std::fs::write(
            fx.root.join("pr.json"),
            json!({"pull_request":{"id":7,"state":"OPEN","title":title,
                "fromRef":{"id":"refs/heads/feature/clean","latestCommit":fx.clean,"repository":repo},
                "toRef":{"id":"refs/heads/epic/example","latestCommit":fx.epic,"repository":repo}},
                "changes":[]})
            .to_string(),
        )
        .unwrap();
    };
    pr_with_title("PROJ-12: change");
    let (_, hinted) = cli(&fx, &jira_args(&fx));
    assert_eq!(hinted["task_link_hint"], "key_in_title_or_branch");
    assert_eq!(hinted["task_link"]["state"], "unknown");
    assert_eq!(hinted["task_link_verified"], false);
    pr_with_title("PROJ-123: change");
    let (_, other) = cli(&fx, &jira_args(&fx));
    assert_eq!(other["task_link_hint"], "none");

    // Nothing local changed.
    set_pr(&fx, "feature/clean", &fx.clean, &fx.epic);
    set_jira(&fx, good_issue(), good_panel());
    assert_eq!(snapshot(&fx.work), before);
}

fn mcp_call(fx: &Fx, a: Value) -> Value {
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
}

#[test]
fn task_link_over_mcp_matches_cli_and_second_pass_changes_void_it() {
    let fx = fixture();
    set_jira(&fx, good_issue(), good_panel());
    let a = jira_args(&fx);
    let (_, from_cli) = cli(&fx, &a);
    let _ = std::fs::remove_file(fx.root.join("jseen"));
    let from_mcp = tool_ok(mcp_call(&fx, a.clone()));
    assert_eq!(from_mcp["task_link"]["state"], "verified");
    assert_eq!(from_mcp["task_link_verified"], true);
    assert_eq!(strip(from_cli), strip(from_mcp));

    // The sub-task changes between the passes: first read verified, re-read disagrees.
    for second in ["moved", "gone"] {
        let _ = std::fs::remove_file(fx.root.join("jseen"));
        if second == "moved" {
            let mut moved = good_issue();
            moved["fields"]["parent"]["key"] = json!("PROJ-99");
            std::fs::write(fx.root.join("issue2.json"), moved.to_string()).unwrap();
        } else {
            let _ = std::fs::remove_file(fx.root.join("issue2.json"));
            std::fs::write(fx.root.join("issue.gone"), "1").unwrap();
        }
        for r in [cli(&fx, &a).1, {
            let _ = std::fs::remove_file(fx.root.join("jseen"));
            tool_ok(mcp_call(&fx, a.clone()))
        }] {
            assert_eq!(r["recheck"]["state"], "changed", "{second}");
            assert_eq!(r["task_link_verified"], false, "{second}");
            assert_eq!(r["evidence_complete"], false, "{second}");
            assert_eq!(r["integration_proposal"]["state"], "blocked");
            assert_eq!(r["merge_permitted"], false);
            let _ = std::fs::remove_file(fx.root.join("jseen"));
        }
    }
}

#[test]
fn advisory_never_skips_feature_pr_and_preserves_isolation() {
    let fx = fixture();
    set_jira(&fx, good_issue(), good_panel());
    let a = jira_args(&fx);
    let before = snapshot(&fx.work);
    let (_, r) = cli(&fx, &a);
    let w = &r["workflow_advisory"];
    assert_eq!(w["next_check"], "review_isolated_epic_integration");
    assert_eq!(w["current_ancestry"], "diverged");
    assert_eq!(w["feature_pr"], "observed");
    assert_eq!(w["epic_task_association"], "observed");
    assert_eq!(w["isolated_epic_integration_review"], "needs_review");
    assert_eq!(w["deploy_and_test"], "not_observed");
    assert_eq!(w["release_pr"], "not_observed");
    for field in [
        "live_baseline_verified",
        "human_assignment_verified",
        "deployment_mapping_verified",
        "technical_pr_checks_verified",
        "execution_authorized",
    ] {
        assert_eq!(w[field], false, "{field}");
    }
    assert_eq!(r["integration_proposal"]["state"], "blocked");
    assert_eq!(r["proposed_steps"], json!([]));
    assert_eq!(r["merge_permitted"], false);
    assert_eq!(snapshot(&fx.work), before);

    let open: Value =
        serde_json::from_slice(&std::fs::read(fx.root.join("pr.json")).unwrap()).unwrap();
    for (draft, want) in [
        (Some(json!(true)), "draft"),
        (None, "unknown"),
        (Some(json!("false")), "unknown"),
    ] {
        let mut pr = open.clone();
        if let Some(value) = draft {
            pr["pull_request"]["draft"] = value;
        } else {
            pr["pull_request"].as_object_mut().unwrap().remove("draft");
        }
        write(&fx.root, "pr.json", &pr.to_string());
        let (_, r) = cli(&fx, &a);
        assert_eq!(r["workflow_advisory"]["pr_readiness"], want);
        assert_eq!(r["workflow_advisory"]["next_check"], "verify_pr_readiness");
    }
    std::fs::remove_file(fx.root.join("pr.json")).unwrap();
    assert_eq!(
        cli(&fx, &a).1["workflow_advisory"]["next_check"],
        "verify_open_feature_pr"
    );
    write(&fx.root, "pr.json", &open.to_string());
    std::fs::remove_file(fx.root.join("prs.json")).unwrap();
    assert_eq!(
        cli(&fx, &a).1["workflow_advisory"]["next_check"],
        "verify_jira_task_link"
    );
    set_jira(&fx, good_issue(), good_panel());

    // A change in a verified fact (still open -> still open) invalidates the
    // two-pass advice; reducing both passes to a verified boolean was insufficient.
    let _ = std::fs::remove_file(fx.root.join("jseen"));
    let mut issue2 = good_issue();
    issue2["fields"]["status"]["statusCategory"]["key"] = json!("new");
    write(&fx.root, "issue2.json", &issue2.to_string());
    let r = cli(&fx, &a).1;
    assert_eq!(r["recheck"]["state"], "changed");
    assert_eq!(
        r["workflow_advisory"]["next_check"],
        "refresh_changed_evidence"
    );
    assert_eq!(r["workflow_advisory"]["current_ancestry"], "unknown");
    assert!(!r["task_link_verified"].as_bool().unwrap());
    std::fs::remove_file(fx.root.join("issue2.json")).unwrap();
    let _ = std::fs::remove_file(fx.root.join("seen"));
    let mut pr2 = open.clone();
    pr2["pull_request"]["draft"] = json!(true);
    write(&fx.root, "pr2.json", &pr2.to_string());
    assert_eq!(
        cli(&fx, &a).1["workflow_advisory"]["next_check"],
        "refresh_changed_evidence"
    );
    std::fs::remove_file(fx.root.join("pr2.json")).unwrap();
    assert_eq!(snapshot(&fx.work), before);

    // Exact conflict: the only advice is to *review on the epic side*, not
    // alter the feature's baseline, create another branch or trigger deploy.
    git(&fx.work, &["push", "-q", "origin", "feature/conflict"]);
    set_pr(&fx, "feature/conflict", &fx.conflict, &fx.epic);
    let mut panel = good_panel();
    panel[0]["from"] = json!("feature/conflict");
    set_jira(&fx, good_issue(), panel);
    let mut a = args(&fx, "feature/conflict", &fx.conflict);
    a["jira_subtask"] = json!("PROJ-12");
    a["jira_story"] = json!("PROJ-10");
    assert_eq!(
        cli(&fx, &a).1["workflow_advisory"]["next_check"],
        "review_isolated_epic_conflict"
    );

    // Even if the PR remains OPEN, feature already present on the epic calls
    // for a reconciliation review, never another merge or deployment.
    git(&fx.work, &["checkout", "-q", "epic/example"]);
    git(
        &fx.work,
        &[
            "merge",
            "--no-ff",
            "-m",
            "synthetic integrate",
            "feature/clean",
        ],
    );
    let epic = git(&fx.work, &["rev-parse", "HEAD"]);
    git(&fx.work, &["push", "-q", "origin", "epic/example"]);
    set_pr(&fx, "feature/clean", &fx.clean, &epic);
    set_jira(&fx, good_issue(), good_panel());
    let r = cli(&fx, &jira_args(&fx)).1;
    assert_eq!(
        r["workflow_advisory"]["current_ancestry"],
        "already_in_epic"
    );
    assert_eq!(
        r["workflow_advisory"]["next_check"],
        "review_already_integrated"
    );
    assert_eq!(r["workflow_advisory"]["deploy_and_test"], "not_observed");

    // Feature descended from current epic tip: not proof of wrongdoing, but
    // ancestry is unsafe to interpret as an independent live-based history.
    git(&fx.work, &["checkout", "-q", "-b", "feature/contaminated"]);
    write(&fx.work, "extra.txt", "feature");
    git(&fx.work, &["add", "."]);
    git(&fx.work, &["commit", "-qm", "feature from epic"]);
    let sha = git(&fx.work, &["rev-parse", "HEAD"]);
    git(&fx.work, &["push", "-q", "origin", "feature/contaminated"]);
    set_pr(&fx, "feature/contaminated", &sha, &epic);
    let mut panel = good_panel();
    panel[0]["from"] = json!("feature/contaminated");
    set_jira(&fx, good_issue(), panel);
    let mut a = args(&fx, "feature/contaminated", &sha);
    a["jira_subtask"] = json!("PROJ-12");
    a["jira_story"] = json!("PROJ-10");
    let before = snapshot(&fx.work);
    let r = cli(&fx, &a).1;
    assert_eq!(
        r["workflow_advisory"]["current_ancestry"],
        "feature_contains_epic_tip"
    );
    assert_eq!(
        r["workflow_advisory"]["next_check"],
        "review_feature_history"
    );
    assert_eq!(r["workflow_advisory"]["execution_authorized"], false);
    assert_eq!(snapshot(&fx.work), before);
}

#[test]
fn ambiguous_allow_and_multiple_origin_urls_are_refused() {
    let fx = fixture();
    let cfg = std::fs::read_to_string(fx.root.join("ted.toml")).unwrap();
    let allow = cfg.split_once("[[epic_integration.allow]]").unwrap().1;
    write(
        &fx.root,
        "ted.toml",
        &format!("{cfg}\n[[epic_integration.allow]]{allow}"),
    );
    let a = jira_args(&fx);
    assert!(
        !cli(&fx, &a).0,
        "duplicate allow records cannot be selected by order"
    );
    write(&fx.root, "ted.toml", &cfg);
    assert!(!cli(&fx, &args(&fx, "main", &fx.base)).0);
    assert!(!cli(&fx, &args(&fx, "release/foo", &fx.base)).0);
    // Another epic in the same repo is not an independent feature source.
    write(
        &fx.root,
        "ted.toml",
        &format!(
            "{cfg}\n[[epic_integration.allow]]{}",
            allow.replace("refs/heads/epic/example", "refs/heads/epic/other")
        ),
    );
    assert!(!cli(&fx, &args(&fx, "epic/other", &fx.epic)).0);
    write(&fx.root, "ted.toml", &cfg);
    let origin = fx.root.join("DEMO").join("svc.git");
    git(
        &fx.work,
        &[
            "config",
            "--local",
            "--add",
            "remote.origin.url",
            origin.to_str().unwrap(),
        ],
    );
    assert!(
        !cli(&fx, &a).0,
        "ambiguous origin must fail even if both values are identical"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scoped_http_advisory_matches_cli_and_mcp_and_requires_token() {
    use chrono::Datelike;
    use std::time::Duration;
    use ted::{
        config::TedConfig,
        daemon::{self, Options},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let fx = fixture();
    set_jira(&fx, good_issue(), good_panel());
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let other_day = (chrono::Local::now().weekday().num_days_from_monday() + 3) % 7 + 1;
    let cfg = format!("{}\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nworkdays=[{other_day}]\nauto_send=false\nnotify=false\n[update]\nenabled=false\n[deploy]\nenabled=false\n[pr_gate]\nenabled=false\n[jenkins]\nenabled=false\n", std::fs::read_to_string(fx.root.join("ted.toml")).unwrap()).replace("directory='workflows'","directory='workflows'\nrunner=false");
    write(&fx.root, "ted.toml", &cfg);
    let cfg_path = fx.root.join("ted.toml");
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&cfg).unwrap(),
            config_path: cfg_path,
            radar_cwd: fx.root.clone(),
            state_dir: fx.root.join("state"),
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
    let token = url.split_once("#token=").unwrap().1.to_owned();
    async fn request(port: u16, token: &str, body: Value) -> (u16, Value) {
        let body = body.to_string();
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream.write_all(format!("POST /api/epic-integration/check HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        tokio::time::timeout(Duration::from_secs(60), stream.read_to_end(&mut bytes))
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
    let a = jira_args(&fx);
    let before = snapshot(&fx.work);
    let (status, via_http) = request(port, &token, a.clone()).await;
    assert_eq!(status, 200, "{via_http}");
    assert_eq!(strip(via_http.clone()), strip(cli(&fx, &a).1));
    assert_eq!(strip(via_http), strip(tool_ok(mcp_call(&fx, a.clone()))));
    let (status, _) = request(port, "invalid", a.clone()).await;
    assert!(status >= 400);
    let outside = tempfile::tempdir().unwrap();
    let mut bad = a.clone();
    bad["repo"] = json!(outside.path());
    assert!(request(port, &token, bad.clone()).await.0 >= 400);
    assert_eq!(mcp_call(&fx, bad)["isError"], true);
    let mut bad = a;
    bad["merge"] = json!(true);
    assert!(request(port, &token, bad.clone()).await.0 >= 400);
    assert_eq!(mcp_call(&fx, bad)["isError"], true);
    assert_eq!(snapshot(&fx.work), before);
    let _ = stop_tx.send(());
    server.await.unwrap().unwrap();
}

#[path = "epic_integration/rehearsal.rs"]
mod remote_merge_rehearsal;
