//! WorkReadModelV1, local recorded scope only. A projection of the existing
//! Work and exact configured identities; no second state store, process,
//! checkout, Jira, PR, Jenkins, deploy or health query. Evidence is not authority.
use crate::{
    analysis_work::{self, AnalysisStage},
    config::TedConfig,
    project_memory::{self, SourceState},
    radar_bridge::{valid_identifier, valid_issue_key},
    work::{Package, Work, branch_matches_child},
    workspace::{CliProvider, valid_claude_id},
};
use anyhow::{Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub mod today;
const MAX_PACKAGES: usize = 128;
const MAX_SESSIONS: usize = 128;
const MAX_KEY: usize = 80;

#[derive(Debug, Serialize)]
pub struct WorkReadModelV1 {
    schema: &'static str,
    schema_version: u8,
    story: String,
    scope: &'static str,
    authority: &'static str,
    // This is the single observation time, NOT a Jira observation or file mtime.
    observed_at: String,
    source: LocalSource,
    data: Option<RecordedWork>,
    external_facts: ExternalFacts,
}

#[derive(Debug, Serialize)]
struct LocalSource {
    state: SourceState,
    file: &'static str,
    bytes_read: usize,
    record_sha256: Option<String>,
    freshness: &'static str,
    configuration_basis: &'static str,
}

#[derive(Debug, Serialize)]
struct RecordedWork {
    analysis: AnalysisFact,
    package_binding_revision: u64,
    package_binding_digest: String,
    binding_review_required: bool,
    package_count: usize,
    package_coverage: &'static str,
    packages: Vec<PackageFact>,
    session_count: usize,
    session_coverage: &'static str,
    sessions: Vec<SessionFact>,
}

#[derive(Debug, Serialize)]
struct AnalysisFact {
    state: &'static str,
    reason: &'static str,
    revision: Option<u64>,
    draft_digest: Option<String>,
    updated_at: Option<String>,
    approval_revision: Option<u64>,
    approval_draft_digest: Option<String>,
    reviewed_at: Option<String>,
    // Same-session approval additionally needs a cwd/identity check, which
    // this projection deliberately does not perform.
    same_session_scope: &'static str,
}

#[derive(Debug, Serialize)]
struct PackageFact {
    /// Diagnostic ordinal in the exact observed record, NOT package identity.
    record_row: usize,
    id: Option<String>,
    status_recorded: Option<&'static str>,
    binding: &'static str,
    reason: &'static str,
    service: Option<String>,
    repository: Option<String>,
    child: Option<String>,
    branch: Option<String>,
    pr: PrAddressFact,
}

/// Parsed local address only, never a proof of the PR's current head, review,
/// existence, target branch or identity on the remote. No raw URL is returned.
#[derive(Debug, Serialize)]
struct PrAddressFact {
    state: &'static str,
    project: Option<String>,
    repo: Option<String>,
    number: Option<u64>,
    source_sha: Option<String>,
    target_sha: Option<String>,
}
impl PrAddressFact {
    fn unknown(state: &'static str) -> Self {
        Self {
            state,
            project: None,
            repo: None,
            number: None,
            source_sha: None,
            target_sha: None,
        }
    }
}

#[derive(Debug, Serialize)]
struct SessionFact {
    record_row: usize,
    record_id: Option<String>,
    provider: Option<CliProvider>,
    stage: Option<AnalysisStage>,
    package: Option<String>,
    scope_state: &'static str,
    record_state: &'static str,
    time_state: &'static str,
    started_at: Option<String>,
    ended_at: Option<String>,
    last_recorded_at: Option<String>,
}

#[derive(Debug, Serialize)]
struct UnknownFact {
    state: &'static str,
    reason: &'static str,
}
impl UnknownFact {
    fn not_observed() -> Self {
        Self {
            state: "unknown",
            reason: "not_observed_by_local_read_model",
        }
    }
}
#[derive(Debug, Serialize)]
struct ExternalFacts {
    jira: UnknownFact,
    git_checkout_and_worktree: UnknownFact,
    pr_review: UnknownFact,
    build: UnknownFact,
    deployed_commit: UnknownFact,
    health: UnknownFact,
    test: UnknownFact,
    agent_ownership: UnknownFact,
}
impl ExternalFacts {
    fn new() -> Self {
        Self {
            jira: UnknownFact::not_observed(),
            git_checkout_and_worktree: UnknownFact::not_observed(),
            pr_review: UnknownFact::not_observed(),
            build: UnknownFact::not_observed(),
            deployed_commit: UnknownFact::not_observed(),
            health: UnknownFact::not_observed(),
            test: UnknownFact::not_observed(),
            agent_ownership: UnknownFact::not_observed(),
        }
    }
}

// The local state path must use the canonical lexical key. Never resolve
// leading-zero aliases or use them to infer a child or parent identity.
fn canonical_key(s: &str) -> bool {
    s.len() <= MAX_KEY
        && valid_issue_key(s)
        && s.split_once('-').is_some_and(|(_, n)| !n.starts_with('0'))
}

fn canonical_child(child: &str, story: &str) -> bool {
    canonical_key(child)
        && child != story
        && child
            .split_once('-')
            .zip(story.split_once('-'))
            .is_some_and(|((a, _), (b, _))| a == b)
}

// Offline conservative git-check-ref-format branch syntax; Work's legacy
// naming helper alone does not reject a dot-prefixed or .lock component.
// No shell or git probe is needed to reject these.
fn recorded_branch(branch: &str, child: &str) -> bool {
    branch.is_ascii()
        && branch_matches_child(branch, child)
        && branch.split('/').all(|part| {
            !part.starts_with('.')
                && !part.ends_with('.')
                && !part.to_ascii_lowercase().ends_with(".lock")
        })
}

fn ordered_timestamps(a: &str, b: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(a)
        .ok()
        .zip(chrono::DateTime::parse_from_rfc3339(b).ok())
        .is_some_and(|(a, b)| a <= b)
}

fn stored_id(s: &str, prefix: char) -> bool {
    s.strip_prefix(prefix).is_some_and(|n| {
        !n.is_empty()
            && n.len() <= 10
            && !n.starts_with('0')
            && n.bytes().all(|b| b.is_ascii_digit())
    })
}
fn identifier(s: &str) -> bool {
    s.len() <= 80 && valid_identifier(s)
}
fn repo_identity(s: &str) -> bool {
    s.split_once('/')
        .is_some_and(|(project, repo)| identifier(project) && identifier(repo))
}
fn timestamp(s: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|v| v.to_utc().to_rfc3339())
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn analysis_fact(w: &Work) -> AnalysisFact {
    let Some(a) = &w.analysis else {
        return AnalysisFact {
            state: "missing",
            reason: "no_local_analysis_record",
            revision: None,
            draft_digest: None,
            updated_at: None,
            approval_revision: None,
            approval_draft_digest: None,
            reviewed_at: None,
            same_session_scope: "unknown",
        };
    };
    let approval = a.recorded_approval();
    let updated_at = a.updated_at.as_deref().and_then(timestamp);
    let reviewed_at = approval.and_then(|a| timestamp(&a.reviewed_at));
    let (state, reason) = if a.approval_conflict() {
        ("ambiguous", "conflicting_approval_records")
    } else if approval.is_none() {
        ("unapproved", "no_approval_record")
    } else if reviewed_at.is_none() || (a.updated_at.is_some() && updated_at.is_none()) {
        ("invalid", "invalid_recorded_timestamp")
    } else if approval.is_some_and(|v| v.revision != a.revision || v.draft != a.draft) {
        ("stale", "approval_revision_or_draft_changed")
    } else if updated_at
        .as_deref()
        .zip(reviewed_at.as_deref())
        .is_some_and(|(draft, review)| !ordered_timestamps(draft, review))
    {
        ("invalid", "approval_precedes_draft_update")
    } else if a.ready() {
        ("current_recorded", "exact_recorded_approval_only")
    } else {
        ("incomplete", "incomplete_draft_or_question_resolution")
    };
    AnalysisFact {
        state,
        reason,
        revision: Some(a.revision),
        draft_digest: Some(analysis_work::draft_digest(a)),
        updated_at,
        approval_revision: approval.map(|v| v.revision),
        approval_draft_digest: approval
            .map(|v| digest(&serde_json::to_vec(&v.draft).expect("serializable draft"))),
        reviewed_at,
        same_session_scope: match approval {
            Some(v) if v.same_session.is_some() => "not_observed",
            Some(_) => "not_applicable",
            None => "unknown",
        },
    }
}

fn exact_repo<'a>(cfg: &'a TedConfig, service: &str) -> Option<&'a str> {
    let repo = cfg
        .releases
        .repos
        .get(service)
        .filter(|r| repo_identity(r))?;
    let d = &cfg.jira.development;
    if d.enabled
        && d.services
            .get(service)
            .is_none_or(|mapping| mapping.repo != *repo)
    {
        return None;
    }
    Some(repo)
}

fn pr_address(cfg: &TedConfig, p: &Package, repository: Option<&str>) -> PrAddressFact {
    if p.pr_url.is_empty() {
        return PrAddressFact::unknown("missing_local_address");
    }
    let Some((project, repo)) = repository.and_then(|r| r.split_once('/')) else {
        return PrAddressFact::unknown("unknown_repository");
    };
    // Only exact configured bases for this repository. Never acquire Radar's
    // settings, infer base from origin, or contact any endpoint.
    let bases: BTreeSet<_> = cfg
        .epic_integration
        .allow
        .iter()
        .filter(|entry| {
            entry.project.eq_ignore_ascii_case(project) && entry.repo.eq_ignore_ascii_case(repo)
        })
        .filter_map(|entry| entry.bitbucket_url.as_deref())
        .filter(|base| {
            base.len() <= 512
                && tauri::Url::parse(base).is_ok_and(|u| {
                    matches!(u.scheme(), "https" | "http")
                        && u.host().is_some()
                        && u.username().is_empty()
                        && u.password().is_none()
                        && u.query().is_none()
                        && u.fragment().is_none()
                        && !base.ends_with('/')
                })
        })
        .collect();
    if bases.is_empty() {
        return PrAddressFact::unknown("unknown_configured_pr_base");
    }
    let matches: Vec<_> = bases
        .iter()
        .filter_map(|base| {
            let rest = p.pr_url.strip_prefix(*base)?.strip_prefix("/projects/")?;
            if p.pr_url.len() > 1024 {
                return None;
            }
            let parts: Vec<_> = rest.split('/').collect();
            let (pr_project, pr_repo, number) = match parts.as_slice() {
                [project, "repos", repo, "pull-requests", n]
                | [
                    project,
                    "repos",
                    repo,
                    "pull-requests",
                    n,
                    "overview" | "diff" | "commits" | "activity",
                ] => (*project, *repo, *n),
                _ => return None,
            };
            if !pr_project.eq_ignore_ascii_case(project) || !pr_repo.eq_ignore_ascii_case(repo) {
                return None;
            }
            let n = number.parse::<u64>().ok()?;
            (n > 0 && n.to_string() == number).then_some(n)
        })
        .collect();
    match matches.as_slice() {
        [number] => PrAddressFact {
            state: "recorded_address_only",
            project: Some(project.into()),
            repo: Some(repo.into()),
            number: Some(*number),
            source_sha: None,
            target_sha: None,
        },
        [] => PrAddressFact::unknown("mismatched_or_invalid_address"),
        _ => PrAddressFact::unknown("ambiguous_address"),
    }
}

fn counts(values: impl Iterator<Item = String>) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for value in values {
        *m.entry(value).or_insert(0) += 1;
    }
    m
}

fn recorded_work(cfg: &TedConfig, w: &Work) -> RecordedWork {
    let analysis = analysis_fact(w);
    let mut packages = Vec::new();
    let mut sessions = Vec::new();
    let mut package_coverage = if w.packages.len() > MAX_PACKAGES {
        "oversized"
    } else {
        "recorded_scope"
    };
    let mut session_coverage = if w.sessions.len() > MAX_SESSIONS {
        "oversized"
    } else {
        "recorded_scope"
    };
    // Keep the existing Work guard and add stricter local read-model syntax.
    // If any row contains a noncanonical key, do not silently normalize it or
    // bless another sibling whose remote identity might alias that key.
    let mut review_required = w.package_bindings_need_review()
        || w.packages.len() > MAX_PACKAGES
        || w.packages.iter().any(|p| {
            !stored_id(&p.id, 'p')
                || (!p.is_planning_only()
                    && (!canonical_child(&p.subtask, &w.key)
                        || !recorded_branch(&p.branch, &p.subtask)
                        || !identifier(&p.repo)
                        || exact_repo(cfg, &p.repo).is_none()))
        });
    // Never truncate the inputs then claim uniqueness: oversized collections
    // omit all projected rows, retain only the observed count and reason.
    if w.packages.len() <= MAX_PACKAGES {
        let ids = counts(w.packages.iter().map(|p| p.id.clone()));
        let services = counts(
            w.packages
                .iter()
                .filter(|p| !p.repo.is_empty())
                .map(|p| p.repo.trim().to_ascii_lowercase()),
        );
        let repos = counts(
            w.packages
                .iter()
                .filter_map(|p| exact_repo(cfg, &p.repo).map(str::to_ascii_lowercase)),
        );
        review_required |= repos.values().any(|n| *n > 1);
        let children = counts(
            w.packages
                .iter()
                .filter(|p| !p.subtask.is_empty())
                .map(|p| p.subtask.to_ascii_uppercase()),
        );
        for (i, p) in w.packages.iter().enumerate() {
            let unique_id = stored_id(&p.id, 'p') && ids.get(&p.id) == Some(&1);
            let repo = exact_repo(cfg, &p.repo);
            let service_unique = services.get(&p.repo.to_ascii_lowercase()) == Some(&1);
            let repo_unique = repo.is_some_and(|r| repos.get(&r.to_ascii_lowercase()) == Some(&1));
            let child_syntax = canonical_child(&p.subtask, &w.key);
            let child_unique = children.get(&p.subtask.to_ascii_uppercase()) == Some(&1);
            let status_recorded = match p.status.as_str() {
                "todo" => Some("todo"),
                "doing" => Some("doing"),
                "done" => Some("done"),
                "blocked" => Some("blocked"),
                _ => None,
            };
            let mapping_valid = repo.is_some()
                && identifier(&p.repo)
                && (!cfg.jira.development.enabled
                    || w.key
                        .split_once('-')
                        .is_some_and(|(project, _)| project == cfg.jira.development.project));
            let branch_valid = child_syntax && recorded_branch(&p.branch, &p.subtask);
            let (binding, reason) = if !stored_id(&p.id, 'p') {
                ("invalid", "invalid_package_id")
            } else if !unique_id {
                ("ambiguous", "duplicate_package_id")
            } else if p.is_planning_only() {
                ("planning_only", "execution_identity_empty")
            } else if (!p.repo.is_empty() && !service_unique)
                || (repo.is_some() && !repo_unique)
                || (!p.subtask.is_empty() && !child_unique)
            {
                ("ambiguous", "duplicate_service_repository_or_child")
            } else if p.repo.is_empty() || p.subtask.is_empty() || p.branch.is_empty() {
                ("incomplete", "missing_execution_identity")
            } else if !mapping_valid {
                ("mismatch", "no_exact_configured_service_repo")
            } else if !branch_valid {
                ("mismatch", "invalid_child_or_branch")
            } else if review_required || !w.package_target_ready(&p.id) {
                ("needs_review", "local_package_binding_review_required")
            } else {
                ("current_recorded", "exact_local_binding_only")
            };
            if matches!(binding, "invalid" | "ambiguous" | "incomplete" | "mismatch")
                || status_recorded.is_none()
            {
                package_coverage = "partial";
            }
            // Retain the exact structural identifiers only when unambiguous and
            // validated. Do not return arbitrary unmapped repo or invalid branch
            // strings, package titles, notes or PR URLs.
            let repository = (unique_id && mapping_valid && service_unique && repo_unique)
                .then_some(repo)
                .flatten();
            let child = (unique_id && child_syntax && child_unique).then_some(p.subtask.clone());
            let branch = (child.is_some() && branch_valid).then_some(p.branch.clone());
            let pr = if p.pr_url.is_empty()
                || (child.is_some() && branch.is_some() && repository.is_some())
            {
                pr_address(cfg, p, repository)
            } else {
                PrAddressFact::unknown("unknown_exact_binding")
            };
            packages.push(PackageFact {
                record_row: i + 1,
                id: unique_id.then_some(p.id.clone()),
                status_recorded,
                binding,
                reason,
                service: repository.map(|_| p.repo.clone()),
                repository: repository.map(str::to_owned),
                child,
                branch,
                pr,
            });
        }
    }
    if w.sessions.len() <= MAX_SESSIONS {
        let ids = counts(w.sessions.iter().map(|s| s.id.clone()));
        // A duplicate provider UUID cannot designate one record. Never export UUIDs.
        let uuid_counts = counts(
            w.sessions
                .iter()
                .filter(|s| valid_claude_id(&s.external_id))
                .map(|s| s.external_id.to_ascii_lowercase()),
        );
        for (i, s) in w.sessions.iter().enumerate() {
            let unique_id = stored_id(&s.id, 's') && ids.get(&s.id) == Some(&1);
            let provider = match s.agent.as_str() {
                "Claude" => Some(CliProvider::Claude),
                "Copilot" => Some(CliProvider::Copilot),
                _ => None,
            };
            let unique_uuid = valid_claude_id(&s.external_id)
                && uuid_counts.get(&s.external_id.to_ascii_lowercase()) == Some(&1);
            let package_ref = packages
                .iter()
                .find(|p| p.id.as_deref() == Some(s.package.as_str()));
            let package = package_ref.map(|_| s.package.clone());
            let scope_state = if !unique_id || !unique_uuid {
                "ambiguous_or_invalid_record"
            } else if s.package.is_empty() {
                "unbound"
            } else if let Some(p) = package_ref {
                match (p.service.as_deref(), p.branch.as_deref()) {
                    (Some(repo), Some(branch)) if s.repo == repo && s.branch == branch => {
                        "recorded_match_only"
                    }
                    (Some(_), Some(_)) if !s.repo.is_empty() && !s.branch.is_empty() => "mismatch",
                    _ => "unknown",
                }
            } else {
                "unknown"
            };
            let started_at = timestamp(&s.started_at);
            let ended_at = s.ended_at.as_deref().and_then(timestamp);
            let last_recorded_at = s.last_seen_at.as_deref().and_then(timestamp);
            let valid_timestamp = started_at.is_some()
                && (s.ended_at.is_none() || ended_at.is_some())
                && (s.last_seen_at.is_none() || last_recorded_at.is_some());
            let time_state = if !valid_timestamp {
                "invalid_timestamp"
            } else if started_at
                .as_deref()
                .zip(ended_at.as_deref())
                .is_some_and(|(a, b)| !ordered_timestamps(a, b))
                || started_at
                    .as_deref()
                    .zip(last_recorded_at.as_deref())
                    .is_some_and(|(a, b)| !ordered_timestamps(a, b))
                || last_recorded_at
                    .as_deref()
                    .zip(ended_at.as_deref())
                    .is_some_and(|(a, b)| !ordered_timestamps(a, b))
            {
                "contradictory_chronology"
            } else {
                "recorded"
            };
            let record_state =
                if time_state != "recorded" || provider.is_none() || !unique_id || !unique_uuid {
                    "unknown"
                } else if ended_at.is_some() {
                    "ended_recorded"
                } else if s.cli_prepared == Some(false)
                    || s.analysis_session.as_ref().is_some_and(|m| !m.launched)
                    || s.handoff.as_ref().is_some_and(|m| !m.launched)
                {
                    "prepared_recorded"
                } else {
                    "open_recorded"
                };
            if record_state == "unknown"
                || matches!(
                    scope_state,
                    "mismatch" | "ambiguous_or_invalid_record" | "unknown"
                )
            {
                session_coverage = "partial";
            }
            sessions.push(SessionFact {
                record_row: i + 1,
                record_id: unique_id.then_some(s.id.clone()),
                provider,
                stage: s.analysis_session.as_ref().map(|m| m.stage),
                package,
                scope_state,
                record_state,
                time_state,
                started_at,
                ended_at,
                last_recorded_at,
            });
        }
    }
    RecordedWork {
        analysis,
        package_binding_revision: w.package_binding_revision,
        package_binding_digest: w.package_binding_digest(),
        binding_review_required: review_required,
        package_count: w.packages.len(),
        package_coverage,
        packages,
        session_count: w.sessions.len(),
        session_coverage,
        sessions,
    }
}

pub fn read(cfg: &TedConfig, state_dir: &Path, key: &str) -> Result<WorkReadModelV1> {
    ensure!(canonical_key(key), "Invalid exact canonical Jira story key");
    let raw = project_memory::observe_work(state_dir, key);
    let mut state = raw.state;
    let mut record_sha256 = None;
    let data = raw.data.as_deref().and_then(|bytes| {
        let work = serde_json::from_slice::<Work>(bytes)
            .ok()
            .filter(|w| w.key == key);
        if let Some(w) = work {
            record_sha256 = Some(digest(bytes));
            Some(recorded_work(cfg, &w))
        } else {
            state = SourceState::Invalid;
            None
        }
    });
    Ok(WorkReadModelV1 {
        schema: "ted.work-read-model",
        schema_version: 1,
        story: key.into(),
        scope: "exact_local_recorded_story",
        authority: "none",
        observed_at: chrono::Utc::now().to_rfc3339(),
        source: LocalSource {
            state,
            file: raw.file,
            bytes_read: raw.bytes_read,
            record_sha256,
            freshness: if state == SourceState::Recorded {
                "recorded_not_live_verified"
            } else {
                "unknown"
            },
            configuration_basis: "loaded_ted_config_not_live_file_proof",
        },
        data,
        external_facts: ExternalFacts::new(),
    })
}
