//! Historical local metadata for an explicitly selected work-session record.
//! No process probe, transcript, command, log, path, provider UUID, remote
//! query, ownership authority, mutation, retention or replay. Legacy issue
//! events have no typed session ID, so they remain separate issue context.
use crate::{
    agent_live::Evidence,
    agent_run::{Run, RunStatus},
    project_memory::{self, AgentRecord, SourceState, WorkObservation},
    work::{AgentSession, Work},
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Datelike, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;

pub const DEFAULT_LIMIT: usize = 30;
pub const MAX_LIMIT: usize = 100;
const MAX_SESSIONS: usize = 128;

#[derive(Debug, Serialize)]
struct Source {
    source: &'static str,
    state: &'static str,
    bytes_read: usize,
    sha256: Option<String>,
    attribution: &'static str,
}
impl Source {
    fn not_read(source: &'static str, attribution: &'static str) -> Self {
        Self {
            source,
            state: "not_read",
            bytes_read: 0,
            sha256: None,
            attribution,
        }
    }
    fn observation(raw: &WorkObservation, attribution: &'static str) -> Self {
        Self {
            source: raw.file,
            state: state(raw.state),
            bytes_read: raw.bytes_read,
            sha256: raw.data.as_ref().map(|bytes| digest(bytes)),
            attribution,
        }
    }
    fn invalidate(&mut self, reason: &'static str) {
        self.state = reason;
        // An invalid or unbound source must not yield a digest as a binding.
        self.sha256 = None;
    }
}
fn state(state: SourceState) -> &'static str {
    match state {
        SourceState::Recorded => "recorded",
        SourceState::Missing => "missing",
        SourceState::Unavailable => "unavailable",
        SourceState::Oversized => "oversized",
        SourceState::Changed => "changed",
        SourceState::Invalid => "invalid",
    }
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Debug, Serialize)]
struct SessionFacts {
    provider_recorded: Option<&'static str>,
    native_identity: &'static str,
    record_state: &'static str,
    chronology: &'static str,
    handoff_recorded: bool,
    analysis_stage_recorded: Option<crate::analysis_work::AnalysisStage>,
    legacy_run_recorded: bool,
}

#[derive(Debug, Serialize)]
struct SessionEvent {
    #[serde(serialize_with = "serialize_at")]
    at: DateTime<Utc>,
    kind: &'static str,
    source: &'static str,
    evidence_kind: &'static str,
}
impl SessionEvent {
    fn new(
        at: DateTime<Utc>,
        kind: &'static str,
        source: &'static str,
        evidence_kind: &'static str,
    ) -> Self {
        Self {
            at,
            kind,
            source,
            evidence_kind,
        }
    }
}

#[derive(Debug, Serialize)]
struct IssueContext {
    source: &'static str,
    state: &'static str,
    attribution: &'static str,
    bytes_read: usize,
    file_bytes: Option<u64>,
    window_start: Option<u64>,
    window_sha256: Option<String>,
    older_bytes_omitted: Option<bool>,
    incomplete_last_line: Option<bool>,
    invalid_rows: Option<usize>,
    unknown_kinds: Option<usize>,
    // Of the selected bounded complete-row set, not all older history.
    future_rows: Option<usize>,
    omitted_rows: Option<usize>,
    events: Vec<IssueEvent>,
}
impl IssueContext {
    fn not_read() -> Self {
        Self {
            source: "events.jsonl",
            state: "not_read",
            attribution: "issue_only_session_unknown",
            bytes_read: 0,
            file_bytes: None,
            window_start: None,
            window_sha256: None,
            older_bytes_omitted: None,
            incomplete_last_line: None,
            invalid_rows: None,
            unknown_kinds: None,
            future_rows: None,
            omitted_rows: None,
            events: Vec::new(),
        }
    }
}
#[derive(Debug, Serialize)]
struct IssueEvent {
    #[serde(serialize_with = "serialize_at")]
    at: DateTime<Utc>,
    kind: &'static str,
    byte_offset: u64,
    evidence_kind: &'static str,
    attribution: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Timeline {
    schema: &'static str,
    schema_version: u32,
    issue: String,
    session: String,
    scope: &'static str,
    authority: &'static str,
    live_process: &'static str,
    ownership: &'static str,
    owner_transaction_receipt: &'static str,
    consistency: &'static str,
    #[serde(serialize_with = "serialize_at")]
    observed_at: DateTime<Utc>,
    selection_state: &'static str,
    session_facts: Option<SessionFacts>,
    work_source: Source,
    native_registration: Source,
    legacy_run_receipt: Source,
    session_events: Vec<SessionEvent>,
    issue_context_limit: usize,
    issue_context: IssueContext,
}

impl Timeline {
    fn new(key: &str, session: &str, limit: usize) -> Self {
        Self {
            schema: "ted.agent-audit-timeline",
            schema_version: 1,
            issue: key.into(),
            session: session.into(),
            scope: "exact_local_work_session_with_separate_issue_context",
            authority: "none",
            live_process: "unknown_not_probed",
            ownership: "unknown_not_verified",
            owner_transaction_receipt: "unavailable_runtime_owner_transaction_not_supported",
            consistency: "bounded_per_source_recorded_observations_not_transactional",
            observed_at: Utc::now(),
            selection_state: "unknown",
            session_facts: None,
            work_source: Source::not_read("work.json", "exact_selected_record"),
            native_registration: Source::not_read(
                "agent-live record",
                "exact_selected_registration_only",
            ),
            legacy_run_receipt: Source::not_read(
                "agent-runs record",
                "exact_bidirectional_legacy_run_only",
            ),
            session_events: Vec::new(),
            issue_context_limit: limit,
            issue_context: IssueContext::not_read(),
        }
    }
}

fn canonical_key(key: &str) -> bool {
    key.len() <= 80
        && crate::radar_bridge::valid_issue_key(key)
        && key
            .split_once('-')
            .is_some_and(|(_, n)| !n.starts_with('0'))
}
fn canonical_session(id: &str) -> bool {
    id.strip_prefix('s').is_some_and(|n| {
        !n.is_empty()
            && n.len() <= 10
            && !n.starts_with('0')
            && n.bytes().all(|b| b.is_ascii_digit())
    })
}
fn serialize_at<S: serde::Serializer>(
    at: &DateTime<Utc>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&at.to_rfc3339())
}
fn timestamp(s: &str) -> Option<DateTime<Utc>> {
    // Offsets can cross the four-digit RFC3339 year boundary during UTC
    // normalization. Reject rather than emit an unparseable expanded date.
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.to_utc())
        .filter(|t| (0..=9999).contains(&t.year()))
}
fn optional_time(s: Option<&str>) -> Option<Option<DateTime<Utc>>> {
    match s {
        None => Some(None),
        Some(s) => timestamp(s).map(Some),
    }
}
fn provider(s: &AgentSession) -> Option<&'static str> {
    match s.agent.as_str() {
        "Claude" => Some("claude"),
        "Copilot" => Some("copilot"),
        _ => None,
    }
}
fn native_identity(w: &Work, s: &AgentSession) -> &'static str {
    if provider(s).is_none()
        || !crate::workspace::valid_claude_id(&s.external_id)
        || s.cwd.as_ref().is_none_or(|p| !p.is_absolute())
        || s.cwd
            .as_ref()
            .and_then(|p| p.to_str())
            .is_none_or(|p| p.is_empty() || p.len() > 4096 || p.chars().any(char::is_control))
    {
        "unknown_legacy_or_unbound"
    } else if w
        .sessions
        .iter()
        .filter(|other| other.external_id.eq_ignore_ascii_case(&s.external_id))
        .count()
        != 1
    {
        "ambiguous"
    } else {
        "exact_local_binding_only"
    }
}

fn work_facts(
    w: &Work,
    s: &AgentSession,
    cutoff: DateTime<Utc>,
    events: &mut Vec<SessionEvent>,
) -> SessionFacts {
    let start = timestamp(&s.started_at);
    let last = optional_time(s.last_seen_at.as_deref());
    let end = optional_time(s.ended_at.as_deref());
    let chronology = match (start, last, end) {
        (Some(a), Some(b), Some(c))
            if a > cutoff || b.is_some_and(|t| t > cutoff) || c.is_some_and(|t| t > cutoff) =>
        {
            "unknown_future_timestamps"
        }
        (Some(a), Some(b), Some(c))
            if b.is_none_or(|b| a <= b) && c.is_none_or(|c| a <= c && b.is_none_or(|b| b <= c)) =>
        {
            let add =
                |at, kind| SessionEvent::new(at, kind, "work.json", "session_recorded_metadata");
            events.push(add(a, "session_created_recorded"));
            if let Some(b) = b {
                events.push(add(b, "session_activity_recorded"));
            }
            if let Some(c) = c {
                events.push(add(c, "session_closed_recorded"));
            }
            "recorded_order_only"
        }
        _ => "unknown_invalid_or_contradictory_timestamps",
    };
    let record_state = if chronology != "recorded_order_only" {
        "unknown"
    } else if s.ended_at.is_some() {
        "closed_recorded"
    } else if s.cli_prepared == Some(false)
        || s.handoff.as_ref().is_some_and(|h| !h.launched)
        || s.analysis_session.as_ref().is_some_and(|a| !a.launched)
    {
        "prepared_recorded"
    } else {
        "open_recorded"
    };
    SessionFacts {
        provider_recorded: provider(s),
        native_identity: native_identity(w, s),
        record_state,
        chronology,
        handoff_recorded: s.handoff.is_some(),
        analysis_stage_recorded: s.analysis_session.as_ref().map(|a| a.stage),
        legacy_run_recorded: s.run_id.is_some(),
    }
}

fn observe_native(
    state_dir: &Path,
    key: &str,
    s: &AgentSession,
    identity: &'static str,
    cutoff: DateTime<Utc>,
    events: &mut Vec<SessionEvent>,
) -> Source {
    let attribution = "exact_selected_registration_only";
    if identity != "exact_local_binding_only" {
        let mut out = Source::not_read("agent-live record", attribution);
        out.state = identity;
        return out;
    }
    let raw = project_memory::observe_agent_record(
        state_dir,
        AgentRecord::NativeRegistration,
        &s.external_id,
    );
    let mut out = Source::observation(&raw, attribution);
    let Some(bytes) = raw.data.as_deref() else {
        return out;
    };
    let Ok(e) = serde_json::from_slice::<Evidence>(bytes) else {
        out.invalidate("invalid");
        return out;
    };
    if e.schema_version != 1
        || e.pid == 0
        || e.kind != "workspace_session"
        || !e.native_session_id.eq_ignore_ascii_case(&s.external_id)
        || Some(e.provider.as_str()) != provider(s)
        || e.issue.as_deref() != Some(key)
        || e.record_id != s.id
        || s.cwd.as_ref().and_then(|p| p.to_str()) != Some(e.cwd.as_str())
    {
        out.invalidate("binding_mismatch");
        return out;
    }
    let (Some(start), Some(end)) = (
        timestamp(&e.registered_at),
        optional_time(e.ended_at.as_deref()),
    ) else {
        out.invalidate("invalid_timestamp");
        return out;
    };
    if start > cutoff || end.is_some_and(|end| end > cutoff) {
        out.invalidate("future_timestamp");
        return out;
    }
    if end.is_some_and(|end| end < start) {
        out.invalidate("contradictory_timestamps");
        return out;
    }
    let add = |at, kind| {
        SessionEvent::new(
            at,
            kind,
            "agent-live record",
            "native_registration_record_not_current_process_proof",
        )
    };
    events.push(add(start, "native_registration_recorded"));
    if let Some(end) = end {
        events.push(add(end, "native_registration_ended_recorded"));
    }
    out.state = "recorded_exact_binding";
    out
}

fn observe_run(
    state_dir: &Path,
    key: &str,
    w: &Work,
    s: &AgentSession,
    cutoff: DateTime<Utc>,
    events: &mut Vec<SessionEvent>,
) -> Source {
    let attribution = "exact_bidirectional_legacy_run_only";
    let mut out = Source::not_read("agent-runs record", attribution);
    let Some(id) = s.run_id.as_deref() else {
        out.state = "no_link_recorded";
        return out;
    };
    if !project_memory::valid_legacy_run_id(id)
        || w.sessions
            .iter()
            .filter(|other| other.run_id.as_deref() == Some(id))
            .count()
            != 1
    {
        out.state = "ambiguous_or_invalid_link";
        return out;
    }
    let raw = project_memory::observe_agent_record(state_dir, AgentRecord::LegacyRun, id);
    out = Source::observation(&raw, attribution);
    let Some(bytes) = raw.data.as_deref() else {
        return out;
    };
    let Ok(run) = serde_json::from_slice::<Run>(bytes) else {
        out.invalidate("invalid");
        return out;
    };
    if run.id != id
        || run.story.as_deref() != Some(key)
        || run.work_session_id.as_deref() != Some(s.id.as_str())
        || s.cwd
            .as_ref()
            .filter(|p| p.is_absolute())
            .and_then(|p| p.to_str())
            .is_none_or(|cwd| cwd.is_empty() || run.dir.to_str() != Some(cwd))
    {
        out.invalidate("binding_mismatch");
        return out;
    }
    let (Some(start), Some(end)) = (
        timestamp(&run.started_at),
        optional_time(run.finished_at.as_deref()),
    ) else {
        out.invalidate("invalid_timestamp");
        return out;
    };
    if start > cutoff || end.is_some_and(|end| end > cutoff) {
        out.invalidate("future_timestamp");
        return out;
    }
    if end.is_some_and(|end| end < start)
        || matches!(run.status, RunStatus::Running) != end.is_none()
    {
        out.invalidate("contradictory_record");
        return out;
    }
    let add = |at, kind| {
        SessionEvent::new(
            at,
            kind,
            "agent-runs record",
            "legacy_launcher_record_not_current_process_proof",
        )
    };
    events.push(add(start, "legacy_run_started_recorded"));
    if let Some(end) = end {
        let kind = match run.status {
            RunStatus::Done => "legacy_run_done_recorded",
            RunStatus::Failed => "legacy_run_failed_recorded",
            RunStatus::Stopped => "legacy_run_stopped_recorded",
            RunStatus::Launched => "legacy_launcher_returned_recorded",
            RunStatus::Running => unreachable!("running receipt has no finish timestamp"),
        };
        events.push(add(end, kind));
    }
    out.state = "recorded_exact_binding";
    out
}

fn issue_context(state_dir: &Path, key: &str, limit: usize, cutoff: DateTime<Utc>) -> IssueContext {
    let observed = project_memory::observe_history(state_dir, key, limit);
    let mut out = IssueContext::not_read();
    out.state = state(observed.state);
    out.bytes_read = observed.bytes_read;
    let Some(history) = observed.data else {
        return out;
    };
    out.file_bytes = Some(history.file_bytes);
    out.window_start = Some(history.window_start);
    out.window_sha256 = Some(history.window_sha256);
    out.older_bytes_omitted = Some(history.older_bytes_omitted);
    out.incomplete_last_line = Some(history.incomplete_last_line);
    out.invalid_rows = Some(history.invalid_rows);
    out.unknown_kinds = Some(history.unknown_kinds);
    out.omitted_rows = Some(history.omitted_rows);
    if history.older_bytes_omitted
        || history.incomplete_last_line
        || history.invalid_rows > 0
        || history.unknown_kinds > 0
        || history.omitted_rows > 0
    {
        out.state = "partial_recorded";
    }
    let mut future_rows = 0;
    let mut invalid_normalized = 0;
    out.events = history
        .events
        .into_iter()
        .filter_map(|e| {
            let Some(at) = timestamp(&e.at) else {
                // project_memory already normalized the legacy event. A
                // boundary-crossing offset may yield an expanded UTC year.
                // It must count as missing evidence, never silently disappear.
                invalid_normalized += 1;
                return None;
            };
            if at > cutoff {
                future_rows += 1;
                return None;
            }
            Some(IssueEvent {
                at,
                kind: e.kind,
                byte_offset: e.byte_offset,
                evidence_kind: "legacy_issue_jsonl_metadata",
                attribution: "issue_only_session_unknown",
            })
        })
        .collect();
    out.future_rows = Some(future_rows);
    out.invalid_rows = Some(history.invalid_rows + invalid_normalized);
    if future_rows > 0 || invalid_normalized > 0 {
        out.state = "partial_recorded";
    }
    out.events.sort_by_key(|e| (e.at, e.byte_offset));
    out
}

pub fn read(state_dir: &Path, key: &str, session: &str, limit: usize) -> Result<Timeline> {
    read_with_recheck(state_dir, key, session, limit, || {})
}
fn read_with_recheck(
    state_dir: &Path,
    key: &str,
    session: &str,
    limit: usize,
    before_recheck: impl FnOnce(),
) -> Result<Timeline> {
    ensure!(canonical_key(key), "Invalid exact canonical Jira story key");
    ensure!(
        canonical_session(session),
        "Invalid exact local session record id"
    );
    ensure!(
        (1..=MAX_LIMIT).contains(&limit),
        "Audit issue context limit must be 1-100"
    );
    let mut out = Timeline::new(key, session, limit);
    let observed = project_memory::observe_work(state_dir, key);
    out.work_source = Source::observation(&observed, "exact_selected_record");
    let Some(bytes) = observed.data.as_deref() else {
        out.selection_state = state(observed.state);
        return Ok(out);
    };
    let Ok(w) = serde_json::from_slice::<Work>(bytes) else {
        out.work_source.invalidate("invalid");
        out.selection_state = "invalid_work";
        return Ok(out);
    };
    if w.key != key {
        out.work_source.invalidate("binding_mismatch");
        out.selection_state = "work_key_mismatch";
        return Ok(out);
    }
    if w.sessions.len() > MAX_SESSIONS {
        out.selection_state = "oversized_session_scope";
        return Ok(out);
    }
    let mut selected = w.sessions.iter().filter(|s| s.id == session);
    let Some(s) = selected.next() else {
        out.selection_state = "session_missing";
        return Ok(out);
    };
    if selected.next().is_some() {
        out.selection_state = "session_ambiguous";
        return Ok(out);
    }
    out.selection_state = "exact_local_record";
    // Every source is compared to the same initial observation cutoff.
    // A timestamp later than that is unverified history, even if it might
    // be attributable to concurrent updates or wall-clock adjustment.
    let cutoff = out.observed_at;
    let facts = work_facts(&w, s, cutoff, &mut out.session_events);
    out.native_registration = observe_native(
        state_dir,
        key,
        s,
        facts.native_identity,
        cutoff,
        &mut out.session_events,
    );
    out.legacy_run_receipt = observe_run(state_dir, key, &w, s, cutoff, &mut out.session_events);
    out.session_facts = Some(facts);
    out.issue_context = issue_context(state_dir, key, limit, cutoff);
    // Do not attach separately read receipts to a record that changed while
    // assembling this view. Equal bytes only, not a transactional guarantee.
    before_recheck();
    let recheck = project_memory::observe_work(state_dir, key);
    if recheck.state != SourceState::Recorded || recheck.data.as_deref() != Some(bytes) {
        let mut changed = Timeline::new(key, session, limit);
        changed.observed_at = cutoff;
        changed.selection_state = "work_changed_during_observation";
        changed.work_source.state = "changed";
        return Ok(changed);
    }
    // Equal recorded timestamps retain source insertion/field order; never
    // invent a causal ordering between independently observed sources.
    out.session_events.sort_by_key(|e| e.at);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn changed_work_binding_drops_the_assembled_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let dir = state.join("work/DEMO-1");
        std::fs::create_dir_all(&dir).unwrap();
        let work = dir.join("work.json");
        std::fs::write(&work,json!({"key":"DEMO-1","sessions":[{"id":"s1","agent":"Claude","started_at":"2020-12-30T05:00:00Z"}]}).to_string()).unwrap();
        let v = read_with_recheck(&state, "DEMO-1", "s1", 5, || {
            std::fs::write(&work, json!({"key":"DEMO-1","sessions":[]}).to_string()).unwrap();
        })
        .unwrap();
        assert_eq!(v.selection_state, "work_changed_during_observation");
        assert_eq!(v.work_source.state, "changed");
        assert!(v.session_facts.is_none() && v.session_events.is_empty());
        assert_eq!(v.native_registration.state, "not_read");
        assert_eq!(v.issue_context.state, "not_read");
    }
}
