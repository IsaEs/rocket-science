//! Bounded, issue-specific index of existing TED work records. Source metadata
//! is local recorded history, never authorization or verified Git/process state.
//! Free-form text and provider identifiers/paths/URLs are intentionally omitted,
//! rather than relying on keyword masking to detect every possible secret.
use crate::{
    analysis_work::AnalysisStage, radar_bridge::valid_issue_key, work::Work, workspace::CliProvider,
};
use anyhow::{Result, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, File, Metadata, OpenOptions},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{ErrorKind, Read, Seek, SeekFrom},
    path::Path,
};

pub const DEFAULT_LIMIT: usize = 30;
pub const MAX_LIMIT: usize = 100;
const MAX_WORK_BYTES: u64 = 4 * 1024 * 1024;
const MAX_HISTORY_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum SourceState {
    Recorded,
    Missing,
    Unavailable,
    Oversized,
    Changed,
    Invalid,
}

#[derive(Debug, Serialize)]
struct Source<T> {
    state: SourceState,
    // Expose only issue-scoped relative source labels, never filesystem paths.
    file: &'static str,
    bytes_read: usize,
    data: Option<T>,
}
impl<T> Source<T> {
    fn absent(file: &'static str, state: SourceState) -> Self {
        Self {
            state,
            file,
            bytes_read: 0,
            data: None,
        }
    }
}

#[derive(Debug, Serialize)]
struct Analysis {
    revision: u64,
    updated_at: Option<String>,
    approval_revision: Option<u64>,
    reviewed_at: Option<String>,
    current_approval: bool,
    open_questions: bool,
    accepted_questions: Option<bool>,
}

#[derive(Debug, Serialize)]
struct Package {
    id: String,
    status: &'static str,
    subtask: Option<String>,
    pr_link_recorded: bool,
}

#[derive(Debug, Serialize)]
struct Session {
    id: String,
    provider_recorded: Option<CliProvider>,
    stage: Option<AnalysisStage>,
    package: Option<String>,
    started_at: Option<String>,
    last_recorded_at: Option<String>,
    ended_at: Option<String>,
    record_status: &'static str,
    checkpoint_recorded: bool,
    next_action_recorded: bool,
}

#[derive(Debug, Serialize)]
struct WorkIndex {
    /// Digest binds this summary to the exact bytes observed, not a Git revision.
    record_sha256: String,
    plan_updated_at: Option<String>,
    analysis: Option<Analysis>,
    package_records: usize,
    session_records: usize,
    invalid_records: usize,
    omitted_packages: usize,
    omitted_sessions: usize,
    packages: Vec<Package>,
    sessions: Vec<Session>,
}

#[derive(Debug, Deserialize)]
struct EventMetadata {
    at: String,
    kind: String,
    // We validate the textual field exists, but never serialize it.
    #[serde(rename = "text")]
    _text: String,
}

#[derive(Debug, Serialize)]
struct Event {
    at: String,
    kind: &'static str,
    /// Offset of the complete observed JSONL record inside events.jsonl.
    byte_offset: u64,
}

#[derive(Debug, Serialize)]
struct History {
    file_bytes: u64,
    window_start: u64,
    window_sha256: String,
    older_bytes_omitted: bool,
    incomplete_last_line: bool,
    invalid_rows: usize,
    unknown_kinds: usize,
    omitted_rows: usize,
    events: Vec<Event>,
}

#[derive(Debug, Serialize)]
pub struct Snapshot {
    schema_version: u32,
    key: String,
    scope: &'static str,
    trust: &'static str,
    text_policy: &'static str,
    live_process_state: &'static str,
    git_revision: &'static str,
    consistency: &'static str,
    limit: usize,
    partial: bool,
    work: Source<WorkIndex>,
    history: Source<History>,
}

fn timestamp(value: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|t| t.to_utc().to_rfc3339())
}
fn id(value: &str, prefix: char) -> bool {
    value.strip_prefix(prefix).is_some_and(|digits| {
        !digits.is_empty()
            && !digits.starts_with('0')
            && digits.len() <= 10
            && digits.bytes().all(|b| b.is_ascii_digit())
    })
}
fn distinct_ids<'a>(ids: impl Iterator<Item = &'a str>, prefix: char) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for value in ids.filter(|v| id(v, prefix)) {
        *counts.entry(value.into()).or_default() += 1;
    }
    counts
}

fn make_index(key: &str, bytes: &[u8], limit: usize) -> Result<WorkIndex> {
    let record: Work = serde_json::from_slice(bytes)?;
    ensure!(record.key == key, "Mismatched issue metadata");
    let package_ids = distinct_ids(record.packages.iter().map(|p| p.id.as_str()), 'p');
    let session_ids = distinct_ids(record.sessions.iter().map(|s| s.id.as_str()), 's');
    let mut invalid = 0;
    let packages: Vec<_> = record
        .packages
        .iter()
        .rev()
        .filter_map(|p| {
            if package_ids.get(&p.id) != Some(&1) {
                invalid += 1;
                return None;
            }
            let status = match p.status.as_str() {
                "todo" => "todo",
                "doing" => "doing",
                "done" => "done",
                "blocked" => "blocked",
                _ => {
                    invalid += 1;
                    "unknown"
                }
            };
            let subtask = if p.subtask.is_empty() {
                None
            } else if p.subtask.len() <= 100 && valid_issue_key(&p.subtask) {
                Some(p.subtask.clone())
            } else {
                invalid += 1;
                None
            };
            Some(Package {
                id: p.id.clone(),
                status,
                subtask,
                pr_link_recorded: !p.pr_url.is_empty(),
            })
        })
        .collect();

    let sessions: Vec<_> = record
        .sessions
        .iter()
        .rev()
        .filter_map(|s| {
            if session_ids.get(&s.id) != Some(&1) {
                invalid += 1;
                return None;
            }
            let package = if s.package.is_empty() {
                None
            } else if package_ids.get(&s.package) == Some(&1) {
                Some(s.package.clone())
            } else {
                invalid += 1;
                None
            };
            let started_at = timestamp(&s.started_at);
            let last_recorded_at = s.last_seen_at.as_deref().and_then(timestamp);
            let ended_at = s.ended_at.as_deref().and_then(timestamp);
            let bad_time = started_at.is_none()
                || (s.last_seen_at.is_some() && last_recorded_at.is_none())
                || (s.ended_at.is_some() && ended_at.is_none());
            if bad_time {
                invalid += 1;
            }
            let record_status = if bad_time {
                "unknown"
            } else if ended_at.is_some() {
                "ended_recorded"
            } else if s.cli_prepared == Some(false)
                || s.analysis_session.as_ref().is_some_and(|a| !a.launched)
                || s.handoff.as_ref().is_some_and(|h| !h.launched)
            {
                "prepared_recorded"
            } else {
                "open_recorded"
            };
            Some(Session {
                id: s.id.clone(),
                provider_recorded: CliProvider::for_session(s),
                stage: s.analysis_session.as_ref().map(|a| a.stage),
                package,
                started_at,
                last_recorded_at,
                ended_at,
                record_status,
                checkpoint_recorded: !s.checkpoint.trim().is_empty(),
                next_action_recorded: !s.next_action.trim().is_empty(),
            })
        })
        .collect();
    let plan_updated_at = record.plan_updated_at.as_deref().and_then(timestamp);
    if record.plan_updated_at.is_some() && plan_updated_at.is_none() {
        invalid += 1;
    }
    let analysis = record.analysis.as_ref().map(|a| {
        let updated_at = a.updated_at.as_deref().and_then(timestamp);
        let reviewed_at = a.approval.as_ref().and_then(|a| timestamp(&a.reviewed_at));
        if (a.updated_at.is_some() && updated_at.is_none())
            || (a.approval.is_some() && reviewed_at.is_none())
        {
            invalid += 1;
        }
        Analysis {
            revision: a.revision,
            updated_at,
            approval_revision: a.approval.as_ref().map(|a| a.revision),
            reviewed_at,
            current_approval: a.ready(),
            open_questions: !a.draft.open_questions.trim().is_empty(),
            accepted_questions: a.approval.as_ref().map(|a| a.accepted_questions),
        }
    });
    Ok(WorkIndex {
        record_sha256: format!("{:x}", Sha256::digest(bytes)),
        plan_updated_at,
        analysis,
        package_records: record.packages.len(),
        session_records: record.sessions.len(),
        invalid_records: invalid,
        omitted_packages: packages.len().saturating_sub(limit),
        omitted_sessions: sessions.len().saturating_sub(limit),
        packages: packages.into_iter().take(limit).collect(),
        sessions: sessions.into_iter().take(limit).collect(),
    })
}

fn open_dir(dir: &Dir, name: &Path) -> Result<Dir, SourceState> {
    let meta = dir.symlink_metadata(name).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            SourceState::Missing
        } else {
            SourceState::Unavailable
        }
    })?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(SourceState::Unavailable);
    }
    dir.open_dir_nofollow(name).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            SourceState::Missing
        } else {
            SourceState::Unavailable
        }
    })
}

fn issue_dir(state_dir: &Path, key: &str) -> Result<Dir, SourceState> {
    // Ancestors belong to the configured state root; verify the root itself and
    // every descendant without following a symlink/junction.
    let abs = std::path::absolute(state_dir).map_err(|_| SourceState::Unavailable)?;
    let parent = abs.parent().ok_or(SourceState::Unavailable)?;
    let leaf = abs.file_name().ok_or(SourceState::Unavailable)?;
    let parent = Dir::open_ambient_dir(parent, ambient_authority()).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            SourceState::Missing
        } else {
            SourceState::Unavailable
        }
    })?;
    let root = open_dir(&parent, Path::new(leaf))?;
    open_dir(&open_dir(&root, Path::new("work"))?, Path::new(key))
}

fn regular(dir: &Dir, name: &str) -> Result<(File, Metadata), SourceState> {
    let before = dir.symlink_metadata(name).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            SourceState::Missing
        } else {
            SourceState::Unavailable
        }
    })?;
    if !before.is_file() || before.file_type().is_symlink() || before.nlink() != 1 {
        return Err(SourceState::Unavailable);
    }
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    let file = dir
        .open_with(name, &opts)
        .map_err(|_| SourceState::Unavailable)?;
    let meta = file.metadata().map_err(|_| SourceState::Unavailable)?;
    if !meta.is_file() || meta.nlink() != 1 || !same(&before, &meta) {
        return Err(SourceState::Changed);
    }
    Ok((file, meta))
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.modified()
            .ok()
            .zip(b.modified().ok())
            .is_some_and(|(a, b)| a == b)
}
fn stable(dir: &Dir, name: &str, before: &Metadata, file: &File) -> bool {
    file.metadata()
        .ok()
        .zip(dir.symlink_metadata(name).ok())
        .is_some_and(|(a, b)| {
            a.nlink() == 1
                && b.nlink() == 1
                && b.is_file()
                && !b.file_type().is_symlink()
                && same(before, &a)
                && same(before, &b)
        })
}

fn read_work(dir: &Dir, key: &str, limit: usize) -> Source<WorkIndex> {
    let name = "work.json";
    let (mut file, meta) = match regular(dir, name) {
        Ok(v) => v,
        Err(e) => return Source::absent(name, e),
    };
    if meta.len() > MAX_WORK_BYTES {
        return Source::absent(name, SourceState::Oversized);
    }
    let mut bytes = Vec::new();
    if (&mut file)
        .take(MAX_WORK_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Source::absent(name, SourceState::Unavailable);
    }
    let state = if bytes.len() as u64 != meta.len() || !stable(dir, name, &meta, &file) {
        SourceState::Changed
    } else {
        SourceState::Recorded
    };
    let data = if state == SourceState::Recorded {
        make_index(key, &bytes, limit).ok()
    } else {
        None
    };
    Source {
        state: if state == SourceState::Recorded && data.is_none() {
            SourceState::Invalid
        } else {
            state
        },
        file: name,
        bytes_read: bytes.len(),
        data,
    }
}

fn read_history(dir: &Dir, limit: usize) -> Source<History> {
    let name = "events.jsonl";
    let (mut file, meta) = match regular(dir, name) {
        Ok(v) => v,
        Err(e) => return Source::absent(name, e),
    };
    // Read an extra byte immediately before the window so we know whether the
    // first record is complete. Do not parse a suffix of a JSONL record.
    let start = meta.len().saturating_sub(MAX_HISTORY_BYTES);
    let read_from = start.saturating_sub(1);
    let mut raw = Vec::new();
    if file.seek(SeekFrom::Start(read_from)).is_err()
        || (&mut file)
            .take(meta.len() - read_from)
            .read_to_end(&mut raw)
            .is_err()
    {
        return Source::absent(name, SourceState::Unavailable);
    }
    if raw.len() as u64 != meta.len() - read_from || !stable(dir, name, &meta, &file) {
        return Source {
            state: SourceState::Changed,
            file: name,
            bytes_read: raw.len(),
            data: None,
        };
    }
    let (window, mut offset, discard_first) = if start > 0 {
        (&raw[1..], start, raw[0] != b'\n')
    } else {
        (&raw[..], 0, false)
    };
    let mut history = History {
        file_bytes: meta.len(),
        window_start: start,
        window_sha256: format!("{:x}", Sha256::digest(window)),
        older_bytes_omitted: start > 0,
        incomplete_last_line: !window.is_empty() && !window.ends_with(b"\n"),
        invalid_rows: 0,
        unknown_kinds: 0,
        omitted_rows: 0,
        events: Vec::new(),
    };
    for (i, line) in window.split_inclusive(|b| *b == b'\n').enumerate() {
        let byte_offset = offset;
        offset += line.len() as u64;
        if (i == 0 && discard_first) || !line.ends_with(b"\n") {
            continue;
        }
        let frame = serde_json::from_slice::<EventMetadata>(line).ok();
        match frame.and_then(|e| timestamp(&e.at).map(|at| (at, e.kind))) {
            Some((at, kind)) => {
                let kind = match kind.as_str() {
                    "note" => "note",
                    "plan" => "plan",
                    "package" => "package",
                    "session" => "session",
                    "checkpoint" => "checkpoint",
                    "analysis" => "analysis",
                    _ => {
                        history.unknown_kinds += 1;
                        "unknown"
                    }
                };
                history.events.push(Event {
                    at,
                    kind,
                    byte_offset,
                });
            }
            None => history.invalid_rows += 1,
        }
    }
    history.omitted_rows = history.events.len().saturating_sub(limit);
    history.events.reverse();
    history.events.truncate(limit);
    Source {
        state: SourceState::Recorded,
        file: name,
        bytes_read: raw.len(),
        data: Some(history),
    }
}

/// Reads only the explicitly requested issue's work.json and a bounded tail of
/// events.jsonl. Never enumerates other issues, providers, Git or process state.
/// Each source verifies a stable per-file read; cross-source consistency is not
/// guaranteed and a changed source has no data, rather than reporting stale facts.
pub fn snapshot(state_dir: &Path, key: &str, limit: usize) -> Result<Snapshot> {
    ensure!(
        key.len() <= 100 && valid_issue_key(key),
        "Invalid exact Jira issue key"
    );
    ensure!(
        (1..=MAX_LIMIT).contains(&limit),
        "memory limit must be 1-{MAX_LIMIT}"
    );
    let (work, history) = match issue_dir(state_dir, key) {
        Ok(dir) => (read_work(&dir, key, limit), read_history(&dir, limit)),
        Err(state) => (
            Source::absent("work.json", state),
            Source::absent("events.jsonl", state),
        ),
    };
    let missing_or_partial = |state| !matches!(state, SourceState::Recorded | SourceState::Missing);
    let partial = missing_or_partial(work.state)
        || missing_or_partial(history.state)
        || work.data.as_ref().is_some_and(|w| {
            w.invalid_records > 0 || w.omitted_packages > 0 || w.omitted_sessions > 0
        })
        || history.data.as_ref().is_some_and(|h| {
            h.older_bytes_omitted
                || h.incomplete_last_line
                || h.invalid_rows > 0
                || h.unknown_kinds > 0
                || h.omitted_rows > 0
        });
    Ok(Snapshot {
        schema_version: 1,
        key: key.into(),
        scope: "exact_local_issue",
        trust: "recorded_metadata_not_authority",
        text_policy: "free_form_omitted",
        live_process_state: "not_checked",
        git_revision: "not_checked",
        consistency: "per_source_snapshot_not_transactional",
        limit,
        partial,
        work,
        history,
    })
}
