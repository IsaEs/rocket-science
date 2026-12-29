//! Verified live-state evidence for TED-owned native agent sessions.
//!
//! TED writes one small evidence file when the desktop terminal starts a
//! native Claude/Copilot process: provider, record, worktree, native UUID, the
//! OS pid and that process's creation-time token. The inventory later compares
//! the saved identity with the process the OS reports *now*. A pid alone is
//! never trusted: a reused pid has a different creation token, so it is shown
//! as `recorded`, not `live`. Nothing here starts, stops or inspects another
//! program's memory, cwd, command line or output.
use crate::workspace;
use anyhow::{Context, Result, bail, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{ErrorKind, Read, Write},
    path::Path,
};

pub const DIR: &str = "agent-live";
const SCHEMA: u32 = 1;
const MAX_EVIDENCE_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum LiveState {
    /// OS-verified process whose identity matches the recorded session.
    Live,
    /// Only a saved record (no evidence, ended, exited, or a reused pid).
    Recorded,
    /// Evidence exists but cannot be verified or is contradictory.
    Unknown,
}

/// What TED saved when it launched a native session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub schema_version: u32,
    pub native_session_id: String,
    pub provider: String,
    /// `workspace_session` or `review_task`.
    pub kind: String,
    pub record_id: String,
    pub issue: Option<String>,
    pub cwd: String,
    pub pid: u32,
    pub process_token: u64,
    pub registered_at: String,
    pub ended_at: Option<String>,
    /// Only a TED native handoff launch claim may supply this generation token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_claim: Option<String>,
}

/// Identity of the record being launched; the pid is probed by `register`.
#[derive(Debug, Clone)]
pub struct Spec {
    pub native_session_id: String,
    pub provider: String,
    pub kind: String,
    pub record_id: String,
    pub issue: Option<String>,
    pub cwd: String,
}

/// OS answer for one pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// Running now; value identifies this particular process instance.
    Present(u64),
    Absent,
    Unavailable,
}

/// FNV-1a; only used to fold identity parts into one opaque comparison token.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn fold(parts: &[&str]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for part in parts {
        for byte in part.bytes().chain([0u8]) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }
    hash
}

/// Linux: boot id plus the process start tick, so the token is not reusable
/// across a reboot. Anything unreadable fails closed as `Unavailable`.
#[cfg(target_os = "linux")]
pub fn probe(pid: u32) -> Probe {
    let raw = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(raw) => raw,
        Err(e) if e.kind() == ErrorKind::NotFound => return Probe::Absent,
        Err(_) => return Probe::Unavailable,
    };
    // `comm` may contain spaces/parentheses; fields continue after the last ')'.
    let Some(rest) = raw.rsplit_once(')').map(|(_, rest)| rest) else {
        return Probe::Unavailable;
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let Some(state) = fields.first() else {
        return Probe::Unavailable;
    };
    if matches!(*state, "Z" | "X") {
        return Probe::Absent;
    }
    let Some(start) = fields.get(19).filter(|v| v.parse::<u64>().is_ok()) else {
        return Probe::Unavailable;
    };
    match std::fs::read_to_string("/proc/sys/kernel/random/boot_id") {
        Ok(boot) if !boot.trim().is_empty() => Probe::Present(fold(&[boot.trim(), start])),
        _ => Probe::Unavailable,
    }
}

/// macOS: kernel process info (no external command, no PATH lookup). The start
/// time has microsecond resolution; any unexpected answer is `Unavailable`.
#[cfg(target_os = "macos")]
pub fn probe(pid: u32) -> Probe {
    let Ok(raw_pid) = libc::c_int::try_from(pid) else {
        return Probe::Unavailable;
    };
    // SAFETY: proc_pidinfo writes at most `size` bytes into this zeroed struct.
    let (written, info) = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let written = libc::proc_pidinfo(
            raw_pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        );
        (written, info)
    };
    if written <= 0 {
        return match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ESRCH) => Probe::Absent,
            _ => Probe::Unavailable,
        };
    }
    if written as usize != std::mem::size_of::<libc::proc_bsdinfo>() || info.pbi_pid != pid {
        return Probe::Unavailable;
    }
    if info.pbi_status == libc::SZOMB {
        return Probe::Absent;
    }
    Probe::Present(fold(&[
        &info.pbi_start_tvsec.to_string(),
        &info.pbi_start_tvusec.to_string(),
    ]))
}

/// Windows: handle-based query. Only a nonexistent pid is `Absent`; a failed
/// query is `Unavailable`. Exit is detected with a zero-timeout wait, so a
/// process that really exited with code 259 is not mistaken for a live one.
#[cfg(windows)]
pub fn probe(pid: u32) -> Probe {
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, GetLastError, WAIT_OBJECT_0,
            WAIT_TIMEOUT,
        },
        System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    };
    // SAFETY: plain Win32 queries on a handle opened and closed in this scope.
    unsafe {
        let handle = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        );
        if handle.is_null() {
            return if GetLastError() == ERROR_INVALID_PARAMETER {
                Probe::Absent
            } else {
                Probe::Unavailable
            };
        }
        let wait = WaitForSingleObject(handle, 0);
        let (mut created, mut exited, mut kernel, mut user): (
            FILETIME,
            FILETIME,
            FILETIME,
            FILETIME,
        ) = std::mem::zeroed();
        let timed = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        CloseHandle(handle);
        match wait {
            WAIT_OBJECT_0 => Probe::Absent,
            WAIT_TIMEOUT if timed => Probe::Present(
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
            ),
            _ => Probe::Unavailable,
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn probe(_pid: u32) -> Probe {
    Probe::Unavailable
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn file_name(native_id: &str) -> Result<String> {
    if !workspace::valid_claude_id(native_id) {
        bail!("native session id is not a UUID");
    }
    Ok(format!("{}.json", native_id.to_ascii_lowercase()))
}

fn timestamp(value: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(value).ok().map(|t| {
        t.to_utc()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    })
}

fn safe_text(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

/// Untrusted file content: every field is validated before it is compared or
/// returned. Timestamps are normalised, never echoed verbatim.
fn validate(mut e: Evidence, native_id: &str) -> Option<Evidence> {
    let ok = e.schema_version == SCHEMA
        && e.native_session_id.eq_ignore_ascii_case(native_id)
        && workspace::valid_claude_id(&e.native_session_id)
        && e.pid != 0
        && matches!(e.provider.as_str(), "claude" | "copilot")
        && matches!(e.kind.as_str(), "workspace_session" | "review_task")
        && safe_text(&e.record_id, 160)
        && e.record_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && e.issue
            .as_deref()
            .is_none_or(|k| k.len() <= 100 && crate::radar_bridge::valid_issue_key(k))
        && safe_text(&e.cwd, 4096)
        && e.handoff_claim.as_deref().is_none_or(|t| {
            workspace::valid_claude_id(t)
                && e.kind == "workspace_session"
                && e.provider == "claude"
                && e.issue.is_some()
        });
    if !ok {
        return None;
    }
    e.registered_at = timestamp(&e.registered_at)?;
    e.ended_at = match e.ended_at.as_deref() {
        Some(t) => Some(timestamp(t)?),
        None => None,
    };
    Some(e)
}

/// State root: the configured directory itself must not be a link. Its
/// ancestors are resolved once per call and trusted as the operating system's
/// own path (system aliases such as `/var` -> `/private/var` stay usable);
/// nothing below the state root is ever followed.
fn state_root(state_dir: &Path, create: bool) -> std::io::Result<Dir> {
    let invalid = || std::io::Error::new(ErrorKind::InvalidInput, "state directory has no name");
    let name = state_dir.file_name().ok_or_else(invalid)?;
    let parent = match state_dir.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent = Dir::open_ambient_dir(std::fs::canonicalize(parent)?, ambient_authority())?;
    if create {
        match parent.create_dir(name) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    parent.open_dir_nofollow(name)
}

fn evidence_dir(state_dir: &Path, create: bool) -> std::io::Result<Dir> {
    let root = state_root(state_dir, create)?;
    if create {
        match root.create_dir(DIR) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    root.open_dir_nofollow(DIR)
}

/// Pinned directory capability for `<state>/agent-live` (write paths).
fn pinned(state_dir: &Path, create: bool) -> Result<Dir> {
    evidence_dir(state_dir, create).context("agent-live directory is missing, linked or unreadable")
}

/// Truly absent evidence is `recorded`; an existing but linked, invalid or
/// unreadable location is unsafe and makes dependent rows `unknown`.
enum Store {
    Absent,
    Unsafe,
    Dir(Dir),
}

fn open(state_dir: &Path) -> Store {
    match evidence_dir(state_dir, false) {
        Ok(dir) => Store::Dir(dir),
        Err(e) if e.kind() == ErrorKind::NotFound => Store::Absent,
        Err(_) => Store::Unsafe,
    }
}

/// Serializes read-modify-write of evidence across tabs and processes.
fn lock(dir: &Dir) -> Result<std::fs::File> {
    use fs2::FileExt;
    let mut opts = OpenOptions::new();
    opts.read(true)
        .write(true)
        .create(true)
        .follow(FollowSymlinks::No);
    let file = dir.open_with(".lock", &opts)?.into_std();
    if !file.metadata()?.is_file() {
        bail!("evidence lock is not a regular file");
    }
    file.lock_exclusive()?;
    Ok(file)
}

fn write_locked(dir: &Dir, evidence: &Evidence) -> Result<()> {
    let name = file_name(&evidence.native_session_id)?;
    let mut nonce = [0u8; 8];
    getrandom::fill(&mut nonce).map_err(|e| anyhow::anyhow!("random temp name: {e}"))?;
    let tmp = format!(
        ".{name}.{}.tmp",
        nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).follow(FollowSymlinks::No);
    let mut file = dir.open_with(&tmp, &opts).context("evidence temp file")?;
    let written = file
        .write_all(&serde_json::to_vec_pretty(evidence)?)
        .and_then(|_| file.sync_all());
    drop(file);
    // The final name is replaced, never written through: a link or hardlink
    // sitting there is unlinked from this directory, its target untouched.
    let renamed = written
        .map_err(anyhow::Error::from)
        .and_then(|_| dir.rename(&tmp, dir, &name).map_err(Into::into));
    if renamed.is_err() {
        let _ = dir.remove_file(&tmp);
    }
    renamed
}

/// Immutable identity of one registration. Ending evidence requires the file
/// to still describe exactly this registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    evidence: Evidence,
}

impl Registration {
    pub fn native_session_id(&self) -> &str {
        &self.evidence.native_session_id
    }
}

/// Record evidence for a process TED itself just spawned. Fails closed when
/// the OS cannot confirm that the pid is a running process.
pub fn register(state_dir: &Path, spec: &Spec, pid: u32) -> Result<Registration> {
    register_bound(state_dir, spec, pid, None, None)
}

/// Bind the freshly spawned native child to one durable handoff claim. No
/// CLI/MCP/HTTP route accepts a process id or this registration authorizer.
pub fn register_handoff(
    state_dir: &Path,
    spec: &Spec,
    pid: u32,
    claim_token: &str,
) -> Result<Registration> {
    ensure!(
        workspace::valid_claude_id(claim_token),
        "Invalid handoff claim token"
    );
    register_bound(state_dir, spec, pid, Some(claim_token.to_owned()), None)
}

/// Registration of a native handoff *resume*: the UUID already has the evidence of this
/// handoff's own earlier process; it is replaced only when that evidence belongs to a handoff
/// launch and the OS verifies that process gone. Any other existing evidence still refuses.
pub fn register_handoff_resume(
    state_dir: &Path,
    spec: &Spec,
    pid: u32,
    claim_token: &str,
    previous: &HandoffProcess,
) -> Result<Registration> {
    ensure!(
        workspace::valid_claude_id(claim_token),
        "Invalid handoff claim token"
    );
    register_bound(
        state_dir,
        spec,
        pid,
        Some(claim_token.to_owned()),
        Some(previous),
    )
}

fn register_bound(
    state_dir: &Path,
    spec: &Spec,
    pid: u32,
    handoff_claim: Option<String>,
    resume: Option<&HandoffProcess>,
) -> Result<Registration> {
    file_name(&spec.native_session_id)?;
    let Probe::Present(process_token) = probe(pid) else {
        bail!("process {pid} could not be verified as running");
    };
    let evidence = Evidence {
        schema_version: SCHEMA,
        native_session_id: spec.native_session_id.to_ascii_lowercase(),
        provider: spec.provider.clone(),
        kind: spec.kind.clone(),
        record_id: spec.record_id.clone(),
        issue: spec.issue.clone(),
        cwd: spec.cwd.clone(),
        pid,
        process_token,
        registered_at: now(),
        ended_at: None,
        handoff_claim,
    };
    let evidence =
        validate(evidence, &spec.native_session_id).context("evidence fields are not valid")?;
    let dir = pinned(state_dir, true)?;
    let _guard = lock(&dir)?;
    if evidence.handoff_claim.is_some() {
        let existing = load(Some(&dir), &evidence.native_session_id);
        if let Some(previous) = resume {
            let claim = Claim {
                native_session_id: Some(evidence.native_session_id.clone()),
                kind: spec.kind.clone(),
                record_id: spec.record_id.clone(),
                issue: spec.issue.clone(),
                provider: Some(spec.provider.clone()),
                cwd: Some(spec.cwd.clone()),
            };
            // The existing evidence must be exactly the process this handoff recorded as
            // completed (a normal exit has stamped `ended_at`; that is history, not a
            // different process), and the OS must verify it gone.
            ensure!(
                matches!(&existing, Loaded::Found(old)
                    if matches_handoff(old, &claim, previous) && old.pid != pid)
                    && assess(state_dir, std::slice::from_ref(&claim))
                        .remove(0)
                        .exit_verified,
                "Handoff resume needs the earlier handoff process to be verified gone"
            );
        } else {
            ensure!(
                matches!(existing, Loaded::Missing),
                "Handoff UUID already has process evidence"
            );
        }
    }
    if evidence.handoff_claim.is_none() {
        ensure!(
            !matches!(load(Some(&dir), &evidence.native_session_id), Loaded::Found(old) if old.handoff_claim.is_some()),
            "Ordinary launch cannot replace handoff process evidence"
        );
    }
    write_locked(&dir, &evidence)?;
    Ok(Registration { evidence })
}

/// True only when the OS shows this exact child (pid + creation token) gone: absent, or the pid
/// now belongs to a different process instance. Unavailable probes are never "exited".
pub fn child_exited(pid: u32, process_token: u64) -> bool {
    match probe(pid) {
        Probe::Absent => true,
        Probe::Present(t) => t != process_token,
        Probe::Unavailable => false,
    }
}

/// The exact process proof a registration of this claim left behind, if it did register: the
/// evidence on disk must carry this claim token and this child's pid.
pub(crate) fn handoff_process_for_claim(
    state_dir: &Path,
    claim: &Claim,
    token: &str,
    pid: u32,
) -> Option<HandoffProcess> {
    let id = claim.native_session_id.as_deref()?;
    let dir = pinned(state_dir, false).ok()?;
    let _guard = lock(&dir).ok()?;
    match load(Some(&dir), id) {
        Loaded::Found(e)
            if e.handoff_claim.as_deref() == Some(token)
                && e.pid == pid
                && claim.kind == e.kind
                && claim.record_id == e.record_id
                && claim.issue == e.issue =>
        {
            Some(HandoffProcess {
                claim_token: token.to_owned(),
                pid: e.pid,
                process_token: e.process_token,
                registered_at: e.registered_at.clone(),
            })
        }
        _ => None,
    }
}

/// Durable proof of which exact native launch completed a handoff. No
/// identity from an older process or another claim can release this record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HandoffProcess {
    claim_token: String,
    pid: u32,
    process_token: u64,
    registered_at: String,
}

fn matches_handoff(e: &Evidence, claim: &Claim, process: &HandoffProcess) -> bool {
    claim
        .native_session_id
        .as_deref()
        .is_some_and(|id| e.native_session_id.eq_ignore_ascii_case(id))
        && claim.kind == e.kind
        && claim.record_id == e.record_id
        && claim.issue == e.issue
        && claim.provider.as_deref() == Some(e.provider.as_str())
        && claim.cwd.as_deref() == Some(e.cwd.as_str())
        && e.handoff_claim.as_deref() == Some(process.claim_token.as_str())
        && e.pid == process.pid
        && e.process_token == process.process_token
        && e.registered_at == process.registered_at
}

/// Validate live evidence from the exact freshly spawned child and claim,
/// including on-disk registration identity, before persisting completion.
pub(crate) fn verify_handoff_registration(
    state_dir: &Path,
    claim: &Claim,
    token: &str,
    registration: &Registration,
) -> Result<HandoffProcess> {
    let e = &registration.evidence;
    let process = HandoffProcess {
        claim_token: token.to_owned(),
        pid: e.pid,
        process_token: e.process_token,
        registered_at: e.registered_at.clone(),
    };
    ensure!(
        matches_handoff(e, claim, &process) && e.ended_at.is_none(),
        "Handoff process evidence is not this claim"
    );
    let dir = pinned(state_dir, false)?;
    let _guard = lock(&dir)?;
    ensure!(
        matches!(load(Some(&dir), &e.native_session_id), Loaded::Found(current) if current.as_ref() == e)
            && probe(e.pid) == Probe::Present(e.process_token),
        "Handoff process evidence changed or exited before completion"
    );
    // Index is read only and verifies uniqueness; the registration lock pins the
    // current file during this check (excludes concurrent register/mark_ended).
    let live = assess(state_dir, std::slice::from_ref(claim)).remove(0);
    ensure!(
        live.state == LiveState::Live
            && live.sole_claim
            && !live.cwd_contested
            && worktree_contention(state_dir, &e.cwd, Some(&e.native_session_id)).is_none(),
        "Handoff process evidence is contested"
    );
    Ok(process)
}

/// Only the exact completed generation may release the checkout or rollback.
pub(crate) fn handoff_exit_verified(
    state_dir: &Path,
    claim: &Claim,
    process: &HandoffProcess,
) -> bool {
    let Some(id) = claim.native_session_id.as_deref() else {
        return false;
    };
    let Ok(dir) = pinned(state_dir, false) else {
        return false;
    };
    let Ok(_guard) = lock(&dir) else {
        return false;
    };
    if !matches!(load(Some(&dir), id), Loaded::Found(e) if matches_handoff(&e, claim, process)) {
        return false;
    }
    assess(state_dir, std::slice::from_ref(claim))
        .remove(0)
        .exit_verified
}

/// Mark a registration ended. Call only after the OS confirmed the process
/// exited. A newer registration for the same UUID, a different pid/token or
/// an already ended file is left untouched.
pub fn mark_ended(state_dir: &Path, registration: &Registration) -> Result<bool> {
    let Ok(dir) = pinned(state_dir, false) else {
        return Ok(false);
    };
    let _guard = lock(&dir)?;
    let current = match load(Some(&dir), registration.native_session_id()) {
        Loaded::Found(current) => *current,
        _ => return Ok(false),
    };
    if current != registration.evidence {
        return Ok(false);
    }
    let mut ended = current;
    ended.ended_at = Some(now());
    write_locked(&dir, &ended)?;
    Ok(true)
}

enum Loaded {
    Missing,
    Bad,
    Found(Box<Evidence>),
}

fn load(dir: Option<&Dir>, native_id: &str) -> Loaded {
    let Some(dir) = dir else {
        return Loaded::Missing;
    };
    let Ok(name) = file_name(native_id) else {
        return Loaded::Bad;
    };
    let meta = match dir.symlink_metadata(&name) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Loaded::Missing,
        Err(_) => return Loaded::Bad,
    };
    if !meta.is_file() || meta.len() > MAX_EVIDENCE_BYTES {
        return Loaded::Bad;
    }
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    let Ok(file) = dir.open_with(&name, &opts) else {
        return Loaded::Bad;
    };
    let mut data = Vec::new();
    if file
        .take(MAX_EVIDENCE_BYTES + 1)
        .read_to_end(&mut data)
        .is_err()
        || data.len() as u64 > MAX_EVIDENCE_BYTES
    {
        return Loaded::Bad;
    }
    match serde_json::from_slice::<Evidence>(&data)
        .ok()
        .and_then(|e| validate(e, native_id))
    {
        Some(e) => Loaded::Found(Box::new(e)),
        None => Loaded::Bad,
    }
}

const MAX_INDEXED: usize = 1024;

/// Every unended evidence file probed once, independent of any inventory
/// filter, limit or page: a process claimed twice or a shared worktree is a
/// fact about the evidence directory, not about the rows being displayed.
struct Index {
    /// One immutable snapshot per UUID: the evidence that was read together
    /// with the process answer that was observed for it.
    snaps: BTreeMap<String, Snap>,
    procs: BTreeMap<(u32, u64), usize>,
    trees: BTreeMap<String, usize>,
    /// Worktrees where an *ended* record still matches a live process exactly: the end
    /// timestamp is editable history, so that claim still contests the worktree.
    ended_live_trees: BTreeMap<String, usize>,
    /// Every readable evidence file (ended or not) per recorded pid.
    pids: BTreeMap<u32, usize>,
    /// An unreadable evidence file could claim anything, so nothing is "sole".
    has_bad: bool,
    /// False when the directory could not be fully and safely inspected.
    complete: bool,
}

enum Snap {
    Good(Box<Evidence>, Option<Probe>),
    Bad,
}

impl Index {
    fn build(store: &Store) -> Self {
        let mut index = Self {
            snaps: BTreeMap::new(),
            procs: BTreeMap::new(),
            trees: BTreeMap::new(),
            ended_live_trees: BTreeMap::new(),
            pids: BTreeMap::new(),
            has_bad: false,
            complete: !matches!(store, Store::Unsafe),
        };
        let Store::Dir(dir) = store else {
            return index;
        };
        let Ok(entries) = dir.entries() else {
            index.complete = false;
            return index;
        };
        for (seen, entry) in entries.enumerate() {
            if seen >= MAX_INDEXED {
                index.complete = false;
                break;
            }
            let Some(name) = entry.ok().and_then(|e| e.file_name().into_string().ok()) else {
                index.complete = false;
                continue;
            };
            let Some(id) = name
                .strip_suffix(".json")
                .filter(|id| file_name(id).is_ok())
            else {
                continue; // lock, temp or foreign names are not evidence
            };
            let key = id.to_ascii_lowercase();
            match load(Some(dir), id) {
                Loaded::Found(e) if e.ended_at.is_some() => {
                    // An end record is history: the exact pid is still probed so
                    // ownership never trusts a timestamp over the OS.
                    *index.pids.entry(e.pid).or_default() += 1;
                    let probe = probe(e.pid);
                    if let Probe::Present(token) = probe
                        && token == e.process_token
                    {
                        *index.ended_live_trees.entry(e.cwd.clone()).or_default() += 1;
                    }
                    index.snaps.insert(key, Snap::Good(e, Some(probe)));
                }
                Loaded::Found(e) => {
                    *index.pids.entry(e.pid).or_default() += 1;
                    let probe = probe(e.pid);
                    if let Probe::Present(token) = probe
                        && token == e.process_token
                    {
                        *index.procs.entry((e.pid, token)).or_default() += 1;
                        *index.trees.entry(e.cwd.clone()).or_default() += 1;
                    }
                    index.snaps.insert(key, Snap::Good(e, Some(probe)));
                }
                // An unreadable file cannot establish a claim; its own row is
                // reported `unknown`, it does not demote unrelated sessions.
                Loaded::Bad => {
                    index.has_bad = true;
                    index.snaps.insert(key, Snap::Bad);
                }
                Loaded::Missing => {}
            }
        }
        index
    }
}

/// What an inventory row claims; evidence must match every field exactly.
/// `cwd` is the raw recorded spelling, never the masked display text.
#[derive(Debug, Clone)]
pub struct Claim {
    pub native_session_id: Option<String>,
    pub kind: String,
    pub record_id: String,
    pub issue: Option<String>,
    pub provider: Option<String>,
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct EvidenceView {
    pub pid: u32,
    pub registered_at: String,
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Liveness {
    pub state: LiveState,
    pub reason: &'static str,
    /// When the OS was asked; absent when no process was probed.
    pub observed_at: Option<String>,
    pub evidence: Option<EvidenceView>,
    /// Read-only ownership inputs, never serialized. `exit_verified`: the OS
    /// answered that the exact recorded pid is absent now, on a complete and
    /// uncontested evidence directory. An end record alone never sets it.
    #[serde(skip)]
    pub exit_verified: bool,
    /// Exactly one evidence file (ended or not) claims this pid, directory complete.
    #[serde(skip)]
    pub sole_claim: bool,
    /// Another live (or ended-but-live) managed claim shares this recorded worktree, or the
    /// directory could not be fully verified. Never serialized; blocks handoff.
    #[serde(skip)]
    pub cwd_contested: bool,
    #[serde(skip)]
    verified_registration: Option<Evidence>,
}

impl Liveness {
    pub fn recorded(reason: &'static str) -> Self {
        Self {
            state: LiveState::Recorded,
            reason,
            observed_at: None,
            evidence: None,
            exit_verified: false,
            sole_claim: false,
            cwd_contested: false,
            verified_registration: None,
        }
    }
    fn unknown(reason: &'static str) -> Self {
        Self {
            state: LiveState::Unknown,
            ..Self::recorded(reason)
        }
    }
}

fn assess_one(store: &Store, index: &Index, observed: &str, claim: &Claim) -> Liveness {
    let Some(native) = claim.native_session_id.as_deref() else {
        return Liveness::recorded("no_process_evidence");
    };
    if matches!(store, Store::Unsafe) {
        return Liveness::unknown("evidence_directory_unsafe");
    }
    let (evidence, probed) = match index.snaps.get(&native.to_ascii_lowercase()) {
        Some(Snap::Good(e, probed)) => ((**e).clone(), *probed),
        Some(Snap::Bad) => return Liveness::unknown("evidence_unreadable"),
        // Not part of the snapshot: absent, or it appeared/changed after the
        // enumeration. Never promoted to live from a second read.
        None => {
            // A provider id that is not a UUID (opaque Copilot ids) can never name TED evidence.
            if file_name(native).is_err() {
                return Liveness::recorded("no_process_evidence");
            }
            return match store {
                Store::Dir(dir) if !matches!(load(Some(dir), native), Loaded::Missing) => {
                    Liveness::unknown("evidence_changed")
                }
                _ => Liveness::recorded("no_process_evidence"),
            };
        }
    };
    let view = EvidenceView {
        pid: evidence.pid,
        registered_at: evidence.registered_at.clone(),
        ended_at: evidence.ended_at.clone(),
    };
    let with = |mut l: Liveness| {
        l.evidence = Some(view.clone());
        l
    };
    let matches = evidence.native_session_id.eq_ignore_ascii_case(native)
        && evidence.kind == claim.kind
        && evidence.record_id == claim.record_id
        && evidence.issue == claim.issue
        && claim
            .provider
            .as_deref()
            .is_some_and(|p| p == evidence.provider)
        && claim.cwd.as_deref() == Some(evidence.cwd.as_str());
    if !matches {
        return with(Liveness::unknown("evidence_mismatch"));
    }
    // An ended record whose exact process is still alive in this worktree is a second
    // (contradictory) claim: no sole-writer evidence for the worktree while it runs.
    let sole = index.complete
        && !index.has_bad
        && index.pids.get(&evidence.pid).copied() == Some(1)
        && !index.ended_live_trees.contains_key(&evidence.cwd);
    let self_live = matches!(&probed, Some(Probe::Present(t)) if *t == evidence.process_token);
    let live_in_cwd = index.trees.get(&evidence.cwd).copied().unwrap_or(0)
        + index
            .ended_live_trees
            .get(&evidence.cwd)
            .copied()
            .unwrap_or(0);
    let contested = !index.complete || index.has_bad || live_in_cwd > usize::from(self_live);
    if evidence.ended_at.is_some() {
        let mut l = with(Liveness::recorded("ended_by_ted"));
        l.cwd_contested = contested;
        l.sole_claim = sole;
        l.exit_verified = sole && matches!(probed, Some(Probe::Absent));
        return l;
    }
    let Some(probed) = probed else {
        return with(Liveness::unknown("evidence_changed"));
    };
    let mut result = with(match probed {
        Probe::Absent => Liveness::recorded("process_not_found"),
        Probe::Unavailable => Liveness::unknown("probe_unavailable"),
        Probe::Present(token) if token != evidence.process_token => {
            Liveness::recorded("pid_reused")
        }
        Probe::Present(token) => {
            if !index.complete {
                Liveness::unknown("uniqueness_unverified")
            } else if index
                .procs
                .get(&(evidence.pid, token))
                .copied()
                .unwrap_or(0)
                > 1
            {
                // One process cannot be two different native sessions.
                Liveness::unknown("process_claimed_twice")
            } else if index.trees.get(&evidence.cwd).copied().unwrap_or(0) > 1 {
                Liveness {
                    reason: "live_shared_worktree",
                    ..Liveness::recorded("")
                }
                .live()
            } else {
                Liveness::recorded("process_verified").live()
            }
        }
    });
    if !matches!(probed, Probe::Absent) || result.state != LiveState::Recorded {
        result.observed_at = Some(observed.to_string());
    }
    result.evidence = Some(view);
    result.cwd_contested = contested;
    result.sole_claim = sole;
    result.exit_verified = sole && matches!(probed, Probe::Absent);
    if result.state == LiveState::Live {
        result.verified_registration = Some(evidence);
    }
    result
}

impl Liveness {
    /// No arbitrary PID API: only a verified row may request a fresh sample.
    pub(crate) fn resource_sample(&self, state_dir: &Path) -> crate::agent_resource::Sample {
        use crate::agent_resource::{self, Sample};
        let Some(e) = self
            .verified_registration
            .as_ref()
            .filter(|_| self.state == LiveState::Live && self.sole_claim)
        else {
            return Sample::unavailable("unverified_process");
        };
        let Store::Dir(dir) = open(state_dir) else {
            return Sample::unavailable("identity_changed_or_unavailable");
        };
        let unchanged = || matches!(load(Some(&dir), &e.native_session_id), Loaded::Found(value) if value.as_ref() == e);
        if !unchanged() {
            return Sample::unavailable("identity_changed_or_unavailable");
        }
        let result = agent_resource::sample(e.pid, e.process_token);
        if !unchanged() {
            return Sample::unavailable("identity_changed_or_unavailable");
        }
        result
    }
    fn live(mut self) -> Self {
        self.state = LiveState::Live;
        self
    }
}

/// Only a verified exit or a verified different process (pid reuse) clears another claim;
/// an unavailable or missing process answer is unknown and keeps it contesting.
fn other_claim_cleared(token: &u64, probed: Option<&Probe>) -> bool {
    match probed {
        Some(Probe::Absent) => true,
        Some(Probe::Present(t)) => t != token,
        Some(Probe::Unavailable) | None => false,
    }
}

/// True when another live managed claim (or an ended-but-live one) uses the same or an
/// overlapping directory, or the evidence directory could not be fully verified. Claims are
/// compared by resolved directory identity (symlinks, junctions, drive aliases, case), never
/// by spelling; a directory that cannot be resolved is contested. `own_native` is this
/// session's UUID and is passed only when its evidence positively matched the claim, so a
/// contradictory record with the same UUID still counts as another claim.
pub fn worktree_contested(state_dir: &Path, cwd: &str, own_native: Option<&str>) -> bool {
    worktree_contention(state_dir, cwd, own_native).is_some()
}

/// Why the worktree is contested (a stable, data-free reason), or `None` when it is not.
pub fn worktree_contention(
    state_dir: &Path,
    cwd: &str,
    own_native: Option<&str>,
) -> Option<&'static str> {
    let index = Index::build(&open(state_dir));
    if !index.complete {
        return Some("evidence_directory_incomplete");
    }
    if index.has_bad {
        return Some("evidence_file_unreadable");
    }
    let Ok(mine) = std::fs::canonicalize(cwd) else {
        return Some("source_directory_unresolvable");
    };
    let own = own_native.map(str::to_ascii_lowercase);
    let my_top = crate::handoff_snapshot::canonical_toplevel(&mine);
    for (key, snap) in &index.snaps {
        if own.as_deref() == Some(key.as_str()) {
            continue;
        }
        let Snap::Good(e, probed) = snap else {
            continue;
        };
        // Only a verified exit or a verified different process (pid reuse) clears another
        // claim. An unavailable or missing answer is unknown, which contests the worktree.
        if other_claim_cleared(&e.process_token, probed.as_ref()) {
            continue;
        }
        let unknown = !matches!(probed, Some(Probe::Present(_)));
        let reason = if unknown {
            "other_claim_process_unknown"
        } else {
            "other_live_claim_on_worktree"
        };
        match std::fs::canonicalize(&e.cwd) {
            Ok(other) if other == mine => return Some(reason),
            Ok(other) => {
                // One working tree is one Git checkout: any two directories that resolve to
                // the same checkout root share files, nested or not (sibling packages of one
                // repository included). When a root cannot be resolved, fall back to nesting;
                // an ancestor that is not a checkout is just a folder, never the same tree.
                let theirs = crate::handoff_snapshot::canonical_toplevel(&other);
                let same = match (&my_top, &theirs) {
                    (Some(a), Some(b)) => a == b,
                    (Some(root), None) => other.starts_with(root),
                    _ => other.starts_with(&mine) || (my_top.is_none() && mine.starts_with(&other)),
                };
                if same {
                    return Some(reason);
                }
            }
            Err(_) => return Some("other_claim_directory_unresolvable"),
        }
    }
    None
}

pub fn assess(state_dir: &Path, claims: &[Claim]) -> Vec<Liveness> {
    let store = open(state_dir);
    let index = Index::build(&store);
    let observed = now();
    claims
        .iter()
        .map(|claim| assess_one(&store, &index, &observed, claim))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sleeper() -> std::process::Child {
        let mut cmd = if cfg!(windows) {
            let mut c = std::process::Command::new("ping");
            c.args(["-n", "60", "127.0.0.1"]);
            c
        } else {
            let mut c = std::process::Command::new("sleep");
            c.arg("60");
            c
        };
        cmd.stdout(std::process::Stdio::null())
            .spawn()
            .expect("sleeper")
    }

    #[test]
    fn other_claims_clear_only_on_verified_exit_or_reuse() {
        assert!(other_claim_cleared(&7, Some(&Probe::Absent)));
        assert!(other_claim_cleared(&7, Some(&Probe::Present(8))));
        assert!(!other_claim_cleared(&7, Some(&Probe::Present(7))));
        assert!(!other_claim_cleared(&7, Some(&Probe::Unavailable)));
        assert!(!other_claim_cleared(&7, None));
    }

    #[test]
    fn probe_distinguishes_instances_and_exit() {
        let mut child = sleeper();
        let Probe::Present(token) = probe(child.id()) else {
            panic!("running child not seen");
        };
        assert_eq!(probe(child.id()), Probe::Present(token));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(probe(child.id()), Probe::Absent);
    }

    #[test]
    fn file_names_reject_non_uuid() {
        assert!(file_name("../x").is_err());
        assert!(file_name("11111111-1111-4111-8111-111111111111").is_ok());
    }
}
