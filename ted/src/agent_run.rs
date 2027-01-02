//! Launches the person's own agent command in a task folder and records the run.
//!
//! TED still never talks to a model. `[agent] command` is whatever the person
//! configured (for example a Copilot CLI or Claude command); TED only runs it in
//! the folder of a task it wrote (`TASK.md`, `input.json`), so the agent can read
//! the task and run `ted ... submit`.
//!
//! Two modes:
//!
//! * `background` – output is streamed into `<task folder>/agent-<run>.log` and the UI;
//!   stdin is closed, so the command must work non-interactively (e.g. `copilot -p ...`).
//! * `terminal` – opens a visible terminal window (cmd on Windows) in the task folder, so
//!   the person can watch and talk to an interactive agent. TED tracks the window until it
//!   closes and reads the exit code from `agent-<run>.exit`.
//!
//! Every run is a record in `<state_dir>/agent-runs/<run>.json`. A run on a story's work
//! request folder (`<state_dir>/work/<KEY>/request`) is also logged as an agent session of
//! that story.

use crate::work;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::Notify,
};

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    #[default]
    Background,
    Terminal,
}

#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields, default)]
pub struct AgentConfig {
    /// Optional absolute project/worktree parent for new interactive Jira CLI sessions.
    /// Empty preserves the normal per-issue directory selection. Existing sessions never move.
    pub session_root: PathBuf,
    /// Program and arguments, run in the task folder. `{dir}` (task folder), `{task}`
    /// (path of TASK.md) and `{run}` (folder name) are replaced. Empty switches the
    /// launcher off. Example: `["copilot", "-p", "TASK.md dosyasındaki görevi uygula"]`.
    pub command: Vec<String>,
    /// Name shown in the UI and in the story's session log; defaults to the program name.
    pub name: String,
    /// `background` (streamed output) or `terminal` (visible window).
    pub mode: RunMode,
    /// Legacy config compatibility: the cockpit never starts a model automatically.
    pub auto_run: bool,
    /// Terminal launcher that replaces the built-in one, e.g.
    /// `["wt", "-d", "{dir}", "cmd", "/k", "{script}"]`. `{dir}` and `{script}` are replaced.
    /// TED cannot see when such a window closes, so the run is marked `launched`.
    pub terminal: Vec<String>,
    /// OpenAI-compatible gateway for agents that use it (`{model}` is replaced in `command`).
    pub ai: AiConfig,
    /// Optional per-repository facts for strict worktree creation, keyed by service name
    /// (`[agent.repos.order]`).
    pub repos: std::collections::BTreeMap<String, AgentRepo>,
}

/// Expected clone identity of one service repository.
#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields, default)]
pub struct AgentRepo {
    /// Exact expected `remote.origin.url` (credentials in it are ignored and never shown).
    pub origin_url: Option<String>,
    /// Local clone; when `origin_url` is not set, its `remote.origin.url` is read instead.
    pub path: Option<PathBuf>,
}

/// Same URL without `user:password@`.
pub(crate) fn strip_userinfo(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (authority, path) = match rest.split_once('/') {
                Some((a, p)) => (a, Some(p)),
                None => (rest, None),
            };
            let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            match path {
                Some(path) => format!("{scheme}://{host}/{path}"),
                None => format!("{scheme}://{host}"),
            }
        }
        None => url.to_string(),
    }
}

/// Prompt lines naming the expected origin URL per configured service. A configured
/// `origin_url` is stated as confirmed; one read from the local clone is marked as taken
/// from the repository only. Credentials never reach the prompt.
pub(crate) fn origin_hints(repos: &std::collections::BTreeMap<String, AgentRepo>) -> String {
    let mut out = String::new();
    for (service, repo) in repos {
        let line = if let Some(url) = repo.origin_url.as_deref().filter(|u| !u.trim().is_empty()) {
            Some((
                strip_userinfo(url.trim()),
                "ayarda doğrulanmış (agent.repos.origin_url)",
            ))
        } else if let Some(path) = repo.path.as_deref() {
            let mut git = crate::background_process::tool_command("git");
            git.arg("-C")
                .arg(path)
                .args(["remote", "get-url", "origin"]);
            // Outer GIT_DIR / GIT_WORK_TREE / GIT_CONFIG_* must not redirect the read.
            for (key, _) in std::env::vars_os() {
                if key
                    .to_string_lossy()
                    .to_ascii_uppercase()
                    .starts_with("GIT_")
                {
                    git.env_remove(key);
                }
            }
            git.output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|u| !u.is_empty())
                .map(|u| {
                    (
                        strip_userinfo(&u),
                        "yerel klondan okundu, ayarla doğrulanmadı",
                    )
                })
        } else {
            None
        };
        if let Some((url, source)) = line {
            out.push_str(&format!("- {service}: {url} ({source})\n"));
        }
    }
    out
}

/// One model of the OpenAI-compatible gateway. The gateway has no model discovery, so
/// models are listed by hand; each has its own token, read from an environment variable.
#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct AiModel {
    pub name: String,
    /// Name of the environment variable that holds this model's token (never the token).
    pub token_env: String,
}

/// OpenAI-compatible gateway handed to the launched agent as environment variables.
/// Claude needs no config here: the user's own `claude` setup already knows its gateway.
#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields, default)]
pub struct AiConfig {
    /// Gateway URL, e.g. `https://ai.example.com/v1`. Empty switches the integration off.
    pub base_url: String,
    /// Separately opt in to a manually sent, text-only gateway chat.
    pub text_chat_enabled: bool,
    /// Model used when none is chosen; defaults to the first of `models`.
    pub model: String,
    pub models: Vec<AiModel>,
}

impl AiConfig {
    pub fn enabled(&self) -> bool {
        !self.base_url.trim().is_empty()
    }

    fn pick(&self, choice: Option<&str>) -> Result<&AiModel> {
        let wanted = choice
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .or_else(|| Some(self.model.trim()).filter(|m| !m.is_empty()));
        match wanted {
            Some(name) => self
                .models
                .iter()
                .find(|m| m.name == name)
                .with_context(|| format!("model '{name}' is not listed in [[agent.ai.models]]")),
            None => self
                .models
                .first()
                .context("[agent.ai] has a base_url but no [[agent.ai.models]]"),
        }
    }

    /// Environment for the agent process. Empty when the integration is off.
    pub fn env(&self, choice: Option<&str>) -> Result<Vec<(String, String)>> {
        if !self.enabled() {
            return Ok(Vec::new());
        }
        let model = self.pick(choice)?;
        let token = std::env::var(&model.token_env)
            .ok()
            .filter(|t| !t.trim().is_empty())
            .with_context(|| {
                format!(
                    "environment variable {} (token of model '{}') is not set",
                    model.token_env, model.name
                )
            })?;
        let url = self.base_url.trim().trim_end_matches('/').to_string();
        Ok(vec![
            ("OPENAI_BASE_URL".into(), url.clone()),
            ("OPENAI_API_BASE".into(), url),
            ("OPENAI_API_KEY".into(), token),
            ("OPENAI_MODEL".into(), model.name.clone()),
            ("TED_AI_MODEL".into(), model.name.clone()),
        ])
    }

    /// Sends a one-token chat request with `curl` (already needed by the agents; no TLS
    /// stack inside TED). The token goes through curl's stdin config, never argv or output.
    pub async fn ping(&self, name: &str) -> Result<String> {
        use tokio::io::AsyncWriteExt;
        let model = self.pick(Some(name))?;
        let token = std::env::var(&model.token_env)
            .ok()
            .filter(|t| !t.trim().is_empty())
            .with_context(|| format!("environment variable {} is not set", model.token_env))?;
        let url = format!(
            "{}/chat/completions",
            self.base_url.trim().trim_end_matches('/')
        );
        let body = serde_json::json!({
            "model": model.name,
            "max_tokens": 1,
            "messages": [{"role": "user", "content": "ping"}]
        })
        .to_string();
        let mut child = crate::background_process::async_command("curl")
            .args([
                "-sS",
                "-m",
                "30",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "-K",
                "-",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .context("curl could not be started")?;
        // curl reads the config from stdin, so the body is part of the same config.
        let config = format!(
            "url = {}\nheader = \"Authorization: Bearer {}\"\nheader = \"Content-Type: application/json\"\ndata = {}\n",
            serde_json::to_string(&url)?,
            token.replace(['"', '\\', '\n', '\r'], ""),
            serde_json::to_string(&body)?
        );
        let mut stdin = child.stdin.take().context("curl stdin")?;
        stdin.write_all(config.as_bytes()).await?;
        drop(stdin);
        let out = child.wait_with_output().await?;
        let code = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !out.status.success() || !code.starts_with('2') {
            let err = String::from_utf8_lossy(&out.stderr);
            anyhow::bail!("HTTP {code} {}", err.trim().replace(&token, "***"));
        }
        Ok(format!("HTTP {code}"))
    }

    /// Model list with token status, for `ted ai models`. Never exposes tokens.
    pub fn describe(&self) -> Vec<(String, String, bool)> {
        self.models
            .iter()
            .map(|m| {
                let set = std::env::var(&m.token_env).is_ok_and(|t| !t.trim().is_empty());
                (m.name.clone(), m.token_env.clone(), set)
            })
            .collect()
    }
}

impl AgentConfig {
    pub fn enabled(&self) -> bool {
        !self.command.is_empty()
    }

    fn label(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().into();
        }
        self.command
            .first()
            .map(|c| {
                Path::new(c)
                    .file_stem()
                    .map_or_else(|| c.clone(), |s| s.to_string_lossy().into_owned())
            })
            .unwrap_or_default()
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Done,
    Failed,
    Stopped,
    /// Started in a custom terminal TED cannot follow.
    Launched,
}

/// One run of the agent command (`<state_dir>/agent-runs/<id>.json`).
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Run {
    pub id: String,
    pub name: String,
    pub mode: RunMode,
    pub dir: PathBuf,
    pub command: Vec<String>,
    pub status: RunStatus,
    #[serde(default)]
    pub exit_code: Option<i32>,
    pub started_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub duration_secs: Option<u64>,
    /// Background output; empty in terminal mode.
    #[serde(default)]
    pub log: PathBuf,
    /// Story whose work request this run belongs to.
    #[serde(default)]
    pub story: Option<String>,
    /// TED work-session row ID, not the external Claude UUID.
    #[serde(default)]
    pub work_session_id: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

fn now() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

/// `<state_dir>/work/<KEY>/request` -> `KEY`.
pub fn story_of(dir: &Path) -> Option<String> {
    if dir.file_name()? != "request" {
        return None;
    }
    let key_dir = dir.parent()?;
    if key_dir.parent()?.file_name()? != "work" {
        return None;
    }
    Some(key_dir.file_name()?.to_string_lossy().into_owned())
}

fn expand(arg: &str, dir: &Path, run: &str) -> String {
    arg.replace("{dir}", &dir.to_string_lossy())
        .replace("{task}", &dir.join("TASK.md").to_string_lossy())
        .replace("{run}", run)
}

pub(crate) fn new_uuid() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("system randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// Finds `program` on PATH the way a shell would on Windows (`.exe`, `.cmd`, `.bat`);
/// elsewhere the name is used as is.
pub(crate) fn resolve_program(program: &str) -> PathBuf {
    if !cfg!(windows) || Path::new(program).extension().is_some() || program.contains(['\\', '/']) {
        return PathBuf::from(program);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        for ext in ["exe", "cmd", "bat"] {
            let candidate = dir.join(format!("{program}.{ext}"));
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(program)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn cmd_quote(arg: &str) -> String {
    format!("\"{}\"", arg.replace('%', "%%").replace('"', "\\\""))
}

fn sh_quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

/// Script a terminal window runs: the command, then the exit code into `exit_file`.
fn terminal_script(windows: bool, dir: &Path, command: &[String], exit_file: &Path) -> String {
    if windows {
        let call = command
            .iter()
            .map(|a| cmd_quote(a))
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "@echo off\r\ncd /d \"{}\"\r\ncall {call}\r\nset TED_EXIT=%errorlevel%\r\n>\"{}\" echo %TED_EXIT%\r\necho.\r\necho [ted] Ajan bitti (cikis kodu %TED_EXIT%). Pencereyi kapatabilirsin.\r\n",
            dir.display(),
            exit_file.display()
        )
    } else {
        let call = command
            .iter()
            .map(|a| sh_quote(a))
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "#!/bin/sh\ncd {} || exit 1\n{call}\ncode=$?\necho $code > {}\necho\necho \"[ted] Ajan bitti (cikis kodu $code).\"\nexec \"${{SHELL:-sh}}\"\n",
            sh_quote(&dir.to_string_lossy()),
            sh_quote(&exit_file.to_string_lossy())
        )
    }
}

/// Run records plus the handles of runs this process started.
pub struct Launcher {
    runs_dir: PathBuf,
    work: work::Store,
    live: Mutex<HashMap<String, Arc<Notify>>>,
}

impl Launcher {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            runs_dir: state_dir.join("agent-runs"),
            work: work::Store::new(state_dir),
            live: Mutex::new(HashMap::new()),
        }
    }

    fn record_path(&self, id: &str) -> PathBuf {
        self.runs_dir.join(format!("{id}.json"))
    }

    fn save(&self, run: &Run) -> Result<()> {
        std::fs::create_dir_all(&self.runs_dir)?;
        work::write_atomic(&self.record_path(&run.id), &serde_json::to_vec_pretty(run)?)
    }

    pub fn get(&self, id: &str) -> Result<Run> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            bail!("Invalid run id");
        }
        let text = std::fs::read_to_string(self.record_path(id))
            .with_context(|| format!("No agent run {id}"))?;
        Ok(serde_json::from_str(&text)?)
    }

    /// Newest first.
    pub fn list(&self) -> Result<Vec<Run>> {
        let mut runs: Vec<Run> = match std::fs::read_dir(&self.runs_dir) {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .filter_map(|t| serde_json::from_str(&t).ok())
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        runs.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(runs)
    }

    /// Every record, or an error when even one cannot be read or parsed: an
    /// unknown record may be a run that is still going, so callers that decide
    /// whether anything is running must use this and never `list`.
    pub fn list_strict(&self) -> Result<Vec<Run>> {
        let entries = match std::fs::read_dir(&self.runs_dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut runs = Vec::new();
        for entry in entries {
            let path = entry.context("Çalışma kayıtları okunamadı")?.path();
            // Atomic-write leftovers and other files are not records.
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("Çalışma kaydı okunamadı: {}", path.display()))?;
            runs.push(
                serde_json::from_str::<Run>(&text)
                    .with_context(|| format!("Çalışma kaydı çözülemedi: {}", path.display()))?,
            );
        }
        Ok(runs)
    }

    /// `Ok` only when the inventory is complete and nothing is running.
    pub fn ensure_idle(&self) -> std::result::Result<(), String> {
        match self.list_strict() {
            Ok(runs) => match runs.iter().find(|r| r.status == RunStatus::Running) {
                Some(run) => Err(format!("agent: {}", run.name)),
                None => Ok(()),
            },
            Err(e) => Err(format!(
                "ertelendi: çalışan agent durumu okunamadı, güncelleme bekletildi ({e:#})"
            )),
        }
    }

    /// Runs of one task folder, newest first.
    pub fn for_dir(&self, dir: &Path) -> Result<Vec<Run>> {
        Ok(self.list()?.into_iter().filter(|r| r.dir == dir).collect())
    }

    /// Runs left "running" by a process that is gone (restart, crash) are marked stopped.
    pub fn recover(&self) {
        for mut run in self.list().unwrap_or_default() {
            if run.status == RunStatus::Running && !self.live.lock().unwrap().contains_key(&run.id)
            {
                run.status = RunStatus::Stopped;
                run.error = Some("TED yeniden başladı; çalışma takip edilemiyor.".into());
                run.finished_at = Some(now());
                let _ = self.save(&run);
                self.end_story_session(&run);
            }
        }
    }

    /// Output from byte `from` on, cut at a character boundary; returns the next offset.
    pub fn read_log(&self, id: &str, from: u64) -> Result<(String, u64)> {
        use std::io::{Read, Seek, SeekFrom};
        let run = self.get(id)?;
        if run.log.as_os_str().is_empty() {
            return Ok((String::new(), 0));
        }
        let mut file = match std::fs::File::open(&run.log) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((String::new(), 0)),
            Err(e) => return Err(e.into()),
        };
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.take(1_000_000).read_to_end(&mut bytes)?;
        let valid = match std::str::from_utf8(&bytes) {
            Ok(_) => bytes.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => bytes.len(),
        };
        let text = String::from_utf8_lossy(&bytes[..valid]).into_owned();
        Ok((text, from + valid as u64))
    }

    pub fn stop(&self, id: &str) -> Result<()> {
        match self.live.lock().unwrap().get(id) {
            Some(stop) => {
                stop.notify_one();
                Ok(())
            }
            None => bail!("Run {id} is not running here"),
        }
    }

    fn end_story_session(&self, run: &Run) {
        let Some(story) = &run.story else { return };
        // Detached terminal launch is not evidence a conversation ended.
        if matches!(run.status, RunStatus::Running | RunStatus::Launched) {
            return;
        }
        let note = match (run.status, run.exit_code) {
            (RunStatus::Done, _) => "tamamlandı".to_string(),
            (RunStatus::Failed, Some(c)) => format!("hata (çıkış kodu {c})"),
            (RunStatus::Stopped, _) => "durduruldu".to_string(),
            _ => "bitti".to_string(),
        };
        let note = format!(
            "{note}, {} sn · log: {}",
            run.duration_secs.unwrap_or(0),
            run.log.display()
        );
        let sessions = self
            .work
            .load(story)
            .map(|w| w.sessions)
            .unwrap_or_default();
        let explicit = run.work_session_id.as_deref();
        let legacy_uuid = run
            .command
            .windows(2)
            .find(|a| a[0] == "--session-id")
            .map(|a| a[1].as_str())
            .or_else(|| {
                run.command
                    .iter()
                    .find_map(|a| a.strip_prefix("--session-id="))
            });
        if let Some(s) = sessions.iter().find(|s| {
            explicit.map_or_else(
                || {
                    s.run_id.as_deref() == Some(run.id.as_str())
                        || s.external_id == run.id
                        || legacy_uuid.is_some_and(|id| id == s.external_id)
                },
                |id| id == s.id,
            )
        }) {
            let _ = self.work.end_session(story, &s.id.clone(), Some(&note));
        }
    }

    /// Starts the configured command in `dir` and returns the run (status `running`).
    /// Output is followed by a background task; poll `get`/`read_log`.
    pub fn start(
        self: &Arc<Self>,
        config: &AgentConfig,
        dir: &Path,
        mode: Option<RunMode>,
        model: Option<&str>,
    ) -> Result<Run> {
        if !config.enabled() {
            bail!("[agent] command is not set in ted.toml");
        }
        if !dir.join("TASK.md").is_file() {
            bail!("{} has no TASK.md", dir.display());
        }
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let mode = mode.unwrap_or(config.mode);
        // Held until the record is saved: an update about to close the desktop
        // either refuses this run or sees it in its inventory.
        let _fence = match self.runs_dir.parent() {
            Some(state_dir) => {
                crate::update_apply::run_fence(state_dir, true).map_err(|e| anyhow::anyhow!(e))?
            }
            None => bail!("Çalışma kayıt klasörü geçersiz"),
        };
        let id = {
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let mut n = 1;
            loop {
                let id = format!("{stamp}-{n}");
                if !self.record_path(&id).exists() {
                    break id;
                }
                n += 1;
            }
        };
        let folder_name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ai_env = config.ai.env(model)?;
        let model_name = ai_env
            .iter()
            .find(|(k, _)| k == "TED_AI_MODEL")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        // `{session}`: a fresh UUID, e.g. `claude --session-id {session}`; it is recorded as
        // the story's session id so `claude --resume <id>` (and VS Code history) finds it.
        let session = new_uuid();
        let command: Vec<String> = config
            .command
            .iter()
            .map(|a| {
                expand(a, &dir, &folder_name)
                    .replace("{model}", &model_name)
                    .replace("{session}", &session)
            })
            .collect();
        let external_id = if config.command.iter().any(|a| a.contains("{session}")) {
            session
        } else {
            id.clone()
        };
        let log = dir.join(format!("agent-{id}.log"));
        let mut run = Run {
            id: id.clone(),
            name: config.label(),
            mode,
            dir: dir.clone(),
            command: command.clone(),
            status: RunStatus::Running,
            exit_code: None,
            started_at: now(),
            finished_at: None,
            duration_secs: None,
            log: if mode == RunMode::Background {
                log.clone()
            } else {
                PathBuf::new()
            },
            story: story_of(&dir),
            work_session_id: None,
            error: None,
        };
        let child = match mode {
            RunMode::Background => spawn_background(&command, &dir, &log, &ai_env)?,
            RunMode::Terminal => spawn_terminal(config, &command, &dir, &id, &ai_env)?,
        };
        if let Some(story) = &run.story {
            let note = format!("TED başlattı ({:?}): {}", mode, command.join(" "));
            match self.work.start_session_with_launch(
                story,
                &run.name,
                &external_id,
                "",
                "",
                &note,
                Some(dir.clone()),
                Some(id.clone()),
            ) {
                Ok((_, session_id)) => run.work_session_id = Some(session_id),
                Err(e) => run.error = Some(format!("Oturum kaydı yazılamadı: {e:#}")),
            }
        }
        self.save(&run)?;
        let stop = Arc::new(Notify::new());
        self.live.lock().unwrap().insert(id.clone(), stop.clone());
        let launcher = Arc::clone(self);
        let tracked = mode != RunMode::Terminal || config.terminal.is_empty();
        tokio::spawn(async move {
            launcher.finish(id, child, stop, tracked).await;
        });
        Ok(run)
    }

    async fn finish(
        self: Arc<Self>,
        id: String,
        mut child: Spawned,
        stop: Arc<Notify>,
        tracked: bool,
    ) {
        let began = Instant::now();
        let outcome: Result<Option<i32>, String> = if !tracked {
            // A custom terminal launcher returns at once; nothing to wait for.
            child
                .process
                .wait()
                .await
                .map(|_| None)
                .map_err(|e| e.to_string())
        } else {
            tokio::select! {
                status = child.process.wait() => status.map(|s| s.code()).map_err(|e| e.to_string()),
                () = stop.notified() => {
                    let _ = child.process.kill().await;
                    Err("stopped".to_string())
                }
            }
        };
        for task in child.readers.drain(..) {
            let _ = task.await;
        }
        self.live.lock().unwrap().remove(&id);
        let Ok(mut run) = self.get(&id) else { return };
        run.finished_at = Some(now());
        run.duration_secs = Some(began.elapsed().as_secs());
        let exit_file = run.dir.join(format!("agent-{id}.exit"));
        match outcome {
            Err(e) if e == "stopped" => run.status = RunStatus::Stopped,
            Err(e) => {
                run.status = RunStatus::Failed;
                run.error = Some(e);
            }
            Ok(_) if !tracked => run.status = RunStatus::Launched,
            Ok(code) => {
                let code = if run.mode == RunMode::Terminal {
                    std::fs::read_to_string(&exit_file)
                        .ok()
                        .and_then(|t| t.trim().parse::<i32>().ok())
                } else {
                    code
                };
                run.exit_code = code;
                run.status = match (run.mode, code) {
                    (_, Some(0)) => RunStatus::Done,
                    (RunMode::Terminal, None) => RunStatus::Stopped,
                    _ => RunStatus::Failed,
                };
            }
        }
        self.end_story_session(&run);
        let _ = self.save(&run);
    }
}

struct Spawned {
    process: tokio::process::Child,
    readers: Vec<tokio::task::JoinHandle<()>>,
}

fn spawn_background(
    command: &[String],
    dir: &Path,
    log: &Path,
    env: &[(String, String)],
) -> Result<Spawned> {
    let program = resolve_program(&command[0]);
    let mut cmd = crate::background_process::async_command(&program);
    cmd.args(&command[1..])
        .current_dir(dir)
        .env("TED_TASK_DIR", dir)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut file = std::fs::File::create(log)?;
    writeln!(file, "$ {}", command.join(" "))?;
    let file = Arc::new(Mutex::new(file));
    let mut process = cmd
        .spawn()
        .with_context(|| format!("Cannot start {}", program.display()))?;
    let mut readers = Vec::new();
    if let Some(out) = process.stdout.take() {
        readers.push(pump(out, file.clone()));
    }
    if let Some(err) = process.stderr.take() {
        readers.push(pump(err, file));
    }
    Ok(Spawned { process, readers })
}

fn pump<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    reader: R,
    file: Arc<Mutex<std::fs::File>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).split(b'\n');
        while let Ok(Some(mut line)) = lines.next_segment().await {
            line.push(b'\n');
            let mut f = file.lock().unwrap();
            let _ = f.write_all(&line);
            let _ = f.flush();
        }
    })
}

fn spawn_terminal(
    config: &AgentConfig,
    command: &[String],
    dir: &Path,
    id: &str,
    env: &[(String, String)],
) -> Result<Spawned> {
    let windows = cfg!(windows);
    let script = dir.join(format!("agent-{id}.{}", if windows { "cmd" } else { "sh" }));
    let exit_file = dir.join(format!("agent-{id}.exit"));
    let mut resolved = command.to_vec();
    resolved[0] = resolve_program(&command[0]).to_string_lossy().into_owned();
    std::fs::write(
        &script,
        terminal_script(windows, dir, &resolved, &exit_file),
    )?;
    let mut cmd;
    if !config.terminal.is_empty() {
        let args: Vec<String> = config
            .terminal
            .iter()
            .map(|a| {
                a.replace("{dir}", &dir.to_string_lossy())
                    .replace("{script}", &script.to_string_lossy())
            })
            .collect();
        cmd = Command::new(resolve_program(&args[0]));
        cmd.args(&args[1..]);
    } else if windows {
        cmd = Command::new("cmd");
        #[cfg(windows)]
        cmd.raw_arg(format!(
            "/c start \"ted agent\" /wait cmd /k \"\"{}\"\"",
            script.display()
        ));
    } else if cfg!(target_os = "macos") {
        make_executable(&script);
        cmd = Command::new("open");
        cmd.arg("-W").arg("-a").arg("Terminal").arg(&script);
    } else {
        cmd = Command::new("x-terminal-emulator");
        cmd.arg("-e").arg("sh").arg(&script);
    }
    // The terminal inherits this environment (not on macOS `open`, which starts Terminal
    // through launchd); tokens are never written into the script file.
    cmd.current_dir(dir)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(false);
    let process = cmd
        .spawn()
        .context("Cannot open a terminal window (set [agent] terminal in ted.toml)")?;
    Ok(Spawned {
        process,
        readers: Vec::new(),
    })
}

#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn make_executable(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_env_picks_model_and_reads_token_from_env() {
        let ai = AiConfig {
            base_url: "https://gw.example/v1/".into(),
            text_chat_enabled: false,
            model: String::new(),
            models: vec![
                AiModel {
                    name: "m1".into(),
                    token_env: "TED_TEST_TOKEN_M1".into(),
                },
                AiModel {
                    name: "m2".into(),
                    token_env: "TED_TEST_TOKEN_M2".into(),
                },
            ],
        };
        assert!(ai.env(None).is_err(), "token missing");
        unsafe { std::env::set_var("TED_TEST_TOKEN_M2", "secret") };
        let env = ai.env(Some("m2")).unwrap();
        assert!(env.contains(&("OPENAI_BASE_URL".into(), "https://gw.example/v1".into())));
        assert!(env.contains(&("OPENAI_API_KEY".into(), "secret".into())));
        assert!(env.contains(&("TED_AI_MODEL".into(), "m2".into())));
        assert!(ai.env(Some("nope")).is_err());
        assert!(AiConfig::default().env(None).unwrap().is_empty());
    }

    #[test]
    fn uuid_has_v4_shape() {
        let u = new_uuid();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert_ne!(u, new_uuid());
    }

    #[test]
    fn story_is_found_from_the_work_request_folder() {
        let dir = Path::new("/s/work/ABC-12/request");
        assert_eq!(story_of(dir).as_deref(), Some("ABC-12"));
        assert_eq!(story_of(Path::new("/s/review-tasks/x")), None);
        assert_eq!(story_of(Path::new("/s/other/ABC-12/request")), None);
    }

    #[test]
    fn placeholders_are_replaced() {
        let dir = Path::new("/s/review-tasks/r1");
        assert_eq!(
            expand("{task}", dir, "r1"),
            dir.join("TASK.md").to_string_lossy()
        );
        assert_eq!(
            expand("run {run} in {dir}", dir, "r1"),
            format!("run r1 in {}", dir.display())
        );
    }

    #[test]
    fn label_defaults_to_program_name() {
        let c = AgentConfig {
            command: vec!["/usr/bin/copilot".into(), "-p".into()],
            ..Default::default()
        };
        assert_eq!(c.label(), "copilot");
    }

    #[test]
    fn scripts_quote_arguments() {
        let cmd = vec!["copilot".to_string(), "-p".into(), "say \"hi\" 50%".into()];
        let win = terminal_script(true, Path::new("C:\\t"), &cmd, Path::new("C:\\t\\x.exit"));
        assert!(
            win.contains("call \"copilot\" \"-p\" \"say \\\"hi\\\" 50%%\""),
            "{win}"
        );
        assert!(win.contains("\r\n"));
        let sh = terminal_script(false, Path::new("/t"), &cmd, Path::new("/t/x.exit"));
        assert!(sh.contains("'copilot' '-p' 'say \"hi\" 50%'"), "{sh}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn background_run_streams_log_and_records_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("work/ABC-1/request");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("TASK.md"), "x").unwrap();
        let launcher = Arc::new(Launcher::new(tmp.path()));
        let config = AgentConfig {
            command: vec![
                "sh".into(),
                "-c".into(),
                "echo merhaba; echo err >&2; exit 3".into(),
                "fixture".into(),
                "--session-id".into(),
                "{session}".into(),
            ],
            name: "Claude".into(),
            ..Default::default()
        };
        let run = launcher.start(&config, &dir, None, None).unwrap();
        assert_eq!(run.story.as_deref(), Some("ABC-1"));
        let mut done = launcher.get(&run.id).unwrap();
        for _ in 0..100 {
            if done.status != RunStatus::Running {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            done = launcher.get(&run.id).unwrap();
        }
        assert_eq!(done.status, RunStatus::Failed);
        assert_eq!(done.exit_code, Some(3));
        let (log, next) = launcher.read_log(&run.id, 0).unwrap();
        assert!(log.contains("merhaba") && log.contains("err"), "{log}");
        assert_eq!(launcher.read_log(&run.id, next).unwrap().0, "");
        let work = work::Store::new(tmp.path()).load("ABC-1").unwrap();
        assert_eq!(work.sessions.len(), 1);
        assert!(work.sessions[0].ended_at.is_some());
        assert_ne!(work.sessions[0].external_id, run.id);
        assert_eq!(work.sessions[0].run_id.as_deref(), Some(run.id.as_str()));
        assert_eq!(
            run.work_session_id.as_deref(),
            Some(work.sessions[0].id.as_str())
        );
        assert_eq!(launcher.list().unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_kills_the_command() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("t");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("TASK.md"), "x").unwrap();
        let launcher = Arc::new(Launcher::new(tmp.path()));
        let config = AgentConfig {
            command: vec!["sleep".into(), "30".into()],
            ..Default::default()
        };
        let run = launcher.start(&config, &dir, None, None).unwrap();
        launcher.stop(&run.id).unwrap();
        for _ in 0..100 {
            if launcher.get(&run.id).unwrap().status != RunStatus::Running {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(launcher.get(&run.id).unwrap().status, RunStatus::Stopped);
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;

    #[test]
    fn urls_lose_credentials_and_hints_state_their_source() {
        assert_eq!(
            strip_userinfo("https://user:secret@git.example.com/scm/p/r.git"),
            "https://git.example.com/scm/p/r.git"
        );
        assert_eq!(strip_userinfo("git@host:p/r.git"), "git@host:p/r.git");
        let dir = std::env::temp_dir().join(format!("ted-origin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["init", "-q"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args([
                    "remote",
                    "add",
                    "origin",
                    "https://u:p@git.example.com/p/b.git",
                ])
                .status()
                .unwrap();
        }
        let mut repos = std::collections::BTreeMap::new();
        repos.insert(
            "a".to_string(),
            AgentRepo {
                origin_url: Some("https://tok:en@git.example.com/p/a.git".into()),
                path: None,
            },
        );
        repos.insert("none".to_string(), AgentRepo::default());
        if ok {
            repos.insert(
                "b".to_string(),
                AgentRepo {
                    origin_url: None,
                    path: Some(dir.clone()),
                },
            );
        }
        let hints = origin_hints(&repos);
        assert!(hints.contains("- a: https://git.example.com/p/a.git (ayarda doğrulanmış"));
        assert!(!hints.contains("none"));
        if ok {
            assert!(hints.contains(
                "- b: https://git.example.com/p/b.git (yerel klondan okundu, ayarla doğrulanmadı)"
            ));
        }
        for secret in ["tok", "en@", "u:p", "secret"] {
            assert!(!hints.contains(secret), "{secret}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
    fn record(launcher: &Launcher, id: &str, status: RunStatus) {
        launcher
            .save(&Run {
                id: id.into(),
                name: "claude".into(),
                mode: RunMode::Background,
                dir: PathBuf::from("/work"),
                command: vec![],
                status,
                exit_code: None,
                started_at: now(),
                finished_at: None,
                duration_secs: None,
                log: PathBuf::new(),
                story: None,
                work_session_id: None,
                error: None,
            })
            .unwrap();
    }

    #[test]
    fn the_run_inventory_is_strict_and_only_an_idle_one_allows_a_close() {
        let state = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(state.path());
        assert!(launcher.ensure_idle().is_ok(), "no records at all");
        record(&launcher, "20270102-100000-1", RunStatus::Done);
        assert!(launcher.ensure_idle().is_ok());
        // A leftover that is not a record is no reason to stop.
        std::fs::write(state.path().join("agent-runs/x.tmp"), b"half").unwrap();
        assert!(launcher.ensure_idle().is_ok());
        record(&launcher, "20270102-100000-2", RunStatus::Running);
        assert_eq!(launcher.ensure_idle().unwrap_err(), "agent: claude");
        // One unreadable record is an unknown state: `list` skips it, the strict
        // inventory (and with it every close) refuses.
        std::fs::remove_file(state.path().join("agent-runs/20270102-100000-2.json")).unwrap();
        std::fs::write(
            state.path().join("agent-runs/20270102-100000-3.json"),
            b"{not json",
        )
        .unwrap();
        assert_eq!(
            launcher.list().unwrap().len(),
            1,
            "the lenient list hides it"
        );
        let text = launcher.ensure_idle().unwrap_err();
        assert!(
            text.starts_with("ertelendi:") && text.contains("20270102-100000-3"),
            "{text}"
        );
    }
}
