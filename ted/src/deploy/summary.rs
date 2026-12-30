//! Recorded deployment verification summary. No network, process or writes.
//! A matching historical deploy tag/build is never runtime health or test proof.
use super::{Build, CommitSource, DeployConfig, JenkinsEvidence, LinkedBuildCheck};
use crate::{
    config::TedConfig,
    jenkins,
    project_memory::{self, CacheFile, SourceState},
};
use anyhow::{Result, ensure};
use serde::{
    Deserialize, Serialize,
    de::{DeserializeOwned, IgnoredAny},
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};

pub const DEFAULT_MAX_AGE_SECONDS: u32 = 3600;
pub const MAX_AGE_SECONDS: u32 = 86400;
const MAX_ITEMS: usize = 2048;
const MAX_BUILDS: usize = 2048;

fn default_age() -> u32 {
    DEFAULT_MAX_AGE_SECONDS
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub env: String,
    pub key: String,
    pub service: String,
    pub expected_sha: String,
    #[serde(default = "default_age")]
    pub max_age_seconds: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Evidence {
    Verified,
    Partial,
    Mismatch,
    Unknown,
}
#[derive(Debug, Serialize)]
struct Source {
    file: &'static str,
    state: SourceState,
    record_sha256: Option<String>,
    bytes_read: Option<usize>,
    checked_at: Option<i64>,
    // Global polling errors cannot identify whether this selected row failed.
    general_errors_present: Option<bool>,
}
struct Snapshot<T> {
    source: Source,
    data: Option<T>,
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn observe<T: DeserializeOwned>(state: &Path, which: CacheFile) -> Snapshot<T> {
    let raw = project_memory::observe_cache(state, which);
    let bytes = raw.data;
    let mut source = Source {
        file: raw.file,
        state: raw.state,
        record_sha256: None,
        bytes_read: (raw.state == SourceState::Recorded).then_some(raw.bytes_read),
        checked_at: None,
        general_errors_present: None,
    };
    let data = bytes
        .as_ref()
        .and_then(|b| serde_json::from_slice::<T>(b).ok());
    if data.is_some() {
        source.record_sha256 = bytes.as_ref().map(|b| digest(b));
    } else if source.state == SourceState::Recorded {
        source.state = SourceState::Invalid;
    }
    Snapshot { source, data }
}
// Read only fields that the existing deploy/Jenkins writers actually persist.
// Texts, console logs, arbitrary messages, task headings and author fields
// are skipped by serde instead of materialized in this projection.
#[derive(Deserialize)]
struct SavedDeploy {
    checked_at: Option<i64>,
    items: Vec<SavedItem>,
    errors: Option<Vec<IgnoredAny>>,
}
#[derive(Deserialize)]
struct SavedItem {
    key: String,
    env: String,
    service: String,
    checked_at: Option<i64>,
    stale: Option<bool>,
    repo: Option<String>,
    branch: Option<String>,
    head: Option<String>,
    deployed: Option<String>,
    build: Option<Build>,
    build_url: Option<String>,
    verification_required: Option<bool>,
    deploy_tag: Option<String>,
    jenkins_evidence: Option<JenkinsEvidence>,
    linked_build: Option<LinkedBuildCheck>,
    pending_count: Option<u32>,
    pending_more: Option<bool>,
    pending: Option<Vec<SavedCommit>>,
    error: Option<IgnoredAny>,
    verification_error: Option<IgnoredAny>,
    attempt: Option<SavedIntentMarker>,
    last: Option<SavedIntentMarker>,
    #[serde(default, deserialize_with = "super::intent::deserialize_optional")]
    expected_commit_binding: Option<super::intent::ExpectedCommitBinding>,
}
#[derive(Deserialize)]
struct SavedIntentMarker {
    target: String,
    at: i64,
}
#[derive(Deserialize)]
struct SavedCommit {
    id: String,
}
#[derive(Deserialize)]
struct SavedJenkins {
    checked_at: Option<i64>,
    jobs: Vec<SavedJob>,
    errors: Option<Vec<IgnoredAny>>,
}
#[derive(Deserialize)]
struct SavedJob {
    name: String,
    url: Option<String>,
    builds: Vec<jenkins::Build>,
    verified_at: Option<i64>,
    error: Option<IgnoredAny>,
}
#[derive(Debug, Serialize)]
struct Fact {
    state: Evidence,
    reason: &'static str,
}
impl Fact {
    fn unknown(reason: &'static str) -> Self {
        Self {
            state: Evidence::Unknown,
            reason,
        }
    }
    fn partial(reason: &'static str) -> Self {
        Self {
            state: Evidence::Partial,
            reason,
        }
    }
    fn mismatch(reason: &'static str) -> Self {
        Self {
            state: Evidence::Mismatch,
            reason,
        }
    }
    fn verified(reason: &'static str) -> Self {
        Self {
            state: Evidence::Verified,
            reason,
        }
    }
}
#[derive(Debug, Serialize)]
struct CommitFact {
    evidence: Fact,
    expected_sha: String,
    recorded_deployed_sha: Option<String>,
    recorded_head_sha: Option<String>,
    deployed_relation: &'static str,
    head_relation: &'static str,
    pending_commit_count: Option<u32>,
}
#[derive(Debug, Serialize)]
struct TagFact {
    evidence: Fact,
    // Captured from exact numbered build processing, not a new CI read.
    captured_at: Option<i64>,
    build_number: Option<u64>,
    job_sha256: Option<String>,
    recorded_repo_sha256: Option<String>,
    observed_tag_sha256: Option<String>,
    resolved_tag_sha256: Option<String>,
    base_binding: &'static str,
}
#[derive(Debug, Serialize)]
struct BuildFact {
    evidence: Fact,
    build_number: Option<u64>,
    outcome: Option<jenkins::Outcome>,
    checked_at: Option<i64>,
    started_at: Option<i64>,
    duration_seconds: Option<u64>,
}
impl BuildFact {
    fn unknown(reason: &'static str) -> Self {
        Self {
            evidence: Fact::unknown(reason),
            build_number: None,
            outcome: None,
            checked_at: None,
            started_at: None,
            duration_seconds: None,
        }
    }
}
#[derive(Debug, Serialize)]
struct TestFact {
    evidence: Fact,
    run_id: Option<String>,
    total: Option<u64>,
    passed: Option<u64>,
    failed: Option<u64>,
    skipped: Option<u64>,
}
#[derive(Debug, Serialize)]
pub struct Report {
    schema: &'static str,
    schema_version: u8,
    scope: Request,
    authority: &'static str,
    evaluated_at: i64,
    coverage: &'static str,
    summary: Fact,
    deploy_source: Source,
    jenkins_source: Option<Source>,
    task_checked_at: Option<i64>,
    task_freshness: &'static str,
    // Additive v1 fields: opaque scope revision and a validated historical
    // intended target, not branch HEAD or runtime/PR/authorization proof.
    recorded_scope_revision: Option<String>,
    recorded_expected_intent: Option<super::intent::ExpectedIntent>,
    jira_reported_build: Option<Build>,
    deployment: CommitFact,
    recorded_tag: TagFact,
    recorded_linked_build: BuildFact,
    exact_jenkins_watcher_build: BuildFact,
    tests: TestFact,
    runtime_health: Fact,
    release_readiness: &'static str,
}
impl Report {
    fn new(req: Request, now: i64, source: Source) -> Self {
        Self {
            schema: "ted.deploy-evidence-summary",
            schema_version: 1,
            authority: "local_recorded_advisory_only_no_deploy_test_or_release_authority",
            coverage: "selected_task_and_exact_numbered_build_local_snapshots_not_live_or_atomic",
            evaluated_at: now,
            summary: Fact::unknown("deployment_record_unavailable"),
            scope: req.clone(),
            deploy_source: source,
            jenkins_source: None,
            task_checked_at: None,
            task_freshness: "unknown",
            recorded_scope_revision: None,
            recorded_expected_intent: None,
            jira_reported_build: None,
            deployment: CommitFact {
                evidence: Fact::unknown("deployment_record_unavailable"),
                expected_sha: req.expected_sha,
                recorded_deployed_sha: None,
                recorded_head_sha: None,
                deployed_relation: "unknown",
                head_relation: "unknown",
                pending_commit_count: None,
            },
            recorded_tag: TagFact {
                evidence: Fact::unknown("exact_tag_evidence_unavailable"),
                captured_at: None,
                build_number: None,
                job_sha256: None,
                recorded_repo_sha256: None,
                observed_tag_sha256: None,
                resolved_tag_sha256: None,
                base_binding: "unknown",
            },
            recorded_linked_build: BuildFact::unknown("linked_build_not_observed"),
            exact_jenkins_watcher_build: BuildFact::unknown("exact_link_not_observed"),
            tests: TestFact {
                evidence: Fact::unknown("no_exact_sha_environment_test_run_attestation"),
                run_id: None,
                total: None,
                passed: None,
                failed: None,
                skipped: None,
            },
            runtime_health: Fact::unknown("no_exact_sha_environment_runtime_health_attestation"),
            release_readiness: "not_assessed",
        }
    }
    fn unknown(&mut self, reason: &'static str) {
        self.summary = Fact::unknown(reason);
        self.deployment.evidence = Fact::unknown(reason);
    }
    fn partial(&mut self, reason: &'static str) {
        self.summary = Fact::partial(reason);
        self.deployment.evidence = Fact::partial(reason);
    }
}
fn full_sha(v: &str) -> bool {
    v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit())
}
fn sha(v: Option<&str>) -> Option<String> {
    v.filter(|v| full_sha(v)).map(str::to_ascii_lowercase)
}
fn relation(v: Option<&str>, expected: &str) -> &'static str {
    match v {
        Some(s) if s == expected => "matches_expected",
        Some(_) => "differs_from_expected",
        None => "unknown",
    }
}
fn safe_name(s: &str, spaces: bool) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.trim() == s
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b) || (spaces && b == b' '))
}
fn valid_key(s: &str) -> bool {
    s.len() <= 80
        && crate::radar_bridge::valid_issue_key(s)
        && s.split_once('-').is_some_and(|(_, n)| !n.starts_with('0'))
}
fn plausible(t: i64, until: i64) -> bool {
    t > 0 && t <= until
}
fn freshness(time: Option<i64>, now: i64, age: u32) -> &'static str {
    match time {
        Some(t) if plausible(t, now) && now - t <= i64::from(age) => "within_requested_window",
        Some(t) if plausible(t, now) => "stale",
        _ => "unknown",
    }
}
struct Link {
    base: String,
    url: String,
    job: String,
    number: u64,
    base_binding: &'static str,
}
fn link(cfg: &DeployConfig, item: &SavedItem) -> Option<Link> {
    let url = item.build_url.as_deref()?.trim_end_matches('/');
    if url.len() > 1024 {
        return None;
    }
    let configured = cfg.jenkins_base_url.trim_end_matches('/');
    let recorded_base = item
        .jenkins_evidence
        .as_ref()
        .filter(|e| e.url == url)
        .map(|e| e.base.as_str())
        .or_else(|| {
            item.linked_build
                .as_ref()
                .filter(|b| b.url == url)
                .map(|b| b.base.as_str())
        });
    let (base, base_binding) = if configured.is_empty() {
        (
            recorded_base?,
            "recorded_resolved_radar_base_not_currently_observed",
        )
    } else {
        (configured, "exact_configured_base")
    };
    if base.len() > 512 || recorded_base.is_some_and(|v| v != base) {
        return None;
    }
    let (job, number) = super::exact_build(base, url).ok()?;
    // No leading zero aliases or non-canonical numbered link.
    if url.rsplit_once('/')?.1 != number.to_string() {
        return None;
    }
    Some(Link {
        base: base.into(),
        url: url.into(),
        job,
        number,
        base_binding,
    })
}
fn tag_matches(key: &str, target: &str, tag: &str, resolved: &str) -> bool {
    if !super::valid_tag_part(tag)
        || !super::valid_tag_part(resolved)
        || !tag
            .to_ascii_lowercase()
            .starts_with(&format!("deployto-{}-", key.to_ascii_lowercase()))
        || !tag.ends_with(&format!("_{target}"))
    {
        return false;
    }
    if tag == resolved {
        return true;
    }
    tag.strip_suffix(&format!("-pretest_{target}"))
        .is_some_and(|prefix| {
            prefix.starts_with("deployto-") && resolved == format!("{prefix}-PRETEST_{target}")
        })
}
fn outcome(v: Option<&str>, building: Option<bool>) -> Option<jenkins::Outcome> {
    use jenkins::Outcome::*;
    match (building, v) {
        (Some(true), None) => Some(Building),
        (Some(false), Some("SUCCESS")) => Some(Success),
        (Some(false), Some("FAILURE")) => Some(Failure),
        (Some(false), Some("UNSTABLE")) => Some(Unstable),
        (Some(false), Some("ABORTED")) => Some(Aborted),
        (Some(false), Some("NOT_BUILT")) => Some(NotBuilt),
        _ => None,
    }
}
fn linked_fact(item: &SavedItem, link: &Link, task_at: i64, now: i64, age: u32) -> BuildFact {
    let Some(b) = item.linked_build.as_ref() else {
        return BuildFact::unknown("linked_build_not_observed");
    };
    if b.error.is_some()
        || b.url != link.url
        || b.base != link.base
        || b.number != link.number
        || !plausible(b.checked_at, task_at)
        || freshness(Some(b.checked_at), now, age) != "within_requested_window"
    {
        return BuildFact::unknown("linked_build_stale_or_identity_mismatch");
    }
    let Some(outcome) = outcome(b.result.as_deref(), b.building) else {
        return BuildFact::unknown("linked_build_result_unavailable");
    };
    BuildFact {
        evidence: Fact::verified("recorded_exact_numbered_build_observation_only"),
        build_number: Some(link.number),
        outcome: Some(outcome),
        checked_at: Some(b.checked_at),
        started_at: None,
        duration_seconds: None,
    }
}
fn watched_scope(cfg: &jenkins::JenkinsConfig, job: &str) -> bool {
    cfg.jobs.iter().any(|j| j == job)
        || job
            .rsplit_once('/')
            .is_some_and(|(parent, _)| cfg.jobs.iter().any(|j| j == parent))
}
fn watch_fact(
    cfg: &jenkins::JenkinsConfig,
    cache: &SavedJenkins,
    link: &Link,
    now: i64,
    age: u32,
) -> BuildFact {
    if !watched_scope(cfg, &link.job) || cache.jobs.len() > MAX_ITEMS {
        return BuildFact::unknown("exact_job_not_in_configured_watch_scope_or_capped");
    }
    let mut jobs = cache.jobs.iter().filter(|j| j.name == link.job);
    let Some(j) = jobs.next() else {
        return BuildFact::unknown("exact_job_not_recorded");
    };
    let job_url = link.url.rsplit_once('/').map(|(u, _)| u);
    if jobs.next().is_some()
        || j.error.is_some()
        || j.builds.len() > MAX_BUILDS
        || j.url.as_deref().map(|u| u.trim_end_matches('/')) != job_url
        || freshness(j.verified_at, now, age) != "within_requested_window"
    {
        return BuildFact::unknown("exact_job_identity_stale_or_ambiguous");
    }
    let mut builds = j.builds.iter().filter(|b| b.number == link.number);
    let Some(b) = builds.next() else {
        return BuildFact::unknown("exact_numbered_build_not_recorded");
    };
    let Some(at) = j.verified_at else {
        return BuildFact::unknown("job_timestamp_unavailable");
    };
    let finish = i64::try_from(b.duration_seconds)
        .ok()
        .and_then(|d| b.started.checked_add(d));
    if builds.next().is_some()
        || b.url.as_deref().map(|u| u.trim_end_matches('/')) != Some(link.url.as_str())
        || !plausible(b.started, at)
        || matches!(b.outcome, jenkins::Outcome::Unknown)
        || (!matches!(b.outcome, jenkins::Outcome::Building) && finish.is_none_or(|t| t > at))
    {
        return BuildFact::unknown("exact_build_identity_or_time_invalid");
    }
    BuildFact {
        evidence: Fact::verified("recorded_exact_numbered_build_observation_only"),
        build_number: Some(b.number),
        outcome: Some(b.outcome.clone()),
        checked_at: Some(at),
        started_at: Some(b.started),
        duration_seconds: Some(b.duration_seconds),
    }
}
// A completed build observation cannot contradict another completed immutable
// exact numbered build. A building observation before successful tag capture
// is expected progression, not a mismatch.
fn contradiction(build: &BuildFact, captured: i64) -> bool {
    use jenkins::Outcome::*;
    match build.outcome.as_ref() {
        Some(Building) => build.checked_at.is_some_and(|t| t >= captured),
        Some(Failure | Unstable | Aborted | NotBuilt) => true,
        _ => false,
    }
}
fn tag_fact(
    cfg: &DeployConfig,
    item: &SavedItem,
    repo: &str,
    target: &str,
    link: &Link,
    task_at: i64,
) -> TagFact {
    let mut f = TagFact {
        evidence: Fact::unknown("exact_tag_evidence_unavailable"),
        captured_at: None,
        build_number: Some(link.number),
        job_sha256: Some(digest(link.job.as_bytes())),
        recorded_repo_sha256: Some(digest(repo.as_bytes())),
        observed_tag_sha256: None,
        resolved_tag_sha256: None,
        base_binding: link.base_binding,
    };
    if cfg.commit_source != CommitSource::JenkinsTag || item.verification_required != Some(true) {
        f.evidence = Fact::partial("legacy_or_unbound_commit_source");
        return f;
    }
    let Some(e) = item.jenkins_evidence.as_ref() else {
        return f;
    };
    let Some((tag, resolved)) = e.tag.as_deref().zip(e.resolved_tag.as_deref()) else {
        return f;
    };
    if e.error.is_some()
        || e.base != link.base
        || e.url != link.url
        || e.repo != repo
        || e.target != target
        || !plausible(e.checked_at, task_at)
        || !tag_matches(&item.key, target, tag, resolved)
        || item.deploy_tag.as_deref() != Some(resolved)
        || !e.commit.as_deref().is_some_and(full_sha)
        || !item.deployed.as_deref().is_some_and(full_sha)
        || !e
            .commit
            .as_deref()
            .zip(item.deployed.as_deref())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    {
        f.evidence = Fact::unknown("recorded_tag_identity_or_commit_inconsistent");
        return f;
    }
    f.captured_at = Some(e.checked_at);
    f.observed_tag_sha256 = Some(digest(tag.as_bytes()));
    f.resolved_tag_sha256 = Some(digest(resolved.as_bytes()));
    f.evidence = Fact::verified("recorded_exact_successful_numbered_build_tag_and_resolved_commit");
    f
}
fn pending_count(item: &SavedItem, head: &str, deployed: &str) -> Option<u32> {
    let count = item.pending_count?;
    let pending = item.pending.as_ref()?;
    if item.pending_more != Some(false) || pending.len() > 100 || pending.len() != count as usize {
        return None;
    }
    if head == deployed {
        return (count == 0).then_some(0);
    }
    if count == 0
        || !pending
            .first()
            .is_some_and(|p| p.id.eq_ignore_ascii_case(head))
    {
        return None;
    }
    let mut ids = BTreeSet::new();
    if pending.iter().any(|p| {
        !full_sha(&p.id)
            || p.id.eq_ignore_ascii_case(deployed)
            || !ids.insert(p.id.to_ascii_lowercase())
    }) {
        return None;
    }
    Some(count)
}
pub fn read(config: &TedConfig, state: &Path, mut req: Request) -> Result<Report> {
    ensure!(
        valid_key(&req.key)
            && safe_name(&req.env, false)
            && safe_name(&req.service, true)
            && full_sha(&req.expected_sha)
            && (60..=MAX_AGE_SECONDS).contains(&req.max_age_seconds),
        "Exact deploy env, canonical issue key, service and 40-hex SHA plus 60..86400 second window required"
    );
    req.expected_sha.make_ascii_lowercase();
    let deploy_cfg = &config.deploy;
    let mut envs = deploy_cfg.environments.iter().filter(|e| e.name == req.env);
    let env = envs
        .next()
        .ok_or_else(|| anyhow::anyhow!("Exact configured deploy environment required"))?;
    ensure!(envs.next().is_none(), "Ambiguous deploy environment");
    let target = if env.jenkins_target.is_empty() {
        &env.name
    } else {
        &env.jenkins_target
    };
    ensure!(
        super::valid_tag_part(target),
        "Invalid configured deploy target"
    );
    let now = super::now();
    let mut snapshot = observe::<SavedDeploy>(state, CacheFile::Deploy);
    if let Some(cache) = snapshot.data.as_ref() {
        snapshot.source.checked_at = cache.checked_at.filter(|t| plausible(*t, now));
        snapshot.source.general_errors_present = cache.errors.as_ref().map(|e| !e.is_empty());
    }
    let mut report = Report::new(req, now, snapshot.source);
    let Some(cache) = snapshot.data else {
        return Ok(report);
    };
    if cache.items.len() > MAX_ITEMS {
        report.unknown("deployment_cache_item_cap");
        return Ok(report);
    }
    let mut rows = cache
        .items
        .iter()
        .filter(|i| i.key == report.scope.key && i.env == report.scope.env);
    let Some(item) = rows.next() else {
        report.unknown("selected_deploy_task_not_recorded");
        return Ok(report);
    };
    if rows.next().is_some() {
        report.unknown("ambiguous_deploy_task_records");
        return Ok(report);
    }
    if item.service != report.scope.service {
        report.unknown("selected_service_does_not_match_task_record");
        return Ok(report);
    }
    report.task_checked_at = item.checked_at.filter(|t| plausible(*t, now));
    report.task_freshness = freshness(item.checked_at, now, report.scope.max_age_seconds);
    report.jira_reported_build = item.build;
    if report.task_freshness != "within_requested_window"
        || item.stale != Some(false)
        || item.error.is_some()
    {
        report.unknown("task_observation_stale_missing_or_failed");
        return Ok(report);
    }
    let task_at = report.task_checked_at.expect("fresh timestamp");
    let Some(repo) = item
        .repo
        .as_deref()
        .filter(|r| r.len() <= 256 && super::split_repo(r).is_some())
    else {
        report.unknown("configured_repository_identity_missing");
        return Ok(report);
    };
    if deploy_cfg
        .repos
        .iter()
        .filter(|r| r.as_str() == repo)
        .count()
        != 1
        || config
            .releases
            .repos
            .get(&report.scope.service)
            .is_some_and(|r| r != repo)
    {
        report.unknown("configured_repository_identity_mismatch");
        return Ok(report);
    }
    let branch_valid = item.branch.as_deref().is_some_and(|b| {
        b.len() <= 512
            && crate::work::valid_branch(b)
            && deploy_cfg.branch_pattern.len() <= 4096
            && deploy_cfg.branch_pattern.contains("{key}")
            && regex::Regex::new(
                &deploy_cfg
                    .branch_pattern
                    .replace("{key}", &report.scope.key),
            )
            .is_ok_and(|r| r.is_match(b))
    });
    if !branch_valid {
        report.unknown("branch_binding_unverified");
        return Ok(report);
    }
    let observation = super::intent::Observation {
        env: &item.env,
        key: &item.key,
        service: &item.service,
        repo: item.repo.as_deref(),
        branch: item.branch.as_deref(),
        checked_at: item.checked_at,
        stale: item.stale != Some(false),
        error: item.error.is_some(),
        head: item.head.as_deref(),
        deployed: item.deployed.as_deref(),
        attempt: item.attempt.as_ref().map(|a| (a.target.as_str(), a.at)),
        last: item.last.as_ref().map(|a| (a.target.as_str(), a.at)),
    };
    report.recorded_scope_revision = observation.scope_revision(deploy_cfg);
    report.recorded_expected_intent = item
        .expected_commit_binding
        .as_ref()
        .and_then(|b| b.projection(deploy_cfg, &observation, now, report.scope.max_age_seconds));
    report.deployment.recorded_head_sha = sha(item.head.as_deref());
    report.deployment.recorded_deployed_sha = sha(item.deployed.as_deref());
    report.deployment.head_relation = relation(
        report.deployment.recorded_head_sha.as_deref(),
        &report.scope.expected_sha,
    );
    report.deployment.deployed_relation = relation(
        report.deployment.recorded_deployed_sha.as_deref(),
        &report.scope.expected_sha,
    );
    if let Some(link) = link(deploy_cfg, item) {
        report.recorded_linked_build =
            linked_fact(item, &link, task_at, now, report.scope.max_age_seconds);
        report.recorded_tag = tag_fact(deploy_cfg, item, repo, target, &link, task_at);
        let mut watcher = observe::<SavedJenkins>(state, CacheFile::Jenkins);
        if let Some(cache) = watcher.data.as_ref() {
            watcher.source.checked_at = cache.checked_at.filter(|t| plausible(*t, now));
            watcher.source.general_errors_present = cache.errors.as_ref().map(|e| !e.is_empty());
            report.exact_jenkins_watcher_build = watch_fact(
                &config.jenkins,
                cache,
                &link,
                now,
                report.scope.max_age_seconds,
            );
        } else {
            report.exact_jenkins_watcher_build = BuildFact::unknown("jenkins_cache_unavailable");
        }
        report.jenkins_source = Some(watcher.source);
    } else if item.jenkins_evidence.is_some() {
        report.recorded_tag.evidence = Fact::unknown("recorded_build_link_identity_inconsistent");
    }
    // Re-observe selected deploy cache after the optional independent watcher
    // read. A changed source cannot be used as a fresh combined positive result.
    let recheck = project_memory::observe_cache(state, CacheFile::Deploy);
    if recheck.data.as_deref().map(digest) != report.deploy_source.record_sha256 {
        let mut stale = Report::new(
            report.scope,
            now,
            Source {
                file: "deploy.json",
                state: SourceState::Changed,
                record_sha256: None,
                bytes_read: None,
                checked_at: None,
                general_errors_present: None,
            },
        );
        stale.unknown("deployment_cache_changed_during_summary");
        return Ok(stale);
    }
    if item.verification_error.is_some() {
        report.recorded_tag.evidence = Fact::unknown("deployment_verification_error_recorded");
        report.unknown("deployment_verification_error_recorded");
        return Ok(report);
    }
    if item.attempt.is_some() {
        report.partial("deployment_attempt_pending_no_post_deploy_proof");
        return Ok(report);
    }
    if item.build != Some(Build::Success) {
        report.partial("jira_reported_build_not_success_no_deploy_proof");
        return Ok(report);
    }
    if matches!(
        report.recorded_tag.evidence.reason,
        "recorded_tag_identity_or_commit_inconsistent"
            | "recorded_build_link_identity_inconsistent"
    ) {
        report.unknown("recorded_jenkins_tag_or_link_inconsistent");
        return Ok(report);
    }
    if report.recorded_tag.evidence.state != Evidence::Verified {
        report.partial("exact_jenkins_tag_deploy_proof_unavailable");
        return Ok(report);
    }
    if report.deployment.recorded_head_sha.is_none()
        || report.deployment.recorded_deployed_sha.is_none()
    {
        report.unknown("recorded_exact_commit_identity_invalid");
        return Ok(report);
    }
    let captured = report
        .recorded_tag
        .captured_at
        .expect("verified tag capture");
    if contradiction(&report.recorded_linked_build, captured)
        || contradiction(&report.exact_jenkins_watcher_build, captured)
    {
        report.recorded_tag.evidence =
            Fact::unknown("contradictory_exact_numbered_jenkins_build_evidence");
        report.unknown("contradictory_exact_numbered_jenkins_build_evidence");
        return Ok(report);
    }
    let head = report
        .deployment
        .recorded_head_sha
        .as_deref()
        .expect("verified head");
    let deployed = report
        .deployment
        .recorded_deployed_sha
        .as_deref()
        .expect("verified deploy");
    report.deployment.pending_commit_count = pending_count(item, head, deployed);
    // Existing JenkinsTag evidence additionally needs exact observed branch
    // history coverage when HEAD differs; an absent count is never invented.
    if report.deployment.pending_commit_count.is_none() {
        report.unknown("recorded_commit_comparison_incomplete_or_inconsistent");
        return Ok(report);
    }
    if deployed != report.scope.expected_sha {
        report.deployment.evidence =
            Fact::mismatch("verified_recorded_deployed_sha_differs_from_expected");
        report.summary = Fact::mismatch("recorded_deployment_mismatch_tests_and_runtime_unknown");
    } else {
        report.deployment.evidence =
            Fact::verified("expected_sha_matches_recorded_exact_build_tag_commit_only");
        report.summary = Fact::partial("recorded_deployment_matches_but_tests_and_runtime_unknown");
    }
    Ok(report)
}
