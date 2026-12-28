//! Local IPC for the terminal host. The kernel, not a secret, decides who may
//! connect:
//!
//! * Windows: a named pipe with a protected DACL that grants access to the
//!   current user's SID only, remote clients rejected, first instance flag
//!   (nobody can squat the name before the host), and clients verify the pipe
//!   server's process id and open it with identification-level impersonation.
//! * Unix: a Unix domain socket (mode 0600) inside a 0700 directory.
//!
//! There is deliberately no TCP listener: a loopback port is reachable by every
//! user session on a shared machine.

use std::{
    io::{self, Read, Write},
    path::Path,
    time::Duration,
};

/// One connected peer (either side).
pub struct Stream(Inner);

enum Inner {
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
    #[cfg(windows)]
    /// The file and the read timeout in milliseconds (0 = wait for ever), shared
    /// by clones.
    Pipe(std::fs::File, std::sync::Arc<std::sync::atomic::AtomicU64>),
}

impl Stream {
    pub fn try_clone(&self) -> io::Result<Self> {
        match &self.0 {
            #[cfg(unix)]
            Inner::Unix(s) => s.try_clone().map(|s| Self(Inner::Unix(s))),
            #[cfg(windows)]
            Inner::Pipe(f, t) => f
                .try_clone()
                .map(|f| Self(Inner::Pipe(f, std::sync::Arc::clone(t)))),
        }
    }

    /// Unix: socket timeout. Windows: reads poll `PeekNamedPipe` until data, a
    /// closed peer or the deadline, so a hung host never blocks the caller for
    /// ever (the call then fails like a lost connection).
    pub fn set_read_timeout(&self, timeout: Option<Duration>) {
        match &self.0 {
            #[cfg(unix)]
            Inner::Unix(s) => {
                let _ = s.set_read_timeout(timeout);
            }
            #[cfg(windows)]
            Inner::Pipe(_, t) => t.store(
                timeout.map_or(0, |d| (d.as_millis() as u64).max(1)),
                std::sync::atomic::Ordering::Relaxed,
            ),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.0 {
            #[cfg(unix)]
            Inner::Unix(s) => s.read(buf),
            #[cfg(windows)]
            Inner::Pipe(f, t) => {
                let limit = t.load(std::sync::atomic::Ordering::Relaxed);
                if limit > 0 && !imp::wait_readable(f, Duration::from_millis(limit))? {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "terminal host did not answer in time",
                    ));
                }
                f.read(buf)
            }
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.0 {
            #[cfg(unix)]
            Inner::Unix(s) => s.write(buf),
            #[cfg(windows)]
            Inner::Pipe(f, _) => f.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match &mut self.0 {
            #[cfg(unix)]
            Inner::Unix(s) => s.flush(),
            #[cfg(windows)]
            Inner::Pipe(f, _) => f.flush(),
        }
    }
}

/// Why a connection could not be opened.
#[derive(Debug)]
pub enum OpenError {
    /// Nothing listens there.
    Absent,
    /// Something answered that is not the expected host process.
    Foreign(String),
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    };
    use std::path::PathBuf;

    pub struct Listener {
        inner: UnixListener,
    }

    /// `dir` is the private host directory; returns the listener and its endpoint string.
    pub fn bind(dir: &Path, _state_dir: &Path) -> io::Result<(Listener, String)> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let path: PathBuf = dir.join("host.sock");
        // The host lock is held: a leftover socket belongs to a dead host.
        let _ = std::fs::remove_file(&path);
        let inner = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok((Listener { inner }, path.display().to_string()))
    }

    impl Listener {
        /// Blocks until a peer connects.
        pub fn accept(&self) -> io::Result<Stream> {
            self.inner.accept().map(|(s, _)| Stream(Inner::Unix(s)))
        }
    }

    /// Process id of the peer of a connected socket, where the OS reports it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn peer_pid(stream: &UnixStream) -> Option<u32> {
        use std::os::fd::AsRawFd;
        // SAFETY: getsockopt on a live socket fd with a correctly sized out buffer.
        unsafe {
            #[cfg(target_os = "linux")]
            {
                let mut cred: libc::ucred = std::mem::zeroed();
                let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
                let rc = libc::getsockopt(
                    stream.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&raw mut cred).cast(),
                    &mut len,
                );
                (rc == 0).then_some(cred.pid as u32)
            }
            #[cfg(target_os = "macos")]
            {
                // SOL_LOCAL = 0, LOCAL_PEERPID = 2
                let mut pid: libc::pid_t = 0;
                let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
                let rc =
                    libc::getsockopt(stream.as_raw_fd(), 0, 2, (&raw mut pid).cast(), &mut len);
                (rc == 0).then_some(pid as u32)
            }
        }
    }

    pub fn connect(endpoint: &str, expected_pid: u32) -> Result<Stream, OpenError> {
        let stream = UnixStream::connect(endpoint).map_err(|_| OpenError::Absent)?;
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(pid) = peer_pid(&stream)
            && pid != expected_pid
        {
            return Err(OpenError::Foreign(format!(
                "socket is served by process {pid}, expected {expected_pid}"
            )));
        }
        Ok(Stream(Inner::Unix(stream)))
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    };
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE,
            INVALID_HANDLE_VALUE, LocalFree,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
            TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
        },
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId,
                PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
                PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, PeekNamedPipe,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };

    /// True when a read will not block: data is waiting, or the peer is gone (the
    /// read then reports end of stream). False once `limit` has passed.
    pub fn wait_readable(file: &std::fs::File, limit: Duration) -> io::Result<bool> {
        let deadline = std::time::Instant::now() + limit;
        loop {
            let mut available = 0u32;
            // SAFETY: the handle belongs to `file`; only the byte count is requested.
            let ok = unsafe {
                PeekNamedPipe(
                    file.as_raw_handle().cast(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut available,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                // Broken pipe and friends: let the read report it.
                return Ok(true);
            }
            if available > 0 {
                return Ok(true);
            }
            if std::time::Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// `S-1-5-21-...` of the account this process runs as.
    pub fn current_user_sid() -> io::Result<String> {
        // SAFETY: standard two-call token query; every handle/buffer is released
        // before returning, and the SID pointer is only read while `buffer` lives.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut needed = 0u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
            let mut buffer = vec![0u8; needed.max(1) as usize];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            );
            CloseHandle(token);
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            let user = &*(buffer.as_ptr().cast::<TOKEN_USER>());
            let mut text: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    /// Pipe name unique per state directory (several TED data dirs can coexist).
    fn pipe_name(state_dir: &Path) -> String {
        use sha2::{Digest, Sha256};
        let key = state_dir.display().to_string().to_lowercase();
        let hash: String = Sha256::digest(key.as_bytes())
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        format!(r"\\.\pipe\ted-terminal-host-{hash}")
    }

    pub struct Listener {
        name: Vec<u16>,
        descriptor: PSECURITY_DESCRIPTOR,
        /// The next, already created instance (so a client never finds no pipe).
        next: std::sync::Mutex<usize>,
    }

    // SAFETY: the descriptor is immutable after creation and only read by Win32.
    unsafe impl Send for Listener {}
    unsafe impl Sync for Listener {}

    impl Listener {
        fn create(&self, first: bool) -> io::Result<HANDLE> {
            let attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: self.descriptor,
                bInheritHandle: 0,
            };
            let mut open_mode = PIPE_ACCESS_DUPLEX;
            if first {
                // Fails if anything else already owns the name.
                open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
            }
            // SAFETY: `name` is NUL-terminated and `attributes` outlives the call.
            let handle = unsafe {
                CreateNamedPipeW(
                    self.name.as_ptr(),
                    open_mode,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    64 * 1024,
                    64 * 1024,
                    0,
                    &attributes,
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                Err(io::Error::last_os_error())
            } else {
                Ok(handle)
            }
        }

        /// Blocks until a peer connects.
        pub fn accept(&self) -> io::Result<Stream> {
            let handle = {
                let next = self
                    .next
                    .lock()
                    .map_err(|_| io::Error::other("pipe lock"))?;
                *next as HANDLE
            };
            // SAFETY: `handle` is a pipe instance created above and not yet shared.
            let connected = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if !connected {
                let error = io::Error::last_os_error();
                // SAFETY: closing the instance that failed to connect.
                unsafe { CloseHandle(handle) };
                *self
                    .next
                    .lock()
                    .map_err(|_| io::Error::other("pipe lock"))? = self.create(false)? as usize;
                return Err(error);
            }
            // Prepare the next instance before handing this connection out.
            *self
                .next
                .lock()
                .map_err(|_| io::Error::other("pipe lock"))? = self.create(false)? as usize;
            // SAFETY: the handle is owned by exactly this File from now on.
            Ok(Stream(Inner::Pipe(
                unsafe { std::fs::File::from_raw_handle(handle.cast()) },
                Default::default(),
            )))
        }
    }

    pub fn bind(dir: &Path, state_dir: &Path) -> io::Result<(Listener, String)> {
        std::fs::create_dir_all(dir)?;
        let name = pipe_name(state_dir);
        // Protected DACL (no inheritance): full access for this user's SID only.
        let sddl = wide(&format!("D:P(A;;GA;;;{})", current_user_sid()?));
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `sddl` is NUL-terminated; the descriptor is intentionally kept
        // (and never freed) for the life of the process.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let listener = Listener {
            name: wide(&name),
            descriptor,
            next: std::sync::Mutex::new(0),
        };
        let first = listener.create(true)?;
        *listener
            .next
            .lock()
            .map_err(|_| io::Error::other("pipe lock"))? = first as usize;
        Ok((listener, name))
    }

    pub fn connect(endpoint: &str, expected_pid: u32) -> Result<Stream, OpenError> {
        let mut attempts = 0;
        let file = loop {
            let mut options = std::fs::OpenOptions::new();
            // Identification level: a hostile pipe server cannot impersonate us.
            options
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION);
            match options.open(endpoint) {
                Ok(file) => break file,
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && attempts < 40 => {
                    attempts += 1;
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => return Err(OpenError::Absent),
            }
        };
        let mut server_pid = 0u32;
        // SAFETY: the handle belongs to `file` for the duration of the call.
        let ok =
            unsafe { GetNamedPipeServerProcessId(file.as_raw_handle().cast(), &mut server_pid) };
        if ok == 0 || server_pid != expected_pid {
            return Err(OpenError::Foreign(format!(
                "pipe is served by process {server_pid}, expected {expected_pid}"
            )));
        }
        Ok(Stream(Inner::Pipe(file, Default::default())))
    }
}

#[cfg(windows)]
pub use imp::current_user_sid;
pub use imp::{bind, connect};
