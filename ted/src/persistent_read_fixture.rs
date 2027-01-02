//! Synthetic-only private process protocol pilot. No network/configuration,
//! credential, arbitrary command, daemon, desktop or write authority.
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout},
    time::{Instant, timeout_at},
};

const PROTOCOL: u32 = 1;
const FRAME_MAX: usize = 8192;
const REAP_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    protocol: u32,
    nonce: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    nonce: String,
    sequence: u64,
    key: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    nonce: String,
    sequence: u64,
    key: String,
    summary: String,
}

async fn read_frame<T: serde::de::DeserializeOwned>(
    reader: &mut (impl AsyncRead + Unpin),
) -> Result<T> {
    let len = reader.read_u32().await? as usize;
    ensure!(
        (1..=FRAME_MAX).contains(&len),
        "Invalid fixture frame length"
    );
    let mut data = vec![0u8; len];
    reader.read_exact(&mut data).await?;
    serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("Invalid fixture frame"))
}

async fn write_frame<T: Serialize>(
    writer: &mut (impl AsyncWrite + Unpin),
    value: &T,
) -> Result<()> {
    let data = serde_json::to_vec(value)?;
    ensure!(
        (1..=FRAME_MAX).contains(&data.len()),
        "Invalid fixture frame length"
    );
    writer.write_u32(data.len() as u32).await?;
    writer.write_all(&data).await?;
    writer.flush().await?;
    Ok(())
}

fn valid_nonce(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn synthetic_key(key: &str) -> bool {
    matches!(
        key,
        "DEMO-1" | "DEMO-2" | "DEMO-6" | "DEMO-7" | "DEMO-8" | "DEMO-9"
    )
}

/// Hidden feature-only fixture entry. The sole supported values are synthetic;
/// this host cannot invoke Radar or resolve a service configuration.
pub async fn run_host() -> Result<()> {
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let hello: Hello = read_frame(&mut input).await?;
    ensure!(
        hello.protocol == PROTOCOL && valid_nonce(&hello.nonce),
        "Invalid fixture handshake"
    );
    write_frame(&mut output, &hello).await?;
    let mut sequence = 1u64;
    loop {
        // EOF or partial frame terminates the synthetic host; no recovery.
        let req: Request = read_frame(&mut input).await?;
        ensure!(
            req.nonce == hello.nonce && req.sequence == sequence && synthetic_key(&req.key),
            "Invalid fixture request binding"
        );
        if req.key == "DEMO-9" {
            std::future::pending::<()>().await;
        }
        if req.key == "DEMO-7" {
            output.write_u32((FRAME_MAX + 1) as u32).await?;
            output.flush().await?;
            std::future::pending::<()>().await;
        }
        let hold = req.key == "DEMO-6";
        let reply = Reply {
            nonce: hello.nonce.clone(),
            sequence: if req.key == "DEMO-8" { 0 } else { sequence },
            summary: if hold {
                "Synthetic hold acknowledged".into()
            } else {
                format!("Synthetic {}", req.key)
            },
            key: req.key,
        };
        write_frame(&mut output, &reply).await?;
        if hold {
            // Acknowledgement commits this synthetic child to an independent
            // pending state: it will never read stdin again, even on pipe EOF.
            // Thus parent-death proof cannot accidentally pass via idle EOF.
            std::future::pending::<()>().await;
        }
        sequence = sequence
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Fixture sequence exhausted"))?;
    }
}

/// Parent owns exact child and private pipes. A failed/cancelled request
/// poisons the stream permanently. No retries/fallback/reuse after failure.
pub struct FixtureProcess {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
    nonce: String,
    next: u64,
    ready: bool,
    #[cfg(windows)]
    _job: WindowsJob,
}

impl FixtureProcess {
    /// Test harness supplies the exact feature-enabled TED binary. No process
    /// discovery, external listener, shared daemon or inherited secret frame.
    pub async fn start(executable: &Path, deadline: Instant) -> Result<Self> {
        ensure!(
            executable.is_absolute() && Instant::now() < deadline,
            "Invalid fixture launch"
        );
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| anyhow::anyhow!("Fixture nonce unavailable"))?;
        let nonce = format!("{:032x}", u128::from_le_bytes(random));
        let mut command = crate::background_process::async_command(executable);
        // Synthetic host needs no inherited application environment.
        command.env_clear();
        #[cfg(windows)]
        for name in ["SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let mut child = command
            .arg("direct-read-fixture-host")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Fixture host never returns raw diagnostic text; avoid an unread
            // stderr pipe or unbounded capture.
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        #[cfg(windows)]
        let job = match WindowsJob::assign(&child) {
            Ok(job) => job,
            Err(error) => {
                terminate_child(&mut child).await?;
                return Err(error);
            }
        };
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            terminate_child(&mut child).await?;
            bail!("Fixture pipes unavailable");
        };
        let mut process = Self {
            child,
            input,
            output,
            nonce,
            next: 1,
            ready: false,
            #[cfg(windows)]
            _job: job,
        };
        let result = timeout_at(deadline, async {
            let hello = Hello {
                protocol: PROTOCOL,
                nonce: process.nonce.clone(),
            };
            write_frame(&mut process.input, &hello).await?;
            let reply: Hello = read_frame(&mut process.output).await?;
            ensure!(
                reply.protocol == PROTOCOL && reply.nonce == process.nonce,
                "Fixture handshake mismatch"
            );
            Ok::<_, anyhow::Error>(())
        })
        .await;
        match result {
            Ok(Ok(())) if Instant::now() < deadline => {
                process.ready = true;
                Ok(process)
            }
            _ => {
                process.kill_reap().await?;
                bail!("Fixture handshake failed or timed out")
            }
        }
    }

    pub async fn issue(&mut self, key: &str, deadline: Instant) -> Result<String> {
        ensure!(
            self.ready && synthetic_key(key) && Instant::now() < deadline,
            "Fixture read unavailable"
        );
        self.ready = false;
        let mut guard = InFlight {
            process: self,
            armed: true,
        };
        let result = timeout_at(deadline, guard.exchange(key)).await;
        match result {
            Ok(Ok(summary)) if Instant::now() < deadline => {
                guard.process.ready = true;
                guard.armed = false;
                Ok(summary)
            }
            _ => {
                guard.process.kill_reap().await?;
                bail!("Fixture read failed or timed out")
            }
        }
    }

    async fn kill_reap(&mut self) -> Result<()> {
        self.ready = false;
        terminate_child(&mut self.child).await
    }

    /// Exact fixture child identity from its already-owned native handle,
    /// not from process enumeration. Used only by the Windows test harness.
    #[cfg(windows)]
    pub fn native_identity(&self) -> Result<(u32, u64)> {
        let pid = self
            .child
            .id()
            .ok_or_else(|| anyhow::anyhow!("Fixture child exited"))?;
        let handle = self
            .child
            .raw_handle()
            .ok_or_else(|| anyhow::anyhow!("Fixture child handle unavailable"))?;
        use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
        // SAFETY: exact live Child handle; properly sized independent outputs.
        let created = unsafe {
            let mut created: FILETIME = std::mem::zeroed();
            let mut exited: FILETIME = std::mem::zeroed();
            let mut kernel: FILETIME = std::mem::zeroed();
            let mut user: FILETIME = std::mem::zeroed();
            ensure!(
                GetProcessTimes(
                    handle.cast(),
                    &mut created,
                    &mut exited,
                    &mut kernel,
                    &mut user
                ) != 0,
                "Fixture creation identity unavailable"
            );
            (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
        };
        Ok((pid, created))
    }

    /// Required explicit normal owner close. Drop additionally requests kill;
    /// it cannot await reaping. Never use this fixture as a production route.
    pub async fn close(mut self) -> Result<()> {
        self.kill_reap().await
    }
}

async fn terminate_child(child: &mut Child) -> Result<()> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    // Exit can race with termination: require an observed exit instead
    // of claiming a successful reap based on the kill request alone.
    if child.start_kill().is_err() && child.try_wait()?.is_none() {
        bail!("Fixture child termination unconfirmed");
    }
    tokio::time::timeout(REAP_GRACE, child.wait())
        .await
        .map_err(|_| anyhow::anyhow!("Fixture child reap unconfirmed"))??;
    Ok(())
}

struct InFlight<'a> {
    process: &'a mut FixtureProcess,
    armed: bool,
}

impl InFlight<'_> {
    async fn exchange(&mut self, key: &str) -> Result<String> {
        let p = &mut self.process;
        let sequence = p.next;
        let next = sequence
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Fixture sequence exhausted"))?;
        write_frame(
            &mut p.input,
            &Request {
                nonce: p.nonce.clone(),
                sequence,
                key: key.into(),
            },
        )
        .await?;
        let reply: Reply = read_frame(&mut p.output).await?;
        ensure!(
            reply.nonce == p.nonce && reply.sequence == sequence && reply.key == key,
            "Fixture reply binding mismatch"
        );
        p.next = next;
        Ok(reply.summary)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.process.ready = false;
            let _ = self.process.child.start_kill();
        }
    }
}

#[cfg(windows)]
struct WindowsJob {
    _handle: std::os::windows::io::OwnedHandle,
}

#[cfg(windows)]
impl WindowsJob {
    fn assign(child: &Child) -> Result<Self> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        let handle = child
            .raw_handle()
            .ok_or_else(|| anyhow::anyhow!("Fixture child handle unavailable"))?;
        // SAFETY: parent-owned non-inherited job; assign only exact Child
        // handle before sending the first handshake. Fail closed on VDI
        // nested job refusal; never touch TED, terminals, or other processes.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            ensure!(!job.is_null(), "Fixture job creation failed");
            let owned = Self {
                _handle: std::os::windows::io::OwnedHandle::from_raw_handle(job.cast()),
            };
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            ensure!(
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32
                ) != 0,
                "Fixture job policy failed"
            );
            ensure!(
                AssignProcessToJobObject(job, handle.cast()) != 0,
                "Fixture job assignment failed"
            );
            Ok(owned)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_length_before_reading_payload() {
        let (mut writer, mut reader) = tokio::io::duplex(16);
        writer.write_u32((FRAME_MAX + 1) as u32).await.unwrap();
        assert!(read_frame::<Hello>(&mut reader).await.is_err());
    }

    #[tokio::test]
    async fn round_trip_and_trailing_json_rejected() {
        let (mut writer, mut reader) = tokio::io::duplex(1024);
        let hello = Hello {
            protocol: PROTOCOL,
            nonce: "a".repeat(32),
        };
        write_frame(&mut writer, &hello).await.unwrap();
        let result: Hello = read_frame(&mut reader).await.unwrap();
        assert_eq!(result.nonce, hello.nonce);
        let bad = b"{}{}";
        writer.write_u32(bad.len() as u32).await.unwrap();
        writer.write_all(bad).await.unwrap();
        assert!(read_frame::<Hello>(&mut reader).await.is_err());
    }
}
