use crate::config::RadarConfig;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

const STDERR_LIMIT: usize = 64 * 1024;

/// Held shared by every running Jira/Bitbucket/Tempo write, whichever bridge started it.
static WRITES: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

/// Waits until no write is running and holds new ones back while the guard lives. Shutdown
/// aborts background tasks under it, so no radar process is killed in the middle of a write.
/// A task is only aborted where it waits, so what it saves right after a write is saved too.
pub(crate) async fn pause_writes() -> tokio::sync::RwLockWriteGuard<'static, ()> {
    WRITES.write().await
}

/// Why a radar run gave no result. Callers decide with `downcast_ref`, which also sees through
/// added context, and never by searching the message.
#[derive(Debug)]
pub enum RadarError {
    Start {
        executable: PathBuf,
        source: std::io::Error,
    },
    TimedOut {
        seconds: u64,
    },
    Exit {
        status: ExitStatus,
        /// The upstream HTTP status, when radar reported one. Good for telling a person why.
        http_status: Option<u16>,
        /// Whether `http_status` is proven: radar sent it in an envelope that answers this very
        /// call. A status read from text, as with an older radar, is not.
        attested: bool,
        stderr: String,
    },
    InvalidJson(serde_json::Error),
}

impl RadarError {
    fn exit(status: ExitStatus, stderr: &str, nonce: &str) -> Self {
        let (http_status, attested, message) = match split_envelope(stderr, nonce) {
            Some((envelope, message)) => (envelope.http_status, true, message),
            // An older radar, or an envelope that did not arrive whole.
            None => (reported_http_status(stderr), false, stderr.trim()),
        };
        Self::Exit {
            status,
            http_status,
            attested,
            stderr: message.to_string(),
        }
    }

    /// For a failed write of a single request: whether it surely changed nothing. Radar never
    /// ran, or proved that the upstream refused the request. After a timeout, a kill, a 5xx, a
    /// 4xx that leaves it open (408, 409) or a status found only in text, nobody knows.
    pub fn is_refused(err: &anyhow::Error) -> bool {
        matches!(
            err.downcast_ref(),
            Some(
                Self::Start { .. }
                    | Self::Exit {
                        http_status: Some(400 | 401 | 403 | 404 | 405 | 413 | 415 | 422 | 429),
                        attested: true,
                        ..
                    }
            )
        )
    }

    /// Whether radar gave up because the upstream answered 429. Only to stop asking; it proves
    /// nothing about a write.
    pub fn is_rate_limited(err: &anyhow::Error) -> bool {
        matches!(
            err.downcast_ref(),
            Some(Self::Exit {
                http_status: Some(429),
                ..
            })
        )
    }
}

/// Static class of a failed radar call. An HTTP status is shown only when radar proved it in
/// its envelope for this very call; otherwise it stays unknown, never guessed from text.
fn classify_radar(err: &anyhow::Error, shape_error: bool) -> anyhow::Error {
    use crate::output::{Classified, ErrorClass, Stage};
    let (class, stage, http_status) = if shape_error {
        (ErrorClass::Validation, Stage::ResponseValidation, None)
    } else {
        match err.downcast_ref::<RadarError>() {
            Some(RadarError::Start { .. }) => {
                (ErrorClass::InvalidConfig, Stage::LocalPreflight, None)
            }
            Some(RadarError::TimedOut { .. }) => (ErrorClass::Timeout, Stage::CommStarted, None),
            Some(RadarError::InvalidJson(_)) => {
                (ErrorClass::Parse, Stage::ResponseValidation, None)
            }
            Some(RadarError::Exit {
                http_status: Some(code),
                attested: true,
                ..
            }) => (
                ErrorClass::from_http(*code).unwrap_or(ErrorClass::HttpOther),
                Stage::HttpResult,
                Some(*code),
            ),
            Some(RadarError::Exit { .. }) => (ErrorClass::Transport, Stage::CommStarted, None),
            None => (ErrorClass::Unknown, Stage::CommStarted, None),
        }
    };
    anyhow::Error::new(Classified {
        class,
        stage,
        http_status,
        message: String::new(),
    })
}

impl std::fmt::Display for RadarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Start { executable, .. } => {
                write!(f, "Cannot start radar executable {}", executable.display())
            }
            Self::TimedOut { seconds } => {
                write!(f, "Radar command timed out after {seconds} seconds")
            }
            Self::Exit { status, stderr, .. } => write!(f, "Radar exited with {status}: {stderr}"),
            Self::InvalidJson(_) => f.write_str("Radar returned invalid JSON"),
        }
    }
}

impl std::error::Error for RadarError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Start { source, .. } => Some(source),
            Self::InvalidJson(source) => Some(source),
            Self::TimedOut { .. } | Self::Exit { .. } => None,
        }
    }
}

/// Radar repeats the value of this variable in its error envelope. An upstream that is quoted in
/// an error, or a radar that predates the envelope, cannot.
const ERROR_NONCE_ENV: &str = "RADAR_ERROR_NONCE";

fn error_nonce() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|e| anyhow::anyhow!("Cannot create a radar call id: {e}"))?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

/// What radar says about a failed `--json` command in the last line of stderr.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ErrorEnvelope {
    #[serde(rename = "message")]
    _message: String,
    // Without this a missing field would read as "no status".
    #[serde(deserialize_with = "Option::deserialize")]
    http_status: Option<u16>,
    nonce: String,
}

/// Splits radar's envelope for this call from the text for people.
fn split_envelope<'a>(stderr: &'a str, nonce: &str) -> Option<(ErrorEnvelope, &'a str)> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Line {
        radar_error: ErrorEnvelope,
    }
    let stderr = stderr.trim();
    let (message, last) = stderr.rsplit_once('\n').unwrap_or(("", stderr));
    let line: Line = serde_json::from_str(last).ok()?;
    (line.radar_error.nonce == nonce).then(|| (line.radar_error, message.trim()))
}

/// The status of radar's own `<service> HTTP <status>` error (its `HttpStatusError`), read only
/// where radar prints an error: after `Error: ` or as an entry of the `Caused by:` list. Digits
/// in URLs, issue keys or a quoted response body are not a status.
fn reported_http_status(stderr: &str) -> Option<u16> {
    let mut causes = false;
    stderr.lines().find_map(|line| {
        if line == "Caused by:" {
            causes = true;
            return None;
        }
        let message = match line.strip_prefix("Error: ") {
            Some(message) => message,
            None if causes => {
                let entry = line.strip_prefix("    ")?.trim_start();
                entry
                    .split_once(": ")
                    .filter(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    .map_or(entry, |(_, message)| message)
            }
            None => return None,
        };
        let (service, rest) = message.split_once(" HTTP ")?;
        if !service
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ')
        {
            return None;
        }
        let code = rest.get(..3)?;
        let ends = !rest[3..].starts_with(|c: char| c.is_ascii_alphanumeric());
        (ends && code.bytes().all(|b| b.is_ascii_digit())).then(|| code.parse().ok())?
    })
}

pub enum ReadRequest<'a> {
    JiraIssue {
        key: &'a str,
    },
    JiraIssueFields {
        key: &'a str,
        extra_fields: &'a [String],
    },
    JiraDevelopmentPreview {
        parent: &'a str,
        summary: &'a str,
        description: &'a str,
        issue_type: &'a str,
        fields: &'a serde_json::Map<String, Value>,
    },
    ConfluencePage {
        id: &'a str,
    },
    BitbucketDiff {
        project: &'a str,
        repo: &'a str,
        pr: u64,
    },
    BitbucketPr {
        project: &'a str,
        repo: &'a str,
        pr: u64,
    },
    /// Bitbucket's own merge pre-check (`canMerge`, `conflicted`, `vetoes`). Read-only.
    BitbucketMergeStatus {
        project: &'a str,
        repo: &'a str,
        pr: u64,
    },
    BitbucketActivities {
        project: &'a str,
        repo: &'a str,
        pr: u64,
    },
    /// Fresh fully paged activities, only for the exact automatic gate.
    BitbucketCompleteActivities {
        project: &'a str,
        repo: &'a str,
        pr: u64,
    },
    BitbucketBuilds {
        commit: &'a str,
    },
    /// Every build of a commit, all pages (radar `bb builds --all`): one complete
    /// list or an error.
    BitbucketBuildsAll {
        commit: &'a str,
    },
    /// The one branch whose name is exactly `branch`, all pages searched
    /// (radar `bb branches --exact`).
    BitbucketBranchExact {
        project: &'a str,
        repo: &'a str,
        branch: &'a str,
    },
    JiraSearch {
        jql: &'a str,
        fields: &'a str,
        limit: u32,
    },
    TempoWorklogs {
        from: &'a str,
        to: &'a str,
    },
    /// Bitbucket commits linked to an issue (Jira development panel); empty dates = all.
    JiraCommits {
        key: &'a str,
        from: &'a str,
        to: &'a str,
    },
    /// Pull requests linked to an issue (Jira development panel), any state.
    JiraPrs {
        key: &'a str,
    },
    /// Live versions (service -> tag/branch) from the file shared with pist.
    LiveVersions,
    /// The user's PRs across repositories (radar `bb dashboard-prs`).
    BitbucketDashboardPrs {
        /// author, reviewer or participant.
        role: &'a str,
        limit: u32,
    },
    /// Quality gate of a SonarQube project, optionally of a branch.
    SonarStatus {
        project: &'a str,
        /// Empty = the project's main analysis.
        branch: &'a str,
    },
    /// Any radar command that `radar capabilities` lists as `read`; the caller
    /// must check that first (see [`check_read_command`]).
    Raw {
        argv: &'a [String],
    },
    /// Branches of a repository whose name contains `filter`.
    BitbucketBranches {
        project: &'a str,
        repo: &'a str,
        filter: &'a str,
    },
    /// Branches matching `filter`, most recently changed first (radar >= 0.9 `--order-by`).
    BitbucketBranchesByChange {
        project: &'a str,
        repo: &'a str,
        filter: &'a str,
    },
    /// Newest commits reachable from a branch.
    BitbucketCommits {
        project: &'a str,
        repo: &'a str,
        reference: &'a str,
        limit: u32,
    },
    /// Transitions available on an issue now.
    JiraTransitions {
        key: &'a str,
    },
    /// Status changes of an issue (radar `jira status-history`).
    JiraStatusHistory {
        key: &'a str,
    },
    /// Graylog relative search (radar `graylog search`).
    GraylogSearch {
        /// radar Graylog environment; empty uses radar's default.
        environment: &'a str,
        query: &'a str,
        range_seconds: u32,
        limit: u32,
        /// Empty searches every stream the token can read.
        stream_id: &'a str,
    },
    /// Local digest of the explicitly selected configured Graylog API source.
    GraylogSourceId {
        environment: &'a str,
    },
    /// Graylog absolute search (radar `graylog search --from --to`).
    GraylogSearchAbsolute {
        environment: &'a str,
        query: &'a str,
        /// ISO 8601 UTC timestamps.
        from: &'a str,
        to: &'a str,
        limit: u32,
        stream_id: &'a str,
        provenance: bool,
    },
    /// Jenkins job or folder with its last builds (read-only; empty job = root).
    JenkinsJob {
        job: &'a str,
    },
    /// Exact numbered build (never a symbolic "lastBuild").
    JenkinsBuild {
        job: &'a str,
        build: u64,
    },
    /// Last lines of a Jenkins build's console output.
    JenkinsLog {
        job: &'a str,
        /// Build number.
        build: u64,
        lines: u32,
    },
}

/// Radar commands that change external systems.
pub enum WriteRequest<'a> {
    TempoWorklogAdd {
        observe_only: bool,
        exact_context: &'a str,
        exact_token: &'a str,
        issue: &'a str,
        date: &'a str,
        start: &'a str,
        minutes: u32,
        comment: &'a str,
        attributes: &'a [(String, String)],
        idempotency_key: &'a str,
    },
    JiraWorklogAdd {
        exact_context: &'a str,
        exact_token: &'a str,
        issue: &'a str,
        date: &'a str,
        start: &'a str,
        utc_offset: &'a str,
        minutes: u32,
        comment: &'a str,
    },
    /// A PR comment, optionally on a line of the diff.
    BitbucketComment {
        project: &'a str,
        repo: &'a str,
        pr: u64,
        text: &'a str,
        /// Empty = general comment.
        path: &'a str,
        line: u32,
        /// ADDED, REMOVED or CONTEXT (with `line`).
        line_type: &'a str,
    },
    /// Exact checked approve (Radar independently checks the live PR and token actor).
    BitbucketApproveChecked {
        project: &'a str,
        repo: &'a str,
        pr: u64,
        user_slug: &'a str,
        source: &'a str,
        target: &'a str,
        from: &'a str,
        to: &'a str,
        manual: bool,
        preview: bool,
    },
    /// Moves an issue through a workflow transition, optionally setting fields.
    JiraTransition {
        key: &'a str,
        transition_id: &'a str,
        fields: Option<&'a Value>,
    },
    /// Adds a comment to an issue (radar `jira comment`).
    JiraComment { key: &'a str, text: &'a str },
    /// Creates a sub-task under `parent` (radar `jira create --parent`).
    JiraCreateSubtask {
        project: &'a str,
        parent: &'a str,
        summary: &'a str,
        description: &'a str,
        issue_type: &'a str,
    },
    /// Writes one entry of the local live-versions file shared with pist;
    /// an empty reference removes the service.
    LiveSet {
        service: &'a str,
        reference: &'a str,
    },
}

/// Exit code radar uses for "checks failed, report on stdout" (approve, release-check).
const NO_GO_EXIT_CODE: i32 = 2;

/// Flags ted passes itself; a workflow may not override them.
const GLOBAL_FLAGS: &[&str] = &["--json", "--fresh", "--no-daemon", "--profile"];

/// `radar capabilities` schema ted understands.
pub const CAPABILITIES_SCHEMA_VERSION: u64 = 1;

/// A note when a radar `jira search` result is known to be incomplete
/// (newer radar reports `complete`; older radar says nothing).
pub fn incomplete_search(data: &Value) -> Option<String> {
    if data["complete"].as_bool() != Some(false) {
        return None;
    }
    let returned = data["issues"].as_array().map_or(0, Vec::len);
    let total = data["total"]
        .as_u64()
        .map_or_else(|| "?".to_string(), |t| t.to_string());
    Some(match data["error"].as_str() {
        Some(e) => format!("Jira search returned {returned} of {total} issues (page error: {e})"),
        None => {
            format!("Jira search returned {returned} of {total} issues; the list is incomplete")
        }
    })
}

/// Rules for previously misclassified legacy Radar commands, not a second
/// capability inventory. Older companions advertised these exact mutators as
/// read-only. Never admit them through the generic read bridge, including the
/// actual Bitbucket CLI alias. Direct approved domain operations are separate.
fn deny_legacy_false_read(argv: &[String]) -> Result<()> {
    let words: Vec<_> = argv.iter().map(String::as_str).collect();
    let denied = match words.as_slice() {
        ["bb" | "bitbucket", "review-status", ..] => Some("bb review-status"),
        ["confluence", "pull", ..] => Some("confluence pull"),
        ["confluence", "sync", ..] => Some("confluence sync"),
        ["confluence", "graph", "build", ..] => Some("confluence graph build"),
        ["payload", "store", ..] => Some("payload store"),
        _ => None,
    };
    if let Some(command) = denied {
        bail!(
            "radar `{command}` is not read-only (legacy capability false-read); generic reads refused"
        );
    }
    Ok(())
}

/// Checks `argv` against a `radar capabilities` document: the command must
/// exist, be classified `read`, and every `--option` must be one it accepts.
/// Returns the command path.
pub fn check_read_command(capabilities: &Value, argv: &[String]) -> Result<String> {
    deny_legacy_false_read(argv)?;
    if capabilities["schema"] != "radar.capabilities" {
        bail!("radar does not report capabilities; update radar");
    }
    let version = capabilities["schema_version"].as_u64().unwrap_or(0);
    if version != CAPABILITIES_SCHEMA_VERSION {
        bail!("Unsupported radar capabilities schema version {version}");
    }
    let commands = capabilities["commands"]
        .as_array()
        .context("radar capabilities lists no commands")?;
    let command = commands
        .iter()
        .filter_map(|c| {
            let path = c["path"].as_str()?;
            let words: Vec<&str> = path.split(' ').collect();
            (argv.len() >= words.len() && argv.iter().zip(&words).all(|(a, w)| a == w))
                .then_some((words.len(), c))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, c)| c)
        .with_context(|| format!("radar has no command `{}`", argv.join(" ")))?;
    let path = command["path"].as_str().unwrap_or_default().to_string();
    if command["access"] != "read" {
        bail!(
            "radar `{path}` is not read-only ({}); workflows only run read commands",
            command["access"].as_str().unwrap_or("unknown")
        );
    }
    let options: Vec<&str> = command["options"]
        .as_array()
        .map(|o| o.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let skip = path.split(' ').count();
    for arg in &argv[skip..] {
        if let Some(name) = arg.strip_prefix("--") {
            let name = name.split_once('=').map_or(name, |(n, _)| n);
            if !options.contains(&name) {
                bail!("radar `{path}` has no option --{name}");
            }
        }
    }
    Ok(path)
}

pub struct RadarBridge<'a> {
    config: &'a RadarConfig,
    cwd: &'a Path,
    output: Option<&'a crate::output::OutputLog>,
}

impl<'a> RadarBridge<'a> {
    pub fn new(config: &'a RadarConfig, cwd: &'a Path) -> Self {
        Self {
            config,
            cwd,
            output: None,
        }
    }

    pub fn observed(mut self, output: Option<&'a crate::output::OutputLog>) -> Self {
        self.output = output;
        self
    }

    pub(crate) fn progress(
        &self,
        channel: crate::output::Channel,
        action: &'static str,
    ) -> Option<crate::output::Operation> {
        self.output.map(|log| log.start(channel, action, None))
    }

    /// `radar capabilities` of the configured radar.
    pub async fn capabilities(&self) -> Result<Value> {
        self.exec(vec!["capabilities".into()]).await
    }

    /// The active Radar profile is the source of truth for the Jenkins endpoint.
    /// The fixed local command does not resolve a token or send a network request.
    pub async fn jenkins_endpoint(&self) -> Result<String> {
        let result = self.exec(vec!["jenkins".into(), "endpoint".into()]).await?;
        result["url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from)
            .context("Radar Jenkins ana adresi bulunamadı")
    }

    pub async fn worklog_context(&self) -> Result<Value> {
        self.exec(vec!["jira".into(), "worklog-context".into()])
            .await
    }

    /// Dedicated fresh proof subprocess, no raw command adapter or write
    /// fallback. The immutable business payload is bounded stdin, not argv;
    /// neither response errors, arguments nor receipt details enter logs.
    pub(crate) async fn worklog_proof(
        &self,
        backend: &str,
        payload: &str,
        token: &str,
        id: Option<&str>,
    ) -> Result<crate::worklog::PositiveProof> {
        self.config.validate()?;
        anyhow::ensure!(
            payload.len() <= 32 * 1024
                && token.len() == 64
                && token.bytes().all(|b| b.is_ascii_hexdigit())
                && ((backend == "tempo" && id.is_none())
                    || (backend == "jira"
                        && id.is_some_and(|v| v
                            .parse::<u64>()
                            .is_ok_and(|n| n > 0 && n.to_string() == v)))),
            "Invalid exact worklog proof request"
        );
        let operation = self.progress(crate::output::Channel::Radar, "Worklog kanıtı okunuyor");
        let result = async {
            let mut command =
                crate::background_process::async_command(self.config.resolved_executable());
            command
                .args(["--json", "--fresh", "--no-daemon", backend, "worklog-proof"])
                .arg(format!("--token={token}"));
            if let Some(id) = id {
                command.arg(format!("--id={id}"));
            }
            let mut child = command
                .current_dir(self.cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| anyhow::anyhow!("Worklog proof unavailable"))?;
            let mut stdin = child
                .stdin
                .take()
                .context("Worklog proof stdin unavailable")?;
            let stdout = child
                .stdout
                .take()
                .context("Worklog proof stdout unavailable")?;
            let stderr = child
                .stderr
                .take()
                .context("Worklog proof stderr unavailable")?;
            let transfer = async {
                stdin.write_all(payload.as_bytes()).await?;
                stdin.shutdown().await?;
                drop(stdin);
                Ok::<_, std::io::Error>(())
            };
            let wait = async {
                tokio::try_join!(
                    transfer,
                    child.wait(),
                    read_limited(stdout, self.config.max_output_bytes.min(64 * 1024)),
                    read_limited(stderr, STDERR_LIMIT)
                )
            };
            let (_, status, stdout, _) = match timeout(
                Duration::from_secs(self.config.timeout_seconds.min(30)),
                wait,
            )
            .await
            {
                Ok(Ok(value)) => value,
                _ => {
                    let _ = child.kill().await;
                    bail!("Worklog proof timed out or exceeded I/O limits");
                }
            };
            anyhow::ensure!(
                status.success(),
                "Worklog proof unavailable or incompatible"
            );
            anyhow::ensure!(
                stdout.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{'),
                "Invalid worklog proof envelope"
            );
            serde_json::from_slice::<crate::worklog::PositiveProof>(&stdout)
                .map_err(|_| anyhow::anyhow!("Invalid worklog proof envelope"))
        }
        .await;
        if let Some(op) = operation {
            op.finish(
                if result.is_ok() {
                    crate::output::Status::Success
                } else {
                    crate::output::Status::Error
                },
                None,
            );
        }
        result
    }

    pub async fn read(&self, request: ReadRequest<'_>) -> Result<Value> {
        let args = request.args()?;
        self.exec_checked(args, &[], |data| request.validate_response(data))
            .await
    }

    /// Explicit one-shot CLI-only opt-in for the existing typed issue read.
    /// Never replaces the default read path and never falls back on error.
    #[cfg(feature = "direct-radar-read")]
    pub fn read_direct_cli_issue(
        &self,
        key: &str,
        settings_path: &Path,
        profile: &str,
        input_bytes: usize,
    ) -> Result<Value> {
        let request = ReadRequest::JiraIssue { key };
        let args = request.args()?;
        let (channel, action, build) = crate::output::radar_action(&args);
        let observation = self.output.map(|log| {
            log.start(channel, action, build)
                .network("radar.jira", action)
        });
        let result = direct_read::execute_cli(
            self.config,
            self.cwd,
            settings_path,
            profile,
            input_bytes,
            &request,
        );
        let (result, classification) = match result {
            Ok(data) => match request.validate_response(&data) {
                Ok(()) => (Ok(data), None),
                Err(error) => {
                    let classified = classify_radar(&error, true);
                    (Err(error), Some(classified))
                }
            },
            Err(error) => {
                let classified = error.classification();
                (Err(error.into()), Some(classified))
            }
        };
        if let Some(op) = observation {
            match classification {
                Some(classified) => op.finish_net::<()>(&Err(classified)),
                None => op.finish_net(&Ok::<_, anyhow::Error>(())),
            }
        }
        result
    }

    /// Runs a radar command that changes an external system. Callers must obtain
    /// the user's approval before calling this.
    pub async fn write(&self, request: WriteRequest<'_>) -> Result<Value> {
        let args = request.args()?;
        let _writing = WRITES.read().await;
        self.exec_checked(args, &[], |data| {
            if !data.is_object() {
                bail!("Radar returned an invalid write result");
            }
            Ok(())
        })
        .await
    }

    /// Radar's checked approve. Returns its report whether or not the PR was
    /// approved (`approved` = true/false); errors only when radar could not run
    /// the checks at all.
    pub(crate) async fn approve_checked(&self, request: WriteRequest<'_>) -> Result<Value> {
        if !matches!(request, WriteRequest::BitbucketApproveChecked { .. }) {
            bail!("approve_checked only runs a checked approve");
        }
        let args = request.args()?;
        let _writing = WRITES.read().await;
        self.exec_checked(args, &[NO_GO_EXIT_CODE], |data| {
            if !data.is_object() || !data["approved"].is_boolean() {
                bail!("Radar returned an invalid approve report");
            }
            Ok(())
        })
        .await
    }

    pub(crate) async fn confluence(
        &self,
        request: &crate::confluence::ConfluenceRequest,
        cfg: &crate::confluence::ConfluenceConfig,
    ) -> Result<Value> {
        let args = request.args(cfg)?;
        self.exec_checked(args, request.allowed_exit_codes(), |data| {
            request.validate_response(data)
        })
        .await
    }

    async fn exec(&self, args: Vec<String>) -> Result<Value> {
        self.exec_checked(args, &[], |_| Ok(())).await
    }

    /// Runs radar and validates the answer's shape before the operation is recorded: an
    /// answer of the wrong shape is an error in the Output panel, never a success.
    /// A listed non-zero exit code with JSON on stdout counts as a result.
    async fn exec_checked(
        &self,
        args: Vec<String>,
        ok_codes: &[i32],
        validate: impl FnOnce(&Value) -> Result<()>,
    ) -> Result<Value> {
        let (channel, action, build) = crate::output::radar_action(&args);
        let source = crate::output::radar_source(channel, action);
        let operation = self.output.map(|log| {
            let op = log.start(channel, action, build);
            match source {
                Some(source) => op.network(source, action),
                None => op,
            }
        });
        if let Some(op) = &operation {
            op.stage(crate::output::Stage::CommStarted);
        }
        let mut shape_error = false;
        let result = match self.exec_inner(args, ok_codes).await {
            Ok(data) => match validate(&data) {
                Ok(()) => Ok(data),
                Err(err) => {
                    shape_error = true;
                    Err(err)
                }
            },
            Err(err) => Err(err),
        };
        if let Some(op) = operation {
            if source.is_some() {
                match &result {
                    Ok(_) => op.finish_net(&Ok::<_, anyhow::Error>(())),
                    Err(err) => op.finish_net::<()>(&Err(classify_radar(err, shape_error))),
                }
                return result;
            }
            let detail = result.as_ref().err().map(|err| {
                if shape_error {
                    return "Radar cevabı beklenen biçimde değil";
                }
                match err.downcast_ref::<RadarError>() {
                    Some(RadarError::TimedOut { .. }) => "Radar zaman aşımı",
                    Some(RadarError::Start { .. }) => "Radar başlatılamadı",
                    Some(RadarError::InvalidJson(_)) => "Radar cevabı geçerli JSON değil",
                    Some(RadarError::Exit { .. }) => "Radar sıfır olmayan çıkış kodu",
                    None => "Radar işlem hatası",
                }
            });
            op.finish(
                if result.is_ok() {
                    crate::output::Status::Success
                } else {
                    crate::output::Status::Error
                },
                detail,
            );
        }
        result
    }

    async fn exec_inner(&self, args: Vec<String>, ok_codes: &[i32]) -> Result<Value> {
        self.config.validate()?;
        let mut command =
            crate::background_process::async_command(self.config.resolved_executable());
        command.arg("--json").arg("--fresh");
        if self.config.no_daemon {
            command.arg("--no-daemon");
        }
        let nonce = error_nonce()?;
        let mut child = command
            .args(args)
            .env(ERROR_NONCE_ENV, &nonce)
            .current_dir(self.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|source| RadarError::Start {
                executable: self.config.executable.clone(),
                source,
            })?;
        let stdout = child.stdout.take().context("Radar stdout is unavailable")?;
        let stderr = child.stderr.take().context("Radar stderr is unavailable")?;
        let wait = async {
            tokio::try_join!(
                child.wait(),
                read_limited(stdout, self.config.max_output_bytes),
                read_limited(stderr, STDERR_LIMIT)
            )
        };
        let result = timeout(Duration::from_secs(self.config.timeout_seconds), wait).await;
        let (status, stdout, stderr) = match result {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                let _ = child.kill().await;
                return Err(error).context("Failed to read radar output");
            }
            Err(_) => {
                let _ = child.kill().await;
                return Err(RadarError::TimedOut {
                    seconds: self.config.timeout_seconds,
                }
                .into());
            }
        };
        if !status.success() && !status.code().is_some_and(|code| ok_codes.contains(&code)) {
            return Err(RadarError::exit(status, &String::from_utf8_lossy(&stderr), &nonce).into());
        }
        serde_json::from_slice(&stdout).map_err(|err| RadarError::InvalidJson(err).into())
    }
}

impl ReadRequest<'_> {
    pub(crate) fn validate(&self) -> Result<()> {
        self.args().map(|_| ())
    }

    pub(crate) fn args(&self) -> Result<Vec<String>> {
        match self {
            Self::Raw { argv } => {
                if argv.is_empty() || argv.iter().any(|a| a.is_empty() || a.contains('\n')) {
                    bail!("Radar command must be non-empty single-line arguments");
                }
                if argv.iter().any(|a| GLOBAL_FLAGS.contains(&a.as_str())) {
                    bail!("Radar global flags are set by ted");
                }
                // Also enforce on resolved argv before a child process is spawned.
                deny_legacy_false_read(argv)?;
                Ok(argv.to_vec())
            }
            Self::JiraIssue { key } => {
                if !valid_issue_key(key) {
                    bail!("Invalid Jira issue key");
                }
                Ok(vec!["jira".into(), "view".into(), (*key).into()])
            }
            Self::JiraIssueFields { key, extra_fields } => {
                if !valid_issue_key(key)
                    || extra_fields.is_empty()
                    || extra_fields.iter().any(|field| {
                        field.is_empty()
                            || !field
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })
                {
                    bail!("Invalid Jira issue key or field IDs");
                }
                Ok(vec![
                    "jira".into(),
                    "view".into(),
                    "--extra-fields".into(),
                    extra_fields.join(","),
                    (*key).into(),
                ])
            }
            Self::JiraDevelopmentPreview {
                parent,
                summary,
                description,
                issue_type,
                fields,
            } => {
                if !valid_issue_key(parent)
                    || ![summary, description, issue_type].iter().all(|s| {
                        !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control)
                    })
                    || fields.len() > 30
                {
                    bail!("Invalid development preview request");
                }
                let encoded = serde_json::to_string(fields)?;
                if encoded.len() > 64 * 1024 {
                    bail!("Development preview fields too large");
                }
                let project = parent.split_once('-').expect("validated key").0;
                Ok(vec![
                    "jira".into(),
                    "create".into(),
                    "--dry-run".into(),
                    format!("--project={project}"),
                    format!("--parent={parent}"),
                    format!("--summary={summary}"),
                    format!("--description={description}"),
                    format!("--issue-type={issue_type}"),
                    format!("--fields={encoded}"),
                ])
            }
            Self::BitbucketBuilds { commit } => {
                crate::git_diff::validate_object_id(commit)?;
                Ok(vec!["bb".into(), "builds".into(), (*commit).into()])
            }
            Self::BitbucketBuildsAll { commit } => {
                crate::git_diff::validate_object_id(commit)?;
                Ok(vec![
                    "bb".into(),
                    "builds".into(),
                    "--all".into(),
                    (*commit).into(),
                ])
            }
            Self::BitbucketBranchExact {
                project,
                repo,
                branch,
            } => {
                if !valid_identifier(project) || !valid_identifier(repo) || !valid_ref(branch) {
                    bail!("Invalid Bitbucket project, repository or branch name");
                }
                Ok(vec![
                    "bb".into(),
                    "branches".into(),
                    "--project".into(),
                    (*project).into(),
                    "--repo".into(),
                    (*repo).into(),
                    "--exact".into(),
                    (*branch).into(),
                ])
            }
            Self::JiraSearch { jql, fields, limit } => {
                if jql.trim().is_empty() || jql.contains('\n') {
                    bail!("JQL must be a non-empty single line");
                }
                if fields.is_empty()
                    || !fields
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b',')
                    || !(1..=100).contains(limit)
                {
                    bail!("Invalid Jira search fields or limit");
                }
                Ok(vec![
                    "jira".into(),
                    "search".into(),
                    "--jql".into(),
                    (*jql).into(),
                    "--limit".into(),
                    limit.to_string(),
                    "--fields".into(),
                    (*fields).into(),
                ])
            }
            Self::JiraCommits { key, from, to } => {
                let date_ok = |d: &str| d.is_empty() || valid_date(d);
                if !valid_issue_key(key) || !date_ok(from) || !date_ok(to) {
                    bail!("Invalid issue key or date");
                }
                let mut args = vec!["jira".into(), "commits".into()];
                for (flag, value) in [("--from", from), ("--to", to)] {
                    if !value.is_empty() {
                        args.push(flag.into());
                        args.push((*value).into());
                    }
                }
                args.push((*key).into());
                Ok(args)
            }
            Self::JiraPrs { key } => {
                if !valid_issue_key(key) {
                    bail!("Invalid issue key");
                }
                Ok(vec!["jira".into(), "prs".into(), (*key).into()])
            }
            Self::LiveVersions => Ok(vec!["live".into()]),
            Self::JenkinsJob { job } => {
                if !valid_jenkins_job(job, true) {
                    bail!("Invalid Jenkins job name");
                }
                let mut args = vec!["jenkins".into(), "job".into()];
                if !job.is_empty() {
                    args.push("--job".into());
                    args.push((*job).into());
                }
                Ok(args)
            }
            Self::JenkinsBuild { job, build } => {
                if !valid_jenkins_job(job, false) || *build == 0 {
                    bail!("Invalid Jenkins job or build number");
                }
                Ok(vec![
                    "jenkins".into(),
                    "build".into(),
                    "--job".into(),
                    (*job).into(),
                    "--build".into(),
                    build.to_string(),
                    "--summary".into(),
                ])
            }
            Self::JenkinsLog { job, build, lines } => {
                if !valid_jenkins_job(job, false) || !(1..=2_000_000).contains(lines) {
                    bail!("Invalid Jenkins job name or line count");
                }
                Ok(vec![
                    "jenkins".into(),
                    "log".into(),
                    "--job".into(),
                    (*job).into(),
                    "--build".into(),
                    build.to_string(),
                    "--lines".into(),
                    lines.to_string(),
                ])
            }
            Self::BitbucketBranches {
                project,
                repo,
                filter,
            } => {
                if !valid_identifier(project) || !valid_identifier(repo) || !valid_ref(filter) {
                    bail!("Invalid Bitbucket project, repository or branch filter");
                }
                Ok(vec![
                    "bb".into(),
                    "branches".into(),
                    "--project".into(),
                    (*project).into(),
                    "--repo".into(),
                    (*repo).into(),
                    "--filter".into(),
                    (*filter).into(),
                    "--limit".into(),
                    "100".into(),
                ])
            }
            Self::BitbucketBranchesByChange {
                project,
                repo,
                filter,
            } => {
                if !valid_identifier(project) || !valid_identifier(repo) || !valid_ref(filter) {
                    bail!("Invalid Bitbucket project, repository or branch filter");
                }
                Ok(vec![
                    "bb".into(),
                    "branches".into(),
                    "--project".into(),
                    (*project).into(),
                    "--repo".into(),
                    (*repo).into(),
                    "--filter".into(),
                    (*filter).into(),
                    "--order-by".into(),
                    "modification".into(),
                    "--limit".into(),
                    "100".into(),
                ])
            }
            Self::BitbucketCommits {
                project,
                repo,
                reference,
                limit,
            } => {
                if !valid_identifier(project)
                    || !valid_identifier(repo)
                    || !valid_ref(reference)
                    || !(1..=100).contains(limit)
                {
                    bail!("Invalid Bitbucket project, repository, branch or limit");
                }
                Ok(vec![
                    "bb".into(),
                    "commits".into(),
                    "--project".into(),
                    (*project).into(),
                    "--repo".into(),
                    (*repo).into(),
                    "--ref".into(),
                    (*reference).into(),
                    "--limit".into(),
                    limit.to_string(),
                ])
            }
            Self::JiraTransitions { key } => {
                if !valid_issue_key(key) {
                    bail!("Invalid Jira issue key");
                }
                Ok(vec!["jira".into(), "transitions".into(), (*key).into()])
            }
            Self::JiraStatusHistory { key } => {
                if !valid_issue_key(key) {
                    bail!("Invalid Jira issue key");
                }
                Ok(vec!["jira".into(), "status-history".into(), (*key).into()])
            }
            Self::BitbucketDashboardPrs { role, limit } => {
                if !matches!(*role, "author" | "reviewer" | "participant")
                    || !(1..=100).contains(limit)
                {
                    bail!("Invalid PR role or limit");
                }
                Ok(vec![
                    "bb".into(),
                    "dashboard-prs".into(),
                    "--role".into(),
                    (*role).into(),
                    "--limit".into(),
                    limit.to_string(),
                ])
            }
            Self::SonarStatus { project, branch } => {
                if !valid_sonar_key(project) {
                    bail!("Invalid SonarQube project key");
                }
                let mut args = vec![
                    "sonar".into(),
                    "status".into(),
                    "--project".into(),
                    (*project).into(),
                ];
                if !branch.is_empty() {
                    if !valid_ref(branch) {
                        bail!("Invalid branch name");
                    }
                    args.push("--branch".into());
                    args.push((*branch).into());
                }
                Ok(args)
            }
            Self::GraylogSearch {
                environment,
                query,
                range_seconds,
                limit,
                stream_id,
            } => {
                if query.trim().is_empty() || query.len() > 4000 || query.contains(['\n', '\r']) {
                    bail!("Graylog query must be a non-empty single line");
                }
                if !(1..=crate::trace::MAX_RANGE_SECONDS).contains(range_seconds)
                    || !(1..=300).contains(limit)
                {
                    bail!("Invalid Graylog range or limit");
                }
                let mut args = Vec::new();
                if !environment.is_empty() {
                    if !crate::trace::valid_token(environment) {
                        bail!("Invalid Graylog environment");
                    }
                    args.push("--graylog-environment".into());
                    args.push((*environment).into());
                }
                args.extend([
                    "graylog".into(),
                    "search".into(),
                    format!("--query={query}"),
                    "--range".into(),
                    range_seconds.to_string(),
                    "--limit".into(),
                    limit.to_string(),
                ]);
                if !stream_id.is_empty() {
                    if !crate::trace::valid_token(stream_id) {
                        bail!("Invalid Graylog stream id");
                    }
                    args.push("--stream-id".into());
                    args.push((*stream_id).into());
                }
                Ok(args)
            }
            Self::GraylogSourceId { environment } => {
                if !crate::trace::valid_token(environment) {
                    bail!("Explicit Graylog environment required");
                }
                Ok(vec![
                    "--graylog-environment".into(),
                    (*environment).into(),
                    "graylog".into(),
                    "source-id".into(),
                ])
            }
            Self::GraylogSearchAbsolute {
                environment,
                query,
                from,
                to,
                limit,
                stream_id,
                provenance,
            } => {
                if query.trim().is_empty() || query.len() > 4000 || query.contains(['\n', '\r']) {
                    bail!("Graylog query must be a non-empty single line");
                }
                if !(1..=300).contains(limit) || !valid_timestamp(from) || !valid_timestamp(to) {
                    bail!("Invalid Graylog range or limit");
                }
                let mut args = Vec::new();
                if !environment.is_empty() {
                    if !crate::trace::valid_token(environment) {
                        bail!("Invalid Graylog environment");
                    }
                    args.push("--graylog-environment".into());
                    args.push((*environment).into());
                }
                args.extend([
                    "graylog".into(),
                    "search".into(),
                    format!("--query={query}"),
                    "--from".into(),
                    (*from).into(),
                    "--to".into(),
                    (*to).into(),
                    "--limit".into(),
                    limit.to_string(),
                ]);
                if !stream_id.is_empty() {
                    if !crate::trace::valid_token(stream_id) {
                        bail!("Invalid Graylog stream id");
                    }
                    args.push("--stream-id".into());
                    args.push((*stream_id).into());
                }
                if *provenance {
                    if environment.is_empty() || stream_id.is_empty() {
                        bail!("Graylog provenance requires explicit scope");
                    }
                    args.push("--provenance".into());
                }
                Ok(args)
            }
            Self::TempoWorklogs { from, to } => {
                if !valid_date(from) || !valid_date(to) {
                    bail!("Dates must use YYYY-MM-DD");
                }
                Ok(vec![
                    "tempo".into(),
                    "worklogs".into(),
                    "--from".into(),
                    (*from).into(),
                    "--to".into(),
                    (*to).into(),
                ])
            }
            Self::ConfluencePage { id } => {
                if id.is_empty()
                    || !id.bytes().all(|b| b.is_ascii_digit())
                    || !id.bytes().any(|b| b != b'0')
                {
                    bail!("Invalid Confluence page ID");
                }
                Ok(vec!["confluence".into(), "read".into(), (*id).into()])
            }
            Self::BitbucketDiff { project, repo, pr }
            | Self::BitbucketPr { project, repo, pr }
            | Self::BitbucketMergeStatus { project, repo, pr }
            | Self::BitbucketActivities { project, repo, pr }
            | Self::BitbucketCompleteActivities { project, repo, pr } => {
                if !valid_identifier(project) || !valid_identifier(repo) || *pr == 0 {
                    bail!("Invalid Bitbucket project, repository, or PR number");
                }
                let operation = match self {
                    Self::BitbucketDiff { .. } => "diff",
                    Self::BitbucketPr { .. } => "view-pr",
                    Self::BitbucketMergeStatus { .. } => "merge-status",
                    Self::BitbucketActivities { .. } | Self::BitbucketCompleteActivities { .. } => {
                        "pr-comments"
                    }
                    _ => unreachable!(),
                };
                let mut args = vec![
                    "bb".into(),
                    operation.into(),
                    "--project".into(),
                    (*project).into(),
                    "--repo".into(),
                    (*repo).into(),
                    "--pr".into(),
                    pr.to_string(),
                ];
                if matches!(self, Self::BitbucketCompleteActivities { .. }) {
                    args.push("--complete".into());
                }
                Ok(args)
            }
        }
    }

    fn validate_response(&self, data: &Value) -> Result<()> {
        match self {
            Self::Raw { .. } => {
                if !data.is_object() && !data.is_array() {
                    bail!("Radar returned an invalid result");
                }
            }
            Self::JiraIssue { key } | Self::JiraIssueFields { key, .. } => {
                if data["key"].as_str() != Some(*key) || !data["fields"].is_object() {
                    bail!("Radar returned an invalid or mismatched Jira issue");
                }
            }
            Self::JiraDevelopmentPreview { .. } => {
                if data["dry_run"] != true
                    || !data["body"].is_object()
                    || !data["check"].is_object()
                {
                    bail!("Radar returned an invalid development preview");
                }
            }
            Self::ConfluencePage { id } => {
                if data["id"].as_str() != Some(*id) || !data["body"]["storage"]["value"].is_string()
                {
                    bail!("Radar returned an invalid or mismatched Confluence page");
                }
            }
            Self::BitbucketDiff { .. } => {
                if !data["diffs"].is_array() {
                    bail!("Radar returned an invalid Bitbucket diff");
                }
            }
            Self::BitbucketPr { pr, .. } => {
                if data["pull_request"]["id"].as_u64() != Some(*pr) || !data["changes"].is_array() {
                    bail!("Radar returned an invalid or mismatched Bitbucket PR");
                }
            }
            Self::BitbucketMergeStatus { .. } => {
                if !data["canMerge"].is_boolean() || !data["conflicted"].is_boolean() {
                    bail!("Radar returned an invalid Bitbucket merge status; update Radar");
                }
            }
            Self::BitbucketCompleteActivities { .. } => {
                if data["exact_complete"] != true || !data["activities"].is_array() {
                    bail!("Radar returned incomplete exact Bitbucket activities");
                }
            }
            Self::BitbucketActivities { .. } => {
                if !data["activities"].is_array() {
                    bail!("Radar returned invalid Bitbucket PR activities");
                }
            }
            Self::BitbucketBuildsAll { .. } | Self::BitbucketBranchExact { .. } => {
                if !data["values"].is_array()
                    || data["isLastPage"] != true
                    || data["start"].as_u64() != Some(0)
                    || data["size"].as_u64()
                        != Some(data["values"].as_array().map_or(0, |v| v.len() as u64))
                {
                    bail!("Radar returned an incomplete list; update Radar");
                }
            }
            Self::BitbucketBuilds { .. } => {
                if !data["values"].is_array() {
                    bail!("Radar returned invalid Bitbucket build status");
                }
            }
            Self::JiraSearch { .. } => {
                if !data["issues"].is_array() {
                    bail!("Radar returned an invalid Jira search result");
                }
            }
            Self::TempoWorklogs { .. } => {
                if !data["worklogs"].is_array() {
                    bail!("Radar returned invalid Tempo worklogs");
                }
            }
            Self::JiraCommits { key, .. } => {
                if data["issue"] != *key || !data["commits"].is_array() {
                    bail!("Radar returned invalid Jira commits");
                }
            }
            Self::JiraPrs { key } => {
                if data["issue"] != *key || !data["pull_requests"].is_array() {
                    bail!("Radar returned invalid Jira pull requests");
                }
            }
            Self::BitbucketDashboardPrs { .. } => {
                if !data["values"].is_array() {
                    bail!("Radar returned an invalid PR list");
                }
            }
            Self::SonarStatus { .. } => {
                if !data.is_object() {
                    bail!("Radar returned an invalid SonarQube status");
                }
            }
            Self::GraylogSourceId { .. } => {
                if data["version"] != 2
                    || !data["source_id"]
                        .as_str()
                        .is_some_and(crate::analyzer::valid_provenance_digest)
                    || data.get("_radar_cache").is_some()
                    || data.get("_error").is_some()
                {
                    bail!("Radar source identity unavailable");
                }
            }
            Self::GraylogSearch { .. } | Self::GraylogSearchAbsolute { .. } => {
                if !data["messages"].is_array() {
                    bail!("Radar returned an invalid Graylog search result");
                }
            }
            Self::BitbucketBranches { .. }
            | Self::BitbucketBranchesByChange { .. }
            | Self::BitbucketCommits { .. } => {
                if !data["values"].is_array() {
                    bail!("Radar returned an invalid Bitbucket list");
                }
            }
            Self::JiraTransitions { .. } => {
                if !data["transitions"].is_array() {
                    bail!("Radar returned invalid Jira transitions");
                }
            }
            Self::JiraStatusHistory { key } => {
                if data["key"].as_str() != Some(*key)
                    || !data["last_id"].is_u64()
                    || !data["complete"].is_boolean()
                    || !data["changes"].is_array()
                {
                    bail!("Radar returned an invalid Jira status history");
                }
            }
            Self::JenkinsJob { .. } => {
                if !data.is_object() {
                    bail!("Radar returned an invalid Jenkins job");
                }
            }
            Self::JenkinsBuild { build, .. } => {
                if data["number"].as_u64() != Some(*build) || !data["building"].is_boolean() {
                    bail!("Radar returned an invalid Jenkins build");
                }
            }
            Self::JenkinsLog { .. } => {
                if !data["log"].is_string() {
                    bail!("Radar returned an invalid Jenkins log");
                }
            }
            Self::LiveVersions => {
                if !data["services"].is_object() {
                    bail!("Radar returned invalid live versions");
                }
            }
        }
        Ok(())
    }
}

impl WriteRequest<'_> {
    pub(crate) fn validate(&self) -> Result<()> {
        self.args().map(|_| ())
    }
    pub(crate) fn args(&self) -> Result<Vec<String>> {
        match self {
            Self::BitbucketComment {
                project,
                repo,
                pr,
                text,
                path,
                line,
                line_type,
            } => {
                if !valid_identifier(project) || !valid_identifier(repo) || *pr == 0 {
                    bail!("Invalid Bitbucket project, repository, or PR number");
                }
                if text.trim().is_empty() || text.len() > 30_000 {
                    bail!("Comment must not be empty");
                }
                let mut args = vec![
                    "bb".into(),
                    "comment-pr".into(),
                    "--project".into(),
                    (*project).into(),
                    "--repo".into(),
                    (*repo).into(),
                    "--pr".into(),
                    pr.to_string(),
                    format!("--text={text}"),
                ];
                if !path.is_empty() {
                    if path.starts_with('-') || path.contains("..") || path.contains('\n') {
                        bail!("Invalid file path");
                    }
                    args.push(format!("--path={path}"));
                    if *line > 0 {
                        if !matches!(*line_type, "ADDED" | "REMOVED" | "CONTEXT") {
                            bail!("Invalid line type");
                        }
                        args.extend([
                            "--line".into(),
                            line.to_string(),
                            "--line-type".into(),
                            (*line_type).into(),
                        ]);
                    }
                }
                Ok(args)
            }
            Self::BitbucketApproveChecked {
                project,
                repo,
                pr,
                user_slug,
                source,
                target,
                from,
                to,
                manual,
                preview,
            } => {
                let hash = |v: &str| {
                    matches!(v.len(), 40 | 64) && v.bytes().all(|b| b.is_ascii_hexdigit())
                };
                if !valid_identifier(project)
                    || !valid_identifier(repo)
                    || *pr == 0
                    || !valid_identifier(user_slug)
                    || !hash(source)
                    || !hash(target)
                    || from.is_empty()
                    || to.is_empty()
                    || from.len() > 1024
                    || to.len() > 1024
                    || from.chars().chain(to.chars()).any(char::is_control)
                {
                    bail!("Invalid exact Bitbucket approval identity");
                }
                let mut args = vec![
                    "bb".into(),
                    "approve".into(),
                    "--project".into(),
                    (*project).into(),
                    "--repo".into(),
                    (*repo).into(),
                    "--pr".into(),
                    pr.to_string(),
                    "--user-slug".into(),
                    (*user_slug).into(),
                    "--exact-mode".into(),
                    if *manual {
                        "manual".into()
                    } else {
                        "automatic".into()
                    },
                    "--expected-source".into(),
                    (*source).into(),
                    "--expected-target".into(),
                    (*target).into(),
                    format!("--expected-from={from}"),
                    format!("--expected-to={to}"),
                ];
                if *preview {
                    args.push("--dry-run".into());
                }
                Ok(args)
            }
            Self::JiraTransition {
                key,
                transition_id,
                fields,
            } => {
                if !valid_issue_key(key)
                    || transition_id.is_empty()
                    || !transition_id.bytes().all(|b| b.is_ascii_digit())
                {
                    bail!("Invalid Jira issue key or transition id");
                }
                let mut args = vec![
                    "jira".into(),
                    "transition".into(),
                    "--transition-id".into(),
                    (*transition_id).into(),
                ];
                if let Some(fields) = fields {
                    if !fields.is_object() {
                        bail!("Transition fields must be a JSON object");
                    }
                    args.push(format!("--fields={fields}"));
                }
                args.push((*key).into());
                Ok(args)
            }
            Self::JiraComment { key, text } => {
                if !valid_issue_key(key) || text.trim().is_empty() || text.len() > 30_000 {
                    bail!("Invalid Jira comment");
                }
                Ok(vec![
                    "jira".into(),
                    "comment".into(),
                    (*key).into(),
                    format!("--text={}", text.trim()),
                ])
            }
            Self::JiraCreateSubtask {
                project,
                parent,
                summary,
                description,
                issue_type,
            } => {
                if !valid_issue_key(parent)
                    || !parent.starts_with(&format!("{project}-"))
                    || summary.trim().is_empty()
                    || issue_type.trim().is_empty()
                {
                    bail!("Invalid sub-task request");
                }
                Ok(vec![
                    "jira".into(),
                    "create".into(),
                    "--project".into(),
                    (*project).into(),
                    "--summary".into(),
                    summary.trim().into(),
                    format!("--description={description}"),
                    "--issue-type".into(),
                    (*issue_type).into(),
                    "--parent".into(),
                    (*parent).into(),
                ])
            }
            Self::LiveSet { service, reference } => {
                if !valid_identifier(service) {
                    bail!("Invalid service name");
                }
                if reference.is_empty() {
                    return Ok(vec!["live".into(), "unset".into(), (*service).into()]);
                }
                if !valid_ref(reference) {
                    bail!("Invalid tag or branch name");
                }
                Ok(vec![
                    "live".into(),
                    "set".into(),
                    (*service).into(),
                    (*reference).into(),
                ])
            }
            Self::TempoWorklogAdd {
                observe_only,
                exact_context,
                exact_token,
                issue,
                date,
                start,
                minutes,
                comment,
                attributes,
                idempotency_key,
            } => {
                validate_worklog(issue, date, start, *minutes, comment)?;
                if idempotency_key.trim().is_empty() || idempotency_key.contains('\n') {
                    bail!("Idempotency key must be a non-empty single line");
                }
                let mut args = vec![
                    "tempo".into(),
                    "worklog-add".into(),
                    "--date".into(),
                    (*date).into(),
                    "--start".into(),
                    (*start).into(),
                    "--time".into(),
                    format!("{minutes}m"),
                    "--idempotency-key".into(),
                    (*idempotency_key).into(),
                ];
                if !comment.trim().is_empty() {
                    args.push("--comment".into());
                    args.push((*comment).into());
                }
                for (key, value) in attributes.iter() {
                    if key.is_empty()
                        || key.contains('=')
                        || value.is_empty()
                        || value.contains('\n')
                    {
                        bail!("Invalid Tempo attribute");
                    }
                    args.push("--attr".into());
                    args.push(format!("{key}={value}"));
                }
                args.extend([
                    "--exact-context".into(),
                    (*exact_context).into(),
                    "--exact-token".into(),
                    (*exact_token).into(),
                ]);
                if *observe_only {
                    args.push("--exact-observe-only".into());
                }
                args.push((*issue).into());
                Ok(args)
            }
            Self::JiraWorklogAdd {
                exact_context,
                exact_token,
                issue,
                date,
                start,
                utc_offset,
                minutes,
                comment,
            } => {
                validate_worklog(issue, date, start, *minutes, comment)?;
                let offset = utc_offset.as_bytes();
                if offset.len() != 6
                    || !matches!(offset[0], b'+' | b'-')
                    || offset[3] != b':'
                    || !offset[1..3]
                        .iter()
                        .chain(&offset[4..])
                        .all(u8::is_ascii_digit)
                {
                    bail!("UTC offset must use +HH:MM");
                }
                let mut args = vec![
                    "jira".into(),
                    "worklog-add".into(),
                    "--date".into(),
                    (*date).into(),
                    "--start".into(),
                    (*start).into(),
                    "--utc-offset".into(),
                    (*utc_offset).into(),
                    "--time".into(),
                    format!("{minutes}m"),
                ];
                if !comment.trim().is_empty() {
                    args.push("--comment".into());
                    args.push((*comment).into());
                }
                args.extend([
                    "--exact-context".into(),
                    (*exact_context).into(),
                    "--exact-token".into(),
                    (*exact_token).into(),
                ]);
                args.push((*issue).into());
                Ok(args)
            }
        }
    }
}

fn validate_worklog(
    issue: &str,
    date: &str,
    start: &str,
    minutes: u32,
    comment: &str,
) -> Result<()> {
    if !valid_issue_key(issue) || !valid_date(date) || !valid_clock(start) {
        bail!("Invalid worklog issue key, date or start time");
    }
    if !(1..=24 * 60).contains(&minutes) {
        bail!("Worklog minutes must be between 1 and 1440");
    }
    if comment.len() > 4000 {
        bail!("Worklog comment is too long");
    }
    Ok(())
}

/// `YYYY-MM-DDTHH:MM:SS(.fff)Z`, the form ted sends for absolute Graylog ranges.
pub(crate) fn valid_timestamp(value: &str) -> bool {
    value.len() >= 20
        && value.len() <= 30
        && value.ends_with('Z')
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'-' | b':' | b'T' | b'.' | b'Z'))
        && value.contains('T')
}

pub(crate) fn valid_date(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

pub(crate) fn valid_clock(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && value[0..2].parse::<u8>().is_ok_and(|h| h < 24)
        && value[3..5].parse::<u8>().is_ok_and(|m| m < 60)
}

/// `folder/job`; control characters, `..` and leading `-` are rejected.
fn valid_jenkins_job(job: &str, allow_empty: bool) -> bool {
    if job.is_empty() {
        return allow_empty;
    }
    !job.starts_with('-')
        && !job.chars().any(char::is_control)
        && job
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub(crate) fn valid_issue_key(key: &str) -> bool {
    let Some((project, number)) = key.split_once('-') else {
        return false;
    };
    project
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_uppercase())
        && project
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && number.bytes().any(|b| b != b'0')
}

/// A tag or branch name that git (and radar) accept as an argument.
fn valid_ref(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(['-', '/', '.'])
        && !value.contains("..")
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./".contains(c))
}

fn valid_sonar_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 400
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

pub(crate) fn valid_identifier(value: &str) -> bool {
    value
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !value.contains("..")
}

pub(crate) async fn read_limited(
    mut stream: impl AsyncRead + Unpin,
    limit: usize,
) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let n = stream.read(&mut buffer).await?;
        if n == 0 {
            return Ok(output);
        }
        if n > limit.saturating_sub(output.len()) {
            return Err(std::io::Error::other(format!(
                "Radar output exceeded {limit} bytes"
            )));
        }
        output.extend_from_slice(&buffer[..n]);
    }
}

/// A local fixture adapter, not a connection to radar.
pub struct MockRadar {
    response: Value,
}

impl MockRadar {
    pub fn from_json(text: &str) -> Result<Self> {
        Ok(Self {
            response: serde_json::from_str(text).context("Invalid mock radar JSON fixture")?,
        })
    }

    pub fn execute(&self, args: &[String]) -> Result<Value> {
        if args.is_empty() || args.iter().any(|arg| arg.is_empty()) {
            bail!("Mock radar requires non-empty command arguments");
        }
        Ok(self.response.clone())
    }
}

#[cfg(test)]
mod output_class_tests {
    use super::*;
    fn exit(http_status: Option<u16>, attested: bool) -> anyhow::Error {
        #[cfg(unix)]
        let status = std::os::unix::process::ExitStatusExt::from_raw(256);
        #[cfg(windows)]
        let status = std::os::windows::process::ExitStatusExt::from_raw(1);
        RadarError::Exit {
            status,
            http_status,
            attested,
            stderr: "secret body https://h/?k=v".into(),
        }
        .into()
    }
    fn class_of(e: &anyhow::Error) -> (crate::output::ErrorClass, Option<u16>) {
        let c = classify_radar(e, false);
        let c = c.downcast_ref::<crate::output::Classified>().unwrap();
        assert!(c.message.is_empty());
        (c.class, c.http_status)
    }
    #[test]
    fn only_an_attested_status_is_shown() {
        use crate::output::ErrorClass as E;
        assert_eq!(class_of(&exit(Some(403), true)), (E::Http403, Some(403)));
        assert_eq!(class_of(&exit(Some(503), true)), (E::Http5xx, Some(503)));
        assert_eq!(class_of(&exit(Some(403), false)), (E::Transport, None));
        assert_eq!(class_of(&exit(None, true)), (E::Transport, None));
        assert_eq!(
            class_of(&RadarError::TimedOut { seconds: 1 }.into()),
            (E::Timeout, None)
        );
        assert_eq!(class_of(&anyhow::anyhow!("other")), (E::Unknown, None));
        let shape = classify_radar(&exit(Some(403), true), true);
        assert_eq!(
            shape
                .downcast_ref::<crate::output::Classified>()
                .unwrap()
                .class,
            E::Validation
        );
    }
}

#[cfg(test)]
mod error_tests {
    use super::{RadarError, reported_http_status};

    fn failure(stderr: &str) -> anyhow::Error {
        #[cfg(windows)]
        let status = std::os::windows::process::ExitStatusExt::from_raw(1);
        #[cfg(unix)]
        let status = std::os::unix::process::ExitStatusExt::from_raw(1 << 8);
        RadarError::exit(status, stderr, "n1").into()
    }

    fn envelope(http_status: &str, nonce: &str) -> String {
        format!(
            r#"{{"radar_error":{{"message":"m","http_status":{http_status},"nonce":"{nonce}"}}}}"#
        )
    }

    #[test]
    fn the_envelope_of_this_call_decides_and_is_taken_off_the_text() {
        // It also wins over a different status in the text.
        let err = failure(&format!(
            "Error: Jira HTTP 500\n{}\r\n",
            envelope("404", "n1")
        ));
        let Some(RadarError::Exit {
            http_status,
            stderr,
            ..
        }) = err.downcast_ref()
        else {
            panic!("{err:?}");
        };
        assert_eq!(*http_status, Some(404));
        assert_eq!(stderr, "Error: Jira HTTP 500");
        assert!(RadarError::is_refused(&err));
        let err = failure(&format!("Error: Jira HTTP 404\n{}", envelope("null", "n1")));
        assert!(!RadarError::is_refused(&err));
    }

    #[test]
    fn only_a_status_that_rules_a_change_out_is_a_refusal() {
        for (status, refused) in [
            ("400", true),
            ("429", true),
            ("408", false),
            ("409", false),
            ("499", false),
            ("500", false),
            ("null", false),
        ] {
            let err = failure(&envelope(status, "n1"));
            assert_eq!(RadarError::is_refused(&err), refused, "{status}");
        }
    }

    #[test]
    fn without_this_calls_envelope_a_write_stays_unresolved() {
        let whole = envelope("404", "n1");
        for last in [
            // A radar without the envelope, alone or quoting an upstream that imitates one.
            String::new(),
            r#"{"radar_error":{"message":"m","http_status":404}}"#.into(),
            envelope("404", "another"),
            // Cut off, unknown or missing fields, wrong types, or not the last line.
            whole[..whole.len() - 1].into(),
            r#"{"radar_error":{"message":"m","http_status":404,"nonce":"n1","x":1}}"#.into(),
            r#"{"radar_error":{"message":"m","nonce":"n1"}}"#.into(),
            r#"{"radar_error":{"message":"m","http_status":"404","nonce":"n1"}}"#.into(),
            format!("{whole}\nmore"),
        ] {
            let err = failure(&format!("Error: Jira HTTP 404 Not Found: body\n{last}"));
            // The text still tells a person, but proves nothing.
            assert!(
                matches!(
                    err.downcast_ref(),
                    Some(RadarError::Exit {
                        http_status: Some(404),
                        attested: false,
                        ..
                    })
                ),
                "{last}"
            );
            assert!(!RadarError::is_refused(&err), "{last}");
        }
    }

    #[test]
    fn only_radars_own_error_line_gives_a_status() {
        for (stderr, status) in [
            (
                "Error: Jira HTTP 429 Too Many Requests: slow down",
                Some(429),
            ),
            ("Error: Jira HTTP 404", Some(404)),
            (
                "Error: Commit listesi alınamadı\n\nCaused by:\n    Bitbucket Raw HTTP 403 Forbidden",
                Some(403),
            ),
            (
                "Error: a\n\nCaused by:\n    0: b\n    1: Jira HTTP 429 Too Many Requests",
                Some(429),
            ),
            ("warning: retrying\nError: Jira HTTP 500 oops", Some(500)),
            ("Error: DEMO-429 bulunamadı", None),
            ("Error: https://jira.example/HTTP 429", None),
            ("Error: Jira HTTP 4290", None),
            ("Jira HTTP 429 in some log line", None),
            ("Error: body: \"Jira HTTP 429\"", None),
            ("", None),
        ] {
            assert_eq!(reported_http_status(stderr), status, "{stderr}");
        }
    }
}

// Fixture-only direct read evaluation. Production always uses RadarBridge.
#[cfg(test)]
mod fixture_pilot;

// Only the explicit one-shot CLI owner reaches this opt-in direct lane.
#[cfg(feature = "direct-radar-read")]
mod direct_read;
