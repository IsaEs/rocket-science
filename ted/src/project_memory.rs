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
// A single immediate second observation, never an unbounded retry loop.
const MAX_READ_ATTEMPTS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceState {
    Recorded,
    Missing,
    Unavailable,
    Oversized,
    Changed,
    Invalid,
}

#[derive(Debug, Serialize)]
pub(crate) struct Source<T> {
    pub(crate) state: SourceState,
    // Expose only issue-scoped relative source labels, never filesystem paths.
    pub(crate) file: &'static str,
    pub(crate) bytes_read: usize,
    pub(crate) data: Option<T>,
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
pub(crate) struct Event {
    pub(crate) at: String,
    pub(crate) kind: &'static str,
    /// Offset of the complete observed JSONL record inside events.jsonl.
    pub(crate) byte_offset: u64,
}

#[derive(Debug, Serialize)]
pub(crate) struct History {
    pub(crate) file_bytes: u64,
    pub(crate) window_start: u64,
    pub(crate) window_sha256: String,
    pub(crate) older_bytes_omitted: bool,
    pub(crate) incomplete_last_line: bool,
    pub(crate) invalid_rows: usize,
    pub(crate) unknown_kinds: usize,
    pub(crate) omitted_rows: usize,
    pub(crate) events: Vec<Event>,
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
        let reviewed_at = a
            .recorded_approval()
            .and_then(|a| timestamp(&a.reviewed_at));
        if (a.updated_at.is_some() && updated_at.is_none())
            || (a.has_approval_record() && reviewed_at.is_none())
        {
            invalid += 1;
        }
        Analysis {
            revision: a.revision,
            updated_at,
            approval_revision: a.recorded_approval().map(|a| a.revision),
            reviewed_at,
            current_approval: a.ready(),
            open_questions: !a.draft.open_questions.trim().is_empty(),
            accepted_questions: a.recorded_approval().map(|a| a.accepted_questions),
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

fn not_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        !meta.file_type().is_symlink()
            && cap_std::fs::MetadataExt::file_attributes(meta) & 0x400 == 0
    }
    #[cfg(not(windows))]
    {
        !meta.file_type().is_symlink()
    }
}

fn same_identity(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn open_dir(dir: &Dir, name: &Path) -> Result<Dir, SourceState> {
    let meta = dir.symlink_metadata(name).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            SourceState::Missing
        } else {
            SourceState::Unavailable
        }
    })?;
    if !meta.is_dir() || !not_link(&meta) {
        return Err(SourceState::Unavailable);
    }
    let opened = dir.open_dir_nofollow(name).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            SourceState::Changed
        } else {
            SourceState::Unavailable
        }
    })?;
    let opened_meta = opened
        .dir_metadata()
        .map_err(|_| SourceState::Unavailable)?;
    if !opened_meta.is_dir() || !not_link(&opened_meta) {
        return Err(SourceState::Unavailable);
    }
    if !same_identity(&meta, &opened_meta) {
        return Err(SourceState::Changed);
    }
    Ok(opened)
}

fn state_root(state_dir: &Path) -> Result<Dir, SourceState> {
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
    open_dir(&parent, Path::new(leaf))
}

fn issue_dir(state_dir: &Path, key: &str) -> Result<Dir, SourceState> {
    open_dir(
        &open_dir(&state_root(state_dir)?, Path::new("work"))?,
        Path::new(key),
    )
}

fn regular(dir: &Dir, name: &str) -> Result<(File, Metadata), SourceState> {
    let before = dir.symlink_metadata(name).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            SourceState::Missing
        } else {
            SourceState::Unavailable
        }
    })?;
    if !before.is_file() || !not_link(&before) || before.nlink() != 1 {
        return Err(SourceState::Unavailable);
    }
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    // A substituted named pipe must not block before file-type validation.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use cap_std::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = dir
        .open_with(name, &opts)
        .map_err(|_| SourceState::Unavailable)?;
    let meta = file.metadata().map_err(|_| SourceState::Unavailable)?;
    if !meta.is_file()
        || !not_link(&meta)
        || meta.nlink() > 1
        || before.modified().is_err()
        || meta.modified().is_err()
    {
        return Err(SourceState::Unavailable);
    }
    if meta.nlink() == 0 || !same(&before, &meta) {
        return Err(SourceState::Changed);
    }
    Ok((file, meta))
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    same_identity(a, b)
        && a.len() == b.len()
        && a.modified()
            .ok()
            .zip(b.modified().ok())
            .is_some_and(|(a, b)| a == b)
}
/// Distinguish true concurrent changes from unsafe paths. Only a changed
/// observation is retryable; linked/unreadable objects never are.
fn stability(dir: &Dir, name: &str, before: &Metadata, file: &File) -> SourceState {
    let Ok(actual) = file.metadata() else {
        return SourceState::Unavailable;
    };
    let current = match dir.symlink_metadata(name) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return SourceState::Changed,
        Err(_) => return SourceState::Unavailable,
    };
    if actual.nlink() > 1
        || current.nlink() != 1
        || !actual.is_file()
        || !current.is_file()
        || !not_link(&actual)
        || !not_link(&current)
        || before.modified().is_err()
        || actual.modified().is_err()
        || current.modified().is_err()
    {
        return SourceState::Unavailable;
    }
    if actual.nlink() == 1 && same(before, &actual) && same(before, &current) {
        SourceState::Recorded
    } else {
        SourceState::Changed
    }
}

fn retry_changed<T>(mut read: impl FnMut() -> Source<T>) -> Source<T> {
    let mut latest = read();
    for _ in 1..MAX_READ_ATTEMPTS {
        if latest.state != SourceState::Changed {
            break;
        }
        // No cross-attempt merging: only the final observation is returned.
        latest = read();
    }
    latest
}

fn read_work(dir: &Dir, key: &str, limit: usize) -> Source<WorkIndex> {
    retry_changed(|| read_work_once(dir, key, limit, || {}))
}

fn read_work_once(
    dir: &Dir,
    key: &str,
    limit: usize,
    after_read: impl FnOnce(),
) -> Source<WorkIndex> {
    let raw = read_work_bytes_once(dir, after_read);
    let data = raw
        .data
        .as_deref()
        .and_then(|bytes| make_index(key, bytes, limit).ok());
    Source {
        state: if raw.state == SourceState::Recorded && data.is_none() {
            SourceState::Invalid
        } else {
            raw.state
        },
        file: raw.file,
        bytes_read: raw.bytes_read,
        data,
    }
}

fn read_work_bytes_once(dir: &Dir, after_read: impl FnOnce()) -> Source<Vec<u8>> {
    read_metadata_bytes_once(dir, "work.json", "work.json", MAX_WORK_BYTES, after_read)
}

fn read_metadata_bytes_once(
    dir: &Dir,
    name: &str,
    label: &'static str,
    max: u64,
    after_read: impl FnOnce(),
) -> Source<Vec<u8>> {
    let (mut file, meta) = match regular(dir, name) {
        Ok(v) => v,
        Err(e) => return Source::absent(label, e),
    };
    if meta.len() > max {
        return Source::absent(label, SourceState::Oversized);
    }
    let mut bytes = Vec::new();
    if (&mut file).take(max + 1).read_to_end(&mut bytes).is_err() {
        return Source::absent(label, SourceState::Unavailable);
    }
    after_read();
    let mut state = stability(dir, name, &meta, &file);
    if bytes.len() as u64 > max {
        state = SourceState::Oversized;
    } else if state == SourceState::Recorded && bytes.len() as u64 != meta.len() {
        state = SourceState::Changed;
    }
    Source {
        state,
        file: label,
        bytes_read: bytes.len(),
        data: (state == SourceState::Recorded).then_some(bytes),
    }
}

/// Shared bounded record reader for local projections. Re-resolve the exact
/// issue path after reading; a replaced directory cannot publish the old
/// record as if it were still the selected story. No raw bytes reach callers
/// outside this crate or a serialized read model.
#[derive(Debug)]
pub(crate) struct WorkObservation {
    pub(crate) state: SourceState,
    pub(crate) file: &'static str,
    pub(crate) bytes_read: usize,
    // Deliberately not Serialize: only redacted derived facts may be returned.
    pub(crate) data: Option<Vec<u8>>,
}

pub(crate) fn observe_work(state_dir: &Path, key: &str) -> WorkObservation {
    let raw = if key.len() > 100 || !valid_issue_key(key) {
        Source::absent("work.json", SourceState::Invalid)
    } else {
        retry_changed(|| observe_work_once(state_dir, key, || {}))
    };
    WorkObservation {
        state: raw.state,
        file: raw.file,
        bytes_read: raw.bytes_read,
        data: raw.data,
    }
}

/// Fixed local cache filenames only; use the same no-follow and replacement
/// checks as Work observation. No arbitrary paths or caller-selected file reads.
#[derive(Clone, Copy)]
pub(crate) enum CacheFile {
    Deploy,
    Jenkins,
}

pub(crate) fn observe_cache(state_dir: &Path, which: CacheFile) -> WorkObservation {
    let name = match which {
        CacheFile::Deploy => "deploy.json",
        CacheFile::Jenkins => "jenkins.json",
    };
    const MAX_CACHE_BYTES: u64 = 8 * 1024 * 1024;
    let raw = retry_changed(|| {
        let root = match state_root(state_dir) {
            Ok(d) => d,
            Err(e) => return Source::absent(name, e),
        };
        let raw = read_metadata_bytes_once(&root, name, name, MAX_CACHE_BYTES, || {});
        if raw.state != SourceState::Recorded {
            return raw;
        }
        let current = match state_root(state_dir) {
            Ok(d) => d,
            Err(SourceState::Missing) => return Source::absent(name, SourceState::Changed),
            Err(e) => return Source::absent(name, e),
        };
        match (root.dir_metadata(), current.dir_metadata()) {
            (Ok(a), Ok(b)) if same_identity(&a, &b) => raw,
            (Ok(_), Ok(_)) => Source::absent(name, SourceState::Changed),
            _ => Source::absent(name, SourceState::Unavailable),
        }
    });
    WorkObservation {
        state: raw.state,
        file: raw.file,
        bytes_read: raw.bytes_read,
        data: raw.data,
    }
}

fn observe_work_once(state_dir: &Path, key: &str, after_read: impl FnOnce()) -> Source<Vec<u8>> {
    let dir = match issue_dir(state_dir, key) {
        Ok(dir) => dir,
        Err(state) => return Source::absent("work.json", state),
    };
    let raw = read_work_bytes_once(&dir, || {});
    if raw.state != SourceState::Recorded {
        return raw;
    }
    after_read();
    let current = match issue_dir(state_dir, key) {
        Ok(dir) => dir,
        Err(SourceState::Missing) => return Source::absent("work.json", SourceState::Changed),
        Err(state) => return Source::absent("work.json", state),
    };
    match (dir.dir_metadata(), current.dir_metadata()) {
        (Ok(a), Ok(b)) if same_identity(&a, &b) => raw,
        (Ok(_), Ok(_)) => Source::absent("work.json", SourceState::Changed),
        _ => Source::absent("work.json", SourceState::Unavailable),
    }
}

/// Read metadata for a single already bound TED record; never take an arbitrary
/// filename from a tool caller or disclose the native UUID / legacy run path.
pub(crate) enum AgentRecord {
    NativeRegistration,
    LegacyRun,
}
pub(crate) fn observe_agent_record(
    state_dir: &Path,
    kind: AgentRecord,
    id: &str,
) -> WorkObservation {
    let (folder, label, valid, max) = match kind {
        AgentRecord::NativeRegistration => (
            "agent-live",
            "agent-live record",
            crate::workspace::valid_claude_id(id),
            16 * 1024,
        ),
        AgentRecord::LegacyRun => (
            "agent-runs",
            "agent-runs record",
            valid_legacy_run_id(id),
            MAX_WORK_BYTES,
        ),
    };
    let raw = if valid {
        let name = if folder == "agent-live" {
            format!("{}.json", id.to_ascii_lowercase())
        } else {
            format!("{id}.json")
        };
        retry_changed(|| {
            let resolve = || open_dir(&state_root(state_dir)?, Path::new(folder));
            let dir = match resolve() {
                Ok(dir) => dir,
                Err(state) => return Source::absent(label, state),
            };
            let raw = read_metadata_bytes_once(&dir, &name, label, max, || {});
            recheck_directory(raw, &dir, resolve)
        })
    } else {
        Source::absent(label, SourceState::Invalid)
    };
    WorkObservation {
        state: raw.state,
        file: raw.file,
        bytes_read: raw.bytes_read,
        data: raw.data,
    }
}
pub(crate) fn valid_legacy_run_id(id: &str) -> bool {
    if id.len() > 26 {
        return false;
    }
    let parts: Vec<_> = id.splitn(4, '-').collect();
    matches!(parts.as_slice(), [date, time, n]
        if date.len() == 8 && time.len() == 6 && !n.is_empty() && n.len() <= 10
        && !n.starts_with('0') && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit())))
}
fn recheck_directory<T>(
    raw: Source<T>,
    dir: &Dir,
    resolve: impl FnOnce() -> Result<Dir, SourceState>,
) -> Source<T> {
    if raw.state != SourceState::Recorded {
        return raw;
    }
    let current = match resolve() {
        Ok(dir) => dir,
        Err(SourceState::Missing) => return Source::absent(raw.file, SourceState::Changed),
        Err(state) => return Source::absent(raw.file, state),
    };
    match (dir.dir_metadata(), current.dir_metadata()) {
        (Ok(a), Ok(b)) if same_identity(&a, &b) => raw,
        (Ok(_), Ok(_)) => Source::absent(raw.file, SourceState::Changed),
        _ => Source::absent(raw.file, SourceState::Unavailable),
    }
}
/// Issue-level event metadata only; the legacy JSONL format has no typed
/// session identity. This exposes no event text and does not imply attribution.
pub(crate) fn observe_history(state_dir: &Path, key: &str, limit: usize) -> Source<History> {
    if key.len() > 80 || !valid_issue_key(key) || !(1..=MAX_LIMIT).contains(&limit) {
        return Source::absent("events.jsonl", SourceState::Invalid);
    }
    retry_changed(|| {
        let resolve = || issue_dir(state_dir, key);
        let dir = match resolve() {
            Ok(dir) => dir,
            Err(state) => return Source::absent("events.jsonl", state),
        };
        let raw = read_history_once(&dir, limit, || {});
        recheck_directory(raw, &dir, resolve)
    })
}

fn read_history(dir: &Dir, limit: usize) -> Source<History> {
    retry_changed(|| read_history_once(dir, limit, || {}))
}

fn read_history_once(dir: &Dir, limit: usize, after_read: impl FnOnce()) -> Source<History> {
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
    after_read();
    let mut state = stability(dir, name, &meta, &file);
    if state == SourceState::Recorded && raw.len() as u64 != meta.len() - read_from {
        state = SourceState::Changed;
    }
    if state != SourceState::Recorded {
        return Source {
            state,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn append(path: &Path, kind: &str) {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(
            f,
            "{{\"at\":\"2027-01-01T00:00:00Z\",\"kind\":\"{kind}\",\"text\":\"private\"}}"
        )
        .unwrap();
    }

    #[test]
    fn one_retry_observes_complete_append_without_merging_stale_data() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let path = temp.path().join("events.jsonl");
        append(&path, "note");
        let old_len = std::fs::metadata(&path).unwrap().len();
        let mut attempts = 0;
        let result = retry_changed(|| {
            read_history_once(&dir, 10, || {
                attempts += 1;
                if attempts == 1 {
                    append(&path, "analysis");
                }
            })
        });
        assert_eq!(attempts, 2);
        assert_eq!(result.state, SourceState::Recorded);
        let history = result.data.unwrap();
        assert_eq!(history.events.len(), 2);
        assert_eq!(history.events[0].kind, "analysis");
        assert_eq!(history.events[0].byte_offset, old_len);
        assert_eq!(history.events[1].kind, "note");
        assert_eq!(
            history.window_sha256,
            format!("{:x}", Sha256::digest(std::fs::read(path).unwrap()))
        );
    }

    #[test]
    fn repeated_changes_are_bounded_and_return_no_obsolete_data() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let path = temp.path().join("events.jsonl");
        append(&path, "note");
        let mut attempts = 0;
        let result = retry_changed(|| {
            read_history_once(&dir, 10, || {
                attempts += 1;
                append(&path, "analysis");
            })
        });
        assert_eq!(attempts, MAX_READ_ATTEMPTS);
        assert_eq!(result.state, SourceState::Changed);
        assert!(result.data.is_none());
    }

    #[test]
    fn concurrent_work_change_only_returns_new_record() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let path = temp.path().join("work.json");
        std::fs::write(&path, r#"{"key":"DEMO-1","packages":[],"sessions":[]}"#).unwrap();
        let old = std::fs::read(&path).unwrap();
        let mut attempts = 0;
        let result = retry_changed(|| {
            read_work_once(&dir, "DEMO-1", 10, || {
                attempts += 1;
                if attempts == 1 {
                    // Length change is deterministic even on coarse-mtime filesystems.
                    std::fs::write(
                        &path,
                        r#"{"key":"DEMO-1","packages":[],"sessions":[],"plan":"new private plan"}"#,
                    )
                    .unwrap();
                }
            })
        });
        assert_eq!(attempts, 2);
        assert_eq!(result.state, SourceState::Recorded);
        let record = result.data.unwrap();
        assert_ne!(record.record_sha256, format!("{:x}", Sha256::digest(old)));
        assert_eq!(
            record.record_sha256,
            format!("{:x}", Sha256::digest(std::fs::read(path).unwrap()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn issue_directory_replacement_cannot_persist_stale_work_observation() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("work/DEMO-1");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("work.json"), b"old-record").unwrap();
        let first = observe_work_once(temp.path(), "DEMO-1", || {
            std::fs::rename(&path, temp.path().join("old")).unwrap();
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("work.json"), b"new-record").unwrap();
        });
        assert_eq!(first.state, SourceState::Changed);
        assert!(first.data.is_none());
        let fresh = observe_work(temp.path(), "DEMO-1");
        assert_eq!(fresh.state, SourceState::Recorded);
        assert_eq!(fresh.data.as_deref(), Some(b"new-record".as_slice()));
    }

    #[test]
    fn invalid_missing_unavailable_and_oversized_are_not_retried() {
        for status in [
            SourceState::Invalid,
            SourceState::Missing,
            SourceState::Unavailable,
            SourceState::Oversized,
        ] {
            let mut attempts = 0;
            let result = retry_changed(|| {
                attempts += 1;
                Source::<History>::absent("events.jsonl", status)
            });
            assert_eq!(attempts, 1);
            assert_eq!(result.state, status);
        }
    }

    #[cfg(unix)]
    #[test]
    fn linked_replacement_after_read_is_unavailable_not_retried() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let path = temp.path().join("events.jsonl");
        let external = temp.path().join("secret.jsonl");
        append(&path, "note");
        append(&external, "analysis");
        let mut attempts = 0;
        let result = retry_changed(|| {
            read_history_once(&dir, 10, || {
                attempts += 1;
                std::fs::rename(&path, temp.path().join("old.jsonl")).unwrap();
                std::os::unix::fs::symlink(&external, &path).unwrap();
            })
        });
        assert_eq!(attempts, 1);
        assert_eq!(result.state, SourceState::Unavailable);
        assert!(result.data.is_none());
    }
}
