//! Deploy tracking and automatic deploy.
//!
//! Every rule is configuration (`[deploy]`): which Jira issues are deploy tasks
//! (JQL per environment), where their code lives (Bitbucket repositories and a
//! branch pattern with `{key}`), which Jira fields hold the deployed version and
//! build result, how a commit is read from the version, and which Jira
//! transitions start a deploy. All external calls go through radar.
//!
//! A task needs a deploy when its branch head differs from the verified deployed
//! source commit. Automatic deploy is deliberately conservative:
//! - only once per branch head (a failed deploy is never retried for the same head),
//! - only after the head has been stable for `settle_seconds` (several pushes = one deploy),
//! - never while a build is running or a deploy we started is still open,
//! - never on first sight when the deployed commit is unknown (no surprise deploys
//!   right after enabling it); a new push after that is deployed.

pub mod intent;
pub mod summary;

use crate::{
    file_lock::{Busy, FileLock},
    radar_bridge::{RadarBridge, RadarError, ReadRequest, WriteRequest},
};
use anyhow::{Context, Result, bail};
use chrono::NaiveTime;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct DeployConfig {
    /// Track deploy tasks in the daemon.
    pub enabled: bool,
    /// Automatic deploy default; the UI switch overrides it.
    pub auto: bool,
    /// How often the daemon checks.
    pub interval_seconds: u64,
    /// Optional local-time window for scheduled checks (both empty = all day).
    pub poll_window_start: String,
    pub poll_window_end: String,
    /// A new branch head must stay unchanged this long before it is deployed.
    pub settle_seconds: u64,
    /// After this long without a result, ted asks the user to check. It keeps looking for the
    /// result itself, and nothing deploys the task again before there is one.
    pub attempt_timeout_minutes: u64,
    /// Bitbucket repositories (`PROJECT/repo`) searched for a task's branch.
    pub repos: Vec<String>,
    /// Regex for the task's branch; `{key}` is replaced by the Jira key.
    pub branch_pattern: String,
    /// Regex on the summary whose first group is the service name; empty = whole summary.
    pub service_pattern: String,
    /// Jira field with the deployed version (e.g. `app-1.2.3-<commit>`).
    pub version_field: String,
    /// Jira field with the last build result.
    pub build_status_field: String,
    /// Jira field with the last build URL; empty = none.
    pub build_url_field: String,
    /// Legacy regex whose first group is the commit inside the deployed version.
    pub version_commit_pattern: String,
    /// How the deployed source commit is established.
    pub commit_source: CommitSource,
    /// Optional legacy Jenkins base restriction. Empty uses Radar’s active profile.
    pub jenkins_base_url: String,
    /// Backoff for unsuccessful Jenkins evidence reads, per exact build.
    pub jenkins_retry_seconds: u64,
    /// Build results (case-insensitive) meaning success / running / failure.
    pub success_values: Vec<String>,
    pub running_values: Vec<String>,
    pub failure_values: Vec<String>,
    /// Regex for the Jira transition that starts a deploy.
    pub deploy_transition: String,
    /// Regex for the transition applied first when the deploy transition is not
    /// available (e.g. the task already went to a "deployed" state); empty = none.
    pub reset_transition: String,
    /// Commits fetched to list what is waiting.
    pub max_commits: u32,
    pub environments: Vec<DeployEnvironment>,
}

impl Default for DeployConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto: true,
            interval_seconds: 300,
            poll_window_start: String::new(),
            poll_window_end: String::new(),
            settle_seconds: 120,
            attempt_timeout_minutes: 60,
            repos: Vec::new(),
            branch_pattern: "^epic/{key}([_-].*)?$".into(),
            service_pattern: r"^(.*?)\s*-?\s*\[[^\]]*\]\s*$".into(),
            version_field: String::new(),
            build_status_field: String::new(),
            build_url_field: String::new(),
            version_commit_pattern: r"(?:^|[-_.+])([0-9a-fA-F]{7,40})$".into(),
            commit_source: CommitSource::VersionHash,
            jenkins_base_url: String::new(),
            jenkins_retry_seconds: 1800,
            success_values: vec!["success".into()],
            running_values: vec![
                "ongoing".into(),
                "in progress".into(),
                "building".into(),
                "running".into(),
                "pending".into(),
            ],
            failure_values: vec!["failure".into(), "failed".into(), "error".into()],
            deploy_transition: "(?i)^deploy$".into(),
            reset_transition: "(?i)^back$".into(),
            max_commits: 50,
            environments: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CommitSource {
    #[default]
    VersionHash,
    JenkinsTag,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct DeployEnvironment {
    /// Short id (`dev`, `test`).
    pub name: String,
    #[serde(default)]
    pub label: String,
    /// Deploy tasks of this environment.
    pub jql: String,
    /// Automatic deploy for this environment.
    #[serde(default = "yes")]
    pub auto: bool,
    /// Jira fields sent with the deploy transition (e.g. the target environment).
    #[serde(default)]
    pub transition_fields: Map<String, Value>,
    /// Exact target in Jenkins deploy logs (defaults to the environment id).
    #[serde(default)]
    pub jenkins_target: String,
}

fn yes() -> bool {
    true
}

fn valid_field(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl DeployConfig {
    fn poll_window(&self) -> Result<Option<(NaiveTime, NaiveTime)>> {
        if self.poll_window_start.is_empty() && self.poll_window_end.is_empty() {
            return Ok(None);
        }
        let parse = |value: &str| -> Result<NaiveTime> {
            let time = NaiveTime::parse_from_str(value, "%H:%M")
                .context("deploy poll window must use HH:MM (local time)")?;
            if time.format("%H:%M").to_string() != value {
                bail!("deploy poll window must use HH:MM (local time)");
            }
            Ok(time)
        };
        let start = parse(&self.poll_window_start)?;
        let end = parse(&self.poll_window_end)?;
        if start >= end {
            bail!("deploy.poll_window_start must be before poll_window_end");
        }
        Ok(Some((start, end)))
    }

    /// Invalid configuration fails closed; end time is exclusive.
    pub fn polling_allowed_at(&self, time: NaiveTime) -> bool {
        match self.poll_window() {
            Ok(None) => true,
            Ok(Some((start, end))) => start <= time && time < end,
            Err(_) => false,
        }
    }

    /// A manual refresh also advances checked_at, so restarting or manually
    /// checking just before the next tick does not repeat remote requests.
    pub fn polling_due_at(&self, time: NaiveTime, now: i64, checked_at: Option<i64>) -> bool {
        self.polling_allowed_at(time)
            && checked_at.is_none_or(|at| now.saturating_sub(at) >= self.interval_seconds as i64)
    }

    pub fn validate(&self) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        if !(30..=86400).contains(&self.interval_seconds)
            || self.settle_seconds > 3600
            || !(1..=1440).contains(&self.attempt_timeout_minutes)
            || !(1..=100).contains(&self.max_commits)
        {
            bail!(
                "deploy: interval_seconds 30..86400, settle_seconds <= 3600, attempt_timeout_minutes 1..1440, max_commits 1..100"
            );
        }
        self.poll_window()?;
        if self.repos.is_empty() {
            bail!("deploy.repos must list at least one PROJECT/repo");
        }
        for repo in &self.repos {
            if split_repo(repo).is_none() {
                bail!("deploy.repos entry `{repo}` must be PROJECT/repo");
            }
        }
        if !self.branch_pattern.contains("{key}") {
            bail!("deploy.branch_pattern must contain {{key}}");
        }
        Regex::new(&self.branch_pattern.replace("{key}", "ABC-1"))
            .context("deploy.branch_pattern is not a valid regex")?;
        for (name, re) in [
            ("service_pattern", &self.service_pattern),
            ("version_commit_pattern", &self.version_commit_pattern),
            ("deploy_transition", &self.deploy_transition),
            ("reset_transition", &self.reset_transition),
        ] {
            Regex::new(re).with_context(|| format!("deploy.{name} is not a valid regex"))?;
        }
        if self.deploy_transition.is_empty() {
            bail!("deploy.deploy_transition must not be empty");
        }
        for (name, id) in [
            ("version_field", &self.version_field),
            ("build_status_field", &self.build_status_field),
        ] {
            if !valid_field(id) {
                bail!("deploy.{name} must be a Jira field id such as customfield_12345");
            }
        }
        if !self.build_url_field.is_empty() && !valid_field(&self.build_url_field) {
            bail!("deploy.build_url_field must be a Jira field id");
        }
        if self.commit_source == CommitSource::JenkinsTag {
            if !(600..=86400).contains(&self.jenkins_retry_seconds) {
                bail!("deploy.jenkins_retry_seconds must be 600..86400");
            }
            if self.build_url_field.is_empty() {
                bail!(
                    "deploy jenkins_tag: build_url_field boş. Jira Jenkins build bağlantısının alan ID'sini girin."
                );
            }
            if !self.jenkins_base_url.is_empty() && !valid_jenkins_base(&self.jenkins_base_url) {
                bail!(
                    "deploy jenkins_tag: jenkins_base_url geçersiz. Otomatik Radar ayarı için boş bırakın."
                );
            }
        }
        if self.environments.is_empty() {
            bail!("deploy.environments must not be empty");
        }
        let mut names = std::collections::BTreeSet::new();
        for env in &self.environments {
            if env.name.is_empty()
                || !env
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || !names.insert(env.name.as_str())
            {
                bail!("deploy.environments need unique names (letters, digits, - and _)");
            }
            if !env.jenkins_target.is_empty() && !valid_tag_part(&env.jenkins_target) {
                bail!("deploy environment {}: invalid jenkins_target", env.name);
            }
            if env.jql.trim().is_empty() || env.jql.contains('\n') {
                bail!("deploy environment {}: jql must be one line", env.name);
            }
        }
        Ok(())
    }

    pub fn environment(&self, name: &str) -> Option<&DeployEnvironment> {
        self.environments.iter().find(|e| e.name == name)
    }

    fn fields(&self) -> String {
        let mut fields = vec![
            "summary",
            "status",
            &self.version_field,
            &self.build_status_field,
        ];
        if !self.build_url_field.is_empty() {
            fields.push(&self.build_url_field);
        }
        fields.join(",")
    }

    fn build_state(&self, value: Option<&str>) -> Build {
        let Some(value) = value.map(|v| v.trim().to_lowercase()) else {
            return Build::Unknown;
        };
        let has = |list: &[String]| list.iter().any(|v| v.trim().to_lowercase() == value);
        if has(&self.success_values) {
            Build::Success
        } else if has(&self.running_values) {
            Build::Running
        } else if has(&self.failure_values) {
            Build::Failure
        } else {
            Build::Unknown
        }
    }

    /// Commit (lower-case hex) inside a deployed version.
    pub fn version_commit(&self, version: &str) -> Option<String> {
        let re = Regex::new(&self.version_commit_pattern).ok()?;
        let hash = re.captures(version.trim())?.get(1)?.as_str().to_lowercase();
        (hash.len() >= 7 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
    }

    fn service(&self, summary: &str) -> String {
        if !self.service_pattern.is_empty()
            && let Ok(re) = Regex::new(&self.service_pattern)
            && let Some(m) = re.captures(summary).and_then(|c| c.get(1))
            && !m.as_str().trim().is_empty()
        {
            return m.as_str().trim().to_string();
        }
        summary.trim().to_string()
    }
}

fn split_repo(repo: &str) -> Option<(&str, &str)> {
    let (project, slug) = repo.split_once('/')?;
    let ok = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && !s.starts_with(['-', '.'])
    };
    (ok(project) && ok(slug)).then_some((project, slug))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Build {
    Success,
    Running,
    Failure,
    #[default]
    Unknown,
}

/// What the UI shows first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Deployed commit equals the branch head.
    UpToDate,
    /// The branch has commits that are not deployed.
    Pending,
    /// A build is running in Jira/CI.
    Building,
    /// ted started a deploy and waits for Jira to confirm it.
    Deploying,
    /// The last build or deploy failed.
    Failed,
    /// Branch or fields could not be read.
    Error,
    /// Nothing to compare (e.g. no deployed version yet).
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Commit {
    pub id: String,
    pub author: String,
    /// Unix milliseconds.
    pub time: i64,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Attempt {
    pub target: String,
    /// Unix seconds.
    pub at: i64,
    pub previous_version: Option<String>,
    /// Build result and URL when the deploy started; a change means a new build.
    #[serde(default)]
    pub previous_build: Build,
    #[serde(default)]
    pub previous_build_url: Option<String>,
    pub saw_running: bool,
    pub auto: bool,
    /// Saved before the Jira transitions and cleared once Jira accepted them. Still set later:
    /// ted stopped in between or got no answer, so the deploy may or may not have started.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unconfirmed: bool,
    /// The last Jira transition sent, saved before it was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<Sent>,
    /// The result is overdue and the user was told. Evidence still settles the attempt.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_review: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sent {
    /// The reset transition, which only makes the deploy transition available.
    pub reset: bool,
    /// Unix seconds.
    pub at: i64,
    /// How Jira's history shows whether the transition happened; `None` if it cannot.
    pub proof: Option<Proof>,
}

/// A change to status `to` with an id above `after` means the transition happened. Without one
/// in a complete history it did not.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proof {
    pub to: String,
    pub after: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outcome {
    pub at: i64,
    /// Branch head the deploy was for.
    pub target: String,
    pub ok: bool,
    pub auto: bool,
    pub message: String,
    /// Jira's history proves that this deploy never started, so the same head may be deployed
    /// automatically once more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retry: bool,
}

/// Persist only compact evidence, never the Jenkins console. A finished numbered
/// build is immutable; the tag is re-resolved in Bitbucket to detect tag movement.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JenkinsEvidence {
    base: String,
    url: String,
    repo: String,
    target: String,
    checked_at: i64,
    tag: Option<String>,
    /// The exact Git ref spelling, distinct from the Jenkins console evidence.
    #[serde(default)]
    resolved_tag: Option<String>,
    commit: Option<String>,
    error: Option<String>,
}

/// Display-only observation of the exact numbered build linked by Jira.
/// Never substitutes for Jira status or repository/environment tag evidence.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkedBuildCheck {
    base: String,
    url: String,
    pub checked_at: i64,
    pub number: u64,
    pub result: Option<String>,
    pub building: Option<bool>,
    pub error: Option<String>,
}

#[derive(Default)]
struct JenkinsReads {
    summaries: HashMap<String, Result<Value, String>>,
    logs: HashMap<String, Result<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Item {
    /// Most recent observation of this task (independent from a complete scan).
    #[serde(default)]
    pub checked_at: Option<i64>,
    /// A failed membership read or deadline left the task evidence stale.
    #[serde(default)]
    pub stale: bool,
    pub env: String,
    pub key: String,
    pub service: String,
    pub summary: String,
    pub status: String,
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub head: Option<String>,
    /// When the current head was first seen (unix seconds).
    pub head_seen_at: Option<i64>,
    /// First head ever seen for this task.
    pub baseline_head: Option<String>,
    pub version: Option<String>,
    pub build_status: Option<String>,
    pub build_url: Option<String>,
    pub build: Build,
    #[serde(default)]
    pub linked_build: Option<LinkedBuildCheck>,
    /// Commit of the deployed version, when the last build succeeded.
    pub deployed: Option<String>,
    #[serde(default)]
    pub verification_required: bool,
    #[serde(default)]
    pub deploy_tag: Option<String>,
    #[serde(default)]
    pub verification_error: Option<String>,
    #[serde(default)]
    pub jenkins_evidence: Option<JenkinsEvidence>,
    pub pending: Vec<Commit>,
    pub pending_count: u32,
    /// More commits are pending than were fetched.
    pub pending_more: bool,
    pub phase: Phase,
    pub attempt: Option<Attempt>,
    pub last: Option<Outcome>,
    /// Historical target captured on successful existing trigger; absent on legacy records.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "intent::deserialize_optional"
    )]
    pub expected_commit_binding: Option<intent::ExpectedCommitBinding>,
    pub error: Option<String>,
}

impl Item {
    fn same_commit(a: &str, b: &str) -> bool {
        let (a, b) = (a.to_lowercase(), b.to_lowercase());
        a.starts_with(&b) || b.starts_with(&a)
    }

    /// The branch head is not what is deployed.
    pub fn needs_deploy(&self) -> bool {
        match (&self.head, &self.deployed) {
            (Some(head), Some(deployed)) => !Self::same_commit(head, deployed),
            (Some(_), None) => true,
            _ => false,
        }
    }

    fn phase(&self) -> Phase {
        if self.error.is_some() {
            Phase::Error
        } else if let Some(attempt) = &self.attempt {
            if attempt.needs_review {
                Phase::Unknown
            } else {
                Phase::Deploying
            }
        } else if self.build == Build::Running {
            // Keep the Jira gate and persisted phase stable, even on downgrade.
            // The UI separately displays the exact linked Jenkins result.
            Phase::Building
        } else if self.build == Build::Success && self.deployed.is_some() && !self.needs_deploy() {
            // A verified successful deployment supersedes an older failed trigger.
            Phase::UpToDate
        } else if self.verification_required
            && self.build == Build::Success
            && (self.deployed.is_none() || self.verification_error.is_some())
        {
            Phase::Unknown
        } else if self.build == Build::Failure
            || self.last.as_ref().is_some_and(|l| {
                !l.ok
                    && !l.retry
                    && self
                        .head
                        .as_deref()
                        .is_some_and(|h| Self::same_commit(h, &l.target))
            })
        {
            Phase::Failed
        } else if self.deployed.is_none() {
            if self.head != self.baseline_head && self.head.is_some() {
                Phase::Pending
            } else {
                Phase::Unknown
            }
        } else if self.needs_deploy() {
            Phase::Pending
        } else {
            Phase::UpToDate
        }
    }

    /// Whether the daemon should deploy this item now (see module docs).
    pub fn auto_deploy_due(&self, now: i64, settle_seconds: u64) -> bool {
        let Some(head) = self.head.as_deref() else {
            return false;
        };
        self.error.is_none()
            && self.verification_error.is_none()
            && (!self.verification_required
                || (self.deployed.is_some() && self.build == Build::Success && !self.pending_more))
            && self.attempt.is_none()
            && self.build != Build::Running
            && self.needs_deploy()
            && (self.deployed.is_some() || self.baseline_head.as_deref() != Some(head))
            && !self
                .last
                .as_ref()
                .is_some_and(|l| !l.retry && Self::same_commit(head, &l.target))
            && self
                .head_seen_at
                .is_some_and(|t| now - t >= settle_seconds as i64)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct State {
    pub checked_at: Option<i64>,
    pub items: Vec<Item>,
    /// Problems of the last check that are not tied to one task.
    #[serde(default)]
    pub errors: Vec<String>,
    /// Tasks the last check did not list, kept for what ted did with them. Never deployed or
    /// shown; a task that is listed again continues from here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unlisted: Vec<Item>,
}

impl State {
    /// What is known about a task, whether or not the last check listed it.
    fn known(&self, env: &str, key: &str) -> Option<&Item> {
        self.items
            .iter()
            .chain(&self.unlisted)
            .find(|i| i.env == env && i.key == key)
    }
}

/// A display-only projection of the typed deploy state shared by HTTP, CLI
/// and MCP. Legacy/unbound rows omit unavailable optional metadata, and the
/// private persisted binding is never returned directly.
pub fn status_projection(config: &crate::config::TedConfig, state: &State, now: i64) -> Value {
    let mut projected = serde_json::json!(state);
    if let Some(state) = projected.as_object_mut() {
        state.remove("unlisted");
    }
    let mut counts = std::collections::BTreeMap::new();
    for item in &state.items {
        *counts.entry((&item.env, &item.key)).or_insert(0usize) += 1;
    }
    if let Some(rows) = projected["items"].as_array_mut() {
        for (row, item) in rows.iter_mut().zip(&state.items) {
            let exact = counts.get(&(&item.env, &item.key)) == Some(&1)
                && item.repo.as_ref().is_some_and(|repo| {
                    config
                        .releases
                        .repos
                        .get(&item.service)
                        .is_none_or(|r| r == repo)
                });
            let (scope, intent) = if exact {
                intent::card_projection(&config.deploy, item, now)
            } else {
                (None, None)
            };
            if let Some(fields) = row.as_object_mut() {
                fields.remove("expected_commit_binding");
                if let Some(scope) = scope {
                    fields.insert("evidence_scope_revision".into(), serde_json::json!(scope));
                }
                if let Some(intent) = intent {
                    fields.insert("expected_intent".into(), serde_json::json!(intent));
                }
            }
        }
    }
    projected
}

/// Something worth a notification.
#[derive(Debug, Clone)]
pub enum Event {
    Deployed {
        env: String,
        key: String,
        service: String,
    },
    Failed {
        env: String,
        key: String,
        service: String,
        message: String,
    },
    /// No result in time and no evidence of one: the user has to look.
    NeedsReview {
        env: String,
        key: String,
        service: String,
        message: String,
    },
}

/// Another ted process (daemon, desktop or CLI) is reading or changing the deploy list.
pub const DEPLOY_BUSY: Busy = Busy(
    "Deploy listesi başka bir ted süreci tarafından kullanılıyor; biraz sonra yeniden deneyin",
);

/// How long a writer waits for another process before answering [`DEPLOY_BUSY`].
const CLAIM_WAIT: Duration = Duration::from_secs(2);

/// Jira may still be working on a transition whose answer was lost. Its history is taken as
/// proof only this many seconds after sending.
const PROOF_DELAY: i64 = 300;

pub const OUTCOME_UNKNOWN: &str = "Önceki deploy'un sonucu bilinmiyor. Jira'yı kontrol edin; bittiyse Deploy ekranından veya `ted deploy resolve` ile kapatın";

/// Read access to `deploy.json`. Changing it needs a [`Claim`].
pub struct Store {
    path: PathBuf,
}

/// The exclusive right, across every ted process, to change `deploy.json` and start deploys.
/// Held for the whole read-observe-write cycle, so no process saves over another's attempt.
pub struct Claim {
    path: PathBuf,
    _lock: FileLock,
}

impl Store {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("deploy.json"),
        }
    }

    /// A missing file is an empty state. An unreadable one is an error: treating it as empty
    /// would forget open attempts and could start the same deploy again.
    pub fn load(&self) -> Result<State> {
        load(&self.path)
    }

    pub async fn claim(&self) -> Result<Claim> {
        let until = tokio::time::Instant::now() + CLAIM_WAIT;
        loop {
            if let Some(lock) = FileLock::try_acquire(&self.path.with_extension("lock"))? {
                return Ok(Claim {
                    path: self.path.clone(),
                    _lock: lock,
                });
            }
            if tokio::time::Instant::now() >= until {
                return Err(DEPLOY_BUSY.into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

impl Claim {
    pub fn load(&self) -> Result<State> {
        load(&self.path)
    }

    /// Replaces the file as a whole, so it survives ted being stopped at any point. The content
    /// is flushed first, which makes a loss in a power cut unlikely, but that is not guaranteed.
    pub fn save(&self, state: &State) -> Result<()> {
        use std::io::Write;
        let tmp = self.path.with_extension("json.tmp");
        let content = serde_json::to_vec_pretty(state)?;
        std::fs::File::create(&tmp)
            .and_then(|mut file| {
                file.write_all(&content)?;
                file.sync_all()
            })
            .with_context(|| format!("Cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("Cannot write {}", self.path.display()))
    }
}

fn load(path: &Path) -> Result<State> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(State::default()),
        Err(err) => return Err(err).with_context(|| format!("Cannot read {}", path.display())),
    };
    serde_json::from_str(&text).with_context(|| {
        format!(
            "Deploy durumu okunamadı: {}. Açık deploy bilgisi kaybolmasın diye işlem yapılmadı; dosyayı düzeltin veya Jira'yı kontrol edip silin",
            path.display()
        )
    })
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn text(value: &Value) -> Option<String> {
    let s = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Object(o) => ["value", "name", "displayName"]
            .iter()
            .find_map(|k| o.get(*k).and_then(Value::as_str))?
            .to_string(),
        _ => return None,
    };
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Branch name and head commit.
struct Branch {
    repo: String,
    name: String,
    head: String,
}

async fn find_branch(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    key: &str,
    known: Option<(&str, &str)>,
) -> Result<Option<Branch>> {
    let pattern = Regex::new(&cfg.branch_pattern.replace("{key}", &regex::escape(key)))?;
    let lookup = |repo: &str, filter: &str| {
        let (project, slug) = split_repo(repo).unwrap_or_default();
        (project.to_string(), slug.to_string(), filter.to_string())
    };
    let mut searches = Vec::new();
    if let Some((repo, branch)) = known {
        searches.push(lookup(repo, branch));
    }
    searches.extend(cfg.repos.iter().map(|r| lookup(r, key)));
    for (project, slug, filter) in searches {
        let data = radar
            .read(ReadRequest::BitbucketBranches {
                project: &project,
                repo: &slug,
                filter: &filter,
            })
            .await?;
        let hit = data["values"].as_array().into_iter().flatten().find(|b| {
            b["displayId"]
                .as_str()
                .is_some_and(|name| pattern.is_match(name))
        });
        if let Some(b) = hit {
            let head = b["latestCommit"]
                .as_str()
                .unwrap_or_default()
                .to_lowercase();
            if head.is_empty() {
                bail!("Branch has no head commit");
            }
            return Ok(Some(Branch {
                repo: format!("{project}/{slug}"),
                name: b["displayId"].as_str().unwrap_or_default().to_string(),
                head,
            }));
        }
    }
    Ok(None)
}

// Restrict URL handling to a configured base, no arbitrary HTTP requests.
fn valid_jenkins_base(base: &str) -> bool {
    let rest = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"));
    rest.is_some_and(|v| {
        !v.is_empty()
            && v.as_bytes()[0].is_ascii_alphanumeric()
            && !v.contains("..")
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_:/".contains(&b))
    })
}

fn valid_tag_part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 240
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn exact_build(base: &str, url: &str) -> Result<(String, u64)> {
    if !valid_jenkins_base(base) {
        bail!("Jenkins adresi ayarlı değil");
    }
    let rest = url
        .trim_end_matches('/')
        .strip_prefix(base.trim_end_matches('/'))
        .and_then(|s| s.strip_prefix("/job/"))
        .context("Build URL ayarlı Jenkins adresinin altında değil")?;
    let (path, number) = rest.rsplit_once('/').context("Build numarası bulunamadı")?;
    let build = number
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .context("Build URL kesin bir numara içermiyor")?;
    let parts: Vec<_> = path.split("/job/").collect();
    if parts.iter().any(|p| !valid_tag_part(p)) {
        bail!("Jenkins job yolu desteklenmiyor");
    }
    Ok((parts.join("/"), build))
}

fn deploy_tag_from_log(log: &str, key: &str, target: &str, repo: &str) -> Result<String> {
    let fields = Regex::new(r"<(branch|repourl|target)>:\s*([^,\s]+)")?;
    let key_prefix = format!("deployto-{}-", key.to_ascii_lowercase());
    let suffix = format!("_{target}");
    let repo = repo.to_ascii_lowercase();
    let mut tags = std::collections::BTreeSet::new();
    for line in log
        .lines()
        .filter(|l| l.contains("DeployMethods.deploy -->"))
    {
        let values: std::collections::HashMap<_, _> = fields
            .captures_iter(line)
            .map(|c| (c.get(1).unwrap().as_str(), c.get(2).unwrap().as_str()))
            .collect();
        let (Some(tag), Some(actual_target), Some(remote)) = (
            values.get("branch"),
            values.get("target"),
            values.get("repourl"),
        ) else {
            continue;
        };
        let remote = remote
            .trim_end_matches('/')
            .trim_end_matches(".git")
            .to_ascii_lowercase();
        let repo_matches =
            remote.ends_with(&format!("/{repo}")) || remote.ends_with(&format!(":{repo}"));
        if *actual_target == target
            && repo_matches
            && valid_tag_part(tag)
            && tag.to_ascii_lowercase().starts_with(&key_prefix)
            && tag.ends_with(&suffix)
        {
            tags.insert((*tag).to_string());
        }
    }
    if tags.len() != 1 {
        let seen = log
            .lines()
            .filter(|l| l.contains("DeployMethods.deploy -->"))
            .count();
        bail!(
            "Jenkins logunda görev ({key}), repo ({repo}) ve ortam ({target}) ile eşleşen tek deploy tag’i bulunamadı: {} eşleşme; logda {seen} 'DeployMethods.deploy -->' satırı var{}",
            tags.len(),
            if seen == 0 {
                " (log biçimi farklı olabilir)"
            } else {
                ""
            }
        );
    }
    Ok(tags.into_iter().next().unwrap())
}

/// Exact numbered build only, with the same URL identity guard as tag evidence.
/// At most one HTTP summary per URL per refresh, shared across environments.
async fn read_jenkins_summary(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    url: &str,
    reads: &mut JenkinsReads,
) -> Result<Value> {
    let stage = radar.progress(crate::output::Channel::Deploy, "Jira build URL doğrulaması");
    let selected = exact_build(&cfg.jenkins_base_url, url);
    if let Some(stage) = stage {
        stage.result(&selected);
    }
    let (job, number) = selected?;
    if !reads.summaries.contains_key(url) {
        let result = async {
            let build = radar
                .read(ReadRequest::JenkinsBuild {
                    job: &job,
                    build: number,
                })
                .await?;
            if build["url"].as_str().map(|s| s.trim_end_matches('/'))
                != Some(url.trim_end_matches('/'))
            {
                bail!("Jenkins build URL, Jira linkiyle eşleşmiyor");
            }
            Ok(build)
        }
        .await
        .map_err(|e: anyhow::Error| e.to_string());
        reads.summaries.insert(url.into(), result);
    }
    reads.summaries[url]
        .clone()
        .map_err(|e| anyhow::anyhow!("{e}"))
}

async fn inspect_running_build(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    item: &mut Item,
    old: Option<&Item>,
    now: i64,
    reads: &mut JenkinsReads,
) {
    let Some(url) = item.build_url.as_deref().map(|v| v.trim_end_matches('/')) else {
        return;
    };
    // Invalid base or non-numbered URL never causes a network request.
    let Ok((_, number)) = exact_build(&cfg.jenkins_base_url, url) else {
        return;
    };
    let base = cfg.jenkins_base_url.trim_end_matches('/');
    if let Some(previous) = old
        .and_then(|i| i.linked_build.as_ref())
        .filter(|b| b.url == url && b.base == base && b.number == number)
        && (previous.building == Some(false)
            && previous.result.is_some()
            && previous.error.is_none()
            || previous.error.is_some()
                && now.saturating_sub(previous.checked_at) < cfg.jenkins_retry_seconds as i64)
    {
        item.linked_build = Some(previous.clone());
        return;
    }
    let stage = radar
        .progress(
            crate::output::Channel::Deploy,
            "Jira/Jenkins build durum karşılaştırması",
        )
        .map(|op| op.for_deploy(&item.key, &item.env));
    let mut check = LinkedBuildCheck {
        base: base.into(),
        url: url.into(),
        checked_at: now,
        number,
        result: None,
        building: None,
        error: None,
    };
    let result = read_jenkins_summary(radar, cfg, url, reads)
        .await
        .and_then(|build| {
            let building = build["building"]
                .as_bool()
                .context("Jenkins build durumu geçersiz")?;
            let result = build["result"].as_str().filter(|r| {
                matches!(
                    *r,
                    "SUCCESS" | "FAILURE" | "UNSTABLE" | "ABORTED" | "NOT_BUILT"
                )
            });
            if !building && result.is_none() {
                bail!("Jenkins tamamlanmış build sonucu doğrulanamadı");
            }
            Ok((building, result.map(str::to_owned)))
        });
    if let Some(stage) = stage {
        match &result {
            Ok((false, Some(_))) => stage.finish(
                crate::output::Status::Waiting,
                Some("Jenkins linkindeki build tamamlandı; Jira hâlâ çalışıyor bildiriyor"),
            ),
            _ => stage.result(&result),
        }
    }
    match result {
        Ok((building, result)) => {
            check.building = Some(building);
            check.result = result;
        }
        Err(err) => check.error = Some(err.to_string()),
    }
    item.linked_build = Some(check);
}

async fn read_jenkins_log(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    url: &str,
    reads: &mut JenkinsReads,
) -> Result<String> {
    let (job, number) = exact_build(&cfg.jenkins_base_url, url)?;
    let build = read_jenkins_summary(radar, cfg, url, reads)
        .await
        .map_err(|e| anyhow::anyhow!("Jenkins build bilgisi okunamadı: {e:#}"))?;
    let stage = radar.progress(
        crate::output::Channel::Deploy,
        "Jenkins build başarı ve URL eşleşmesi",
    );
    if build["result"] != "SUCCESS" || build["building"] != false {
        if let Some(stage) = stage {
            stage.finish(
                crate::output::Status::Error,
                Some("Build tamamlanmış SUCCESS değil"),
            );
        }
        bail!("Jira linkindeki build başarılı ve tamamlanmış olarak doğrulanmadı");
    }
    if let Some(stage) = stage {
        stage.finish(crate::output::Status::Success, None);
    }
    let log = radar
        .read(ReadRequest::JenkinsLog {
            job: &job,
            build: number,
            lines: 2_000_000,
        })
        .await
        .map_err(|e| anyhow::anyhow!("Jenkins build logu okunamadı: {e:#}"))?;
    // Keep only the deploy lines: the console can be huge and is not stored.
    Ok(log["log"]
        .as_str()
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains("DeployMethods.deploy -->"))
        .collect::<Vec<_>>()
        .join("\n"))
}

async fn resolve_tag(radar: &RadarBridge<'_>, repo: &str, tag: &str) -> Result<String> {
    let (project, slug) = split_repo(repo).context("Geçersiz repo")?;
    let reference = format!("refs/tags/{tag}");
    let data = radar
        .read(ReadRequest::BitbucketCommits {
            project,
            repo: slug,
            reference: &reference,
            limit: 1,
        })
        .await
        .map_err(|e| {
            anyhow::anyhow!("Deploy tag’i Bitbucket’ta commit’e çözülemedi ({reference}): {e:#}")
        })?;
    let id = data["values"][0]["id"]
        .as_str()
        .filter(|v| v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("Deploy tag’inin tam Git commit’i bulunamadı")?;
    Ok(id.to_ascii_lowercase())
}

/// Some deployment jobs print the stage as `pretest` even though the Git
/// tag was created with `PRETEST`. Git refs are case sensitive. Try only the
/// known stage-token spelling, never case-fold the whole tag or pick a
/// similarly named ref. The original spelling always takes priority.
async fn resolve_jenkins_tag<F, Fut>(
    tag: &str,
    target: &str,
    mut resolve: F,
) -> Result<(String, String)>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<String>>,
{
    match resolve(tag.to_owned()).await {
        Ok(commit) => Ok((tag.to_owned(), commit)),
        Err(error) => {
            let not_found = format!("Exact Bitbucket tag not found in repository: refs/tags/{tag}");
            // Do not retry on authorization, networking, malformed evidence,
            // stale responses or an arbitrary 404. Radar has explicitly
            // exhausted the exact tag lookup in this repository.
            if !error.to_string().trim_end().ends_with(&not_found) {
                return Err(error);
            }
            let suffix = format!("-pretest_{target}");
            let Some(prefix) = tag.strip_suffix(&suffix) else {
                return Err(error);
            };
            if !prefix.starts_with("deployto-") || !valid_tag_part(tag) {
                return Err(error);
            }
            let canonical = format!("{prefix}-PRETEST_{target}");
            let commit = resolve(canonical.clone()).await.with_context(|| {
                format!("Jenkins tag {tag} bulunamadı; Git yazımı {canonical} da doğrulanamadı")
            })?;
            Ok((canonical, commit))
        }
    }
}

async fn verify_jenkins_tag(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    item: &mut Item,
    now: i64,
    jenkins_reads: &mut JenkinsReads,
) -> Result<(String, String)> {
    let full_hash = |v: &str| v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit());
    if !item.head.as_deref().is_some_and(full_hash) {
        bail!("Branch HEAD tam Git commit’i değil");
    }
    let url = item
        .build_url
        .as_deref()
        .context("Jira build URL bilgisi yok")?
        .trim_end_matches('/')
        .to_string();
    let repo = item.repo.clone().context("Servis repo bilgisi yok")?;
    let env = cfg
        .environment(&item.env)
        .context("Deploy ortamı bulunamadı")?;
    let target = if env.jenkins_target.is_empty() {
        &env.name
    } else {
        &env.jenkins_target
    }
    .clone();
    let base = cfg.jenkins_base_url.trim_end_matches('/').to_string();
    // Validate even cached evidence against the current settings.
    exact_build(&base, &url)?;
    let mut evidence = item
        .jenkins_evidence
        .take()
        .filter(|e| e.base == base && e.url == url && e.repo == repo && e.target == target)
        .unwrap_or(JenkinsEvidence {
            base,
            url: url.clone(),
            repo: repo.clone(),
            target: target.clone(),
            checked_at: 0,
            tag: None,
            resolved_tag: None,
            commit: None,
            error: None,
        });
    if evidence.tag.is_none() {
        if evidence.error.is_some()
            && now.saturating_sub(evidence.checked_at) < cfg.jenkins_retry_seconds as i64
        {
            if let Some(stage) = radar.progress(
                crate::output::Channel::Deploy,
                "Jenkins kanıtı tekrar deneme",
            ) {
                stage.finish(
                    crate::output::Status::Waiting,
                    Some("Hata sonrası ayarlı geri çekilme süresi bekleniyor"),
                );
            }
            let message = evidence.error.clone().unwrap_or_default();
            item.jenkins_evidence = Some(evidence);
            bail!("{message} (Jenkins tekrar kontrolü beklemede)");
        }
        evidence.checked_at = now;
        if !jenkins_reads.logs.contains_key(&url) {
            let result = read_jenkins_log(radar, cfg, &url, jenkins_reads)
                .await
                .map_err(|err| err.to_string());
            jenkins_reads.logs.insert(url.clone(), result);
        }
        let stage = radar.progress(
            crate::output::Channel::Deploy,
            "Logdan görev/repo/ortam deploy tag eşleştirmesi",
        );
        let tag_result = match &jenkins_reads.logs[&url] {
            Ok(log) => deploy_tag_from_log(log, &item.key, &target, &repo),
            Err(error) => Err(anyhow::anyhow!("{error}")),
        };
        if let Some(stage) = stage {
            stage.result(&tag_result);
        }
        match tag_result {
            Ok(tag) => {
                evidence.tag = Some(tag);
                evidence.error = None;
            }
            Err(err) => {
                evidence.error = Some(err.to_string());
                item.jenkins_evidence = Some(evidence);
                return Err(err);
            }
        }
    }
    let tag = evidence.tag.clone().context("Jenkins tag bilgisi yok")?;
    let stage = radar.progress(
        crate::output::Channel::Deploy,
        "Deploy tag gerçek Git commit çözümleme",
    );
    let resolved = resolve_jenkins_tag(&tag, &target, |candidate| {
        let repo = &repo;
        async move { resolve_tag(radar, repo, &candidate).await }
    })
    .await;
    if let Some(stage) = stage {
        stage.result(&resolved);
    }
    match resolved {
        Ok((canonical, commit)) => {
            if evidence.commit.as_ref().is_some_and(|old| old != &commit)
                || evidence
                    .resolved_tag
                    .as_ref()
                    .is_some_and(|old| old != &canonical)
            {
                item.jenkins_evidence = Some(evidence);
                bail!("Deploy tag’i önceki doğrulamadan sonra değişti; otomatik deploy engellendi");
            }
            evidence.resolved_tag = Some(canonical.clone());
            evidence.commit = Some(commit.clone());
            item.jenkins_evidence = Some(evidence);
            Ok((canonical, commit))
        }
        Err(err) => {
            item.jenkins_evidence = Some(evidence);
            Err(err)
        }
    }
}

async fn pending_commits(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    item: &mut Item,
) -> Result<()> {
    item.pending.clear();
    item.pending_count = 0;
    item.pending_more = false;
    let (Some(repo), Some(branch), Some(deployed)) = (&item.repo, &item.branch, &item.deployed)
    else {
        return Ok(());
    };
    if !item.needs_deploy() {
        return Ok(());
    }
    let (project, slug) = split_repo(repo).context("Invalid repository")?;
    let data = radar
        .read(ReadRequest::BitbucketCommits {
            project,
            repo: slug,
            reference: branch,
            limit: cfg.max_commits,
        })
        .await?;
    let mut found = false;
    for c in data["values"].as_array().into_iter().flatten() {
        let id = c["id"].as_str().unwrap_or_default();
        if Item::same_commit(id, deployed) {
            found = true;
            break;
        }
        item.pending.push(Commit {
            id: id.to_string(),
            author: text(&c["author"]["displayName"])
                .or_else(|| text(&c["author"]["name"]))
                .unwrap_or_default(),
            time: c["authorTimestamp"].as_i64().unwrap_or(0),
            message: c["message"]
                .as_str()
                .unwrap_or_default()
                .lines()
                .next()
                .unwrap_or_default()
                .to_string(),
        });
    }
    item.pending_count = item.pending.len() as u32;
    item.pending_more = !found;
    if item.verification_required && !found {
        // A tag can point to a rewritten/diverged history, or be older than
        // our page limit. Do not display an invented pending-commit count.
        item.pending.clear();
        item.pending_count = 0;
        item.verification_error = Some("Deploy commit’i okunan branch geçmişinde bulunamadı; commit farkı ve otomatik deploy doğrulanmadı".into());
    }
    Ok(())
}

/// Resolve Jenkins only from configuration, never a Jira-provided host.
async fn resolve_jenkins_config(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    errors: &mut Vec<String>,
) -> DeployConfig {
    // Resolve once per scan from the configured Radar profile, not from a
    // Jira-provided host. A missing/invalid endpoint fails closed before reads.
    let mut resolved = cfg.clone();
    if cfg.commit_source == CommitSource::JenkinsTag && cfg.jenkins_base_url.is_empty() {
        match radar.jenkins_endpoint().await {
            Ok(base) if valid_jenkins_base(&base) => resolved.jenkins_base_url = base,
            Ok(base) => errors.push(format!("Radar'ın Jenkins adresi geçersiz ({base}); Jenkins sorgusu yapılmadı.")),
            Err(err) => errors.push(format!("Radar aktif profilinde Jenkins ana adresi alınamadı: {err:#}; Jenkins sorgusu yapılmadı.")),
        }
    }
    resolved
}

/// Remove only a top-level ORDER BY suffix. JQL strings, escapes and nested
/// expressions must not be altered when intersecting a configured environment
/// with one exact task key. A malformed predicate fails closed.
fn task_jql(jql: &str, key: &str) -> Result<String> {
    if key.len() > 80 || !crate::radar_bridge::valid_issue_key(key) {
        bail!("Invalid Jira issue key");
    }
    let bytes = jql.as_bytes();
    let mut depth = 0usize;
    let mut quote = None;
    let mut i = 0;
    let mut order = bytes.len();
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(q) = quote {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
        } else {
            match c {
                b'\'' | b'"' => quote = Some(c),
                b'(' => depth += 1,
                b')' => {
                    depth = depth.checked_sub(1).context("Invalid environment JQL")?;
                }
                _ => {}
            }
            if depth == 0
                && quote.is_none()
                && (i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b')')
                && bytes
                    .get(i..i + 5)
                    .is_some_and(|b| b.eq_ignore_ascii_case(b"ORDER"))
                && bytes.get(i + 5).is_some_and(u8::is_ascii_whitespace)
            {
                let mut next = i + 5;
                while bytes.get(next).is_some_and(u8::is_ascii_whitespace) {
                    next += 1;
                }
                if bytes
                    .get(next..next + 2)
                    .is_some_and(|b| b.eq_ignore_ascii_case(b"BY"))
                    && bytes.get(next + 2).is_some_and(u8::is_ascii_whitespace)
                {
                    order = i;
                    break;
                }
            }
        }
        i += 1;
    }
    if quote.is_some() || depth != 0 {
        bail!("Invalid environment JQL");
    }
    let predicate = jql[..order].trim();
    // ORDER BY alone is a valid all-issues query. Otherwise keep the complete
    // configured predicate parenthesized; OR cannot escape the key restriction.
    if predicate.is_empty() {
        if order == bytes.len() {
            bail!("Invalid environment JQL");
        }
        Ok(format!("key = \"{key}\""))
    } else {
        Ok(format!("({predicate}) AND key = \"{key}\""))
    }
}

pub fn validate_task(cfg: &DeployConfig, env: &str, key: &str) -> Result<()> {
    if !cfg.enabled {
        bail!("Deploy tracking is off: set [deploy] enabled = true");
    }
    let environment = cfg.environment(env).context("Unknown deploy environment")?;
    task_jql(&environment.jql, key)?;
    Ok(())
}

/// One fresh, configuration-scoped read. The Jira search must prove that the
/// exact task still belongs to this environment, before any branch/build read.
/// No notifications, deploy triggers or state-file writes.
pub async fn read_task_status(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    previous: &State,
    env: &str,
    key: &str,
    now: i64,
) -> Result<State> {
    validate_task(cfg, env, key)?;
    // Bound the entire task observation, rather than multiplying Radar's
    // individual request timeout by the configured repository count.
    match tokio::time::timeout(
        Duration::from_secs(30),
        read_task_status_inner(radar, cfg, previous, env, key, now),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => Ok(stale_task_status(
            previous,
            env,
            key,
            now,
            vec![format!(
                "{env} / {key}: Görev kontrolü 30 saniyelik süre sınırını aştı."
            )],
        )),
    }
}

fn stale_task_status(
    previous: &State,
    env: &str,
    key: &str,
    now: i64,
    errors: Vec<String>,
) -> State {
    let items = previous
        .known(env, key)
        .map(|old| {
            // Keep history and lifecycle; never allow old evidence to authorize a
            // deployment. checked_at still records the last successful observation.
            let mut stale = old.clone();
            stale.stale = true;
            stale.expected_commit_binding = None;
            stale.error = Some(format!(
                "Görev yeniden doğrulanamadı; durum eski: {}",
                errors.join("; ")
            ));
            stale.linked_build = None;
            stale.head = None;
            stale.deployed = None;
            stale.deploy_tag = None;
            stale.pending.clear();
            stale.pending_count = 0;
            stale.pending_more = false;
            stale.phase = Phase::Error;
            stale
        })
        .into_iter()
        .collect();
    State {
        checked_at: Some(now),
        items,
        errors,
        unlisted: Vec::new(),
    }
}

async fn read_task_status_inner(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    previous: &State,
    env: &str,
    key: &str,
    now: i64,
) -> Result<State> {
    let environment = cfg.environment(env).context("Unknown deploy environment")?;
    let jql = task_jql(&environment.jql, key)?;
    let fields = cfg.fields();
    let old = previous.known(env, key);
    let mut state = State {
        checked_at: Some(now),
        ..State::default()
    };
    let found = radar
        .read(ReadRequest::JiraSearch {
            jql: &jql,
            fields: &fields,
            // One exact key; a second row signals an invalid response.
            limit: 2,
        })
        .await;
    let issue = match found {
        Ok(data) => match data["issues"].as_array().map(Vec::as_slice) {
            Some([issue])
                if issue["key"].as_str() == Some(key)
                    && issue["fields"].is_object()
                    && data
                        .get("total")
                        .is_none_or(|total| total.as_u64() == Some(1)) =>
            {
                Some(issue.clone())
            }
            Some([]) => {
                state.errors.push(format!(
                    "{env} / {key}: Görev bu ortamın ayarlı Jira sorgusunda bulunamadı."
                ));
                None
            }
            _ => {
                state.errors.push(format!(
                    "{env} / {key}: Jira tek ve birebir eşleşen görev döndürmedi."
                ));
                None
            }
        },
        Err(err) => {
            state
                .errors
                .push(format!("{env} / {key}: Jira araması başarısız: {err:#}"));
            None
        }
    };
    if let Some(issue) = issue {
        let resolved = resolve_jenkins_config(radar, cfg, &mut state.errors).await;
        let item = observe(
            radar,
            &resolved,
            env,
            key,
            &issue["fields"],
            old,
            now,
            None,
            &mut JenkinsReads::default(),
        )
        .await;
        state.items.push(item);
    } else {
        return Ok(stale_task_status(previous, env, key, now, state.errors));
    }
    Ok(state)
}

/// Apply only the selected row under the existing daemon deploy lock; do not
/// make other observations appear fresh or postpone a scheduled full scan.
pub fn apply_task_status(previous: &mut State, checked: &State) {
    for item in &checked.items {
        if let Some(old) = previous
            .items
            .iter_mut()
            .find(|i| i.env == item.env && i.key == item.key)
        {
            *old = item.clone();
        } else {
            previous.items.push(item.clone());
        }
        previous
            .unlisted
            .retain(|i| i.env != item.env || i.key != item.key);
    }
}

/// Reads Jira and Bitbucket and returns the new state plus notification events.
/// Never changes anything outside ted.
pub async fn refresh(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    previous: &State,
    now: i64,
) -> (State, Vec<Event>) {
    let mut state = State {
        checked_at: Some(now),
        ..State::default()
    };
    let mut events = Vec::new();
    let resolved = resolve_jenkins_config(radar, cfg, &mut state.errors).await;
    let cfg = &resolved;
    let fields = cfg.fields();
    // Temporary per-refresh cache: a shared successful build's console is read
    // once even when multiple tasks/environments refer to it. Never persisted.
    let mut jenkins_reads = JenkinsReads::default();
    for env in &cfg.environments {
        let found = radar
            .read(ReadRequest::JiraSearch {
                jql: &env.jql,
                fields: &fields,
                limit: 100,
            })
            .await;
        let found = found.and_then(|data| {
            let issues = data["issues"]
                .as_array()
                .context("Yanıtta görev listesi yok")?;
            if data["total"]
                .as_u64()
                .is_some_and(|total| total > issues.len() as u64)
            {
                state.errors.push(format!(
                    "{}: Jira {} görevin yalnız {} tanesini döndürdü; kalanlar izlenmiyor",
                    env.name,
                    data["total"],
                    issues.len()
                ));
            }
            Ok(issues.clone())
        });
        let issues = match found {
            Ok(issues) => issues,
            Err(err) => {
                state
                    .errors
                    .push(format!("{}: Jira araması başarısız: {err:#}", env.name));
                state.items.extend(
                    previous
                        .items
                        .iter()
                        .filter(|i| i.env == env.name)
                        .cloned()
                        .map(|mut i| {
                            // Stale rows must never trigger a deployment.
                            i.error = Some("Jira yenilenemedi; durum eski".into());
                            i.expected_commit_binding = None;
                            i.linked_build = None;
                            if cfg.commit_source == CommitSource::JenkinsTag {
                                i.verification_required = true;
                                i.deploy_tag = None;
                                i.deployed = None;
                                i.pending.clear();
                                i.pending_count = 0;
                                i.pending_more = false;
                            }
                            i.phase = Phase::Error;
                            i
                        }),
                );
                continue;
            }
        };
        for issue in issues {
            let Some(key) = issue["key"].as_str() else {
                continue;
            };
            let old = previous.known(&env.name, key);
            let item = observe(
                radar,
                cfg,
                &env.name,
                key,
                &issue["fields"],
                old,
                now,
                Some(&mut events),
                &mut jenkins_reads,
            )
            .await;
            state.items.push(item);
        }
    }
    for old in previous.items.iter().chain(&previous.unlisted) {
        if state.known(&old.env, &old.key).is_some() {
            continue;
        }
        if old.attempt.is_some() && cfg.environment(&old.env).is_some() {
            // Often our own transition took the task out of the query. Follow it by its key.
            let item = follow_unlisted(radar, cfg, old, now, &mut events, &mut jenkins_reads).await;
            if item.attempt.is_some() {
                state.items.push(item);
            } else {
                state.unlisted.push(item);
            }
        } else if old.attempt.is_some() || old.last.is_some() {
            state.unlisted.push(old.clone());
        }
    }
    (state, events)
}

/// Checks a task with an open deploy that its environment's query no longer returns. The error
/// it carries while the deploy is open keeps it from being deployed.
async fn follow_unlisted(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    old: &Item,
    now: i64,
    events: &mut Vec<Event>,
    jenkins_reads: &mut JenkinsReads,
) -> Item {
    let found = radar
        .read(ReadRequest::JiraSearch {
            jql: &format!("key = \"{}\"", old.key),
            fields: &cfg.fields(),
            limit: 2,
        })
        .await;
    let issue = found.ok().and_then(|data| match data["issues"].as_array() {
        Some(issues) if issues.len() == 1 && issues[0]["key"] == *old.key => {
            Some(issues[0]["fields"].clone())
        }
        _ => None,
    });
    let mut item = match &issue {
        Some(fields) => {
            observe(
                radar,
                cfg,
                &old.env,
                &old.key,
                fields,
                Some(old),
                now,
                Some(events),
                jenkins_reads,
            )
            .await
        }
        None => {
            let mut item = old.clone();
            settle_attempt(cfg, &mut item, now, events);
            item
        }
    };
    if item.attempt.is_some() {
        item.error = Some(
            if issue.is_some() {
                "Görev artık ortamın Jira sorgusunda yok; açık deploy'un sonucu izleniyor"
            } else {
                "Görev Jira'dan okunamadı; açık deploy'un sonucu bilinmiyor"
            }
            .into(),
        );
        item.expected_commit_binding = None;
        item.phase = item.phase();
    }
    item
}

/// Fresh configuration-scoped status only. No trigger, save or notifications.
pub async fn read_status(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    previous: &State,
) -> Result<State> {
    if !cfg.enabled {
        bail!("Deploy tracking is off: set [deploy] enabled = true");
    }
    let (state, _) = refresh(radar, cfg, previous, now()).await;
    Ok(state)
}

#[allow(clippy::too_many_arguments)]
async fn observe(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    env: &str,
    key: &str,
    f: &Value,
    old: Option<&Item>,
    now: i64,
    events: Option<&mut Vec<Event>>,
    jenkins_reads: &mut JenkinsReads,
) -> Item {
    let summary = text(&f["summary"]).unwrap_or_default();
    let mut item = Item {
        checked_at: Some(now),
        env: env.to_string(),
        key: key.to_string(),
        service: cfg.service(&summary),
        summary,
        status: text(&f["status"]).unwrap_or_default(),
        version: text(&f[&cfg.version_field]),
        build_status: text(&f[&cfg.build_status_field]),
        build_url: (!cfg.build_url_field.is_empty())
            .then(|| text(&f[&cfg.build_url_field]))
            .flatten(),
        attempt: old.and_then(|o| o.attempt.clone()),
        last: old.and_then(|o| o.last.clone()),
        expected_commit_binding: old
            .filter(|o| !o.stale && o.error.is_none())
            .and_then(|o| o.expected_commit_binding.clone()),
        baseline_head: old.and_then(|o| o.baseline_head.clone()),
        verification_required: cfg.commit_source == CommitSource::JenkinsTag,
        jenkins_evidence: old.and_then(|o| o.jenkins_evidence.clone()),
        ..Item::default()
    };
    item.build = cfg.build_state(item.build_status.as_deref());
    if item.verification_required && item.build == Build::Running {
        inspect_running_build(radar, cfg, &mut item, old, now, jenkins_reads).await;
    }
    if item.build == Build::Success && !item.verification_required {
        item.deployed = item.version.as_deref().and_then(|v| cfg.version_commit(v));
    }
    let known = old.and_then(|o| Some((o.repo.as_deref()?, o.branch.as_deref()?)));
    let stage = radar
        .progress(
            crate::output::Channel::Deploy,
            "Deployment epic branch eşleştirme",
        )
        .map(|op| op.for_deploy(key, env));
    let branch_result = find_branch(radar, cfg, key, known).await;
    if let Some(stage) = stage {
        stage.finish(
            if matches!(branch_result, Ok(Some(_))) {
                crate::output::Status::Success
            } else {
                crate::output::Status::Error
            },
            if matches!(branch_result, Ok(None)) {
                Some("Ayarlı repolarda eşleşen branch yok")
            } else {
                None
            },
        );
    }
    match branch_result {
        Ok(Some(branch)) => {
            item.head_seen_at = match old {
                Some(o) if o.head.as_deref() == Some(branch.head.as_str()) => o.head_seen_at,
                _ => Some(now),
            };
            if item.baseline_head.is_none() {
                item.baseline_head = Some(branch.head.clone());
            }
            item.repo = Some(branch.repo);
            item.branch = Some(branch.name);
            item.head = Some(branch.head);
        }
        Ok(None) => {
            item.error = Some(format!(
                "Ayarlı repolarda branch bulunamadı ({})",
                cfg.branch_pattern.replace("{key}", key)
            ));
        }
        Err(err) => item.error = Some(format!("Branch okunamadı: {err:#}")),
    }
    if item.error.is_none() && item.verification_required && item.build == Build::Success {
        let stage = radar
            .progress(
                crate::output::Channel::Deploy,
                "Jenkins tag kanıtı doğrulama",
            )
            .map(|op| op.for_deploy(key, env));
        let result = verify_jenkins_tag(radar, cfg, &mut item, now, jenkins_reads).await;
        if let Some(stage) = stage {
            stage.result(&result);
        }
        match result {
            Ok((tag, commit)) => {
                item.deploy_tag = Some(tag);
                item.deployed = Some(commit);
            }
            Err(err) => item.verification_error = Some(format!("{err}")),
        }
    }
    if item.error.is_none() {
        let stage = radar
            .progress(
                crate::output::Channel::Deploy,
                "Canlı commit ve branch HEAD farkı",
            )
            .map(|op| op.for_deploy(key, env));
        let result = pending_commits(radar, cfg, &mut item).await;
        if let Some(stage) = stage {
            let ok = result.is_ok() && item.verification_error.is_none();
            stage.finish(
                if ok {
                    crate::output::Status::Success
                } else {
                    crate::output::Status::Error
                },
                if ok {
                    None
                } else {
                    Some("Commit farkı doğrulanamadı")
                },
            );
        }
        if let Err(err) = result {
            item.error = Some(format!("Commitler okunamadı: {err:#}"));
        }
    }
    if let Some(events) = events {
        check_history(radar, &mut item, now, events).await;
        settle_attempt(cfg, &mut item, now, events);
    } else if item.build == Build::Running
        && let Some(attempt) = &mut item.attempt
    {
        // Preserve running evidence, but leave terminal settlement and its
        // notification to the full scheduler. A scoped read never consumes it.
        attempt.saw_running = true;
    }
    if item
        .expected_commit_binding
        .as_ref()
        .is_some_and(|b| !b.retained(cfg, &item, now))
    {
        item.expected_commit_binding = None;
    }
    item.phase = item.phase();
    item
}

/// Finds out from Jira's history what became of a transition whose answer was lost.
async fn check_history(
    radar: &RadarBridge<'_>,
    item: &mut Item,
    now: i64,
    events: &mut Vec<Event>,
) {
    let Some(attempt) = item.attempt.as_mut().filter(|a| a.unconfirmed) else {
        return;
    };
    let Some((sent, proof)) = attempt
        .sent
        .as_ref()
        .and_then(|s| Some((s, s.proof.as_ref()?)))
        .filter(|(s, _)| now - s.at >= PROOF_DELAY)
    else {
        return;
    };
    // Unreadable or incomplete proves nothing; the next check tries again.
    let Ok(history) = radar
        .read(ReadRequest::JiraStatusHistory { key: &item.key })
        .await
    else {
        return;
    };
    if history["complete"] != true || history["last_id"].as_u64() < Some(proof.after) {
        return;
    }
    let happened = history["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|c| {
            c["id"].as_u64() > Some(proof.after) && c["to"].as_str() == Some(proof.to.as_str())
        });
    if happened && !sent.reset {
        attempt.unconfirmed = false;
        return;
    }
    // The deploy transition is not in Jira, or ted stopped before sending it.
    let retry = attempt.auto
        && !item
            .last
            .as_ref()
            .is_some_and(|l| l.retry && Item::same_commit(&l.target, &attempt.target));
    close_attempt(
        item,
        now,
        false,
        retry,
        format!(
            "Jira geçmişine göre deploy hiç başlamadı{}",
            if retry {
                "; bir kez daha denenecek"
            } else {
                ""
            }
        ),
        events,
    );
}

/// Ends the open attempt. Only evidence or the user's own decision may lead here.
fn close_attempt(
    item: &mut Item,
    now: i64,
    ok: bool,
    retry: bool,
    message: String,
    events: &mut Vec<Event>,
) {
    let Some(attempt) = item.attempt.take() else {
        return;
    };
    let (env, key, service) = (item.env.clone(), item.key.clone(), item.service.clone());
    if ok {
        events.push(Event::Deployed { env, key, service });
    } else if !retry {
        events.push(Event::Failed {
            env,
            key,
            service,
            message: message.clone(),
        });
    }
    item.last = Some(Outcome {
        at: now,
        target: attempt.target,
        ok,
        auto: attempt.auto,
        message,
        retry,
    });
}

/// The user looked in Jira and says that an overdue deploy is over.
pub fn resolve(state: &mut State, env: &str, key: &str, now: i64) -> Result<()> {
    let item = state
        .items
        .iter_mut()
        .find(|i| i.env == env && i.key == key)
        .with_context(|| format!("{key} is not a deploy task of {env}"))?;
    if !item.attempt.as_ref().is_some_and(|a| a.needs_review) {
        bail!("Bu görevde sonucu elle kapatılacak bir deploy yok");
    }
    close_attempt(
        item,
        now,
        false,
        false,
        "Sonuç doğrulanamadı; deploy elle kapatıldı".into(),
        &mut Vec::new(),
    );
    item.phase = item.phase();
    Ok(())
}

/// Resolves a deploy ted started, from what Jira reports now. Time alone never ends it.
fn settle_attempt(cfg: &DeployConfig, item: &mut Item, now: i64, events: &mut Vec<Event>) {
    let (version, build, build_url) = (&item.version, item.build, &item.build_url);
    let Some(attempt) = item.attempt.as_mut() else {
        return;
    };
    if build == Build::Running {
        attempt.saw_running = true;
    }
    let new_result =
        *version != attempt.previous_version || *build_url != attempt.previous_build_url;
    let new_build = attempt.saw_running || new_result || build != attempt.previous_build;
    let overdue = now - attempt.at > cfg.attempt_timeout_minutes as i64 * 60;
    // While the history can still tell whether our transition happened, a failed build may be
    // someone else's.
    let started = !attempt.unconfirmed || attempt.sent.as_ref().is_none_or(|s| s.proof.is_none());
    let linked_failure = item.linked_build.as_ref().and_then(|b| {
        (b.error.is_none() && b.building == Some(false))
            .then_some(b.result.as_deref()?)
            .filter(|r| matches!(*r, "FAILURE" | "ABORTED" | "NOT_BUILT"))
    });
    let outcome = if build == Build::Success
        && (!item.verification_required || *build_url != attempt.previous_build_url)
        && item
            .deployed
            .as_deref()
            .is_some_and(|d| Item::same_commit(d, &attempt.target))
    {
        Some((true, "Deploy tamamlandı".to_string()))
    } else if build == Build::Failure && new_build && started {
        Some((
            false,
            format!(
                "Build başarısız: {}",
                item.build_status.as_deref().unwrap_or("?")
            ),
        ))
    } else if overdue && !attempt.unconfirmed {
        // Jira did not name our commit in time. A newer finished build still tells the result.
        match (&item.deployed, linked_failure) {
            (Some(deployed), _)
                if build == Build::Success
                    && new_result
                    && item.error.is_none()
                    && item.verification_error.is_none() =>
            {
                Some((
                    false,
                    format!(
                        "Build bitti ama başka bir commit yayında: {}",
                        deployed.chars().take(10).collect::<String>()
                    ),
                ))
            }
            (_, Some(result)) if *build_url != attempt.previous_build_url => {
                Some((false, format!("Jenkins build sonucu: {result}")))
            }
            _ => None,
        }
    } else {
        None
    };
    if let Some((ok, message)) = outcome {
        close_attempt(item, now, ok, false, message, events);
    } else if overdue && !attempt.needs_review {
        attempt.needs_review = true;
        events.push(Event::NeedsReview {
            env: item.env.clone(),
            key: item.key.clone(),
            service: item.service.clone(),
            message: format!(
                "{} dakikada sonuç kanıtı bulunamadı. Jira'yı kontrol edin; deploy bittiyse Deploy ekranından kapatın. O zamana kadar yeni deploy başlatılmaz.",
                cfg.attempt_timeout_minutes
            ),
        });
    }
}

/// Starts a deploy of `state.items[index]` through the configured Jira transitions.
///
/// Every transition is on disk before it is sent. If ted stops or gets no answer after that, the
/// next check finds an open attempt and looks for its result instead of deploying again.
pub async fn trigger(
    radar: &RadarBridge<'_>,
    cfg: &DeployConfig,
    claim: &Claim,
    state: &mut State,
    index: usize,
    auto: bool,
    now: i64,
) -> Result<String> {
    let item = state.items.get_mut(index).context("Unknown deploy item")?;
    let env = cfg
        .environment(&item.env)
        .with_context(|| format!("Unknown deploy environment {}", item.env))?;
    let head = item.head.clone().context("Branch head is unknown")?;
    if let Some(attempt) = &item.attempt {
        bail!(if attempt.needs_review {
            OUTCOME_UNKNOWN
        } else {
            "Bu görev için deploy zaten sürüyor"
        });
    }
    if cfg.commit_source == CommitSource::JenkinsTag
        && (!item.verification_required || item.error.is_some() || item.build == Build::Running)
    {
        bail!("Deploy durumu güncel değil veya build sürüyor; önce listeyi yenileyin");
    }
    if auto
        && cfg.commit_source == CommitSource::JenkinsTag
        && (item.deployed.is_none()
            || item.verification_error.is_some()
            || item.build != Build::Success
            || item.error.is_some()
            || item.pending_more
            || !item.needs_deploy())
    {
        bail!("Deploy kaynağı doğrulanmadı veya branch zaten güncel; otomatik deploy engellendi");
    }
    let key = item.key.clone();
    item.expected_commit_binding = None;
    item.attempt = Some(Attempt {
        target: head.clone(),
        at: now,
        previous_version: item.version.clone(),
        previous_build: item.build,
        previous_build_url: item.build_url.clone(),
        auto,
        unconfirmed: true,
        ..Attempt::default()
    });
    item.phase = Phase::Deploying;
    let mut sender = Sender {
        radar,
        claim,
        state,
        index,
        key: &key,
        started: std::time::Instant::now(),
    };
    let result = sender.run_transitions(cfg, env).await;
    let item = &mut state.items[index];
    let result = match result {
        Ok(name) => {
            item.expected_commit_binding =
                intent::ExpectedCommitBinding::accepted(cfg, item, &head, now);
            if let Some(attempt) = &mut item.attempt {
                attempt.unconfirmed = false;
            }
            Ok(format!(
                "{} {}: \"{name}\" tetiklendi ({} @ {})",
                item.env,
                item.key,
                item.branch.as_deref().unwrap_or("?"),
                &head[..head.len().min(10)]
            ))
        }
        // The attempt stays open: Jira decides the result, and nothing repeats the deploy.
        Err(TransitionError::Unanswered(err)) => Err(err.context(
            "Deploy geçişinin sonucu alınamadı; başlamış olabilir, Jira'dan takip ediliyor",
        )),
        Err(TransitionError::NotStarted(err)) => {
            item.attempt = None;
            item.last = Some(Outcome {
                at: now,
                target: head,
                ok: false,
                auto,
                message: format!("Deploy başlatılamadı: {err:#}"),
                retry: false,
            });
            item.phase = Phase::Failed;
            Err(err)
        }
    };
    // On failure here the file still holds the unconfirmed attempt, which blocks a repeat.
    claim.save(state)?;
    result
}

enum TransitionError {
    NotStarted(anyhow::Error),
    /// A transition was sent, but its result is unknown.
    Unanswered(anyhow::Error),
}

impl From<anyhow::Error> for TransitionError {
    fn from(err: anyhow::Error) -> Self {
        Self::NotStarted(err)
    }
}

struct Transition {
    id: String,
    name: String,
    /// Id of the status it leads to.
    to: Option<String>,
}

/// Sends the transitions of one attempt and records each before it goes out.
struct Sender<'a, 'r> {
    radar: &'a RadarBridge<'r>,
    claim: &'a Claim,
    state: &'a mut State,
    index: usize,
    key: &'a str,
    started: std::time::Instant,
}

impl Sender<'_, '_> {
    async fn available(&self) -> Result<Vec<Transition>> {
        let data = self
            .radar
            .read(ReadRequest::JiraTransitions { key: self.key })
            .await?;
        Ok(data["transitions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                Some(Transition {
                    id: t["id"].as_str()?.to_string(),
                    name: t["name"].as_str()?.to_string(),
                    to: t["to"]["id"].as_str().map(str::to_string),
                })
            })
            .collect())
    }

    /// What to look for in Jira's history if the answer gets lost. `None` with an older radar,
    /// or when the transition does not change the status and so leaves no trace.
    async fn proof(&self, transition: &Transition) -> Option<Proof> {
        let to = transition.to.clone()?;
        let history = self
            .radar
            .read(ReadRequest::JiraStatusHistory { key: self.key })
            .await
            .ok()?;
        let status = history["status"]["id"].as_str()?;
        (history["complete"] == true && status != to).then_some(Proof {
            to,
            after: history["last_id"].as_u64()?,
        })
    }

    async fn send(
        &mut self,
        transition: &Transition,
        fields: Option<&Value>,
        reset: bool,
    ) -> Result<(), TransitionError> {
        let proof = self.proof(transition).await;
        if let Some(attempt) = &mut self.state.items[self.index].attempt {
            attempt.sent = Some(Sent {
                reset,
                at: attempt.at + self.started.elapsed().as_secs() as i64,
                proof,
            });
        }
        self.claim
            .save(self.state)
            .context("Deploy kaydedilemediği için geçiş gönderilmedi")?;
        self.radar
            .write(WriteRequest::JiraTransition {
                key: self.key,
                transition_id: &transition.id,
                fields,
            })
            .await
            .map(|_| ())
            .map_err(|err| {
                let refused = RadarError::is_refused(&err);
                let err = err.context(format!("\"{}\" geçişi başarısız", transition.name));
                if refused {
                    TransitionError::NotStarted(err)
                } else {
                    TransitionError::Unanswered(err)
                }
            })
    }

    async fn run_transitions(
        &mut self,
        cfg: &DeployConfig,
        env: &DeployEnvironment,
    ) -> Result<String, TransitionError> {
        let deploy_re = Regex::new(&cfg.deploy_transition).map_err(anyhow::Error::from)?;
        let names = |l: &[Transition]| {
            l.iter()
                .map(|t| t.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut transitions = self.available().await?;
        if !cfg.reset_transition.is_empty()
            && !transitions.iter().any(|t| deploy_re.is_match(&t.name))
        {
            let reset_re = Regex::new(&cfg.reset_transition).map_err(anyhow::Error::from)?;
            let reset = transitions
                .iter()
                .find(|t| reset_re.is_match(&t.name))
                .with_context(|| format!("Uygun geçiş yok (mevcut: {})", names(&transitions)))?;
            self.send(reset, None, true).await?;
            transitions = self.available().await?;
        }
        let deploy = transitions
            .iter()
            .find(|t| deploy_re.is_match(&t.name))
            .with_context(|| format!("Deploy geçişi yok (mevcut: {})", names(&transitions)))?;
        let fields = (!env.transition_fields.is_empty())
            .then(|| Value::Object(env.transition_fields.clone()));
        self.send(deploy, fields.as_ref(), false).await?;
        Ok(deploy.name.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_scope_preserves_boolean_jql_and_quoted_order_by() {
        assert_eq!(
            task_jql(
                r#"type = Deployment OR summary ~ "ORDER BY" order   by updated DESC"#,
                "DEMO-5"
            )
            .unwrap(),
            r#"(type = Deployment OR summary ~ "ORDER BY") AND key = "DEMO-5""#
        );
        assert_eq!(
            task_jql(
                r#"project in (DEMO, OTHER) AND summary ~ 'a ORDER BY b'"#,
                "DEMO-5"
            )
            .unwrap(),
            r#"(project in (DEMO, OTHER) AND summary ~ 'a ORDER BY b') AND key = "DEMO-5""#
        );
        assert_eq!(
            task_jql("ORDER BY updated DESC", "DEMO-5").unwrap(),
            r#"key = "DEMO-5""#
        );
        assert_eq!(
            task_jql("project in (DEMO, OTHER)ORDER BY updated DESC", "DEMO-5").unwrap(),
            r#"(project in (DEMO, OTHER)) AND key = "DEMO-5""#
        );
        assert!(task_jql("(project = DEMO", "DEMO-5").is_err());
        assert!(task_jql("summary ~ 'unterminated", "DEMO-5").is_err());
        assert!(task_jql("project = DEMO", "DEMO-5 OR project = ANY").is_err());
    }

    fn cfg() -> DeployConfig {
        DeployConfig {
            enabled: true,
            repos: vec!["PROJ/app".into()],
            version_field: "customfield_1".into(),
            build_status_field: "customfield_2".into(),
            environments: vec![DeployEnvironment {
                name: "dev".into(),
                label: "DEV".into(),
                jql: "type = Deployment".into(),
                auto: true,
                transition_fields: Map::new(),
                jenkins_target: String::new(),
            }],
            ..DeployConfig::default()
        }
    }

    fn item(head: &str, deployed: Option<&str>) -> Item {
        Item {
            env: "dev".into(),
            key: "ABC-1".into(),
            head: Some(head.into()),
            head_seen_at: Some(0),
            baseline_head: Some("0000000aaaa".into()),
            deployed: deployed.map(Into::into),
            build: if deployed.is_some() {
                Build::Success
            } else {
                Build::Unknown
            },
            ..Item::default()
        }
    }

    #[test]
    fn scheduled_polls_respect_window_and_latest_check() {
        let mut c = cfg();
        c.interval_seconds = 3600;
        c.poll_window_start = "08:00".into();
        c.poll_window_end = "17:00".into();
        c.validate().unwrap();
        let time = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap();
        assert!(!c.polling_due_at(time(7, 59), 10_000, None));
        assert!(c.polling_due_at(time(8, 0), 10_000, None));
        assert!(!c.polling_due_at(time(9, 0), 10_000, Some(6_401)));
        assert!(c.polling_due_at(time(9, 0), 10_000, Some(6_400)));
        assert!(!c.polling_due_at(time(17, 0), 10_000, None));
        assert!(c.polling_due_at(time(16, 59), 10_000, None));
        c.poll_window_end = "07:00".into();
        assert!(c.validate().is_err());
        assert!(!c.polling_allowed_at(time(9, 0)));
        c.poll_window_end.clear();
        assert!(c.validate().is_err());
        c.poll_window_start.clear();
        assert!(c.validate().is_ok());
        assert!(c.polling_due_at(time(23, 59), 10_000, None));
        c.poll_window_start = "8:00".into();
        c.poll_window_end = "17:00".into();
        assert!(c.validate().is_err());
    }

    #[test]
    fn config_validates_and_reads_versions() {
        let c = cfg();
        c.validate().unwrap();
        assert_eq!(
            c.version_commit("app-1.2.3-ABCDEF1234").as_deref(),
            Some("abcdef1234")
        );
        assert_eq!(c.version_commit("1.2.3"), None);
        assert_eq!(c.service("Payments - [APP_DEV]"), "Payments");
        assert_eq!(c.build_state(Some("SUCCESS")), Build::Success);
        assert_eq!(c.build_state(Some("In Progress")), Build::Running);
        let mut bad = cfg();
        bad.branch_pattern = "^epic/".into();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn auto_deploy_rules() {
        // New commits over a known deployed commit, settled: deploy.
        let i = item("bbbbbbb1111", Some("aaaaaaa"));
        assert!(i.auto_deploy_due(1000, 120));
        // Not settled yet.
        assert!(!i.auto_deploy_due(60, 120));
        // Already deployed.
        assert!(!item("aaaaaaa1111", Some("aaaaaaa")).auto_deploy_due(1000, 120));
        // Build running.
        let mut r = i.clone();
        r.build = Build::Running;
        assert!(!r.auto_deploy_due(1000, 120));
        // Tried this head already (failed): never retried automatically.
        let mut f = i.clone();
        f.last = Some(Outcome {
            at: 0,
            target: "bbbbbbb1111".into(),
            ok: false,
            auto: true,
            message: String::new(),
            retry: false,
        });
        assert!(!f.auto_deploy_due(1000, 120));
        // ...but a newer push is.
        f.head = Some("ccccccc2222".into());
        assert!(f.auto_deploy_due(1000, 120));
        // Unknown deployed commit on first sight: no surprise deploy.
        let mut u = item("0000000aaaa", None);
        assert!(!u.auto_deploy_due(1000, 120));
        // A push after that is deployed.
        u.head = Some("ddddddd3333".into());
        assert!(u.auto_deploy_due(1000, 120));
    }

    #[test]
    fn attempt_resolves_from_jira() {
        let c = cfg();
        let mut events = Vec::new();
        let mut i = item("bbbbbbb1111", Some("aaaaaaa"));
        i.attempt = Some(Attempt {
            target: "bbbbbbb1111".into(),
            at: 0,
            previous_version: Some("v-aaaaaaa".into()),
            previous_build: Build::Success,
            previous_build_url: None,
            saw_running: false,
            auto: true,
            unconfirmed: false,
            ..Attempt::default()
        });
        i.version = Some("v-aaaaaaa".into());
        settle_attempt(&c, &mut i, 10, &mut events);
        assert!(i.attempt.is_some() && events.is_empty());
        i.deployed = Some("bbbbbbb".into());
        i.version = Some("v-bbbbbbb".into());
        settle_attempt(&c, &mut i, 20, &mut events);
        assert!(i.attempt.is_none() && i.last.as_ref().unwrap().ok);
        assert!(matches!(events[0], Event::Deployed { .. }));
        // Failure after a running build.
        let mut j = item("ccccccc", Some("aaaaaaa"));
        j.attempt = Some(Attempt {
            target: "ccccccc".into(),
            at: 0,
            previous_version: None,
            previous_build: Build::Success,
            previous_build_url: None,
            saw_running: true,
            auto: true,
            unconfirmed: false,
            ..Attempt::default()
        });
        j.build = Build::Failure;
        settle_attempt(&c, &mut j, 30, &mut events);
        assert!(!j.last.unwrap().ok);
        // Timeout.
        let mut k = item("ddddddd", Some("aaaaaaa"));
        k.attempt = Some(Attempt {
            target: "ddddddd".into(),
            at: 0,
            previous_version: None,
            previous_build: Build::Success,
            previous_build_url: None,
            saw_running: false,
            auto: false,
            unconfirmed: true,
            ..Attempt::default()
        });
        // Time alone ends nothing: the user is told once, and no head may be deployed.
        events.clear();
        for now in [61 * 60, 99 * 60] {
            settle_attempt(&c, &mut k, now, &mut events);
            assert!(k.attempt.as_ref().unwrap().needs_review && k.last.is_none());
            assert_eq!(k.phase(), Phase::Unknown);
            k.head = Some("eeeeeee".into());
            assert!(!k.auto_deploy_due(i64::MAX, 0));
        }
        assert!(matches!(events[..], [Event::NeedsReview { .. }]));
        // Late evidence still settles it.
        k.deployed = Some("ddddddd".into());
        settle_attempt(&c, &mut k, 100 * 60, &mut events);
        assert!(k.attempt.is_none() && k.last.unwrap().ok);
    }

    #[test]
    fn an_overdue_attempt_is_settled_by_a_newer_finished_build() {
        let c = cfg();
        let overdue = 61 * 60;
        let mut base = item("bbbbbbb1111", Some("aaaaaaa"));
        base.version = Some("v-aaaaaaa".into());
        base.attempt = Some(Attempt {
            target: "bbbbbbb1111".into(),
            previous_version: Some("v-aaaaaaa".into()),
            previous_build: Build::Success,
            ..Attempt::default()
        });
        let settle = |mut i: Item, now| {
            settle_attempt(&c, &mut i, now, &mut Vec::new());
            i
        };
        // The same build as before says nothing about ours.
        let same = settle(base.clone(), overdue);
        assert!(same.attempt.unwrap().needs_review);
        // Another commit went live: our deploy is over, but not before it was due.
        let mut other = base.clone();
        other.version = Some("v-ccccccc".into());
        other.deployed = Some("ccccccc".into());
        assert!(settle(other.clone(), 60).attempt.is_some());
        assert!(!settle(other.clone(), overdue).last.unwrap().ok);
        // Not when it is unknown whether ours reached Jira at all.
        other.attempt.as_mut().unwrap().unconfirmed = true;
        assert!(settle(other, overdue).attempt.is_some());
        // Jira still says "running", but the new Jenkins build it links has failed.
        let mut linked = base;
        linked.build = Build::Running;
        linked.build_url = Some("https://ci.example/job/deploy/8/".into());
        linked.linked_build = Some(LinkedBuildCheck {
            base: String::new(),
            url: String::new(),
            checked_at: 0,
            number: 8,
            result: Some("FAILURE".into()),
            building: Some(false),
            error: None,
        });
        assert!(!settle(linked.clone(), overdue).last.unwrap().ok);
        linked.linked_build.as_mut().unwrap().result = Some("SUCCESS".into());
        assert!(settle(linked, overdue).attempt.unwrap().needs_review);
    }
    #[tokio::test]
    async fn jenkins_pretest_spelling_fallback_is_exact_and_fail_closed() {
        use std::future::ready;
        const LOWER: &str = "deployto-abc-123-server-42-pretest_app-dev";
        const UPPER: &str = "deployto-abc-123-server-42-PRETEST_app-dev";
        const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let absent = |tag: &str| {
            anyhow::anyhow!(
                "Deploy tag not resolved: Radar exited with exit code: 1: Error: Exact Bitbucket tag not found in repository: refs/tags/{tag}"
            )
        };
        for (tag, target, mode, expected, expected_calls) in [
            (LOWER, "app-dev", "exact", Some(LOWER), vec![LOWER]),
            (
                LOWER,
                "app-dev",
                "fallback",
                Some(UPPER),
                vec![LOWER, UPPER],
            ),
            (LOWER, "app-dev", "both_missing", None, vec![LOWER, UPPER]),
            (LOWER, "app-dev", "denied", None, vec![LOWER]),
            (LOWER, "app-dev", "stale", None, vec![LOWER]),
            (LOWER, "app-test", "fallback", None, vec![LOWER]),
            (UPPER, "app-dev", "exact", Some(UPPER), vec![UPPER]),
            (UPPER, "app-dev", "both_missing", None, vec![UPPER]),
        ] {
            let mut calls = Vec::new();
            let result = resolve_jenkins_tag(tag, target, |candidate| {
                calls.push(candidate.clone());
                ready(match mode {
                    "exact" => Ok(SHA.to_string()),
                    "fallback" if candidate == UPPER => Ok(SHA.to_string()),
                    "denied" => Err(anyhow::anyhow!("Bitbucket HTTP 403")),
                    "stale" => Err(anyhow::anyhow!("Bitbucket tag list is stale")),
                    _ => Err(absent(&candidate)),
                })
            })
            .await;
            assert_eq!(calls, expected_calls, "{mode}");
            match expected {
                Some(canonical) => assert_eq!(result.unwrap(), (canonical.into(), SHA.into())),
                None => assert!(result.is_err(), "{mode}"),
            }
        }
    }

    #[test]
    fn exact_jenkins_build_and_deploy_tag_matching() {
        assert_eq!(
            exact_build(
                "https://ci.example/jenkins",
                "https://ci.example/jenkins/job/team/job/deploy/42/"
            )
            .unwrap(),
            ("team/deploy".into(), 42)
        );
        for url in [
            "https://ci.example.evil/jenkins/job/deploy/42/",
            "https://ci.example/jenkins/job/deploy/lastBuild/",
            "https://ci.example/jenkins/job/deploy/42/?x=y",
            "https://ci.example/jenkins/job/../42/",
        ] {
            assert!(
                exact_build("https://ci.example/jenkins", url).is_err(),
                "{url}"
            );
        }
        let line = |tag: &str, target: &str, repo: &str| {
            format!(
                "DeployMethods.deploy --> <branch>: {tag}, <repourl>: {repo}, <commitId>: not-a-git-sha, <target>: {target}, <deployIndex>: 0"
            )
        };
        let good = line(
            "deployto-abc-123-run1_app-dev",
            "app-dev",
            "https://git.example/scm/PROJ/app.git",
        );
        let other = line(
            "deployto-abc-123-run2_app-test",
            "app-test",
            "https://git.example/scm/PROJ/app.git",
        );
        assert_eq!(
            deploy_tag_from_log(
                &format!("{other}\n{good}\n{good}"),
                "ABC-123",
                "app-dev",
                "PROJ/app"
            )
            .unwrap(),
            "deployto-abc-123-run1_app-dev"
        );
        let different = line(
            "deployto-abc-123-run3_app-dev",
            "app-dev",
            "https://git.example/scm/PROJ/app.git",
        );
        assert!(
            deploy_tag_from_log(
                &format!("{good}\n{different}"),
                "ABC-123",
                "app-dev",
                "PROJ/app"
            )
            .is_err()
        );
        assert!(deploy_tag_from_log(&good, "ABC-12", "app-dev", "PROJ/app").is_err());
        assert!(deploy_tag_from_log(&good, "ABC-123", "app-dev", "PROJ/other").is_err());
        assert!(deploy_tag_from_log(&good, "ABC-123", "app-test", "PROJ/app").is_err());
    }
}
