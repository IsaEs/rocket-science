//! Native desktop shell for the existing loopback TED backend.
//! The scheduler has exactly one owner. Closing the window only hides it;
//! explicit tray exit signals the owned server and joins its worker.
use anyhow::{Context, Result, bail};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, RunEvent, Url, WebviewUrl, Window,
    WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::{NewWindowResponse, WebviewBuilder},
};
use ted::{
    daemon::{self, Exit, Options},
    file_lock::FileLock,
};

const WINDOW: &str = crate::desktop_terminal::PARENT;
const SHOW: &str = "show";
const QUIT: &str = "quit";
/// Open terminal tab count of the running desktop, rewritten when it changes.
const SESSIONS_FILE: &str = "desktop.sessions";

/// The lock is held for the entire lifetime of the native shell; a second
/// launch requests activation rather than starting another scheduler.
fn desktop_lock(state: &Path, request: &str) -> Result<Option<FileLock>> {
    fs::create_dir_all(state).context("Cannot create TED state directory")?;
    match FileLock::try_acquire(&state.join("desktop.lock"))? {
        Some(lock) => Ok(Some(lock)),
        None => {
            fs::write(state.join(request), b"")?;
            Ok(None)
        }
    }
}

/// True when no desktop holds the lock right now (the probe lock is released again).
fn desktop_lock_free(state: &Path) -> bool {
    FileLock::try_acquire_in_existing_dir(&state.join("desktop.lock"))
        .is_ok_and(|lock| lock.is_some())
}

/// Open terminal tabs of the running desktop; `None` when its build does not report them.
fn open_sessions(state: &Path) -> Option<usize> {
    fs::read_to_string(state.join(SESSIONS_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Background agent runs still marked running. The running desktop already recovered
/// stale records at its own start, so these are live and end with it.
fn running_agent_runs(state: &Path) -> usize {
    ted::agent_run::Launcher::new(state)
        .list()
        .map(|runs| {
            runs.iter()
                .filter(|r| r.status == ted::agent_run::RunStatus::Running)
                .count()
        })
        .unwrap_or(0)
}

/// Asks before closing an older desktop that still has open terminal sessions.
/// Windows shows a Yes/No box; elsewhere there is no prompt, so nothing is closed.
#[cfg(windows)]
fn confirm_replace(running: &str, ours: &str, terminals: Option<usize>, runs: usize) -> bool {
    let open = match terminals {
        Some(n) => format!("{n} açık terminal oturumu"),
        None => "açık terminal oturumları olabilir (bu sürüm bildirmiyor)".to_string(),
    };
    let text = format!(
        "Çalışan TED ({running}) içinde {open} ve {runs} çalışan ajan işi var. Yeni sürümü ({ours}) açmak için kapatılsın mı? Açık oturumlar ve çalışan işler kapanır."
    );
    let script = format!(
        "Add-Type -AssemblyName PresentationFramework; [System.Windows.MessageBox]::Show('{}', 'TED', 'YesNo', 'Question')",
        text.replace('\'', "''")
    );
    ted::background_process::command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim() == "Yes")
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn confirm_replace(_: &str, _: &str, _: Option<usize>, _: usize) -> bool {
    false
}

/// A second launch normally only re-shows the running desktop. When that desktop is a
/// different (older) build, a plain activation would show the old UI again, so ask it
/// to exit and wait for the lock. If the version cannot be read, or the old desktop
/// does not exit, nothing is forced: the usual activation happens.
fn replace_older_desktop(state: &Path, port: u16) {
    if desktop_lock_free(state) {
        return;
    }
    let ours = ted::selfupdate::version();
    let Some(running) = ted::daemon::running_version(state, port) else {
        return;
    };
    if running == ours {
        return;
    }
    // Unknown (an older build that does not report its sessions) is treated as "may have some".
    let terminals = open_sessions(state);
    let runs = running_agent_runs(state);
    if (terminals != Some(0) || runs > 0) && !confirm_replace(&running, ours, terminals, runs) {
        eprintln!("TED desktop: kept the running build {running}.");
        return;
    }
    eprintln!("TED desktop: running build {running} differs from {ours}; asking it to exit.");
    if fs::write(state.join("desktop.quit"), b"").is_err() {
        return;
    }
    for _ in 0..60 {
        thread::sleep(Duration::from_millis(250));
        if desktop_lock_free(state) {
            return;
        }
    }
    eprintln!(
        "TED desktop: the older build did not exit; close it from the tray (\"TED'den tamamen çık\")."
    );
}

fn local_window_url(url: &Url, port: u16) -> bool {
    url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port_or_known_default() == Some(port)
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
}

const DESKTOP_NAVIGATION: &str = r#"
window.__TED_DESKTOP__ = true;
window.__TED_NATIVE_STATUS__ = true;
// Child WebView2 can suppress target=_blank through popup handling. Use the
// existing main navigation callback instead; ordinary browser UI is untouched.
function tedExternalClick(event) {
    if (event.defaultPrevented || (event.type === "click" && event.button !== 0)
        || (event.type === "auxclick" && event.button !== 1)) return;
    const anchor = event.target instanceof Element && event.target.closest("a[href]");
    if (!(anchor instanceof HTMLAnchorElement) || anchor.hasAttribute("download")) return;
    let url;
    try { url = new URL(anchor.href, location.href); } catch (_) { return; }
    if (!["http:", "https:"].includes(url.protocol) || url.origin === location.origin) return;
    event.preventDefault();
    location.href = "/__ted_open_external?url=" + encodeURIComponent(url.href);
}
// The browser's own menu (Print, Save as, Inspect) is meaningless in the desktop
// window. Keep it only where it edits text: inputs, textareas, editable content.
document.addEventListener("contextmenu", (event) => {
    const el = event.target instanceof Element ? event.target : null;
    if (el && el.closest("input, textarea, [contenteditable=''], [contenteditable='true']")) return;
    event.preventDefault();
});
document.addEventListener("click", tedExternalClick);
document.addEventListener("auxclick", tedExternalClick);
"#;

fn external_link(url: &Url, port: u16) -> bool {
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    // Never send our daemon's own loopback origin (including aliases) or its
    // session-token fragment to the system browser. Other local web tools are
    // valid targets, as are external page/file-line anchors.
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    let is_loopback = host.eq_ignore_ascii_case("localhost") || host.trim_matches(['[',']']).parse::<std::net::IpAddr>().is_ok_and(|ip| {
        ip.is_loopback() || matches!(ip, std::net::IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some_and(|v4|v4.is_loopback()))
    });
    if is_loopback && url.port_or_known_default() == Some(port) {
        return false;
    }
    if let Some(fragment) = url.fragment() {
        let mut parsed = Url::parse("https://fragment.invalid/").expect("fixed URL");
        parsed.set_query(Some(fragment));
        if fragment.to_ascii_lowercase().contains("token=")
            || parsed.query_pairs().any(|(key, value)| {
                key.eq_ignore_ascii_case("token")
                    || key.to_ascii_lowercase().contains("token=")
                    || value.to_ascii_lowercase().contains("token=")
            })
        {
            return false;
        }
    }
    true
}

/// Exact internal navigation signal, consumed by Tauri before any HTTP
/// request. The decoded target is independently validated like normal links.
fn external_request_url(url: &Url, port: u16) -> Option<Url> {
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port() != Some(port)
        || url.path() != "/__ted_open_external"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let mut pairs = url.query_pairs();
    let (key, target) = pairs.next()?;
    if key != "url" || target.len() > 8192 || pairs.next().is_some() {
        return None;
    }
    let target = Url::parse(&target).ok()?;
    external_link(&target, port).then_some(target)
}

fn open_external(url: &Url, port: u16) -> Result<()> {
    if !external_link(url, port) {
        bail!("Unsafe external link");
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        // ShellExecuteW resolves the user's default HTTP(S) application.
        // Unlike rundll32 invocation, this uses the system URL association
        // directly with a single wide-string argument (no shell parsing).
        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: *mut c_void,
                verb: *const u16,
                file: *const u16,
                params: *const u16,
                directory: *const u16,
                show: i32,
            ) -> isize;
        }
        #[link(name = "ole32")]
        unsafe extern "system" {
            fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
            fn CoUninitialize();
        }
        let filename: Vec<u16> = url.as_str().encode_utf16().chain([0]).collect();
        let verb: Vec<u16> = "open".encode_utf16().chain([0]).collect();
        // This executes on TED's dedicated launcher worker, not on a webview
        // navigation callback. Initialise its COM apartment for shell handlers.
        let status = unsafe { CoInitializeEx(std::ptr::null_mut(), 0x2 | 0x4) };
        if status < 0 {
            bail!("Cannot initialize external browser launcher (HRESULT {status:#x})");
        }
        let result = unsafe {
            let result = ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                filename.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            );
            CoUninitialize();
            result
        };
        if result <= 32 {
            bail!("System browser rejected the external link (code {result})");
        }
    }
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("/usr/bin/open")
            .arg("--")
            .arg(url.as_str())
            .status()?;
        if !status.success() {
            bail!("System browser rejected the external link");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut child = std::process::Command::new("xdg-open")
            .arg(url.as_str())
            .spawn()?;
        thread::spawn(move || {
            let _ = child.wait();
        });
    }
    // Report acceptance without logging any destination URL, query or token.
    println!("TED desktop: system browser request accepted");
    Ok(())
}

pub(crate) fn show(app: &AppHandle, hidden: &AtomicBool) {
    let Some(window) = app.get_window(WINDOW) else {
        eprintln!("TED desktop: main window missing on reopen");
        return;
    };
    if let Err(error) = window.show() {
        eprintln!("TED desktop: show failed: {error}");
    }
    if window.is_minimized().unwrap_or(false) {
        let _ = window.unminimize();
    }
    // On Windows, WM_CLOSE may leave the HWND hidden although the webview
    // layer still thinks it is visible. Explicitly show/restore the owned
    // native window on the UI thread, rather than relying on cached flags.
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn IsWindowVisible(hwnd: *mut std::ffi::c_void) -> i32;
            fn ShowWindow(hwnd: *mut std::ffi::c_void, command: i32) -> i32;
        }
        if let Ok(hwnd) = window.hwnd() {
            // SAFETY: this HWND belongs to our own existing Tauri window;
            // this callback always runs on its UI thread.
            unsafe {
                if IsWindowVisible(hwnd.0) == 0 {
                    ShowWindow(hwnd.0, 9); // SW_RESTORE
                    ShowWindow(hwnd.0, 5); // SW_SHOW
                }
            }
        }
    }
    match window.is_visible() {
        Ok(true) => hidden.store(false, Ordering::SeqCst),
        Ok(false) => eprintln!("TED desktop: window remains hidden after reopen"),
        Err(error) => eprintln!("TED desktop: cannot verify window visibility: {error}"),
    }
    let _ = window.set_focus();
    println!("TED desktop: activation handled");
}

/// Match Pist: detach only a console created for the desktop itself, never
/// a caller's terminal or the CLI paths used by scripts.
pub fn detach_own_console() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
            fn FreeConsole() -> i32;
            fn GetConsoleWindow() -> *mut std::ffi::c_void;
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn ShowWindow(hwnd: *mut std::ffi::c_void, command: i32) -> i32;
        }
        let mut list = [0u32; 2];
        // The buffer is valid for the two process IDs requested.
        unsafe {
            if GetConsoleProcessList(list.as_mut_ptr(), 2) == 1 {
                // Hide the console Explorer allocated to our console-subsystem
                // binary before detaching. Never hide a caller's shared shell.
                let hwnd = GetConsoleWindow();
                if !hwnd.is_null() {
                    ShowWindow(hwnd, 0); // SW_HIDE
                }
                FreeConsole();
            }
        }
    }
}

struct WorkerDone(Arc<AtomicBool>);
impl Drop for WorkerDone {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

pub fn run(
    config: Option<PathBuf>,
    cwd: PathBuf,
    hidden: bool,
    quit: bool,
    keep_session: bool,
) -> Result<()> {
    let config = match config {
        Some(path) => path,
        None if quit => {
            let local = PathBuf::from("ted.toml");
            if local.is_file() {
                local
            } else {
                let exe = std::env::current_exe()?;
                let path = exe
                    .parent()
                    .context("Missing executable directory")?
                    .join("ted.toml");
                if !path.is_file() {
                    bail!("No existing TED configuration for desktop --quit");
                }
                path
            }
        }
        None => crate::default_config_path()?,
    };
    let config = std::path::absolute(config)?;
    let cwd = std::path::absolute(cwd)?;
    let (settings, state_dir) = crate::load_config(&config)?;
    let port = settings.daemon.port;
    let request = if quit {
        "desktop.quit"
    } else {
        "desktop.activate"
    };
    if !quit {
        replace_older_desktop(&state_dir, port);
    }
    let started = std::time::SystemTime::now();
    let Some(lock) = desktop_lock(&state_dir, request)? else {
        return Ok(());
    };
    if quit {
        bail!("No running TED desktop for this configuration");
    }
    let activate = state_dir.join("desktop.activate");
    let quit_file = state_dir.join("desktop.quit");
    // Stale requests from a crashed instance do not affect a subsequent launch.
    for path in [&activate, &quit_file] {
        if fs::metadata(path)
            .and_then(|m| m.modified())
            .is_ok_and(|at| at < started)
        {
            let _ = fs::remove_file(path);
        }
    }
    let (ready_tx, ready_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let (status_tx, status_rx) =
        tokio::sync::watch::channel(ted::statusbar::StatusSnapshot::default());
    let done = Arc::new(AtomicBool::new(false));
    let worker_done = WorkerDone(Arc::clone(&done));
    let options = Options {
        config: settings,
        config_path: config.clone(),
        radar_cwd: cwd.clone(),
        state_dir: state_dir.clone(),
        open_browser: false,
        keep_session,
    };
    let worker = thread::Builder::new()
        .name("ted-desktop-daemon".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let _guard = worker_done;
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(daemon::run_desktop_with_status(
                    options, ready_tx, stop_rx, status_tx,
                ))
        })?;
    let hidden = Arc::new(AtomicBool::new(hidden));
    let explicit_quit = Arc::new(AtomicBool::new(false));
    // No UI navigation until the owned daemon has bound its exact loopback listener.
    // On startup failure or timeout we signal and join the worker rather than
    // starting a second instance against an unrelated port.
    let gui_result = match ready_rx.recv_timeout(Duration::from_secs(15)) {
        Ok(url) => match Url::parse(&url) {
            Ok(url) if local_window_url(&url, port) => run_gui(
                url,
                port,
                &state_dir,
                &config,
                &cwd,
                Arc::clone(&hidden),
                Arc::clone(&done),
                Arc::clone(&explicit_quit),
                status_rx,
            ),
            _ => Err(anyhow::anyhow!("Invalid desktop daemon address")),
        },
        Err(mpsc::RecvTimeoutError::Disconnected) => Ok(()),
        Err(error) => Err(error.into()),
    };
    let _ = stop_tx.send(());
    let server_result = worker
        .join()
        .map_err(|_| anyhow::anyhow!("TED desktop daemon panicked"))?;
    // Release the process lock before restarting the freshly installed executable.
    drop(lock);
    gui_result?;
    if server_result? == Exit::Restart && !explicit_quit.load(Ordering::SeqCst) {
        let mut process = ted::background_process::command(std::env::current_exe()?);
        process.args(["desktop", "--config"]).arg(config);
        process.arg("--cwd").arg(cwd).arg("--keep-session");
        if hidden.load(Ordering::SeqCst) {
            process.arg("--hidden");
        }
        process.spawn().context("Cannot restart TED desktop")?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_gui(
    url: Url,
    port: u16,
    state_dir: &Path,
    config_path: &Path,
    radar_cwd: &Path,
    hidden: Arc<AtomicBool>,
    worker_done: Arc<AtomicBool>,
    explicit_quit: Arc<AtomicBool>,
    status_rx: tokio::sync::watch::Receiver<ted::statusbar::StatusSnapshot>,
) -> Result<()> {
    let terminal_host = crate::desktop_terminal::TerminalHost::new(
        state_dir.to_path_buf(),
        config_path.to_path_buf(),
        radar_cwd.to_path_buf(),
        Arc::clone(&hidden),
    );
    let app = tauri::Builder::default()
        .manage(terminal_host.clone())
        .invoke_handler(tauri::generate_handler![
            crate::desktop_terminal::terminal_snapshot,
            crate::desktop_terminal::terminal_start,
            crate::desktop_terminal::terminal_read,
            crate::desktop_terminal::terminal_history,
            crate::desktop_terminal::terminal_resume,
            crate::desktop_terminal::terminal_write,
            crate::desktop_terminal::terminal_resize,
            crate::desktop_terminal::terminal_close,
            crate::desktop_terminal::terminal_dock,
            crate::desktop_terminal::analysis_approval_proof,
            crate::desktop_terminal::worklog_approval_proof,
            crate::desktop_terminal::development_approval_proof,
        ])
        .build(tauri::generate_context!())?;
    // Only this daemon's exact origin may reach the approval command.
    crate::desktop_terminal::set_dashboard_port(port);
    app.add_capability(
        serde_json::json!({
            "identifier": "dashboard",
            "description": "Dashboard may ask for a one-time analysis approval proof.",
            "webviews": [crate::desktop_terminal::MAIN],
            "remote": { "urls": [format!("http://127.0.0.1:{port}/")] },
            "permissions": crate::desktop_terminal::DASHBOARD_PERMISSIONS
        })
        .to_string(),
    )?;
    let terminal_app = app.handle().clone();
    let (external_tx, external_rx) = mpsc::sync_channel::<Url>(16);
    let external_stop = Arc::new(AtomicBool::new(false));
    let launcher_stopped = external_stop.clone();
    let launcher_app = app.handle().clone();
    // URL association resolution may block briefly. Do not execute it in the
    // WebView2 NewWindowRequested / NavigationStarting callback.
    thread::spawn(move || {
        while !launcher_stopped.load(Ordering::SeqCst) {
            match external_rx.recv_timeout(Duration::from_millis(250)) {
                Ok(url) => {
                    if launcher_stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Err(error) = open_external(&url, port) {
                        eprintln!("TED external link: {error}");
                        if let Some(main) = launcher_app.get_webview(crate::desktop_terminal::MAIN)
                        {
                            // Static message, never include the destination URL.
                            let _=main.eval("window.alert('Bağlantı sistem tarayıcısında açılamadı. Varsayılan tarayıcı ayarınızı kontrol edin.');");
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    let popup_tx = external_tx.clone();
    let worker_host = terminal_host.clone();
    let terminal_stopped = Arc::new(AtomicBool::new(false));
    let stop_terminal = Arc::clone(&terminal_stopped);
    enum UiAction {
        Terminal(crate::desktop_terminal::SelectionRequest),
        Status(crate::desktop_status::Action),
    }
    let (terminal_tx, terminal_rx) = mpsc::sync_channel(8);
    let status_action_tx = terminal_tx.clone();
    let panel = Arc::new(Mutex::new(crate::desktop_status::Panel::None));
    let dashboard_panel = Arc::clone(&panel);
    let status_ready = Arc::new(AtomicBool::new(false));
    let status_ready_event = Arc::clone(&status_ready);
    let status_created = Arc::new(AtomicBool::new(false));
    let status_created_worker = Arc::clone(&status_created);
    let (status_start_tx, status_start_signal) = mpsc::channel();
    let ui_loop_ready = Arc::new(AtomicBool::new(false));
    let ui_loop_ready_watch = Arc::clone(&ui_loop_ready);
    // Precreate dashboard and terminal outside navigation callbacks. Dispatch selection
    // to a serialized worker to avoid reentrant WebView2 calls and filesystem
    // reads inside navigation handlers.
    thread::spawn(move || {
        while !stop_terminal.load(Ordering::SeqCst) {
            match terminal_rx.recv_timeout(Duration::from_millis(250)) {
                Ok(selection) => {
                    if stop_terminal.load(Ordering::SeqCst) {
                        break;
                    }
                    let result = match selection {
                        UiAction::Terminal(request) => {
                            crate::desktop_terminal::open(&terminal_app, &worker_host, request)
                        }
                        UiAction::Status(action) => {
                            // Output is a dashboard dock tab. Approvals must
                            // also reveal the dashboard if terminal maximized.
                            // Park only geometry, never close a PTY.
                            if (action == crate::desktop_status::Action::Output
                                || crate::desktop_terminal::dock_is_maximized(&worker_host))
                                && let Err(e) = crate::desktop_terminal::open(
                                    &terminal_app,
                                    &worker_host,
                                    crate::desktop_terminal::SelectionRequest::Hide,
                                )
                            {
                                eprintln!("TED status dock: {e}");
                                continue;
                            }
                            let app = terminal_app.clone();
                            terminal_app
                                .run_on_main_thread(move || {
                                    if let Some(main) =
                                        app.get_webview(crate::desktop_terminal::MAIN)
                                    {
                                        match main.eval(action.dashboard_event()) {
                                            Ok(()) => println!(
                                                "TED desktop: status action {action:?} dispatched"
                                            ),
                                            Err(e) => eprintln!(
                                                "TED desktop: status action dispatch failed: {e}"
                                            ),
                                        }
                                    }
                                })
                                .map_err(Into::into)
                        }
                    };
                    if let Err(e) = result {
                        eprintln!("TED UI action: {e}");
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    let window = Window::builder(&app, WINDOW)
        .title("TED · Rocket Science")
        .inner_size(1420.0, 880.0)
        .min_inner_size(840.0, 560.0)
        // Avoid flicker while laying out the three non-overlapping child webviews.
        .visible(false)
        .build()?;
    println!("TED desktop: native main window created");
    let size = window.inner_size()?;
    let (dashboard_height, _) =
        crate::desktop_terminal::initial_status_layout(size.height, window.scale_factor()?);
    let theme_app = window.app_handle().clone();
    let dashboard = WebviewBuilder::new(crate::desktop_terminal::MAIN, WebviewUrl::External(url))
        .initialization_script(DESKTOP_NAVIGATION)
        .on_navigation(move |url| {
            if let Some(theme) = crate::desktop_status::theme_url(url, port) {
                // Applied from a short-lived thread on the main loop, never
                // re-entrantly from inside this navigation callback.
                let app = theme_app.clone();
                thread::spawn(move || {
                    let inner = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        crate::desktop_status::apply_theme(&inner, theme)
                    });
                });
                return false;
            }
            if let Some(selection) = crate::desktop_terminal::selection_url(url, port) {
                if let Err(e) = terminal_tx.try_send(UiAction::Terminal(selection)) {
                    eprintln!("TED terminal request queue unavailable: {e}");
                }
                return false;
            }
            if let Some(active) = crate::desktop_status::panel_url(url, port) {
                if let Ok(mut panel) = dashboard_panel.lock() {
                    *panel = active;
                }
                return false;
            }
            if let Some(target) = external_request_url(url, port) {
                if let Err(e) = external_tx.try_send(target) {
                    eprintln!("TED external-link queue unavailable: {e}");
                }
                return false;
            }
            if local_window_url(url, port) {
                return true;
            }
            if external_link(url, port)
                && let Err(e) = external_tx.try_send(url.clone())
            {
                eprintln!("TED external-link queue unavailable: {e}");
            }
            false
        })
        .on_new_window(move |url, _| {
            // Never grant a corporate website a privileged TED webview.
            // In particular don't forward TED's session fragment to an outside app.
            if external_link(&url, port)
                && let Err(e) = popup_tx.try_send(url)
            {
                eprintln!("TED external-link queue unavailable: {e}");
            }
            NewWindowResponse::Deny
        });
    window.add_child(
        dashboard,
        PhysicalPosition::new(0, 0),
        PhysicalSize::new(size.width, dashboard_height),
    )?;
    println!("TED desktop: dashboard view created");
    let terminal = window.add_child(
        crate::desktop_terminal::builder(),
        PhysicalPosition::new(0, dashboard_height.saturating_sub(1) as i32),
        PhysicalSize::new(size.width, 1),
    )?;
    terminal.hide()?;
    println!("TED desktop: terminal view created");
    // WebView2 can deadlock when another child is synchronously created
    // before the native message loop is running. Build the third child from a
    // distinct worker after RunEvent::Ready; do not block activation or
    // construct it in an IPC/navigation/event-handler callback.
    let status_window = window.clone();
    let status_app = app.handle().clone();
    let status_host = terminal_host.clone();
    let status_start_rx = status_rx.clone();
    let status_done = Arc::clone(&worker_done);
    thread::spawn(move || {
        // Hidden/tray-only launches do not need a third WebView2 controller.
        // The existing watcher signals only after activation and loop readiness;
        // this worker sleeps without periodic polling until then.
        if status_start_signal.recv().is_err() || status_done.load(Ordering::SeqCst) {
            return;
        }
        println!("TED desktop: starting status view creation");
        let result: Result<()> = (|| {
            let size = status_window.inner_size()?;
            let (main_height, footer_height) = crate::desktop_terminal::initial_status_layout(
                size.height,
                status_window.scale_factor()?,
            );
            let initial_status = crate::desktop_status::ViewModel {
                status: ted::statusbar::StatusSnapshot::from_watch(
                    &status_start_rx,
                    status_done.load(Ordering::SeqCst),
                ),
                panel: crate::desktop_status::Panel::None,
            };
            status_window.add_child(
                crate::desktop_status::builder(
                    &initial_status,
                    move |action| {
                        if let Err(e) = status_action_tx.try_send(UiAction::Status(action)) {
                            eprintln!("TED desktop: status action queue unavailable: {e}");
                        }
                    },
                    move || status_ready_event.store(true, Ordering::SeqCst),
                ),
                PhysicalPosition::new(0, main_height as i32),
                PhysicalSize::new(size.width, footer_height.max(1)),
            )?;
            status_created_worker.store(true, Ordering::SeqCst);
            println!("TED desktop: status view created");
            let app = status_app.clone();
            status_app.run_on_main_thread(move || {
                if let Err(e) = crate::desktop_terminal::layout(&app, &status_host) {
                    eprintln!("TED desktop: initial status layout: {e}");
                }
            })?;
            Ok(())
        })();
        if let Err(e) = result {
            eprintln!("TED desktop: cannot create native status view: {e}");
            // Failed startup is observable and must never silently leave a
            // half-rendered dashboard with its footer hidden.
            let app = status_app.clone();
            let _ = status_app.run_on_main_thread(move || app.exit(1));
        }
    });
    // A blank, invisible native window is ready for moving the existing
    // webview. Its close button returns the panel to TED without killing PTYs.
    let secondary = Window::builder(&app, crate::desktop_terminal::DETACHED)
        .title("TED · Ajan terminali")
        .inner_size(1120.0, 650.0)
        .min_inner_size(540.0, 300.0)
        .visible(false)
        .build()?;
    let secondary_app = app.handle().clone();
    let secondary_host = terminal_host.clone();
    let watch_terminals = terminal_host.clone();
    secondary.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            if let Err(e) =
                crate::desktop_terminal::request_transition(&secondary_app, &secondary_host, false)
            {
                eprintln!("TED terminal redock: {e}");
            }
        }
        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
            if let Err(e) = crate::desktop_terminal::layout(&secondary_app, &secondary_host) {
                eprintln!("TED detached layout: {e}");
            }
        }
        _ => {}
    });
    if !hidden.load(Ordering::SeqCst) {
        window.show()?;
    }
    let layout_app = app.handle().clone();
    window.on_window_event(move |event| {
        if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) && let Err(error) = crate::desktop_terminal::layout(&layout_app, &terminal_host)
        {
            eprintln!("TED dock layout: {error}");
        }
    });

    let close_window = window.clone();
    let close_hidden = Arc::clone(&hidden);
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            if close_window.hide().is_ok() {
                close_hidden.store(true, Ordering::SeqCst);
                println!("TED desktop: window hidden; background running");
            }
        }
    });
    let show_item = MenuItem::with_id(&app, SHOW, "TED'i aç", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(&app, QUIT, "TED'den tamamen çık", true, None::<&str>)?;
    let menu = Menu::with_items(&app, &[&show_item, &quit_item])?;
    let icon = app
        .default_window_icon()
        .cloned()
        .context("TED tray icon not found")?;
    let hidden_menu = Arc::clone(&hidden);
    let hidden_click = Arc::clone(&hidden);
    let menu_quit = Arc::clone(&explicit_quit);
    let _tray = TrayIconBuilder::with_id("ted-tray")
        .icon(icon)
        .tooltip("TED · Arka plan izleme")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            SHOW => show(app, &hidden_menu),
            QUIT => {
                menu_quit.store(true, Ordering::SeqCst);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(move |tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show(tray.app_handle(), &hidden_click);
            }
        })
        .build(&app)?;

    let handle = app.handle().clone();
    let watch_stop = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&watch_stop);
    let activate = state_dir.join("desktop.activate");
    let quit_file = state_dir.join("desktop.quit");
    let watch_hidden = Arc::clone(&hidden);
    let watch_quit = Arc::clone(&explicit_quit);
    let watch_done = Arc::clone(&worker_done);
    let sessions_file = state_dir.join(SESSIONS_FILE);
    let watch = thread::spawn(move || {
        let mut ticks = 0u32;
        let mut written: Option<usize> = None;
        let mut last_model = None;
        let mut status_requested = false;
        while !stop.load(Ordering::SeqCst) {
            // About once a second; lets a newer launch know whether closing this one loses sessions.
            if ticks.is_multiple_of(4) {
                let open = watch_terminals.open_tabs();
                if written != Some(open) && fs::write(&sessions_file, open.to_string()).is_ok() {
                    written = Some(open);
                }
            }
            ticks = ticks.wrapping_add(1);
            if fs::remove_file(&quit_file).is_ok() {
                watch_quit.store(true, Ordering::SeqCst);
            }
            if fs::remove_file(&activate).is_ok() {
                let app = handle.clone();
                let hidden = Arc::clone(&watch_hidden);
                if let Err(error) = handle.run_on_main_thread(move || show(&app, &hidden)) {
                    eprintln!("TED desktop: activation dispatch failed: {error}");
                }
            }
            // Never enqueue a status eval ahead of startup/activation or while
            // the status child is still being constructed.
            let daemon_done = watch_done.load(Ordering::SeqCst);
            if !status_requested
                && !daemon_done
                && !watch_quit.load(Ordering::SeqCst)
                && ui_loop_ready_watch.load(Ordering::SeqCst)
                && !watch_hidden.load(Ordering::SeqCst)
            {
                status_requested = true;
                let _ = status_start_tx.send(());
            }
            if status_created.load(Ordering::SeqCst) {
                let model = crate::desktop_status::ViewModel {
                    status: ted::statusbar::StatusSnapshot::from_watch(&status_rx, daemon_done),
                    panel: panel.lock().map(|p| *p).unwrap_or_default(),
                };
                if status_ready.swap(false, Ordering::SeqCst) || last_model.as_ref() != Some(&model)
                {
                    last_model = Some(model.clone());
                    let app = handle.clone();
                    let _ = handle
                        .run_on_main_thread(move || crate::desktop_status::render(&app, &model));
                }
            }
            if daemon_done || watch_quit.load(Ordering::SeqCst) {
                let app = handle.clone();
                let _ = handle.run_on_main_thread(move || app.exit(0));
                break;
            }
            thread::sleep(Duration::from_millis(250));
        }
    });
    let exit = app.run_return(move |_, event| {
        if matches!(event, RunEvent::Ready) {
            println!("TED desktop: native event loop ready");
            ui_loop_ready.store(true, Ordering::SeqCst);
        }
        if matches!(event, RunEvent::ExitRequested { .. }) && !worker_done.load(Ordering::SeqCst) {
            explicit_quit.store(true, Ordering::SeqCst);
        }
    });
    terminal_stopped.store(true, Ordering::SeqCst);
    external_stop.store(true, Ordering::SeqCst);
    // Do not join a layout worker that may be dispatching to the closed UI loop.
    watch_stop.store(true, Ordering::SeqCst);
    // The watcher only schedules event-loop actions, so joining cannot wait
    // on the closed UI thread.
    let _ = watch.join();
    if exit != 0 {
        bail!("TED desktop exited with code {exit}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_navigation_stays_on_exact_loopback_origin() {
        let parse = |s: &str| Url::parse(s).unwrap();
        assert!(local_window_url(
            &parse("http://127.0.0.1:7878/#token=abc"),
            7878
        ));
        for url in [
            "https://127.0.0.1:7878/",
            "http://localhost:7878/",
            "http://localhost.:7878/",
            "http://[::ffff:127.0.0.1]:7878/",
            "http://127.0.0.1:7879/",
            "http://127.0.0.1:7878/api/settings",
            "http://127.0.0.1:7878@external.invalid/",
        ] {
            assert!(!local_window_url(&parse(url), 7878));
        }
        assert!(external_link(
            &parse("https://example.invalid/build#L10"),
            7878
        ));
        assert!(!external_link(&parse("file:///etc/passwd"), 7878));
        assert!(!external_link(&parse("javascript:alert(1)"), 7878));
        assert!(!external_link(
            &parse("https://user:secret@example.invalid/"),
            7878
        ));
    }

    #[test]
    fn desktop_external_link_signal_accepts_only_safe_exact_targets() {
        let request = |target: &str| {
            let mut url = Url::parse("http://127.0.0.1:7878/__ted_open_external").unwrap();
            url.query_pairs_mut().append_pair("url", target);
            url
        };
        let target = "https://bitbucket.example/pr/42?file=src%2Fa#L23";
        assert_eq!(
            external_request_url(&request(target), 7878)
                .unwrap()
                .as_str(),
            target
        );
        assert!(external_request_url(&request("http://127.0.0.1:9999/tool"), 7878).is_some());
        for target in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://user:password@example.test/",
            "http://127.0.0.1:7878/#token=abc",
            "http://localhost:7878/",
            "http://localhost.:7878/",
            "http://[::ffff:127.0.0.1]:7878/",
            "https://example.test/#token=abc",
            "https://example.test/#%74oken=abc",
        ] {
            assert!(
                external_request_url(&request(target), 7878).is_none(),
                "{target}"
            );
        }
        let mut extra = request(target);
        extra.query_pairs_mut().append_pair("command", "anything");
        assert!(external_request_url(&extra, 7878).is_none());
        assert!(external_request_url(&request(target), 7879).is_none());
    }

    #[test]
    fn open_sessions_reads_the_count_and_defaults_to_none() {
        let state = tempfile::tempdir().unwrap();
        assert_eq!(open_sessions(state.path()), None);
        fs::write(state.path().join(SESSIONS_FILE), "3").unwrap();
        assert_eq!(open_sessions(state.path()), Some(3));
        fs::write(state.path().join(SESSIONS_FILE), "junk").unwrap();
        assert_eq!(open_sessions(state.path()), None);
        assert_eq!(running_agent_runs(state.path()), 0);
    }

    #[test]
    fn lock_free_probe_follows_the_desktop_lock() {
        let state = tempfile::tempdir().unwrap();
        assert!(desktop_lock_free(state.path()));
        let lock = desktop_lock(state.path(), "desktop.activate")
            .unwrap()
            .unwrap();
        assert!(!desktop_lock_free(state.path()));
        drop(lock);
        assert!(desktop_lock_free(state.path()));
    }

    #[test]
    fn duplicate_desktop_only_requests_activation() {
        let state = tempfile::tempdir().unwrap();
        let lock = desktop_lock(state.path(), "desktop.activate")
            .unwrap()
            .unwrap();
        assert!(
            desktop_lock(state.path(), "desktop.activate")
                .unwrap()
                .is_none()
        );
        assert!(state.path().join("desktop.activate").is_file());
        assert!(
            desktop_lock(state.path(), "desktop.quit")
                .unwrap()
                .is_none()
        );
        assert!(state.path().join("desktop.quit").is_file());
        drop(lock);
        assert!(
            desktop_lock(state.path(), "desktop.activate")
                .unwrap()
                .is_some()
        );
    }
}
