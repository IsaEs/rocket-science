//! Read-only inventory over existing TED-owned metadata. No provider process,
//! transcripts, prompts, output/log files, remote services or cwd inspection.
//! Records describe the last saved evidence, never live process or Git state.
use crate::{agent_run, analysis_work::AnalysisStage, review_task, work, workflow_run, workspace};
use anyhow::{Result, bail};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use clap::ValueEnum;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{ErrorKind, Read},
    path::Path,
};

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 1024;
const MAX_SCAN_ROWS: usize = 3000;
pub const DEFAULT_LIMIT: usize = 100;
pub const MAX_LIMIT: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum RecordKind {
    WorkspaceSession,
    ReviewTask,
    LegacyRun,
    WorkflowContext,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Request {
    pub issue: Option<String>,
    pub kind: Option<RecordKind>,
    pub limit: usize,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            issue: None,
            kind: None,
            limit: DEFAULT_LIMIT,
        }
    }
}

impl Request {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_LIMIT).contains(&self.limit) {
            bail!("inventory limit must be 1-{MAX_LIMIT}");
        }
        if self
            .issue
            .as_deref()
            .is_some_and(|key| !crate::radar_bridge::valid_issue_key(key) || key.len() > 100)
        {
            bail!("Invalid exact Jira issue key");
        }
        Ok(())
    }

    fn includes(&self, kind: RecordKind) -> bool {
        self.kind.is_none_or(|k| k == kind)
            && (self.issue.is_none()
                || matches!(kind, RecordKind::WorkspaceSession | RecordKind::LegacyRun))
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Analysis,
    Development,
    Reviewer,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TerminalTarget {
    Workspace { issue: String, record_id: String },
    Review { run_id: String },
}

#[derive(Debug, Serialize)]
struct PackageRef {
    id: String,
    title: Option<String>,
    subtask: Option<String>,
    status: Option<String>,
    repo: Option<String>,
    branch: Option<String>,
}

#[derive(Debug, Serialize)]
struct PrRef {
    project: String,
    repo: String,
    number: u64,
    head: String,
    drafts: usize,
}

#[derive(Debug, Serialize)]
struct AnalysisRef {
    revision: u64,
    current_approval: bool,
    open_questions: bool,
}

#[derive(Debug, Serialize)]
struct Row {
    kind: RecordKind,
    id: String,
    issue: Option<String>,
    recorded_provider: Option<workspace::CliProvider>,
    role: Option<Role>,
    native_session_id: Option<String>,
    identity: &'static str,
    record_status: String,
    created_at: Option<String>,
    last_recorded_at: Option<String>,
    recorded_cwd: Option<String>,
    recorded_repo: Option<String>,
    recorded_branch: Option<String>,
    package: Option<PackageRef>,
    review: Option<PrRef>,
    analysis: Option<AnalysisRef>,
    checkpoint: Option<String>,
    next_action: Option<String>,
    linked_run_id: Option<String>,
    linked_workspace_record_id: Option<String>,
    workflow: Option<String>,
    task_result: Option<&'static str>,
    terminal_target: Option<TerminalTarget>,
}

impl Row {
    fn new(kind: RecordKind, id: String, record_status: String) -> Self {
        Self {
            kind,
            id,
            record_status,
            issue: None,
            recorded_provider: None,
            role: None,
            native_session_id: None,
            identity: "unavailable",
            created_at: None,
            last_recorded_at: None,
            recorded_cwd: None,
            recorded_repo: None,
            recorded_branch: None,
            package: None,
            review: None,
            analysis: None,
            checkpoint: None,
            next_action: None,
            linked_run_id: None,
            linked_workspace_record_id: None,
            workflow: None,
            task_result: None,
            terminal_target: None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    schema_version: u32,
    live_process_state: &'static str,
    resource_usage: &'static str,
    rows: Vec<Row>,
    partial: bool,
    warnings: Vec<String>,
}

fn bounded(value: &str, max: usize) -> Option<String> {
    if value.trim().is_empty() {
        return None;
    }
    let masked = crate::errlog::mask(value);
    let mut chars = masked
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'));
    let mut text: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    Some(text)
}

fn timestamp(value: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|t| t.to_utc().to_rfc3339())
}

fn safe_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn session_id(value: &str) -> bool {
    value.strip_prefix('s').is_some_and(|digits| {
        !digits.is_empty() && digits.len() <= 10 && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

struct Scan {
    bytes: u64,
    entries: usize,
    rows: Vec<Row>,
    partial: bool,
    warnings: Vec<String>,
}
impl Scan {
    fn warn(&mut self, message: impl Into<String>) {
        self.partial = true;
        if self.warnings.len() < 30 {
            self.warnings.push(message.into());
        }
    }

    fn open_dir(&mut self, dir: &Dir, name: &str, source: &str) -> Option<Dir> {
        match dir.open_dir_nofollow(name) {
            Ok(child) => Some(child),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(_) => {
                self.warn(format!("{source}: unreadable or unverified directory"));
                None
            }
        }
    }

    fn names(&mut self, dir: &Dir, source: &str) -> Vec<String> {
        let mut names = Vec::new();
        let entries = match dir.entries() {
            Ok(entries) => entries,
            Err(_) => {
                self.warn(format!("{source}: directory listing unavailable"));
                return names;
            }
        };
        for entry in entries {
            if self.entries >= MAX_ENTRIES {
                self.warn("Inventory scan-entry bound reached");
                break;
            }
            self.entries += 1;
            match entry.ok().and_then(|e| e.file_name().into_string().ok()) {
                Some(name) => names.push(name),
                None => self.warn(format!("{source}: unreadable entry")),
            }
        }
        names.sort();
        names
    }

    fn read<T: DeserializeOwned>(
        &mut self,
        dir: &Dir,
        name: &str,
        source: &str,
        max: u64,
        optional: bool,
    ) -> Option<T> {
        let result = (|| -> Result<Option<T>> {
            let meta = match dir.symlink_metadata(name) {
                Ok(meta) => meta,
                Err(err) if optional && err.kind() == ErrorKind::NotFound => return Ok(None),
                Err(err) => return Err(err.into()),
            };
            let max = max.min(self.bytes);
            if !meta.is_file() || meta.len() > max || max == 0 {
                bail!("invalid or oversized metadata");
            }
            let mut opts = OpenOptions::new();
            opts.read(true).follow(FollowSymlinks::No);
            let file = dir.open_with(name, &opts)?;
            if !file.metadata()?.is_file() {
                bail!("not a regular file");
            }
            let mut data = Vec::new();
            file.take(max + 1).read_to_end(&mut data)?;
            self.bytes = self.bytes.saturating_sub(data.len() as u64);
            if data.len() as u64 > max {
                bail!("metadata byte bound exceeded");
            }
            Ok(Some(serde_json::from_slice(&data)?))
        })();
        match result {
            Ok(value) => value,
            Err(_) => {
                self.warn(format!(
                    "{source}: unreadable, oversized or invalid metadata"
                ));
                None
            }
        }
    }

    fn push(&mut self, row: Row) {
        if self.rows.len() < MAX_SCAN_ROWS {
            self.rows.push(row);
        } else if self.rows.len() == MAX_SCAN_ROWS
            && !self
                .warnings
                .iter()
                .any(|w| w == "Inventory row bound reached")
        {
            self.warn("Inventory row bound reached");
        }
    }
}

fn work_rows(scan: &mut Scan, root: &Dir, req: &Request) {
    let Some(dir) = scan.open_dir(root, "work", "workspace") else {
        return;
    };
    let keys = req
        .issue
        .clone()
        .map_or_else(|| scan.names(&dir, "workspace"), |key| vec![key]);
    for key in keys {
        if !crate::radar_bridge::valid_issue_key(&key) || key.len() > 100 {
            continue;
        }
        let label = format!("workspace {key}");
        let Some(item) = scan.open_dir(&dir, &key, &label) else {
            continue;
        };
        let Some(work): Option<work::Work> =
            scan.read(&item, "work.json", &label, MAX_FILE_BYTES, true)
        else {
            continue;
        };
        if work.key != key {
            scan.warn(format!("{label}: mismatched issue identity"));
            continue;
        }
        let mut ids = BTreeSet::new();
        let duplicates: BTreeSet<_> = work
            .sessions
            .iter()
            .filter_map(|session| (!ids.insert(session.id.as_str())).then_some(session.id.as_str()))
            .collect();
        for session in &work.sessions {
            if !session_id(&session.id) || duplicates.contains(session.id.as_str()) {
                scan.warn(format!("{label}: invalid or duplicate session identity"));
                continue;
            }
            // The provider is only the recorded label, not an authenticated process.
            let provider = match session.agent.trim().to_ascii_lowercase().as_str() {
                "claude" | "claude code" | "claude cli" => Some(workspace::CliProvider::Claude),
                "copilot" | "github copilot" | "copilot cli" | "github copilot cli" => {
                    Some(workspace::CliProvider::Copilot)
                }
                _ => None,
            };
            let uuid = provider
                .filter(|_| workspace::valid_claude_id(&session.external_id))
                .map(|_| session.external_id.clone());
            let (identity, native_session_id) = if uuid.is_some() {
                ("recorded_native_uuid", uuid)
            } else if !session.external_id.is_empty() {
                ("opaque_or_unsupported", None)
            } else {
                ("not_bound", None)
            };
            let launch_mark = session
                .analysis_session
                .as_ref()
                .map(|s| s.launched)
                .or(session.handoff.as_ref().map(|h| h.launched))
                .or(session.cli_prepared);
            let status = if session.ended_at.is_some() {
                "record_closed"
            } else if launch_mark == Some(false) {
                "prepared"
            } else if launch_mark == Some(true) {
                "launch_recorded"
            } else {
                "record_open"
            };
            let mut row = Row::new(
                RecordKind::WorkspaceSession,
                session.id.clone(),
                status.into(),
            );
            row.issue = Some(key.clone());
            row.recorded_provider = provider;
            row.native_session_id = native_session_id;
            row.identity = identity;
            row.role = session.analysis_session.as_ref().map(|s| match s.stage {
                AnalysisStage::Analysis => Role::Analysis,
                AnalysisStage::Development => Role::Development,
            });
            row.created_at = timestamp(&session.started_at);
            row.last_recorded_at = session
                .ended_at
                .as_deref()
                .and_then(timestamp)
                .or_else(|| session.last_seen_at.as_deref().and_then(timestamp));
            row.recorded_cwd = session
                .cwd
                .as_ref()
                .and_then(|p| bounded(&p.to_string_lossy(), 1000));
            row.recorded_repo = bounded(&session.repo, 240);
            row.recorded_branch = bounded(&session.branch, 240);
            row.checkpoint = bounded(&session.checkpoint, 600);
            row.next_action = bounded(&session.next_action, 400);
            row.linked_run_id = session.run_id.as_ref().filter(|s| safe_id(s)).cloned();
            let mut packages = work
                .packages
                .iter()
                .filter(|p| !session.package.is_empty() && p.id == session.package);
            if let Some(p) = packages.next().filter(|_| packages.next().is_none()) {
                row.package = Some(PackageRef {
                    id: bounded(&p.id, 160).unwrap_or_default(),
                    title: bounded(&p.title, 240),
                    subtask: if crate::radar_bridge::valid_issue_key(&p.subtask) {
                        Some(p.subtask.clone())
                    } else {
                        None
                    },
                    status: bounded(&p.status, 40),
                    repo: bounded(&p.repo, 240),
                    branch: bounded(&p.branch, 240),
                });
            }
            if session.analysis_session.is_some() {
                row.analysis = work.analysis.as_ref().map(|a| AnalysisRef {
                    revision: a.revision,
                    current_approval: a.ready(),
                    open_questions: !a.draft.open_questions.trim().is_empty(),
                });
            }
            let blocked_development = matches!(row.role, Some(Role::Development))
                && !row.analysis.as_ref().is_some_and(|a| a.current_approval);
            // Navigation hint only. The existing terminal boundary revalidates
            // the exact record, provider, approval, original cwd and native launch.
            // Do not inspect the recorded cwd here.
            if row.native_session_id.is_some()
                && session.ended_at.is_none()
                && !blocked_development
                && session.cwd.as_ref().is_some_and(|p| p.is_absolute())
            {
                row.terminal_target = Some(TerminalTarget::Workspace {
                    issue: key.clone(),
                    record_id: session.id.clone(),
                });
            }
            scan.push(row);
        }
    }
}

fn review_rows(scan: &mut Scan, root: &Dir, state_dir: &Path) {
    let Some(dir) = scan.open_dir(root, "review-tasks", "review") else {
        return;
    };
    for id in scan.names(&dir, "review") {
        if !safe_id(&id) {
            continue;
        }
        let label = format!("review {id}");
        let Some(item) = scan.open_dir(&dir, &id, &label) else {
            continue;
        };
        let Some(run): Option<review_task::RunState> =
            scan.read(&item, "state.json", &label, 128 * 1024, false)
        else {
            continue;
        };
        if run.id != id
            || !review_task::generated_id_matches(&id, &run.repo, run.pr)
            || run.project.is_empty()
            || run.repo.is_empty()
            || run.head.is_empty()
        {
            scan.warn(format!("{label}: mismatched review identity"));
            continue;
        }
        let mut row = Row::new(
            RecordKind::ReviewTask,
            id.clone(),
            "review_task_record".into(),
        );
        row.role = Some(Role::Reviewer);
        row.created_at = timestamp(&run.created_at);
        row.last_recorded_at = run.submitted_at.as_deref().and_then(timestamp);
        row.recorded_cwd = bounded(
            &state_dir.join("review-tasks").join(&id).to_string_lossy(),
            1000,
        );
        row.recorded_repo = bounded(&format!("{}/{}", run.project, run.repo), 240);
        row.review = Some(PrRef {
            project: bounded(&run.project, 120).unwrap_or_default(),
            repo: bounded(&run.repo, 120).unwrap_or_default(),
            number: run.pr,
            head: bounded(&run.head, 100).unwrap_or_default(),
            drafts: run.drafts,
        });
        row.task_result = Some(match run.status {
            review_task::RunStatus::Waiting => "waiting_for_local_result",
            review_task::RunStatus::Done => "local_drafts_submitted",
        });
        let has_binding = item
            .symlink_metadata("claude-session.json")
            .map_or_else(|err| err.kind() != ErrorKind::NotFound, |_| true);
        if has_binding {
            let binding: Option<review_task::ClaudeSession> =
                scan.read(&item, "claude-session.json", &label, 32 * 1024, false);
            match binding.filter(|b| review_task::check_binding(&run, b).is_ok()) {
                Some(binding) => {
                    row.recorded_provider = Some(workspace::CliProvider::Claude);
                    row.native_session_id = Some(binding.uuid);
                    row.identity = "recorded_native_uuid";
                    row.record_status = if binding.launched {
                        "launch_recorded"
                    } else {
                        "prepared"
                    }
                    .into();
                    row.terminal_target = Some(TerminalTarget::Review { run_id: id });
                }
                None => {
                    row.identity = "unverified_binding";
                    scan.warn(format!("{label}: review session binding not verified"));
                }
            }
        } else {
            row.identity = "not_bound";
            // Explicit native review navigation can prepare a binding using
            // existing validated review manifest and human action. Inventory
            // does not read input.json/TASK.md or create the binding.
            row.terminal_target = Some(TerminalTarget::Review { run_id: id });
        }
        scan.push(row);
    }
}

fn legacy_rows(scan: &mut Scan, root: &Dir, req: &Request) {
    let Some(dir) = scan.open_dir(root, "agent-runs", "legacy runs") else {
        return;
    };
    for name in scan.names(&dir, "legacy runs") {
        let Some(id) = name.strip_suffix(".json").filter(|id| safe_id(id)) else {
            continue;
        };
        let label = format!("legacy run {id}");
        let Some(run): Option<agent_run::Run> = scan.read(&dir, &name, &label, 128 * 1024, false)
        else {
            continue;
        };
        if run.id != id {
            scan.warn(format!("{label}: mismatched launcher identity"));
            continue;
        }
        let issue = run
            .story
            .filter(|key| crate::radar_bridge::valid_issue_key(key));
        if req
            .issue
            .as_ref()
            .is_some_and(|key| issue.as_ref() != Some(key))
        {
            continue;
        }
        let status = match run.status {
            agent_run::RunStatus::Running => "recorded_running",
            agent_run::RunStatus::Done => "recorded_done",
            agent_run::RunStatus::Failed => "recorded_failed",
            agent_run::RunStatus::Stopped => "recorded_stopped",
            agent_run::RunStatus::Launched => "recorded_launched",
        };
        let mut row = Row::new(RecordKind::LegacyRun, id.into(), status.into());
        row.issue = issue;
        row.created_at = timestamp(&run.started_at);
        row.last_recorded_at = run.finished_at.as_deref().and_then(timestamp);
        row.recorded_cwd = bounded(&run.dir.to_string_lossy(), 1000);
        row.identity = "legacy_launcher_record";
        row.linked_workspace_record_id = run
            .work_session_id
            .filter(|id| row.issue.is_some() && session_id(id));
        scan.push(row);
    }
}

fn workflow_rows(scan: &mut Scan, root: &Dir, state_dir: &Path) {
    let Some(dir) = scan.open_dir(root, "runs", "workflow context") else {
        return;
    };
    for id in scan.names(&dir, "workflow context") {
        if !safe_id(&id) {
            continue;
        }
        let label = format!("workflow {id}");
        let Some(item) = scan.open_dir(&dir, &id, &label) else {
            continue;
        };
        let Some(run): Option<workflow_run::RunState> =
            scan.read(&item, "state.json", &label, 128 * 1024, false)
        else {
            continue;
        };
        if run.id != id || run.dir != state_dir.join("runs").join(&id) {
            scan.warn(format!("{label}: mismatched workflow identity"));
            continue;
        }
        let status = match run.status {
            workflow_run::RunStatus::Triggered => "triggered",
            workflow_run::RunStatus::Collecting => "collecting",
            workflow_run::RunStatus::Deciding => "deciding",
            workflow_run::RunStatus::Drafting => "drafting",
            workflow_run::RunStatus::AwaitingApproval => "awaiting_approval",
            workflow_run::RunStatus::Acting => "acting",
            workflow_run::RunStatus::Done => "done",
            workflow_run::RunStatus::Failed => "failed",
            workflow_run::RunStatus::Skipped => "skipped",
            workflow_run::RunStatus::Abandoned => "abandoned",
        };
        // Context only: a workflow run does not establish an agent or provider.
        let mut row = Row::new(RecordKind::WorkflowContext, id, status.into());
        row.workflow = bounded(&run.workflow, 160);
        row.created_at = timestamp(&run.created_at);
        row.last_recorded_at = timestamp(&run.updated_at);
        row.identity = "workflow_record";
        scan.push(row);
    }
}

pub fn inventory(state_dir: &Path, req: &Request) -> Result<Inventory> {
    req.validate()?;
    let state_dir = std::path::absolute(state_dir)?;
    let mut scan = Scan {
        bytes: MAX_TOTAL_BYTES,
        entries: 0,
        rows: Vec::new(),
        partial: false,
        warnings: Vec::new(),
    };
    match Dir::open_ambient_dir(&state_dir, ambient_authority()) {
        Ok(root) => {
            if req.includes(RecordKind::WorkspaceSession) {
                work_rows(&mut scan, &root, req);
            }
            if req.includes(RecordKind::ReviewTask) {
                review_rows(&mut scan, &root, &state_dir);
            }
            if req.includes(RecordKind::LegacyRun) {
                legacy_rows(&mut scan, &root, req);
            }
            if req.includes(RecordKind::WorkflowContext) {
                workflow_rows(&mut scan, &root, &state_dir);
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(_) => scan.warn("TED state directory unavailable"),
    }
    // The native terminal host keys tabs by UUID. Do not offer navigation
    // for a UUID bound to multiple observed records (even across providers).
    // Filtered or bounded inventories are not a global uniqueness proof.
    let mut native = BTreeMap::new();
    for row in &scan.rows {
        if let Some(id) = &row.native_session_id {
            *native.entry(id.to_ascii_lowercase()).or_insert(0usize) += 1;
        }
    }
    let mut ambiguous = false;
    for row in &mut scan.rows {
        if row
            .native_session_id
            .as_ref()
            .is_some_and(|id| native.get(&id.to_ascii_lowercase()).copied().unwrap_or(0) > 1)
        {
            row.identity = "ambiguous_native_uuid";
            row.terminal_target = None;
            ambiguous = true;
        }
    }
    if ambiguous {
        scan.warn(
            "Native UUID is bound to multiple observed records; terminal navigation withheld",
        );
    }
    scan.rows.sort_by(|a, b| {
        let time = |r: &Row| r.last_recorded_at.clone().or_else(|| r.created_at.clone());
        time(b)
            .cmp(&time(a))
            .then_with(|| a.issue.cmp(&b.issue))
            .then_with(|| a.id.cmp(&b.id))
    });
    if scan.rows.len() > req.limit {
        scan.rows.truncate(req.limit);
        scan.warn("Result limited; use exact issue/kind filters");
    }
    Ok(Inventory {
        schema_version: 1,
        live_process_state: "unknown",
        resource_usage: "unavailable",
        rows: scan.rows,
        partial: scan.partial,
        warnings: scan.warnings,
    })
}

pub fn tool() -> serde_json::Value {
    serde_json::json!({
        "name":"ted_agent_inventory",
        "description":"Read only TED-owned recorded Jira agent sessions, exact PR review task bindings, legacy launcher records, and workflow context. Optional exact issue/kind filtering. Record timestamps and lifecycle are not live process status. No transcripts, prompts, terminal commands, provider execution, upstream reads or writes.",
        "inputSchema":{"type":"object","properties":{
            "issue":{"type":"string","description":"Exact Jira issue, filters only records with a stored issue."},
            "kind":{"type":"string","enum":["workspace_session","review_task","legacy_run","workflow_context"]},
            "limit":{"type":"integer","minimum":1,"maximum":MAX_LIMIT,"default":DEFAULT_LIMIT}
        },"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
    })
}
