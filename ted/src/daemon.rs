//! `ted daemon`: a loopback-only HTTP server for the local UI plus a scheduler
//! that prepares the day's worklog at `worklog.run_at` and, when automatic
//! sending is on (config + UI switch), sends it once and shows a notification.

use crate::config::TedConfig;
use crate::radar_bridge::{RadarBridge, ReadRequest, WriteRequest};
use crate::read_cache::ReadCache;
use crate::{
    analyzer, compare, deploy, issues, jenkins, pr_gate, prs, releases, review_task, sessions,
    trace, triage, work, worklog,
};
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{Path as UrlPath, Query, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

const INDEX_HTML: &str = include_str!("../ui/index.html");
const APP_JS: &str = include_str!("../ui/dist/app.js");
const PROJECT_EDITOR_JS: &str = include_str!("../ui/dist/project-editor.js");
const STYLE_CSS: &str = include_str!("../ui/style.css");

/// How often the scheduler wakes up, and how long it waits after a failed prepare.
const TICK: Duration = Duration::from_secs(30);
const RETRY_AFTER: Duration = Duration::from_secs(600);
/// How long shutdown lets background steps finish, and how much longer a write in progress.
const DRAIN_GRACE: Duration = Duration::from_secs(5);
const DRAIN_WRITE: Duration = Duration::from_secs(15);

pub struct App {
    output: crate::output::OutputLog,
    config: TedConfig,
    config_path: PathBuf,
    /// Directory from which radar resolves its settings.
    radar_cwd: PathBuf,
    store: worklog::Store,
    session_store: sessions::Store,
    work_store: work::Store,
    token: String,
    runtime_id: String,
    port: u16,
    /// Serializes prepare/edit/send so two requests never race on one draft.
    worklog_lock: Mutex<()>,
    scheduler: Mutex<SchedulerState>,
    settings: Mutex<Settings>,
    settings_path: PathBuf,
    compare_cache: compare::Cache,
    compare_store: compare::store::Store,
    /// Serializes git actions and config writes.
    git_lock: Mutex<()>,
    drafts: prs::DraftStore,
    review_tasks: review_task::Store,
    launcher: Arc<crate::agent_run::Launcher>,
    gate_store: pr_gate::Store,
    /// Serializes PR gate runs (timer and "run now").
    gate_lock: Mutex<()>,
    gate_error: Mutex<Option<String>>,
    /// Unsaved editor files last reported by the UI (the only place they live).
    editor_state: std::sync::Mutex<Option<(Vec<String>, std::time::Instant)>>,
    deploy_store: deploy::Store,
    /// Serializes deploy checks and deploys, so one task is never deployed twice.
    deploy_lock: Mutex<()>,
    jenkins_store: jenkins::Store,
    /// Serializes Jenkins checks so events are never reported twice.
    jenkins_lock: Mutex<()>,
    workflow_wake: tokio::sync::Notify,
    /// Set once when this server stops: background loops start no new work.
    stopping: tokio::sync::watch::Sender<bool>,
    /// Signalled after a self-update replaced ted.exe; the server stops and restarts.
    restart: tokio::sync::Notify,
    /// Ordinary config saves restart only the owned HTTP service, not native PTYs.
    reload: tokio::sync::Notify,
    pending_config: Arc<Mutex<Option<TedConfig>>>,
    /// Radar reads shown in the UI (lists, details); see `[daemon] cache_seconds`.
    cache: ReadCache,
    state_dir: PathBuf,
    analyzer_reports: analyzer::ReportStore,
    analyzer_queries: analyzer::QueryStore,
    analyzer_jobs: std::sync::Mutex<AnalyzerJobs>,
}

/// Running and finished Graylog analyzer scans; only the newest few are kept.
#[derive(Default)]
struct AnalyzerJobs {
    next: u64,
    jobs: Vec<(String, Arc<AnalyzerJob>)>,
}

struct AnalyzerJob {
    cancel: std::sync::atomic::AtomicBool,
    state: std::sync::Mutex<AnalyzerJobState>,
}

#[derive(Default)]
struct AnalyzerJobState {
    progress: analyzer::Progress,
    result: Option<std::result::Result<Arc<analyzer::RunResult>, String>>,
}

/// Switches the user can flip in the UI; defaults come from `[worklog]` and `[pr_gate]`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Settings {
    pub auto_send: bool,
    pub notify: bool,
    /// Automatic PR approval; missing in older settings files.
    #[serde(default)]
    pub pr_gate: Option<bool>,
    /// Automatic deploy; unset follows `[deploy] auto`.
    #[serde(default)]
    pub auto_deploy: Option<bool>,
}

impl Settings {
    fn load(path: &std::path::Path, cfg: &TedConfig) -> Self {
        let mut settings = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Self>(&text).ok())
            .unwrap_or(Self {
                auto_send: cfg.worklog.auto_send,
                notify: cfg.worklog.notify,
                pr_gate: None,
                auto_deploy: None,
            });
        settings.pr_gate.get_or_insert(cfg.pr_gate.enabled);
        settings
    }

    fn pr_gate(&self) -> bool {
        self.pr_gate.unwrap_or(false)
    }
}

#[derive(Default)]
struct SchedulerState {
    last_attempt: Option<Instant>,
    last_error: Option<String>,
}

#[derive(Clone)]
pub struct Options {
    pub config: TedConfig,
    /// The ted.toml this daemon was started from (edited by the settings screen).
    pub config_path: PathBuf,
    pub radar_cwd: PathBuf,
    pub state_dir: PathBuf,
    /// Open the tokenised UI address in the default browser after start.
    pub open_browser: bool,
    /// Reuse the session token from daemon.url (restart after a self-update), so an
    /// open UI tab keeps working.
    pub keep_session: bool,
}

/// How the daemon ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Stopped,
    /// ted.exe was replaced by a self-update; start the new one.
    Restart,
    /// Rebuild the same-origin daemon with validated settings; keep the desktop alive.
    Reload,
}

/// The token in a previous daemon.url, if it looks like one this daemon created.
/// The `version` a TED daemon on `port` reports (needs the token saved in daemon.url).
/// `None` when nothing answers or the answer is not understood; never blocks long.
pub fn running_version(state_dir: &std::path::Path, port: u16) -> Option<String> {
    use std::io::{Read, Write};
    let token = previous_token(&state_dir.join("daemon.url"))?;
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let timeout = Duration::from_secs(2);
    let mut stream = std::net::TcpStream::connect_timeout(&addr, timeout).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    stream
        .write_all(
            format!(
                "GET /api/status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .ok()?;
    let mut text = String::new();
    stream.read_to_string(&mut text).ok()?;
    let body = text.get(text.find('{')?..=text.rfind('}')?)?;
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    value.get("version")?.as_str().map(str::to_string)
}

fn previous_token(url_file: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(url_file).ok()?;
    let token = text.trim().split_once("#token=")?.1;
    (token.len() == 48 && token.bytes().all(|b| b.is_ascii_hexdigit())).then(|| token.to_string())
}

/// Best effort; the address is printed and written to daemon.url anyway.
fn open_in_browser(url: &str) {
    #[cfg(windows)]
    let result = crate::background_process::command("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = std::process::Command::new("xdg-open")
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Err(error) = result {
        eprintln!("Cannot open the browser ({error}); open the address above yourself.");
    }
}

fn random_token() -> Result<String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes)
        .map_err(|e| anyhow::anyhow!("Cannot create a session token: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The address of a TED daemon already serving on `port`, if the port is taken by one:
/// the saved daemon.url must point at it and the UI page must answer.
async fn running_daemon(url_file: &std::path::Path, port: u16) -> Option<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let url = std::fs::read_to_string(url_file).ok()?.trim().to_string();
    previous_token(url_file)?;
    if !url.starts_with(&format!("http://127.0.0.1:{port}/")) {
        return None;
    }
    let probe = async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .ok()?;
        stream
            .write_all(
                format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .ok()?;
        let mut head = [0u8; 12];
        stream.read_exact(&mut head).await.ok()?;
        head.starts_with(b"HTTP/1.1 200").then_some(())
    };
    tokio::time::timeout(Duration::from_secs(2), probe)
        .await
        .ok()
        .flatten()?;
    Some(url)
}

pub async fn run(options: Options) -> Result<Exit> {
    run_loop(options, None, None, None).await
}

/// Owned desktop server: report readiness once, keep the same native window on a config reload,
/// and stop when the desktop explicitly exits.
pub async fn run_desktop(
    options: Options,
    ready: std::sync::mpsc::Sender<String>,
    stop: tokio::sync::oneshot::Receiver<()>,
) -> Result<Exit> {
    run_loop(options, Some(ready), Some(stop), None).await
}

/// Desktop-only display subscription; no HTTP request, token or IPC is
/// needed by the separate native status child. Keep it across config reloads.
pub async fn run_desktop_with_status(
    options: Options,
    ready: std::sync::mpsc::Sender<String>,
    stop: tokio::sync::oneshot::Receiver<()>,
    status: tokio::sync::watch::Sender<crate::statusbar::StatusSnapshot>,
) -> Result<Exit> {
    run_loop(options, Some(ready), Some(stop), Some(status)).await
}

async fn run_loop(
    mut options: Options,
    mut ready: Option<std::sync::mpsc::Sender<String>>,
    stop: Option<tokio::sync::oneshot::Receiver<()>>,
    desktop_status: Option<tokio::sync::watch::Sender<crate::statusbar::StatusSnapshot>>,
) -> Result<Exit> {
    let url_file = options.state_dir.join("daemon.url");
    let token = options
        .keep_session
        .then(|| previous_token(&url_file))
        .flatten()
        .map_or_else(random_token, Ok)?;
    let stop = stop.map(|receiver| Arc::new(Mutex::new(receiver)));
    let launcher = Arc::new(crate::agent_run::Launcher::new(&options.state_dir));
    let pending_config = Arc::new(Mutex::new(None));
    let output = crate::output::OutputLog::shared();
    loop {
        let exit = run_inner(
            options.clone(),
            ready.take(),
            stop.clone(),
            token.clone(),
            Arc::clone(&launcher),
            Arc::clone(&pending_config),
            output.clone(),
            desktop_status.clone(),
        )
        .await?;
        if exit != Exit::Reload {
            return Ok(exit);
        }
        options.config = pending_config
            .lock()
            .await
            .take()
            .context("Missing validated reload config")?;
        // Origin, token, filesystem state and live launcher handles stay the same.
        options.keep_session = true;
        options.open_browser = false;
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_inner(
    options: Options,
    ready: Option<std::sync::mpsc::Sender<String>>,
    stop: Option<Arc<Mutex<tokio::sync::oneshot::Receiver<()>>>>,
    token: String,
    launcher: Arc<crate::agent_run::Launcher>,
    pending_config: Arc<Mutex<Option<TedConfig>>>,
    output: crate::output::OutputLog,
    desktop_status: Option<tokio::sync::watch::Sender<crate::statusbar::StatusSnapshot>>,
) -> Result<Exit> {
    let port = options.config.daemon.port;
    let settings_path = options.state_dir.join("settings.json");
    let url_file = options.state_dir.join("daemon.url");
    // Keep the first successful bind. A throwaway async listener followed
    // by a second bind can leave the Windows networking driver with lingering
    // socket registrations and needlessly races another process for the port.
    let initial_listener = if !options.keep_session {
        match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => Some(listener),
            Err(_) => {
                if let Some(url) = running_daemon(&url_file, port).await {
                    if ready.is_some() {
                        anyhow::bail!(
                            "TED daemon is already running. Stop the separately started daemon before launching the desktop."
                        );
                    }
                    println!("TED daemon is already running: {url}");
                    if let Some(old) = running_version(&options.state_dir, port)
                        && old != crate::selfupdate::version()
                    {
                        println!(
                            "WARNING: the running TED is {old}, this one is {}. Stop the running ted process to use the new version.",
                            crate::selfupdate::version()
                        );
                    }
                    if options.open_browser {
                        open_in_browser(&url);
                    }
                    println!("To restart it (e.g. after an update), stop that ted process first.");
                    return Ok(Exit::Stopped);
                }
                None
            }
        }
    } else {
        None
    };
    let settings = Settings::load(&settings_path, &options.config);
    let cache_ttl = Duration::from_secs(options.config.daemon.cache_seconds);
    let app = Arc::new(App {
        output,
        settings: Mutex::new(settings),
        settings_path,
        store: worklog::Store::new(&options.state_dir),
        session_store: sessions::Store::new(&options.state_dir),
        work_store: work::Store::new(&options.state_dir),
        compare_cache: compare::Cache::default(),
        compare_store: compare::store::Store::new(&options.state_dir),
        git_lock: Mutex::new(()),
        drafts: prs::DraftStore::new(&options.state_dir),
        review_tasks: review_task::Store::new(&options.state_dir),
        launcher,
        gate_store: pr_gate::Store::new(&options.state_dir),
        gate_lock: Mutex::new(()),
        gate_error: Mutex::new(None),
        editor_state: std::sync::Mutex::new(None),
        deploy_store: deploy::Store::new(&options.state_dir),
        deploy_lock: Mutex::new(()),
        jenkins_store: jenkins::Store::new(&options.state_dir),
        jenkins_lock: Mutex::new(()),
        config: options.config,
        config_path: options.config_path,
        radar_cwd: options.radar_cwd,
        token,
        runtime_id: random_token()?,
        port,
        worklog_lock: Mutex::new(()),
        scheduler: Mutex::new(SchedulerState::default()),
        workflow_wake: tokio::sync::Notify::new(),
        stopping: tokio::sync::watch::Sender::new(false),
        restart: tokio::sync::Notify::new(),
        reload: tokio::sync::Notify::new(),
        pending_config,
        cache: ReadCache::new(cache_ttl),
        state_dir: options.state_dir.clone(),
        analyzer_reports: analyzer::ReportStore::new(&options.state_dir),
        analyzer_queries: analyzer::QueryStore::new(&options.state_dir),
        analyzer_jobs: std::sync::Mutex::new(AnalyzerJobs::default()),
    });
    app.launcher.recover();
    app.output
        .start(
            crate::output::Channel::Ted,
            "TED ayarları etkinleştirildi",
            None,
        )
        .finish(crate::output::Status::Success, None);
    let listener = match initial_listener {
        Some(listener) => listener,
        None => bind(port).await?,
    };
    let url = format!("http://127.0.0.1:{port}/#token={}", app.token);
    std::fs::create_dir_all(&options.state_dir).ok();
    if let Err(error) = std::fs::write(&url_file, &url) {
        eprintln!("Cannot write {}: {error}", url_file.display());
    }
    if let Some(ready) = ready {
        // A failed send means the desktop could not start; never leave an orphan server.
        ready
            .send(url.clone())
            .map_err(|_| anyhow::anyhow!("Desktop startup cancelled"))?;
        println!("TED desktop daemon ready on 127.0.0.1:{port}");
    } else {
        println!("TED daemon: {url}");
    }
    if options.open_browser {
        open_in_browser(&url);
    }
    if settings.auto_send {
        println!(
            "Worklogs are prepared and sent at {} on workdays (automatic sending is on; switch it off in the UI).",
            app.config.worklog.run_at
        );
    } else {
        println!(
            "Worklog drafts are prepared at {} on workdays; send them from the UI.",
            app.config.worklog.run_at
        );
    }

    // At shutdown `writers`, which can change other systems, are drained; `readers` are aborted.
    let mut writers = tokio::task::JoinSet::new();
    let mut readers = tokio::task::JoinSet::new();
    writers.spawn(scheduler(Arc::clone(&app)));
    if let Some(tx) = &desktop_status {
        readers.spawn(native_status_loop(Arc::clone(&app), tx.clone()));
    }
    // Günüm is local-first. Avoid speculative Jira/PR/live/git reads at startup;
    // explicitly enabled scheduler/PR/deploy/Jenkins tasks retain their behavior.
    if app.config.pr_gate.has_auto_rules() {
        println!(
            "PR auto-approve checks every {} min while it is on in the UI (now {}).",
            app.config.pr_gate.interval_minutes,
            if settings.pr_gate() { "on" } else { "off" }
        );
        writers.spawn(gate_loop(Arc::clone(&app)));
    }
    if app.config.deploy.enabled {
        writers.spawn(deployer(Arc::clone(&app)));
    }
    if app.config.workflows.runner {
        println!(
            "Workflow runner on ({}); agent start is {}.",
            app.config.workflows.directory.display(),
            if app.config.workflows.start_agent {
                "on"
            } else {
                "off"
            }
        );
        writers.spawn(workflow_loop(Arc::clone(&app)));
    }
    if app.config.jenkins.enabled && app.config.jenkins.auto_poll {
        println!(
            "Jenkins is watched read-only every {} s ({} job entries).",
            app.config.jenkins.interval_seconds,
            app.config.jenkins.jobs.len()
        );
        readers.spawn(jenkins_watcher(Arc::clone(&app)));
    }
    if app.config.update.enabled && crate::selfupdate::current_tag().is_some() {
        readers.spawn(updater(Arc::clone(&app)));
    }
    let exit = Arc::new(std::sync::Mutex::new(Exit::Stopped));
    let shutdown = {
        let app = Arc::clone(&app);
        let exit = Arc::clone(&exit);
        async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = async {
                    match stop {
                        Some(rx) => { let _ = (&mut *rx.lock().await).await; }
                        None => std::future::pending::<()>().await,
                    }
                } => {}
                () = app.restart.notified() => {
                    *exit.lock().unwrap() = Exit::Restart;
                }
                () = app.reload.notified() => {
                    // Start nothing new, then let running mutations reach their persisted result before
                    // cancelling periodic tasks and replacing the settings snapshot.
                    app.stopping.send_replace(true);
                    let _worklog = app.worklog_lock.lock().await;
                    let _git = app.git_lock.lock().await;
                    let _gate = app.gate_lock.lock().await;
                    let _deploy = app.deploy_lock.lock().await;
                    *exit.lock().unwrap() = Exit::Reload;
                }
            }
            app.stopping.send_replace(true);
        }
    };
    let served = axum::serve(listener, router(Arc::clone(&app)))
        .with_graceful_shutdown(shutdown)
        .await;
    // Also when serving itself failed.
    app.stopping.send_replace(true);
    readers.shutdown().await;
    drain(writers, DRAIN_GRACE, DRAIN_WRITE).await;
    if let Some(tx) = desktop_status {
        tx.send_replace(crate::statusbar::StatusSnapshot::default());
    }
    served.context("Daemon server failed")?;
    let result = *exit.lock().unwrap();
    Ok(result)
}

/// Lets background steps finish for `grace`. After that a step that only reads is aborted at
/// once, and one that is writing to another system gets up to `write_limit` more: aborting
/// kills its radar child, and then nobody knows whether the write happened. These limits cover
/// background steps only: open HTTP requests, and before a reload the running mutations, are
/// awaited first and have no limit here.
async fn drain(mut tasks: tokio::task::JoinSet<()>, grace: Duration, write_limit: Duration) {
    let finished =
        tokio::time::timeout(grace, async { while tasks.join_next().await.is_some() {} }).await;
    if finished.is_err() {
        let paused = tokio::time::timeout(write_limit, crate::radar_bridge::pause_writes()).await;
        if paused.is_err() {
            eprintln!(
                "A write did not finish within {} s of shutdown and was stopped.",
                (grace + write_limit).as_secs()
            );
        }
        tasks.shutdown().await;
    }
}

/// After a self-update restart the old process may still hold the port for a moment.
async fn bind(port: u16) -> Result<tokio::net::TcpListener> {
    let mut attempt = 0;
    loop {
        match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => return Ok(listener),
            Err(_) if attempt < 20 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("Cannot listen on 127.0.0.1:{port}"));
            }
        }
    }
}

/// Checks for a new release shortly after start and then every `update.interval_hours`.
/// Read-only: it never installs, writes files or restarts. A new release is only
/// announced (once per tag); installing is the user's explicit `ted update` /
/// update button, so open terminals and running work are never interrupted.
async fn updater(app: Arc<App>) {
    tokio::time::sleep(Duration::from_secs(20)).await;
    let every = Duration::from_secs(u64::from(app.config.update.interval_hours) * 3600);
    let mut announced: Option<String> = None;
    loop {
        let config = app.config.clone();
        let state_dir = app.state_dir.clone();
        let result = tokio::task::spawn_blocking(move || {
            crate::update::run(&config, &state_dir, true, false)
        })
        .await;
        match result {
            Ok(Ok(report)) => {
                let newer = report
                    .tools
                    .iter()
                    .any(|t| t.tool == "ted" && t.result == "available");
                if newer && announced.as_deref() != Some(report.latest.as_str()) {
                    announced = Some(report.latest.clone());
                    println!("New release available: {}", report.latest);
                    crate::notify::show(
                        format!("Yeni sürüm hazır: {}", report.latest),
                        "Ayarlar > Güncellemeler'den güvenle kur; açık terminaller ve işler kendiliğinden kapanmaz.".to_string(),
                    )
                    .await;
                }
                if newer {
                    auto_update_step(&app).await;
                }
            }
            Ok(Err(error)) => eprintln!("Update check failed: {error:#}"),
            Err(error) => eprintln!("Update check failed: {error}"),
        }
        tokio::time::sleep(every).await;
    }
}

/// Opt-in background steps after a check. Both stop at any closed gate and
/// retry on the next interval; neither ever closes a session.
async fn auto_update_step(app: &Arc<App>) {
    let cfg = &app.config.update;
    if !(cfg.auto_prepare || cfg.auto_install) {
        return;
    }
    let Some(expected) = crate::update::status(&app.state_dir).expected_release() else {
        return;
    };
    // A release that already failed, or was rolled back, is never retried by itself.
    if crate::update_apply::last_result(&app.state_dir).is_some_and(|r| {
        r.tag == expected.tag
            && matches!(
                r.state.as_str(),
                "failed" | "rolled_back" | "rollback_failed"
            )
    }) {
        return;
    }
    let prepared = crate::update::status(&app.state_dir)
        .prepared_cache
        .is_some();
    if !prepared && (cfg.auto_prepare || cfg.auto_install) {
        let (config, state_dir, release) =
            (app.config.clone(), app.state_dir.clone(), expected.clone());
        match tokio::task::spawn_blocking(move || {
            crate::update::prepare(&config, &state_dir, &release)
        })
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                eprintln!("Update preparation failed: {e:#}");
                return;
            }
            Err(e) => {
                eprintln!("Update preparation failed: {e}");
                return;
            }
        }
    }
    if cfg.auto_install
        && crate::update::status(&app.state_dir)
            .prepared_cache
            .is_some()
    {
        match request_apply(app, &expected) {
            Ok(()) => println!("Installing {} and reopening TED.", expected.tag),
            Err(reason) => println!("Automatic install deferred: {reason}"),
        }
    }
}

pub fn router(app: Arc<App>) -> Router {
    let api = Router::new()
        .route("/status", get(status))
        .route(
            "/performance/sample",
            get(crate::live_performance::current_sample),
        )
        .route("/output", get(output_snapshot))
        .route("/activity", get(activity_summary))
        .route("/issues", get(list_issues))
        .route("/morning", get(morning_status))
        .route("/workspace", post(workspace_action))
        .route("/project", post(project_action))
        .route("/issues/{key}", get(issue_detail))
        .route("/issues/{key}/dev", get(issue_dev))
        .route("/work/{key}", get(get_work))
        .route("/work/{key}/packages/{id}", post(set_work_package))
        .route("/work/{key}/notes", post(add_work_note))
        .route("/worklog/{date}", get(get_draft).put(save_draft))
        .route("/worklog/{date}/inventory", get(worklog_inventory))
        .route(
            "/worklog/{date}/reconcile/preview",
            post(worklog_reconcile_preview).layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route("/worklog/{date}/logged", get(logged_worklogs))
        .route("/worklog/{date}/prepare", post(prepare_draft))
        .route("/worklog/{date}/preview", get(preview_worklog))
        .route("/worklog/{date}/send", post(send_draft))
        .route("/sessions/{date}", get(list_sessions).post(add_session))
        .route(
            "/sessions/{date}/{id}",
            axum::routing::delete(remove_session),
        )
        .route("/sessions/{date}/{id}/apply", post(apply_session))
        .route("/settings", get(get_settings).put(put_settings))
        .route("/config", get(get_config).put(put_config))
        .route("/doctor", get(local_doctor))
        .route("/doctor/summary", get(local_doctor_summary))
        .route("/update", get(update_status))
        .route("/update/check", post(update_check))
        .route("/update/prepare", post(update_prepare))
        .route("/update/install", post(update_install))
        .route("/ui/editor-state", post(ui_editor_state))
        .route("/update/apply", post(update_apply))
        .route("/update/open-folder", post(update_open_folder))
        .route("/update/resolve", post(update_resolve))
        .route("/doctor/connections", post(doctor_connections))
        .route("/doctor/jira", post(doctor_jira_connection))
        .route("/config/validate", post(validate_config))
        .route("/config/fields", post(config_fields))
        .route("/config/apply", post(config_apply))
        .route(
            "/config/claude-mcp",
            get(claude_mcp_preview).post(claude_mcp_apply),
        )
        .route("/support/bundle", post(support_bundle))
        .route("/deploy", get(deploy_state))
        .route("/deploy/refresh", post(deploy_refresh))
        .route("/deploy/evidence-summary", post(deploy_evidence_summary))
        .route("/deploy/{env}/{key}/check", post(deploy_check))
        .route("/deploy/{env}/{key}/resolve", post(deploy_resolve))
        .route("/deploy/{env}/{key}", post(deploy_now))
        .route("/jenkins", get(jenkins_state))
        .route("/jenkins/refresh", post(jenkins_refresh))
        .route("/jenkins/log", get(jenkins_log))
        .route("/live", get(list_live))
        .route("/live/{service}", put(set_live))
        .route(
            "/releases/check",
            get(last_release_check).post(check_releases),
        )
        .route("/triage", get(triage_state))
        .route("/pods", get(pods_list))
        .route("/pods/logs", get(pods_logs))
        .route("/pods/exceptions", get(pods_exceptions))
        .route("/confluence/config", get(confluence_config))
        .route("/confluence", post(confluence_action))
        .route("/files", get(files_list))
        .route("/files/read", get(files_read))
        .route("/files/open", post(files_open))
        .route("/agent", get(agent_state))
        .route("/agent/inventory", get(agent_inventory))
        .route(
            "/ai-ui/preview",
            post(ai_ui_preview).layer(axum::extract::DefaultBodyLimit::max(26 * 1024)),
        )
        .route("/agent/runs", post(agent_start))
        .route("/agent/runs/{id}/log", get(agent_log))
        .route("/agent/runs/{id}/stop", post(agent_stop))
        .route(
            "/log-inspect/{operation}",
            post(log_inspect).layer(axum::extract::DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/trace/config", get(trace_config))
        .route("/trace/search", post(trace_search))
        .route("/analyzer/config", get(analyzer_config))
        .route("/analyzer/queries", post(analyzer_save_query))
        .route(
            "/analyzer/queries/{id}",
            axum::routing::delete(analyzer_delete_query),
        )
        .route("/analyzer/run", post(analyzer_run))
        .route("/analyzer/jobs/{id}", get(analyzer_job))
        .route("/analyzer/jobs/{id}/cancel", post(analyzer_cancel))
        .route(
            "/analyzer/reports",
            get(analyzer_reports).post(analyzer_save_report),
        )
        .route(
            "/analyzer/reports/{id}",
            get(analyzer_report)
                .patch(analyzer_patch_report)
                .delete(analyzer_delete_report),
        )
        .route("/prs", get(list_prs))
        .route("/prs/{project}/{repo}/{id}", get(pr_detail))
        .route("/prs/{project}/{repo}/{id}/diff", get(pr_diff))
        .route("/prs-diff-filter", get(pr_diff_filter))
        .route(
            "/prs/{project}/{repo}/{id}/drafts",
            get(pr_drafts).put(save_pr_drafts),
        )
        .route(
            "/prs/{project}/{repo}/{id}/drafts/task",
            get(pr_draft_task).post(request_pr_drafts),
        )
        .route(
            "/prs/{project}/{repo}/{id}/drafts/publish-preview",
            post(preview_pr_drafts),
        )
        .route(
            "/prs/{project}/{repo}/{id}/drafts/publish",
            post(publish_pr_drafts),
        )
        .route(
            "/prs/{project}/{repo}/{id}/approve-preview",
            get(approve_pr_preview),
        )
        .route("/prs/{project}/{repo}/{id}/approve", post(approve_pr))
        .route("/approvals", get(approvals_list))
        .route("/approvals/{id}", get(approval_show))
        .route("/approvals/{id}/approve", post(approval_approve))
        .route("/approvals/{id}/reject", post(approval_reject))
        .route("/approvals/{id}/edit", post(approval_edit))
        .route("/workflow-runs", get(workflow_runs))
        .route("/workflow-runs/{id}", get(workflow_status))
        .route("/workflow-runs/{id}/resume", post(workflow_resume))
        .route("/workflow-runs/{id}/abandon", post(workflow_abandon))
        .route("/workflow/trigger", post(workflow_trigger))
        .route("/workflow/triggers", get(workflow_triggers))
        .route("/epic-pr/check", post(epic_pr_check))
        .route("/epic-integration/check", post(epic_integration_check))
        .route("/pr-gate", get(gate_state))
        .route("/pr-gate/run", post(gate_run))
        .route("/compare/config", get(compare_config))
        .route("/compare/index", get(compare_index))
        .route("/compare/overview", get(compare_overview))
        .route(
            "/compare/gitdetail/{service}/{comparison}/{side}",
            get(compare_git_detail),
        )
        .route("/compare/diff/{service}/{comparison}", get(compare_diff))
        .route("/compare/apply", post(compare_apply))
        .route("/compare/save-lines", post(compare_save_lines))
        .route(
            "/compare/git/{service}/{comparison}/{side}",
            get(compare_git_state).post(compare_git_action),
        )
        .route(
            "/compare/git/{service}/{comparison}/{side}/conflict",
            get(compare_git_conflict),
        )
        .route(
            "/compare/git/{service}/{comparison}/{side}/preview",
            post(compare_git_preview),
        )
        .route("/compare/story/{key}", get(compare_story))
        .route("/compare/history", get(compare_history))
        .route("/compare/history/{id}/undo", post(compare_undo))
        .route(
            "/compare/exclusions",
            get(compare_exclusions).put(save_compare_exclusions),
        )
        .layer(middleware::from_fn_with_state(
            Arc::clone(&app),
            require_token,
        ));
    Router::new()
        .route("/", get(index_page))
        .route(
            "/app.js",
            get(|| async { static_file("text/javascript; charset=utf-8", APP_JS) }),
        )
        .route(
            "/voice-worklet.js",
            get(|| async {
                static_file(
                    "text/javascript; charset=utf-8",
                    include_str!("../desktop-assets/voice-worklet.js"),
                )
            }),
        )
        .route(
            "/voice-capture.js",
            get(|| async {
                static_file(
                    "text/javascript; charset=utf-8",
                    include_str!("../desktop-assets/voice-capture.js"),
                )
            }),
        )
        .route(
            "/project-editor.js",
            get(|| async { static_file("text/javascript; charset=utf-8", PROJECT_EDITOR_JS) }),
        )
        .route(
            "/style.css",
            get(|| async { static_file("text/css; charset=utf-8", STYLE_CSS) }),
        )
        .nest("/api", api)
        .layer(middleware::from_fn_with_state(
            Arc::clone(&app),
            loopback_only,
        ))
        .with_state(app)
}

/// CodeMirror mounts styles lazily. A fresh page nonce permits only those
/// styles; the script, connect and frame policy stays unchanged.
async fn index_page() -> Response {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "UI nonce üretilemedi");
    }
    let nonce = format!("{:032x}", u128::from_le_bytes(bytes));
    let body = INDEX_HTML.replace(
        "</head>",
        &format!("<meta name=\"ted-style-nonce\" content=\"{nonce}\">\n</head>"),
    );
    let policy = format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'nonce-{nonce}'; connect-src 'self'; frame-ancestors 'none'"
    );
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        [(header::CONTENT_SECURITY_POLICY, policy)],
        body,
    )
        .into_response()
}

fn static_file(content_type: &'static str, body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'self'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response()
}

/// Rejects requests whose Host or Origin is not this loopback server (DNS rebinding, CSRF).
async fn loopback_only(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let allowed = [
        format!("127.0.0.1:{}", app.port),
        format!("localhost:{}", app.port),
    ];
    let headers = request.headers();
    let host_ok = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|h| allowed.iter().any(|a| a == h));
    let origin_ok = match headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        None => request.method() == Method::GET,
        Some(origin) => allowed.iter().any(|a| origin == format!("http://{a}")),
    };
    if !host_ok || !origin_ok {
        return error(
            StatusCode::FORBIDDEN,
            "Request is not from the local TED UI",
        );
    }
    next.run(request).await
}

async fn require_token(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let ok = request
        .headers()
        .get("x-ted-token")
        .and_then(|t| t.to_str().ok())
        .is_some_and(|t| constant_time_eq(t.as_bytes(), app.token.as_bytes()));
    if !ok {
        return error(StatusCode::UNAUTHORIZED, "Missing or invalid session token");
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// True for the "someone else holds the claim, nothing was done" fast-fails.
fn is_busy(err: &anyhow::Error) -> bool {
    err.downcast_ref::<crate::file_lock::Busy>().is_some()
}

fn failure(err: anyhow::Error) -> Response {
    if is_busy(&err) {
        let mut response = error(StatusCode::SERVICE_UNAVAILABLE, &format!("{err:#}"));
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return response;
    }
    error(StatusCode::BAD_GATEWAY, &format!("{err:#}"))
}

impl App {
    fn bridge(&self) -> RadarBridge<'_> {
        RadarBridge::new(&self.config.radar, &self.radar_cwd).observed(Some(&self.output))
    }

    fn is_stopping(&self) -> bool {
        *self.stopping.borrow()
    }

    /// Resolves when the server stops. Background loops select on it only *between* steps, so
    /// a step that already started runs to its saved result.
    async fn stopped(&self) {
        // An error needs a dropped sender, and `self` owns it.
        let _ = self.stopping.subscribe().wait_for(|stop| *stop).await;
    }
}

async fn output_snapshot(State(app): State<Arc<App>>) -> Json<crate::output::Snapshot> {
    Json(app.output.snapshot())
}

/// Cheap status-bar summary: running operation names only, no history.
async fn activity_summary(State(app): State<Arc<App>>) -> Json<serde_json::Value> {
    Json(json!({ "active": app.output.active_actions() }))
}

fn update_view(app: &App) -> crate::update::Status {
    let mut status = crate::update::status(&app.state_dir);
    status.auto_prepare = app.config.update.auto_prepare;
    status.auto_install = app.config.update.auto_install;
    status
}

/// Stored result of the last update check and the live terminal host state (no network).
async fn update_status(State(app): State<Arc<App>>) -> Response {
    Json(update_view(&app)).into_response()
}

/// Read-only check against the published releases; installs and restarts nothing.
async fn update_check(State(app): State<Arc<App>>) -> Response {
    update_action(app, true, None).await
}

/// Explicit download only for the currently reviewed exact release. This route
/// cannot acquire the install gate, execute the candidate or restart TED.
async fn update_prepare(
    State(app): State<Arc<App>>,
    Json(request): Json<crate::update::ExpectedRelease>,
) -> Response {
    if !request.valid()
        || crate::update::status(&app.state_dir)
            .expected_release()
            .as_ref()
            != Some(&request)
    {
        return error(
            StatusCode::CONFLICT,
            "Onaylanan paket son denetimle eşleşmiyor; önce güncellemeleri tekrar denetleyin",
        );
    }
    let (config, state_dir) = (app.config.clone(), app.state_dir.clone());
    match tokio::task::spawn_blocking(move || crate::update::prepare(&config, &state_dir, &request))
        .await
    {
        Ok(Ok(_)) => Json(update_view(&app)).into_response(),
        Ok(Err(e)) => failure(e),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// Installs only the exact source/tag/manifest/targets shown by the last successful
/// check. No new independent approval mechanism; existing release gates remain.
async fn update_install(
    State(app): State<Arc<App>>,
    Json(request): Json<crate::update::ExpectedRelease>,
) -> Response {
    let checked = crate::update::status(&app.state_dir).expected_release();
    if !request.valid() || checked.as_ref() != Some(&request) {
        return error(
            StatusCode::CONFLICT,
            "Onaylanan sürüm, manifest veya paket hedefi son denetimle eşleşmiyor; önce güncellemeleri tekrar denetleyin",
        );
    }
    update_action(app, false, Some(request)).await
}

/// Safe in-app update: same exact-release review as install, but the install
/// itself runs in a hidden helper once this desktop has exited.
async fn update_apply(
    State(app): State<Arc<App>>,
    Json(request): Json<crate::update::ExpectedRelease>,
) -> Response {
    match request_apply(&app, &request) {
        Ok(()) => Json(update_view(&app)).into_response(),
        Err(message) => error(StatusCode::CONFLICT, &message),
    }
}

/// How long an editor report stays trustworthy. The UI reports every few
/// seconds; silence means it is unknown whether something is unsaved.
const EDITOR_REPORT_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(20);

/// Unsaved editor text lives only in the web view and is lost when the desktop
/// closes for an update. An update needs a fresh report that nothing is unsaved;
/// an unknown state counts as unsaved.
fn editor_block(
    report: Option<&(Vec<String>, std::time::Instant)>,
    now: std::time::Instant,
) -> Result<(), String> {
    match report {
        None => {
            Err("ertelendi: düzenleyici durumu bilinmiyor; kaydedilmemiş metin olabilir".into())
        }
        Some((_, at)) if now.saturating_duration_since(*at) > EDITOR_REPORT_MAX_AGE => {
            Err("ertelendi: düzenleyici durumu güncel değil; kaydedilmemiş metin olabilir".into())
        }
        Some((files, _)) if !files.is_empty() => Err(format!(
            "ertelendi: kaydedilmemiş dosyalar var ({}). Kaydedin veya kapatın, sonra tekrar deneyin.",
            files.join(", ")
        )),
        Some(_) => Ok(()),
    }
}

#[derive(serde::Deserialize)]
struct EditorState {
    dirty: Vec<String>,
}

async fn ui_editor_state(State(app): State<Arc<App>>, Json(state): Json<EditorState>) -> Response {
    let mut dirty = state.dirty;
    dirty.truncate(50);
    if let Ok(mut slot) = app.editor_state.lock() {
        *slot = Some((dirty, std::time::Instant::now()));
    }
    StatusCode::NO_CONTENT.into_response()
}

fn request_apply(app: &App, request: &crate::update::ExpectedRelease) -> Result<(), String> {
    if crate::selfupdate::current_tag().is_none() {
        return Err("Yerel (etiketsiz) sürüm uygulama içinden güncellenmez".into());
    }
    if !crate::update_apply::desktop_running(&app.state_dir) {
        return Err(
            "Uygulama içi güncelleme yalnız TED masaüstünde çalışır; CLI: ted update".into(),
        );
    }
    // Manual and automatic installs alike: unsaved editor text is never closed over.
    editor_block(
        app.editor_state
            .lock()
            .map_err(|_| "ertelendi: durum okunamadı")?
            .as_ref(),
        std::time::Instant::now(),
    )?;
    let mut busy: Vec<String> = app
        .output
        .active_actions()
        .into_iter()
        .map(str::to_string)
        .collect();
    // Running agent runs (background or in a TED terminal) are not output actions.
    if let Ok(runs) = app.launcher.list() {
        busy.extend(
            runs.iter()
                .filter(|r| r.status == crate::agent_run::RunStatus::Running)
                .map(|r| format!("agent: {}", r.name)),
        );
    }
    let attempt = crate::update_apply::request(&app.state_dir, request, &busy)?;
    let started =
        crate::update_apply::spawn_helper(&app.state_dir, &app.config_path, &app.radar_cwd)
            .and_then(|()| crate::update_apply::request_desktop_exit(&app.state_dir));
    if let Err(e) = started {
        // Withdraw only this attempt, and only while the record proves that
        // nothing happened; another attempt's request is never touched.
        crate::update_apply::cancel_request(&app.state_dir, &attempt, &e.to_string());
        return Err(format!("Güncelleme başlatılamadı: {e:#}"));
    }
    Ok(())
}

/// User-approved way out of an interrupted update (read-only verification).
async fn update_resolve(State(app): State<Arc<App>>) -> Response {
    let state_dir = app.state_dir.clone();
    match tokio::task::spawn_blocking(move || crate::update_apply::resolve_stuck(&state_dir)).await
    {
        Ok(Ok(_)) => Json(update_view(&app)).into_response(),
        Ok(Err(message)) => error(StatusCode::CONFLICT, &message),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn update_open_folder(State(app): State<Arc<App>>) -> Response {
    match crate::update_apply::open_state_folder(&app.state_dir) {
        Ok(()) => Json(json!({"ok":true})).into_response(),
        Err(e) => failure(e),
    }
}

async fn update_action(
    app: Arc<App>,
    check_only: bool,
    expect: Option<crate::update::ExpectedRelease>,
) -> Response {
    let (config, state_dir) = (app.config.clone(), app.state_dir.clone());
    let force = false;
    let run = tokio::task::spawn_blocking(move || {
        crate::update::run_tag(&config, &state_dir, check_only, force, expect.as_ref())
    })
    .await;
    match run {
        Ok(Ok(_)) => Json(update_view(&app)).into_response(),
        Ok(Err(e)) => failure(e),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn local_doctor(State(app): State<Arc<App>>) -> Response {
    Json(crate::doctor::local(&app.config, &app.config_path, &app.radar_cwd).await).into_response()
}

async fn local_doctor_summary(State(app): State<Arc<App>>) -> Response {
    Json(crate::doctor::summary(&app.config, &app.config_path, &app.radar_cwd).await)
        .into_response()
}

async fn doctor_jira_connection(State(app): State<Arc<App>>) -> Response {
    Json(crate::doctor::jira_connection(&app.config, &app.radar_cwd).await).into_response()
}

async fn doctor_connections(State(app): State<Arc<App>>) -> Response {
    Json(crate::doctor::connections(&app.config, &app.radar_cwd).await).into_response()
}

async fn claude_mcp_preview(State(app): State<Arc<App>>) -> Response {
    match crate::claude_mcp_setup::preview(&app.config, &app.config_path, &app.radar_cwd) {
        Ok(result) => Json(result).into_response(),
        Err(err) => failure(err),
    }
}

async fn claude_mcp_apply(
    State(app): State<Arc<App>>,
    Json(request): Json<crate::claude_mcp_setup::ApplyRequest>,
) -> Response {
    match crate::claude_mcp_setup::apply(
        &app.config,
        &app.config_path,
        &app.radar_cwd,
        &app.state_dir,
        request,
    )
    .await
    {
        Ok(result) => Json(result).into_response(),
        Err(err) => failure(err),
    }
}

async fn get_config(State(app): State<Arc<App>>) -> Response {
    match crate::config_edit::load(&app.config_path) {
        Ok(loaded) => Json(json!({"path":loaded.path,"text":loaded.text,"sections":loaded.sections,"runtime_id":app.runtime_id})).into_response(),
        Err(err) => failure(err),
    }
}

#[derive(Deserialize)]
struct ConfigBody {
    text: String,
    #[serde(default)]
    restart: bool,
}

async fn config_fields(Json(body): Json<ConfigBody>) -> Response {
    match crate::config_edit::fields(&body.text) {
        Ok(fields) => Json(json!({ "fields": fields })).into_response(),
        Err(err) => error(StatusCode::UNPROCESSABLE_ENTITY, &format!("{err:#}")),
    }
}

#[derive(Deserialize)]
struct ConfigChanges {
    text: String,
    changes: Vec<crate::config_edit::Change>,
}

async fn config_apply(Json(body): Json<ConfigChanges>) -> Response {
    match crate::config_edit::apply(&body.text, &body.changes) {
        Ok(text) => Json(json!({ "text": text })).into_response(),
        Err(err) => error(StatusCode::UNPROCESSABLE_ENTITY, &format!("{err:#}")),
    }
}

async fn validate_config(Json(body): Json<ConfigBody>) -> Response {
    match crate::config_edit::validate_text(&body.text) {
        Ok(()) => Json(json!({ "ok": true, "sections": crate::config_edit::sections(&body.text) }))
            .into_response(),
        Err(err) => error(StatusCode::UNPROCESSABLE_ENTITY, &format!("{err:#}")),
    }
}

async fn put_config(State(app): State<Arc<App>>, Json(body): Json<ConfigBody>) -> Response {
    let op = app.output.start(
        crate::output::Channel::Ted,
        "TED ayar doğrulama ve kaydetme",
        None,
    );
    let _guard = app.git_lock.lock().await;
    let config = match TedConfig::parse(&body.text).and_then(|cfg| {
        cfg.validate()?;
        Ok(cfg)
    }) {
        Ok(config) => config,
        Err(err) => {
            op.finish(
                crate::output::Status::Error,
                Some("Ayar doğrulaması başarısız"),
            );
            return error(StatusCode::UNPROCESSABLE_ENTITY, &format!("{err:#}"));
        }
    };
    // A new port or state directory requires reopening the whole app; do not
    // kill live agent terminals or silently move their history on a config save.
    let identity_changed =
        config.daemon.port != app.port || config.daemon.state_dir != app.config.daemon.state_dir;
    match crate::config_edit::save(&app.config_path, &body.text) {
        Ok(backup) => {
            op.finish(crate::output::Status::Success, None);
            let reloading = body.restart && !identity_changed;
            if reloading {
                *app.pending_config.lock().await = Some(config);
                app.reload.notify_one();
            }
            Json(json!({
                "saved": true,
                "restarting": reloading,
                "requires_reopen": body.restart && identity_changed,
                "runtime_id": app.runtime_id,
                "backup": backup.map(|b| b.display().to_string()),
                "sections": crate::config_edit::sections(&body.text),
            }))
            .into_response()
        }
        Err(err) => {
            op.finish(
                crate::output::Status::Error,
                Some("Ayar dosyası kaydedilemedi"),
            );
            failure(err)
        }
    }
}

/// Writes the support zip (shared error logs, versions, masked ted.toml) and returns its path.
async fn support_bundle(State(app): State<Arc<App>>) -> Response {
    let app = app.clone();
    let built = tokio::task::spawn_blocking(move || {
        crate::support::bundle(
            None,
            crate::support::DEFAULT_DAYS,
            Some(&app.config_path),
            Some(&app.config),
        )
    })
    .await;
    match built {
        Ok(Ok(path)) => Json(json!({ "path": path.display().to_string() })).into_response(),
        Ok(Err(err)) => failure(err),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

async fn get_settings(State(app): State<Arc<App>>) -> Response {
    let mut settings = *app.settings.lock().await;
    settings.auto_deploy = Some(settings.auto_deploy.unwrap_or(app.config.deploy.auto));
    Json(settings).into_response()
}

async fn put_settings(State(app): State<Arc<App>>, Json(body): Json<Settings>) -> Response {
    let mut settings = app.settings.lock().await;
    let mut body = body;
    if body.pr_gate.is_none() {
        body.pr_gate = settings.pr_gate;
    }
    if let Some(dir) = app.settings_path.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    let text = match serde_json::to_vec_pretty(&body) {
        Ok(text) => text,
        Err(err) => return error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    if let Err(err) = std::fs::write(&app.settings_path, text) {
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Cannot save settings: {err}"),
        );
    }
    *settings = body;
    let mut shown = *settings;
    shown.auto_deploy = Some(shown.auto_deploy.unwrap_or(app.config.deploy.auto));
    Json(shown).into_response()
}

fn pending_approval_count(state_dir: &std::path::Path) -> Option<u64> {
    crate::approvals::Store::new(state_dir).pending_count().ok()
}

/// The same local sources as /api/status and /api/activity. No duplicate HTTP
/// polling by the desktop; only active actions (not full Output history).
async fn native_status_loop(
    app: Arc<App>,
    tx: tokio::sync::watch::Sender<crate::statusbar::StatusSnapshot>,
) {
    // Even an abnormal exit/abort of this publisher invalidates connectivity,
    // independently of the HTTP daemon/reload worker's clean shutdown path.
    let publisher = crate::statusbar::StatusPublisher::new(tx);
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut next_summary = Instant::now();
    let mut model = crate::statusbar::StatusSnapshot {
        connected: true,
        ..Default::default()
    };
    loop {
        ticker.tick().await;
        if Instant::now() >= next_summary {
            next_summary = Instant::now() + Duration::from_secs(5);
            model.auto_send = app.settings.lock().await.auto_send;
            model.scheduler_error = app.scheduler.lock().await.last_error.is_some();
            model.run_at = app.config.worklog.run_at.clone();
            model.backend = match app.config.worklog.backend {
                crate::config::WorklogBackend::Tempo => "tempo",
                crate::config::WorklogBackend::Jira => "jira",
            };
            model.version = crate::selfupdate::version().chars().take(80).collect();
            let state = app.state_dir.clone();
            model.pending_approvals =
                tokio::task::spawn_blocking(move || pending_approval_count(&state))
                    .await
                    .ok()
                    .flatten();
        }
        model.active = app.output.active_actions();
        publisher.send_if_modified(|last| {
            if *last == model {
                false
            } else {
                *last = model.clone();
                true
            }
        });
    }
}

async fn status(State(app): State<Arc<App>>) -> Response {
    let settings = *app.settings.lock().await;
    let scheduler = app.scheduler.lock().await;
    let today = worklog::today();
    let draft = app.store.load(&today).ok().flatten();
    let pending_approvals = pending_approval_count(&app.state_dir).unwrap_or(0);
    Json(json!({
        "pending_approvals": pending_approvals,
        "version": crate::selfupdate::version(),
        "runtime_id": app.runtime_id,
        "today": today,
        "backend": match app.config.worklog.backend {
            crate::config::WorklogBackend::Tempo => "tempo",
            crate::config::WorklogBackend::Jira => "jira",
        },
        "run_at": app.config.worklog.run_at,
        "auto_send": settings.auto_send,
        "notify": settings.notify,
        "draft_ready": draft.is_some(),
        "draft_unsent": draft.as_ref().is_some_and(|d| d.entries.iter().any(|e| e.status != worklog::EntryStatus::Sent)),
        "scheduler_error": scheduler.last_error,
    }))
    .into_response()
}

/// `?refresh=1` skips the daemon's read cache.
#[derive(Deserialize, Default)]
struct Fresh {
    #[serde(default, deserialize_with = "flag")]
    refresh: bool,
}

fn flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let text = String::deserialize(d)?;
    Ok(matches!(text.as_str(), "1" | "true" | "yes"))
}

async fn list_live(State(app): State<Arc<App>>, Query(q): Query<Fresh>) -> Response {
    let loaded = app
        .cache
        .get("live", q.refresh, || async {
            app.bridge().read(ReadRequest::LiveVersions).await
        })
        .await;
    match loaded {
        Ok(live) => Json(live).into_response(),
        Err(err) => failure(err),
    }
}

/// Manual check: are the branches in the live versions list still the newest release branches?
async fn check_releases(State(app): State<Arc<App>>) -> Response {
    let bridge = app.bridge();
    let result = async {
        let live = bridge.read(ReadRequest::LiveVersions).await?;
        let report = releases::check(&bridge, &app.config.releases, &live).await?;
        releases::Store::new(&app.state_dir).save(&report)?;
        Ok::<_, anyhow::Error>(report)
    }
    .await;
    match result {
        Ok(report) => Json(report).into_response(),
        Err(err) => failure(err),
    }
}

async fn last_release_check(State(app): State<Arc<App>>) -> Response {
    match releases::Store::new(&app.state_dir).load() {
        Ok(report) => Json(report).into_response(),
        Err(err) => failure(err),
    }
}

async fn triage_state(State(app): State<Arc<App>>) -> Response {
    match triage::Store::new(&app.state_dir).list() {
        Ok(runs) => Json(runs).into_response(),
        Err(err) => failure(err),
    }
}

#[derive(Deserialize)]
struct LiveBody {
    /// Empty removes the service.
    #[serde(default)]
    reference: String,
}

async fn set_live(
    State(app): State<Arc<App>>,
    UrlPath(service): UrlPath<String>,
    Json(body): Json<LiveBody>,
) -> Response {
    let request = WriteRequest::LiveSet {
        service: &service,
        reference: body.reference.trim(),
    };
    let written = app.bridge().write(request).await;
    app.cache.invalidate("live");
    match written {
        Ok(_) => list_live(State(app), Query(Fresh::default())).await,
        Err(err) => failure(err),
    }
}

/// Same bounded aggregate contract as CLI/MCP, never the detailed UI jobs.
async fn log_inspect(
    State(app): State<Arc<App>>,
    UrlPath(operation): UrlPath<String>,
    Json(args): Json<Value>,
) -> Response {
    let name = match operation.as_str() {
        "trace-config" => "ted_trace_config",
        "trace-search" => "ted_trace_search",
        "analyzer-config" => "ted_analyzer_config",
        "analyzer-run" => "ted_analyzer_run",
        "analyzer-report-inventory" => "ted_analyzer_report_inventory",
        "analyzer-report-summary" => "ted_analyzer_report_summary",
        _ => return error(StatusCode::NOT_FOUND, "Unknown log inspection operation"),
    };
    match crate::mcp_log_inspection::call(name, args, &app.config, &app.radar_cwd, &app.state_dir)
        .await
    {
        Ok(result) => Json(result).into_response(),
        // Shared policy already masks upstream errors before they reach this adapter.
        Err(err) => error(StatusCode::BAD_REQUEST, &err.to_string()),
    }
}

async fn trace_config(State(app): State<Arc<App>>) -> Response {
    Json(&app.config.trace).into_response()
}

async fn trace_search(
    State(app): State<Arc<App>>,
    Json(request): Json<trace::SearchRequest>,
) -> Response {
    match trace::search(&app.bridge(), &app.config.trace, &request).await {
        Ok(result) => Json(result).into_response(),
        Err(err) => failure(err),
    }
}

async fn analyzer_config(State(app): State<Arc<App>>) -> Response {
    Json(analyzer::config_view(
        &app.config.analyzer,
        &app.analyzer_queries,
        &app.config.trace,
    ))
    .into_response()
}

async fn analyzer_save_query(
    State(app): State<Arc<App>>,
    Json(query): Json<analyzer::AnalyzerQuery>,
) -> Response {
    match app.analyzer_queries.upsert(&app.config.analyzer, query) {
        Ok(saved) => Json(saved).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn analyzer_delete_query(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Response {
    match app.analyzer_queries.delete(&id) {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(err) => error(StatusCode::NOT_FOUND, &format!("{err:#}")),
    }
}

async fn analyzer_run(
    State(app): State<Arc<App>>,
    Json(request): Json<analyzer::RunRequest>,
) -> Response {
    let job = Arc::new(AnalyzerJob {
        cancel: std::sync::atomic::AtomicBool::new(false),
        state: std::sync::Mutex::new(AnalyzerJobState::default()),
    });
    let id = {
        let mut jobs = app.analyzer_jobs.lock().unwrap();
        if jobs
            .jobs
            .iter()
            .any(|(_, j)| j.state.lock().unwrap().result.is_none())
        {
            return error(StatusCode::CONFLICT, "Bir analiz zaten çalışıyor");
        }
        jobs.next += 1;
        let id = jobs.next.to_string();
        jobs.jobs.push((id.clone(), job.clone()));
        let excess = jobs.jobs.len().saturating_sub(5);
        jobs.jobs.drain(..excess);
        id
    };
    let worker = app.clone();
    let analyzer_config = app.analyzer_queries.effective(&app.config.analyzer);
    tokio::spawn(async move {
        let progress = |p: analyzer::Progress| job.state.lock().unwrap().progress = p;
        let outcome = analyzer::run(
            &worker.bridge(),
            &analyzer_config,
            &worker.config.trace.environments,
            &request,
            &job.cancel,
            &progress,
        )
        .await;
        job.state.lock().unwrap().result = Some(match outcome {
            Ok(result) => Ok(Arc::new(result)),
            Err(err) => Err(format!("{err:#}")),
        });
    });
    Json(serde_json::json!({ "id": id })).into_response()
}

fn find_job(app: &App, id: &str) -> Option<Arc<AnalyzerJob>> {
    app.analyzer_jobs
        .lock()
        .unwrap()
        .jobs
        .iter()
        .find(|(i, _)| i == id)
        .map(|(_, j)| j.clone())
}

async fn analyzer_job(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Response {
    let Some(job) = find_job(&app, &id) else {
        return error(StatusCode::NOT_FOUND, "Analiz bulunamadı");
    };
    let state = job.state.lock().unwrap();
    match &state.result {
        None => {
            Json(serde_json::json!({ "done": false, "progress": state.progress })).into_response()
        }
        Some(Ok(result)) => {
            Json(serde_json::json!({ "done": true, "result": &**result })).into_response()
        }
        Some(Err(message)) => {
            Json(serde_json::json!({ "done": true, "error": message })).into_response()
        }
    }
}

async fn analyzer_cancel(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Response {
    match find_job(&app, &id) {
        Some(job) => {
            job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        None => error(StatusCode::NOT_FOUND, "Analiz bulunamadı"),
    }
}

#[derive(Deserialize)]
struct SaveReport {
    job: String,
    #[serde(default)]
    name: String,
}

async fn analyzer_save_report(
    State(app): State<Arc<App>>,
    Json(body): Json<SaveReport>,
) -> Response {
    let Some(job) = find_job(&app, &body.job) else {
        return error(StatusCode::NOT_FOUND, "Analiz bulunamadı");
    };
    let result = match &job.state.lock().unwrap().result {
        Some(Ok(result)) => result.clone(),
        _ => return error(StatusCode::CONFLICT, "Analiz tamamlanmadı"),
    };
    match app.analyzer_reports.add(&result, &body.name) {
        Ok(report) => Json(report.human_view()).into_response(),
        Err(err) => failure(err),
    }
}

async fn analyzer_reports(State(app): State<Arc<App>>) -> Response {
    Json(app.analyzer_reports.list()).into_response()
}

async fn analyzer_report(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Response {
    match app.analyzer_reports.get(&id) {
        Some(report) => Json(report.human_view()).into_response(),
        None => error(StatusCode::NOT_FOUND, "Rapor bulunamadı"),
    }
}

async fn analyzer_patch_report(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(patch): Json<analyzer::ReportPatch>,
) -> Response {
    match app.analyzer_reports.patch(&id, &patch) {
        Ok(report) => Json(report.human_view()).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn analyzer_delete_report(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Response {
    match app.analyzer_reports.delete(&id) {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(err) => error(StatusCode::NOT_FOUND, &format!("{err:#}")),
    }
}

type PrPath = UrlPath<(String, String, u64)>;

async fn list_prs(State(app): State<Arc<App>>, Query(q): Query<Fresh>) -> Response {
    let loaded = app
        .cache
        .get("prs", q.refresh, || async {
            let mut rows = prs::list(&app.bridge(), &app.config.prs).await?;
            let gate = app.gate_store.load();
            for row in &mut rows {
                prs::annotate_approval(row, &gate, &app.config.prs.user_slug);
            }
            Ok(serde_json::to_value(rows)?)
        })
        .await;
    match loaded {
        Ok(list) => Json(list).into_response(),
        Err(err) => failure(err),
    }
}

async fn pr_detail(
    State(app): State<Arc<App>>,
    UrlPath((p, r, id)): PrPath,
    Query(q): Query<Fresh>,
) -> Response {
    let loaded = app
        .cache
        .get(&format!("prs:{p}/{r}/{id}"), q.refresh, || async {
            let mut d = prs::detail(&app.bridge(), &app.config.prs, &p, &r, id).await?;
            prs::annotate_approval(
                &mut d.item,
                &app.gate_store.load(),
                &app.config.prs.user_slug,
            );
            Ok(serde_json::to_value(d)?)
        })
        .await;
    match loaded {
        Ok(d) => Json(d).into_response(),
        Err(err) => failure(err),
    }
}

async fn pr_diff_filter(State(app): State<Arc<App>>) -> Response {
    Json(json!({ "pattern": app.config.prs.diff_hide_pattern })).into_response()
}

async fn pr_diff(
    State(app): State<Arc<App>>,
    UrlPath((p, r, id)): PrPath,
    Query(q): Query<Fresh>,
) -> Response {
    let loaded = app
        .cache
        .get(&format!("prs:{p}/{r}/{id}:diff"), q.refresh, || async {
            Ok(serde_json::to_value(
                prs::diff(&app.bridge(), &p, &r, id).await?,
            )?)
        })
        .await;
    match loaded {
        Ok(d) => Json(d).into_response(),
        Err(err) => failure(err),
    }
}

async fn pr_drafts(State(app): State<Arc<App>>, UrlPath((p, r, id)): PrPath) -> Response {
    match app.drafts.load(&p, &r, id) {
        Ok(d) => Json(d).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn save_pr_drafts(
    State(app): State<Arc<App>>,
    UrlPath((p, r, id)): PrPath,
    Json(body): Json<prs::Drafts>,
) -> Response {
    match app.drafts.save_from_screen(&p, &r, id, &body) {
        Ok(saved) => Json(saved).into_response(),
        Err(err) => error(StatusCode::CONFLICT, &format!("{err:#}")),
    }
}

/// The newest review task for this PR (waiting for an outside agent, or done).
async fn pr_draft_task(State(app): State<Arc<App>>, UrlPath((p, r, id)): PrPath) -> Response {
    match blocking(&app, move |app| app.review_tasks.for_pr(&p, &r, id)).await {
        Ok(run) => Json(run).into_response(),
        Err(err) => failure(err),
    }
}

/// Writes the review task files; TED calls no model. An agent submits the result.
async fn request_pr_drafts(State(app): State<Arc<App>>, UrlPath((p, r, id)): PrPath) -> Response {
    match app
        .review_tasks
        .prepare(&app.bridge(), &app.config.prs, &p, &r, id)
        .await
    {
        // Work files only: Claude owns execution. Legacy explicit CLI launcher remains.
        Ok(run) => Json(run).into_response(),
        Err(err) => failure(err),
    }
}

/// Stateless typed review only; never execute a step, even if the proposal
/// includes text claiming human confirmation. The outer request preserves
/// raw inner JSON so duplicate fields and unknown parameters fail closed.
async fn ai_ui_preview(
    body: Result<
        Json<crate::ui_action_plan::PreviewRequest>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let Ok(Json(request)) = body else {
        return error(StatusCode::BAD_REQUEST, "Invalid AI UI preview arguments");
    };
    match crate::ui_action_plan::preview(request.proposal.as_bytes()) {
        Ok(preview) => Json(preview).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &err.to_string()),
    }
}

/// Read only the existing recorded inventory; never launch or inspect cwd.
async fn agent_inventory(
    State(app): State<Arc<App>>,
    Query(request): Query<crate::agent_inventory::Request>,
) -> Response {
    if let Err(err) = request.validate() {
        return error(StatusCode::BAD_REQUEST, &err.to_string());
    }
    match blocking(&app, move |app| {
        crate::agent_inventory::inventory(&app.state_dir, &request)
    })
    .await
    {
        Ok(inventory) => Json(inventory).into_response(),
        Err(err) => failure(err),
    }
}

/// The configured launcher and the newest runs.
async fn agent_state(State(app): State<Arc<App>>) -> Response {
    let agent = &app.config.agent;
    match blocking(&app, |app| app.launcher.list()).await {
        Ok(runs) => Json(json!({
            "enabled": agent.enabled(),
            "command": agent.command,
            "mode": agent.mode,
            "auto_run": false,
            "runs": runs.into_iter().take(30).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(err) => failure(err),
    }
}

#[derive(Deserialize)]
struct AgentStart {
    dir: PathBuf,
    mode: Option<crate::agent_run::RunMode>,
}

/// Starts the configured command in a task folder. Only folders under the state
/// directory (where TED writes its tasks) are accepted.
async fn agent_start(State(app): State<Arc<App>>, Json(body): Json<AgentStart>) -> Response {
    let allowed = match (body.dir.canonicalize(), app.state_dir.canonicalize()) {
        (Ok(dir), Ok(root)) => dir.starts_with(root),
        _ => false,
    };
    if !allowed {
        return error(
            StatusCode::BAD_REQUEST,
            "Görev klasörü state_dir altında olmalı",
        );
    }
    match app
        .launcher
        .start(&app.config.agent, &body.dir, body.mode, None)
    {
        Ok(run) => Json(run).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

#[derive(Deserialize)]
struct PodQuery {
    #[serde(default)]
    namespace: String,
    #[serde(default)]
    pod: String,
    #[serde(default)]
    container: String,
    /// Comma separated pod name prefixes.
    #[serde(default)]
    services: String,
    #[serde(default = "pod_tail")]
    tail: u32,
}

fn pod_tail() -> u32 {
    300
}

async fn pods_list(State(app): State<Arc<App>>, Query(q): Query<PodQuery>) -> Response {
    match crate::pods::list(&app.bridge(), &q.namespace).await {
        Ok(v) => Json(v).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn pods_logs(State(app): State<Arc<App>>, Query(q): Query<PodQuery>) -> Response {
    match crate::pods::logs(&app.bridge(), &q.pod, &q.namespace, q.tail, &q.container).await {
        Ok(v) => Json(v).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn pods_exceptions(State(app): State<Arc<App>>, Query(q): Query<PodQuery>) -> Response {
    let services: Vec<String> = q
        .services
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    match crate::pods::exceptions(&app.bridge(), &services, &q.namespace, q.tail).await {
        Ok(v) => Json(v).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn confluence_config(State(app): State<Arc<App>>) -> Response {
    let cfg = &app.config.confluence;
    let mirror = cfg.mirror_dir.clone().or_else(|| {
        std::env::var_os("RADAR_MIRROR_DIR")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
    });
    Json(json!({"mirror_configured":mirror.is_some(), "mirror_dir":mirror, "allow_push":cfg.allow_push,"allow_local_agent_reads":cfg.allow_local_agent_reads})).into_response()
}

async fn confluence_action(
    State(app): State<Arc<App>>,
    Json(request): Json<crate::confluence::ConfluenceRequest>,
) -> Response {
    let _lock = match crate::confluence::operation_lock(&app.state_dir) {
        Ok(lock) => lock,
        Err(_) => {
            return error(
                StatusCode::CONFLICT,
                "Bir Confluence işlemi zaten çalışıyor",
            );
        }
    };
    if let Err(err) = request.args(&app.config.confluence) {
        return error(StatusCode::BAD_REQUEST, &format!("{err:#}"));
    }
    match app
        .bridge()
        .confluence(&request, &app.config.confluence)
        .await
    {
        Ok(v) => Json(v).into_response(),
        Err(err) => failure(err),
    }
}

#[derive(Deserialize)]
struct FileQuery {
    #[serde(default)]
    path: String,
}

async fn files_list(State(app): State<Arc<App>>, Query(q): Query<FileQuery>) -> Response {
    match blocking(&app, move |app| crate::files::list(&app.state_dir, &q.path)).await {
        Ok(v) => Json(v).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn files_read(State(app): State<Arc<App>>, Query(q): Query<FileQuery>) -> Response {
    match blocking(&app, move |app| crate::files::read(&app.state_dir, &q.path)).await {
        Ok(v) => Json(v).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn files_open(State(app): State<Arc<App>>, Json(q): Json<FileQuery>) -> Response {
    match crate::files::open_folder(&app.state_dir, &q.path) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

#[derive(Deserialize)]
struct LogQuery {
    #[serde(default)]
    from: u64,
}

async fn agent_log(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<LogQuery>,
) -> Response {
    let result = blocking(&app, move |app| {
        let (text, next) = app.launcher.read_log(&id, q.from)?;
        Ok(json!({ "run": app.launcher.get(&id)?, "text": text, "next": next }))
    })
    .await;
    match result {
        Ok(v) => Json(v).into_response(),
        Err(err) => error(StatusCode::NOT_FOUND, &format!("{err:#}")),
    }
}

async fn agent_stop(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Response {
    match app.launcher.stop(&id) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(err) => error(StatusCode::NOT_FOUND, &format!("{err:#}")),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewPublishBody {
    indexes: Vec<usize>,
}
async fn preview_pr_drafts(
    State(app): State<Arc<App>>,
    UrlPath((p, r, id)): PrPath,
    Json(body): Json<PreviewPublishBody>,
) -> Response {
    match crate::pr_ops::preview_publication(
        &app.bridge(),
        &app.state_dir,
        &p,
        &r,
        id,
        &body.indexes,
    )
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(err) => failure(err),
    }
}

async fn publish_pr_drafts(
    State(app): State<Arc<App>>,
    UrlPath((p, r, id)): PrPath,
    Json(body): Json<crate::pr_ops::PublishRequest>,
) -> Response {
    let bridge = app.bridge();
    let result = crate::pr_ops::publish_drafts(&bridge, &app.state_dir, &p, &r, id, &body).await;
    app.cache.invalidate(&format!("prs:{p}/{r}/{id}"));
    match result {
        Ok(v) => Json(v).into_response(),
        Err(err) => failure(err),
    }
}

async fn approve_pr_preview(State(app): State<Arc<App>>, UrlPath((p, r, id)): PrPath) -> Response {
    match crate::pr_approval::manual_preview(
        &app.bridge(),
        &app.state_dir,
        &p,
        &r,
        id,
        &app.config.prs.user_slug,
    )
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(err) => failure(err),
    }
}
async fn approve_pr(
    State(app): State<Arc<App>>,
    UrlPath((p, r, id)): PrPath,
    Json(body): Json<crate::pr_approval::ApproveRequest>,
) -> Response {
    let approved = crate::pr_ops::approve_pr(
        &app.bridge(),
        &app.config,
        &app.state_dir,
        &p,
        &r,
        id,
        &body,
    )
    .await;
    app.cache.invalidate("prs");
    match approved {
        Ok(v) => Json(v).into_response(),
        Err(err) => failure(err),
    }
}

async fn compare_config(State(app): State<Arc<App>>) -> Response {
    Json(&app.config.compare).into_response()
}

/// Runs blocking file work off the async runtime.
async fn blocking<T: Send + 'static>(
    app: &Arc<App>,
    work: impl FnOnce(&App) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let app = Arc::clone(app);
    tokio::task::spawn_blocking(move || work(&app))
        .await
        .map_err(|e| anyhow::anyhow!("İş parçacığı hatası: {e}"))?
}

async fn compare_index(State(app): State<Arc<App>>) -> Response {
    Json(compare::api::index(&app.config.compare)).into_response()
}

async fn compare_git_detail(
    State(app): State<Arc<App>>,
    UrlPath((service, comparison, side)): UrlPath<(String, String, String)>,
) -> Response {
    let cfg = &app.config.compare;
    let read_only = compare::api::side_is_ref(cfg, &service, &comparison, &side).unwrap_or(false);
    let path = match compare::api::side_path(cfg, &service, &comparison, &side) {
        Ok(p) => p,
        Err(e) => return error(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    };
    if read_only {
        return Json(compare::git::fast(&path)).into_response();
    }
    Json(compare::git::detail(&path).await).into_response()
}

async fn compare_overview(State(app): State<Arc<App>>) -> Response {
    let result = blocking(&app, |app| {
        let exclusions = app.compare_store.exclusions()?;
        compare::api::overview(&app.config.compare, &app.compare_cache, &exclusions)
    })
    .await;
    match result {
        Ok(view) => Json(view).into_response(),
        Err(err) => failure(err),
    }
}

async fn compare_diff(
    State(app): State<Arc<App>>,
    UrlPath((service, comparison)): UrlPath<(String, String)>,
) -> Response {
    let result = blocking(&app, move |app| {
        let exclusions = app.compare_store.exclusions()?;
        compare::api::diff_view(
            &app.config.compare,
            &app.compare_cache,
            &exclusions,
            &service,
            &comparison,
        )
    })
    .await;
    match result {
        // Branch and commit come from .git at once; ahead/behind and "dirty" are
        // fetched by the screen afterwards (`/compare/gitdetail`), they spawn git.
        Ok(view) => Json(view).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn compare_save_lines(
    State(app): State<Arc<App>>,
    Json(request): Json<compare::api::SaveLinesRequest>,
) -> Response {
    let _guard = app.git_lock.lock().await;
    let result = blocking(&app, move |app| {
        compare::api::save_lines(
            &app.config.compare,
            &app.compare_cache,
            &app.compare_store,
            &request,
        )
    })
    .await;
    match result {
        Ok(entries) => Json(entries).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn compare_apply(
    State(app): State<Arc<App>>,
    Json(request): Json<compare::api::ApplyRequest>,
) -> Response {
    let _guard = app.git_lock.lock().await;
    let result = blocking(&app, move |app| {
        compare::api::apply(
            &app.config.compare,
            &app.compare_cache,
            &app.compare_store,
            &request,
        )
    })
    .await;
    match result {
        Ok(entry) => Json(entry).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

fn git_root(app: &App, service: &str, comparison: &str, side: &str) -> anyhow::Result<PathBuf> {
    let file = compare::api::side_path(&app.config.compare, service, comparison, side)?;
    compare::git::repo_root(&file)
}

async fn compare_git_state(
    State(app): State<Arc<App>>,
    UrlPath((service, comparison, side)): UrlPath<(String, String, String)>,
) -> Response {
    let root = match git_root(&app, &service, &comparison, &side) {
        Ok(root) => root,
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    };
    match compare::git::state(&root).await {
        Ok(state) => Json(state).into_response(),
        Err(err) => failure(err),
    }
}

#[derive(serde::Deserialize)]
struct ConflictQuery {
    file: String,
}

async fn compare_git_conflict(
    State(app): State<Arc<App>>,
    UrlPath((service, comparison, side)): UrlPath<(String, String, String)>,
    Query(q): Query<ConflictQuery>,
) -> Response {
    let root = match git_root(&app, &service, &comparison, &side) {
        Ok(root) => root,
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    };
    let result = async {
        let text = compare::git::conflict_text(&root, &q.file).await?;
        compare::api::conflict_view(&app.config.compare, &q.file, &text, 3)
    }
    .await;
    match result {
        Ok(view) => Json(view).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn compare_git_preview(
    State(app): State<Arc<App>>,
    UrlPath((service, comparison, side)): UrlPath<(String, String, String)>,
    Json(action): Json<compare::git::GitAction>,
) -> Response {
    let root = match git_root(&app, &service, &comparison, &side) {
        Ok(root) => root,
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    };
    match compare::git::preview(&root, &action).await {
        Ok(v) => Json(v).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn compare_git_action(
    State(app): State<Arc<App>>,
    UrlPath((service, comparison, side)): UrlPath<(String, String, String)>,
    Json(action): Json<compare::git::GitAction>,
) -> Response {
    let root = match git_root(&app, &service, &comparison, &side) {
        Ok(root) => root,
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    };
    let _guard = app.git_lock.lock().await;
    let result = compare::git::run(&root, &action).await;
    app.compare_cache.clear();
    match result {
        Ok(message) => Json(json!({ "message": message })).into_response(),
        Err(err) => error(StatusCode::CONFLICT, &format!("{err:#}")),
    }
}

async fn compare_story(State(app): State<Arc<App>>, UrlPath(key): UrlPath<String>) -> Response {
    match compare::story::check(&app.bridge(), &app.config.compare, &key).await {
        Ok(report) => Json(report).into_response(),
        Err(err) => failure(err),
    }
}

async fn compare_history(State(app): State<Arc<App>>) -> Response {
    match app.compare_store.history() {
        Ok(list) => Json(list).into_response(),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{err:#}")),
    }
}

async fn compare_undo(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Response {
    let result = blocking(&app, move |app| {
        let entry = app.compare_store.undo(&id)?;
        app.compare_cache.forget(&entry.file);
        Ok(entry)
    })
    .await;
    match result {
        Ok(entry) => Json(entry).into_response(),
        Err(err) => error(StatusCode::CONFLICT, &format!("{err:#}")),
    }
}

async fn compare_exclusions(State(app): State<Arc<App>>) -> Response {
    match app.compare_store.exclusions() {
        Ok(list) => Json(list).into_response(),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{err:#}")),
    }
}

async fn save_compare_exclusions(
    State(app): State<Arc<App>>,
    Json(list): Json<Vec<compare::store::Exclusion>>,
) -> Response {
    match app.compare_store.save_exclusions(list) {
        Ok(list) => Json(list).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn project_action(
    State(app): State<Arc<App>>,
    Json(req): Json<crate::project_workspace::Request>,
) -> Response {
    use crate::project_workspace;
    if !crate::radar_bridge::valid_issue_key(&req.key) || req.key.len() > 80 {
        return error(StatusCode::BAD_REQUEST, "Geçersiz Jira anahtarı");
    }
    match project_workspace::execute_request(
        &app.config,
        &app.bridge(),
        &app.cache,
        &app.state_dir,
        req,
        Some(&app.git_lock),
    )
    .await
    {
        Ok(value) => Json(value).into_response(),
        Err(e) => error(StatusCode::CONFLICT, &format!("{e:#}")),
    }
}

async fn workspace_action(
    State(app): State<Arc<App>>,
    Json(req): Json<crate::workspace::Request>,
) -> Response {
    match crate::workspace::execute(req, &app.config, &app.radar_cwd, &app.state_dir).await {
        Ok(result) => Json(result).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn morning_status(State(app): State<Arc<App>>) -> Response {
    Json(crate::morning::collect(&app.bridge(), &app.config, &app.state_dir).await).into_response()
}

#[derive(Deserialize, Default)]
struct IssueListQuery {
    #[serde(default, deserialize_with = "flag")]
    refresh: bool,
    filter: Option<String>,
    #[serde(default, deserialize_with = "flag")]
    list_filters: bool,
}

async fn list_issues(State(app): State<Arc<App>>, Query(q): Query<IssueListQuery>) -> Response {
    if q.list_filters {
        if q.filter.is_some() {
            return error(
                StatusCode::BAD_REQUEST,
                "Choose list_filters or one named filter",
            );
        }
        return Json(issues::filters(&app.config.jira)).into_response();
    }
    if let Some(id) = q.filter {
        // No cache: a named filter cannot read or pollute the default issue cache.
        // The ID is resolved against launched configuration before any Jira read.
        return match issues::list_filtered(&app.bridge(), &app.config.jira, &id).await {
            Ok(result) => Json(result).into_response(),
            Err(err) => failure(err),
        };
    }
    let loaded = app
        .cache
        .get("issues", q.refresh, || async {
            let tasks = issues::list(&app.bridge(), &app.config.jira).await?;
            Ok(json!({ "tasks": tasks }))
        })
        .await;
    match loaded {
        Ok(mut value) => {
            // Expose only opted-in named labels/IDs; default cache contents and
            // response shape remain unchanged when none are configured.
            if app.config.jira.filters.iter().any(|f| f.enabled) {
                value["filters"] = issues::filters(&app.config.jira)["filters"].clone();
            }
            // Scores from the last agent triage, if one was submitted.
            if let Ok(Some(scores)) = triage::Store::new(&app.state_dir).latest_scores() {
                value["triage"] = scores;
            }
            Json(value).into_response()
        }
        Err(err) => failure(err),
    }
}

/// Pull requests of a task and of the sub-tasks listed in `with` (comma separated).
async fn issue_dev(
    State(app): State<Arc<App>>,
    UrlPath(key): UrlPath<String>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let mut keys = vec![key];
    keys.extend(
        query
            .get("with")
            .map(|with| {
                with.split(',')
                    .filter(|k| !k.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    match issues::dev(&app.bridge(), &keys).await {
        Ok(report) => Json(report).into_response(),
        Err(err) => failure(err),
    }
}

async fn issue_detail(
    State(app): State<Arc<App>>,
    UrlPath(key): UrlPath<String>,
    Query(q): Query<Fresh>,
) -> Response {
    let loaded = app
        .cache
        .get(&format!("issue:{key}"), q.refresh, || async {
            issues::detail(&app.bridge(), &key).await
        })
        .await;
    match loaded {
        Ok(detail) => Json(detail).into_response(),
        Err(err) => failure(err),
    }
}

async fn get_work(State(app): State<Arc<App>>, UrlPath(key): UrlPath<String>) -> Response {
    let result = blocking(&app, move |app| app.work_store.context(&key)).await;
    match result {
        Ok(v) => Json(v).into_response(),
        Err(err) => failure(err),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PackagePatch {
    status: Option<String>,
    note: Option<String>,
    pr_url: Option<String>,
    branch: Option<String>,
    expected_binding: Option<String>,
    expected_subtask: Option<String>,
    expected_repo: Option<String>,
    #[serde(default)]
    confirm_binding: bool,
}

async fn set_work_package(
    State(app): State<Arc<App>>,
    UrlPath((key, id)): UrlPath<(String, String)>,
    Json(body): Json<PackagePatch>,
) -> Response {
    let result = blocking(&app, move |app| {
        app.work_store.set_package_guarded(
            &key,
            &id,
            body.status.as_deref(),
            body.pr_url.as_deref(),
            body.note.as_deref(),
            body.branch.as_deref(),
            crate::work::BindingConsent {
                expected_binding: body.expected_binding.as_deref(),
                expected_subtask: body.expected_subtask.as_deref(),
                expected_repo: body.expected_repo.as_deref(),
                confirm_binding: body.confirm_binding,
            },
        )
    })
    .await;
    match result {
        Ok(w) => Json(w).into_response(),
        Err(err) => failure(err),
    }
}

#[derive(Deserialize)]
struct NoteBody {
    text: String,
}

async fn add_work_note(
    State(app): State<Arc<App>>,
    UrlPath(key): UrlPath<String>,
    Json(body): Json<NoteBody>,
) -> Response {
    match blocking(&app, move |app| app.work_store.add_note(&key, &body.text)).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(err) => failure(err),
    }
}

async fn get_draft(State(app): State<Arc<App>>, UrlPath(date): UrlPath<String>) -> Response {
    match app.store.load(&date) {
        Ok(Some(draft)) => worklog_view(draft),
        Ok(None) => error(StatusCode::NOT_FOUND, "No draft for this day"),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn worklog_inventory(
    State(app): State<Arc<App>>,
    UrlPath(date): UrlPath<String>,
) -> Response {
    match blocking(&app, move |app| worklog::inventory(&app.store, &date)).await {
        Ok(view) => Json(view).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn worklog_reconcile_preview(
    State(app): State<Arc<App>>,
    UrlPath(date): UrlPath<String>,
    body: Result<Json<worklog::RecoveryRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(request)) = body else {
        return error(
            StatusCode::BAD_REQUEST,
            "Invalid worklog recovery arguments",
        );
    };
    if date != request.date {
        return error(StatusCode::BAD_REQUEST, "Worklog recovery date mismatch");
    }
    match worklog::recovery_preview(&app.bridge(), &app.store, &request).await {
        Ok(view) => Json(view).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn logged_worklogs(State(app): State<Arc<App>>, UrlPath(date): UrlPath<String>) -> Response {
    if !crate::radar_bridge::valid_date(&date) {
        return error(StatusCode::BAD_REQUEST, "Date must use YYYY-MM-DD");
    }
    match worklog::logged(&app.bridge(), &app.config.worklog, &date).await {
        Ok(list) => Json(json!({ "logged": list })).into_response(),
        Err(err) => failure(err),
    }
}

async fn prepare_draft(State(app): State<Arc<App>>, UrlPath(date): UrlPath<String>) -> Response {
    let _guard = app.worklog_lock.lock().await;
    let claim = match app.store.claim(&date) {
        Ok(claim) => claim,
        Err(err) => return error(StatusCode::CONFLICT, &format!("{err:#}")),
    };
    match app.store.load_claimed(&date, &claim) {
        Ok(Some(existing)) if existing.has_sent_entries() => {
            return error(
                StatusCode::CONFLICT,
                "This draft contains previous send attempts and cannot be rebuilt",
            );
        }
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
        _ => {}
    }
    let draft = match worklog::prepare(
        &app.bridge(),
        &app.config.worklog,
        &app.store.commit_cache(),
        &date,
    )
    .await
    {
        Ok(draft) => draft,
        Err(err) => return failure(err),
    };
    match app.store.save_claimed(&draft, &claim) {
        Ok(()) => worklog_view(draft),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{err:#}")),
    }
}

async fn save_draft(
    State(app): State<Arc<App>>,
    UrlPath(date): UrlPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let _guard = app.worklog_lock.lock().await;
    let claim = match app.store.claim(&date) {
        Ok(claim) => claim,
        Err(err) => return error(StatusCode::CONFLICT, &format!("{err:#}")),
    };
    let mut draft = match app.store.load_claimed(&date, &claim) {
        Ok(Some(draft)) => draft,
        Ok(None) => return error(StatusCode::NOT_FOUND, "No draft for this day"),
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    };
    if draft.revision().ok().as_deref() != body["revision"].as_str()
        || body["revision"].as_str().is_none()
    {
        return error(
            StatusCode::CONFLICT,
            "Worklog draft changed; reload before editing",
        );
    }
    let edits: Vec<worklog::EntryEdit> = match serde_json::from_value(body["entries"].clone()) {
        Ok(edits) => edits,
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("Invalid entries: {err}")),
    };
    if let Err(err) = worklog::apply_edits(&mut draft, edits) {
        return error(StatusCode::BAD_REQUEST, &format!("{err:#}"));
    }
    match app.store.save_claimed(&draft, &claim) {
        Ok(()) => worklog_view(draft),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{err:#}")),
    }
}

fn worklog_view(draft: worklog::Draft) -> Response {
    match (draft.revision(), serde_json::to_value(&draft)) {
        (Ok(revision), Ok(mut view)) => {
            view["revision"] = json!(revision);
            Json(view).into_response()
        }
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, "Invalid worklog draft"),
    }
}
async fn preview_worklog(State(app): State<Arc<App>>, UrlPath(date): UrlPath<String>) -> Response {
    let claim = match app.store.claim(&date) {
        Ok(claim) => claim,
        Err(err) => return error(StatusCode::CONFLICT, &format!("{err:#}")),
    };
    let draft = match app.store.load_claimed(&date, &claim) {
        Ok(Some(draft)) => draft,
        Ok(None) => return error(StatusCode::NOT_FOUND, "No draft for this day"),
        Err(err) => return failure(err),
    };
    match worklog::preview(&app.bridge(), &app.config.worklog, &draft).await {
        Ok(preview) => Json(preview).into_response(),
        Err(err) => failure(err),
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WorklogSend {
    expected: String,
    confirmed: bool,
}
async fn send_draft(
    State(app): State<Arc<App>>,
    UrlPath(date): UrlPath<String>,
    Json(body): Json<WorklogSend>,
) -> Response {
    if !body.confirmed {
        return error(
            StatusCode::BAD_REQUEST,
            "Explicit worklog preview confirmation required",
        );
    }

    let _guard = app.worklog_lock.lock().await;
    let claim = match app.store.claim(&date) {
        Ok(claim) => claim,
        Err(err) => return error(StatusCode::CONFLICT, &format!("{err:#}")),
    };
    let mut draft = match app.store.load_claimed(&date, &claim) {
        Ok(Some(draft)) => draft,
        Ok(None) => return error(StatusCode::NOT_FOUND, "No draft for this day"),
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    };
    let before = sent_keys(&draft);
    if let Err(err) = worklog::send(
        &app.bridge(),
        &app.config.worklog,
        &app.store,
        &mut draft,
        &body.expected,
        &claim,
    )
    .await
    {
        return failure(err);
    }
    notify_sent(&app, &draft, &before).await;
    worklog_view(draft)
}

fn sessions_reply(result: anyhow::Result<Vec<sessions::Session>>) -> Response {
    match result {
        Ok(list) => Json(json!({ "sessions": list })).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

async fn list_sessions(State(app): State<Arc<App>>, UrlPath(date): UrlPath<String>) -> Response {
    sessions_reply(app.session_store.load(&date))
}

async fn add_session(
    State(app): State<Arc<App>>,
    UrlPath(date): UrlPath<String>,
    Json(body): Json<sessions::NewSession>,
) -> Response {
    sessions_reply(app.session_store.add(&date, body))
}

async fn apply_session(
    State(app): State<Arc<App>>,
    UrlPath((date, id)): UrlPath<(String, String)>,
) -> Response {
    sessions_reply(app.session_store.mark_applied(&date, &id))
}

async fn remove_session(
    State(app): State<Arc<App>>,
    UrlPath((date, id)): UrlPath<(String, String)>,
) -> Response {
    sessions_reply(app.session_store.remove(&date, &id))
}

fn sent_keys(draft: &worklog::Draft) -> Vec<String> {
    draft
        .entries
        .iter()
        .filter(|e| e.status == worklog::EntryStatus::Sent)
        .map(|e| e.key.clone())
        .collect()
}

/// Notifies about entries sent in this run (and failures), if notifications are on.
async fn notify_sent(app: &App, draft: &worklog::Draft, before: &[String]) {
    if !app.settings.lock().await.notify {
        return;
    }
    let new: Vec<&worklog::Entry> = draft
        .entries
        .iter()
        .filter(|e| e.status == worklog::EntryStatus::Sent && !before.contains(&e.key))
        .collect();
    let failed = draft
        .entries
        .iter()
        .filter(|e| {
            matches!(
                e.status,
                worklog::EntryStatus::Failed
                    | worklog::EntryStatus::Blocked
                    | worklog::EntryStatus::Uncertain
            )
        })
        .count();
    if new.is_empty() && failed == 0 {
        return;
    }
    let total: u32 = new.iter().map(|e| e.minutes).sum();
    let mut summary = format!(
        "{}: {} worklog girildi",
        draft.date,
        worklog::format_minutes(total)
    );
    if failed > 0 {
        summary.push_str(&format!(", {failed} kayıt gönderilemedi"));
    }
    let body = new
        .iter()
        .map(|e| format!("{} {}", e.key, worklog::format_minutes(e.minutes)))
        .collect::<Vec<_>>()
        .join(" · ");
    crate::notify::show(summary, body).await;
}

/// Fires workflow triggers and resumes runs; never writes outside (that needs an approval).
async fn workflow_loop(app: Arc<App>) {
    let mut interval = tokio::time::interval(TICK);
    let mut last_errors: Vec<String> = Vec::new();
    loop {
        tokio::select! {
            biased;
            () = app.stopped() => return,
            _ = interval.tick() => {}
            () = app.workflow_wake.notified() => {}
        }
        let runner = crate::workflow_runner::Runner {
            config: &app.config,
            state_dir: &app.state_dir,
            radar_cwd: &app.radar_cwd,
            launcher: Some(&app.launcher),
        };
        let operation = app
            .output
            .start(
                crate::output::Channel::Workflow,
                "Workflow tetikleri ve bekleyen adımlar",
                None,
            )
            .periodic();
        let report = runner.tick_observed(Local::now(), Some(&app.output)).await;
        operation.finish(
            if report.errors.is_empty() {
                crate::output::Status::Success
            } else {
                crate::output::Status::Error
            },
            None,
        );
        if report.started + report.resumed + report.agents_started + report.sent > 0 {
            println!(
                "Workflows: {} started, {} resumed, {} agents started, {} held approvals sent.",
                report.started, report.resumed, report.agents_started, report.sent
            );
        }
        // Print an error only when it is new, so a broken file does not repeat every 30 s.
        for err in report.errors.iter().filter(|e| !last_errors.contains(e)) {
            eprintln!("Workflow: {err}");
        }
        last_errors = report.errors;
    }
}

async fn approvals_list(State(app): State<Arc<App>>) -> Response {
    match crate::approvals::Store::new(&app.state_dir).summary() {
        Ok(v) => Json(v).into_response(),
        Err(err) => failure(err),
    }
}

async fn approval_show(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Response {
    let result = crate::approvals::Store::new(&app.state_dir).show(&id);
    match result {
        Ok(v) => Json(v).into_response(),
        Err(err) => error(StatusCode::NOT_FOUND, &format!("{err:#}")),
    }
}

/// Posts the PR's unpublished drafts as comments (the person pressed approve).
async fn approval_approve(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<crate::approvals::Approve>,
) -> Response {
    let _guard = app.gate_lock.lock().await;
    let store = crate::approvals::Store::new(&app.state_dir);
    match store.approve(&app.bridge(), &id, &body).await {
        Ok(a) => {
            app.cache
                .invalidate(&format!("prs:{}/{}/{}", a.project, a.repo, a.pr));
            Json(a).into_response()
        }
        Err(err) => failure(err),
    }
}

async fn approval_edit(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(edit): Json<crate::approvals::Edit>,
) -> Response {
    match crate::approvals::Store::new(&app.state_dir).edit(&id, &edit) {
        Ok(a) => Json(a).into_response(),
        Err(err) => error(StatusCode::BAD_REQUEST, &format!("{err:#}")),
    }
}

/// Workflows with a manual trigger, using the same configured catalog as CLI/MCP.
async fn workflow_triggers(State(app): State<Arc<App>>) -> Response {
    Json(workflow_runner(&app).manual_triggers()).into_response()
}

fn workflow_runner(app: &App) -> crate::workflow_runner::Runner<'_> {
    crate::workflow_runner::Runner {
        config: &app.config,
        state_dir: &app.state_dir,
        radar_cwd: &app.radar_cwd,
        launcher: Some(&app.launcher),
    }
}

async fn approval_reject(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Response {
    match crate::approvals::Store::new(&app.state_dir).reject(&id) {
        Ok(a) => Json(a).into_response(),
        Err(err) => failure(err),
    }
}

#[derive(Deserialize)]
struct TriggerBody {
    trigger: String,
    /// The selected manual workflow. Without it only configured event subscriptions run.
    #[serde(default)]
    workflow: Option<String>,
    #[serde(default)]
    inputs: serde_json::Value,
}

/// Local trigger from the UI or pist, e.g. `{"trigger":"pist.service_crashed","inputs":{...}}`.
/// Needs the daemon token like every `/api` call.
async fn workflow_trigger(State(app): State<Arc<App>>, Json(body): Json<TriggerBody>) -> Response {
    if !app.config.workflows.runner {
        return error(StatusCode::CONFLICT, "workflows.runner is off in ted.toml");
    }
    let inputs = if body.inputs.is_null() {
        json!({})
    } else {
        body.inputs
    };
    let runner = workflow_runner(&app);
    let operation = app.output.start(
        crate::output::Channel::Workflow,
        "Workflow yerel tetik",
        None,
    );
    if body.workflow.is_none() {
        let result = runner.enqueue_event(&body.trigger, &inputs).await;
        operation.result(&result);
        return match result {
            Ok(Some(queued)) => {
                app.workflow_wake.notify_one();
                (StatusCode::ACCEPTED, Json(queued)).into_response()
            }
            Ok(None) => error(StatusCode::NOT_FOUND, "No workflow listens to that event"),
            Err(err) => failure(err),
        };
    }
    let result = runner
        .fire_observed(
            &body.trigger,
            &inputs,
            body.workflow.as_deref(),
            Some(&app.output),
        )
        .await;
    operation.result(&result);
    match result {
        Ok(runs) if runs.is_empty() => {
            error(StatusCode::NOT_FOUND, "No workflow listens to that trigger")
        }
        Ok(runs) => Json(json!({ "runs": runs })).into_response(),
        Err(err) => failure(err),
    }
}

async fn workflow_runs(State(app): State<Arc<App>>) -> Response {
    match workflow_runner(&app).runs() {
        Ok(runs) => Json(json!({"runs":runs})).into_response(),
        Err(err) => failure(err),
    }
}

async fn workflow_status(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Response {
    match workflow_runner(&app).status(&id) {
        Ok(run) => Json(run).into_response(),
        Err(err) => error(StatusCode::NOT_FOUND, &format!("{err:#}")),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmResume {
    confirmed: bool,
}

async fn workflow_resume(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<ConfirmResume>,
) -> Response {
    if !body.confirmed {
        return error(
            StatusCode::BAD_REQUEST,
            "Explicit workflow resume approval required",
        );
    }
    if !app.config.workflows.runner {
        return error(StatusCode::CONFLICT, "workflows.runner is off in ted.toml");
    }
    let operation = app
        .output
        .start(crate::output::Channel::Workflow, "Workflow resume", None);
    let result = workflow_runner(&app)
        .resume_observed(&id, None, Some(&app.output))
        .await;
    operation.result(&result);
    match result {
        Ok(run) => Json(run).into_response(),
        Err(err) => failure(err),
    }
}

async fn workflow_abandon(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<ConfirmResume>,
) -> Response {
    if !body.confirmed {
        return error(
            StatusCode::BAD_REQUEST,
            "Explicit pre-action abandon approval required; stop/reconcile the agent first",
        );
    }
    match workflow_runner(&app).abandon(&id) {
        Ok(run) => Json(run).into_response(),
        Err(err) => failure(err),
    }
}

/// Read-only epic PR verdict; same JSON as the CLI and MCP tool.
async fn epic_pr_check(State(app): State<Arc<App>>, Json(body): Json<Value>) -> Response {
    match crate::epic_pr::check_value(&app.bridge(), &app.config.epic_pr, body).await {
        Ok(v) => Json(v).into_response(),
        Err(err) => failure(err),
    }
}

/// Read-only scoped epic workflow advisory; same contract as the MCP tool.
async fn epic_integration_check(State(app): State<Arc<App>>, Json(body): Json<Value>) -> Response {
    match crate::epic_integration::check_value_scoped(
        &app.bridge(),
        &app.config.epic_integration,
        &app.config.agent.session_root,
        body,
    )
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(err) => failure(err),
    }
}

async fn gate_state(State(app): State<Arc<App>>) -> Response {
    let cfg = &app.config.pr_gate;
    Json(json!({
        "available": cfg.has_auto_rules(),
        "on": app.settings.lock().await.pr_gate(),
        "interval_minutes": cfg.interval_minutes,
        "schedule": {
            "workdays": cfg.workdays,
            "start": cfg.poll_window_start,
            "end": cfg.poll_window_end,
            "allowed_now": cfg.allowed_now(),
        },
        "rules": cfg.rules,
        "error": *app.gate_error.lock().await,
        "state": app.gate_store.load(),
    }))
    .into_response()
}

async fn gate_run(State(app): State<Arc<App>>) -> Response {
    if !app.config.pr_gate.has_auto_rules() {
        return error(
            StatusCode::BAD_REQUEST,
            "ted.toml içinde [[pr_gate.rules]] auto_approve kuralı yok",
        );
    }
    if let Err(err) = app.config.pr_gate.require_allowed_now() {
        return error(StatusCode::BAD_REQUEST, &err.to_string());
    }
    match run_gate(&app).await {
        Ok(()) => gate_state(State(app)).await,
        Err(err) => failure(err),
    }
}

/// One gate pass; notifies about approvals and new failures.
async fn run_gate(app: &App) -> Result<()> {
    let _guard = app.gate_lock.lock().await;
    // Stopping may have begun while this pass was waiting.
    if app.is_stopping() {
        anyhow::bail!("TED kapanıyor; PR kontrolü başlatılmadı");
    }
    let result = pr_gate::run(
        &app.bridge(),
        &app.config.pr_gate,
        &app.config.prs.user_slug,
        &app.gate_store,
        false,
        || app.is_stopping(),
    )
    .await;
    if matches!(&result, Ok((_, o)) if !o.approved.is_empty()) {
        app.cache.invalidate("prs");
    }
    let outcome = match result {
        Ok((_, outcome)) => {
            *app.gate_error.lock().await = None;
            outcome
        }
        Err(err) => {
            *app.gate_error.lock().await = Some(format!("{err:#}"));
            return Err(err);
        }
    };
    for label in &outcome.approved {
        println!("PR auto-approved: {label}");
    }
    if app.config.pr_gate.notify && app.settings.lock().await.notify {
        if !outcome.approved.is_empty() {
            crate::notify::show(
                format!("{} PR otomatik onaylandı", outcome.approved.len()),
                outcome.approved.join("\n"),
            )
            .await;
        }
        if !outcome.failed.is_empty() {
            crate::notify::show("PR otomatik onaylanamadı".into(), outcome.failed.join("\n")).await;
        }
    }
    Ok(())
}

async fn gate_loop(app: Arc<App>) {
    let every = Duration::from_secs(u64::from(app.config.pr_gate.interval_minutes) * 60);
    let mut interval = tokio::time::interval(every);
    loop {
        tokio::select! {
            biased;
            () = app.stopped() => return,
            _ = interval.tick() => {}
        }
        if !app.settings.lock().await.pr_gate() || !app.config.pr_gate.allowed_now() {
            continue;
        }
        if let Err(err) = run_gate(&app).await {
            eprintln!("PR gate failed: {err:#}");
        }
    }
}

async fn scheduler(app: Arc<App>) {
    let mut interval = tokio::time::interval(TICK);
    loop {
        tokio::select! {
            biased;
            () = app.stopped() => return,
            _ = interval.tick() => {}
        }
        if !worklog::is_due(&app.config.worklog, Local::now()) {
            continue;
        }
        let today = worklog::today();
        let existing = app.store.load(&today);
        let needs_prepare = matches!(existing, Ok(None));
        let auto_send = app.settings.lock().await.auto_send;
        let needs_send = auto_send
            && match &existing {
                Ok(Some(draft)) => {
                    !draft.manual_recheck_required()
                        && (!draft.auto_send_attempted
                            || draft.auto_rate_retry_due(chrono::Utc::now().timestamp()))
                }
                Ok(None) => true,
                Err(_) => false,
            };
        if !needs_prepare && !needs_send {
            continue;
        }
        {
            let state = app.scheduler.lock().await;
            if state
                .last_attempt
                .is_some_and(|t| t.elapsed() < RETRY_AFTER)
            {
                continue;
            }
        }
        let _guard = app.worklog_lock.lock().await;
        if app.is_stopping() {
            return;
        }
        let result = run_day(&app, &today, auto_send).await;
        let mut state = app.scheduler.lock().await;
        state.last_attempt = Some(Instant::now());
        match result {
            Ok(message) => {
                state.last_error = None;
                println!("{message}");
            }
            Err(err) => {
                eprintln!("Worklog for {today} failed: {err:#}");
                state.last_error = Some(format!("{err:#}"));
                if app.settings.lock().await.notify {
                    crate::notify::show(
                        format!("{today}: worklog hazırlanamadı"),
                        format!("{err:#}"),
                    )
                    .await;
                }
            }
        }
    }
}

/// Prepares the day's draft if missing and, with `auto_send`, sends it once.
async fn run_day(app: &App, today: &str, auto_send: bool) -> Result<String> {
    let claim = app.store.claim(today)?;
    let mut draft = match app.store.load_claimed(today, &claim)? {
        Some(draft) => draft,
        None => {
            let draft = worklog::prepare(
                &app.bridge(),
                &app.config.worklog,
                &app.store.commit_cache(),
                today,
            )
            .await?;
            app.store.save_claimed(&draft, &claim)?;
            draft
        }
    };
    if draft.manual_recheck_required() {
        return Ok(format!(
            "{today}: manual worklog recheck/reconciliation required; automatic send paused"
        ));
    }
    let deferred_retry = draft.auto_rate_retry_due(chrono::Utc::now().timestamp());
    if !auto_send || (draft.auto_send_attempted && !deferred_retry) {
        return Ok(format!(
            "{today} worklog draft ready: {} entries, {}. Review and send it in the TED UI.",
            draft.entries.len(),
            worklog::format_minutes(draft.total_minutes())
        ));
    }
    if deferred_retry {
        draft.auto_rate_retries = draft.auto_rate_retries.saturating_add(1);
    }
    draft.auto_send_attempted = true;
    app.store.save_claimed(&draft, &claim)?;
    let before = sent_keys(&draft);
    let preview = worklog::preview(&app.bridge(), &app.config.worklog, &draft).await?;
    worklog::send(
        &app.bridge(),
        &app.config.worklog,
        &app.store,
        &mut draft,
        &preview.expected,
        &claim,
    )
    .await?;
    notify_sent(app, &draft, &before).await;
    Ok(format!(
        "{today} worklog sent: {}",
        worklog::format_minutes(
            draft
                .entries
                .iter()
                .filter(|e| e.status == worklog::EntryStatus::Sent)
                .map(|e| e.minutes)
                .sum()
        )
    ))
}

// ---------- Deploy ----------

impl App {
    async fn auto_deploy(&self) -> bool {
        self.settings
            .lock()
            .await
            .auto_deploy
            .unwrap_or(self.config.deploy.auto)
    }

    async fn notify(&self, summary: String, body: String) {
        if self.settings.lock().await.notify {
            crate::notify::show(summary, body).await;
        }
    }
}

async fn deploy_view(app: &App, state: &deploy::State) -> Value {
    let cfg = &app.config.deploy;
    json!({
        "enabled": cfg.enabled,
        "auto": app.auto_deploy().await,
        "interval_seconds": cfg.interval_seconds,
        "poll_window_start": cfg.poll_window_start,
        "poll_window_end": cfg.poll_window_end,
        "settle_seconds": cfg.settle_seconds,
        "environments": cfg.environments.iter().map(|e| json!({
            "name": e.name,
            "label": if e.label.is_empty() { e.name.to_uppercase() } else { e.label.clone() },
            "auto": e.auto,
        })).collect::<Vec<_>>(),
        "state": deploy::status_projection(&app.config, state, deploy::now()),
    })
}

async fn deploy_state(State(app): State<Arc<App>>) -> Response {
    match app.deploy_store.load() {
        Ok(state) => Json(deploy_view(&app, &state).await).into_response(),
        Err(err) => failure(err),
    }
}

async fn deploy_evidence_summary(
    State(app): State<Arc<App>>,
    Json(req): Json<deploy::summary::Request>,
) -> Response {
    let result = tokio::task::spawn_blocking(move || {
        deploy::summary::read(&app.config, &app.state_dir, req)
    })
    .await;
    match result {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(err)) => error(StatusCode::BAD_REQUEST, &err.to_string()),
        Err(_) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Local deploy evidence unavailable",
        ),
    }
}

async fn deploy_refresh(State(app): State<Arc<App>>) -> Response {
    if !app.config.deploy.enabled {
        return error(
            StatusCode::BAD_REQUEST,
            "Deploy takibi kapalı: ted.toml [deploy] enabled = true",
        );
    }
    match deploy_cycle(&app, false).await {
        Ok(state) => Json(deploy_view(&app, &state).await).into_response(),
        Err(err) => failure(err),
    }
}

/// Check just one configured deployment task, never start a deploy or notify.
async fn deploy_check(
    State(app): State<Arc<App>>,
    UrlPath((env, key)): UrlPath<(String, String)>,
) -> Response {
    let cfg = &app.config.deploy;
    if let Err(err) = deploy::validate_task(cfg, &env, &key) {
        return error(StatusCode::BAD_REQUEST, &err.to_string());
    }
    // A busy full scan must not leave the per-task request queued indefinitely.
    // All selected-row reads and the save stay serialized with deploy mutations.
    let Ok(_guard) =
        tokio::time::timeout(std::time::Duration::from_secs(2), app.deploy_lock.lock()).await
    else {
        return error(
            StatusCode::CONFLICT,
            "Deploy kontrolü meşgul; görev doğrulanmadı, yeniden deneyin.",
        );
    };
    let (claim, mut state) = match deploy_claim(&app).await {
        Ok(claimed) => claimed,
        Err(err) => return failure(err),
    };
    let op = app
        .output
        .start(
            crate::output::Channel::Deploy,
            "Görev deploy kontrolü",
            None,
        )
        .for_deploy(&key, &env);
    let result =
        deploy::read_task_status(&app.bridge(), cfg, &state, &env, &key, deploy::now()).await;
    let checked = match result {
        Ok(checked) => checked,
        Err(err) => {
            op.finish(
                crate::output::Status::Error,
                Some("Görev kontrolü başarısız"),
            );
            return failure(err);
        }
    };
    deploy::apply_task_status(&mut state, &checked);
    if !checked.items.is_empty()
        && let Err(err) = claim.save(&state)
    {
        op.finish(
            crate::output::Status::Error,
            Some("Görev durumu kaydedilemedi"),
        );
        return failure(err);
    }
    let valid = checked.errors.is_empty()
        && checked.items.len() == 1
        && checked
            .items
            .iter()
            .all(|i| i.error.is_none() && i.verification_error.is_none());
    op.finish(
        if valid {
            crate::output::Status::Success
        } else {
            crate::output::Status::Error
        },
        (!valid).then_some("Görev doğrulanamadı; Deploy ayrıntısına bakın"),
    );
    let mut view = deploy_view(&app, &state).await;
    view["checked"] = deploy::status_projection(&app.config, &checked, deploy::now());
    Json(view).into_response()
}

/// The cross-process claim plus the state it protects. Callers hold `deploy_lock`, so within
/// this daemon requests still queue in order and only another ted process can make this wait.
async fn deploy_claim(app: &App) -> Result<(deploy::Claim, deploy::State)> {
    let claim = app.deploy_store.claim().await?;
    let state = claim.load()?;
    Ok((claim, state))
}

/// A deploy the user asked for in the UI (after confirming it there).
async fn deploy_now(
    State(app): State<Arc<App>>,
    UrlPath((env, key)): UrlPath<(String, String)>,
) -> Response {
    let _guard = app.deploy_lock.lock().await;
    let (claim, mut state) = match deploy_claim(&app).await {
        Ok(claimed) => claimed,
        Err(err) => return failure(err),
    };
    let Some(index) = state
        .items
        .iter()
        .position(|i| i.env == env && i.key == key)
    else {
        return error(
            StatusCode::NOT_FOUND,
            "Görev deploy listesinde yok; listeyi yenileyin.",
        );
    };
    if let Some(attempt) = &state.items[index].attempt {
        return error(
            StatusCode::CONFLICT,
            if attempt.needs_review {
                deploy::OUTCOME_UNKNOWN
            } else {
                "Bu görev için deploy zaten sürüyor."
            },
        );
    }
    let op = app
        .output
        .start(crate::output::Channel::Deploy, "Manuel deploy geçişi", None)
        .for_deploy(&key, &env);
    let result = deploy::trigger(
        &app.bridge(),
        &app.config.deploy,
        &claim,
        &mut state,
        index,
        false,
        deploy::now(),
    )
    .await;
    op.result(&result);
    match result {
        Ok(message) => {
            println!("{message}");
            Json(deploy_view(&app, &state).await).into_response()
        }
        Err(err) => failure(err),
    }
}

/// The user checked an overdue deploy in Jira and closes it. Changes only ted's own record.
async fn deploy_resolve(
    State(app): State<Arc<App>>,
    UrlPath((env, key)): UrlPath<(String, String)>,
) -> Response {
    let _guard = app.deploy_lock.lock().await;
    let (claim, mut state) = match deploy_claim(&app).await {
        Ok(claimed) => claimed,
        Err(err) => return failure(err),
    };
    if let Err(err) = deploy::resolve(&mut state, &env, &key, deploy::now()) {
        return error(StatusCode::CONFLICT, &err.to_string());
    }
    if let Err(err) = claim.save(&state) {
        return failure(err);
    }
    Json(deploy_view(&app, &state).await).into_response()
}

/// Wakes locally to evaluate the configured interval and local-time window.
/// No external calls occur until a scheduled check is due.
async fn deployer(app: Arc<App>) {
    let every = Duration::from_secs(app.config.deploy.interval_seconds);
    let mut delay = Duration::from_secs(5);
    loop {
        tokio::select! {
            biased;
            () = app.stopped() => return,
            () = tokio::time::sleep(delay) => {}
        }
        // Re-evaluate local wall time and manual refreshes at most once/minute.
        delay = match deploy_cycle(&app, true).await {
            Ok(_) => every.min(Duration::from_secs(60)),
            Err(err) => {
                eprintln!("Deploy check failed: {err:#}");
                every
            }
        };
    }
}

/// One check. Explicit refresh always reads, never makes Jira transitions.
/// Scheduled checks are subject to interval and window, then can auto-deploy
/// only when the user's separate automatic-deploy switch is enabled.
async fn deploy_cycle(app: &App, scheduled: bool) -> Result<deploy::State> {
    use crate::output::{Channel, Status};
    let waiting = (!scheduled).then(|| {
        app.output
            .start(Channel::Deploy, "Deploy kontrol sırası", None)
    });
    let _guard = app.deploy_lock.lock().await;
    if let Some(waiting) = waiting {
        waiting.finish(Status::Success, None);
    }
    let cfg = &app.config.deploy;
    let previous = app.deploy_store.load()?;
    let now = Local::now();
    if scheduled
        && (app.is_stopping()
            || !cfg.polling_due_at(now.time(), now.timestamp(), previous.checked_at))
    {
        return Ok(previous);
    }
    // Reload under the claim: another process may have saved since the check above.
    let (claim, previous) = deploy_claim(app).await?;
    let checking = app.output.start(
        Channel::Deploy,
        match cfg.commit_source {
            deploy::CommitSource::JenkinsTag => "Deploy kontrolü: jenkins_tag",
            deploy::CommitSource::VersionHash => "Deploy kontrolü: version_hash",
        },
        None,
    );
    let bridge = app.bridge();
    let (mut state, events) = deploy::refresh(&bridge, cfg, &previous, deploy::now()).await;
    claim.save(&state)?;
    let valid = state.errors.is_empty()
        && state
            .items
            .iter()
            .all(|i| i.error.is_none() && i.verification_error.is_none());
    checking.finish(
        if valid {
            Status::Success
        } else {
            Status::Error
        },
        if valid {
            None
        } else {
            Some("Bir veya daha fazla görev doğrulanamadı; Deploy ayrıntısına bakın")
        },
    );
    for event in events {
        match event {
            deploy::Event::Deployed { env, key, service } => {
                app.notify(
                    format!("Deploy tamamlandı: {service}"),
                    format!("{env} · {key}"),
                )
                .await;
            }
            deploy::Event::Failed {
                env,
                key,
                service,
                message,
            } => {
                app.notify(
                    format!("Deploy başarısız: {service}"),
                    format!("{env} · {key}\n{message}"),
                )
                .await;
            }
            deploy::Event::NeedsReview {
                env,
                key,
                service,
                message,
            } => {
                app.notify(
                    format!("Deploy sonucu doğrulanamadı: {service}"),
                    format!("{env} · {key}\n{message}"),
                )
                .await;
            }
        }
    }
    if !scheduled || !app.auto_deploy().await {
        return Ok(state);
    }
    for index in 0..state.items.len() {
        if app.is_stopping()
            || !cfg.polling_allowed_at(Local::now().time())
            || !app.auto_deploy().await
        {
            break;
        }
        let item = &state.items[index];
        let env_auto = cfg.environment(&item.env).is_some_and(|e| e.auto);
        if !env_auto || !item.auto_deploy_due(deploy::now(), cfg.settle_seconds) {
            continue;
        }
        let commits = item.pending_count;
        let op = app
            .output
            .start(
                crate::output::Channel::Deploy,
                "Otomatik deploy geçişi",
                None,
            )
            .for_deploy(&item.key, &item.env);
        let result =
            deploy::trigger(&bridge, cfg, &claim, &mut state, index, true, deploy::now()).await;
        op.result(&result);
        let item = &state.items[index];
        match result {
            Ok(message) => {
                println!("Otomatik deploy: {message}");
                let body = if commits > 0 {
                    format!("{} · {} · {commits} yeni commit", item.env, item.key)
                } else {
                    format!("{} · {}", item.env, item.key)
                };
                app.notify(format!("Otomatik deploy başladı: {}", item.service), body)
                    .await;
            }
            Err(err) => {
                eprintln!("Otomatik deploy {} {}: {err:#}", item.env, item.key);
                app.notify(
                    if item.attempt.is_some() {
                        format!("Otomatik deploy sonucu belirsiz: {}", item.service)
                    } else {
                        format!("Otomatik deploy başlatılamadı: {}", item.service)
                    },
                    format!("{} · {}\n{err:#}", item.env, item.key),
                )
                .await;
            }
        }
    }
    Ok(state)
}

fn jenkins_view(app: &App, state: &jenkins::State) -> Value {
    json!({
        "enabled": app.config.jenkins.enabled,
        "interval_seconds": app.config.jenkins.interval_seconds,
        "auto_poll": app.config.jenkins.auto_poll,
        "state": state,
    })
}

async fn jenkins_state(State(app): State<Arc<App>>) -> Response {
    Json(jenkins_view(&app, &app.jenkins_store.load())).into_response()
}

async fn jenkins_refresh(State(app): State<Arc<App>>) -> Response {
    if !app.config.jenkins.enabled {
        return error(
            StatusCode::BAD_REQUEST,
            "Jenkins izleme kapalı: ted.toml [jenkins] enabled = true",
        );
    }
    match jenkins_cycle(&app).await {
        Ok(state) => Json(jenkins_view(&app, &state)).into_response(),
        Err(err) => failure(err),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct JenkinsLogQuery {
    job: String,
    build: u64,
    lines: Option<u32>,
}

/// Console tail of a watched job's build, read on demand.
async fn jenkins_log(
    State(app): State<Arc<App>>,
    Query(query): Query<JenkinsLogQuery>,
) -> Response {
    let cfg = &app.config.jenkins;
    let lines = query.lines.unwrap_or(cfg.log_lines.max(200));
    if !cfg.enabled || query.build == 0 || !(1..=jenkins::MAX_CONSOLE_LINES).contains(&lines) {
        return error(
            StatusCode::BAD_REQUEST,
            "Jenkins izleme kapalı veya build/satır sayısı geçersiz.",
        );
    }
    match jenkins::console_tail(&app.bridge(), cfg, &query.job, query.build, lines).await {
        Ok(log) => Json(log).into_response(),
        Err(err) if err.downcast_ref::<jenkins::UnwatchedJob>().is_some() => {
            error(StatusCode::NOT_FOUND, "Bu job izlenmiyor.")
        }
        Err(err)
            if err
                .downcast_ref::<jenkins::InvalidConsoleRequest>()
                .is_some() =>
        {
            error(
                StatusCode::BAD_REQUEST,
                "Jenkins job, build veya satır sayısı geçersiz.",
            )
        }
        Err(err) => failure(err),
    }
}

/// One read-only check: refresh the state and notify about finished builds.
async fn jenkins_cycle(app: &App) -> Result<jenkins::State> {
    let _guard = app.jenkins_lock.lock().await;
    let cfg = &app.config.jenkins;
    let previous = app.jenkins_store.load();
    let (state, events) = jenkins::refresh(&app.bridge(), cfg, &previous, jenkins::now()).await;
    app.jenkins_store.save(&state)?;
    for event in &events {
        if let Some((summary, body)) = jenkins::notification(cfg, event) {
            app.notify(summary, body).await;
        }
    }
    Ok(state)
}

async fn jenkins_watcher(app: Arc<App>) {
    tokio::time::sleep(Duration::from_secs(8)).await;
    let every = Duration::from_secs(app.config.jenkins.interval_seconds);
    loop {
        if let Err(err) = jenkins_cycle(&app).await {
            eprintln!("Jenkins check failed: {err:#}");
        }
        tokio::time::sleep(every).await;
    }
}

#[cfg(test)]
mod tests {
    use super::{editor_block, running_version};

    #[test]
    fn an_update_never_closes_over_unsaved_or_unknown_editor_text() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let fresh =
            |files: &[&str]| Some((files.iter().map(|f| f.to_string()).collect::<Vec<_>>(), now));
        // Nothing reported yet (UI not loaded, or still starting): unknown = unsaved.
        assert!(editor_block(None, now).unwrap_err().contains("bilinmiyor"));
        // Unsaved files are named, for manual and automatic installs alike.
        let err = editor_block(fresh(&["src/a.rs", "b.md"]).as_ref(), now).unwrap_err();
        assert!(err.contains("src/a.rs") && err.contains("b.md"), "{err}");
        // A report that went silent is unknown again.
        let stale = now - Duration::from_secs(60);
        let old = Some((Vec::new(), stale));
        assert!(
            editor_block(old.as_ref(), now)
                .unwrap_err()
                .contains("güncel değil")
        );
        // Only a fresh "nothing unsaved" report lets the update through.
        assert!(editor_block(fresh(&[]).as_ref(), now).is_ok());
    }

    #[tokio::test]
    async fn drain_lets_a_running_step_finish_and_stops_only_what_hangs() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        use std::time::Duration;
        let saved = Arc::new(AtomicBool::new(false));
        let mut tasks = tokio::task::JoinSet::new();
        let flag = Arc::clone(&saved);
        tasks.spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            flag.store(true, Ordering::SeqCst);
        });
        super::drain(tasks, Duration::from_secs(10), Duration::from_secs(10)).await;
        assert!(saved.load(Ordering::SeqCst));

        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(std::future::pending::<()>());
        tokio::time::timeout(
            Duration::from_secs(10),
            super::drain(tasks, Duration::from_millis(50), Duration::from_secs(60)),
        )
        .await
        .expect("a hanging step must not block shutdown");
    }

    #[test]
    fn busy_claims_answer_503_with_retry_after_and_other_errors_stay_502() {
        use axum::http::{StatusCode, header};
        for busy in [
            anyhow::anyhow!(crate::approvals::APPROVAL_QUEUE_BUSY),
            anyhow::anyhow!(crate::prs::DRAFTS_BUSY),
            anyhow::anyhow!(crate::approvals::APPROVAL_QUEUE_BUSY).context("outer"),
            anyhow::anyhow!(crate::deploy::DEPLOY_BUSY),
        ] {
            let response = super::failure(busy);
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(response.headers().get(header::RETRY_AFTER).unwrap(), "1");
        }
        let other = super::failure(anyhow::anyhow!("Jira is down"));
        assert_eq!(other.status(), StatusCode::BAD_GATEWAY);
        assert!(other.headers().get(header::RETRY_AFTER).is_none());
    }
    #[test]
    fn running_version_reads_the_status_of_a_listening_daemon() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = "ab".repeat(24);
        std::fs::write(
            dir.path().join("daemon.url"),
            format!("http://127.0.0.1:{port}/#token={token}"),
        )
        .unwrap();
        let expected = token.clone();
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let n = conn.read(&mut buf).unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(request.contains(&format!("X-Ted-Token: {expected}")));
            let body = r#"{"version":"9.9.9 (v1)","today":"x"}"#;
            write!(
                conn,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        assert_eq!(
            running_version(dir.path(), port).as_deref(),
            Some("9.9.9 (v1)")
        );
        server.join().unwrap();
        // Nothing listening or no saved token: unknown, never an error.
        assert_eq!(running_version(dir.path(), 1), None);
        assert_eq!(
            running_version(tempfile::tempdir().unwrap().path(), port),
            None
        );
    }

    use super::constant_time_eq;

    #[test]
    fn token_comparison_requires_exact_match() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn desktop_server_is_owned_and_stops_only_on_exit_signal() {
        use super::*;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let state = tempfile::tempdir().unwrap();
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let options = || {
            let config_path = state.path().join("ted.toml");
            let text = format!(
                "version = 1\n[radar]\nexecutable = 'nonexistent-ted-desktop-fixture'\n[workflows]\ndirectory = 'workflows'\n[daemon]\nport = {port}\n[worklog]\nauto_send = false\nnotify = false\n[update]\nenabled = false\n[pr_gate]\nenabled = false\n[deploy]\nenabled = false\n[jenkins]\nenabled = false\n"
            );
            std::fs::write(&config_path, &text).unwrap();
            Options {
                config: TedConfig::parse(&text).unwrap(),
                config_path,
                radar_cwd: state.path().to_path_buf(),
                state_dir: state.path().to_path_buf(),
                open_browser: false,
                keep_session: false,
            }
        };
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let (stop, stop_rx) = tokio::sync::oneshot::channel();
        let worker = tokio::spawn(run_desktop(options(), ready, stop_rx));
        let url = tokio::task::spawn_blocking(move || {
            ready_rx.recv_timeout(Duration::from_secs(10)).unwrap()
        })
        .await
        .unwrap();
        let (_, token) = url.split_once("#token=").unwrap();
        let request = |token: String| async move {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            stream.write_all(format!("GET /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).await.unwrap();
            response
        };
        assert!(request(String::new()).await.starts_with("HTTP/1.1 401"));
        assert!(request(token.to_owned()).await.starts_with("HTTP/1.1 200"));
        let (duplicate_ready, _) = std::sync::mpsc::channel();
        let (_duplicate_stop, duplicate_rx) = tokio::sync::oneshot::channel();
        assert!(
            run_desktop(options(), duplicate_ready, duplicate_rx)
                .await
                .is_err()
        );
        assert!(!worker.is_finished());
        assert!(request(token.to_owned()).await.starts_with("HTTP/1.1 200"));
        stop.send(()).unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(10), worker)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            Exit::Stopped
        );
        // Verify ownership release via a fresh OS bind, not Tokio's async
        // connect readiness (which may report a stale handshake on Windows).
        // An authenticated HTTP response already proved the port was ours.
        // The new exclusive std listener must actually obtain the same port.
        let stopped = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                match std::net::TcpListener::bind(("127.0.0.1", port)) {
                    Ok(listener) => {
                        assert_eq!(listener.local_addr().unwrap().port(), port);
                        return Ok(());
                    }
                    Err(error) if std::time::Instant::now() >= deadline => return Err(error),
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        })
        .await
        .unwrap();
        assert!(
            stopped.is_ok(),
            "desktop listener port still owned after shutdown: {stopped:?}"
        );
    }
}
