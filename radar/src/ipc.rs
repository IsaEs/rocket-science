#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
use anyhow::{anyhow, Result};
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use anyhow::{bail, Context, Result};
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use serde::{de::DeserializeOwned, Deserialize, Serialize};
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use sha2::{Digest, Sha256};
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use std::{collections::HashMap, path::PathBuf};
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use zeroize::Zeroizing;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
const PROTOCOL_VERSION: u16 = 2;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
const IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
const CLIENT_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(50);

/// Daemon states the client acts on; every other failure is reported as it is.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum DaemonError {
    NotRunning(String),
    ConnectTimeout,
    Incompatible,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl std::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRunning(endpoint) => write!(f, "Daemon çalışmıyor: {endpoint}"),
            Self::ConnectTimeout => f.write_str("Daemon IPC bağlantısı 50 ms içinde kurulamadı"),
            Self::Incompatible => {
                f.write_str("Daemon protokol veya binary sürümü uyuşmuyor; kapatılıyor")
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl std::error::Error for DaemonError {}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[derive(Debug, Serialize, Deserialize)]
struct HandshakeRequest {
    protocol_version: u16,
    binary_sha256: [u8; 32],
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[derive(Debug, Serialize, Deserialize)]
struct HandshakeResponse {
    protocol_version: u16,
    binary_sha256: [u8; 32],
    process_id: u32,
    compatible: bool,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[derive(Serialize, Deserialize)]
enum ClientRequest {
    Status,
    Stop,
    Execute(ExecutionRequest),
    Cancel,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[derive(Serialize, Deserialize)]
struct ExecutionRequest {
    args: Vec<String>,
    cwd: PathBuf,
    settings_path: PathBuf,
    env_overrides: HashMap<String, Zeroizing<String>>,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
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
    any(target_os = "linux", target_os = "macos", windows),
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

/// Transport-independent protocol: framing, handshake, request execution and
/// the client loop. Platforms only supply the endpoint, peer verification, the
/// single-instance lock and the detached process spawn.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod common {
    use super::*;
    use bincode::Options;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::time::Instant;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

    pub(super) trait Transport {
        type Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static;
        /// Connects within `CLIENT_CONNECT_TIMEOUT` and verifies the server's
        /// identity. An absent daemon must be reported as `DaemonError::NotRunning`
        /// or `DaemonError::ConnectTimeout`.
        async fn connect() -> Result<Self::Stream>;
        fn lock_available() -> Result<bool>;
        fn spawn_daemon() -> Result<()>;
        fn memory_bytes() -> Option<u64>;
    }

    pub(super) fn current_binary_hash() -> Result<[u8; 32]> {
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

    /// A client that stops reading must not hold the single-connection daemon forever.
    const CLIENT_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

    async fn write_frame_bounded<W, T>(writer: &mut W, value: &T) -> Result<()>
    where
        W: AsyncWrite + Unpin,
        T: Serialize,
    {
        tokio::time::timeout(CLIENT_WRITE_TIMEOUT, write_frame(writer, value))
            .await
            .map_err(|_| anyhow::anyhow!("IPC istemcisi yazılan veriyi okumadı"))?
    }

    async fn execute_request<S>(stream: &mut S, request: ExecutionRequest) -> Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        drive(stream, async move {
            crate::execute_request(
                request.args,
                request.cwd,
                request.settings_path,
                request.env_overrides,
            )
            .await
        })
        .await
    }

    /// Runs `work` for one client and relays its output. However this returns (done, cancel,
    /// client gone, write failure, bad message) the work task is stopped and awaited *before*
    /// the output sink is released: a dropped `JoinHandle` does not cancel a task, and a task
    /// that outlives its client would keep writing into the next client's sink.
    async fn drive<S, F>(stream: &mut S, work: F) -> Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
        F: std::future::Future<Output = i32> + Send + 'static,
    {
        write_frame_bounded(stream, &ServerResponse::Accepted).await?;
        let (mut reader, mut writer) = tokio::io::split(stream);
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let guard = crate::output::install_sink(std::sync::Arc::new(IpcOutputSink { sender }))?;
        let mut task = tokio::spawn(work);

        let outcome: Result<i32> = async {
            loop {
                tokio::select! {
                    response = receiver.recv() => {
                        if let Some(response) = response {
                            write_frame_bounded(&mut writer, &response).await?;
                        }
                    }
                    result = &mut task => {
                        return result.context("CLI execution task panicked");
                    }
                    request = read_frame::<_, ClientRequest>(&mut reader) => {
                        match request? {
                            ClientRequest::Cancel => return Ok(130),
                            _ => bail!("Çalışan IPC isteği sırasında geçersiz mesaj alındı"),
                        }
                    }
                }
            }
        }
        .await;
        if !task.is_finished() {
            task.abort();
            let _ = task.await;
        }
        drop(guard);
        let exit_code = outcome?;
        while let Ok(response) = receiver.try_recv() {
            write_frame_bounded(&mut writer, &response).await?;
        }
        write_frame_bounded(&mut writer, &ServerResponse::Exit(exit_code)).await
    }

    pub(super) async fn exchange<T: Transport>(request: ClientRequest) -> Result<ServerResponse> {
        let mut stream = T::connect().await?;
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
            return Err(DaemonError::Incompatible.into());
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
        // Not a secret, but the daemon must repeat the value of this call, not its own.
        let mut names = vec![crate::ERROR_NONCE_ENV.to_owned()];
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

    fn spawn_daemon_background<T: Transport>() -> Result<()> {
        if !T::lock_available()? {
            return Ok(());
        }
        T::spawn_daemon()
    }

    pub(super) async fn execute<T: Transport>(args: Vec<String>) -> Result<Option<i32>> {
        let mut stream = match T::connect().await {
            Ok(stream) => stream,
            Err(_) => {
                let _ = spawn_daemon_background::<T>();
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
            let _ = spawn_daemon_background::<T>();
            return Ok(None);
        }
        let handshake: HandshakeResponse =
            match tokio::time::timeout(CLIENT_CONNECT_TIMEOUT, read_frame(&mut stream)).await {
                Ok(Ok(handshake)) => handshake,
                _ => {
                    let _ = spawn_daemon_background::<T>();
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

        let (mut reader, mut writer) = tokio::io::split(stream);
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

    pub(super) async fn status<T: Transport>() -> Result<Option<DaemonStatus>> {
        match exchange::<T>(ClientRequest::Status).await {
            Ok(ServerResponse::Status(status)) => Ok(Some(status)),
            Ok(_) => bail!("Daemon beklenmeyen yanıt verdi"),
            Err(error) if is_unavailable(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(super) async fn stop<T: Transport>() -> Result<bool> {
        match exchange::<T>(ClientRequest::Stop).await {
            Ok(ServerResponse::Stopped) => Ok(true),
            Ok(_) => bail!("Daemon beklenmeyen yanıt verdi"),
            Err(error) if is_unavailable(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn is_unavailable(error: &anyhow::Error) -> bool {
        matches!(
            error.downcast_ref(),
            Some(DaemonError::NotRunning(_) | DaemonError::ConnectTimeout)
        )
    }

    fn is_incompatible(error: &anyhow::Error) -> bool {
        error.downcast_ref() == Some(&DaemonError::Incompatible)
    }

    pub(super) async fn start<T: Transport>() -> Result<DaemonStatus> {
        match status::<T>().await {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(error) if is_incompatible(&error) => {
                let deadline = Instant::now() + std::time::Duration::from_secs(5);
                loop {
                    match status::<T>().await {
                        Ok(Some(status)) => return Ok(status),
                        Ok(None) => break,
                        Err(error) if is_incompatible(&error) => {}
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
        let lock_deadline = Instant::now() + std::time::Duration::from_secs(5);
        while !T::lock_available()? {
            if Instant::now() >= lock_deadline {
                bail!("Eski daemon lock'ı 5 saniye içinde serbest bırakmadı");
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        T::spawn_daemon()?;

        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(status) = status::<T>().await? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                bail!("Radar daemon 5 saniye içinde başlamadı");
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    /// Serves one already peer-verified connection. Returns true to stop the daemon.
    pub(super) async fn handle_connection<T: Transport, S>(
        stream: &mut S,
        expected_hash: [u8; 32],
        started: Instant,
    ) -> Result<bool>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let handshake: HandshakeRequest =
            tokio::time::timeout(std::time::Duration::from_secs(5), read_frame(stream))
                .await
                .context("IPC handshake zaman aşımına uğradı")??;
        let compatible = handshake_compatible(
            handshake.protocol_version,
            handshake.binary_sha256,
            expected_hash,
        );
        write_frame(
            stream,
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
            tokio::time::timeout(std::time::Duration::from_secs(5), read_frame(stream))
                .await
                .context("IPC request zaman aşımına uğradı")??;
        match request {
            ClientRequest::Status => {
                write_frame(
                    stream,
                    &ServerResponse::Status(DaemonStatus {
                        process_id: std::process::id(),
                        uptime_seconds: started.elapsed().as_secs(),
                        idle_timeout_seconds: IDLE_TIMEOUT.as_secs(),
                        active_connections: 0,
                        memory_bytes: T::memory_bytes(),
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
                write_frame(stream, &ServerResponse::Stopped).await?;
                Ok(true)
            }
            ClientRequest::Execute(request) => {
                execute_request(stream, request).await?;
                Ok(false)
            }
            ClientRequest::Cancel => bail!("Etkin bir komut olmadan iptal isteği alındı"),
        }
    }

    /// Removes the RADAR_* variables the daemon was spawned with: request
    /// contexts, not the spawning shell, decide every command.
    pub(super) fn scrub_environment() {
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("RADAR_") {
                std::env::remove_var(name);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn daemon_states_are_recognised_by_type_and_keep_their_text() {
            let absent = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::NotFound))
                .context(DaemonError::NotRunning("radar-pipe".into()));
            assert!(is_unavailable(&absent) && !is_incompatible(&absent));
            assert_eq!(absent.to_string(), "Daemon çalışmıyor: radar-pipe");
            assert!(is_unavailable(&DaemonError::ConnectTimeout.into()));
            let old = anyhow::Error::from(DaemonError::Incompatible).context("durum");
            assert!(is_incompatible(&old) && !is_unavailable(&old));
            assert!(!is_unavailable(&anyhow::anyhow!("Daemon çalışmıyor")));
        }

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

        #[tokio::test]
        async fn work_stops_with_its_client_and_cannot_leak_output_to_the_next_one() {
            use std::sync::atomic::{AtomicBool, Ordering};
            let ran_on = std::sync::Arc::new(AtomicBool::new(false));
            let flag = ran_on.clone();
            let (mut server_side, mut client_side) = tokio::io::duplex(1 << 16);
            // The client reads the accept frame and then goes away without a cancel message.
            let client = tokio::spawn(async move {
                let _: ServerResponse = read_frame(&mut client_side).await.unwrap();
            });
            let result = drive(&mut server_side, async move {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                flag.store(true, Ordering::SeqCst);
                let _ = crate::output::stdout(format_args!("late output"));
                0
            })
            .await;
            client.await.unwrap();
            assert!(result.is_err(), "a vanished client is an error");
            // The slow work was stopped before the sink was released, so it never runs on.
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            assert!(!ran_on.load(Ordering::SeqCst), "work outlived its client");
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
mod unix {
    use super::common::{self, Transport};
    use super::*;
    use nix::sys::socket::{getsockopt, sockopt};
    use nix::unistd::Uid;
    use std::fs::{File, OpenOptions};
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::process::CommandExt;
    use std::time::Instant;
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

    pub(super) struct Platform;

    impl Transport for Platform {
        type Stream = UnixStream;

        async fn connect() -> Result<UnixStream> {
            let path = socket_path()?;
            tokio::time::timeout(CLIENT_CONNECT_TIMEOUT, UnixStream::connect(&path))
                .await
                .context(DaemonError::ConnectTimeout)?
                .with_context(|| DaemonError::NotRunning(path.display().to_string()))
        }

        fn lock_available() -> Result<bool> {
            daemon_lock_available(&socket_path()?)
        }

        fn spawn_daemon() -> Result<()> {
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

        fn memory_bytes() -> Option<u64> {
            resident_memory_bytes()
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
        let hash = common::current_binary_hash()?;
        let started = Instant::now();
        common::scrub_environment();

        eprintln!("Radar daemon {} started", std::process::id());
        loop {
            match tokio::time::timeout(IDLE_TIMEOUT, listener.accept()).await {
                Err(_) => break,
                Ok(Err(error)) => {
                    return Err(error).context("Daemon IPC bağlantısı kabul edilemedi")
                }
                Ok(Ok((mut stream, _))) => {
                    let result = match verify_peer(&stream) {
                        Ok(()) => {
                            common::handle_connection::<Platform, _>(&mut stream, hash, started)
                                .await
                        }
                        Err(error) => Err(error),
                    };
                    match result {
                        Ok(true) => break,
                        Ok(false) => {}
                        Err(error) => eprintln!("Radar daemon IPC request rejected: {error:#}"),
                    }
                }
            }
        }
        drop(listener);
        std::fs::remove_file(&socket)
            .with_context(|| format!("Daemon socket temizlenemedi: {}", socket.display()))?;
        drop(lock_file);
        Ok(())
    }
}

/// Windows transport: a named pipe whose name is scoped to the user's SID and
/// elevation, created with a DACL that grants access to that SID only, with
/// remote clients rejected and `FILE_FLAG_FIRST_PIPE_INSTANCE` so no other
/// process can pre-create the pipe. Both ends verify the peer process's token.
#[cfg(windows)]
mod windows {
    use super::common::{self, Transport};
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::io::{AsRawHandle, RawHandle};
    use std::os::windows::process::CommandExt;
    use std::time::Instant;
    use tokio::net::windows::named_pipe::{
        ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetHandleInformation, GetLastError, LocalFree, SetHandleInformation,
        ERROR_PIPE_BUSY, HANDLE, HANDLE_FLAG_INHERIT,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_ELEVATION,
        TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Pipes::{
        GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    /// Who owns a process token: the user SID and whether it is elevated.
    #[derive(Clone, PartialEq, Eq)]
    struct Identity {
        sid: String,
        elevated: bool,
    }

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the handle was opened by this module and is closed once.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn last_error(what: &str) -> anyhow::Error {
        // SAFETY: GetLastError has no preconditions.
        anyhow::anyhow!("{what} (Windows hata kodu {})", unsafe { GetLastError() })
    }

    fn token_information<T>(token: HANDLE, class: i32) -> Result<Vec<u8>> {
        let mut size = 0_u32;
        // SAFETY: the first call only reports the required size.
        unsafe { GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut size) };
        if size == 0 {
            return Err(last_error("Token bilgisi boyutu alınamadı"));
        }
        let mut buffer = vec![0_u8; (size as usize).max(std::mem::size_of::<T>())];
        // SAFETY: the buffer is at least `size` bytes.
        let ok = unsafe {
            GetTokenInformation(token, class, buffer.as_mut_ptr().cast(), size, &mut size)
        };
        if ok == 0 {
            return Err(last_error("Token bilgisi okunamadı"));
        }
        Ok(buffer)
    }

    fn sid_to_string(sid: *mut c_void) -> Result<String> {
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `sid` points into a live TOKEN_USER buffer.
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
            return Err(last_error("SID metne çevrilemedi"));
        }
        // SAFETY: on success `text` is a NUL-terminated UTF-16 string we must LocalFree.
        let value = unsafe {
            let mut length = 0;
            while *text.add(length) != 0 {
                length += 1;
            }
            let value = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            value
        };
        Ok(value)
    }

    fn token_identity(token: HANDLE) -> Result<Identity> {
        let user = token_information::<TOKEN_USER>(token, TokenUser)?;
        // SAFETY: the buffer holds a TOKEN_USER written by GetTokenInformation.
        let sid = sid_to_string(unsafe { (*(user.as_ptr() as *const TOKEN_USER)).User.Sid })?;
        let elevation = token_information::<TOKEN_ELEVATION>(token, TokenElevation)?;
        // SAFETY: the buffer holds a TOKEN_ELEVATION.
        let elevated =
            unsafe { (*(elevation.as_ptr() as *const TOKEN_ELEVATION)).TokenIsElevated } != 0;
        Ok(Identity { sid, elevated })
    }

    fn process_identity(process: HANDLE) -> Result<Identity> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: `token` receives a handle we close through OwnedHandle.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(last_error("Process token açılamadı"));
        }
        let token = OwnedHandle(token);
        token_identity(token.0)
    }

    fn current_identity() -> Result<Identity> {
        // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing.
        process_identity(unsafe { GetCurrentProcess() })
    }

    fn pid_identity(pid: u32) -> Result<Identity> {
        // SAFETY: plain OpenProcess call; the handle is closed by OwnedHandle.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return Err(last_error("Peer process açılamadı"));
        }
        let process = OwnedHandle(process);
        process_identity(process.0)
    }

    fn verify_peer_pid(pid: u32, who: &str) -> Result<()> {
        if pid_identity(pid)? != current_identity()? {
            bail!("Farklı kullanıcı veya yetki seviyesine ait {who} reddedildi");
        }
        Ok(())
    }

    fn verify_client(server: &NamedPipeServer) -> Result<()> {
        let mut pid = 0_u32;
        // SAFETY: the raw handle is a live connected named pipe server handle.
        if unsafe { GetNamedPipeClientProcessId(server.as_raw_handle() as HANDLE, &mut pid) } == 0 {
            return Err(last_error("IPC peer kimliği doğrulanamadı"));
        }
        verify_peer_pid(pid, "daemon istemcisi")
    }

    fn verify_server(client: &NamedPipeClient) -> Result<()> {
        let mut pid = 0_u32;
        // SAFETY: the raw handle is a live named pipe client handle.
        if unsafe { GetNamedPipeServerProcessId(client.as_raw_handle() as HANDLE, &mut pid) } == 0 {
            return Err(last_error("Daemon kimliği doğrulanamadı"));
        }
        verify_peer_pid(pid, "daemon sunucusu")
    }

    fn state_directory() -> Result<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        Ok(base.join("radar"))
    }

    /// `<sid>-<e|u>`: the user and elevation boundary the daemon lives in.
    fn scope() -> Result<String> {
        let identity = current_identity()?;
        Ok(format!(
            "{}-{}",
            identity.sid,
            if identity.elevated { "e" } else { "u" }
        ))
    }

    fn pipe_name() -> Result<String> {
        Ok(format!(r"\\.\pipe\radar-daemon-{}", scope()?))
    }

    fn lock_path() -> Result<PathBuf> {
        Ok(state_directory()?.join(format!("daemon-{}.lock", scope()?)))
    }

    fn open_lock() -> Result<std::fs::File> {
        let path = lock_path()?;
        let directory = path.parent().context("Daemon çalışma dizini bulunamadı")?;
        std::fs::create_dir_all(directory)
            .with_context(|| format!("Daemon dizini oluşturulamadı: {}", directory.display()))?;
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .with_context(|| format!("Daemon lock açılamadı: {}", path.display()))
    }

    fn daemon_lock_available() -> Result<bool> {
        let lock_file = open_lock()?;
        match fs2::FileExt::try_lock_exclusive(&lock_file) {
            Ok(()) => {
                fs2::FileExt::unlock(&lock_file)?;
                Ok(true)
            }
            Err(error) if error.kind() == fs2::lock_contended_error().kind() => Ok(false),
            Err(error) => Err(error).context("Daemon lock durumu doğrulanamadı"),
        }
    }

    /// DACL that grants pipe access to the current user's SID only.
    struct PipeSecurity {
        descriptor: *mut c_void,
        attributes: SECURITY_ATTRIBUTES,
    }

    impl PipeSecurity {
        fn new() -> Result<Self> {
            let sddl: Vec<u16> = format!("D:P(A;;GA;;;{})", current_identity()?.sid)
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut descriptor: *mut c_void = std::ptr::null_mut();
            // SAFETY: `sddl` is NUL-terminated; the descriptor is LocalFree'd in Drop.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1, // SDDL_REVISION_1
                    &mut descriptor,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(last_error("Pipe güvenlik tanımı oluşturulamadı"));
            }
            Ok(Self {
                descriptor,
                attributes: SECURITY_ATTRIBUTES {
                    nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: descriptor,
                    bInheritHandle: 0,
                },
            })
        }

        fn create(&mut self, name: &str, first: bool) -> Result<NamedPipeServer> {
            let mut options = ServerOptions::new();
            options
                .first_pipe_instance(first)
                .reject_remote_clients(true);
            // SAFETY: the attributes and descriptor live as long as `self`.
            unsafe {
                options.create_with_security_attributes_raw(
                    name,
                    (&mut self.attributes as *mut SECURITY_ATTRIBUTES).cast(),
                )
            }
            .with_context(|| format!("Daemon pipe açılamadı: {name}"))
        }
    }

    impl Drop for PipeSecurity {
        fn drop(&mut self) {
            // SAFETY: allocated by ConvertStringSecurityDescriptor...; freed once.
            unsafe { LocalFree(self.descriptor.cast()) };
        }
    }

    fn resident_memory_bytes() -> Option<u64> {
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            PageFaultCount: 0,
            PeakWorkingSetSize: 0,
            WorkingSetSize: 0,
            QuotaPeakPagedPoolUsage: 0,
            QuotaPagedPoolUsage: 0,
            QuotaPeakNonPagedPoolUsage: 0,
            QuotaNonPagedPoolUsage: 0,
            PagefileUsage: 0,
            PeakPagefileUsage: 0,
        };
        // SAFETY: `counters.cb` matches the struct size.
        let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
        (ok != 0).then_some(counters.WorkingSetSize as u64)
    }

    /// Waits (bounded) until the client has read everything we wrote and closed its end, so
    /// closing our handle cannot drop the last frame. The client closes right after the exit
    /// frame, which shows here as end-of-file. This replaces a blocking `FlushFileBuffers`
    /// call: a timeout cannot cancel a syscall running on a blocking thread, and the handle
    /// could be closed (and its number reused) while that call was still in flight.
    async fn flush_pipe(server: &mut NamedPipeServer) {
        use tokio::io::AsyncReadExt;
        let mut byte = [0_u8; 1];
        let _ =
            tokio::time::timeout(std::time::Duration::from_secs(5), server.read(&mut byte)).await;
    }

    /// Runs `spawn` with this process's standard handles marked non-inheritable.
    /// `Command` spawns with handle inheritance on, so a detached daemon would
    /// otherwise keep our stdout/stderr pipes open and hang whoever waits for
    /// their end-of-file (a shell pipeline, a test harness) until it exits.
    fn without_inheritable_std_handles<T>(spawn: impl FnOnce() -> T) -> T {
        let mut saved = Vec::new();
        for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: plain handle queries on this process's own standard handles.
            unsafe {
                let handle = GetStdHandle(id);
                let mut flags = 0_u32;
                if !handle.is_null()
                    && handle as isize != -1
                    && GetHandleInformation(handle, &mut flags) != 0
                    && flags & HANDLE_FLAG_INHERIT != 0
                    && SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) != 0
                {
                    saved.push(handle as usize);
                }
            }
        }
        let result = spawn();
        for handle in saved {
            // SAFETY: restores the flag on a handle we just cleared.
            unsafe {
                SetHandleInformation(handle as HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
            };
        }
        result
    }

    pub(super) struct Platform;

    impl Transport for Platform {
        type Stream = NamedPipeClient;

        async fn connect() -> Result<NamedPipeClient> {
            let name = pipe_name()?;
            let deadline = Instant::now() + CLIENT_CONNECT_TIMEOUT;
            let client = loop {
                let mut options = ClientOptions::new();
                // The server must not be able to impersonate this client.
                options.security_qos_flags(SECURITY_IDENTIFICATION | SECURITY_SQOS_PRESENT);
                match options.open(&name) {
                    Ok(client) => break client,
                    Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                        if Instant::now() >= deadline {
                            return Err(DaemonError::ConnectTimeout.into());
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                    Err(error) => return Err(error).with_context(|| DaemonError::NotRunning(name)),
                }
            };
            verify_server(&client)?;
            Ok(client)
        }

        fn lock_available() -> Result<bool> {
            daemon_lock_available()
        }

        fn spawn_daemon() -> Result<()> {
            let executable = std::env::current_exe().context("Radar executable yolu bulunamadı")?;
            let mut command = std::process::Command::new(executable);
            command
                .arg("daemon")
                .arg("--internal")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
            without_inheritable_std_handles(|| command.spawn())
                .context("Radar daemon başlatılamadı")?;
            Ok(())
        }

        fn memory_bytes() -> Option<u64> {
            resident_memory_bytes()
        }
    }

    pub async fn run_daemon() -> Result<()> {
        let name = pipe_name()?;
        let lock_file = open_lock()?;
        fs2::FileExt::try_lock_exclusive(&lock_file)
            .context("Bu kullanıcı için Radar daemon zaten çalışıyor")?;

        let mut security = PipeSecurity::new()?;
        let mut server = security.create(&name, true)?;
        let hash = common::current_binary_hash()?;
        let started = Instant::now();
        common::scrub_environment();

        eprintln!("Radar daemon {} started", std::process::id());
        loop {
            match tokio::time::timeout(IDLE_TIMEOUT, server.connect()).await {
                Err(_) => break,
                Ok(Err(error)) => {
                    return Err(error).context("Daemon IPC bağlantısı kabul edilemedi")
                }
                Ok(Ok(())) => {}
            }
            // Open the next instance first so clients are never left without a pipe.
            let mut connected = std::mem::replace(&mut server, security.create(&name, false)?);
            let result = match verify_client(&connected) {
                Ok(()) => {
                    common::handle_connection::<Platform, _>(&mut connected, hash, started).await
                }
                Err(error) => Err(error),
            };
            flush_pipe(&mut connected).await;
            drop(connected);
            match result {
                Ok(true) => break,
                Ok(false) => {}
                Err(error) => eprintln!("Radar daemon IPC request rejected: {error:#}"),
            }
        }
        drop(server);
        drop(lock_file);
        Ok(())
    }

    #[allow(dead_code)]
    fn _assert_raw_handle(_: RawHandle) {}
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
use unix::{run_daemon, Platform};
#[cfg(windows)]
use windows::{run_daemon, Platform};

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub async fn execute(args: Vec<String>) -> Result<Option<i32>> {
    common::execute::<Platform>(args).await
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub async fn start() -> Result<DaemonStatus> {
    common::start::<Platform>().await
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub async fn status() -> Result<Option<DaemonStatus>> {
    common::status::<Platform>().await
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub async fn stop() -> Result<bool> {
    common::stop::<Platform>().await
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub async fn run_daemon_entry() -> Result<()> {
    run_daemon().await
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub async fn execute(_args: Vec<String>) -> Result<Option<i32>> {
    Ok(None)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub async fn start() -> Result<DaemonStatus> {
    Err(anyhow!(
        "Bu işletim sisteminde güvenli daemon IPC henüz desteklenmiyor; CLI standalone çalışmaya devam eder"
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub async fn status() -> Result<Option<DaemonStatus>> {
    Ok(None)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub async fn stop() -> Result<bool> {
    Ok(false)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub async fn run_daemon_entry() -> Result<()> {
    Err(anyhow!(
        "Bu işletim sisteminde güvenli daemon IPC henüz desteklenmiyor"
    ))
}
