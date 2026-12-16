use crate::git_diff;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    version: u32,
    services: Vec<Service>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Service {
    id: String,
    repo: PathBuf,
    source_ref: String,
    target_ref: String,
    expected_source_commit: Option<String>,
    release: Option<String>,
    version: Option<String>,
    issue: Option<String>,
    pr: Option<String>,
    test_evidence: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Ok,
    Missing,
    Error,
}

#[derive(Debug, Serialize)]
struct RefEvidence {
    reference: String,
    status: Status,
    commit: Option<String>,
    expected_commit: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct ServiceReport<'a> {
    id: &'a str,
    repo: PathBuf,
    observed_at_unix: u64,
    worktree: WorktreeEvidence,
    source: RefEvidence,
    target: RefEvidence,
    provided: Provided<'a>,
}

#[derive(Debug, Serialize)]
struct WorktreeEvidence {
    status: Status,
    head_commit: Option<String>,
    dirty: Option<bool>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct Provided<'a> {
    source: &'static str,
    release: Option<&'a str>,
    version: Option<&'a str>,
    issue: Option<&'a str>,
    pr: Option<&'a str>,
    test_evidence: Option<&'a str>,
}

#[derive(Debug, Serialize)]
pub struct Report<'a> {
    source: &'static str,
    observed_at_unix: u64,
    refs_complete: bool,
    worktrees_complete: bool,
    readiness: &'static str,
    services: Vec<ServiceReport<'a>>,
}

impl Inventory {
    pub fn parse(text: &str) -> Result<Self> {
        let inventory: Self = toml::from_str(text).context("Invalid release inventory")?;
        if inventory.version != 1 || inventory.services.is_empty() {
            bail!("Release inventory requires version 1 and at least one service");
        }
        let mut ids = HashSet::new();
        for service in &inventory.services {
            if service.id.trim().is_empty()
                || !ids.insert(&service.id)
                || service.repo.as_os_str().is_empty()
            {
                bail!("Service IDs must be non-empty and unique; repo paths must not be empty");
            }
            for value in [
                &service.release,
                &service.version,
                &service.issue,
                &service.pr,
                &service.test_evidence,
            ] {
                if value.as_ref().is_some_and(|s| s.trim().is_empty()) {
                    bail!("Service {} contains an empty optional field", service.id);
                }
            }
            for reference in [&service.source_ref, &service.target_ref] {
                if !(reference.starts_with("refs/heads/") || reference.starts_with("refs/remotes/"))
                    || reference.bytes().any(|b| b.is_ascii_control() || b == b' ')
                {
                    bail!(
                        "Service {} requires fully qualified branch refs",
                        service.id
                    );
                }
            }
            if service
                .expected_source_commit
                .as_ref()
                .is_some_and(|commit| {
                    !matches!(commit.len(), 40 | 64)
                        || !commit.bytes().all(|b| b.is_ascii_hexdigit())
                })
            {
                bail!("Service {} requires a full expected commit ID", service.id);
            }
        }
        Ok(inventory)
    }

    pub async fn inspect(&self, input_dir: &Path) -> Result<Report<'_>> {
        let observed_at_unix = now()?;
        let mut complete = true;
        let mut worktrees_complete = true;
        let mut reports = Vec::with_capacity(self.services.len());
        for service in &self.services {
            let service_observed_at = now()?;
            let repo = input_dir.join(&service.repo);
            let root = git_diff::git(&repo, &["rev-parse", "--show-prefix"], 4096)
                .await
                .and_then(|prefix| {
                    if !prefix.trim_end_matches('\n').is_empty() {
                        bail!("Repo path must be the worktree root");
                    }
                    Ok(())
                });
            let (worktree, source, target) = match root {
                Ok(()) => (
                    inspect_worktree(&repo).await,
                    inspect_ref(
                        &repo,
                        &service.source_ref,
                        service.expected_source_commit.as_deref(),
                    )
                    .await,
                    inspect_ref(&repo, &service.target_ref, None).await,
                ),
                Err(error) => {
                    let message = format!("Cannot inspect worktree root: {error:#}");
                    (
                        worktree_error(&message),
                        ref_error(
                            &service.source_ref,
                            service.expected_source_commit.as_deref(),
                            &message,
                        ),
                        ref_error(&service.target_ref, None, &message),
                    )
                }
            };
            complete &= matches!(source.status, Status::Ok) && matches!(target.status, Status::Ok);
            worktrees_complete &= matches!(worktree.status, Status::Ok);
            reports.push(ServiceReport {
                id: &service.id,
                repo,
                observed_at_unix: service_observed_at,
                worktree,
                source,
                target,
                provided: Provided {
                    source: "user_input_unverified",
                    release: service.release.as_deref(),
                    version: service.version.as_deref(),
                    issue: service.issue.as_deref(),
                    pr: service.pr.as_deref(),
                    test_evidence: service.test_evidence.as_deref(),
                },
            });
        }
        Ok(Report {
            source: "local_git_refs",
            observed_at_unix,
            refs_complete: complete,
            worktrees_complete,
            readiness: "not_assessed",
            services: reports,
        })
    }
}

impl Report<'_> {
    pub fn complete(&self) -> bool {
        self.refs_complete && self.worktrees_complete
    }
}

fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("System clock is before Unix epoch")?
        .as_secs())
}

fn worktree_error(error: &str) -> WorktreeEvidence {
    WorktreeEvidence {
        status: Status::Error,
        head_commit: None,
        dirty: None,
        error: Some(error.to_owned()),
    }
}

async fn inspect_worktree(repo: &Path) -> WorktreeEvidence {
    let result: Result<(String, bool)> = async {
        let head = git_diff::git(repo, &["rev-parse", "--verify", "HEAD"], 128)
            .await
            .context("Cannot inspect worktree HEAD")?;
        let head = head.trim();
        if !matches!(head.len(), 40 | 64) || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("Invalid worktree HEAD object ID");
        }
        let changes = git_diff::git(
            repo,
            &[
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.untrackedCache=false",
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=normal",
                "--ignore-submodules=none",
            ],
            16 * 1024 * 1024,
        )
        .await
        .context("Cannot inspect worktree status")?;
        let head_after = git_diff::git(repo, &["rev-parse", "--verify", "HEAD"], 128)
            .await
            .context("Cannot recheck worktree HEAD")?;
        if head_after.trim() != head {
            bail!("Worktree HEAD changed while collecting status");
        }
        Ok((head.to_owned(), !changes.is_empty()))
    }
    .await;
    match result {
        Ok((head_commit, dirty)) => WorktreeEvidence {
            status: Status::Ok,
            head_commit: Some(head_commit),
            dirty: Some(dirty),
            error: None,
        },
        Err(error) => worktree_error(&format!("{error:#}")),
    }
}

fn ref_error(reference: &str, expected: Option<&str>, error: &str) -> RefEvidence {
    RefEvidence {
        reference: reference.to_owned(),
        status: Status::Error,
        commit: None,
        expected_commit: expected.map(str::to_owned),
        error: Some(error.to_owned()),
    }
}

async fn inspect_ref(repo: &Path, reference: &str, expected: Option<&str>) -> RefEvidence {
    let result = async {
        git_diff::git(repo, &["check-ref-format", reference], 1024)
            .await
            .context("Invalid Git ref")?;
        let output = git_diff::git(
            repo,
            &[
                "for-each-ref",
                "--format=%(refname)%00%(objectname)%00%(objecttype)",
                reference,
            ],
            1024 * 1024,
        )
        .await
        .context("Cannot inspect local Git refs")?;
        for line in output.lines() {
            let mut fields = line.split('\0');
            let name = fields.next().context("Missing ref name")?;
            let commit = fields.next().context("Missing object ID")?;
            let object_type = fields.next().context("Missing object type")?;
            if fields.next().is_some() {
                bail!("Invalid Git ref output");
            }
            if name == reference {
                if object_type != "commit"
                    || !matches!(commit.len(), 40 | 64)
                    || !commit.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    bail!("Ref does not point to a valid commit");
                }
                return Ok(Some(commit.to_owned()));
            }
        }
        Ok(None)
    }
    .await;
    match result {
        Ok(Some(commit)) => {
            let mismatch = expected.is_some_and(|id| !id.eq_ignore_ascii_case(&commit));
            RefEvidence {
                reference: reference.to_owned(),
                status: if mismatch { Status::Error } else { Status::Ok },
                commit: Some(commit),
                expected_commit: expected.map(str::to_owned),
                error: mismatch.then(|| "Ref does not match expected commit".to_owned()),
            }
        }
        Ok(None) => RefEvidence {
            reference: reference.to_owned(),
            status: Status::Missing,
            commit: None,
            expected_commit: expected.map(str::to_owned),
            error: None,
        },
        Err(error) => ref_error(reference, expected, &format!("{error:#}")),
    }
}
