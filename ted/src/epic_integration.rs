//! Read-only check before a live-based feature branch meets an epic branch.
//!
//! The feature branch starts from the service's live baseline and stays
//! independent of the epic. This module only *observes* and reports separate
//! states, each with its own evidence:
//!
//! - `source_push`: is the exact feature commit on the remote feature ref?
//! - `epic`: the exact current target commit of the selected epic ref, read fresh.
//! - `pr_lookup` (required): is there exactly this open PR, from this feature ref
//!   and commit, into this epic ref? Any difference or failure is reported without
//!   guessing; Radar gives no structured HTTP status, so a failure is `unknown`.
//! - `conflict`: would merging the exact feature commit onto the exact epic
//!   commit conflict? Answered by `git merge-tree --write-tree` with its object
//!   writes redirected to a throw-away directory: no branch, worktree, index or
//!   repository object is touched, and nothing is fetched.
//! - `workflow_advisory`: ordered read-only progress and the next review/check;
//!   exact ancestry helps avoid importing the epic into the feature. It does not
//!   establish the live baseline, a person's assignment or deployment eligibility.
//!   Creating worktrees, pushing, opening PRs and deploying are separate operations
//!   and remain unimplemented here.
//!
//! Safety: the request must name an exact `[[epic_integration.allow]]` entry
//! (non-production environment, project, repository, epic ref); the checkout must be
//! the Git top-level and its `origin` must be that project/repository. The conflict
//! computation runs in a throw-away bare repository that borrows the objects
//! through `objects/info/alternates`, with a blank Git environment: no repository
//! config, attributes, merge drivers or hooks of the checkout can run.
//! Reports contain fixed phrases only, never raw Git or Radar output.
//!
//! A failed lookup (404, 500, timeout, unresolved SHA, missing object) is an
//! *evidence error* (`unknown`/`unresolved`), never a conflict and never
//! permission to merge. `merge_permitted` is always false.

use crate::radar_bridge::{
    RadarBridge, ReadRequest, read_limited, valid_identifier, valid_issue_key,
};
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
const REMOTE: &str = "origin";

/// What may be checked at all; empty means every request is refused.
#[derive(Debug, Deserialize, Serialize, Clone, Default)]
#[serde(deny_unknown_fields, default)]
pub struct EpicIntegrationConfig {
    pub allow: Vec<EpicIntegrationAllow>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct EpicIntegrationAllow {
    /// Non-production environment the epic belongs to.
    pub environment: String,
    pub project: String,
    pub repo: String,
    /// Full ref of the epic branch, `refs/heads/...`.
    pub epic_ref: String,
    /// The exact trusted `origin` URL of the checkout (compared as a whole string).
    pub origin_url: String,
    /// Trusted Bitbucket web base (`https://host[:port][/context]`): the Jira development
    /// panel's PR address must start with it. Without it the task link stays `unknown`.
    #[serde(default)]
    pub bitbucket_url: Option<String>,
}

impl EpicIntegrationConfig {
    pub fn validate(&self) -> Result<()> {
        for (index, a) in self.allow.iter().enumerate() {
            ensure!(
                !self.allow[..index].iter().any(|prev| {
                    prev.environment.eq_ignore_ascii_case(&a.environment)
                        && prev.project.eq_ignore_ascii_case(&a.project)
                        && prev.repo.eq_ignore_ascii_case(&a.repo)
                        && prev.epic_ref == a.epic_ref
                }),
                "epic_integration.allow contains an ambiguous duplicate identity"
            );
            ensure!(
                !a.environment.is_empty()
                    && a.environment
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                    && !is_production(&a.environment),
                "epic_integration.allow environment must be a plain non-production name"
            );
            ensure!(
                valid_identifier(&a.project) && valid_identifier(&a.repo),
                "epic_integration.allow project and repo must be plain identifiers"
            );
            ensure!(
                valid_head_ref(&a.epic_ref) && !protected_ref(&a.epic_ref),
                "epic_integration.allow epic_ref must be a full non-default, non-release refs/heads/ name"
            );
            ensure!(
                valid_origin_url(&a.origin_url),
                "epic_integration.allow origin_url must be one plain URL or path without helper transports"
            );
            if let Some(b) = &a.bitbucket_url {
                ensure!(
                    valid_origin_url(b)
                        && (b.starts_with("https://") || b.starts_with("http://"))
                        && !b.ends_with('/')
                        && !b.contains(['?', '#']),
                    "epic_integration.allow bitbucket_url must be a plain http(s) base URL without trailing slash"
                );
            }
        }
        Ok(())
    }
    /// Pre-branch read only: exact configured target, not PR/integration
    /// approval or deployment mapping. The package origin must independently
    /// match the observed configured main clone in the live proof.
    pub(crate) fn prebranch_target(
        &self,
        environment: &str,
        project: &str,
        repo: &str,
        epic_ref: &str,
        feature_ref: &str,
        origin: &str,
    ) -> Result<()> {
        self.validate()?;
        ensure!(
            valid_identifier(project)
                && valid_identifier(repo)
                && valid_head_ref(feature_ref)
                && !protected_ref(feature_ref)
                && !self
                    .allow
                    .iter()
                    .any(|a| a.project.eq_ignore_ascii_case(project)
                        && a.repo.eq_ignore_ascii_case(repo)
                        && a.epic_ref == feature_ref),
            "Feature ref is not independent of configured epic/default/release refs"
        );
        ensure!(
            self.allow.iter().any(|a| a.environment == environment
                && a.project == project
                && a.repo == repo
                && a.epic_ref == epic_ref
                && a.origin_url == origin),
            "Exact configured non-production epic target, repository and origin required"
        );
        Ok(())
    }

    fn matching(&self, r: &Request) -> Option<&EpicIntegrationAllow> {
        self.allow.iter().find(|a| {
            a.environment.eq_ignore_ascii_case(&r.environment)
                && a.project.eq_ignore_ascii_case(&r.project)
                && a.repo.eq_ignore_ascii_case(&r.repo_slug)
                && a.epic_ref == r.epic_ref
        })
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Local checkout: must be the Git top-level of the repository.
    pub repo: PathBuf,
    /// Non-production environment of the epic.
    pub environment: String,
    /// Bitbucket project key and repository slug; `origin` must be this repository.
    pub project: String,
    pub repo_slug: String,
    /// The PR from the feature into the epic; it must exist before any integration.
    pub pr: u64,
    /// Full ref of the feature branch, `refs/heads/...`.
    pub feature_ref: String,
    /// Exact feature commit.
    pub feature_sha: String,
    /// Full ref of the selected epic branch, `refs/heads/...`.
    pub epic_ref: String,
    /// Epic commit the caller saw earlier; a different current value is `stale`.
    #[serde(default)]
    pub expected_epic_sha: Option<String>,
    /// The development sub-task (issue key) this PR belongs to; without it the task
    /// link is `unknown`.
    #[serde(default)]
    pub jira_subtask: Option<String>,
    /// The parent issue key the sub-task must have (its issue type is not asserted).
    #[serde(default)]
    pub jira_story: Option<String>,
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
pub struct Observed {
    pub refs_and_pr: String,
    pub conflict: String,
    pub recheck: String,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub request: Request,
    pub origin_identity: &'static str,
    pub source_push: State,
    pub remote_feature_sha: Option<String>,
    pub epic: State,
    pub epic_sha: Option<String>,
    pub pr_lookup: State,
    /// `verified` only when Jira itself (issue + development panel) links this exact
    /// sub-task to this exact PR; otherwise `mismatch` or `unknown`.
    pub task_link: State,
    /// A key in the PR title or source branch is only a hint and never verifies.
    pub task_link_hint: &'static str,
    /// True only when `task_link` is `verified` and the re-read agreed.
    pub task_link_verified: bool,
    pub conflict: State,
    pub conflicted_files: Vec<String>,
    pub integration_proposal: State,
    /// Steps a person would approve one by one; nothing here has been done.
    pub proposed_steps: Vec<&'static str>,
    /// True only when the Git/PR observations are exact AND the task link is verified
    /// (and re-read). Still no proposal and no eligibility.
    pub evidence_complete: bool,
    /// Source push, epic, PR and conflict were all exact and unchanged on re-read.
    pub observation_complete: bool,
    /// Fixed reasons why no proposal is made.
    pub blocked_by: Vec<&'static str>,
    /// When each observation was made, and the re-read that must agree.
    pub observed_at: Observed,
    pub recheck: State,
    /// Always false: observation is not eligibility; nothing here grants authority.
    pub integration_eligible: bool,
    /// Always false: this report is evidence, never permission to merge or push.
    pub merge_permitted: bool,
    /// Always "none": nothing local or remote was written.
    pub writes: &'static str,
    pub checked_at: String,
    /// A deterministic advisory for the observed commits, not an executable plan.
    pub workflow_advisory: WorkflowAdvisory,
}

/// The exact relationship of the two *current* local commit objects. Divergence
/// is not proof that the historical feature was created from the live baseline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ancestry {
    Unknown,
    Diverged,
    AlreadyInEpic,
    FeatureContainsEpicTip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrReadiness {
    Unknown,
    Draft,
    OpenNonDraft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NextCheck {
    RefreshChangedEvidence,
    VerifyOpenFeaturePr,
    VerifySourcePush,
    VerifyEpicRef,
    VerifyJiraTaskLink,
    VerifyPrReadiness,
    VerifyLocalCommitEvidence,
    ReviewAlreadyIntegrated,
    ReviewFeatureHistory,
    ReviewIsolatedEpicConflict,
    ReviewIsolatedEpicIntegration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MilestoneState {
    Observed,
    NeedsVerification,
    NeedsReview,
    NotObserved,
}

#[derive(Debug, Serialize)]
pub struct WorkflowAdvisory {
    pub next_check: NextCheck,
    pub current_ancestry: Ancestry,
    pub pr_readiness: PrReadiness,
    /// Ordered milestones: opening the feature PR and associating its epic/task
    /// precede integration review. Deploy/test and a release PR are later stages
    /// and never inferred from the open integration PR or Jira panel.
    pub feature_pr: MilestoneState,
    pub epic_task_association: MilestoneState,
    pub isolated_epic_integration_review: MilestoneState,
    pub deploy_and_test: MilestoneState,
    pub release_pr: MilestoneState,
    pub live_baseline_verified: bool,
    pub human_assignment_verified: bool,
    pub deployment_mapping_verified: bool,
    pub technical_pr_checks_verified: bool,
    pub execution_authorized: bool,
}

fn workflow_advisory(
    first: &Obs,
    recheck: &State,
    conflict: &State,
    ancestry: Ancestry,
) -> WorkflowAdvisory {
    use MilestoneState::*;
    use NextCheck::*;
    let unchanged = recheck.state == "unchanged";
    let open_pr_found = unchanged && first.pr_lookup.state == "found";
    let pr_observed =
        open_pr_found && first.source_push.state == "pushed" && first.epic.state == "resolved";
    let task_observed = pr_observed && first.task_link.state == "verified";
    let next_check = if !unchanged {
        RefreshChangedEvidence
    } else if !open_pr_found {
        VerifyOpenFeaturePr
    } else if first.source_push.state != "pushed" {
        VerifySourcePush
    } else if first.epic.state != "resolved" {
        VerifyEpicRef
    } else if !task_observed {
        VerifyJiraTaskLink
    } else if first.pr_readiness != PrReadiness::OpenNonDraft {
        VerifyPrReadiness
    } else if !matches!(conflict.state, "clean" | "conflict") || ancestry == Ancestry::Unknown {
        VerifyLocalCommitEvidence
    } else {
        match ancestry {
            Ancestry::AlreadyInEpic => ReviewAlreadyIntegrated,
            Ancestry::FeatureContainsEpicTip => ReviewFeatureHistory,
            Ancestry::Diverged if conflict.state == "conflict" => ReviewIsolatedEpicConflict,
            Ancestry::Diverged => ReviewIsolatedEpicIntegration,
            Ancestry::Unknown => VerifyLocalCommitEvidence,
        }
    };
    WorkflowAdvisory {
        next_check,
        current_ancestry: if unchanged
            && first.source_push.state == "pushed"
            && first.epic.state == "resolved"
        {
            ancestry
        } else {
            Ancestry::Unknown
        },
        pr_readiness: if unchanged {
            first.pr_readiness
        } else {
            PrReadiness::Unknown
        },
        feature_pr: if pr_observed {
            Observed
        } else {
            NeedsVerification
        },
        epic_task_association: if task_observed {
            Observed
        } else {
            NeedsVerification
        },
        isolated_epic_integration_review: if matches!(
            next_check,
            ReviewIsolatedEpicConflict
                | ReviewIsolatedEpicIntegration
                | ReviewAlreadyIntegrated
                | ReviewFeatureHistory
        ) {
            NeedsReview
        } else {
            NeedsVerification
        },
        deploy_and_test: NotObserved,
        release_pr: NotObserved,
        live_baseline_verified: false,
        human_assignment_verified: false,
        deployment_mapping_verified: false,
        technical_pr_checks_verified: false,
        execution_authorized: false,
    }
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

/// Refuse known default/release refs. Other branch conventions remain an
/// explicit config decision, never inferred from an issue key or name.
fn protected_ref(r: &str) -> bool {
    let name = short(r).to_ascii_lowercase();
    matches!(
        name.as_str(),
        "main" | "master" | "develop" | "development" | "trunk"
    ) || name == "release"
        || name.starts_with("release/")
}

struct Out {
    code: Option<i32>,
    stdout: String,
}

/// Runs git. `isolated` gives a blank Git environment (no config files, attributes,
/// hooks or inherited GIT_* variables). Without it only config-reading plumbing is run
/// in the checkout (`rev-parse --show-toplevel`, `remote get-url`), never a network or
/// worktree command.
async fn run(dir: &Path, args: &[&str], isolated: Option<&Path>) -> Result<Out> {
    let mut command = crate::background_process::async_tool_command("git");
    command.arg("--no-pager");
    // Ignore inherited Git execution/config/object overrides in every read.
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(name);
        }
    }
    command
        .args(args)
        .current_dir(dir)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(home) = isolated {
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null)
            .env("GIT_CONFIG_SYSTEM", null)
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_TEMPLATE_DIR", "")
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home)
            .env("USERPROFILE", home);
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
        Ok(Ok((status, out, _stderr))) => Ok(Out {
            code: status.code(),
            stdout: String::from_utf8_lossy(&out).into_owned(),
        }),
        Ok(Err(_)) => {
            let _ = child.kill().await;
            bail!("git output could not be read")
        }
        Err(_) => {
            let _ = child.kill().await;
            bail!("git timed out")
        }
    }
}

/// A newly allocated scratch directory, never a predictable pre-existing path.
struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Result<Self> {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce)
            .map_err(|_| anyhow::anyhow!("scratch randomness unavailable"))?;
        let path = std::env::temp_dir().join(format!(
            "ted-{label}-{}-{:032x}",
            std::process::id(),
            u128::from_le_bytes(nonce)
        ));
        let builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        // Atomically create only this new directory. If the name already exists
        // (including a link or junction), do not enter, reuse or remove it.
        builder
            .create(&path)
            .context("cannot allocate a new scratch directory")?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Exact remote value of one ref: `Ok(Some(sha))`, `Ok(None)` when the remote
/// answered and has no such ref, `Err` when the remote could not be read.
///
/// The configured trusted URL is passed literally and git runs in an empty scratch
/// directory with a blank environment: the checkout's own `remote.*` settings (upload-pack
/// or proxy commands, URL rewrites, credential helpers) are never read, so none can run.
/// An authenticated remote that needs a user config or helper therefore reads as an error.
async fn remote_ref(origin_url: &str, full_ref: &str) -> Result<Option<String>> {
    let scratch = Scratch::new("ls-remote")?;
    let out = run(
        &scratch.0,
        &["ls-remote", "--refs", "--", origin_url, full_ref],
        Some(&scratch.0),
    )
    .await?;
    ensure!(out.code == Some(0), "the remote could not be read");
    let mut found = None;
    for line in out.stdout.lines() {
        let Some((sha, name)) = line.split_once('\t') else {
            bail!("the remote answered unreadably");
        };
        if name == full_ref {
            ensure!(found.is_none(), "the remote answered the ref twice");
            crate::git_diff::validate_object_id(sha).context("the remote answered unreadably")?;
            found = Some(sha.to_ascii_lowercase());
        }
    }
    Ok(found)
}

/// A configured origin is one plain string: no whitespace/control characters, no leading
/// dash and no helper transports (`ext::`, `fd::`, any `name::address`).
fn valid_origin_url(url: &str) -> bool {
    !url.is_empty()
        && url.len() <= 2048
        && !url.starts_with('-')
        && !url.contains("::")
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

async fn verify_checkout(r: &Request, origin_url: &str) -> Result<()> {
    ensure!(r.repo.is_dir(), "repo is not a directory");
    let top = run(&r.repo, &["rev-parse", "--show-toplevel"], None).await?;
    ensure!(top.code == Some(0), "repo is not a Git checkout");
    let canonical_top =
        std::fs::canonicalize(top.stdout.trim()).context("repo top-level cannot be resolved")?;
    let canonical_repo = std::fs::canonicalize(&r.repo).context("repo cannot be resolved")?;
    ensure!(
        canonical_top == canonical_repo,
        "repo must be the Git top-level of the checkout"
    );
    let raw = run(
        &r.repo,
        &["config", "--local", "--get-all", "remote.origin.url"],
        None,
    )
    .await?;
    ensure!(
        raw.code == Some(0) && raw.stdout.lines().eq([origin_url]),
        "origin must have exactly one configured trusted URL"
    );
    let url = run(&r.repo, &["remote", "get-url", REMOTE], None).await?;
    ensure!(
        url.code == Some(0) && url.stdout.trim_end_matches(['\n', '\r']) == origin_url,
        "origin is not the configured trusted origin of this repository"
    );
    Ok(())
}

/// Radar only emits a cache marker for stale answers. A malformed or unknown
/// cache marker, or a failed refresh, is likewise not current evidence.
fn is_stale(v: &Value) -> bool {
    v.get("_radar_cache").is_some() || v.get("_error").is_some()
}

/// Exact PR evidence. Differences are named by field, never by raw output.
fn verify_pr(pr: &Value, r: &Request, feature: &str, epic: Option<&str>) -> State {
    let same = |v: &Value, want: &str| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(want));
    let mut wrong = Vec::new();
    if pr["id"].as_u64() != Some(r.pr) {
        wrong.push("id");
    }
    if pr["state"] != "OPEN" {
        wrong.push("state");
    }
    if pr["fromRef"]["id"] != r.feature_ref.as_str() {
        wrong.push("source_ref");
    }
    if !same(&pr["fromRef"]["latestCommit"], feature) {
        wrong.push("source_commit");
    }
    if pr["toRef"]["id"] != r.epic_ref.as_str() {
        wrong.push("target_ref");
    }
    for side in ["fromRef", "toRef"] {
        if !same(&pr[side]["repository"]["project"]["key"], &r.project)
            || !same(&pr[side]["repository"]["slug"], &r.repo_slug)
        {
            wrong.push(if side == "fromRef" {
                "source_repo"
            } else {
                "target_repo"
            });
        }
    }
    if let Some(e) = epic
        && !same(&pr["toRef"]["latestCommit"], e)
    {
        wrong.push("target_commit");
    }
    if wrong.is_empty() {
        st(
            "found",
            "open PR from the exact feature commit into the exact epic ref",
        )
    } else {
        st("mismatch", format!("differs in: {}", wrong.join(", ")))
    }
}

/// Merge the exact feature commit onto the exact epic commit in a scratch bare
/// repository that only borrows the objects. Returns the state and conflicted files.
async fn conflict_check(repo: &Path, feature: &str, epic: &str) -> (State, Vec<String>, Ancestry) {
    let unknown = |why: &str| (st("unknown", why.to_string()), vec![], Ancestry::Unknown);
    let objects = match run(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        None,
    )
    .await
    {
        Ok(o) if o.code == Some(0) => PathBuf::from(o.stdout.trim()).join("objects"),
        _ => return unknown("the repository object store could not be located"),
    };
    let Some(objects) = objects.to_str().filter(|s| !s.contains(['\n', '\r'])) else {
        return unknown("the object store cannot be represented safely in Git alternates");
    };
    let scratch_guard = match Scratch::new("merge-tree") {
        Ok(s) => s,
        Err(_) => return unknown("scratch repository could not be created"),
    };
    let scratch = &scratch_guard.0;
    let bare = scratch.join("repo.git");
    let result = async {
        let init = run(
            scratch,
            &["init", "--bare", "-q", "--template=", "repo.git"],
            Some(scratch),
        )
        .await?;
        ensure!(
            init.code == Some(0),
            "scratch repository could not be created"
        );
        let info = bare.join("objects").join("info");
        std::fs::create_dir_all(&info)?;
        std::fs::write(info.join("alternates"), format!("{objects}\n"))?;
        for sha in [feature, epic] {
            // Exact object type, no peeling: an annotated tag object is not a commit.
            let kind = run(&bare, &["cat-file", "-t", sha], Some(scratch)).await?;
            if kind.code != Some(0) {
                return Ok::<_, anyhow::Error>(None);
            }
            ensure!(kind.stdout.trim() == "commit", "the object is not a commit");
        }
        // Git's exit codes are the only ancestry evidence (0=true, 1=false).
        // Unknown/non-commit evidence never yields an integration recommendation.
        let feature_ancestor = run(
            &bare,
            &["merge-base", "--is-ancestor", feature, epic],
            Some(scratch),
        )
        .await?;
        let epic_ancestor = run(
            &bare,
            &["merge-base", "--is-ancestor", epic, feature],
            Some(scratch),
        )
        .await?;
        let ancestry = match (feature_ancestor.code, epic_ancestor.code) {
            (Some(0), Some(0 | 1)) => Ancestry::AlreadyInEpic,
            (Some(1), Some(0)) => Ancestry::FeatureContainsEpicTip,
            (Some(1), Some(1)) => Ancestry::Diverged,
            _ => Ancestry::Unknown,
        };
        let out = run(
            &bare,
            &[
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                epic,
                feature,
            ],
            Some(scratch),
        )
        .await?;
        Ok(Some((out, ancestry)))
    }
    .await;
    match result {
        Ok(None) => unknown(
            "a commit is not in the local repository; nothing was fetched (read-only), fetch it first",
        ),
        Ok(Some((o, ancestry))) if o.code == Some(0) => (
            st("clean", "feature merges onto the epic without conflicts"),
            vec![],
            ancestry,
        ),
        Ok(Some((o, ancestry))) if o.code == Some(1) => {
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
                ancestry,
            )
        }
        Ok(Some(_)) => unknown("the merge could not be decided"),
        Err(_) => unknown("a commit is not a plain commit object or the check could not run"),
    }
}

pub async fn check(
    bridge: &RadarBridge<'_>,
    cfg: &EpicIntegrationConfig,
    req: Request,
) -> Result<Report> {
    cfg.validate()?;
    ensure!(
        !is_production(&req.environment) && !req.environment.is_empty(),
        "Production or unnamed environments are refused"
    );
    ensure!(
        valid_head_ref(&req.feature_ref) && valid_head_ref(&req.epic_ref),
        "feature_ref and epic_ref must be full refs/heads/ names"
    );
    ensure!(
        req.feature_ref != req.epic_ref
            && !protected_ref(&req.feature_ref)
            && !cfg.allow.iter().any(|a| {
                a.project.eq_ignore_ascii_case(&req.project)
                    && a.repo.eq_ignore_ascii_case(&req.repo_slug)
                    && a.epic_ref == req.feature_ref
            }),
        "feature must be independent of configured epic, default and release refs"
    );
    ensure!(
        valid_identifier(&req.project) && valid_identifier(&req.repo_slug) && req.pr > 0,
        "project, repo_slug and pr must be valid"
    );
    ensure!(
        req.jira_subtask.as_deref().is_none_or(valid_issue_key)
            && req.jira_story.as_deref().is_none_or(valid_issue_key)
            && !matches!((&req.jira_subtask, &req.jira_story), (Some(a), Some(b)) if a == b),
        "Jira task and parent keys must be valid and distinct"
    );
    crate::git_diff::validate_object_id(&req.feature_sha)?;
    if let Some(e) = &req.expected_epic_sha {
        crate::git_diff::validate_object_id(e)?;
    }
    let allow = cfg.matching(&req).context(
        "this environment, repository and epic ref are not in [[epic_integration.allow]]",
    )?;
    verify_checkout(&req, &allow.origin_url).await?;
    let feature = req.feature_sha.to_ascii_lowercase();

    let first = observe(bridge, &req, allow, &feature).await;
    let resolved_epic = first
        .epic_sha
        .clone()
        .filter(|_| first.epic.state == "resolved");
    let (mut conflict, mut conflicted_files, mut ancestry) = match resolved_epic.as_deref() {
        Some(e) => conflict_check(&req.repo, &feature, e).await,
        None => (
            st(
                "unknown",
                "no resolved epic commit, so no conflict statement is made",
            ),
            vec![],
            Ancestry::Unknown,
        ),
    };
    let conflict_at = chrono::Local::now().to_rfc3339();

    // The scan can take a while: read refs and PR again and require the same answers.
    let second = observe(bridge, &req, allow, &feature).await;
    let recheck = if first.key() == second.key() {
        st(
            "unchanged",
            "refs, PR and Jira evidence agree after the conflict check",
        )
    } else {
        conflict = st(
            "unknown",
            "a ref, PR or Jira evidence changed during the check; no conflict statement is made",
        );
        conflicted_files.clear();
        ancestry = Ancestry::Unknown;
        st(
            "changed",
            "refs, PR or Jira evidence differs on the second read",
        )
    };

    let observation_complete = first.source_push.state == "pushed"
        && first.epic.state == "resolved"
        && first.pr_lookup.state == "found"
        && matches!(conflict.state, "clean" | "conflict")
        && recheck.state == "unchanged";
    let task_link_verified = first.task_link.state == "verified" && recheck.state == "unchanged";
    let mut blocked_by = vec!["proposal_not_implemented"];
    if !task_link_verified {
        blocked_by.push("task_link_unverified");
    }
    if !observation_complete {
        blocked_by.push("observation_incomplete");
    }
    if recheck.state == "changed" {
        blocked_by.push("refs_or_pr_changed_during_check");
    }
    let workflow_advisory = workflow_advisory(&first, &recheck, &conflict, ancestry);
    let integration_proposal = st(
        "blocked",
        "no proposal in this step: proposals and eligibility are not implemented, and a failed, stale or mismatched observation is not a conflict and not permission",
    );

    Ok(Report {
        request: req,
        origin_identity: "verified",
        source_push: first.source_push,
        remote_feature_sha: first.remote_feature_sha,
        epic: first.epic,
        epic_sha: first.epic_sha,
        pr_lookup: first.pr_lookup,
        task_link: first.task_link,
        task_link_hint: first.task_link_hint,
        task_link_verified,
        conflict,
        conflicted_files,
        integration_proposal,
        proposed_steps: vec![],
        evidence_complete: observation_complete && task_link_verified,
        observation_complete,
        blocked_by,
        observed_at: Observed {
            refs_and_pr: first.at,
            conflict: conflict_at,
            recheck: second.at,
        },
        recheck,
        integration_eligible: false,
        merge_permitted: false,
        writes: "none",
        checked_at: chrono::Local::now().to_rfc3339(),
        workflow_advisory,
    })
}

struct Obs {
    source_push: State,
    remote_feature_sha: Option<String>,
    epic: State,
    epic_sha: Option<String>,
    pr_lookup: State,
    task_link: State,
    task_link_hint: &'static str,
    pr_readiness: PrReadiness,
    at: String,
}

type ObsKey<'a> = (
    &'a str,
    &'a Option<String>,
    &'a str,
    &'a Option<String>,
    &'a str,
    &'a str,
    &'a str,
    PrReadiness,
);

impl Obs {
    fn key(&self) -> ObsKey<'_> {
        (
            self.source_push.state,
            &self.remote_feature_sha,
            self.epic.state,
            &self.epic_sha,
            self.pr_lookup.state,
            self.task_link.state,
            &self.task_link.detail,
            self.pr_readiness,
        )
    }
}

/// The issue key as a whole token (`PROJ-12` is not in `PROJ-123`).
fn has_key_token(text: &str, key: &str) -> bool {
    text.match_indices(key).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + key.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_alphanumeric())
            && !after.is_some_and(|c| c.is_ascii_alphanumeric())
    })
}

fn short(r: &str) -> &str {
    r.strip_prefix("refs/heads/").unwrap_or(r)
}

/// Jira's own answer: the sub-task has the given parent key, is a sub-task and is open
/// (a known open status category), and its development panel lists this exact PR: same
/// trusted Bitbucket address, project, repo and id, source and target branch, open.
/// Anything unreadable, unknown or contradictory is `unknown`, never a guess.
/// (The parent's own issue type is not asserted: `jira_story` is just the parent key.)
async fn task_link(bridge: &RadarBridge<'_>, req: &Request, bitbucket_url: Option<&str>) -> State {
    let (Some(sub), Some(parent)) = (req.jira_subtask.as_deref(), req.jira_story.as_deref()) else {
        return st("unknown", "no jira_subtask and jira_story were given");
    };
    let Some(base) = bitbucket_url else {
        return st(
            "unknown",
            "no trusted bitbucket_url is configured, so the panel's PR address cannot be verified",
        );
    };
    let fields = ["issuetype".to_string()];
    let issue = match bridge
        .read(ReadRequest::JiraIssueFields {
            key: sub,
            extra_fields: &fields,
        })
        .await
    {
        Ok(v) => v,
        Err(_) => return st("unknown", "the Jira sub-task could not be read"),
    };
    if is_stale(&issue) {
        return st(
            "unknown",
            "Jira answered from Radar's stale cache; not current",
        );
    }
    let mut wrong = Vec::new();
    if issue["fields"]["issuetype"]["subtask"] != true {
        wrong.push("not_a_subtask");
    }
    if issue["fields"]["parent"]["key"].as_str() != Some(parent) {
        wrong.push("parent_key");
    }
    let category = match issue["fields"]["status"]["statusCategory"]["key"].as_str() {
        Some(cat @ ("new" | "indeterminate")) => cat,
        Some("done") => {
            wrong.push("status_done");
            "done"
        }
        _ => {
            return st(
                "unknown",
                "the sub-task status category is missing or not a known open category",
            );
        }
    };
    if !wrong.is_empty() {
        return st(
            "mismatch",
            format!("sub-task differs in: {}", wrong.join(", ")),
        );
    }
    let prs = match bridge.read(ReadRequest::JiraPrs { key: sub }).await {
        Ok(v) => v,
        Err(_) => return st("unknown", "the Jira development panel could not be read"),
    };
    if is_stale(&prs) {
        return st(
            "unknown",
            "the Jira development panel came from Radar's stale cache; not current",
        );
    }
    let Some(list) = prs["pull_requests"].as_array() else {
        return st("unknown", "the Jira development panel answered unreadably");
    };
    let eq = |v: &Value, want: &str| v.as_str().is_some_and(|g| g.eq_ignore_ascii_case(want));
    // Bitbucket ids are repository-local: only entries of this exact project/repo count.
    let same_repo: Vec<&Value> = list
        .iter()
        .filter(|e| {
            e["id"].as_u64() == Some(req.pr)
                && eq(&e["project"], &req.project)
                && eq(&e["repo"], &req.repo_slug)
        })
        .collect();
    let Some(entry) = same_repo.first() else {
        return st(
            "unknown",
            "this PR is not in the sub-task's development panel (not linked, or the panel lags)",
        );
    };
    let identity = |e: &Value| {
        (
            e["url"].as_str().map(str::to_string),
            e["from"].as_str().map(str::to_string),
            e["to"].as_str().map(str::to_string),
            e["status"].as_str().map(str::to_ascii_uppercase),
        )
    };
    if same_repo.iter().any(|e| identity(e) != identity(entry)) {
        return st(
            "unknown",
            "the development panel lists this PR more than once with contradicting data",
        );
    }
    // Trusted authority and path: <base>/projects/<PROJECT>/repos/<repo>/pull-requests/<id>.
    // Require the configured base *literally*, including any case-sensitive
    // context path. Only Bitbucket project/repo identifiers use the same
    // documented case-insensitive identity matching as the PR response.
    let id = req.pr.to_string();
    let url_ok = entry["url"].as_str().is_some_and(|u| {
        let Some(rest) = u.strip_prefix(base).and_then(|r| r.strip_prefix("/projects/")) else {
            return false;
        };
        let parts: Vec<&str> = rest.split('/').collect();
        matches!(parts.as_slice(), [project, "repos", repo, "pull-requests", pr]
            | [project, "repos", repo, "pull-requests", pr, "overview" | "diff" | "commits" | "activity"]
            if project.eq_ignore_ascii_case(&req.project)
                && repo.eq_ignore_ascii_case(&req.repo_slug) && *pr == id)
    });
    if !url_ok {
        return st(
            "mismatch",
            "panel entry differs in: pr_address (not the configured Bitbucket)",
        );
    }
    let mut wrong = Vec::new();
    if entry["from"].as_str() != Some(short(&req.feature_ref)) {
        wrong.push("source_branch");
    }
    if entry["to"].as_str() != Some(short(&req.epic_ref)) {
        wrong.push("target_branch");
    }
    if !eq(&entry["status"], "OPEN") {
        wrong.push("pr_status");
    }
    if wrong.is_empty() {
        st(
            "verified",
            format!(
                "Jira lists this exact PR under the open sub-task with the given parent key (status category: {category})"
            ),
        )
    } else {
        st(
            "mismatch",
            format!("panel entry differs in: {}", wrong.join(", ")),
        )
    }
}

/// One read of the remote feature ref, the epic ref and the PR.
async fn observe(
    bridge: &RadarBridge<'_>,
    req: &Request,
    allow: &EpicIntegrationAllow,
    feature: &str,
) -> Obs {
    let origin_url = allow.origin_url.as_str();
    let (source_push, remote_feature_sha) = match remote_ref(origin_url, &req.feature_ref).await {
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
                "the remote feature ref points at another commit",
            ),
            Some(s),
        ),
        Ok(None) => (st("not_pushed", "the remote has no such feature ref"), None),
        Err(_) => (st("unknown", "the remote could not be read"), None),
    };
    let (epic, epic_sha) = match remote_ref(origin_url, &req.epic_ref).await {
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
        Err(_) => (st("unresolved", "the remote could not be read"), None),
    };
    let resolved_epic = epic_sha.as_deref().filter(|_| epic.state == "resolved");
    let mut task_link_hint = "none";
    let mut pr_readiness = PrReadiness::Unknown;
    let pr_lookup = match bridge
        .read(ReadRequest::BitbucketPr {
            project: &req.project,
            repo: &req.repo_slug,
            pr: req.pr,
        })
        .await
    {
        Ok(v) if is_stale(&v) || is_stale(&v["pull_request"]) => st(
            "unknown",
            "Radar answered the PR from its stale cache; the status is not current",
        ),
        Ok(v) => {
            if let Some(key) = req.jira_subtask.as_deref() {
                let pr = &v["pull_request"];
                let found = [pr["title"].as_str(), pr["fromRef"]["id"].as_str()]
                    .into_iter()
                    .flatten()
                    .any(|t| has_key_token(t, key));
                task_link_hint = if found {
                    "key_in_title_or_branch"
                } else {
                    "none"
                };
            }
            let verified = verify_pr(&v["pull_request"], req, feature, resolved_epic);
            if verified.state == "found" {
                pr_readiness = match v["pull_request"]["draft"].as_bool() {
                    Some(false) => PrReadiness::OpenNonDraft,
                    Some(true) => PrReadiness::Draft,
                    None => PrReadiness::Unknown,
                };
            }
            verified
        }
        Err(_) => st(
            "unknown",
            "the PR could not be read; Radar gives no structured status, so 404 and 5xx are not told apart",
        ),
    };
    let task_link = task_link(bridge, req, allow.bitbucket_url.as_deref()).await;
    Obs {
        source_push,
        remote_feature_sha,
        epic,
        epic_sha,
        pr_lookup,
        task_link,
        task_link_hint,
        pr_readiness,
        at: chrono::Local::now().to_rfc3339(),
    }
}

/// Shared root guard for MCP and the daemon's HTTP entry point. Local CLI
/// continues to accept an explicit checkout path (local user's authority).
pub async fn check_value_scoped(
    bridge: &RadarBridge<'_>,
    cfg: &EpicIntegrationConfig,
    session_root: &Path,
    args: Value,
) -> Result<Value> {
    let mut req: Request =
        serde_json::from_value(args).context("Invalid epic integration request")?;
    req.repo = std::fs::canonicalize(&req.repo).context("repo cannot be resolved")?;
    ensure!(
        crate::project_workspace::configured_roots(session_root)
            .iter()
            .filter_map(|r| std::fs::canonicalize(r).ok())
            .any(|r| req.repo.starts_with(r)),
        "repo is not inside the configured worktree roots"
    );
    Ok(json!(check(bridge, cfg, req).await?))
}

/// Shared entry of the local CLI.
pub async fn check_value(
    bridge: &RadarBridge<'_>,
    cfg: &EpicIntegrationConfig,
    args: Value,
) -> Result<Value> {
    let req: Request = serde_json::from_value(args).context("Invalid epic integration request")?;
    Ok(json!(check(bridge, cfg, req).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs_origin_environments_and_config_are_strict() {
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
        for ok in [
            "https://git.example.invalid/scm/DEMO/svc.git",
            "ssh://git@git.example.invalid:7999/demo/SVC.git",
            "/tmp/x/DEMO/svc.git",
            "C:\\x\\DEMO\\svc.git",
        ] {
            assert!(valid_origin_url(ok), "{ok}");
        }
        for bad in [
            "",
            "-oProxy=x",
            "ext::sh -c id",
            "fd::3",
            "https://x/a b.git",
            "https://x/a\nb.git",
        ] {
            assert!(!valid_origin_url(bad), "{bad}");
        }
        let cfg: EpicIntegrationConfig = toml::from_str(
            "[[allow]]\nenvironment='test'\nproject='DEMO'\nrepo='svc'\nepic_ref='refs/heads/epic/x'\norigin_url='https://git.example.invalid/scm/DEMO/svc.git'\n",
        )
        .unwrap();
        assert!(cfg.validate().is_ok());
        let prod: EpicIntegrationConfig = toml::from_str(
            "[[allow]]\nenvironment='prod'\nproject='DEMO'\nrepo='svc'\nepic_ref='refs/heads/epic/x'\norigin_url='https://git.example.invalid/scm/DEMO/svc.git'\n",
        )
        .unwrap();
        assert!(prod.validate().is_err());
        assert!(EpicIntegrationConfig::default().allow.is_empty());
    }

    #[test]
    fn issue_key_hint_is_a_whole_token() {
        assert!(has_key_token("PROJ-12: fix", "PROJ-12"));
        assert!(has_key_token("refs/heads/feature/PROJ-12-x", "PROJ-12"));
        assert!(!has_key_token("PROJ-123 fix", "PROJ-12"));
        assert!(!has_key_token("XPROJ-12", "PROJ-12"));
    }

    #[test]
    fn pr_must_match_exactly() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let epic = "1111111111111111111111111111111111111111";
        let req = Request {
            repo: ".".into(),
            environment: "test".into(),
            project: "DEMO".into(),
            repo_slug: "svc".into(),
            pr: 7,
            feature_ref: "refs/heads/feature/x".into(),
            feature_sha: sha.into(),
            epic_ref: "refs/heads/epic/x".into(),
            expected_epic_sha: None,
            jira_subtask: None,
            jira_story: None,
        };
        let pr = json!({"id":7,"state":"OPEN",
            "fromRef":{"id":"refs/heads/feature/x","latestCommit":sha,"repository":{"slug":"svc","project":{"key":"DEMO"}}},
            "toRef":{"id":"refs/heads/epic/x","latestCommit":epic,"repository":{"slug":"svc","project":{"key":"DEMO"}}}});
        assert_eq!(verify_pr(&pr, &req, sha, Some(epic)).state, "found");
        for (path, value, field) in [
            ("/id", json!(8), "id"),
            ("/state", json!("MERGED"), "state"),
            ("/fromRef/id", json!("refs/heads/other"), "source_ref"),
            ("/fromRef/latestCommit", json!(epic), "source_commit"),
            ("/toRef/id", json!("refs/heads/epic/y"), "target_ref"),
            ("/toRef/repository/slug", json!("other"), "target_repo"),
            ("/fromRef/repository/slug", json!("fork"), "source_repo"),
            ("/toRef/latestCommit", json!(sha), "target_commit"),
        ] {
            let mut bad = pr.clone();
            *bad.pointer_mut(path).unwrap() = value;
            let got = verify_pr(&bad, &req, sha, Some(epic));
            assert_eq!(got.state, "mismatch", "{field}");
            assert!(got.detail.contains(field), "{field}: {}", got.detail);
        }
    }
}
