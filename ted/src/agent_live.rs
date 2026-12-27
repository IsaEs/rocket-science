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
use anyhow::{Context, Result, bail};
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
    match (fields.first(), fields.get(19).and_then(|v| v.parse().ok())) {
        (Some(&"Z" | &"X"), _) => Probe::Absent,
        (Some(_), Some(start)) => Probe::Present(start),
        _ => Probe::Unavailable,
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
pub fn probe(pid: u32) -> Probe {
    let out = match std::process::Command::new("ps")
        .args(["-o", "stat=,lstart=", "-p", &pid.to_string()])
        .output()
    {
        Ok(out) => out,
        Err(_) => return Probe::Unavailable,
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut parts = text.split_whitespace();
    let Some(stat) = parts.next() else {
        return if out.status.success() {
            Probe::Unavailable
        } else {
            Probe::Absent
        };
    };
    if stat.starts_with('Z') {
        return Probe::Absent;
    }
    let started: Vec<&str> = parts.collect();
    if started.len() < 5 {
        return Probe::Unavailable;
    }
    // FNV-1a over the whitespace-normalised start time (1 second resolution).
    let mut hash = 0xcbf29ce484222325u64;
    for byte in started.join(" ").bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    Probe::Present(hash)
}

#[cfg(windows)]
pub fn probe(pid: u32) -> Probe {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, GetLastError},
        System::Threading::{
            GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    };
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: plain Win32 queries on a handle opened and closed in this scope.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return if GetLastError() == ERROR_INVALID_PARAMETER {
                Probe::Absent
            } else {
                Probe::Unavailable
            };
        }
        let mut code = 0u32;
        let running = GetExitCodeProcess(handle, &mut code) != 0 && code == STILL_ACTIVE;
        let (mut created, mut exited, mut kernel, mut user): (
            FILETIME,
            FILETIME,
            FILETIME,
            FILETIME,
        ) = std::mem::zeroed();
        let timed = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        CloseHandle(handle);
        if !running {
            Probe::Absent
        } else if timed {
            Probe::Present(
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
            )
        } else {
            Probe::Unavailable
        }
    }
}

#[cfg(not(any(unix, windows)))]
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

fn write_evidence(state_dir: &Path, evidence: &Evidence) -> Result<()> {
    let dir = state_dir.join(DIR);
    std::fs::create_dir_all(&dir).context("agent-live directory")?;
    let name = file_name(&evidence.native_session_id)?;
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(evidence)?)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, dir.join(name)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// Record evidence for a process TED itself just spawned. Fails closed when
/// the OS cannot confirm that the pid is a running process.
pub fn register(state_dir: &Path, spec: &Spec, pid: u32) -> Result<()> {
    let Probe::Present(process_token) = probe(pid) else {
        bail!("process {pid} could not be verified as running");
    };
    write_evidence(
        state_dir,
        &Evidence {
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
        },
    )
}

/// Mark TED's own process as ended, if the file still describes that pid.
pub fn mark_ended(state_dir: &Path, native_id: &str, pid: u32) -> Result<()> {
    let Ok(Some(mut evidence)) = read(&open(state_dir), native_id) else {
        return Ok(());
    };
    if evidence.pid == pid && evidence.ended_at.is_none() {
        evidence.ended_at = Some(now());
        write_evidence(state_dir, &evidence)?;
    }
    Ok(())
}

fn open(state_dir: &Path) -> Option<Dir> {
    let root = Dir::open_ambient_dir(state_dir, ambient_authority()).ok()?;
    root.open_dir_nofollow(DIR).ok()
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
    match serde_json::from_slice::<Evidence>(&data) {
        Ok(e) if e.schema_version == SCHEMA => Loaded::Found(Box::new(e)),
        _ => Loaded::Bad,
    }
}

fn read(dir: &Option<Dir>, native_id: &str) -> Result<Option<Evidence>> {
    match load(dir.as_ref(), native_id) {
        Loaded::Found(e) => Ok(Some(*e)),
        Loaded::Missing => Ok(None),
        Loaded::Bad => bail!("evidence unreadable"),
    }
}

/// What an inventory row claims; evidence must match every field.
#[derive(Debug, Clone)]
pub struct Claim {
    pub native_session_id: Option<String>,
    pub ambiguous: bool,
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
}

impl Liveness {
    pub fn recorded(reason: &'static str) -> Self {
        Self {
            state: LiveState::Recorded,
            reason,
            observed_at: None,
            evidence: None,
        }
    }
    fn unknown(reason: &'static str) -> Self {
        Self {
            state: LiveState::Unknown,
            ..Self::recorded(reason)
        }
    }
}

pub fn assess_one(dir: Option<&Dir>, claim: &Claim) -> (Liveness, Option<(u32, u64)>) {
    if claim.ambiguous {
        return (Liveness::unknown("ambiguous_native_uuid"), None);
    }
    let Some(native) = claim.native_session_id.as_deref() else {
        return (Liveness::recorded("no_process_evidence"), None);
    };
    let evidence = match load(dir, native) {
        Loaded::Missing => return (Liveness::recorded("no_process_evidence"), None),
        Loaded::Bad => return (Liveness::unknown("evidence_unreadable"), None),
        Loaded::Found(e) => *e,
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
        return (with(Liveness::unknown("evidence_mismatch")), None);
    }
    if evidence.ended_at.is_some() {
        return (with(Liveness::recorded("ended_by_ted")), None);
    }
    let observed = Some(now());
    let result = match probe(evidence.pid) {
        Probe::Absent => Liveness::recorded("process_not_found"),
        Probe::Unavailable => Liveness::unknown("probe_unavailable"),
        Probe::Present(token) if token != evidence.process_token => {
            Liveness::recorded("pid_reused")
        }
        Probe::Present(_) => Liveness {
            state: LiveState::Live,
            reason: "process_verified",
            observed_at: None,
            evidence: None,
        },
    };
    let live = result.state == LiveState::Live;
    let mut result = with(result);
    result.observed_at = observed;
    let key = live.then_some((evidence.pid, evidence.process_token));
    (result, key)
}

/// Assess every claim, then demote contradictions among the observed rows.
pub fn assess(state_dir: &Path, claims: &[Claim]) -> Vec<Liveness> {
    let dir = open(state_dir);
    let mut out = Vec::with_capacity(claims.len());
    let mut procs = BTreeMap::<(u32, u64), usize>::new();
    let mut keys = Vec::with_capacity(claims.len());
    for claim in claims {
        let (liveness, key) = assess_one(dir.as_ref(), claim);
        if let Some(key) = key {
            *procs.entry(key).or_default() += 1;
        }
        keys.push(key);
        out.push(liveness);
    }
    // One process cannot be two different native sessions.
    for (liveness, key) in out.iter_mut().zip(&keys) {
        if key.is_some_and(|k| procs[&k] > 1) {
            liveness.state = LiveState::Unknown;
            liveness.reason = "process_claimed_twice";
        }
    }
    // Two verified processes in one worktree are both live, but flagged.
    let mut trees = BTreeMap::<&str, usize>::new();
    for (liveness, claim) in out.iter().zip(claims) {
        if let (LiveState::Live, Some(cwd)) = (liveness.state, claim.cwd.as_deref()) {
            *trees.entry(cwd).or_default() += 1;
        }
    }
    for (liveness, claim) in out.iter_mut().zip(claims) {
        if liveness.state == LiveState::Live && claim.cwd.as_deref().is_some_and(|c| trees[c] > 1) {
            liveness.reason = "live_shared_worktree";
        }
    }
    out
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
