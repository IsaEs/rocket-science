//! Test-only PR-first rehearsal. The only Git writes below target a freshly
//! created temporary lab; there is no caller path, real PR/deploy API, or
//! production command. Ordinary fast-forward push is not an atomic proof of
//! the reviewed target in a concurrently changing remote (see report).
use super::{Fx, args, cli, good_issue, good_panel, mcp_call, set_jira, set_pr, strip, tool_ok};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const EPIC: &str = "refs/heads/epic/example";
const RELEASE: &str = "refs/heads/release/synthetic";
const ENV: &str = "test";

struct Lab {
    fx: Fx,
    remote: PathBuf,
    integrator: PathBuf,
    worktree: PathBuf,
}

// No user Git configuration, hooks, credential helper, SSH or network
// protocols. Only the known fixture executable `git` and local-file transport.
fn git_out(root: &Path, dir: &Path, args: &[&str]) -> Output {
    assert!(dir.starts_with(root));
    let mut cmd = Command::new("git");
    for (name, _) in std::env::vars_os() {
        let name_upper = name.to_string_lossy().to_ascii_uppercase();
        if name_upper.starts_with("GIT_")
            || name_upper.starts_with("SSH_")
            || name_upper == "SSH_ASKPASS"
        {
            cmd.env_remove(name);
        }
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .args([
            "--no-pager",
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.file.allow=always",
            "-c",
            "credential.helper=",
            "-c",
            "core.autocrlf=false",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
        ])
        .arg("-c")
        .arg(format!(
            "core.hooksPath={}",
            root.join("no-hooks").display()
        ))
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_SYSTEM", null)
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_TEMPLATE_DIR", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("XDG_CONFIG_HOME", root)
        .env("GIT_AUTHOR_NAME", "Synthetic Lab")
        .env("GIT_AUTHOR_EMAIL", "lab@example.invalid")
        .env("GIT_COMMITTER_NAME", "Synthetic Lab")
        .env("GIT_COMMITTER_EMAIL", "lab@example.invalid")
        .output()
        .unwrap()
}
fn git(root: &Path, dir: &Path, args: &[&str]) -> String {
    let o = git_out(root, dir, args);
    assert!(
        o.status.success(),
        "synthetic git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().to_owned()
}
fn write(dir: &Path, file: &str, value: &str) {
    std::fs::write(dir.join(file), value).unwrap()
}
fn sha(root: &Path, dir: &Path, reference: &str) -> String {
    git(root, dir, &["rev-parse", "--verify", reference])
}
fn ancestor(root: &Path, dir: &Path, a: &str, b: &str) -> bool {
    let o = git_out(root, dir, &["merge-base", "--is-ancestor", a, b]);
    assert!(matches!(o.status.code(), Some(0 | 1)));
    o.status.success()
}
fn fixture() -> Lab {
    let tmp = tempfile::tempdir().unwrap();
    // Keep Windows Git transport paths non-verbatim; root is our new TempDir.
    let root = tmp.path().to_path_buf();
    let remote = root.join("DEMO/svc.git");
    let work = root.join("feature");
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(root.join("no-hooks")).unwrap();
    git(&root, &remote, &["init", "-q", "--bare", "-b", "main"]);
    git(&root, &work, &["init", "-q", "-b", "main"]);
    git(
        &root,
        &work,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    write(&work, "pom.xml", "<version>live</version>\n");
    write(&work, "app.txt", "live\n");
    git(&root, &work, &["add", "."]);
    git(&root, &work, &["commit", "-qm", "synthetic live"]);
    let base = sha(&root, &work, "HEAD");
    git(&root, &work, &["branch", "release/synthetic", &base]);
    git(
        &root,
        &work,
        &["push", "-q", "origin", "main", "release/synthetic"],
    );
    git(&root, &work, &["switch", "-q", "-c", "epic/example", &base]);
    write(&work, "pom.xml", "<version>epic</version>\n");
    git(&root, &work, &["commit", "-qam", "epic work"]);
    let epic = sha(&root, &work, "HEAD");
    git(&root, &work, &["push", "-q", "origin", "epic/example"]);
    git(
        &root,
        &work,
        &["switch", "-q", "-c", "feature/clean", &base],
    );
    write(&work, "app.txt", "feature-clean\n");
    git(&root, &work, &["commit", "-qam", "feature clean"]);
    let clean = sha(&root, &work, "HEAD");
    git(&root, &work, &["push", "-q", "origin", "feature/clean"]);
    git(
        &root,
        &work,
        &["switch", "-q", "-c", "feature/conflict", &base],
    );
    write(&work, "pom.xml", "<version>feature</version>\n");
    git(&root, &work, &["commit", "-qam", "feature conflict"]);
    let conflict = sha(&root, &work, "HEAD");
    git(&root, &work, &["push", "-q", "origin", "feature/conflict"]);
    // The same typed production advisory is exercised against only this fake
    // executable and local origin, with no live Jira/Bitbucket call.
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
    write(&root, "ted.toml", &cfg);
    let integrator = root.join("integrator");
    let worktree = root.join("epic-side");
    git(
        &root,
        &root,
        &[
            "clone",
            "-q",
            "--no-local",
            remote.to_str().unwrap(),
            integrator.to_str().unwrap(),
        ],
    );
    Lab {
        fx: Fx {
            _tmp: tmp,
            root,
            work,
            base,
            epic,
            clean,
            conflict,
        },
        remote,
        integrator,
        worktree,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Denied {
    MissingOrUnreviewedPr,
    StalePrOrRefs,
    ContaminatedFeature,
    MergeConflict,
    UnreviewedResult,
    MissingOrStaleDeployTest,
    StaleRelease,
}
#[derive(Clone, Debug)]
struct ReviewedPr {
    id: u64,
    feature_ref: String,
    source: String,
    target: String,
    live: String,
}
#[derive(Clone, Debug)]
struct Candidate {
    pr: ReviewedPr,
    merge_sha: String,
}
#[derive(Clone, Debug)]
struct DeploymentReceipt {
    id: u64,
    environment: String,
    epic_sha: String,
    successful: bool,
}
#[derive(Clone, Debug)]
struct TestReceipt {
    deployment_id: u64,
    environment: String,
    epic_sha: String,
    successful: bool,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
struct SyntheticReleasePr {
    source_ref: String,
    source_sha: String,
    target_ref: String,
    target_sha: String,
    deploy_test_epic_sha: String,
    synthetic_only: bool,
    execution_authorized: bool,
}

impl Lab {
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        git(&self.fx.root, dir, args)
    }
    fn sha(&self, dir: &Path, reference: &str) -> String {
        sha(&self.fx.root, dir, reference)
    }
    fn remote_sha(&self, reference: &str) -> String {
        self.sha(&self.remote, reference)
    }
    fn remote_matches(&self, reference: &str, expected: &str) -> bool {
        let out = git_out(
            &self.fx.root,
            &self.remote,
            &["rev-parse", "--verify", reference],
        );
        out.status.success() && String::from_utf8(out.stdout).is_ok_and(|s| s.trim() == expected)
    }
    fn refs(&self) -> String {
        self.git(
            &self.remote,
            &["for-each-ref", "--format=%(refname) %(objectname)"],
        )
    }
    fn feature_snapshot(&self) -> (String, String, String, String) {
        (
            self.git(
                &self.fx.work,
                &["for-each-ref", "--format=%(refname) %(objectname)"],
            ),
            self.git(&self.fx.work, &["status", "--porcelain=v2", "--branch"]),
            self.git(&self.fx.work, &["worktree", "list", "--porcelain"]),
            self.git(&self.fx.work, &["count-objects", "-v"]),
        )
    }
    fn open_pr(&self, branch: &str, source: &str, target: &str) {
        set_pr(&self.fx, branch, source, target);
        let mut panel = good_panel();
        panel[0]["from"] = json!(branch);
        set_jira(&self.fx, good_issue(), panel);
    }
    fn advisory(&self, branch: &str, source: &str) -> Value {
        let mut a = args(&self.fx, branch, source);
        a["jira_subtask"] = json!("PROJ-12");
        a["jira_story"] = json!("PROJ-10");
        a["expected_epic_sha"] = json!(self.fx.epic);
        let (ok, report) = cli(&self.fx, &a);
        assert!(ok, "advisory command failed");
        let mcp = tool_ok(mcp_call(&self.fx, a));
        assert_eq!(strip(report.clone()), strip(mcp));
        assert_eq!(report["merge_permitted"], false);
        assert_eq!(report["integration_eligible"], false);
        assert_eq!(report["writes"], "none");
        assert_eq!(report["workflow_advisory"]["execution_authorized"], false);
        assert_eq!(
            report["workflow_advisory"]["deploy_and_test"],
            "not_observed"
        );
        assert_eq!(report["workflow_advisory"]["release_pr"], "not_observed");
        report
    }
    fn pr_exact(&self, p: &ReviewedPr) -> bool {
        let raw = std::fs::read(self.fx.root.join("pr.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let Some(pr) = raw.as_ref().map(|v| &v["pull_request"]) else {
            return false;
        };
        let repo = json!({"slug":"svc","project":{"key":"DEMO"}});
        p.id == 7
            && pr["id"] == p.id
            && pr["state"] == "OPEN"
            && pr["draft"] == false
            && pr["fromRef"]["id"] == p.feature_ref
            && pr["fromRef"]["latestCommit"] == p.source
            && pr["fromRef"]["repository"] == repo
            && pr["toRef"]["id"] == EPIC
            && pr["toRef"]["latestCommit"] == p.target
            && pr["toRef"]["repository"] == repo
    }
    fn exact_fresh(&self, p: &ReviewedPr) -> Result<(), Denied> {
        if !self.pr_exact(p) {
            return Err(Denied::MissingOrUnreviewedPr);
        }
        if !self.remote_matches(&p.feature_ref, &p.source)
            || !self.remote_matches(EPIC, &p.target)
            || !self.remote_matches("refs/heads/main", &p.live)
        {
            return Err(Denied::StalePrOrRefs);
        }
        let dir = &self.integrator;
        let root = &self.fx.root;
        // Current-tip divergence alone misses an earlier epic-only crossover.
        // Require exactly one shared merge base, and it must be reviewed live.
        let bases = git_out(root, dir, &["merge-base", "--all", &p.source, &p.target]);
        if !bases.status.success()
            || !String::from_utf8(bases.stdout).is_ok_and(|v| v.trim() == p.live)
        {
            return Err(Denied::ContaminatedFeature);
        }
        if p.feature_ref == EPIC
            || !p.feature_ref.starts_with("refs/heads/feature/")
            || !ancestor(root, dir, &p.live, &p.source)
            || !ancestor(root, dir, &p.live, &p.target)
            || ancestor(root, dir, &p.target, &p.source)
            || ancestor(root, dir, &p.source, &p.target)
        {
            return Err(Denied::ContaminatedFeature);
        }
        Ok(())
    }
    fn advisory_matches(p: &ReviewedPr, advisory: &Value) -> bool {
        // Synthetic reviewed marker + observation only, never production authority.
        !(advisory["task_link_verified"] != true
            || advisory["observation_complete"] != true
            || advisory["workflow_advisory"]["pr_readiness"] != "open_non_draft"
            || advisory["remote_feature_sha"] != p.source
            || advisory["epic_sha"] != p.target
            || advisory["request"]["feature_ref"] != p.feature_ref
            || advisory["request"]["pr"] != p.id
            || advisory["request"]["epic_ref"] != EPIC
            || advisory["request"]["environment"] != ENV
            || advisory["request"]["project"] != "DEMO"
            || advisory["request"]["repo_slug"] != "svc"
            || advisory["workflow_advisory"]["current_ancestry"] != "diverged"
            || !matches!(
                advisory["workflow_advisory"]["next_check"].as_str(),
                Some("review_isolated_epic_conflict" | "review_isolated_epic_integration")
            ))
    }
    fn prepare(
        &self,
        p: &ReviewedPr,
        advisory: &Value,
        resolve_conflict: bool,
    ) -> Result<Candidate, Denied> {
        if !Self::advisory_matches(p, advisory) {
            return Err(Denied::MissingOrUnreviewedPr);
        }
        self.exact_fresh(p)?;
        self.git(
            &self.integrator,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "rehearsal/isolated-epic",
                self.worktree.to_str().unwrap(),
                &p.target,
            ],
        );
        let merge = git_out(
            &self.fx.root,
            &self.worktree,
            &["merge", "--no-ff", "--no-edit", &p.source],
        );
        if !merge.status.success() {
            if self.git(&self.worktree, &["diff", "--name-only", "--diff-filter=U"]) != "pom.xml"
                || !resolve_conflict
            {
                return Err(Denied::MergeConflict);
            }
            // Fixture-only deterministic resolution, no real conflict can be
            // silently guessed. The release source remains untouched.
            write(
                &self.worktree,
                "pom.xml",
                "<version>synthetic-reviewed-epic-resolution</version>\n",
            );
            self.git(&self.worktree, &["add", "pom.xml"]);
            self.git(
                &self.worktree,
                &["commit", "-qm", "synthetic reviewed conflict resolution"],
            );
        }
        let merge_sha = self.sha(&self.worktree, "HEAD");
        Ok(Candidate {
            pr: p.clone(),
            merge_sha,
        })
    }
    fn reviewed_push(&self, c: &Candidate, reviewed_sha: &str) -> Result<(), Denied> {
        self.exact_fresh(&c.pr)?;
        let Some(branch) = c.pr.feature_ref.strip_prefix("refs/heads/") else {
            return Err(Denied::MissingOrUnreviewedPr);
        };
        // Re-read the exact existing CLI and MCP Jira/PR/Git observations,
        // then recheck refs immediately before the ordinary local-lab push.
        let observed = self.advisory(branch, &c.pr.source);
        if !Self::advisory_matches(&c.pr, &observed) {
            return Err(Denied::MissingOrUnreviewedPr);
        }
        self.exact_fresh(&c.pr)?;
        let push_url = self.git(&self.worktree, &["remote", "get-url", "--push", "origin"]);
        let push_path = Path::new(&push_url);
        let expected = std::fs::canonicalize(&self.remote).unwrap();
        if !push_path.is_absolute()
            || !std::fs::canonicalize(push_path).is_ok_and(|p| p == expected)
            || c.merge_sha != reviewed_sha
            || self.sha(&self.worktree, "HEAD") != c.merge_sha
            || !self
                .git(&self.worktree, &["status", "--porcelain"])
                .is_empty()
            || self.git(&self.worktree, &["show", "-s", "--format=%P", &c.merge_sha])
                != format!("{} {}", c.pr.target, c.pr.source)
        {
            return Err(Denied::UnreviewedResult);
        }
        // The known local fixture has no concurrent remote writer. Ordinary
        // non-force push only; real remote CAS/actor/assignment are NOT proved.
        let dest = format!("{}:{EPIC}", c.merge_sha);
        self.git(&self.worktree, &["push", "-q", "origin", &dest]);
        assert_eq!(self.remote_sha(EPIC), c.merge_sha);
        assert_eq!(self.remote_sha(&c.pr.feature_ref), c.pr.source);
        Ok(())
    }
    fn release_marker(
        &self,
        c: &Candidate,
        deploy: Option<&DeploymentReceipt>,
        test: Option<&TestReceipt>,
        reviewed_release_sha: &str,
    ) -> Result<SyntheticReleasePr, Denied> {
        let (Some(deploy), Some(test)) = (deploy, test) else {
            return Err(Denied::MissingOrStaleDeployTest);
        };
        if !self.remote_matches(EPIC, &c.merge_sha)
            || !self.remote_matches(&c.pr.feature_ref, &c.pr.source)
            || deploy.id == 0
            || test.deployment_id != deploy.id
            || !deploy.successful
            || !test.successful
            || deploy.environment != ENV
            || test.environment != ENV
            || deploy.epic_sha != c.merge_sha
            || test.epic_sha != c.merge_sha
        {
            return Err(Denied::MissingOrStaleDeployTest);
        }
        if !self.remote_matches(RELEASE, reviewed_release_sha)
            || !git_out(
                &self.fx.root,
                &self.integrator,
                &[
                    "merge-base",
                    "--is-ancestor",
                    &c.pr.live,
                    reviewed_release_sha,
                ],
            )
            .status
            .success()
        {
            return Err(Denied::StaleRelease);
        }
        // This is a typed marker, not a real PR call. Source is the original
        // independent feature, never the shared epic with other changes.
        Ok(SyntheticReleasePr {
            source_ref: c.pr.feature_ref.clone(),
            source_sha: c.pr.source.clone(),
            target_ref: RELEASE.into(),
            target_sha: reviewed_release_sha.into(),
            deploy_test_epic_sha: c.merge_sha.clone(),
            synthetic_only: true,
            execution_authorized: false,
        })
    }
}

fn reviewed(lab: &Lab, conflict: bool) -> ReviewedPr {
    ReviewedPr {
        id: 7,
        feature_ref: format!(
            "refs/heads/feature/{}",
            if conflict { "conflict" } else { "clean" }
        ),
        source: if conflict {
            lab.fx.conflict.clone()
        } else {
            lab.fx.clean.clone()
        },
        target: lab.fx.epic.clone(),
        live: lab.fx.base.clone(),
    }
}

#[test]
fn real_local_remote_merge_rehearsal_preserves_feature_and_gates_release() {
    for conflict in [false, true] {
        let lab = fixture();
        let p = reviewed(&lab, conflict);
        let branch = p.feature_ref.strip_prefix("refs/heads/").unwrap();
        let refs = lab.refs();
        let feature_before = lab.feature_snapshot();
        // Missing PR is denied before worktree or remote writes.
        let missing = lab.advisory(branch, &p.source);
        assert!(matches!(
            lab.prepare(&p, &missing, conflict),
            Err(Denied::MissingOrUnreviewedPr)
        ));
        assert!(!lab.worktree.exists());
        assert_eq!(lab.refs(), refs);
        lab.open_pr(branch, &p.source, &p.target);
        let report = lab.advisory(branch, &p.source);
        assert_eq!(
            report["workflow_advisory"]["next_check"],
            if conflict {
                "review_isolated_epic_conflict"
            } else {
                "review_isolated_epic_integration"
            }
        );
        let mut stale = p.clone();
        stale.source = lab.fx.base.clone();
        assert!(matches!(
            lab.prepare(&stale, &report, conflict),
            Err(Denied::MissingOrUnreviewedPr)
        ));
        assert!(!lab.worktree.exists());
        let c = lab.prepare(&p, &report, conflict).unwrap();
        assert_eq!(lab.refs(), refs);
        assert_eq!(lab.feature_snapshot(), feature_before);
        assert_eq!(lab.sha(&lab.worktree, "HEAD"), c.merge_sha);
        assert!(matches!(
            lab.reviewed_push(&c, &p.source),
            Err(Denied::UnreviewedResult)
        ));
        assert_eq!(lab.refs(), refs);
        lab.reviewed_push(&c, &c.merge_sha).unwrap();
        assert_eq!(
            lab.refs(),
            refs.replace(
                &format!("{EPIC} {}", p.target),
                &format!("{EPIC} {}", c.merge_sha)
            )
        );
        assert_eq!(lab.feature_snapshot(), feature_before);
        assert_eq!(lab.remote_sha(RELEASE), p.live);
        assert_eq!(lab.remote_sha(&p.feature_ref), p.source);
        assert!(ancestor(
            &lab.fx.root,
            &lab.worktree,
            &p.target,
            &c.merge_sha
        ));
        assert!(ancestor(
            &lab.fx.root,
            &lab.worktree,
            &p.source,
            &c.merge_sha
        ));
        assert!(!ancestor(&lab.fx.root, &lab.worktree, &p.target, &p.source));
        assert_eq!(
            lab.git(&lab.worktree, &["show", "HEAD:pom.xml"]),
            if conflict {
                "<version>synthetic-reviewed-epic-resolution</version>"
            } else {
                "<version>epic</version>"
            }
        );
        let deployment = DeploymentReceipt {
            id: 1,
            environment: ENV.into(),
            epic_sha: c.merge_sha.clone(),
            successful: true,
        };
        let test = TestReceipt {
            deployment_id: deployment.id,
            environment: ENV.into(),
            epic_sha: c.merge_sha.clone(),
            successful: true,
        };
        let failed_deploy = DeploymentReceipt {
            successful: false,
            ..deployment.clone()
        };
        let wrong_environment = DeploymentReceipt {
            environment: "dev".into(),
            ..deployment.clone()
        };
        let wrong_test_sha = TestReceipt {
            epic_sha: p.target.clone(),
            ..test.clone()
        };
        let wrong_deployment = TestReceipt {
            deployment_id: 2,
            ..test.clone()
        };
        let failed_test = TestReceipt {
            successful: false,
            ..test.clone()
        };
        for (dep, test_receipt) in [
            (None, None),
            (Some(&deployment), None),
            (None, Some(&test)),
            (Some(&failed_deploy), Some(&test)),
            (Some(&deployment), Some(&wrong_test_sha)),
            (Some(&wrong_environment), Some(&test)),
            (Some(&deployment), Some(&wrong_deployment)),
            (Some(&deployment), Some(&failed_test)),
        ] {
            assert_eq!(
                lab.release_marker(&c, dep, test_receipt, &p.live),
                Err(Denied::MissingOrStaleDeployTest)
            );
        }
        assert_eq!(
            lab.release_marker(&c, Some(&deployment), Some(&test), &p.source),
            Err(Denied::StaleRelease)
        );
        let marker = lab
            .release_marker(&c, Some(&deployment), Some(&test), &p.live)
            .unwrap();
        assert_eq!(marker.source_sha, p.source);
        assert_eq!(marker.target_ref, RELEASE);
        assert!(marker.synthetic_only);
        assert!(!marker.execution_authorized);
        assert_eq!(lab.remote_sha(RELEASE), p.live);
    }
}

#[test]
fn stale_target_and_unresolved_conflict_never_push() {
    let lab = fixture();
    let p = reviewed(&lab, true);
    lab.open_pr("feature/conflict", &p.source, &p.target);
    let report = lab.advisory("feature/conflict", &p.source);
    let refs = lab.refs();
    let feature_before = lab.feature_snapshot();
    assert!(matches!(
        lab.prepare(&p, &report, false),
        Err(Denied::MergeConflict)
    ));
    assert_eq!(lab.refs(), refs);
    assert_eq!(lab.feature_snapshot(), feature_before);
    // Explicit abort only the temporary conflict worktree, no hidden cleanup of
    // business data. Then prepare reviewed synthetic resolution in that lab.
    lab.git(&lab.worktree, &["merge", "--abort"]);
    lab.git(
        &lab.integrator,
        &["worktree", "remove", lab.worktree.to_str().unwrap()],
    );
    lab.git(
        &lab.integrator,
        &["branch", "-D", "rehearsal/isolated-epic"],
    );
    let c = lab.prepare(&p, &report, true).unwrap();
    let pr_path = lab.fx.root.join("pr.json");
    let original = std::fs::read(&pr_path).unwrap();
    let mut changed: Value = serde_json::from_slice(&original).unwrap();
    changed["pull_request"]["draft"] = json!(true);
    std::fs::write(&pr_path, changed.to_string()).unwrap();
    assert_eq!(
        lab.reviewed_push(&c, &c.merge_sha),
        Err(Denied::MissingOrUnreviewedPr)
    );
    assert_eq!(lab.refs(), refs);
    std::fs::write(&pr_path, original).unwrap();
    let mut changed_panel = good_panel();
    changed_panel[0]["to"] = json!("epic/wrong");
    set_jira(&lab.fx, good_issue(), changed_panel);
    assert_eq!(
        lab.reviewed_push(&c, &c.merge_sha),
        Err(Denied::MissingOrUnreviewedPr)
    );
    assert_eq!(lab.refs(), refs);
    lab.open_pr("feature/conflict", &p.source, &p.target);
    // Simulate another actor advancing only the synthetic remote target via a
    // different disposable checkout. Freshness must block before push.
    lab.git(
        &lab.integrator,
        &["switch", "-q", "-c", "other-epic", &p.target],
    );
    write(&lab.integrator, "other.txt", "other synthetic change\n");
    lab.git(&lab.integrator, &["add", "other.txt"]);
    lab.git(&lab.integrator, &["commit", "-qm", "other epic writer"]);
    lab.git(
        &lab.integrator,
        &["push", "-q", "origin", "HEAD:refs/heads/epic/example"],
    );
    let advanced = lab.refs();
    assert_ne!(advanced, refs);
    assert_eq!(
        lab.reviewed_push(&c, &c.merge_sha),
        Err(Denied::StalePrOrRefs)
    );
    assert_eq!(lab.refs(), advanced);
    assert_eq!(lab.feature_snapshot(), feature_before);
}

#[test]
fn earlier_epic_commit_crossover_is_denied_even_when_current_tips_diverge() {
    let mut lab = fixture();
    let old_epic = lab.fx.epic.clone();
    // E1 came from the live base. Advance epic E1→E2, but construct an
    // independent-looking feature tip from E1, not from the reviewed live.
    // Only lab setup simulates this other actor; the rehearsal must refuse.
    lab.git(&lab.fx.work, &["switch", "-q", "epic/example"]);
    write(&lab.fx.work, "epic-extra.txt", "E2 only\n");
    lab.git(&lab.fx.work, &["add", "epic-extra.txt"]);
    lab.git(&lab.fx.work, &["commit", "-qm", "E2 advances epic"]);
    let e2 = lab.sha(&lab.fx.work, "HEAD");
    lab.git(&lab.fx.work, &["push", "-q", "origin", "epic/example"]);
    lab.git(
        &lab.fx.work,
        &["switch", "-q", "-c", "feature/crossover", &old_epic],
    );
    write(&lab.fx.work, "feature-extra.txt", "feature after E1\n");
    lab.git(&lab.fx.work, &["add", "feature-extra.txt"]);
    lab.git(
        &lab.fx.work,
        &["commit", "-qm", "feature accidentally based on E1"],
    );
    let crossover = lab.sha(&lab.fx.work, "HEAD");
    lab.git(&lab.fx.work, &["push", "-q", "origin", "feature/crossover"]);
    lab.git(&lab.integrator, &["fetch", "-q", "origin"]);
    lab.fx.epic = e2.clone();
    let p = ReviewedPr {
        id: 7,
        feature_ref: "refs/heads/feature/crossover".into(),
        source: crossover,
        target: e2,
        live: lab.fx.base.clone(),
    };
    assert!(ancestor(&lab.fx.root, &lab.integrator, &p.live, &p.source));
    assert!(ancestor(&lab.fx.root, &lab.integrator, &p.live, &p.target));
    assert!(!ancestor(
        &lab.fx.root,
        &lab.integrator,
        &p.target,
        &p.source
    ));
    assert!(!ancestor(
        &lab.fx.root,
        &lab.integrator,
        &p.source,
        &p.target
    ));
    assert_eq!(
        lab.git(
            &lab.integrator,
            &["merge-base", "--all", &p.source, &p.target]
        ),
        old_epic
    );
    assert_ne!(old_epic, p.live);
    lab.open_pr("feature/crossover", &p.source, &p.target);
    let report = lab.advisory("feature/crossover", &p.source);
    assert_eq!(report["workflow_advisory"]["current_ancestry"], "diverged");
    let refs = lab.refs();
    let feature = lab.feature_snapshot();
    assert!(
        matches!(
            lab.prepare(&p, &report, false),
            Err(Denied::ContaminatedFeature)
        ),
        "earlier shared epic ancestry must be denied despite divergent tips"
    );
    assert!(!lab.worktree.exists());
    assert_eq!(lab.refs(), refs);
    assert_eq!(lab.feature_snapshot(), feature);
}
