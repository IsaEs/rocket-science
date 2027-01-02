//! Per-user terminal host: a small background process that owns the PTYs of
//! TED's terminal tabs so they can survive closing and reopening the desktop
//! window. Live Windows update survival is not yet verified; the conservative
//! first-migration updater refuses while desktop/host sessions may run.
//!
//! * It is the same `ted` binary (`ted terminal-host run`), started from a
//!   private copy under `<state>/terminal-host/`, so replacing the installed
//!   `ted.exe` during an update is never blocked by a running host.
//! * IPC is newline-delimited JSON over a per-user local endpoint chosen by
//!   the kernel's access control, not by a secret: a Windows named pipe with a
//!   DACL for the current user's SID only, or a 0600 Unix socket in a 0700
//!   directory (see `terminal_host_transport`). No TCP port exists. A random
//!   token in `host.json` is only a second, defence-in-depth check; every
//!   connection starts with `hello{token, protocol}` and a different protocol
//!   is refused explicitly.
//! * Output is kept in a bounded ring with absolute byte offsets, so a client
//!   reconnecting later resumes without loss or duplication, or replays the
//!   retained scrollback.
//! * The host exits when it has no live child and no client for a while. On
//!   Windows it puts itself in a kill-on-close job object, so children never
//!   outlive it.
//! * Operating-system restarts end the host and its children; nothing here
//!   claims otherwise.

use crate::agent_live;
use crate::file_lock::FileLock;
use crate::terminal_host_transport as transport;
use anyhow::{Context, Result};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

/// Bumped whenever a request or reply changes incompatibly.
pub const PROTOCOL: u32 = 1;
pub const DIR: &str = "terminal-host";
const INFO_FILE: &str = "host.json";
const LOCK_FILE: &str = "host.lock";
pub const HISTORY_DIR: &str = "terminal-history";
pub const MAX_SESSIONS: usize = 8;
/// Output retained per session inside the host (absolute offsets keep counting).
pub const SCROLLBACK: usize = 4 * 1024 * 1024;
/// Simultaneous open connections to the host (unauthenticated ones included).
const MAX_CONNECTIONS: usize = 16;
const MAX_LINE: usize = 256 * 1024;
const MAX_READ: usize = 64 * 1024;
const MAX_WRITE: usize = 64 * 1024;
/// The host stays this long after its last live child and last client are gone.
const IDLE_EXIT: Duration = Duration::from_secs(120);
/// On-disk output history per terminal: trimmed to the newest `HISTORY_KEEP`
/// bytes whenever it grows past `HISTORY_MAX`.
pub const HISTORY_MAX: u64 = 6 * 1024 * 1024;
pub const HISTORY_KEEP: u64 = 3 * 1024 * 1024;

/// Session ids become file names: only plain UUID-like ids are accepted.
pub fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn history_path(state_dir: &Path, id: &str) -> PathBuf {
    state_dir.join(HISTORY_DIR).join(format!("{id}.log"))
}

/// Appends output to the history file, trimming it to the newest bytes.
pub struct History {
    path: PathBuf,
    file: Option<std::fs::File>,
    size: u64,
}
impl History {
    pub fn open(path: PathBuf) -> Self {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let mut h = Self {
            path,
            file: None,
            size,
        };
        h.reopen();
        h
    }
    fn reopen(&mut self) {
        self.file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .ok();
    }
    pub fn write(&mut self, bytes: &[u8]) {
        if let Some(f) = self.file.as_mut()
            && f.write_all(bytes).is_ok()
        {
            self.size += bytes.len() as u64;
        }
        if self.size > HISTORY_MAX {
            self.file = None;
            let tail = read_history(&self.path, HISTORY_KEEP as usize);
            if std::fs::write(&self.path, &tail).is_ok() {
                self.size = tail.len() as u64;
            }
            self.reopen();
        }
    }
}

/// The newest `limit` bytes of a history file (empty when missing).
pub fn read_history(path: &Path, limit: usize) -> Vec<u8> {
    use std::io::{Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(limit as u64);
    let mut out = Vec::new();
    if f.seek(SeekFrom::Start(start)).is_ok() {
        let _ = f.read_to_end(&mut out);
    }
    out
}

// ---------------------------------------------------------------- protocol

/// Identity written to `host.json`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostInfo {
    pub protocol: u32,
    pub version: String,
    pub pid: u32,
    /// Unix socket path or Windows pipe name.
    pub endpoint: String,
    pub token: String,
    pub exe: String,
    pub started_at: String,
    /// False when the host runs inside the job of the program that started it
    /// (breakaway was refused): it then ends with that job, and terminals may
    /// close together with the app. A record without the field counts as false.
    #[serde(default)]
    pub survives_app_exit: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Hello {
        token: String,
        protocol: u32,
        client_version: String,
    },
    Spawn(SpawnSpec),
    List,
    Read {
        id: String,
        #[serde(default)]
        launch: Option<String>,
        from: u64,
        max: usize,
    },
    Write {
        id: String,
        #[serde(default)]
        launch: Option<String>,
        data: String,
    },
    Resize {
        id: String,
        #[serde(default)]
        launch: Option<String>,
        cols: u16,
        rows: u16,
    },
    /// Explicit close: ends the child and forgets the session.
    Close {
        id: String,
        #[serde(default)]
        launch: Option<String>,
    },
    /// Stops the host. Refused while a child is alive unless `force`.
    Shutdown {
        force: bool,
    },
}

/// Identity of the agent record, so the host owns live-process evidence.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveSpec {
    pub provider: String,
    pub kind: String,
    pub record_id: String,
    pub issue: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpawnSpec {
    pub id: String,
    /// Unique per launch. Every later request names it, so a request meant for an
    /// earlier process of the same id can never act on a newer one.
    pub launch: String,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    pub live: Option<LiveSpec>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub launch: String,
    pub pid: u32,
    pub alive: bool,
    pub exit_code: Option<u32>,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    pub seq_start: u64,
    pub seq_end: u64,
    pub started_at: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `auth`, `protocol_mismatch`, `not_found`, `busy`, `limit`, `invalid`, `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_protocol: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionInfo>,
    /// `spawn` found a live session with this id and did not start another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<Vec<SessionInfo>>,
    /// Affirmative capability on an authenticated List response. Older
    /// protocol-1 hosts omit it and cannot fence new spawns during updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_admission_v1: Option<bool>,
    /// Base64 output starting at absolute offset `seq`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
    /// Bytes between the requested offset and the oldest retained byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<u32>,
}

impl Reply {
    fn ok() -> Self {
        Self {
            ok: true,
            ..Self::default()
        }
    }
    fn fail(code: &str, error: impl std::fmt::Display) -> Self {
        Self {
            ok: false,
            code: Some(code.into()),
            error: Some(error.to_string()),
            ..Self::default()
        }
    }
}

// ----------------------------------------------------------------- base64

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn b64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let value = |c: u8| B64.iter().position(|&b| b == c).map(|p| p as u32);
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for quad in bytes.chunks(4) {
        let pad = quad.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || quad[..4 - pad].contains(&b'=') {
            return None;
        }
        let mut n = 0u32;
        for &c in &quad[..4 - pad] {
            n = (n << 6) | value(c)?;
        }
        n <<= 6 * pad as u32;
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

// -------------------------------------------------------------- line I/O

/// Reads one `\n`-terminated line of at most `MAX_LINE` bytes. `None` on EOF.
fn read_line(reader: &mut impl BufRead) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let n = reader
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() != Some(&b'\n') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "terminal host line too long or cut off",
        ));
    }
    buf.pop();
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

fn send_line<T: Serialize>(stream: &mut impl Write, value: &T) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()
}

fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

// ----------------------------------------------------------------- server

#[derive(Default)]
struct Ring {
    bytes: VecDeque<u8>,
    /// Absolute offset of `bytes[0]`.
    base: u64,
}
impl Ring {
    fn push(&mut self, data: &[u8]) {
        self.bytes.extend(data);
        let excess = self.bytes.len().saturating_sub(SCROLLBACK);
        if excess > 0 {
            self.bytes.drain(..excess);
            self.base += excess as u64;
        }
    }
    fn end(&self) -> u64 {
        self.base + self.bytes.len() as u64
    }
    /// Bytes at `from` (clamped to the retained range) and the byte count that
    /// had already been dropped.
    fn read(&self, from: u64, max: usize) -> (u64, Vec<u8>, u64) {
        let dropped = self.base.saturating_sub(from);
        let start = from.max(self.base).min(self.end());
        let skip = (start - self.base) as usize;
        let data: Vec<u8> = self.bytes.iter().skip(skip).take(max).copied().collect();
        (start, data, dropped)
    }
}

struct Session {
    launch: String,
    pid: u32,
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    input: SyncSender<Vec<u8>>,
    ring: Arc<Mutex<Ring>>,
    cwd: String,
    /// What this process is, for adoption: program and the agent record it serves.
    identity: String,
    cols: u16,
    rows: u16,
    started_at: String,
    exit_code: Option<u32>,
    live: Option<agent_live::Registration>,
}

/// Program and agent record of a request. Arguments are left out on purpose:
/// starting and resuming the same task use different ones.
fn identity_of(spec: &SpawnSpec) -> String {
    let program = Path::new(&spec.program)
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match &spec.live {
        Some(live) => format!(
            "{program}|{}|{}|{}",
            live.provider, live.kind, live.record_id
        ),
        None => program,
    }
}

impl Session {
    /// A request must name this process' launch; an absent one is refused.
    fn matches(&self, launch: &Option<String>) -> bool {
        launch.as_ref().is_some_and(|l| *l == self.launch)
    }
    fn refresh(&mut self, state_dir: &Path) {
        if self.exit_code.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            self.exit_code = Some(status.exit_code());
            if let Some(registration) = self.live.take() {
                let _ = agent_live::mark_ended(state_dir, &registration);
            }
        }
    }
    fn info(&mut self, id: &str, state_dir: &Path) -> SessionInfo {
        self.refresh(state_dir);
        let (seq_start, seq_end) = self
            .ring
            .lock()
            .map(|r| (r.base, r.end()))
            .unwrap_or((0, 0));
        SessionInfo {
            id: id.into(),
            launch: self.launch.clone(),
            pid: self.pid,
            alive: self.exit_code.is_none(),
            exit_code: self.exit_code,
            cwd: self.cwd.clone(),
            cols: self.cols,
            rows: self.rows,
            seq_start,
            seq_end,
            started_at: self.started_at.clone(),
        }
    }
    /// Ends the child; true when the OS confirmed it exited.
    fn end(&mut self, state_dir: &Path) -> bool {
        self.refresh(state_dir);
        let mut exited = self.exit_code.is_some();
        if !exited && self.child.kill().is_ok() {
            exited = self.child.wait().is_ok();
        }
        if exited && let Some(registration) = self.live.take() {
            let _ = agent_live::mark_ended(state_dir, &registration);
        }
        exited
    }
}

struct Host {
    state_dir: PathBuf,
    token: String,
    sessions: Mutex<BTreeMap<String, Session>>,
    last_activity: Mutex<Instant>,
    clients: Mutex<usize>,
    /// Open connections, authenticated or not (bounded).
    connections: std::sync::atomic::AtomicUsize,
    stop: AtomicBool,
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols: cols.clamp(10, 500),
        rows: rows.clamp(3, 250),
        pixel_width: 0,
        pixel_height: 0,
    }
}

impl Host {
    fn touch(&self) {
        if let Ok(mut t) = self.last_activity.lock() {
            *t = Instant::now();
        }
    }

    fn spawn(&self, spec: SpawnSpec) -> Reply {
        if !safe_id(&spec.id) || !safe_id(&spec.launch) {
            return Reply::fail("invalid", "invalid session or launch id");
        }
        // Lock ordering: admission first, then sessions. The updater holds
        // admission while asking this host for a read-only List, and must be
        // able to observe any spawn that completed before it acquired the lock.
        let _admission = match FileLock::try_acquire_terminal_admission(&self.state_dir) {
            Ok(Some(guard)) => guard,
            Ok(None) => {
                return Reply::fail(
                    "busy",
                    "terminal launch deferred: update or another launch in progress",
                );
            }
            Err(_) => {
                return Reply::fail("failed", "terminal admission lock could not be verified");
            }
        };
        let Ok(mut sessions) = self.sessions.lock() else {
            return Reply::fail("failed", "session lock poisoned");
        };
        if let Some(existing) = sessions.get_mut(&spec.id) {
            let info = existing.info(&spec.id, &self.state_dir);
            if info.alive {
                // A different request for a live id is a client bug, not a reuse.
                if info.cwd != spec.cwd || existing.identity != identity_of(&spec) {
                    return Reply::fail(
                        "conflict",
                        "a running terminal with this id is another program, task or directory",
                    );
                }
                // The caller adopts the running process (and its launch id).
                return Reply {
                    ok: true,
                    existed: Some(true),
                    session: Some(info),
                    ..Reply::default()
                };
            }
        }
        // An exited session of the same id is replaced by the new process.
        let replacing = sessions.contains_key(&spec.id);
        if !replacing && sessions.len() >= MAX_SESSIONS {
            return Reply::fail("limit", "too many terminal sessions");
        }
        match self.start(&spec) {
            Ok(session) => {
                let mut session = session;
                let info = session.info(&spec.id, &self.state_dir);
                if let Some(old) = sessions.insert(spec.id.clone(), session) {
                    drop(old);
                }
                Reply {
                    ok: true,
                    existed: Some(false),
                    session: Some(info),
                    ..Reply::default()
                }
            }
            Err(e) => Reply::fail("failed", format!("{e:#}")),
        }
    }

    fn start(&self, spec: &SpawnSpec) -> Result<Session> {
        let pair = native_pty_system().openpty(pty_size(spec.cols, spec.rows))?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let mut command = CommandBuilder::new(&spec.program);
        command.args(&spec.args);
        command.cwd(&spec.cwd);
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        let child = pair
            .slave
            .spawn_command(command)
            .context("CLI could not be started")?;
        drop(pair.slave);
        let ring = Arc::new(Mutex::new(Ring::default()));
        let sink = Arc::clone(&ring);
        let mut history = History::open(history_path(&self.state_dir, &spec.id));
        let marker = b"\x1b[0m\r\n\x1b[2m[TED \xc2\xb7 yeni s\xc3\xbcre\xc3\xa7 ba\xc5\x9flat\xc4\xb1ld\xc4\xb1]\x1b[0m\r\n";
        history.write(marker);
        if let Ok(mut r) = ring.lock() {
            r.push(marker);
        }
        thread::spawn(move || {
            let mut buf = [0; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                history.write(&buf[..n]);
                if let Ok(mut r) = sink.lock() {
                    r.push(&buf[..n]);
                }
            }
        });
        let (input, in_rx) = mpsc::sync_channel::<Vec<u8>>(32);
        thread::spawn(move || {
            while let Ok(bytes) = in_rx.recv() {
                if writer
                    .write_all(&bytes)
                    .and_then(|_| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let pid = child.process_id().unwrap_or(0);
        // Verified live-state evidence is owned by the host: it keeps being
        // true (and gets closed) whether or not a window is attached.
        let live = match (&spec.live, pid) {
            (Some(live), pid) if pid != 0 => agent_live::register(
                &self.state_dir,
                &agent_live::Spec {
                    native_session_id: spec.id.clone(),
                    provider: live.provider.clone(),
                    kind: live.kind.clone(),
                    record_id: live.record_id.clone(),
                    issue: live.issue.clone(),
                    cwd: spec.cwd.clone(),
                },
                pid,
            )
            .ok(),
            _ => None,
        };
        Ok(Session {
            launch: spec.launch.clone(),
            pid,
            child,
            master: pair.master,
            input,
            ring,
            cwd: spec.cwd.clone(),
            identity: identity_of(spec),
            cols: spec.cols,
            rows: spec.rows,
            started_at: chrono::Utc::now().to_rfc3339(),
            exit_code: None,
            live,
        })
    }

    fn handle(&self, request: Request) -> Reply {
        self.touch();
        match request {
            Request::Hello { .. } => Reply::ok(),
            Request::Spawn(spec) => self.spawn(spec),
            Request::List => {
                let Ok(mut sessions) = self.sessions.lock() else {
                    return Reply::fail("failed", "session lock poisoned");
                };
                let list = sessions
                    .iter_mut()
                    .map(|(id, s)| s.info(id, &self.state_dir))
                    .collect();
                Reply {
                    ok: true,
                    sessions: Some(list),
                    update_admission_v1: Some(true),
                    ..Reply::default()
                }
            }
            Request::Read {
                id,
                launch,
                from,
                max,
            } => {
                let Ok(mut sessions) = self.sessions.lock() else {
                    return Reply::fail("failed", "session lock poisoned");
                };
                let Some(s) = sessions.get_mut(&id) else {
                    return Reply::fail("not_found", "terminal not found");
                };
                if !s.matches(&launch) {
                    return Reply::fail("stale", "terminal was restarted");
                }
                s.refresh(&self.state_dir);
                let Ok(ring) = s.ring.lock() else {
                    return Reply::fail("failed", "output lock poisoned");
                };
                let (seq, data, dropped) = ring.read(from, max.min(MAX_READ));
                Reply {
                    ok: true,
                    next: Some(seq + data.len() as u64),
                    seq: Some(seq),
                    dropped: Some(dropped),
                    exit_code: s.exit_code,
                    data: Some(b64_encode(&data)),
                    ..Reply::default()
                }
            }
            Request::Write { id, launch, data } => {
                let Some(bytes) = b64_decode(&data).filter(|b| b.len() <= MAX_WRITE) else {
                    return Reply::fail("invalid", "input is not valid or too long");
                };
                let Ok(sessions) = self.sessions.lock() else {
                    return Reply::fail("failed", "session lock poisoned");
                };
                match sessions.get(&id) {
                    None => Reply::fail("not_found", "terminal not found"),
                    Some(s) if !s.matches(&launch) => {
                        Reply::fail("stale", "terminal was restarted")
                    }
                    Some(s) => match s.input.try_send(bytes) {
                        Ok(()) => Reply::ok(),
                        Err(_) => Reply::fail("busy", "input queue full or closed"),
                    },
                }
            }
            Request::Resize {
                id,
                launch,
                cols,
                rows,
            } => {
                let Ok(mut sessions) = self.sessions.lock() else {
                    return Reply::fail("failed", "session lock poisoned");
                };
                match sessions.get_mut(&id) {
                    None => Reply::fail("not_found", "terminal not found"),
                    Some(s) if !s.matches(&launch) => {
                        Reply::fail("stale", "terminal was restarted")
                    }
                    Some(s) => match s.master.resize(pty_size(cols, rows)) {
                        Ok(()) => {
                            s.cols = cols;
                            s.rows = rows;
                            Reply::ok()
                        }
                        Err(e) => Reply::fail("failed", e),
                    },
                }
            }
            Request::Close { id, launch } => {
                let Ok(mut sessions) = self.sessions.lock() else {
                    return Reply::fail("failed", "session lock poisoned");
                };
                let Some(s) = sessions.get_mut(&id) else {
                    return Reply::fail("not_found", "terminal not found");
                };
                if !s.matches(&launch) {
                    return Reply::fail("stale", "terminal was restarted");
                }
                // The session is forgotten only after the OS confirmed the exit;
                // otherwise it stays so the child is never orphaned.
                if s.end(&self.state_dir) {
                    sessions.remove(&id);
                    Reply::ok()
                } else {
                    Reply::fail("failed", "child could not be ended")
                }
            }
            Request::Shutdown { force } => {
                let Ok(mut sessions) = self.sessions.lock() else {
                    return Reply::fail("failed", "session lock poisoned");
                };
                let live = sessions
                    .iter_mut()
                    .map(|(id, s)| s.info(id, &self.state_dir).alive)
                    .filter(|alive| *alive)
                    .count();
                if live > 0 && !force {
                    return Reply::fail("busy", format!("{live} terminal(s) are still running"));
                }
                for s in sessions.values_mut() {
                    s.end(&self.state_dir);
                }
                self.stop.store(true, Ordering::SeqCst);
                Reply::ok()
            }
        }
    }

    fn live_children(&self) -> usize {
        self.sessions
            .lock()
            .map(|mut sessions| {
                sessions
                    .iter_mut()
                    .map(|(id, s)| s.info(id, &self.state_dir).alive)
                    .filter(|alive| *alive)
                    .count()
            })
            .unwrap_or(0)
    }

    fn serve_connection(self: &Arc<Self>, mut stream: transport::Stream) {
        // Unauthenticated peers get a few seconds, then are dropped.
        stream.set_read_timeout(Some(Duration::from_secs(5)));
        let Ok(clone) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(clone);
        let authed = match read_line(&mut reader)
            .ok()
            .flatten()
            .and_then(|l| serde_json::from_str::<Request>(&l).ok())
        {
            Some(Request::Hello {
                token, protocol, ..
            }) => {
                if !same_secret(&token, &self.token) {
                    let _ = send_line(&mut stream, &Reply::fail("auth", "authentication failed"));
                    false
                } else if protocol != PROTOCOL {
                    let mut reply = Reply::fail(
                        "protocol_mismatch",
                        format!("host speaks protocol {PROTOCOL}, client {protocol}"),
                    );
                    reply.host_protocol = Some(PROTOCOL);
                    reply.host_version = Some(crate::selfupdate::version().into());
                    let _ = send_line(&mut stream, &reply);
                    false
                } else {
                    let mut reply = Reply::ok();
                    reply.host_protocol = Some(PROTOCOL);
                    reply.host_version = Some(crate::selfupdate::version().into());
                    send_line(&mut stream, &reply).is_ok()
                }
            }
            _ => false,
        };
        if !authed {
            return;
        }
        stream.set_read_timeout(None);
        if let Ok(mut n) = self.clients.lock() {
            *n += 1;
        }
        while let Ok(Some(line)) = read_line(&mut reader) {
            let reply = match serde_json::from_str::<Request>(&line) {
                Ok(Request::Hello { .. }) | Err(_) => Reply::fail("invalid", "invalid request"),
                Ok(request) => self.handle(request),
            };
            if send_line(&mut stream, &reply).is_err() {
                break;
            }
        }
        if let Ok(mut n) = self.clients.lock() {
            *n = n.saturating_sub(1);
        }
        self.touch();
    }
}

fn info_path(state_dir: &Path) -> PathBuf {
    state_dir.join(DIR).join(INFO_FILE)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Runs the host until it is idle or told to stop. Returns `Ok(false)` when
/// another host already owns this state directory.
pub fn serve(state_dir: &Path, idle_exit: Duration) -> Result<bool> {
    serve_with(state_dir, idle_exit, true)
}

/// `survives_app_exit` is recorded in `host.json`; `false` when the host had to
/// start inside the caller's job.
pub fn serve_with(state_dir: &Path, idle_exit: Duration, survives_app_exit: bool) -> Result<bool> {
    serve_under_admission(
        state_dir,
        idle_exit,
        survives_app_exit,
        acquire_host_admission(state_dir)?,
    )
}

fn acquire_host_admission(state_dir: &Path) -> Result<FileLock> {
    // The parent holds this lock while starting our private executable. Wait
    // briefly for that launch to finish; a running updater never gets bypassed.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match FileLock::try_acquire_terminal_admission(state_dir)? {
            Some(guard) => return Ok(guard),
            None if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            None => {
                anyhow::bail!("terminal host launch deferred: update or another launch in progress")
            }
        }
    }
}

fn serve_under_admission(
    state_dir: &Path,
    idle_exit: Duration,
    survives_app_exit: bool,
    admission: FileLock,
) -> Result<bool> {
    let dir = state_dir.join(DIR);
    harden_dir(&dir)?;
    harden_dir(&state_dir.join(HISTORY_DIR))?;
    let Some(_lock) = FileLock::try_acquire(&dir.join(LOCK_FILE))? else {
        return Ok(false);
    };
    let (listener, endpoint) = transport::bind(&dir, state_dir)
        .with_context(|| "cannot create the private terminal host endpoint")?;
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("no random source: {e}"))?;
    let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let info = HostInfo {
        protocol: PROTOCOL,
        version: crate::selfupdate::version().into(),
        pid: std::process::id(),
        endpoint: endpoint.clone(),
        token: token.clone(),
        exe: std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        started_at: chrono::Utc::now().to_rfc3339(),
        survives_app_exit,
    };
    write_private(&info_path(state_dir), &serde_json::to_vec_pretty(&info)?)?;
    let host = Arc::new(Host {
        state_dir: state_dir.to_path_buf(),
        token,
        sessions: Mutex::new(BTreeMap::new()),
        last_activity: Mutex::new(Instant::now()),
        clients: Mutex::new(0),
        connections: std::sync::atomic::AtomicUsize::new(0),
        stop: AtomicBool::new(false),
    });
    // Identity has been published. A later installer can now authenticate
    // and List; its admission lease will exclude new requests to Spawn.
    drop(admission);
    // Blocking accept on its own thread; the main loop watches idleness/stop and
    // wakes it with one last connection when it is time to leave.
    {
        let host = Arc::clone(&host);
        thread::spawn(move || {
            loop {
                let accepted = listener.accept();
                if host.stop.load(Ordering::SeqCst) {
                    break;
                }
                match accepted {
                    Ok(stream) => {
                        let open = host.connections.fetch_add(1, Ordering::SeqCst);
                        if open >= MAX_CONNECTIONS {
                            host.connections.fetch_sub(1, Ordering::SeqCst);
                            continue;
                        }
                        let host = Arc::clone(&host);
                        thread::spawn(move || {
                            host.serve_connection(stream);
                            host.connections.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                    Err(_) => thread::sleep(Duration::from_millis(100)),
                }
            }
        });
    }
    loop {
        thread::sleep(Duration::from_millis(25));
        if host.stop.load(Ordering::SeqCst) {
            break;
        }
        let idle = host
            .last_activity
            .lock()
            .map(|t| t.elapsed())
            .unwrap_or_default();
        let clients = host.clients.lock().map(|n| *n).unwrap_or(0);
        if clients == 0 && idle >= idle_exit && host.live_children() == 0 {
            host.stop.store(true, Ordering::SeqCst);
            break;
        }
    }
    let _ = transport::connect(&endpoint, std::process::id());
    // Only remove the identity file this host wrote.
    if std::fs::read(info_path(state_dir))
        .ok()
        .and_then(|b| serde_json::from_slice::<HostInfo>(&b).ok())
        .is_some_and(|i| i.pid == info.pid && i.token == info.token)
    {
        let _ = std::fs::remove_file(info_path(state_dir));
    }
    Ok(true)
}

/// Entry point of `ted terminal-host run`: confines children to this process'
/// lifetime on Windows, then serves. Failing to confine is fatal: a host whose
/// children could outlive it would orphan terminals nobody can reach.
pub fn run_process(state_dir: &Path, in_caller_job: bool) -> Result<()> {
    let admission = acquire_host_admission(state_dir)?;
    confine_children()?;
    serve_under_admission(state_dir, IDLE_EXIT, !in_caller_job, admission).map(|_| ())
}

/// Windows: a kill-on-close job object so no child outlives the host, even if
/// the host crashes. The GUI is not in this job, so it ending never touches it.
#[cfg(windows)]
fn confine_children() -> Result<()> {
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: plain Win32 calls with a zeroed, correctly sized struct; the job
    // handle is intentionally leaked so it lives exactly as long as the process.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(std::io::Error::last_os_error()).context("CreateJobObject failed");
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
        {
            return Err(std::io::Error::last_os_error()).context("SetInformationJobObject failed");
        }
        if AssignProcessToJobObject(job, GetCurrentProcess()) == 0 {
            return Err(std::io::Error::last_os_error()).context("AssignProcessToJobObject failed");
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn confine_children() -> Result<()> {
    Ok(())
}

// ----------------------------------------------------------------- client

#[derive(Debug)]
pub enum ConnectError {
    /// No cooperating host was found; the endpoint and process are absent.
    NotRunning,
    /// A host may be publishing its identity, or its identity is missing.
    /// Never treat this as proof of absence.
    IdentityPending,
    /// The host runs another protocol; its sessions cannot be controlled from here.
    Incompatible {
        host_protocol: u32,
        host_version: String,
    },
    Other(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRunning => write!(f, "terminal host is not running"),
            Self::IdentityPending => write!(
                f,
                "terminal host identity is not available; a host may be running"
            ),
            Self::Incompatible {
                host_protocol,
                host_version,
            } => write!(
                f,
                "terminal host {host_version} speaks protocol {host_protocol}, this TED speaks {PROTOCOL}"
            ),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for ConnectError {}

/// Acquire only an existing plain lock file; never create state while probing.
fn existing_host_lock(state_dir: &Path) -> Result<Option<FileLock>, ConnectError> {
    let lock_path = state_dir.join(DIR).join(LOCK_FILE);
    let metadata = match std::fs::symlink_metadata(&lock_path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(ConnectError::Other(format!(
                "terminal host lock could not be checked: {e}"
            )));
        }
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(ConnectError::Other(
            "terminal host lock is not a plain file".into(),
        ));
    }
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .and_then(FileLock::try_from_file)
        .map_err(|e| ConnectError::Other(format!("terminal host lock could not be checked: {e}")))
}

/// Identity errors are not absence. If no record exists, only an absent host
/// directory (first launch) or a positively free, existing host lock can prove
/// that no cooperating host owns this state. This probe creates no files.
fn checked_info(state_dir: &Path) -> Result<HostInfo, ConnectError> {
    let path = info_path(state_dir);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => Err(ConnectError::Other(
            "terminal host identity is not a plain file".into(),
        )),
        Ok(_) => {
            let bytes = std::fs::read(&path).map_err(|e| {
                ConnectError::Other(format!("terminal host identity could not be read: {e}"))
            })?;
            let info: HostInfo = serde_json::from_slice(&bytes).map_err(|e| {
                ConnectError::Other(format!("terminal host identity could not be parsed: {e}"))
            })?;
            if info.pid == 0
                || info.protocol == 0
                || info.endpoint.is_empty()
                || info.token.len() != 64
                || !info.token.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(ConnectError::Other(
                    "terminal host identity has invalid fields".into(),
                ));
            }
            Ok(info)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let dir = state_dir.join(DIR);
            match std::fs::symlink_metadata(&dir) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(ConnectError::NotRunning),
                Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
                    let lock = existing_host_lock(state_dir)?;
                    match lock {
                        Some(_guard)
                            if std::fs::symlink_metadata(&path)
                                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                        {
                            Err(ConnectError::NotRunning)
                        }
                        _ => Err(ConnectError::IdentityPending),
                    }
                }
                Ok(_) => Err(ConnectError::Other(
                    "terminal host directory is not a plain directory".into(),
                )),
                Err(e) => Err(ConnectError::Other(format!(
                    "terminal host directory could not be checked: {e}"
                ))),
            }
        }
        Err(e) => Err(ConnectError::Other(format!(
            "terminal host identity could not be checked: {e}"
        ))),
    }
}

struct Conn {
    stream: transport::Stream,
    reader: BufReader<transport::Stream>,
}

pub struct Client {
    state_dir: PathBuf,
    info: HostInfo,
    conn: Mutex<Option<Conn>>,
}

fn open(info: &HostInfo) -> Result<Conn, ConnectError> {
    let stream = transport::connect(&info.endpoint, info.pid).map_err(|e| match e {
        transport::OpenError::Absent => ConnectError::NotRunning,
        transport::OpenError::Foreign(why) => ConnectError::Other(why),
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(5)));
    let reader = BufReader::new(
        stream
            .try_clone()
            .map_err(|e| ConnectError::Other(e.to_string()))?,
    );
    let mut conn = Conn { stream, reader };
    let hello = Request::Hello {
        token: info.token.clone(),
        protocol: PROTOCOL,
        client_version: crate::selfupdate::version().into(),
    };
    let reply = exchange(&mut conn, &hello)
        .map_err(|e| ConnectError::Other(format!("terminal host did not answer: {e}")))?;
    if reply.ok {
        return Ok(conn);
    }
    match reply.code.as_deref() {
        Some("protocol_mismatch") => Err(ConnectError::Incompatible {
            host_protocol: reply.host_protocol.unwrap_or(0),
            host_version: reply.host_version.unwrap_or_default(),
        }),
        _ => Err(ConnectError::Other(
            reply
                .error
                .unwrap_or_else(|| "host refused the connection".into()),
        )),
    }
}

fn exchange(conn: &mut Conn, request: &Request) -> std::io::Result<Reply> {
    send_line(&mut conn.stream, request)?;
    let line = read_line(&mut conn.reader)?.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "terminal host closed")
    })?;
    serde_json::from_str(&line).map_err(std::io::Error::other)
}

impl Client {
    /// Connects to a running host only; never starts one.
    pub fn connect(state_dir: &Path) -> Result<Self, ConnectError> {
        let info = checked_info(state_dir)?;
        // A host of another protocol is reported without even connecting.
        if info.protocol != PROTOCOL {
            return Err(ConnectError::Incompatible {
                host_protocol: info.protocol,
                host_version: info.version,
            });
        }
        let conn = match open(&info) {
            Ok(conn) => conn,
            // An absent endpoint and old PID are not enough: a replacement may
            // already own the lock but have yet to publish its new identity.
            Err(ConnectError::NotRunning) => {
                if !matches!(agent_live::probe(info.pid), agent_live::Probe::Absent) {
                    return Err(ConnectError::Other(format!(
                        "terminal host (pid {}) may be alive but not reachable",
                        info.pid
                    )));
                }
                let Some(_guard) = existing_host_lock(state_dir)? else {
                    return Err(ConnectError::IdentityPending);
                };
                // Hold the lock while verifying the previously observed
                // generation has not changed and the PID is still absent.
                if checked_info(state_dir).is_ok_and(|current| current == info)
                    && matches!(agent_live::probe(info.pid), agent_live::Probe::Absent)
                {
                    return Err(ConnectError::NotRunning);
                }
                return Err(ConnectError::IdentityPending);
            }
            Err(e) => return Err(e),
        };
        Ok(Self {
            state_dir: state_dir.to_path_buf(),
            info,
            conn: Mutex::new(Some(conn)),
        })
    }

    /// Connects, starting the host first when none runs. `exe` is the TED
    /// binary to copy and launch.
    pub fn connect_or_start(state_dir: &Path, exe: &Path) -> Result<Self, ConnectError> {
        // Another launch may be publishing metadata. Wait briefly, but
        // never spawn while existence is unknown.
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match Self::connect(state_dir) {
                Err(ConnectError::NotRunning) => break,
                Err(ConnectError::IdentityPending) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(100));
                }
                other => return other,
            }
        }
        start_host(state_dir, exe).map_err(|e| ConnectError::Other(format!("{e:#}")))?;
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match Self::connect(state_dir) {
                Err(ConnectError::NotRunning | ConnectError::IdentityPending)
                    if Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(100));
                }
                other => return other,
            }
        }
    }

    pub fn info(&self) -> &HostInfo {
        &self.info
    }

    fn call(&self, request: &Request, retry: bool) -> Result<Reply, CallError> {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| CallError::NotSent("terminal host lock".into()))?;
        for attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(open(&self.info).map_err(|e| CallError::NotSent(e.to_string()))?);
            }
            let conn = guard.as_mut().expect("connection was just opened");
            match exchange(conn, request) {
                Ok(reply) => return Ok(reply),
                Err(e) => {
                    *guard = None;
                    // Only requests without side effects are repeated.
                    if attempt == 1 || !retry {
                        return Err(CallError::Uncertain(format!(
                            "terminal host unreachable: {e}"
                        )));
                    }
                }
            }
        }
        Err(CallError::Uncertain("terminal host unreachable".into()))
    }

    fn ok(&self, request: &Request, retry: bool) -> Result<Reply, String> {
        let reply = self.call(request, retry).map_err(|e| e.to_string())?;
        if reply.ok {
            Ok(reply)
        } else {
            Err(reply.error.unwrap_or_else(|| "terminal host error".into()))
        }
    }

    /// Starts (or adopts) the session. Only `Refused` and `NotSent` prove that no
    /// process was started; `Uncertain` may have started one, so the caller must
    /// not start another anywhere else.
    pub fn spawn(&self, spec: SpawnSpec) -> Result<(SessionInfo, bool), SpawnError> {
        let launch = spec.launch.clone();
        let id = spec.id.clone();
        match self.call(&Request::Spawn(spec), false) {
            Ok(reply) if reply.ok => {
                let existed = reply.existed.unwrap_or(false);
                reply
                    .session
                    .map(|s| (s, existed))
                    .ok_or_else(|| SpawnError::Uncertain("terminal host sent no session".into()))
            }
            Ok(reply) if reply.code.as_deref() == Some("conflict") => Err(SpawnError::Conflict(
                reply.error.unwrap_or_else(|| "conflicting terminal".into()),
            )),
            Ok(reply) => Err(SpawnError::Refused(
                reply
                    .error
                    .unwrap_or_else(|| "terminal host refused".into()),
            )),
            Err(CallError::NotSent(e)) => Err(SpawnError::NotSent(e)),
            Err(CallError::Uncertain(e)) => {
                // The request may have been executed: look for exactly this launch.
                for _ in 0..3 {
                    thread::sleep(Duration::from_millis(200));
                    if let Ok(list) = self.list()
                        && let Some(found) =
                            list.into_iter().find(|s| s.id == id && s.launch == launch)
                    {
                        return Ok((found, false));
                    }
                }
                Err(SpawnError::Uncertain(e))
            }
        }
    }

    fn list_with_admission(&self) -> Result<(Vec<SessionInfo>, bool), String> {
        let reply = self.ok(&Request::List, true)?;
        let fenced = reply.update_admission_v1 == Some(true);
        let sessions = reply
            .sessions
            .ok_or_else(|| "terminal host sent no session list".to_string())?;
        Ok((sessions, fenced))
    }

    pub fn list(&self) -> Result<Vec<SessionInfo>, String> {
        self.list_with_admission().map(|(sessions, _)| sessions)
    }

    /// Output from absolute offset `from`.
    pub fn read(&self, id: &str, launch: &str, from: u64) -> Result<ReadOutput, String> {
        let reply = self.ok(
            &Request::Read {
                id: id.into(),
                launch: Some(launch.into()),
                from,
                max: MAX_READ,
            },
            true,
        )?;
        Ok(ReadOutput {
            bytes: reply
                .data
                .as_deref()
                .and_then(b64_decode)
                .ok_or("terminal host sent invalid output")?,
            next: reply.next.unwrap_or(from),
            dropped: reply.dropped.unwrap_or(0),
            exit_code: reply.exit_code,
        })
    }

    pub fn write(&self, id: &str, launch: &str, data: &[u8]) -> Result<(), String> {
        self.ok(
            &Request::Write {
                id: id.into(),
                launch: Some(launch.into()),
                data: b64_encode(data),
            },
            false,
        )
        .map(|_| ())
    }

    pub fn resize(&self, id: &str, launch: &str, cols: u16, rows: u16) -> Result<(), String> {
        self.ok(
            &Request::Resize {
                id: id.into(),
                launch: Some(launch.into()),
                cols,
                rows,
            },
            true,
        )
        .map(|_| ())
    }

    /// Explicit close: the child is ended. A session that is already gone is fine.
    pub fn close(&self, id: &str, launch: &str) -> Result<(), String> {
        let reply = self
            .call(
                &Request::Close {
                    id: id.into(),
                    launch: Some(launch.into()),
                },
                false,
            )
            .map_err(|e| e.to_string())?;
        match (reply.ok, reply.code.as_deref()) {
            // Only an absent id or a confirmed close is safe. A stale launch
            // means a newer process still exists; retain the UI record/history.
            (true, _) | (_, Some("not_found")) => Ok(()),
            _ => Err(reply
                .error
                .unwrap_or_else(|| "terminal could not be closed".into())),
        }
    }

    pub fn shutdown(&self, force: bool) -> Result<(), String> {
        self.ok(&Request::Shutdown { force }, false).map(|_| ())
    }

    /// True when the host process is positively gone (so no child of it survives:
    /// on Windows they die with its job). A host that merely does not answer is
    /// not gone.
    pub fn host_gone(&self) -> bool {
        matches!(agent_live::probe(self.info.pid), agent_live::Probe::Absent)
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }
}

/// Why a request could not be completed.
#[derive(Debug)]
enum CallError {
    /// The request never reached the host.
    NotSent(String),
    /// It may have been executed.
    Uncertain(String),
}
impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSent(e) | Self::Uncertain(e) => write!(f, "{e}"),
        }
    }
}

#[derive(Debug)]
pub enum SpawnError {
    /// No connection: nothing was started.
    NotSent(String),
    /// The host answered and refused: nothing was started.
    Refused(String),
    /// The answer was lost: a process may exist. Never start another elsewhere.
    Uncertain(String),
    /// A live process with this id exists but was started differently.
    Conflict(String),
}
impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSent(e) | Self::Refused(e) | Self::Uncertain(e) | Self::Conflict(e) => {
                write!(f, "{e}")
            }
        }
    }
}

#[derive(Debug)]
pub struct ReadOutput {
    pub bytes: Vec<u8>,
    pub next: u64,
    pub dropped: u64,
    pub exit_code: Option<u32>,
}

/// Copies `exe` to a private, version-keyed file under the state directory and
/// starts the host from it, detached from this process.
/// Starts the host. Returns whether it can outlive the app: `false` when the
/// caller's job did not allow breakaway and the host runs inside that job.
pub fn start_host(state_dir: &Path, exe: &Path) -> Result<bool> {
    // The installed executable cannot be copied while a cooperating installer
    // replaces it. A newly started host separately acquires this same lease
    // before publishing its identity (the parent releases after spawn).
    let _admission = FileLock::try_acquire_terminal_admission(state_dir)?
        .context("terminal host launch deferred: update or another launch in progress")?;
    let dir = state_dir.join(DIR);
    harden_dir(&dir)?;
    // Named by content: a different or tampered file can never pass as the copy.
    let digest = file_digest(exe).with_context(|| format!("cannot read {}", exe.display()))?;
    let name = format!("ted-host-{}{}", &digest[..16], std::env::consts::EXE_SUFFIX);
    let copy = dir.join(&name);
    if copy.exists() && file_digest(&copy).ok().as_deref() != Some(digest.as_str()) {
        std::fs::remove_file(&copy).context("a host copy with the wrong content is in the way")?;
    }
    if !copy.exists() {
        let staged = dir.join(format!("{name}.part"));
        let _ = std::fs::remove_file(&staged);
        std::fs::copy(exe, &staged)?;
        if file_digest(&staged)? != digest {
            let _ = std::fs::remove_file(&staged);
            anyhow::bail!("the copied terminal host does not match the installed TED");
        }
        std::fs::rename(&staged, &copy)?;
    }
    cleanup_old_copies(&dir, &name);
    let mut command = crate::background_process::command(&copy);
    command
        .arg("terminal-host")
        .arg("run")
        .arg("--state-dir")
        .arg(state_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB
        command.creation_flags(0x0000_0008 | 0x0000_0200 | 0x0100_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    match command.spawn() {
        Ok(_) => Ok(true),
        // The caller runs inside a job that does not allow its processes to leave
        // it. That is the environment's policy and is not worked around: the host
        // starts inside the same job and lives as long as the job does.
        #[cfg(windows)]
        Err(e) if e.raw_os_error() == Some(5) => {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0000_0008 | 0x0000_0200);
            // The host records this in host.json and the app says so.
            command.arg("--in-caller-job");
            command
                .spawn()
                .map(|_| false)
                .with_context(|| format!("cannot start the terminal host {}", copy.display()))
        }
        Err(e) => {
            Err(e).with_context(|| format!("cannot start the terminal host {}", copy.display()))
        }
    }
}

fn file_digest(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Creates `dir` private to the current user: not a link/reparse point, mode 0700
/// on Unix, and on Windows an ACL without inheritance granting only this user.
fn harden_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        anyhow::bail!("{} must be a plain directory", dir.display());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            anyhow::bail!("{} must not be a reparse point", dir.display());
        }
        let sid = crate::terminal_host_transport::current_user_sid()
            .context("cannot read the current user SID")?;
        // Drop every explicit entry someone may have added earlier (and let the
        // children inherit again), then keep only the current user on the folder.
        let reset = crate::background_process::command("icacls")
            .arg(dir)
            .args(["/reset", "/C", "/Q"])
            .stdin(std::process::Stdio::null())
            .output()
            .context("icacls could not run")?;
        if !reset.status.success() {
            anyhow::bail!(
                "icacls could not reset {}: {}",
                dir.display(),
                String::from_utf8_lossy(&reset.stdout).trim()
            );
        }
        let status = crate::background_process::command("icacls")
            .arg(dir)
            .args(["/inheritance:r", "/grant:r"])
            .arg(format!("*{sid}:(OI)(CI)F"))
            .stdin(std::process::Stdio::null())
            .output()
            .context("icacls could not run")?;
        if !status.status.success() {
            anyhow::bail!(
                "icacls could not restrict {}: {}",
                dir.display(),
                String::from_utf8_lossy(&status.stdout).trim()
            );
        }
    }
    Ok(())
}

/// Removes host copies other than the current one. A copy that a running host
/// still executes cannot be deleted on Windows; that failure is ignored.
fn cleanup_old_copies(dir: &Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("ted-host-") && name != keep {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Conservative first-migration update lease. Its held desktop lock prevents
/// another cooperating desktop of this same configured state from starting
/// during *all* bundle swaps, rollback, or refusal. A count written by a
/// legacy desktop is never proof of safety. Until real native host survival
/// is verified, even a protocol-compatible live host defers installation.
pub struct UpdateGuard {
    _desktop: FileLock,
    _admission: FileLock,
    state_dir: PathBuf,
}

impl UpdateGuard {
    pub fn acquire(state_dir: &Path) -> Result<Self, String> {
        let desktop = FileLock::try_acquire_desktop(state_dir)
            .map_err(|_| "ertelendi: TED masaüstü kilidi güvenilir biçimde doğrulanamadı".to_string())?
            .ok_or_else(|| "ertelendi: TED masaüstü açık veya başka bir güncelleme çalışıyor. Açık terminalleri kapatın, tepsiden TED'den tamamen çıkın ve aynı yapılandırmayla CLI üzerinden güncelleyin.".to_string())?;
        let admission = FileLock::try_acquire_terminal_admission(state_dir)
            .map_err(|_| {
                "ertelendi: terminal başlatma kilidi güvenilir biçimde doğrulanamadı".to_string()
            })?
            .ok_or_else(|| {
                "ertelendi: terminal başlatma işlemi sürüyor; tekrar deneyin".to_string()
            })?;
        let guard = Self {
            _desktop: desktop,
            _admission: admission,
            state_dir: state_dir.to_path_buf(),
        };
        guard.check()?;
        Ok(guard)
    }

    /// Recheck immediately before each tool's replacement. The guard remains
    /// owned by the caller through rename/rollback, rather than a released
    /// check-then-act probe. The admission lock excludes cooperating host
    /// starts and spawns even when desktop is absent. Old hidden host CLI
    /// binaries/other configs and malicious same-user processes are outside
    /// this state-local cooperative lease.
    pub fn check(&self) -> Result<(), String> {
        gate_decision(&status(&self.state_dir))
    }
}

pub fn gate_decision(host: &HostStatus) -> Result<(), String> {
    match host.state {
        "none" if host.live_known => Ok(()),
        "compatible" if host.live_known && host.live_sessions == 0 && host.spawn_admission_fenced => Ok(()),
        "compatible" if host.live_known && host.live_sessions == 0 => Err(
            "ertelendi: eski terminal hostu yeni oturum başlatmaya karşı kilidi desteklemiyor. Hostun kendiliğinden kapanmasını bekleyin.".into()
        ),
        "compatible" if host.live_known => Err(format!(
            "ertelendi: terminal hostunda {} açık oturum var. Terminal koruması doğrulanana kadar önce oturumları kapatın.", host.live_sessions
        )),
        _ => Err("ertelendi: terminal hostu uyumsuz veya açık oturum durumu doğrulanamadı; güncelleme yapılmaz".into()),
    }
}

/// What an updater needs to decide about replacing TED.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostStatus {
    /// `none`, `compatible` or `incompatible`.
    pub state: &'static str,
    pub live_sessions: usize,
    /// False when the count could not be read: callers must assume terminals run.
    pub live_known: bool,
    pub host_version: Option<String>,
    pub host_protocol: Option<u32>,
    /// `Some(false)`: the host ends with the app that started it (job fallback or
    /// an old record), so terminals are not safe across a restart.
    pub survives_app_exit: Option<bool>,
    /// Advertised by this authenticated, current host List only; never inferred
    /// from the on-disk version or from the matching protocol number.
    pub spawn_admission_fenced: bool,
}

pub fn status(state_dir: &Path) -> HostStatus {
    match Client::connect(state_dir) {
        Ok(client) => {
            let result = client.list_with_admission();
            let fenced = result.as_ref().is_ok_and(|(_, fenced)| *fenced);
            let live = result.map(|(l, _)| l.iter().filter(|s| s.alive).count());
            HostStatus {
                state: "compatible",
                live_known: live.is_ok(),
                live_sessions: live.unwrap_or(0),
                host_version: Some(client.info.version.clone()),
                host_protocol: Some(client.info.protocol),
                survives_app_exit: Some(client.info.survives_app_exit),
                spawn_admission_fenced: fenced,
            }
        }
        Err(ConnectError::Incompatible {
            host_protocol,
            host_version,
        }) => HostStatus {
            state: "incompatible",
            // Unknown from here; callers must treat it as "may be running".
            live_sessions: 0,
            live_known: false,
            host_version: Some(host_version),
            host_protocol: Some(host_protocol),
            survives_app_exit: None,
            spawn_admission_fenced: false,
        },
        // Anything but a proven absence: a host may be running and owning terminals.
        Err(ConnectError::Other(_) | ConnectError::IdentityPending) => HostStatus {
            state: "unknown",
            live_sessions: 0,
            live_known: false,
            host_version: None,
            host_protocol: None,
            survives_app_exit: None,
            spawn_admission_fenced: false,
        },
        Err(ConnectError::NotRunning) => HostStatus {
            state: "none",
            live_known: true,
            live_sessions: 0,
            host_version: None,
            host_protocol: None,
            survives_app_exit: None,
            spawn_admission_fenced: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_all_lengths() {
        for len in 0..40usize {
            let data: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(b64_decode(&b64_encode(&data)).as_deref(), Some(&data[..]));
        }
        assert_eq!(b64_encode(b"Man"), "TWFu");
        assert!(b64_decode("TW=u").is_none());
        assert!(b64_decode("TWF").is_none());
    }

    #[test]
    fn ring_uses_absolute_offsets_and_reports_dropped() {
        let mut ring = Ring::default();
        ring.push(b"hello");
        let (start, data, dropped) = ring.read(2, 100);
        assert_eq!((start, data.as_slice(), dropped), (2, &b"llo"[..], 0));
        ring.push(&vec![b'x'; SCROLLBACK]);
        assert_eq!(ring.base, 5);
        let (start, data, dropped) = ring.read(0, 3);
        assert_eq!((start, data.len(), dropped), (5, 3, 5));
        // Reading past the end yields nothing and no drop.
        let (start, data, dropped) = ring.read(ring.end() + 9, 10);
        assert_eq!((start, data.len(), dropped), (ring.end(), 0, 0));
    }

    fn host(state: &'static str, live: usize, protocol: u32) -> HostStatus {
        HostStatus {
            state,
            live_known: true,
            live_sessions: live,
            host_version: Some("x".into()),
            host_protocol: Some(protocol),
            survives_app_exit: Some(true),
            spawn_admission_fenced: true,
        }
    }

    #[test]
    fn update_gate_defers_until_no_live_host_is_verified() {
        assert!(gate_decision(&host("none", 0, 0)).is_ok());
        assert!(gate_decision(&host("compatible", 0, 1)).is_ok());
        let mut old = host("compatible", 0, PROTOCOL);
        old.spawn_admission_fenced = false;
        assert!(gate_decision(&old).is_err());
        // Matching protocol or an affirmative launch flag is not proof of
        // successful Windows restart survival; deny every live host.
        assert!(gate_decision(&host("compatible", 2, PROTOCOL)).is_err());
        assert!(gate_decision(&host("incompatible", 0, 9)).is_err());
        let mut inside_job = host("compatible", 2, PROTOCOL);
        inside_job.survives_app_exit = Some(false);
        assert!(gate_decision(&inside_job).is_err());
        inside_job.survives_app_exit = None;
        assert!(gate_decision(&inside_job).is_err());
        inside_job.live_sessions = 0;
        assert!(gate_decision(&inside_job).is_ok());

        let mut unknown = host("compatible", 0, 1);
        unknown.live_known = false;
        assert!(gate_decision(&unknown).is_err());
        let mut silent = host("unknown", 0, 1);
        silent.live_known = false;
        assert!(gate_decision(&silent).is_err());
    }

    #[test]
    fn authenticated_legacy_idle_host_is_not_permission_to_install() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join(DIR);
        harden_dir(&dir).unwrap();
        let _lock = FileLock::try_acquire(&dir.join(LOCK_FILE))
            .unwrap()
            .unwrap();
        let (listener, endpoint) = transport::bind(&dir, state.path()).unwrap();
        let token = "1".repeat(64);
        let info = HostInfo {
            protocol: PROTOCOL,
            version: "old-compatible-host".into(),
            pid: std::process::id(),
            endpoint,
            token: token.clone(),
            exe: String::new(),
            started_at: String::new(),
            survives_app_exit: true,
        };
        write_private(
            &info_path(state.path()),
            &serde_json::to_vec(&info).unwrap(),
        )
        .unwrap();
        let server = thread::spawn(move || {
            let mut stream = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let hello: Request =
                serde_json::from_str(&read_line(&mut reader).unwrap().unwrap()).unwrap();
            assert!(
                matches!(hello, Request::Hello { token: t, protocol, .. } if t == token && protocol == PROTOCOL)
            );
            send_line(&mut stream, &Reply::ok()).unwrap();
            let list: Request =
                serde_json::from_str(&read_line(&mut reader).unwrap().unwrap()).unwrap();
            assert!(matches!(list, Request::List));
            // Exact shape produced by the published protocol-1 host before
            // this capability: known, empty list, no admission field.
            send_line(
                &mut stream,
                &serde_json::json!({"ok": true, "sessions": []}),
            )
            .unwrap();
        });
        let error = UpdateGuard::acquire(state.path())
            .err()
            .expect("must defer old host");
        assert!(error.contains("eski terminal hostu"), "{error}");
        server.join().unwrap();
        assert!(
            FileLock::try_acquire_desktop(state.path())
                .unwrap()
                .is_some()
        );
        assert!(
            FileLock::try_acquire_terminal_admission(state.path())
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn legacy_desktop_count_is_not_permission_and_first_launch_is_fenced() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("new-state");
        let guard = UpdateGuard::acquire(&state).unwrap();
        assert!(state.join("desktop.lock").is_file());
        // Simulate the published .28.2 desktop's exact fs2 lock entry point.
        assert!(
            FileLock::try_acquire(&state.join("desktop.lock"))
                .unwrap()
                .is_none()
        );
        guard.check().unwrap();
        drop(guard);
        let legacy = FileLock::try_acquire(&state.join("desktop.lock"))
            .unwrap()
            .unwrap();
        for count in ["0", "3", "junk"] {
            std::fs::write(state.join("desktop.sessions"), count).unwrap();
            assert!(UpdateGuard::acquire(&state).is_err());
            assert!(!state.join("desktop.quit").exists());
        }
        std::fs::remove_file(state.join("desktop.sessions")).unwrap();
        assert!(UpdateGuard::acquire(&state).is_err());
        drop(legacy);
        assert!(UpdateGuard::acquire(&state).is_ok());
    }

    #[test]
    fn a_dead_record_is_absence_but_an_unreachable_live_host_is_not() {
        let dir = tempfile::tempdir().unwrap();
        // No record at all: nothing runs.
        assert_eq!(status(dir.path()).state, "none");
        // A record that names this (live) process but no endpoint: not "none".
        let info = HostInfo {
            endpoint: dir.path().join("nothing.sock").display().to_string(),
            token: "0".repeat(64),
            protocol: PROTOCOL,
            pid: std::process::id(),
            version: "x".into(),
            exe: String::new(),
            started_at: String::new(),
            survives_app_exit: true,
        };
        std::fs::create_dir_all(info_path(dir.path()).parent().unwrap()).unwrap();
        std::fs::write(info_path(dir.path()), serde_json::to_vec(&info).unwrap()).unwrap();
        assert_ne!(status(dir.path()).state, "none");
    }

    #[test]
    fn missing_or_invalid_identity_is_never_absence_while_host_lock_exists() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join(DIR);
        assert_eq!(status(state.path()).state, "none");
        assert!(!dir.exists(), "status creates nothing");
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(status(state.path()).state, "unknown");
        assert!(!dir.join(LOCK_FILE).exists(), "status does not create lock");
        let lock = FileLock::try_acquire(&dir.join(LOCK_FILE))
            .unwrap()
            .unwrap();
        let before = status(state.path());
        assert_eq!(before.state, "unknown");
        assert!(!before.live_known);
        assert!(gate_decision(&before).is_err());
        let path = info_path(state.path());
        std::fs::write(&path, b"broken metadata").unwrap();
        let broken = status(state.path());
        assert_eq!(broken.state, "unknown");
        assert!(!broken.live_known);
        assert!(gate_decision(&broken).is_err());
        std::fs::remove_file(&path).unwrap();
        drop(lock);
        assert_eq!(
            status(state.path()).state,
            "none",
            "free existing lock proves cooperating host absent"
        );
    }

    #[test]
    #[cfg(any(unix, windows))]
    fn stale_identity_requires_free_existing_lock_to_prove_absence() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join(DIR);
        std::fs::create_dir(&dir).unwrap();
        // No real process is created or killed; confirm the synthetic PID is absent.
        let pid = i32::MAX as u32;
        assert_eq!(agent_live::probe(pid), agent_live::Probe::Absent);
        let info = HostInfo {
            endpoint: dir.join("not-present.sock").display().to_string(),
            token: "0".repeat(64),
            protocol: PROTOCOL,
            pid,
            version: "x".into(),
            exe: String::new(),
            started_at: String::new(),
            survives_app_exit: true,
        };
        std::fs::write(info_path(state.path()), serde_json::to_vec(&info).unwrap()).unwrap();
        assert_eq!(status(state.path()).state, "unknown");
        assert!(!dir.join(LOCK_FILE).exists());
        let lock = FileLock::try_acquire(&dir.join(LOCK_FILE))
            .unwrap()
            .unwrap();
        assert!(matches!(
            Client::connect(state.path()),
            Err(ConnectError::IdentityPending)
        ));
        let pending = status(state.path());
        assert_eq!(pending.state, "unknown");
        assert!(!pending.live_known);
        assert!(gate_decision(&pending).is_err());
        drop(lock);
        assert!(matches!(
            Client::connect(state.path()),
            Err(ConnectError::NotRunning)
        ));
        assert_eq!(status(state.path()).state, "none");
    }

    #[test]
    fn a_host_record_without_the_field_does_not_survive_the_app() {
        let old = r#"{"protocol":1,"version":"x","pid":1,"endpoint":"e","token":"t","exe":"","started_at":""}"#;
        let info: HostInfo = serde_json::from_str(old).unwrap();
        assert!(!info.survives_app_exit);
        let new = HostInfo {
            survives_app_exit: true,
            ..info
        };
        let text = serde_json::to_string(&new).unwrap();
        assert!(
            serde_json::from_str::<HostInfo>(&text)
                .unwrap()
                .survives_app_exit
        );
    }

    #[test]
    fn secrets_compare_exactly() {
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abc", "abd"));
        assert!(!same_secret("abc", "abcd"));
    }

    #[test]
    fn safe_ids_are_file_name_safe() {
        assert!(safe_id("0b9f-AA12"));
        assert!(!safe_id(""));
        assert!(!safe_id("../x"));
        assert!(!safe_id("a b"));
    }
}
