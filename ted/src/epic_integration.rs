//! Read-only check before a live-based feature branch meets an epic branch.
//!
//! The feature branch starts from the service's live baseline and stays
//! independent of the epic. This module only *observes* and reports separate
//! states, each with its own evidence:
//!
//! - `source_push`: is the exact feature commit on the remote feature ref?
//! - `epic`: the exact current target commit of the selected epic ref, read fresh.
//! - `pr_lookup` (optional): does Bitbucket know the PR, and is it this commit?
//! - `conflict`: would merging the exact feature commit onto the exact epic
//!   commit conflict? Answered by `git merge-tree --write-tree` with its object
//!   writes redirected to a throw-away directory: no branch, worktree, index or
//!   repository object is touched, and nothing is fetched.
//! - `integration_proposal`: text only. Creating a worktree or branch, pushing
//!   and opening PRs are separate steps that need a person's explicit approval.
//!
//! A failed lookup (404, 500, timeout, unresolved SHA, missing object) is an
//! *evidence error* (`unknown`/`unresolved`), never a conflict and never
//! permission to merge. `merge_permitted` is always false.

use crate::radar_bridge::{RadarBridge, ReadRequest, read_limited, valid_identifier};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(30);
const OUTPUT_LIMIT: usize = 1024 * 1024;

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Local repository (the feature worktree or any checkout of the repository).
    pub repo: PathBuf,
    /// Configured remote name, never a URL.
    pub remote: String,
    /// Non-production environment the epic belongs to (production is refused).
    pub environment: String,
    /// Full ref of the feature branch, `refs/heads/...`.
    pub feature_ref: String,
    /// Exact feature commit.
    pub feature_sha: String,
    /// Full ref of the selected epic branch, `refs/heads/...`.
    pub epic_ref: String,
    /// Epic commit the caller saw earlier; a different current value is `stale`.
    #[serde(default)]
    pub expected_epic_sha: Option<String>,
    /// Optional Bitbucket PR to look up.
    #[serde(default)]
    pub pr_project: Option<String>,
    #[serde(default)]
    pub pr_repo: Option<String>,
    #[serde(default)]
    pub pr: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct State {
    pub state: &'static str,
    pub detail: String,
}

fn st(state: &'static str, detail: impl Into<String>) -> State {
    State {
        state,
        detail: detail.into(),
    }
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub request: Request,
    pub source_push: State,
    pub remote_feature_sha: Option<String>,
    pub epic: State,
    pub epic_sha: Option<String>,
    pub pr_lookup: State,
    pub conflict: State,
    pub conflicted_files: Vec<String>,
    pub integration_proposal: State,
    /// Steps a person would approve one by one; nothing here has been done.
    pub proposed_steps: Vec<&'static str>,
    /// Always false: this report is evidence, never permission to merge or push.
    pub merge_permitted: bool,
    /// Always "none": nothing local or remote was written.
    pub writes: &'static str,
    pub checked_at: String,
}

fn is_production(environment: &str) -> bool {
    environment
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| matches!(w, "prod" | "production" | "prd" | "live"))
}

fn valid_head_ref(r: &str) -> bool {
    r.strip_prefix("refs/heads/").is_some_and(|name| {
        !name.is_empty()
            && !name.starts_with(['-', '/', '.'])
            && !name.ends_with(['/', '.'])
            && !name.contains("..")
            && !name.contains("//")
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "-_./".contains(c))
    })
}

struct Out {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

async fn run(repo: &Path, args: &[&str], envs: &[(&str, &Path)]) -> Result<Out> {
    let mut command = crate::background_process::async_command("git");
    command
        .arg("--no-pager")
        .args(args)
        .current_dir(repo)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in envs {
        command.env(k, v);
    }
    let mut child = command.spawn().context("Cannot start git")?;
    let stdout = child.stdout.take().context("Git stdout is unavailable")?;
    let stderr = child.stderr.take().context("Git stderr is unavailable")?;
    let done = tokio::time::timeout(TIMEOUT, async {
        tokio::try_join!(
            child.wait(),
            read_limited(stdout, OUTPUT_LIMIT),
            read_limited(stderr, 64 * 1024)
        )
    })
    .await;
    match done {
        Ok(Ok((status, out, err))) => Ok(Out {
            code: status.code(),
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).trim().to_string(),
        }),
        Ok(Err(e)) => {
            let _ = child.kill().await;
            Err(e).context("Failed to read git output")
        }
        Err(_) => {
            let _ = child.kill().await;
            bail!("Git timed out after 30 seconds")
        }
    }
}

/// Exact remote value of one ref: `Ok(Some(sha))`, `Ok(None)` when the remote
/// answered and has no such ref, `Err` when the remote could not be read.
async fn remote_ref(repo: &Path, remote: &str, full_ref: &str) -> Result<Option<String>> {
    let out = run(repo, &["ls-remote", "--refs", remote, full_ref], &[]).await?;
    ensure!(
        out.code == Some(0),
        "ls-remote failed ({}): {}",
        out.code.map_or("signal".into(), |c| c.to_string()),
        out.stderr
    );
    let mut found = None;
    for line in out.stdout.lines() {
        let Some((sha, name)) = line.split_once('\t') else {
            bail!("ls-remote returned an unreadable line");
        };
        if name == full_ref {
            ensure!(found.is_none(), "ls-remote returned the ref twice");
            crate::git_diff::validate_object_id(sha)?;
            found = Some(sha.to_ascii_lowercase());
        }
    }
    Ok(found)
}

async fn has_commit(repo: &Path, sha: &str) -> bool {
    run(repo, &["cat-file", "-e", &format!("{sha}^{{commit}}")], &[])
        .await
        .is_ok_and(|o| o.code == Some(0))
}

fn classify_pr_error(message: &str) -> State {
    let m = message.to_ascii_lowercase();
    let five = m
        .split(|c: char| !c.is_ascii_digit())
        .any(|n| n.len() == 3 && n.starts_with('5'));
    if m.contains("404") || m.contains("not found") {
        st("not_found", message)
    } else if five {
        st("remote_error", message)
    } else {
        st("unknown", message)
    }
}

async fn conflict_check(repo: &Path, feature: &str, epic: &str) -> (State, Vec<String>) {
    for (name, sha) in [("feature", feature), ("epic", epic)] {
        if !has_commit(repo, sha).await {
            return (
                st(
                    "unknown",
                    format!(
                        "the {name} commit is not in the local repository; nothing was fetched (read-only), fetch it first"
                    ),
                ),
                vec![],
            );
        }
    }
    let common = match run(repo, &["rev-parse", "--git-common-dir"], &[]).await {
        Ok(o) if o.code == Some(0) => {
            let p = PathBuf::from(o.stdout.trim());
            if p.is_absolute() { p } else { repo.join(p) }
        }
        _ => {
            return (
                st("unknown", "cannot locate the repository object store"),
                vec![],
            );
        }
    };
    let scratch = std::env::temp_dir().join(format!(
        "ted-merge-tree-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    if std::fs::create_dir_all(&scratch).is_err() {
        return (st("unknown", "cannot create a scratch directory"), vec![]);
    }
    let objects = common.join("objects");
    let out = run(
        repo,
        &[
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            epic,
            feature,
        ],
        &[
            ("GIT_OBJECT_DIRECTORY", scratch.as_path()),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects.as_path()),
        ],
    )
    .await;
    let _ = std::fs::remove_dir_all(&scratch);
    match out {
        Ok(o) if o.code == Some(0) => (
            st("clean", "feature merges onto the epic without conflicts"),
            vec![],
        ),
        Ok(o) if o.code == Some(1) => {
            let files: Vec<String> = o
                .stdout
                .lines()
                .skip(1) // first line is the (virtual) result tree
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            (
                st("conflict", format!("{} conflicted file(s)", files.len())),
                files,
            )
        }
        Ok(o) => (
            st(
                "unknown",
                format!(
                    "merge-tree could not decide (exit {}): {}",
                    o.code.map_or("signal".into(), |c| c.to_string()),
                    o.stderr
                ),
            ),
            vec![],
        ),
        Err(e) => (st("unknown", format!("{e:#}")), vec![]),
    }
}

const STEPS: [&str; 6] = [
    "Prepare an isolated local worktree at the exact epic commit (existing clean epic checkout or detached HEAD); leave the feature branch, its HEAD and working tree untouched.",
    "Merge the exact feature commit onto the epic there and resolve environment-specific POM/version/config conflicts only in that context.",
    "Review the exact diff, tests and merge parents; re-read both remote refs and stop if either moved.",
    "Only with the person's explicit approval of this exact operation and only if branch policy allows it: a normal fast-forward push to the epic ref, never force, no implicit retry.",
    "Only if branch policy requires a PR and the server cannot resolve the conflicts: propose a temporary integration branch and PR, again after explicit approval.",
    "Never rebase or merge the epic into the feature, never deploy; this report is no approval for any of it.",
];

pub async fn check(bridge: Option<&RadarBridge<'_>>, req: Request) -> Result<Report> {
    ensure!(
        !is_production(&req.environment) && !req.environment.is_empty(),
        "Production or unnamed environments are refused"
    );
    ensure!(
        valid_head_ref(&req.feature_ref) && valid_head_ref(&req.epic_ref),
        "feature_ref and epic_ref must be full refs/heads/ names"
    );
    ensure!(
        req.feature_ref != req.epic_ref,
        "feature and epic ref must differ"
    );
    crate::git_diff::validate_object_id(&req.feature_sha)?;
    if let Some(e) = &req.expected_epic_sha {
        crate::git_diff::validate_object_id(e)?;
    }
    ensure!(
        req.remote
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && !req.remote.is_empty()
            && !req.remote.starts_with(['-', '.']),
        "remote must be a configured remote name"
    );
    ensure!(req.repo.is_dir(), "repo is not a directory");
    let remotes = run(&req.repo, &["remote"], &[]).await?;
    ensure!(
        remotes.code == Some(0) && remotes.stdout.lines().any(|r| r == req.remote),
        "remote is not configured in this repository"
    );
    let feature = req.feature_sha.to_ascii_lowercase();

    // Source push: the exact feature commit on its remote ref.
    let (source_push, remote_feature_sha) = match remote_ref(
        &req.repo,
        &req.remote,
        &req.feature_ref,
    )
    .await
    {
        Ok(Some(s)) if s == feature => (
            st(
                "pushed",
                "the remote feature ref points at the exact commit",
            ),
            Some(s),
        ),
        Ok(Some(s)) => (
            st(
                "different",
                "the remote feature ref points at another commit; the pushed branch moved or differs",
            ),
            Some(s),
        ),
        Ok(None) => (st("not_pushed", "the remote has no such feature ref"), None),
        Err(e) => (st("unknown", format!("{e:#}")), None),
    };

    // Epic target, fresh.
    let (epic, epic_sha) = match remote_ref(&req.repo, &req.remote, &req.epic_ref).await {
        Ok(Some(s)) => match req
            .expected_epic_sha
            .as_deref()
            .map(str::to_ascii_lowercase)
        {
            Some(exp) if exp != s => (
                st("stale", "the epic ref moved since the commit you expected"),
                Some(s),
            ),
            _ => (st("resolved", "current remote epic commit"), Some(s)),
        },
        Ok(None) => (st("not_found", "the remote has no such epic ref"), None),
        Err(e) => (st("unresolved", format!("{e:#}")), None),
    };

    // Optional PR lookup.
    let pr_lookup = match (&req.pr_project, &req.pr_repo, req.pr) {
        (None, None, None) => st("not_requested", "no PR given"),
        (Some(p), Some(r), Some(id)) if valid_identifier(p) && valid_identifier(r) && id > 0 => {
            match bridge {
                None => st("unknown", "PR lookup needs a configured Radar"),
                Some(b) => match b
                    .read(ReadRequest::BitbucketPr {
                        project: p,
                        repo: r,
                        pr: id,
                    })
                    .await
                {
                    Ok(v) => {
                        let pr = &v["pull_request"];
                        let from = pr["fromRef"]["latestCommit"].as_str().unwrap_or_default();
                        if from.eq_ignore_ascii_case(&feature) {
                            st(
                                "found",
                                "the PR's source commit is the exact feature commit",
                            )
                        } else {
                            st(
                                "mismatch",
                                format!(
                                    "the PR's source commit is {from:?}, not the feature commit"
                                ),
                            )
                        }
                    }
                    Err(e) => classify_pr_error(&format!("{e:#}")),
                },
            }
        }
        _ => bail!("pr_project, pr_repo and pr go together and must be valid"),
    };

    // Conflict check against the exact epic commit.
    let (conflict, conflicted_files) = match &epic_sha {
        Some(e) if matches!(epic.state, "resolved") => conflict_check(&req.repo, &feature, e).await,
        _ => (
            st(
                "unknown",
                "no resolved epic commit, so no conflict statement is made",
            ),
            vec![],
        ),
    };

    let (integration_proposal, proposed_steps) = match conflict.state {
        "clean" => (
            st(
                "not_needed",
                "no conflict: use the existing remote PR/merge path, no extra branch",
            ),
            vec![],
        ),
        "conflict" => (
            st(
                "proposed",
                "conflicts exist: integrate in an isolated local worktree on the exact epic commit; needs explicit approval",
            ),
            STEPS.to_vec(),
        ),
        _ => (
            st(
                "blocked",
                "evidence is incomplete; a failed lookup is not a conflict and not permission",
            ),
            vec![],
        ),
    };

    Ok(Report {
        request: req,
        source_push,
        remote_feature_sha,
        epic,
        epic_sha,
        pr_lookup,
        conflict,
        conflicted_files,
        integration_proposal,
        proposed_steps,
        merge_permitted: false,
        writes: "none",
        checked_at: chrono::Local::now().to_rfc3339(),
    })
}

/// Shared entry of CLI and MCP.
pub async fn check_value(bridge: Option<&RadarBridge<'_>>, args: Value) -> Result<Value> {
    let req: Request = serde_json::from_value(args).context("Invalid epic integration request")?;
    Ok(json!(check(bridge, req).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs_environments_and_errors_are_classified_strictly() {
        assert!(valid_head_ref("refs/heads/epic/example"));
        for bad in [
            "epic/x",
            "refs/tags/v1",
            "refs/heads/",
            "refs/heads/../x",
            "refs/heads/-x",
            "refs/heads/a b",
        ] {
            assert!(!valid_head_ref(bad), "{bad}");
        }
        assert!(is_production("prod-eu") && is_production("live") && !is_production("preprod"));
        assert_eq!(
            classify_pr_error("Bitbucket returned 404 Not Found").state,
            "not_found"
        );
        assert_eq!(
            classify_pr_error("Bitbucket returned 500").state,
            "remote_error"
        );
        assert_eq!(classify_pr_error("timeout").state, "unknown");
    }
}
