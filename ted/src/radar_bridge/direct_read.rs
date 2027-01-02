//! Private, opt-in Radar worker boundary. Only the one-shot CLI owner is wired.
//! The owner, not the waiter, owns the worker and must join it on shutdown.

use super::ReadRequest;
use crate::config::RadarConfig;
use radar_read::{
    ConfiguredReadError, ConfiguredReadSession, JiraReadOperation, MAX_READ_BYTES, ReadControl,
    ReadFailure, ReadLimits,
};
use serde_json::Value;
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};
use tokio::{
    runtime::Runtime,
    sync::{OwnedSemaphorePermit, Semaphore, oneshot, watch},
    time::{Instant, timeout_at},
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DirectReadError {
    InvalidPin,
    InvalidRequest,
    Busy,
    Closed,
    Timeout,
    Unavailable,
    Facade(ConfiguredReadError),
}

impl fmt::Display for DirectReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPin => f.write_str("Invalid direct Radar read context"),
            Self::InvalidRequest => f.write_str("Invalid direct Radar read request"),
            Self::Busy => f.write_str("Direct Radar read worker is busy"),
            Self::Closed => f.write_str("Direct Radar read worker is closed"),
            Self::Timeout => f.write_str("Direct Radar read timed out"),
            Self::Unavailable => f.write_str("Direct Radar read worker unavailable"),
            Self::Facade(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl std::error::Error for DirectReadError {}

/// Sanitized failure and whether a transport attempt actually began. Never
/// fabricate a child exit code or treat an elapsed preflight as sent.
#[derive(Debug)]
pub(super) struct DirectCliFailure {
    error: DirectReadError,
    dispatched: bool,
}

impl fmt::Display for DirectCliFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.error, f)
    }
}

impl std::error::Error for DirectCliFailure {}

impl From<DirectReadError> for DirectCliFailure {
    fn from(error: DirectReadError) -> Self {
        Self {
            error,
            dispatched: false,
        }
    }
}

impl DirectCliFailure {
    pub(super) fn classification(&self) -> anyhow::Error {
        use crate::output::{Classified, ErrorClass as E, Stage};
        let comm = if self.dispatched {
            Stage::CommStarted
        } else {
            Stage::LocalPreflight
        };
        let (class, stage, http_status) = match &self.error {
            DirectReadError::InvalidPin | DirectReadError::InvalidRequest => {
                (E::InvalidConfig, Stage::LocalPreflight, None)
            }
            DirectReadError::Timeout => (E::Timeout, comm, None),
            DirectReadError::Busy | DirectReadError::Closed | DirectReadError::Unavailable => {
                (E::Transport, comm, None)
            }
            DirectReadError::Facade(ConfiguredReadError::InsecureTls) => {
                (E::Tls, Stage::LocalPreflight, None)
            }
            DirectReadError::Facade(ConfiguredReadError::Timeout) => (E::Timeout, comm, None),
            DirectReadError::Facade(ConfiguredReadError::Cancelled) => (E::Transport, comm, None),
            DirectReadError::Facade(
                ConfiguredReadError::Read(cause) | ConfiguredReadError::Partial { cause, .. },
            ) => match cause {
                ReadFailure::HttpStatus(code) => (
                    E::from_http(*code).unwrap_or(E::HttpOther),
                    Stage::HttpResult,
                    Some(*code),
                ),
                ReadFailure::InputLimit | ReadFailure::OutputLimit => {
                    (E::TooLarge, Stage::ResponseValidation, None)
                }
                ReadFailure::InvalidResponse => (E::Validation, Stage::ResponseValidation, None),
                ReadFailure::Transport => (E::Transport, comm, None),
            },
            DirectReadError::Facade(_) => (E::InvalidConfig, Stage::LocalPreflight, None),
        };
        Classified {
            class,
            stage,
            http_status,
            message: String::new(),
        }
        .into()
    }
}

/// Dedicated synchronous one-shot CLI owner. Refuse use inside an async
/// runtime; no UI/daemon path can accidentally block on this drain.
pub(super) fn execute_cli(
    config: &RadarConfig,
    cwd: &Path,
    settings_path: &Path,
    profile: &str,
    input_bytes: usize,
    request: &ReadRequest<'_>,
) -> Result<Value, DirectCliFailure> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(DirectReadError::InvalidPin.into());
    }
    let spec = ReadSpec::from_typed(config, cwd, settings_path, profile, input_bytes, request)?
        .ok_or(DirectReadError::InvalidRequest)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| DirectReadError::Unavailable)?;
    let worker = DirectReadWorker::start()?;
    let pending = worker.submit(spec);
    let (result, control) = match pending {
        Ok(pending) => {
            let control = pending.control.clone();
            (runtime.block_on(pending.wait()), Some(control))
        }
        Err(error) => (Err(error), None),
    };
    // This is an explicit owner thread; always join physical work before
    // returning a value/error. Nonpreemptible OS work may delay return.
    let drained = worker.drain();
    let dispatched = control.is_some_and(|control| control.dispatch_started());
    let result = result.and_then(|value| drained.map(|_| value));
    result.map_err(|error| DirectCliFailure { error, dispatched })
}

enum Operation {
    Issue {
        key: String,
        fields: Option<String>,
    },
    Search {
        jql: String,
        fields: String,
        limit: u32,
    },
}

impl Operation {
    fn borrowed(&self) -> JiraReadOperation<'_> {
        match self {
            Self::Issue { key, fields } => JiraReadOperation::Issue {
                key,
                extra_fields: fields.as_deref(),
            },
            Self::Search { jql, fields, limit } => JiraReadOperation::Search {
                jql,
                fields,
                limit: *limit,
            },
        }
    }
}

pub(super) struct ReadSpec {
    cwd: PathBuf,
    settings_path: PathBuf,
    profile: String,
    operation: Operation,
    limits: ReadLimits,
}

impl ReadSpec {
    /// Pure mapping of the only typed eligible read operations; raw argv and
    /// every other request stay the existing process lane. Explicit pin and
    /// no-daemon baseline required; no path or credential lookup here.
    pub(super) fn from_typed(
        config: &RadarConfig,
        cwd: &Path,
        settings_path: &Path,
        profile: &str,
        input_bytes: usize,
        request: &ReadRequest<'_>,
    ) -> Result<Option<Self>, DirectReadError> {
        if !matches!(
            request,
            ReadRequest::JiraIssue { .. }
                | ReadRequest::JiraIssueFields { .. }
                | ReadRequest::JiraSearch { .. }
        ) {
            return Ok(None);
        }
        request
            .validate()
            .map_err(|_| DirectReadError::InvalidRequest)?;
        if config.validate().is_err()
            || !config.no_daemon
            || !cwd.is_absolute()
            || !settings_path.is_absolute()
            || profile.trim().is_empty()
            || !(1..=MAX_READ_BYTES).contains(&input_bytes)
        {
            return Err(DirectReadError::InvalidPin);
        }
        let operation = match request {
            ReadRequest::JiraIssue { key } => Operation::Issue {
                key: (*key).into(),
                fields: None,
            },
            ReadRequest::JiraIssueFields { key, extra_fields } => Operation::Issue {
                key: (*key).into(),
                fields: Some(extra_fields.join(",")),
            },
            ReadRequest::JiraSearch { jql, fields, limit } => Operation::Search {
                jql: (*jql).into(),
                fields: (*fields).into(),
                limit: *limit,
            },
            _ => unreachable!("typed request checked"),
        };
        Ok(Some(Self {
            cwd: cwd.to_owned(),
            settings_path: settings_path.to_owned(),
            profile: profile.into(),
            operation,
            limits: ReadLimits {
                input_bytes,
                output_bytes: config.max_output_bytes,
                timeout_seconds: config.timeout_seconds,
            },
        }))
    }
}

type ReadResult = Result<Value, DirectReadError>;

struct Job {
    spec: ReadSpec,
    control: ReadControl,
    reply: oneshot::Sender<ReadResult>,
    // Keep the slot until *physical* completion even if the waiter disappears.
    _permit: OwnedSemaphorePermit,
}

pub(super) struct PendingRead {
    control: ReadControl,
    reply: oneshot::Receiver<ReadResult>,
}

impl PendingRead {
    pub(super) async fn wait(mut self) -> ReadResult {
        let deadline = self.control.deadline();
        if Instant::now() >= deadline {
            return Err(DirectReadError::Timeout);
        }
        let result = tokio::select! {
            biased;
            _ = self.control.cancelled() => return Err(DirectReadError::Closed),
            result = timeout_at(deadline, &mut self.reply) => result,
        };
        if Instant::now() >= deadline {
            return Err(DirectReadError::Timeout);
        }
        if self.control.is_cancelled() {
            return Err(DirectReadError::Closed);
        }
        result
            .map_err(|_| DirectReadError::Timeout)?
            .map_err(|_| DirectReadError::Unavailable)?
    }
}

impl Drop for PendingRead {
    fn drop(&mut self) {
        // Signal the exact fence even while the worker is blocked in sync OS work.
        self.control.cancel();
    }
}

struct Admission {
    sender: Option<mpsc::SyncSender<Job>>,
    active: Option<ReadControl>,
}

/// One owned persistent worker/runtime; no unbounded queue or detached task.
/// Only one job, including nonpreemptible local work, may hold admission.
/// The owner must close first and drain/join outside UI/runtime threads.
/// Drain may block on OS work; it is not a subprocess-style kill watchdog.
pub(super) struct DirectReadWorker {
    slots: Arc<Semaphore>,
    admission: Mutex<Admission>,
    stop: watch::Sender<bool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl DirectReadWorker {
    /// Startup joins a local readiness handshake; call on an ownership thread.
    pub(super) fn start() -> Result<Self, DirectReadError> {
        Self::start_with(run_job)
    }

    fn start_with(
        run: impl Fn(&Runtime, &ConfiguredReadSession, Job, &watch::Receiver<bool>) + Send + 'static,
    ) -> Result<Self, DirectReadError> {
        // Single admission includes the channel slot; never queue behind a job.
        let (sender, receiver) = mpsc::sync_channel(1);
        let (stop, closed) = watch::channel(false);
        let (ready, started) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("ted-direct-radar-read".into())
            .spawn(move || {
                // Build/drop the runtime on its owner thread, including if
                // startup fails; never drop a runtime inside async code.
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = ready.send(false);
                    return;
                };
                if ready.send(true).is_err() {
                    return;
                }
                // Own clients for exactly this runtime's lifetime; drop pool
                // before the runtime, including reload/restart.
                let session = ConfiguredReadSession::default();
                while let Ok(job) = receiver.recv() {
                    run(&runtime, &session, job, &closed);
                }
            })
            .map_err(|_| DirectReadError::Unavailable)?;
        if started.recv() != Ok(true) {
            let _ = worker.join();
            return Err(DirectReadError::Unavailable);
        }
        Ok(Self {
            slots: Arc::new(Semaphore::new(1)),
            admission: Mutex::new(Admission {
                sender: Some(sender),
                active: None,
            }),
            stop,
            thread: Some(worker),
        })
    }

    pub(super) fn submit(&self, spec: ReadSpec) -> Result<PendingRead, DirectReadError> {
        // Close and submit serialize under the same control lock.
        let mut admission = self
            .admission
            .lock()
            .map_err(|_| DirectReadError::Unavailable)?;
        let sender = admission.sender.as_ref().ok_or(DirectReadError::Closed)?;
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|error| match error {
                tokio::sync::TryAcquireError::Closed => DirectReadError::Closed,
                tokio::sync::TryAcquireError::NoPermits => DirectReadError::Busy,
            })?;
        let deadline = Instant::now() + Duration::from_secs(spec.limits.timeout_seconds);
        let control = ReadControl::new(deadline);
        let (reply, receiver) = oneshot::channel();
        sender
            .try_send(Job {
                spec,
                control: control.clone(),
                reply,
                _permit: permit,
            })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => DirectReadError::Busy,
                mpsc::TrySendError::Disconnected(_) => DirectReadError::Unavailable,
            })?;
        admission.active = Some(control.clone());
        Ok(PendingRead {
            control,
            reply: receiver,
        })
    }

    /// Deny new admission and notify the in-flight read. Do not wait for worker.
    pub(super) fn close(&self) {
        // Poisoning cannot authorize any new submission.
        let mut admission = self
            .admission
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        self.slots.close();
        if let Some(control) = admission.active.take() {
            control.cancel();
        }
        self.stop.send_replace(true);
        admission.sender.take();
    }

    /// Join the physical worker, including interrupted waiters' OS work.
    /// Must be called from a dedicated ownership/shutdown thread.
    pub(super) fn drain(mut self) -> Result<(), DirectReadError> {
        self.close();
        self.join()
    }

    fn join(&mut self) -> Result<(), DirectReadError> {
        match self.thread.take() {
            Some(worker) => worker.join().map_err(|_| DirectReadError::Unavailable),
            None => Ok(()),
        }
    }
}

impl Drop for DirectReadWorker {
    fn drop(&mut self) {
        self.close();
        // Safe default: never detach. The explicit runtime owner must ensure
        // this drop doesn't occur on an async/UI thread when work is active.
        let _ = self.join();
    }
}

fn run_job(
    runtime: &Runtime,
    session: &ConfiguredReadSession,
    job: Job,
    shutdown: &watch::Receiver<bool>,
) {
    let Job {
        spec,
        control,
        mut reply,
        _permit,
    } = job;
    let mut shutdown = shutdown.clone();
    let admitted_deadline = control.deadline();
    let result = runtime.block_on(async {
        if reply.is_closed() || *shutdown.borrow() {
            return Err(DirectReadError::Closed);
        }
        if Instant::now() >= admitted_deadline {
            return Err(DirectReadError::Timeout);
        }

        // Preflight OS reads/credential/cache work are synchronous, owned by
        // this thread. A cancelled waiter cannot detach or free the slot.
        let prepared = session.prepare(
            &spec.cwd,
            &spec.settings_path,
            &spec.profile,
            spec.operation.borrowed(),
            spec.limits,
            control.clone(),
        );
        // Cancellation and deadline are checked again before accepting a
        // prepared credential snapshot or dispatching any network work.
        if reply.is_closed() || *shutdown.borrow() {
            return Err(DirectReadError::Closed);
        }
        if Instant::now() >= admitted_deadline {
            return Err(DirectReadError::Timeout);
        }
        let prepared = prepared.map_err(|error| match error {
            ConfiguredReadError::Timeout => DirectReadError::Timeout,
            ConfiguredReadError::Cancelled => DirectReadError::Closed,
            other => DirectReadError::Facade(other),
        })?;
        // Same exact admitted deadline and cancellation fence are enforced
        // inside the facade, including before dispatch after local work.
        // In-flight operations still cannot be retroactively undone.
        tokio::select! {
            biased;
            _ = shutdown.changed() => Err(DirectReadError::Closed),
            _ = reply.closed() => Err(DirectReadError::Closed),
            result = prepared.execute() => match result {
                Err(ConfiguredReadError::Timeout) => Err(DirectReadError::Timeout),
                Err(ConfiguredReadError::Cancelled) => Err(DirectReadError::Closed),
                other => other.map_err(DirectReadError::Facade),
            }
        }
    });
    // Keep admission until all owned work is done; release before reply so
    // a completed waiter can immediately submit another operation.
    drop(_permit);
    let _ = reply.send(result);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(no_daemon: bool) -> RadarConfig {
        RadarConfig {
            executable: "radar".into(),
            timeout_seconds: 5,
            max_output_bytes: 4096,
            no_daemon,
        }
    }

    fn spec(dir: &Path) -> ReadSpec {
        ReadSpec::from_typed(
            &config(true),
            dir,
            &dir.join("settings.json"),
            "fixture",
            4096,
            &ReadRequest::JiraIssue { key: "DEMO-1" },
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn direct_output_classifies_only_actual_http_status_and_attempts() {
        use crate::output::{Classified, ErrorClass as E, Stage};
        for (error, dispatched, class, stage, status) in [
            (
                DirectReadError::InvalidPin,
                false,
                E::InvalidConfig,
                Stage::LocalPreflight,
                None,
            ),
            (
                DirectReadError::Timeout,
                false,
                E::Timeout,
                Stage::LocalPreflight,
                None,
            ),
            (
                DirectReadError::Timeout,
                true,
                E::Timeout,
                Stage::CommStarted,
                None,
            ),
            (
                DirectReadError::Facade(ConfiguredReadError::InsecureTls),
                false,
                E::Tls,
                Stage::LocalPreflight,
                None,
            ),
            (
                DirectReadError::Facade(ConfiguredReadError::Read(ReadFailure::HttpStatus(403))),
                true,
                E::Http403,
                Stage::HttpResult,
                Some(403),
            ),
            (
                DirectReadError::Facade(ConfiguredReadError::Read(ReadFailure::InvalidResponse)),
                true,
                E::Validation,
                Stage::ResponseValidation,
                None,
            ),
        ] {
            let classified = DirectCliFailure { error, dispatched }.classification();
            let classified = classified.downcast_ref::<Classified>().unwrap();
            assert_eq!(
                (classified.class, classified.stage, classified.http_status),
                (class, stage, status)
            );
            assert!(classified.message.is_empty());
        }
    }

    #[test]
    fn observed_direct_cli_invalid_pin_never_marks_request_sent() {
        let dir = tempfile::tempdir().unwrap();
        let log = crate::output::OutputLog::default();
        let config = config(false);
        let bridge = super::super::RadarBridge::new(&config, dir.path()).observed(Some(&log));
        let result = bridge.read_direct_cli_issue(
            "DEMO-1",
            &dir.path().join("settings.json"),
            "fixture",
            4096,
        );
        assert!(result.is_err());
        let snapshot = serde_json::to_value(log.snapshot()).unwrap();
        assert_eq!(snapshot["history"][0]["status"], "error");
        assert_eq!(snapshot["history"][0]["net"]["sent"], false);
        assert_eq!(snapshot["history"][0]["net"]["stage"], "local_preflight");
        assert_eq!(
            snapshot["history"][0]["net"]["http_status"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn only_typed_reads_with_matching_child_mode_are_eligible() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let pin = path.join("settings.json");
        let request = ReadRequest::JiraIssue { key: "DEMO-1" };
        for (cwd, settings, profile, no_daemon) in [
            (path, pin.as_path(), "fixture", false),
            (Path::new("."), pin.as_path(), "fixture", true),
            (path, Path::new("settings.json"), "fixture", true),
            (path, pin.as_path(), "", true),
        ] {
            assert!(matches!(
                ReadSpec::from_typed(&config(no_daemon), cwd, settings, profile, 4096, &request,),
                Err(DirectReadError::InvalidPin)
            ));
        }
        let raw = vec!["jira".into(), "view".into(), "DEMO-1".into()];
        assert!(
            ReadSpec::from_typed(
                &config(true),
                path,
                &pin,
                "fixture",
                4096,
                &ReadRequest::Raw { argv: &raw }
            )
            .unwrap()
            .is_none()
        );
        for invalid in [Vec::new(), vec![String::new()], vec!["foo,bar".into()]] {
            let request = ReadRequest::JiraIssueFields {
                key: "DEMO-1",
                extra_fields: &invalid,
            };
            assert!(request.args().is_err());
            assert!(matches!(
                ReadSpec::from_typed(&config(true), path, &pin, "fixture", 4096, &request),
                Err(DirectReadError::InvalidRequest)
            ));
        }
        let fields = vec!["customfield_10000".into(), "customfield_10001".into()];
        let typed = ReadSpec::from_typed(
            &config(true),
            path,
            &pin,
            "fixture",
            4096,
            &ReadRequest::JiraIssueFields {
                key: "DEMO-1",
                extra_fields: &fields,
            },
        )
        .unwrap()
        .unwrap();
        assert!(matches!(
            typed.operation.borrowed(),
            JiraReadOperation::Issue {
                key: "DEMO-1",
                extra_fields: Some("customfield_10000,customfield_10001"),
            }
        ));
        let typed = ReadSpec::from_typed(
            &config(true),
            path,
            &pin,
            "fixture",
            4096,
            &ReadRequest::JiraSearch {
                jql: "project = DEMO",
                fields: "summary",
                limit: 3,
            },
        )
        .unwrap()
        .unwrap();
        assert!(matches!(
            typed.operation.borrowed(),
            JiraReadOperation::Search {
                jql: "project = DEMO",
                fields: "summary",
                limit: 3,
            }
        ));
    }

    #[test]
    fn cancelled_waiter_holds_admission_until_owned_worker_is_drained() {
        let dir = tempfile::tempdir().unwrap();
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let (cancel_tx, cancel_rx) = mpsc::sync_channel(1);
        let worker = DirectReadWorker::start_with(move |_, _, job, shutdown| {
            entered_tx.send(()).unwrap();
            // Model a synchronous nonpreemptible preflight without I/O.
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            cancel_tx
                .send((
                    job.reply.is_closed(),
                    *shutdown.borrow(),
                    job.control.is_cancelled(),
                ))
                .unwrap();
        })
        .unwrap();
        let pending = worker.submit(spec(dir.path())).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(pending);
        assert!(matches!(
            worker.submit(spec(dir.path())),
            Err(DirectReadError::Busy)
        ));
        worker.close();
        assert!(matches!(
            worker.submit(spec(dir.path())),
            Err(DirectReadError::Closed)
        ));
        release_tx.send(()).unwrap();
        worker.drain().unwrap();
        assert_eq!(
            cancel_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            (true, true, true)
        );
    }

    #[tokio::test]
    async fn expired_waiter_closes_reply_without_claiming_success() {
        let (reply, receiver) = oneshot::channel();
        let deadline = Instant::now();
        let pending = PendingRead {
            control: ReadControl::new(deadline),
            reply: receiver,
        };
        assert_eq!(pending.wait().await.unwrap_err(), DirectReadError::Timeout);
        assert!(reply.is_closed());
    }

    fn write_fixture_settings(dir: &Path, url: &str) {
        std::fs::write(
            dir.join("settings.json"),
            serde_json::json!({
                "active_profile": "fixture",
                "network": {"accept_invalid_certs": false, "bypass_proxy": true, "timeout_seconds": 30},
                "cache": {"enabled": false, "encrypt_at_rest": true},
                "profiles": {"fixture": {"jira": {"url": url, "token": "synthetic-token"}}}
            }).to_string(),
        ).unwrap();
    }

    #[tokio::test]
    async fn actual_worker_prepares_only_pinned_synthetic_loopback_issue() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        write_fixture_settings(dir.path(), &url);
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("GET /rest/api/2/issue/DEMO-1?fields="));
            loop {
                line.clear();
                if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            let body = r#"{"key":"DEMO-1","fields":{}}"#;
            writer
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let worker = DirectReadWorker::start().unwrap();
        let result = worker.submit(spec(dir.path())).unwrap().wait().await;
        // The physical completion releases admission; a subsequent mismatch
        // fails from the actual facade without contacting the fixture.
        let mut wrong_pin = spec(dir.path());
        wrong_pin.profile = "different".into();
        let mismatch = if result.is_ok() {
            Some(match worker.submit(wrong_pin) {
                Ok(pending) => pending.wait().await,
                Err(error) => Err(error),
            })
        } else {
            None
        };
        // The real embedding owner must join off runtime/UI threads.
        tokio::task::spawn_blocking(move || worker.drain())
            .await
            .unwrap()
            .unwrap();
        let mut server = server;
        let joined = match tokio::time::timeout(Duration::from_secs(2), &mut server).await {
            Ok(joined) => Some(joined),
            Err(_) => {
                server.abort();
                let _ = server.await;
                None
            }
        };
        assert_eq!(
            result.expect("first synthetic configured worker result failed"),
            serde_json::json!({"key":"DEMO-1","fields":{}})
        );
        assert_eq!(
            mismatch.unwrap().unwrap_err(),
            DirectReadError::Facade(ConfiguredReadError::ProfileMismatch)
        );
        joined.expect("fixture server did not finish").unwrap();
    }

    #[tokio::test]
    async fn actual_stalled_worker_is_cancelled_or_times_out_and_drains() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        for cancel in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            write_fixture_settings(
                dir.path(),
                &format!("http://{}", listener.local_addr().unwrap()),
            );
            let (started, seen) = oneshot::channel();
            let server = tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                let (reader, mut writer) = socket.into_split();
                let mut reader = BufReader::new(reader);
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                writer
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{",
                    )
                    .await
                    .unwrap();
                let _ = started.send(());
                std::future::pending::<()>().await;
            });
            let worker = DirectReadWorker::start().unwrap();
            let mut job = spec(dir.path());
            job.limits.timeout_seconds = if cancel { 10 } else { 3 };
            let pending = worker.submit(job).unwrap();
            let body_started = matches!(
                tokio::time::timeout(Duration::from_secs(4), seen).await,
                Ok(Ok(()))
            );
            if cancel {
                worker.close();
            }
            let result = pending.wait().await;
            let joined = tokio::task::spawn_blocking(move || worker.drain()).await;
            server.abort();
            let stopped = server.await;
            joined.unwrap().unwrap();
            assert!(body_started, "fixture never began its response: {result:?}");
            assert!(stopped.unwrap_err().is_cancelled());
            assert_eq!(
                result.unwrap_err(),
                if cancel {
                    DirectReadError::Closed
                } else {
                    DirectReadError::Timeout
                }
            );
        }
    }
}
