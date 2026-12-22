#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use anyhow::anyhow;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use anyhow::Result;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use anyhow::{bail, Context, Result};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use serde::{de::DeserializeOwned, Deserialize, Serialize};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use sha2::{Digest, Sha256};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::{collections::HashMap, path::PathBuf};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use zeroize::Zeroizing;

#[cfg(any(target_os = "linux", target_os = "macos"))]
const PROTOCOL_VERSION: u16 = 2;
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;
#[cfg(any(target_os = "linux", target_os = "macos"))]
const IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);
#[cfg(any(target_os = "linux", target_os = "macos"))]
const CLIENT_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(50);

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Serialize, Deserialize)]
struct HandshakeRequest {
    protocol_version: u16,
    binary_sha256: [u8; 32],
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Serialize, Deserialize)]
struct HandshakeResponse {
    protocol_version: u16,
    binary_sha256: [u8; 32],
    process_id: u32,
    compatible: bool,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Serialize, Deserialize)]
enum ClientRequest {
    Status,
    Stop,
    Execute(ExecutionRequest),
    Cancel,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Serialize, Deserialize)]
struct ExecutionRequest {
    args: Vec<String>,
    cwd: PathBuf,
    settings_path: PathBuf,
    env_overrides: HashMap<String, Zeroizing<String>>,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Serialize, Deserialize)]
enum ServerResponse {
    Status(DaemonStatus),
    Stopped,
    Accepted,
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Exit(i32),
}

#[cfg_attr(
    any(target_os = "linux", target_os = "macos"),
    derive(Debug, Serialize, Deserialize)
)]
pub struct DaemonStatus {
    pub process_id: u32,
    pub uptime_seconds: u64,
    pub idle_timeout_seconds: u64,
    pub active_connections: usize,
    pub memory_bytes: Option<u64>,
    pub binary_sha256: String,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use super::*;
    use bincode::Options;
    use nix::sys::socket::{getsockopt, sockopt};
    use nix::unistd::Uid;
    use std::fs::{File, OpenOptions};
    use std::io::Read;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::time::Instant;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::net::{UnixListener, UnixStream};

    fn runtime_directory() -> Result<PathBuf> {
        let uid = Uid::effective().as_raw();
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
            let runtime = PathBuf::from(runtime);
            if private_owned_directory(&runtime, uid).unwrap_or(false) {
                return Ok(runtime.join("radar"));
            }
        }
        Ok(PathBuf::from(format!("/tmp/radar-{uid}")))
    }

    fn private_owned_directory(path: &std::path::Path, uid: u32) -> Result<bool> {
        let metadata = std::fs::symlink_metadata(path)?;
        Ok(metadata.file_type().is_dir()
            && metadata.uid() == uid
            && metadata.permissions().mode() & 0o077 == 0)
    }

    fn ensure_private_directory(path: &std::path::Path) -> Result<()> {
        let uid = Uid::effective().as_raw();
        match std::fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("Daemon dizini oluşturulamadı: {}", path.display()))
            }
        }
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.file_type().is_dir() || metadata.uid() != uid {
            bail!(
                "Daemon dizini kullanıcıya ait gerçek bir dizin olmalı: {}",
                path.display()
            );
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
        if !private_owned_directory(path, uid)? {
            bail!(
                "Daemon dizinine 0700 izinleri uygulanamadı: {}",
                path.display()
            );
        }
        Ok(())
    }

    fn socket_path() -> Result<PathBuf> {
        Ok(runtime_directory()?.join("daemon.sock"))
    }

    fn lock_path(socket: &std::path::Path) -> PathBuf {
        let mut name = socket.as_os_str().to_os_string();
        name.push(".lock");
        PathBuf::from(name)
    }

    fn open_lock(path: &std::path::Path) -> Result<File> {
        let mut options = OpenOptions::new();
        options.create(true).read(true).write(true).mode(0o600);
        let file = options
            .open(path)
            .with_context(|| format!("Daemon lock açılamadı: {}", path.display()))?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }

    fn daemon_lock_available(socket: &std::path::Path) -> Result<bool> {
        let directory = socket
            .parent()
            .context("Daemon çalışma dizini bulunamadı")?;
        ensure_private_directory(directory)?;
        let lock_file = open_lock(&lock_path(socket))?;
        match fs2::FileExt::try_lock_exclusive(&lock_file) {
            Ok(()) => {
                fs2::FileExt::unlock(&lock_file)?;
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(false),
            Err(error) => Err(error).context("Daemon lock durumu doğrulanamadı"),
        }
    }

    fn remove_stale_socket(path: &std::path::Path) -> Result<()> {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) => {
                if !metadata.file_type().is_socket() || metadata.uid() != Uid::effective().as_raw()
                {
                    bail!(
                        "Güvenli olmayan daemon socket yolu reddedildi: {}",
                        path.display()
                    );
                }
                std::fs::remove_file(path)
                    .with_context(|| format!("Eski daemon socket silinemedi: {}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).context("Daemon socket yolu incelenemedi"),
        }
    }

    fn current_binary_hash() -> Result<[u8; 32]> {
        let executable = std::env::current_exe().context("Radar executable yolu bulunamadı")?;
        let mut file = File::open(&executable)
            .with_context(|| format!("Radar executable açılamadı: {}", executable.display()))?;
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        Ok(hasher.finalize().into())
    }

    async fn write_frame<W, T>(writer: &mut W, value: &T) -> Result<()>
    where
        W: AsyncWrite + Unpin,
        T: Serialize,
    {
        let bytes = Zeroizing::new(
            bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .with_limit(MAX_FRAME_SIZE as u64)
                .serialize(value)
                .context("IPC mesajı serileştirilemedi")?,
        );
        if bytes.is_empty() || bytes.len() > MAX_FRAME_SIZE {
            bail!("IPC frame boyutu sınırı aşıldı");
        }
        writer
            .write_all(&(bytes.len() as u32).to_le_bytes())
            .await?;
        writer.write_all(&bytes).await?;
        writer.flush().await?;
        Ok(())
    }

    async fn read_frame<R, T>(reader: &mut R) -> Result<T>
    where
        R: AsyncRead + Unpin,
        T: DeserializeOwned,
    {
        let mut length = [0_u8; 4];
        reader.read_exact(&mut length).await?;
        let length = u32::from_le_bytes(length) as usize;
        if length == 0 || length > MAX_FRAME_SIZE {
            bail!("IPC frame uzunluğu geçersiz: {length}");
        }
        let mut bytes = Zeroizing::new(vec![0_u8; length]);
        reader.read_exact(&mut bytes).await?;
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_FRAME_SIZE as u64)
            .deserialize(&bytes)
            .context("IPC frame çözümlenemedi")
    }

    fn verify_peer(stream: &UnixStream) -> Result<()> {
        #[cfg(target_os = "linux")]
        let peer_uid = getsockopt(stream, sockopt::PeerCredentials)
            .context("IPC peer kimliği doğrulanamadı")?
            .uid();
        #[cfg(target_os = "macos")]
        let peer_uid = getsockopt(stream, sockopt::LocalPeerCred)
            .context("IPC peer kimliği doğrulanamadı")?
            .uid();
        if peer_uid != Uid::effective().as_raw() {
            bail!("Farklı kullanıcıya ait daemon istemcisi reddedildi");
        }
        Ok(())
    }

    fn handshake_compatible(
        protocol_version: u16,
        binary_sha256: [u8; 32],
        expected_hash: [u8; 32],
    ) -> bool {
        protocol_version == PROTOCOL_VERSION && binary_sha256 == expected_hash
    }

    struct IpcOutputSink {
        sender: tokio::sync::mpsc::UnboundedSender<ServerResponse>,
    }

    impl crate::output::OutputSink for IpcOutputSink {
        fn write(&self, stream: crate::output::OutputStream, bytes: &[u8]) -> std::io::Result<()> {
            let response = match stream {
                crate::output::OutputStream::Stdout => ServerResponse::Stdout(bytes.to_vec()),
                crate::output::OutputStream::Stderr => ServerResponse::Stderr(bytes.to_vec()),
            };
            self.sender.send(response).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "IPC output client disconnected",
                )
            })
        }
    }

    async fn execute_request(stream: UnixStream, request: ExecutionRequest) -> Result<()> {
        let mut stream = stream;
        write_frame(&mut stream, &ServerResponse::Accepted).await?;
        let (mut reader, mut writer) = stream.into_split();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let guard = crate::output::install_sink(std::sync::Arc::new(IpcOutputSink { sender }))?;
        let mut task = tokio::spawn(async move {
            crate::execute_request(
                request.args,
                request.cwd,
                request.settings_path,
                request.env_overrides,
            )
            .await
        });

        let exit_code = loop {
            tokio::select! {
                response = receiver.recv() => {
                    if let Some(response) = response {
                        write_frame(&mut writer, &response).await?;
                    }
                }
                result = &mut task => {
                    drop(guard);
                    while let Ok(response) = receiver.try_recv() {
                        write_frame(&mut writer, &response).await?;
                    }
                    break result.context("CLI execution task panicked")?;
                }
                request = read_frame::<_, ClientRequest>(&mut reader) => {
                    match request? {
                        ClientRequest::Cancel => {
                            task.abort();
                            let _ = task.await;
                            drop(guard);
                            while let Ok(response) = receiver.try_recv() {
                                write_frame(&mut writer, &response).await?;
                            }
                            break 130;
                        }
                        _ => bail!("Çalışan IPC isteği sırasında geçersiz mesaj alındı"),
                    }
                }
            }
        };
        write_frame(&mut writer, &ServerResponse::Exit(exit_code)).await
    }

    #[cfg(target_os = "linux")]
    fn resident_memory_bytes() -> Option<u64> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let resident_kib = status
            .lines()
            .find(|line| line.starts_with("VmRSS:"))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()?;
        Some(resident_kib * 1024)
    }

    #[cfg(target_os = "macos")]
    fn resident_memory_bytes() -> Option<u64> {
        None
    }

    async fn exchange(request: ClientRequest) -> Result<ServerResponse> {
        let path = socket_path()?;
        let mut stream = tokio::time::timeout(CLIENT_CONNECT_TIMEOUT, UnixStream::connect(&path))
            .await
            .context("Daemon IPC bağlantısı 50 ms içinde kurulamadı")?
            .with_context(|| format!("Daemon çalışmıyor: {}", path.display()))?;
        let hash = current_binary_hash()?;
        write_frame(
            &mut stream,
            &HandshakeRequest {
                protocol_version: PROTOCOL_VERSION,
                binary_sha256: hash,
            },
        )
        .await?;
        let handshake: HandshakeResponse = read_frame(&mut stream).await?;
        if !handshake.compatible {
            bail!("Daemon protokol veya binary sürümü uyuşmuyor; kapatılıyor");
        }
        write_frame(&mut stream, &request).await?;
        read_frame(&mut stream).await
    }

    fn collect_env_overrides(
        settings_path: &std::path::Path,
        args: &[String],
    ) -> HashMap<String, Zeroizing<String>> {
        fn collect_token_names(value: &serde_json::Value, names: &mut Vec<String>) {
            match value {
                serde_json::Value::Object(object) => {
                    if let Some(serde_json::Value::String(token)) = object.get("token") {
                        if let Some(name) = token.strip_prefix("ENV:") {
                            names.push(name.to_owned());
                        }
                    }
                    if let Some(oauth) = object.get("openshift_oauth") {
                        if let Some(name) = oauth
                            .get("password_ref")
                            .and_then(|v| v.as_str())
                            .and_then(|v| v.strip_prefix("ENV:"))
                        {
                            names.push(name.to_owned());
                        }
                    }
                    for child in object.values() {
                        collect_token_names(child, names);
                    }
                }
                serde_json::Value::Array(values) => {
                    for child in values {
                        collect_token_names(child, names);
                    }
                }
                _ => {}
            }
        }

        let selected_profile = args
            .iter()
            .position(|arg| arg == "--profile")
            .and_then(|index| args.get(index + 1))
            .map(String::as_str)
            .or_else(|| args.iter().find_map(|arg| arg.strip_prefix("--profile=")));
        let mut names = Vec::new();
        if let Ok(contents) = std::fs::read_to_string(settings_path) {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&contents) {
                let profile_name = selected_profile
                    .or_else(|| value.get("active_profile").and_then(|v| v.as_str()));
                if let Some(profile) =
                    profile_name.and_then(|name| value.get("profiles")?.get(name))
                {
                    collect_token_names(profile, &mut names);
                }
            }
        }
        names.sort();
        names.dedup();
        names
            .into_iter()
            .filter_map(|name| {
                std::env::var(&name)
                    .ok()
                    .map(|value| (name, Zeroizing::new(value)))
            })
            .collect()
    }

    fn spawn_daemon_background() -> Result<()> {
        let socket = socket_path()?;
        if !daemon_lock_available(&socket)? {
            return Ok(());
        }
        let executable = std::env::current_exe().context("Radar executable yolu bulunamadı")?;
        let mut command = std::process::Command::new(executable);
        command
            .arg("daemon")
            .arg("--internal")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        command.spawn().context("Radar daemon başlatılamadı")?;
        Ok(())
    }

    pub async fn execute(args: Vec<String>) -> Result<Option<i32>> {
        let path = match socket_path() {
            Ok(path) => path,
            Err(_) => return Ok(None),
        };
        let connect =
            tokio::time::timeout(CLIENT_CONNECT_TIMEOUT, UnixStream::connect(&path)).await;
        let mut stream = match connect {
            Ok(Ok(stream)) => stream,
            _ => {
                let _ = spawn_daemon_background();
                return Ok(None);
            }
        };
        let cwd = std::env::current_dir().context("Current working directory bulunamadı")?;
        let settings_path = match crate::config::Settings::resolve_path(&cwd) {
            Ok(path) => path,
            Err(_) => return Ok(None),
        };
        let hash = match current_binary_hash() {
            Ok(hash) => hash,
            Err(_) => return Ok(None),
        };
        if write_frame(
            &mut stream,
            &HandshakeRequest {
                protocol_version: PROTOCOL_VERSION,
                binary_sha256: hash,
            },
        )
        .await
        .is_err()
        {
            let _ = spawn_daemon_background();
            return Ok(None);
        }
        let handshake: HandshakeResponse =
            match tokio::time::timeout(CLIENT_CONNECT_TIMEOUT, read_frame(&mut stream)).await {
                Ok(Ok(handshake)) => handshake,
                _ => {
                    let _ = spawn_daemon_background();
                    return Ok(None);
                }
            };
        if !handshake.compatible {
            return Ok(None);
        }
        let env_overrides = collect_env_overrides(&settings_path, &args);
        write_frame(
            &mut stream,
            &ClientRequest::Execute(ExecutionRequest {
                args,
                cwd,
                settings_path,
                env_overrides,
            }),
        )
        .await?;

        let (mut reader, mut writer) = stream.into_split();
        let mut cancelled = false;
        let ctrl_c = tokio::signal::ctrl_c();
        tokio::pin!(ctrl_c);
        loop {
            let response = if cancelled {
                read_frame::<_, ServerResponse>(&mut reader).await?
            } else {
                tokio::select! {
                    response = read_frame::<_, ServerResponse>(&mut reader) => response?,
                    signal = &mut ctrl_c => {
                        signal.context("Ctrl+C signal handler could not be installed")?;
                        write_frame(&mut writer, &ClientRequest::Cancel).await?;
                        cancelled = true;
                        continue;
                    }
                }
            };
            match response {
                ServerResponse::Accepted => {}
                ServerResponse::Stdout(bytes) => {
                    let mut stdout = std::io::stdout().lock();
                    stdout.write_all(&bytes)?;
                    stdout.flush()?;
                }
                ServerResponse::Stderr(bytes) => {
                    let mut stderr = std::io::stderr().lock();
                    stderr.write_all(&bytes)?;
                    stderr.flush()?;
                }
                ServerResponse::Exit(code) => return Ok(Some(code)),
                _ => bail!("Daemon beklenmeyen komut yanıtı verdi"),
            }
        }
    }

    use std::io::Write;
    use std::os::unix::process::CommandExt;

    pub async fn status() -> Result<Option<DaemonStatus>> {
        match exchange(ClientRequest::Status).await {
            Ok(ServerResponse::Status(status)) => Ok(Some(status)),
            Ok(_) => bail!("Daemon beklenmeyen yanıt verdi"),
            Err(error) if is_unavailable(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub async fn stop() -> Result<bool> {
        match exchange(ClientRequest::Stop).await {
            Ok(ServerResponse::Stopped) => Ok(true),
            Ok(_) => bail!("Daemon beklenmeyen yanıt verdi"),
            Err(error) if is_unavailable(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn is_unavailable(error: &anyhow::Error) -> bool {
        let message = format!("{error:#}");
        message.contains("Daemon çalışmıyor") || message.contains("50 ms içinde kurulamadı")
    }

    pub async fn start() -> Result<DaemonStatus> {
        match status().await {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(error) if format!("{error:#}").contains("sürümü uyuşmuyor") => {
                let deadline = Instant::now() + std::time::Duration::from_secs(5);
                loop {
                    match status().await {
                        Ok(Some(status)) => return Ok(status),
                        Ok(None) => break,
                        Err(error) if format!("{error:#}").contains("sürümü uyuşmuyor") => {}
                        Err(error) => return Err(error),
                    }
                    if Instant::now() >= deadline {
                        bail!("Eski daemon 5 saniye içinde kapanmadı");
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            }
            Err(error) => return Err(error),
        }
        let socket = socket_path()?;
        let lock_deadline = Instant::now() + std::time::Duration::from_secs(5);
        while !daemon_lock_available(&socket)? {
            if Instant::now() >= lock_deadline {
                bail!("Eski daemon lock'ı 5 saniye içinde serbest bırakmadı");
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let executable = std::env::current_exe().context("Radar executable yolu bulunamadı")?;
        let mut command = std::process::Command::new(executable);
        command
            .arg("daemon")
            .arg("--internal")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        command.spawn().context("Radar daemon başlatılamadı")?;

        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(status) = status().await? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                bail!("Radar daemon 5 saniye içinde başlamadı");
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    async fn handle_connection(
        mut stream: UnixStream,
        expected_hash: [u8; 32],
        started: Instant,
    ) -> Result<bool> {
        verify_peer(&stream)?;

        let handshake: HandshakeRequest =
            tokio::time::timeout(std::time::Duration::from_secs(5), read_frame(&mut stream))
                .await
                .context("IPC handshake zaman aşımına uğradı")??;
        let compatible = handshake_compatible(
            handshake.protocol_version,
            handshake.binary_sha256,
            expected_hash,
        );
        write_frame(
            &mut stream,
            &HandshakeResponse {
                protocol_version: PROTOCOL_VERSION,
                binary_sha256: expected_hash,
                process_id: std::process::id(),
                compatible,
            },
        )
        .await?;
        if !compatible {
            return Ok(true);
        }
        let request: ClientRequest =
            tokio::time::timeout(std::time::Duration::from_secs(5), read_frame(&mut stream))
                .await
                .context("IPC request zaman aşımına uğradı")??;
        match request {
            ClientRequest::Status => {
                write_frame(
                    &mut stream,
                    &ServerResponse::Status(DaemonStatus {
                        process_id: std::process::id(),
                        uptime_seconds: started.elapsed().as_secs(),
                        idle_timeout_seconds: IDLE_TIMEOUT.as_secs(),
                        active_connections: 0,
                        memory_bytes: resident_memory_bytes(),
                        binary_sha256: expected_hash
                            .iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect(),
                    }),
                )
                .await?;
                Ok(false)
            }
            ClientRequest::Stop => {
                write_frame(&mut stream, &ServerResponse::Stopped).await?;
                Ok(true)
            }
            ClientRequest::Execute(request) => {
                execute_request(stream, request).await?;
                Ok(false)
            }
            ClientRequest::Cancel => bail!("Etkin bir komut olmadan iptal isteği alındı"),
        }
    }

    pub async fn run_daemon() -> Result<()> {
        let socket = socket_path()?;
        let directory = socket
            .parent()
            .context("Daemon çalışma dizini bulunamadı")?;
        ensure_private_directory(directory)?;

        let lock_file = open_lock(&lock_path(&socket))?;
        fs2::FileExt::try_lock_exclusive(&lock_file)
            .context("Bu kullanıcı için Radar daemon zaten çalışıyor")?;
        remove_stale_socket(&socket)?;

        let listener = UnixListener::bind(&socket)
            .with_context(|| format!("Daemon socket açılamadı: {}", socket.display()))?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        let hash = current_binary_hash()?;
        let started = Instant::now();

        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("RADAR_") {
                std::env::remove_var(name);
            }
        }

        eprintln!("Radar daemon {} started", std::process::id());
        loop {
            match tokio::time::timeout(IDLE_TIMEOUT, listener.accept()).await {
                Err(_) => break,
                Ok(Err(error)) => {
                    return Err(error).context("Daemon IPC bağlantısı kabul edilemedi")
                }
                Ok(Ok((stream, _))) => match handle_connection(stream, hash, started).await {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(error) => eprintln!("Radar daemon IPC request rejected: {error:#}"),
                },
            }
        }
        drop(listener);
        std::fs::remove_file(&socket)
            .with_context(|| format!("Daemon socket temizlenemedi: {}", socket.display()))?;
        drop(lock_file);
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[tokio::test]
        async fn rejects_frames_over_the_limit_before_reading_payload() {
            let (mut writer, mut reader) = tokio::io::duplex(8);
            writer
                .write_all(&((MAX_FRAME_SIZE as u32) + 1).to_le_bytes())
                .await
                .unwrap();
            assert!(read_frame::<_, HandshakeRequest>(&mut reader)
                .await
                .is_err());
        }

        #[tokio::test]
        async fn rejects_malformed_bincode_frames() {
            let (mut writer, mut reader) = tokio::io::duplex(8);
            writer.write_all(&1_u32.to_le_bytes()).await.unwrap();
            writer.write_all(&[0xff]).await.unwrap();
            assert!(read_frame::<_, HandshakeRequest>(&mut reader)
                .await
                .is_err());
        }

        #[tokio::test]
        async fn execution_envelope_round_trips_context_and_zeroizing_environment_values() {
            let request = ClientRequest::Execute(ExecutionRequest {
                args: vec![String::from("jira"), String::from("search")],
                cwd: PathBuf::from("/tmp/radar-project"),
                settings_path: PathBuf::from("/tmp/radar-project/settings.json"),
                env_overrides: HashMap::from([(
                    String::from("RADAR_TEST_TOKEN"),
                    Zeroizing::new(String::from("test-secret")),
                )]),
            });
            let (mut writer, mut reader) = tokio::io::duplex(1024);
            let write_task = tokio::spawn(async move { write_frame(&mut writer, &request).await });
            let decoded: ClientRequest = read_frame(&mut reader).await.unwrap();
            write_task.await.unwrap().unwrap();

            let ClientRequest::Execute(request) = decoded else {
                panic!("execution envelope expected");
            };
            assert_eq!(request.args, ["jira", "search"]);
            assert_eq!(request.cwd, PathBuf::from("/tmp/radar-project"));
            assert_eq!(
                request.settings_path,
                PathBuf::from("/tmp/radar-project/settings.json")
            );
            assert_eq!(
                request.env_overrides["RADAR_TEST_TOKEN"].as_str(),
                "test-secret"
            );
        }

        #[test]
        fn handshake_requires_matching_protocol_and_binary() {
            let hash = [7_u8; 32];
            assert!(handshake_compatible(PROTOCOL_VERSION, hash, hash));
            assert!(!handshake_compatible(PROTOCOL_VERSION + 1, hash, hash));
            assert!(!handshake_compatible(PROTOCOL_VERSION, [8_u8; 32], hash));
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use unix::{execute, run_daemon, start, status, stop};

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub async fn execute(_args: Vec<String>) -> Result<Option<i32>> {
    Ok(None)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub async fn start() -> Result<DaemonStatus> {
    Err(anyhow!(
        "Bu işletim sisteminde güvenli daemon IPC henüz desteklenmiyor; CLI standalone çalışmaya devam eder"
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub async fn status() -> Result<Option<DaemonStatus>> {
    Ok(None)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub async fn stop() -> Result<bool> {
    Ok(false)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub async fn run_daemon() -> Result<()> {
    Err(anyhow!(
        "Bu işletim sisteminde güvenli daemon IPC henüz desteklenmiyor"
    ))
}
