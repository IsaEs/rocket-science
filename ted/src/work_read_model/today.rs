//! Local-only Today queue; a deterministic advisory projection, not a task runner.
use super::*;
use chrono::{DateTime, Utc};

pub const MAX_STORIES: usize = 16;
const MAX_ROWS: usize = 5;
const SESSION_STALE_HOURS: i64 = 24;

#[derive(Debug, Serialize)]
pub struct TodayQueueV1 {
    schema: &'static str,
    schema_version: u8,
    scope: &'static str,
    authority: &'static str,
    observed_at: String,
    story_count: usize,
    candidate_count: usize,
    omitted_count: usize,
    rows: Vec<Row>,
}

#[derive(Debug, Serialize)]
struct Row {
    priority: u8,
    category: &'static str,
    state: &'static str,
    reason: &'static str,
    next_action: &'static str,
    link: StoryLink,
    evidence: Evidence,
}

#[derive(Debug, Serialize)]
struct StoryLink {
    kind: &'static str,
    story: String,
}

#[derive(Debug, Serialize)]
struct Evidence {
    observed_at: String,
    source_freshness: &'static str,
    configuration_basis: &'static str,
    source_state: SourceState,
    source_sha256: Option<String>,
    analysis_revision: Option<u64>,
    draft_digest: Option<String>,
    approval_revision: Option<u64>,
    approval_draft_digest: Option<String>,
    package_binding_revision: Option<u64>,
    package_binding_digest: Option<String>,
    package_count: Option<usize>,
    blocked_count: Option<usize>,
    local_session_last_recorded_at: Option<String>,
    remote_progress: &'static str,
}

type Decision = (u8, &'static str, &'static str, &'static str, &'static str);
fn project(model: WorkReadModelV1, now: DateTime<Utc>) -> Row {
    let data = model.data.as_ref();
    let blocked_count = data.and_then(|d| {
        (d.package_coverage == "recorded_scope"
            && d.packages.iter().all(|p| p.status_recorded.is_some()))
        .then(|| {
            d.packages
                .iter()
                .filter(|p| p.status_recorded == Some("blocked"))
                .count()
        })
    });
    let blocked_seen = data.is_some_and(|d| {
        d.packages
            .iter()
            .any(|p| p.status_recorded == Some("blocked"))
    });
    // Only a validated, exact local ongoing record can supply an age signal.
    // Even recent bookkeeping is never proof of live ownership or progress.
    let session_timestamp = data.and_then(|d| {
        if d.session_coverage != "recorded_scope" {
            return None;
        }
        let open: Vec<_> = d
            .sessions
            .iter()
            .filter(|s| s.record_state == "open_recorded")
            .collect();
        if open.is_empty()
            || open
                .iter()
                .any(|s| s.scope_state != "recorded_match_only" || s.last_recorded_at.is_none())
        {
            return None;
        }
        let times: Option<Vec<_>> = open
            .iter()
            .map(|s| {
                let at = DateTime::parse_from_rfc3339(s.last_recorded_at.as_deref()?)
                    .ok()?
                    .to_utc();
                (at <= now).then_some(at)
            })
            .collect();
        times?.into_iter().max()
    });
    let decision: Decision = match data {
        None if model.source.state == SourceState::Missing => (
            2,
            "approval",
            "missing",
            "no_local_work_record",
            "inspect_local_refinement",
        ),
        None => (
            1,
            "safety_hold",
            "unknown",
            "local_source_unavailable_or_invalid",
            "inspect_local_record",
        ),
        Some(_) if blocked_seen => (
            1,
            "safety_hold",
            "blocked_recorded",
            "local_package_blocked",
            "inspect_recorded_blockers",
        ),
        Some(d) if matches!(d.analysis.state, "ambiguous" | "invalid") => (
            1,
            "safety_hold",
            "unknown",
            d.analysis.reason,
            "inspect_refinement_record",
        ),
        Some(d) if d.analysis.state != "current_recorded" => (
            2,
            "approval",
            d.analysis.state,
            d.analysis.reason,
            "inspect_refinement_approval",
        ),
        Some(d) if d.analysis.same_session_scope == "not_observed" => (
            2,
            "approval",
            "unknown",
            "same_session_scope_not_observed",
            "verify_approved_session_scope",
        ),
        Some(d)
            if d.binding_review_required
                || d.package_coverage != "recorded_scope"
                || d.packages.iter().any(|p| p.binding != "current_recorded") =>
        {
            (
                3,
                "package_identity_review",
                "review_required",
                "local_package_scope_not_exact",
                "inspect_package_binding",
            )
        }
        Some(d) if d.packages.is_empty() => (
            5,
            "next_action",
            "recorded",
            "no_recorded_packages",
            "inspect_approved_scope_for_packages",
        ),
        Some(d)
            if d.packages.iter().all(|p| {
                p.status_recorded == Some("todo") && p.pr.state == "missing_local_address"
            }) && d.session_count == 0 =>
        {
            (
                5,
                "next_action",
                "recorded",
                "local_packages_recorded_todo",
                "inspect_development_preflight_requirements",
            )
        }
        Some(_)
            if session_timestamp.is_some_and(|at| {
                now.signed_duration_since(at) >= chrono::Duration::hours(SESSION_STALE_HOURS)
            }) =>
        {
            (
                4,
                "recorded_progress",
                "stale",
                "local_session_activity_record_at_least_24h_old",
                "verify_progress_from_authoritative_sources",
            )
        }
        Some(_) => (
            4,
            "recorded_progress",
            "unknown",
            "current_progress_not_observed",
            "verify_progress_from_authoritative_sources",
        ),
    };
    Row {
        priority: decision.0,
        category: decision.1,
        state: decision.2,
        reason: decision.3,
        next_action: decision.4,
        link: StoryLink {
            kind: "local_story",
            story: model.story,
        },
        evidence: Evidence {
            observed_at: model.observed_at,
            source_freshness: model.source.freshness,
            configuration_basis: model.source.configuration_basis,
            source_state: model.source.state,
            source_sha256: model.source.record_sha256,
            analysis_revision: data.and_then(|d| d.analysis.revision),
            draft_digest: data.and_then(|d| d.analysis.draft_digest.clone()),
            approval_revision: data.and_then(|d| d.analysis.approval_revision),
            approval_draft_digest: data.and_then(|d| d.analysis.approval_draft_digest.clone()),
            package_binding_revision: data.map(|d| d.package_binding_revision),
            package_binding_digest: data.map(|d| d.package_binding_digest.clone()),
            package_count: data.map(|d| d.package_count),
            blocked_count,
            local_session_last_recorded_at: session_timestamp.map(|at| at.to_rfc3339()),
            remote_progress: "unknown",
        },
    }
}

pub fn read(cfg: &TedConfig, state_dir: &Path, keys: &[String]) -> Result<TodayQueueV1> {
    ensure!(
        !keys.is_empty() && keys.len() <= MAX_STORIES,
        "Today scope requires 1–16 exact story keys"
    );
    // Validate the complete request before reading any record. Dedupe exact
    // repeated keys; do not normalize aliases or discover other work.
    ensure!(
        keys.iter().all(|key| canonical_key(key)),
        "Invalid exact canonical Jira story key"
    );
    let unique: BTreeSet<_> = keys.iter().collect();
    let mut rows = Vec::new();
    let now = Utc::now();
    for key in unique {
        let model = super::read(cfg, state_dir, key)?;
        rows.push(project(model, now));
    }
    rows.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.link.story.cmp(&b.link.story))
    });
    let count = rows.len();
    rows.truncate(MAX_ROWS);
    Ok(TodayQueueV1 {
        schema: "ted.today-local-queue",
        schema_version: 1,
        scope: "explicit_local_story_keys_only_non_atomic_observations",
        authority: "none",
        observed_at: Utc::now().to_rfc3339(),
        story_count: count,
        candidate_count: count,
        omitted_count: count - rows.len(),
        rows,
    })
}
