//! Read-only Jenkins watcher: polls jobs through radar, keeps the last builds in
//! `jenkins.json` and reports finished builds. It never triggers or stops anything.

use crate::radar_bridge::{RadarBridge, ReadRequest};
use anyhow::{Context, Result};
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
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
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
        match bridge.read(ReadRequest::JenkinsJob { job }).await {
            Ok(doc) => {
                if doc["lastBuild"].is_null()
                    && let Some(list) = doc["jobs"].as_array()
                {
                    for child in list {
                        if child["color"]
                            .as_str()
                            .is_some_and(|c| c.starts_with("disabled"))
                        {
                            continue;
                        }
                        if let Some(name) = child["name"].as_str() {
                            children.insert(format!("{job}/{name}"));
                        }
                    }
                } else {
                    docs.insert(job.clone(), Ok(doc));
                }
            }
            Err(err) => errors.push((job.clone(), format!("{err:#}"))),
        }
    }
    for job in children.difference(&sources) {
        match bridge.read(ReadRequest::JenkinsJob { job }).await {
            Ok(doc) if doc["lastBuild"].is_null() && doc["jobs"].is_array() => {
                // Nested folders are not build jobs and are not recursed into.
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
                    match bridge
                        .read(ReadRequest::JenkinsLog {
                            job: &name,
                            build: *build,
                            lines: cfg.log_lines,
                        })
                        .await
                    {
                        Ok(log) => {
                            state.failure_log = Some(FailureLog {
                                build: *build,
                                lines: log["log"].as_str().unwrap_or_default().to_string(),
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
                || job
                    .name
                    .strip_prefix(&source)
                    .is_some_and(|rest| rest.starts_with('/'))
        }) {
            if jobs.iter().any(|job| job.name == old.name) {
                continue;
            }
            let mut kept = old.clone();
            if kept.verified_at.is_none() && kept.error.is_none() && previous.errors.is_empty() {
                kept.verified_at = previous.checked_at;
            }
            kept.error = Some(error.clone());
            jobs.push(kept);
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
