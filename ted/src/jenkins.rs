//! Read-only Jenkins watcher: polls jobs through radar, keeps the last builds in
//! `jenkins.json` and reports finished builds. It never triggers or stops anything.

use crate::radar_bridge::{RadarBridge, ReadRequest};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct JenkinsConfig {
    /// Watch Jenkins in the daemon.
    pub enabled: bool,
    /// Opt-in background monitoring. Manual refresh is the default.
    pub auto_poll: bool,
    /// Opt-in automatic console downloads on failure. Otherwise read on demand.
    pub auto_failure_log: bool,
    pub interval_seconds: u64,
    /// Full job names (`folder/job`). A folder expands to the jobs directly inside it.
    pub jobs: Vec<String>,
    /// Desktop notification when a build fails or becomes unstable.
    pub notify_failure: bool,
    /// Notification when a failing job is green again.
    pub notify_recovery: bool,
    /// Notification for every successful build.
    pub notify_success: bool,
    /// Console lines kept for a failed build.
    pub log_lines: u32,
    /// Builds kept per job.
    pub keep_builds: usize,
}

impl Default for JenkinsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_poll: false,
            auto_failure_log: false,
            interval_seconds: 300,
            jobs: Vec::new(),
            notify_failure: true,
            notify_recovery: true,
            notify_success: false,
            log_lines: 60,
            keep_builds: 10,
        }
    }
}

impl JenkinsConfig {
    pub fn validate(&self) -> Result<()> {
        if self.enabled && self.jobs.is_empty() {
            anyhow::bail!("[jenkins] enabled needs at least one entry in jobs");
        }
        if self.interval_seconds < 10 || (self.auto_poll && self.interval_seconds < 60) {
            anyhow::bail!("[jenkins] interval_seconds must be at least 10 (60 for auto_poll)");
        }
        if !(1..=2000).contains(&self.log_lines) || self.keep_builds == 0 {
            anyhow::bail!("[jenkins] log_lines must be 1-2000 and keep_builds at least 1");
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Building,
    Success,
    Unstable,
    Failure,
    Aborted,
    NotBuilt,
    Unknown,
}

impl Outcome {
    fn parse(result: Option<&str>, building: bool) -> Self {
        if building {
            return Self::Building;
        }
        match result.map(str::to_ascii_uppercase).as_deref() {
            Some("SUCCESS") => Self::Success,
            Some("UNSTABLE") => Self::Unstable,
            Some("FAILURE") => Self::Failure,
            Some("ABORTED") => Self::Aborted,
            Some("NOT_BUILT") => Self::NotBuilt,
            _ => Self::Unknown,
        }
    }

    fn bad(&self) -> bool {
        matches!(self, Self::Failure | Self::Unstable)
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Build {
    pub number: u64,
    pub outcome: Outcome,
    /// Start time, unix seconds.
    pub started: i64,
    pub duration_seconds: u64,
    pub url: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub struct JobState {
    pub name: String,
    pub url: Option<String>,
    /// Newest first.
    pub builds: Vec<Build>,
    /// Highest finished build number already reported; None until first seen.
    pub reported: Option<u64>,
    /// Outcome of the last reported build (for recovery detection).
    pub reported_outcome: Option<Outcome>,
    /// Console tail of the newest failed build.
    pub failure_log: Option<FailureLog>,
    pub error: Option<String>,
    /// Last successful build-state read, not the last polling attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<i64>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct FailureLog {
    pub build: u64,
    pub lines: String,
}

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub struct State {
    pub checked_at: Option<i64>,
    pub jobs: Vec<JobState>,
    pub errors: Vec<String>,
}

pub enum Event {
    Failed {
        job: String,
        build: u64,
        outcome: Outcome,
    },
    Recovered {
        job: String,
        build: u64,
    },
    Succeeded {
        job: String,
        build: u64,
    },
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("jenkins.json"),
        }
    }

    pub fn load(&self) -> State {
        let mut state: State = std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        // Older daemon versions saved unmasked console tails. Never return
        // those raw to the UI, CLI or MCP, and do not rewrite state on reads.
        for job in &mut state.jobs {
            if job.error.is_some() {
                job.failure_log = None;
            } else if let Some(log) = &mut job.failure_log {
                log.lines = bounded_console(&log.lines, MAX_CONSOLE_LINES).log;
            }
        }
        state
    }

    pub fn save(&self, state: &State) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(state)?)
            .with_context(|| format!("Cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("Cannot write {}", self.path.display()))
    }
}

/// Read fresh status without saving, consuming events, or notifying.
pub async fn read_status(
    bridge: &RadarBridge<'_>,
    cfg: &JenkinsConfig,
    previous: &State,
) -> Result<State> {
    if !cfg.enabled {
        bail!("Jenkins watching is off: set [jenkins] enabled = true");
    }
    let (state, _) = refresh(bridge, cfg, previous, now()).await;
    Ok(state)
}

/// The manual console tail is deliberately more restrictive than Radar's
/// internal deploy-tag scanner, which needs full build evidence.
pub const MAX_CONSOLE_LINES: u32 = 2000;
const MAX_CONSOLE_BYTES: usize = 64 * 1024;
pub const DEFAULT_CONSOLE_LINES: u32 = 100;

#[derive(Debug, Serialize)]
pub struct ConsoleTail {
    pub log: String,
    /// True when TED removed additional lines/bytes from Radar's reply.
    pub truncated: bool,
}

fn bounded_console(text: &str, lines: u32) -> ConsoleTail {
    // Mask before truncating, so a cut cannot expose a partial credential.
    let masked = crate::errlog::mask(text);
    let tail: Vec<_> = masked.lines().collect();
    let start = tail.len().saturating_sub(lines as usize);
    let mut end = tail.len();
    let mut used = 0usize;
    while end > start {
        let next = tail[end - 1].len() + usize::from(end < tail.len());
        if used + next > MAX_CONSOLE_BYTES {
            break;
        }
        used += next;
        end -= 1;
    }
    ConsoleTail {
        log: tail[end..].join("\n"),
        truncated: end > 0,
    }
}

#[derive(Debug)]
pub struct UnwatchedJob;

impl std::fmt::Display for UnwatchedJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Jenkins job is not watched")
    }
}

impl std::error::Error for UnwatchedJob {}

#[derive(Debug)]
pub struct InvalidConsoleRequest;

impl std::fmt::Display for InvalidConsoleRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Invalid Jenkins job, build number or line count (1-2000)")
    }
}

impl std::error::Error for InvalidConsoleRequest {}

fn valid_segment(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn valid_watch_job(job: &str) -> bool {
    !job.starts_with('-') && job.split('/').all(valid_segment)
}

fn valid_discovered_child(name: &str) -> bool {
    // Percent-encoded path aliases are ambiguous when received from an
    // external folder listing. A legitimate percent-containing Jenkins branch
    // can still be explicitly configured by its exact fullName instead.
    valid_segment(name) && !name.contains('%')
}

fn has_enabled_build_color(doc: &Value) -> bool {
    // Jenkins core BallColor values, with the optional running-build suffix.
    // Legacy GREY is described as Disabled by core BallColor, so it and
    // DISABLED do not establish that a child is enabled.
    // Colorless folders and unknown/plugin-specific colors do not establish
    // that a discovered child is an enabled build job. Explicit configuration
    // can still watch such a leaf, but automatic folder expansion cannot.
    doc["color"].as_str().is_some_and(|color| {
        matches!(
            color.strip_suffix("_anime").unwrap_or(color),
            "blue" | "red" | "yellow" | "aborted" | "notbuilt"
        )
    })
}

/// A discovery grant is valid only for a unique, safe direct child name with
/// an explicit enabled build color. Any duplicate denies that name, including
/// a positive/disabled pair. Use the exact same grant for status and logs.
fn folder_children(doc: &Value) -> Option<(BTreeSet<String>, bool)> {
    let list = doc["jobs"].as_array()?;
    let mut seen = BTreeMap::new();
    let mut malformed = false;
    for child in list {
        let Some(name) = child["name"]
            .as_str()
            .filter(|name| valid_discovered_child(name))
        else {
            malformed = true;
            continue;
        };
        if seen
            .insert(name.to_owned(), has_enabled_build_color(child))
            .is_some()
        {
            seen.insert(name.to_owned(), false);
            malformed = true;
        }
    }
    Some((
        seen.into_iter()
            .filter_map(|(name, enabled)| enabled.then_some(name))
            .collect(),
        malformed,
    ))
}

fn safe_radar_error(err: anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!(crate::errlog::mask(&format!("{err:#}")))
}

async fn read_job_exact(bridge: &RadarBridge<'_>, job: &str) -> Result<Value> {
    if !valid_watch_job(job) {
        return Err(InvalidConsoleRequest.into());
    }
    let doc = bridge
        .read(ReadRequest::JenkinsJob { job })
        .await
        .map_err(safe_radar_error)?;
    // Radar's JOB_TREE requests fullName. Never label another returned job
    // with the configured or discovered name, even if its build is valid.
    if doc["fullName"].as_str() != Some(job) {
        bail!("Radar returned Jenkins metadata for a different job");
    }
    if doc["jobs"].is_array() {
        if !doc["lastBuild"].is_null() {
            bail!("Radar returned ambiguous Jenkins folder/build metadata");
        }
    } else if !doc["jobs"].is_null()
        || !doc
            .get("lastBuild")
            .is_some_and(|last| last.is_object() || last.is_null())
    {
        bail!("Radar returned invalid Jenkins job/folder metadata");
    }
    Ok(doc)
}

/// The caller has proven exact leaf identity and membership, either from this
/// refresh's discovery or from on-demand metadata. Do not re-read folders for
/// automatic logs of the same observed job.
async fn read_console_exact(
    bridge: &RadarBridge<'_>,
    job: &str,
    build: u64,
    lines: u32,
) -> Result<ConsoleTail> {
    if build == 0 || !(1..=MAX_CONSOLE_LINES).contains(&lines) || !valid_watch_job(job) {
        return Err(InvalidConsoleRequest.into());
    }
    let request = ReadRequest::JenkinsLog { job, build, lines };
    request.validate().map_err(|_| InvalidConsoleRequest)?;
    let result = bridge.read(request).await.map_err(safe_radar_error)?;
    if result["job"].as_str() != Some(job)
        || !(result["build"].as_u64() == Some(build)
            || result["build"].as_str() == Some(build.to_string().as_str()))
    {
        bail!("Radar returned a Jenkins log for a different job or build");
    }
    Ok(bounded_console(
        result["log"].as_str().unwrap_or_default(),
        lines,
    ))
}

/// Watch scope is exact, never a prefix grant. A configured folder expands only
/// to currently enabled direct children, the same policy as the status watcher.
/// Verify membership and exact leaf identity at read time (CLI/MCP do not own
/// the saved state), then fetch the numbered console.
pub async fn console_tail(
    bridge: &RadarBridge<'_>,
    cfg: &JenkinsConfig,
    job: &str,
    build: u64,
    lines: u32,
) -> Result<ConsoleTail> {
    if !cfg.enabled {
        bail!("Jenkins watching is off: set [jenkins] enabled = true");
    }
    if build == 0 || !(1..=MAX_CONSOLE_LINES).contains(&lines) || !valid_watch_job(job) {
        return Err(InvalidConsoleRequest.into());
    }
    let from_folder = !cfg.jobs.iter().any(|name| name == job);
    if from_folder {
        let Some((parent, child)) = job.rsplit_once('/') else {
            return Err(UnwatchedJob.into());
        };
        if !valid_discovered_child(child) || !cfg.jobs.iter().any(|name| name == parent) {
            return Err(UnwatchedJob.into());
        }
        let doc = read_job_exact(bridge, parent).await?;
        if !folder_children(&doc).is_some_and(|(children, _)| children.contains(child)) {
            return Err(UnwatchedJob.into());
        }
    }
    let doc = read_job_exact(bridge, job).await?;
    if doc["jobs"].is_array() || (from_folder && !has_enabled_build_color(&doc)) {
        return Err(UnwatchedJob.into());
    }
    read_console_exact(bridge, job, build, lines).await
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn parse_build(value: &Value) -> Option<Build> {
    let number = value["number"].as_u64()?;
    let building = value["building"].as_bool().unwrap_or(false);
    Some(Build {
        number,
        outcome: Outcome::parse(value["result"].as_str(), building),
        started: value["timestamp"].as_i64().unwrap_or(0) / 1000,
        duration_seconds: value["duration"].as_u64().unwrap_or(0) / 1000,
        url: value["url"].as_str().map(str::to_string),
    })
}

/// Builds of a job document, newest first, the last build included.
pub fn parse_builds(job: &Value, keep: usize) -> Vec<Build> {
    let mut builds: Vec<Build> = job["builds"]
        .as_array()
        .map(|list| list.iter().filter_map(parse_build).collect())
        .unwrap_or_default();
    if let Some(last) = parse_build(&job["lastBuild"])
        && !builds.iter().any(|b| b.number == last.number)
    {
        builds.push(last);
    }
    builds.sort_by_key(|b| std::cmp::Reverse(b.number));
    builds.truncate(keep);
    builds
}

/// Applies the newest data of a job to its previous state and returns the event
/// for the newest finished build that was not reported yet. The first sight of a
/// job only sets the baseline, so starting ted never floods notifications.
pub fn apply(previous: Option<&JobState>, mut next: JobState) -> (JobState, Option<Event>) {
    let finished = next
        .builds
        .iter()
        .find(|b| b.outcome != Outcome::Building)
        .cloned();
    if let Some(prev) = previous {
        next.reported = prev.reported;
        next.reported_outcome = prev.reported_outcome.clone();
        if next.failure_log.is_none() {
            next.failure_log = prev.failure_log.clone();
        }
    }
    let Some(done) = finished else {
        return (next, None);
    };
    let first_sight = next.reported.is_none();
    let is_new = next.reported.is_none_or(|n| done.number > n);
    if !is_new {
        return (next, None);
    }
    let before = next.reported_outcome.clone();
    next.reported = Some(done.number);
    next.reported_outcome = Some(done.outcome.clone());
    if first_sight {
        return (next, None);
    }
    let name = next.name.clone();
    let event = if done.outcome.bad() {
        Some(Event::Failed {
            job: name,
            build: done.number,
            outcome: done.outcome,
        })
    } else if done.outcome == Outcome::Success {
        if before.as_ref().is_some_and(Outcome::bad) {
            Some(Event::Recovered {
                job: name,
                build: done.number,
            })
        } else {
            Some(Event::Succeeded {
                job: name,
                build: done.number,
            })
        }
    } else {
        None
    };
    (next, event)
}

/// Read each explicitly configured job only once. Folders expand one level;
/// never ask a folder for build history, and never fan out parallel requests.
async fn fetch_jobs(
    bridge: &RadarBridge<'_>,
    configured: &[String],
) -> (Vec<(String, Result<Value>)>, Vec<(String, String)>) {
    let mut docs = BTreeMap::new();
    let mut children = BTreeSet::new();
    let mut errors = Vec::new();
    let sources: BTreeSet<_> = configured.iter().cloned().collect();
    for job in &sources {
        match read_job_exact(bridge, job).await {
            Ok(doc) => {
                if let Some((enabled, malformed)) = folder_children(&doc) {
                    children.extend(enabled.into_iter().map(|name| format!("{job}/{name}")));
                    if malformed {
                        errors.push((
                            job.clone(),
                            "Jenkins folder returned an invalid child job name or duplicate entries; ignored".into(),
                        ));
                    }
                } else {
                    docs.insert(job.clone(), Ok(doc));
                }
            }
            Err(err) => errors.push((job.clone(), format!("{err:#}"))),
        }
    }
    for job in children.difference(&sources) {
        match read_job_exact(bridge, job).await {
            Ok(doc) if doc["jobs"].is_array() => {
                // Do not recurse into nested folders.
            }
            Ok(doc) if !has_enabled_build_color(&doc) => {
                docs.insert(
                    job.clone(),
                    Err(anyhow::anyhow!(
                        "Jenkins child is disabled or has an unverified build color"
                    )),
                );
            }
            result => {
                docs.insert(job.clone(), result);
            }
        }
    }
    (docs.into_iter().collect(), errors)
}

/// Reads every watched job and returns the new state plus finished-build events.
/// A failing job keeps its previous data and carries the error.
pub async fn refresh(
    bridge: &RadarBridge<'_>,
    cfg: &JenkinsConfig,
    previous: &State,
    at: i64,
) -> (State, Vec<Event>) {
    let (fetched, discovery_errors) = fetch_jobs(bridge, &cfg.jobs).await;
    let mut errors = Vec::new();
    let mut jobs = Vec::new();
    let mut events = Vec::new();
    for (name, result) in fetched {
        let old = previous.jobs.iter().find(|j| j.name == name);
        match result {
            Ok(doc) => {
                let mut next = JobState {
                    name: name.clone(),
                    url: doc["url"].as_str().map(str::to_string),
                    builds: parse_builds(&doc, cfg.keep_builds),
                    verified_at: Some(at),
                    ..JobState::default()
                };
                // History is accumulated locally from observed builds instead of
                // pulling the Jenkins builds collection repeatedly.
                if let Some(old) = old.filter(|_| !next.builds.is_empty()) {
                    let mut seen: BTreeSet<_> = next.builds.iter().map(|b| b.number).collect();
                    next.builds
                        .extend(old.builds.iter().filter(|b| seen.insert(b.number)).cloned());
                    next.builds.sort_by_key(|b| std::cmp::Reverse(b.number));
                    next.builds.truncate(cfg.keep_builds);
                }
                let (mut state, event) = apply(old, std::mem::take(&mut next));
                if cfg.auto_failure_log
                    && let Some(Event::Failed { build, .. }) = &event
                {
                    match read_console_exact(bridge, &name, *build, cfg.log_lines).await {
                        Ok(log) => {
                            state.failure_log = Some(FailureLog {
                                build: *build,
                                lines: log.log,
                            });
                        }
                        Err(err) => errors.push(format!("{name}: console log: {err:#}")),
                    }
                }
                jobs.push(state);
                events.extend(event);
            }
            Err(err) => {
                let mut kept = old.cloned().unwrap_or_else(|| JobState {
                    name: name.clone(),
                    ..JobState::default()
                });
                kept.error = Some(format!("{err:#}"));
                // Exact child/job identity could not be reverified. Preserve
                // stale build status, but do not expose previous console text.
                kept.failure_log = None;
                jobs.push(kept);
            }
        }
    }
    // If a configured job/folder cannot even be discovered, keep its last known
    // rows without reporting new events or assigning this poll's timestamp.
    for (source, error) in discovery_errors {
        errors.push(format!("{source}: {error}"));
        for old in previous.jobs.iter().filter(|job| {
            job.name == source
                || job.name.rsplit_once('/').is_some_and(|(parent, child)| {
                    parent == source && valid_discovered_child(child)
                })
        }) {
            if jobs.iter().any(|job| job.name == old.name) {
                continue;
            }
            let mut kept = old.clone();
            if kept.verified_at.is_none() && kept.error.is_none() && previous.errors.is_empty() {
                kept.verified_at = previous.checked_at;
            }
            kept.error = Some(error.clone());
            kept.failure_log = None;
            jobs.push(kept);
        }
    }
    for job in &mut jobs {
        if let Some(log) = &mut job.failure_log {
            log.lines = bounded_console(&log.lines, cfg.log_lines).log;
        }
    }
    jobs.sort_by(|a, b| a.name.cmp(&b.name));
    errors.sort();
    (
        State {
            checked_at: Some(at),
            jobs,
            errors,
        },
        events,
    )
}

/// Notification text for an event, when the config wants one.
pub fn notification(cfg: &JenkinsConfig, event: &Event) -> Option<(String, String)> {
    match event {
        Event::Failed {
            job,
            build,
            outcome,
        } if cfg.notify_failure => Some((
            format!(
                "Jenkins: {}",
                if *outcome == Outcome::Unstable {
                    "build kararsız"
                } else {
                    "build başarısız"
                }
            ),
            format!("{job} #{build}"),
        )),
        Event::Recovered { job, build } if cfg.notify_recovery => {
            Some(("Jenkins: build düzeldi".into(), format!("{job} #{build}")))
        }
        Event::Succeeded { job, build } if cfg.notify_success => {
            Some(("Jenkins: build başarılı".into(), format!("{job} #{build}")))
        }
        _ => None,
    }
}
