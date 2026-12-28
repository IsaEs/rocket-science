//! Per-user terminal host: a small background process that owns the PTYs of
//! TED's terminal tabs so they survive closing, updating and reopening the
//! desktop window.
//!
//! * It is the same `ted` binary (`ted terminal-host run`), started from a
//!   private copy under `<state>/terminal-host/`, so replacing the installed
//!   `ted.exe` during an update is never blocked by a running host.
//! * IPC is newline-delimited JSON over a loopback TCP socket. The port and a
//!   random token live in `host.json` (owner-only on Unix, per-user profile on
//!   Windows). Every connection must start with a `hello` carrying the token
//!   and the protocol number; a different protocol is refused explicitly.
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
use anyhow::{Context, Result};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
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
    pub port: u16,
    pub token: String,
    pub exe: String,
    pub started_at: String,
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
        from: u64,
        max: usize,
    },
    Write {
        id: String,
        data: String,
    },
    Resize {
        id: String,
        cols: u16,
        rows: u16,
    },
    /// Explicit close: ends the child and forgets the session.
    Close {
        id: String,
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

fn send_line<T: Serialize>(stream: &mut TcpStream, value: &T) -> std::io::Result<()> {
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
    pid: u32,
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    input: SyncSender<Vec<u8>>,
    ring: Arc<Mutex<Ring>>,
    cwd: String,
    cols: u16,
    rows: u16,
    started_at: String,
    exit_code: Option<u32>,
    live: Option<agent_live::Registration>,
}

impl Session {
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
        if !safe_id(&spec.id) {
            return Reply::fail("invalid", "invalid session id");
        }
        let Ok(mut sessions) = self.sessions.lock() else {
            return Reply::fail("failed", "session lock poisoned");
        };
        if let Some(existing) = sessions.get_mut(&spec.id) {
            let info = existing.info(&spec.id, &self.state_dir);
            if info.alive {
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
            pid,
            child,
            master: pair.master,
            input,
            ring,
            cwd: spec.cwd.clone(),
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
                    ..Reply::default()
                }
            }
            Request::Read { id, from, max } => {
                let Ok(mut sessions) = self.sessions.lock() else {
                    return Reply::fail("failed", "session lock poisoned");
                };
                let Some(s) = sessions.get_mut(&id) else {
                    return Reply::fail("not_found", "terminal not found");
                };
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
            Request::Write { id, data } => {
                let Some(bytes) = b64_decode(&data).filter(|b| b.len() <= MAX_WRITE) else {
                    return Reply::fail("invalid", "input is not valid or too long");
                };
                let Ok(sessions) = self.sessions.lock() else {
                    return Reply::fail("failed", "session lock poisoned");
                };
                match sessions.get(&id) {
                    None => Reply::fail("not_found", "terminal not found"),
                    Some(s) => match s.input.try_send(bytes) {
                        Ok(()) => Reply::ok(),
                        Err(_) => Reply::fail("busy", "input queue full or closed"),
                    },
                }
            }
            Request::Resize { id, cols, rows } => {
                let Ok(mut sessions) = self.sessions.lock() else {
                    return Reply::fail("failed", "session lock poisoned");
                };
                match sessions.get_mut(&id) {
                    None => Reply::fail("not_found", "terminal not found"),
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
            Request::Close { id } => {
                let session = self.sessions.lock().ok().and_then(|mut s| s.remove(&id));
                match session {
                    None => Reply::fail("not_found", "terminal not found"),
                    Some(mut s) => {
                        let exited = s.end(&self.state_dir);
                        Reply {
                            ok: exited,
                            code: (!exited).then(|| "failed".into()),
                            error: (!exited).then(|| "child could not be ended".into()),
                            ..Reply::default()
                        }
                    }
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

    fn serve_connection(self: &Arc<Self>, mut stream: TcpStream) {
        let _ = stream.set_nodelay(true);
        // Unauthenticated peers get a few seconds, then are dropped.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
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
        let _ = stream.set_read_timeout(None);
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
    let dir = state_dir.join(DIR);
    std::fs::create_dir_all(&dir)?;
    let Some(_lock) = FileLock::try_acquire(&dir.join(LOCK_FILE))? else {
        return Ok(false);
    };
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
    listener.set_nonblocking(true)?;
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("no random source: {e}"))?;
    let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let info = HostInfo {
        protocol: PROTOCOL,
        version: crate::selfupdate::version().into(),
        pid: std::process::id(),
        port: listener.local_addr()?.port(),
        token: token.clone(),
        exe: std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        started_at: chrono::Utc::now().to_rfc3339(),
    };
    write_private(&info_path(state_dir), &serde_json::to_vec_pretty(&info)?)?;
    let host = Arc::new(Host {
        state_dir: state_dir.to_path_buf(),
        token,
        sessions: Mutex::new(BTreeMap::new()),
        last_activity: Mutex::new(Instant::now()),
        clients: Mutex::new(0),
        stop: AtomicBool::new(false),
    });
    loop {
        if host.stop.load(Ordering::SeqCst) {
            break;
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                if peer.ip().is_loopback() {
                    let _ = stream.set_nonblocking(false);
                    let host = Arc::clone(&host);
                    thread::spawn(move || host.serve_connection(stream));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
        let idle = host
            .last_activity
            .lock()
            .map(|t| t.elapsed())
            .unwrap_or_default();
        let clients = host.clients.lock().map(|n| *n).unwrap_or(0);
        if clients == 0 && idle >= idle_exit && host.live_children() == 0 {
            break;
        }
    }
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
/// lifetime on Windows, then serves.
pub fn run_process(state_dir: &Path) -> Result<()> {
    confine_children();
    serve(state_dir, IDLE_EXIT).map(|_| ())
}

/// Windows: a kill-on-close job object so no child outlives the host, even if
/// the host crashes. The GUI is not in this job, so it ending never touches it.
#[cfg(windows)]
fn confine_children() {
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
            return;
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) != 0
        {
            let _ = AssignProcessToJobObject(job, GetCurrentProcess());
        }
    }
}

#[cfg(not(windows))]
fn confine_children() {}

// ----------------------------------------------------------------- client

#[derive(Debug)]
pub enum ConnectError {
    /// No host is running (or it does not answer).
    NotRunning,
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

pub fn read_info(state_dir: &Path) -> Option<HostInfo> {
    serde_json::from_slice(&std::fs::read(info_path(state_dir)).ok()?).ok()
}

struct Conn {
    stream: TcpStream,
    reader: BufReader<TcpStream>,
}

pub struct Client {
    state_dir: PathBuf,
    info: HostInfo,
    conn: Mutex<Option<Conn>>,
}

fn open(info: &HostInfo) -> Result<Conn, ConnectError> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, info.port));
    let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(800))
        .map_err(|_| ConnectError::NotRunning)?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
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
    let reply = exchange(&mut conn, &hello).map_err(|_| ConnectError::NotRunning)?;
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
        let info = read_info(state_dir).ok_or(ConnectError::NotRunning)?;
        // A host of another protocol is reported without even connecting.
        if info.protocol != PROTOCOL {
            return Err(ConnectError::Incompatible {
                host_protocol: info.protocol,
                host_version: info.version,
            });
        }
        let conn = open(&info)?;
        Ok(Self {
            state_dir: state_dir.to_path_buf(),
            info,
            conn: Mutex::new(Some(conn)),
        })
    }

    /// Connects, starting the host first when none runs. `exe` is the TED
    /// binary to copy and launch.
    pub fn connect_or_start(state_dir: &Path, exe: &Path) -> Result<Self, ConnectError> {
        match Self::connect(state_dir) {
            Err(ConnectError::NotRunning) => {}
            other => return other,
        }
        start_host(state_dir, exe).map_err(|e| ConnectError::Other(format!("{e:#}")))?;
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match Self::connect(state_dir) {
                Err(ConnectError::NotRunning) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(100));
                }
                other => return other,
            }
        }
    }

    pub fn info(&self) -> &HostInfo {
        &self.info
    }

    fn call(&self, request: &Request, retry: bool) -> Result<Reply, String> {
        let mut guard = self.conn.lock().map_err(|_| "terminal host lock")?;
        for attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(open(&self.info).map_err(|e| e.to_string())?);
            }
            let conn = guard.as_mut().expect("connection was just opened");
            match exchange(conn, request) {
                Ok(reply) => return Ok(reply),
                Err(e) => {
                    *guard = None;
                    // Only requests without side effects are repeated.
                    if attempt == 1 || !retry {
                        return Err(format!("terminal host unreachable: {e}"));
                    }
                }
            }
        }
        Err("terminal host unreachable".into())
    }

    fn ok(&self, request: &Request, retry: bool) -> Result<Reply, String> {
        let reply = self.call(request, retry)?;
        if reply.ok {
            Ok(reply)
        } else {
            Err(reply.error.unwrap_or_else(|| "terminal host error".into()))
        }
    }

    /// Returns the session and whether a live one already existed.
    pub fn spawn(&self, spec: SpawnSpec) -> Result<(SessionInfo, bool), String> {
        let reply = self.ok(&Request::Spawn(spec), false)?;
        let existed = reply.existed.unwrap_or(false);
        reply
            .session
            .map(|s| (s, existed))
            .ok_or_else(|| "terminal host sent no session".into())
    }

    pub fn list(&self) -> Result<Vec<SessionInfo>, String> {
        Ok(self.ok(&Request::List, true)?.sessions.unwrap_or_default())
    }

    /// Output from absolute offset `from`.
    pub fn read(&self, id: &str, from: u64) -> Result<ReadOutput, String> {
        let reply = self.ok(
            &Request::Read {
                id: id.into(),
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

    pub fn write(&self, id: &str, data: &[u8]) -> Result<(), String> {
        self.ok(
            &Request::Write {
                id: id.into(),
                data: b64_encode(data),
            },
            false,
        )
        .map(|_| ())
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<(), String> {
        self.ok(
            &Request::Resize {
                id: id.into(),
                cols,
                rows,
            },
            true,
        )
        .map(|_| ())
    }

    /// Explicit close: the child is ended. A session that is already gone is fine.
    pub fn close(&self, id: &str) -> Result<(), String> {
        let reply = self.call(&Request::Close { id: id.into() }, false)?;
        match (reply.ok, reply.code.as_deref()) {
            (true, _) | (_, Some("not_found")) => Ok(()),
            _ => Err(reply
                .error
                .unwrap_or_else(|| "terminal could not be closed".into())),
        }
    }

    pub fn shutdown(&self, force: bool) -> Result<(), String> {
        self.ok(&Request::Shutdown { force }, false).map(|_| ())
    }

    /// True when the host still accepts connections.
    pub fn reachable(&self) -> bool {
        open(&self.info).is_ok()
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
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
pub fn start_host(state_dir: &Path, exe: &Path) -> Result<()> {
    let dir = state_dir.join(DIR);
    std::fs::create_dir_all(&dir)?;
    let meta = std::fs::metadata(exe).with_context(|| format!("cannot read {}", exe.display()))?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let version: String = crate::selfupdate::version()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.')
        .collect();
    let name = format!(
        "ted-host-{version}-{}-{modified}{}",
        meta.len(),
        std::env::consts::EXE_SUFFIX
    );
    let copy = dir.join(&name);
    if !copy.is_file() {
        let staged = dir.join(format!("{name}.part"));
        std::fs::copy(exe, &staged)?;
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
    command
        .spawn()
        .with_context(|| format!("cannot start the terminal host {}", copy.display()))?;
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

/// Protocol number of another TED binary (`ted terminal-host protocol`), e.g. a
/// downloaded update that has not replaced the installed one yet.
pub fn protocol_of(exe: &Path) -> Option<u32> {
    let out = crate::background_process::command(exe)
        .args(["terminal-host", "protocol"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().parse().ok())
        .flatten()
}

/// Whether TED may be replaced while terminals are held by the host. A new GUI
/// can keep driving running terminals only when it speaks the host's protocol;
/// otherwise the update waits until they end.
pub fn update_gate(state_dir: &Path, staged: &Path) -> Result<(), String> {
    gate_decision(&status(state_dir), protocol_of(staged))
}

fn gate_decision(host: &HostStatus, new_protocol: Option<u32>) -> Result<(), String> {
    match host.state {
        "none" => Ok(()),
        "compatible" if host.live_sessions == 0 => Ok(()),
        "compatible" if new_protocol.is_some() && new_protocol == host.host_protocol => Ok(()),
        "compatible" => Err(format!(
            "ertelendi: {} açık terminal var ve yeni sürümün terminal protokolü ({}) host ile ({}) uyumsuz; terminaller bitince tekrar deneyin",
            host.live_sessions,
            new_protocol.map_or("bilinmiyor".to_string(), |p| p.to_string()),
            host.host_protocol.unwrap_or(0)
        )),
        // Its sessions cannot be counted from here: never assume there are none.
        _ => Err(format!(
            "ertelendi: çalışan terminal hostu (sürüm {}) bu TED ile uyumsuz; açık terminal olabilir, kapanınca tekrar deneyin",
            host.host_version.as_deref().unwrap_or("?")
        )),
    }
}

/// What an updater needs to decide about replacing TED.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostStatus {
    /// `none`, `compatible` or `incompatible`.
    pub state: &'static str,
    pub live_sessions: usize,
    pub host_version: Option<String>,
    pub host_protocol: Option<u32>,
}

pub fn status(state_dir: &Path) -> HostStatus {
    match Client::connect(state_dir) {
        Ok(client) => HostStatus {
            state: "compatible",
            live_sessions: client
                .list()
                .map(|l| l.iter().filter(|s| s.alive).count())
                .unwrap_or(0),
            host_version: Some(client.info.version.clone()),
            host_protocol: Some(client.info.protocol),
        },
        Err(ConnectError::Incompatible {
            host_protocol,
            host_version,
        }) => HostStatus {
            state: "incompatible",
            // Unknown from here; callers must treat it as "may be running".
            live_sessions: 0,
            host_version: Some(host_version),
            host_protocol: Some(host_protocol),
        },
        Err(_) => HostStatus {
            state: "none",
            live_sessions: 0,
            host_version: None,
            host_protocol: None,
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
            live_sessions: live,
            host_version: Some("x".into()),
            host_protocol: Some(protocol),
        }
    }

    #[test]
    fn update_gate_defers_only_when_running_terminals_would_be_stranded() {
        assert!(gate_decision(&host("none", 0, 0), None).is_ok());
        assert!(gate_decision(&host("compatible", 0, 1), Some(2)).is_ok());
        assert!(gate_decision(&host("compatible", 2, 1), Some(1)).is_ok());
        assert!(gate_decision(&host("compatible", 2, 1), Some(2)).is_err());
        assert!(gate_decision(&host("compatible", 2, 1), None).is_err());
        assert!(gate_decision(&host("incompatible", 0, 9), Some(1)).is_err());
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
