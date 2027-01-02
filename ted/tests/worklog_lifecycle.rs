//! Actual daemon/CLI on the same local state dir; no company endpoints.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
    worklog::Store,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    config: PathBuf,
    state: PathBuf,
    port: u16,
    token: String,
    stop: tokio::sync::oneshot::Sender<()>,
    server: tokio::task::JoinHandle<anyhow::Result<daemon::Exit>>,
}
const DATE: &str = "2026-12-15";
impl Fixture {
    async fn new(backend: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let radar = root.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
        assert!(
            Command::new("rustc")
                .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
                .arg(&radar)
                .status()
                .unwrap()
                .success()
        );
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let config = root.join("ted.toml");
        let state = root.join("state");
        let raw = format!(
            "version=1\n[radar]\nexecutable={}\nno_daemon=true\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nbackend='{backend}'\nauto_send=false\nnotify=false\nrun_at='23:59'\n[workflows]\ndirectory='workflows'\nrunner=false\n[deploy]\nenabled=false\n[jenkins]\nenabled=false\n[pr_gate]\nenabled=false\n[update]\nenabled=false\n",
            serde_json::to_string(&radar.to_string_lossy()).unwrap()
        );
        std::fs::write(&config, &raw).unwrap();
        let draft=serde_json::from_value(json!({"date":DATE,"prepared_at":"","target_minutes":120,"already_logged_minutes":0,"entries":[{"key":"DEMO-1","minutes":60,"comment":"first","status":"draft"},{"key":"DEMO-2","minutes":60,"comment":"second","status":"draft"}]})).unwrap();
        Store::new(&state).save(&draft).unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (stop, stop_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(daemon::run_desktop(
            Options {
                config: TedConfig::parse(&raw).unwrap(),
                config_path: config.clone(),
                radar_cwd: root.clone(),
                state_dir: state.clone(),
                open_browser: false,
                keep_session: false,
            },
            ready_tx,
            stop_rx,
        ));
        let url =
            tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(10)))
                .await
                .unwrap()
                .unwrap();
        let token = url.split_once("#token=").unwrap().1.into();
        Self {
            _temp: temp,
            root,
            config,
            state,
            port,
            token,
            stop,
            server,
        }
    }
    async fn http(&self, method: &str, suffix: &str, body: Value) -> (String, Value) {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", self.port))
            .await
            .unwrap();
        let b = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let req = format!(
            "{method} /api/worklog/{DATE}{suffix} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nX-Ted-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
            self.port,
            self.port,
            self.token,
            b.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut bytes = vec![];
        tokio::time::timeout(Duration::from_secs(20), s.read_to_end(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        let raw = String::from_utf8(bytes).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        (
            head.lines().next().unwrap().into(),
            serde_json::from_str(body).unwrap_or_else(|_| json!(body)),
        )
    }
    fn cli_command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
        cmd.arg("worklog")
            .arg("--config")
            .arg(&self.config)
            .arg("--cwd")
            .arg(&self.root)
            .env("TED_TOOLS_LOG_DIR", self.root.join("error-logs"))
            .args(args)
            .args(["--date", DATE]);
        cmd
    }
    fn cli(&self, args: &[&str]) -> Output {
        self.cli_command(args).output().unwrap()
    }
    fn rpc(&self, method: &str, params: Value) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
            .arg("mcp")
            .arg("--config")
            .arg(&self.config)
            .arg("--cwd")
            .arg(&self.root)
            .env("TED_TOOLS_LOG_DIR", self.root.join("error-logs"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(
            child.stdin.take().unwrap(),
            "{}",
            json!({
                "jsonrpc":"2.0","id":1,"method":method,"params":params
            })
        )
        .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
    }
    fn mcp_inventory(&self, args: Value) -> Value {
        self.rpc(
            "tools/call",
            json!({"name":"ted_worklog_inventory","arguments":args}),
        )
    }
    fn attempts(&self) -> usize {
        std::fs::read_to_string(self.root.join("worklog-attempts"))
            .unwrap_or_default()
            .lines()
            .count()
    }
    async fn close(self) {
        let _ = self.stop.send(());
        self.server.await.unwrap().unwrap();
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_worklog_cli_http_stale_concurrent_uncertain() {
    let f = Fixture::new("jira").await;
    let (status, preview) = f.http("GET", "/preview", Value::Null).await;
    assert!(status.contains("200"), "{status} {preview}");
    let cli = f.cli(&["preview"]);
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&cli.stdout).unwrap(),
        preview
    );
    let old = preview["expected"].as_str().unwrap();
    assert!(!f.cli(&["send", "--expected", old]).status.success());
    assert!(!f.http("POST", "/send", json!({})).await.0.contains("200"));
    assert_eq!(f.attempts(), 0);
    let (_, draft) = f.http("GET", "", Value::Null).await;
    let (status,_)=f.http("PUT","",json!({"revision":draft["revision"],"entries":[{"key":"DEMO-1","minutes":60,"comment":"changed"},{"key":"DEMO-2","minutes":60,"comment":"second"}]})).await;
    assert!(status.contains("200"), "{status}");
    assert!(
        !f.cli(&["send", "--expected", old, "--yes"])
            .status
            .success()
    );
    assert_eq!(f.attempts(), 0);
    let (_, preview) = f.http("GET", "/preview", Value::Null).await;
    let expected = preview["expected"].as_str().unwrap();
    std::fs::write(f.root.join("worklog-actor"), "other").unwrap();
    assert!(
        !f.cli(&["send", "--expected", expected, "--yes"])
            .status
            .success()
    );
    assert_eq!(f.attempts(), 0);
    std::fs::remove_file(f.root.join("worklog-actor")).unwrap();
    // Cross-process contention: CLI owns real state-dir lock while daemon POST/prepare denied.
    std::fs::write(f.root.join("worklog-delay"), "").unwrap();
    let mut child = f
        .cli_command(&["send", "--expected", expected, "--yes"])
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if f.attempts() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(f.attempts(), 1);
    assert!(
        f.http(
            "POST",
            "/send",
            json!({"expected":expected,"confirmed":true})
        )
        .await
        .0
        .contains("409")
    );
    assert!(
        !f.http("POST", "/prepare", Value::Null)
            .await
            .0
            .contains("200")
    );
    assert!(child.wait().unwrap().success());
    assert_eq!(f.attempts(), 2);
    assert!(
        !f.cli(&["send", "--expected", expected, "--yes"])
            .status
            .success()
    );
    assert_eq!(f.attempts(), 2);
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_reply_and_legacy_failed_never_replayed() {
    for scenario in ["worklog-lost-reply", "worklog-malformed"] {
        let f = Fixture::new("jira").await;
        let (_, preview) = f.http("GET", "/preview", Value::Null).await;
        std::fs::write(f.root.join(scenario), "").unwrap();
        let (_, draft) = f
            .http(
                "POST",
                "/send",
                json!({"expected":preview["expected"],"confirmed":true}),
            )
            .await;
        assert_eq!(draft["entries"][0]["status"], "uncertain");
        assert_eq!(f.attempts(), 1);
        std::fs::remove_file(f.root.join(scenario)).unwrap();
        assert!(!f.cli(&["preview"]).status.success());
        assert!(!f.cli(&["prepare", "--force"]).status.success());
        assert!(
            !f.cli(&[
                "send",
                "--expected",
                preview["expected"].as_str().unwrap(),
                "--yes"
            ])
            .status
            .success()
        );
        assert_eq!(f.attempts(), 1);
        let stored = Store::new(&f.state).load(DATE).unwrap().unwrap();
        assert_eq!(
            stored.entries[0].status,
            ted::worklog::EntryStatus::Uncertain
        );
        // A historical Uncertain error string claiming "no dispatch" is not
        // trusted evidence; never promote it to the new blocked recheck mode.
        let mut raw = serde_json::to_value(stored).unwrap();
        raw["entries"][0]["error"] = json!(
            "Remote state ambiguous before dispatch; no new write sent. Entire day blocked until reconciliation"
        );
        std::fs::write(
            f.state.join("worklog").join(format!("{DATE}.json")),
            raw.to_string(),
        )
        .unwrap();
        assert!(!f.cli(&["preview"]).status.success());
        // Legacy opaque Failed must be protected too, even if raw text mentions 429.

        raw["entries"][0]["status"] = json!("failed");
        raw["entries"][0]["error"] = json!("HTTP 429 unknown");
        raw["entries"][0].as_object_mut().unwrap().remove("receipt");
        std::fs::write(
            f.state.join("worklog").join(format!("{DATE}.json")),
            raw.to_string(),
        )
        .unwrap();
        assert!(!f.cli(&["preview"]).status.success());
        assert!(!f.cli(&["prepare", "--force"]).status.success());
        assert_eq!(f.attempts(), 1);
        f.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirmed_first_and_known_no_dispatch_vs_uncertain_second() {
    for (fixture, second) in [
        ("worklog-no-dispatch", "failed"),
        ("worklog-lost-key", "uncertain"),
    ] {
        let f = Fixture::new("jira").await;
        std::fs::write(f.root.join(fixture), "DEMO-2").unwrap();
        let (_, preview) = f.http("GET", "/preview", Value::Null).await;
        let (_, draft) = f
            .http(
                "POST",
                "/send",
                json!({"expected":preview["expected"],"confirmed":true}),
            )
            .await;
        assert_eq!(draft["entries"][0]["status"], "sent");
        assert_eq!(draft["entries"][1]["status"], second);
        assert_eq!(f.attempts(), if second == "failed" { 1 } else { 2 });
        std::fs::remove_file(f.root.join(fixture)).unwrap();
        if second == "failed" {
            let (_, fresh) = f.http("GET", "/preview", Value::Null).await;
            assert_eq!(fresh["entries"].as_array().unwrap().len(), 1);
            assert!(
                f.cli(&[
                    "send",
                    "--expected",
                    fresh["expected"].as_str().unwrap(),
                    "--yes"
                ])
                .status
                .success()
            );
        } else {
            assert!(!f.cli(&["preview"]).status.success());
        }
        assert_eq!(f.attempts(), 2, "confirmed first row must not be replayed");
        f.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_sender_keeps_durable_attempt_fence_after_lock_release() {
    let f = Fixture::new("jira").await;
    let (_, preview) = f.http("GET", "/preview", Value::Null).await;
    let expected = preview["expected"].as_str().unwrap();
    std::fs::write(f.root.join("worklog-delay"), "").unwrap();
    let mut child = f
        .cli_command(&["send", "--expected", expected, "--yes"])
        .spawn()
        .unwrap();
    for _ in 0..300 {
        if f.attempts() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(f.attempts(), 1);
    let saved = Store::new(&f.state).load(DATE).unwrap().unwrap();
    assert_eq!(
        saved.entries[0].status,
        ted::worklog::EntryStatus::Uncertain,
        "persisted before response"
    );
    child.kill().unwrap();
    child.wait().unwrap();
    // Detached Radar may complete after its TED parent exits. Never classify
    // this as no dispatch or rely on cancellation stopping the remote call.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!f.cli(&["preview"]).status.success());
    assert!(
        !f.http(
            "POST",
            "/send",
            json!({"expected":expected,"confirmed":true})
        )
        .await
        .0
        .contains("200")
    );
    assert!(!f.cli(&["prepare", "--force"]).status.success());
    assert_eq!(f.attempts(), 1);
    f.close().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worklog_parent_retarget_during_sender_preflight_never_dispatches() {
    let f = Fixture::new("jira").await;
    let (_, preview) = f.http("GET", "/preview", Value::Null).await;
    let expected = preview["expected"].as_str().unwrap();
    std::fs::write(f.root.join("worklog-context-delay"), "").unwrap();
    let mut child = f
        .cli_command(&["send", "--expected", expected, "--yes"])
        .spawn()
        .unwrap();
    for _ in 0..300 {
        if f.root.join("worklog-context-waiting").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(f.root.join("worklog-context-waiting").exists());
    let dir = f.state.join("worklog");
    let pinned = f.state.join("pinned-worklog");
    let other = f.state.join("other-worklog");
    std::fs::rename(&dir, &pinned).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::fs::copy(
        pinned.join(format!("{DATE}.json")),
        other.join(format!("{DATE}.json")),
    )
    .unwrap();
    std::os::unix::fs::symlink(&other, &dir).unwrap();
    assert!(!child.wait().unwrap().success());
    assert_eq!(f.attempts(), 0);
    assert!(!other.join(format!("{DATE}.lock")).exists());
    assert_eq!(
        std::fs::read(pinned.join(format!("{DATE}.json"))).unwrap(),
        std::fs::read(other.join(format!("{DATE}.json"))).unwrap()
    );
    std::fs::remove_file(&dir).unwrap();
    std::fs::rename(&pinned, &dir).unwrap();
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worklog_ambiguous_preflight_recheck_only_exact_payload_and_edit_cannot_shift_start() {
    let f = Fixture::new("tempo").await;
    let (_, draft) = f.http("GET", "", Value::Null).await;
    let (status,_)=f.http("PUT","",json!({"revision":draft["revision"],"entries":[{"key":"DEMO-1","minutes":0,"comment":"zero"},{"key":"DEMO-2","minutes":60,"comment":"second"},{"key":"DEMO-3","minutes":60,"comment":"third"}]})).await;
    assert!(status.contains("200"));
    let (_, preview) = f.http("GET", "/preview", Value::Null).await;
    std::fs::write(f.root.join("worklog-blocked"), "ambiguous_search").unwrap();
    let (_, draft) = f
        .http(
            "POST",
            "/send",
            json!({"expected":preview["expected"],"confirmed":true}),
        )
        .await;
    assert_eq!(draft["entries"][0]["status"], "draft");
    assert_eq!(draft["entries"][1]["status"], "blocked");
    assert_eq!(
        draft["entries"][1]["receipt"]["blocked_reason"],
        "ambiguous_search"
    );
    assert_eq!(draft["entries"][2]["status"], "draft");
    let stored = Store::new(&f.state).load(DATE).unwrap().unwrap();
    assert!(stored.manual_recheck_required());
    assert!(!stored.auto_rate_retry_due(i64::MAX));
    std::fs::write(f.root.join("worklog-actor"), "different").unwrap();
    assert!(
        !f.cli(&["preview"]).status.success(),
        "blocked recheck cannot change actor"
    );
    std::fs::remove_file(f.root.join("worklog-actor")).unwrap();
    assert_eq!(f.attempts(), 0);
    let (status,_)=f.http("PUT","",json!({"revision":draft["revision"],"entries":[{"key":"DEMO-1","minutes":30,"comment":"shift"},{"key":"DEMO-2","minutes":60,"comment":"second"},{"key":"DEMO-3","minutes":60,"comment":"third"}]})).await;
    assert!(!status.contains("200"));
    let (_, same) = f.http("GET", "", Value::Null).await;
    assert_eq!(same["revision"], draft["revision"]);
    assert_eq!(same["entries"][0]["minutes"], 0);
    let (_, recheck) = f.http("GET", "/preview", Value::Null).await;
    assert_eq!(recheck["entries"].as_array().unwrap().len(), 1);
    assert_eq!(recheck["entries"][0], preview["entries"][0]);
    assert_eq!(recheck["observe_only"], false);
    // Still ambiguous: no external POST and remaining row paused.
    let (_, again) = f
        .http(
            "POST",
            "/send",
            json!({"expected":recheck["expected"],"confirmed":true}),
        )
        .await;
    assert_eq!(again["entries"][1]["status"], "blocked");
    assert_eq!(f.attempts(), 0);
    std::fs::remove_file(f.root.join("worklog-blocked")).unwrap();
    // A known no-dispatch error while rechecking must not unblock other rows.
    std::fs::write(f.root.join("worklog-no-dispatch"), "DEMO-2").unwrap();
    let (_, recheck) = f.http("GET", "/preview", Value::Null).await;
    let (_, again) = f
        .http(
            "POST",
            "/send",
            json!({"expected":recheck["expected"],"confirmed":true}),
        )
        .await;
    assert_eq!(again["entries"][1]["status"], "blocked");
    assert_eq!(f.attempts(), 0);
    std::fs::remove_file(f.root.join("worklog-no-dispatch")).unwrap();
    let (_, recheck) = f.http("GET", "/preview", Value::Null).await;
    assert!(
        f.cli(&[
            "send",
            "--expected",
            recheck["expected"].as_str().unwrap(),
            "--yes"
        ])
        .status
        .success()
    );
    let (_, resolved) = f.http("GET", "", Value::Null).await;
    assert_eq!(resolved["entries"][1]["status"], "sent");
    assert_eq!(resolved["entries"][2]["status"], "draft");
    assert_eq!(f.attempts(), 1);
    assert_eq!(resolved["auto_send_attempted"], true);
    let (_, remaining) = f.http("GET", "/preview", Value::Null).await;
    assert_eq!(remaining["entries"][0]["issue"], "DEMO-3");
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worklog_known_marker_conflict_is_sticky_observation_only() {
    let f = Fixture::new("tempo").await;
    std::fs::write(f.root.join("worklog-blocked"), "existing_marker_conflict").unwrap();
    let (_, plan) = f.http("GET", "/preview", Value::Null).await;
    let (_, draft) = f
        .http(
            "POST",
            "/send",
            json!({"expected":plan["expected"],"confirmed":true}),
        )
        .await;
    assert_eq!(draft["entries"][0]["status"], "blocked");
    assert_eq!(
        draft["entries"][0]["receipt"]["blocked_reason"],
        "existing_marker_conflict"
    );
    std::fs::remove_file(f.root.join("worklog-blocked")).unwrap();
    let (_, recheck) = f.http("GET", "/preview", Value::Null).await;
    assert_eq!(recheck["observe_only"], true);
    assert_eq!(recheck["entries"].as_array().unwrap().len(), 1);
    // Marker disappearance cannot authorize a creation.
    assert!(
        !f.cli(&[
            "send",
            "--expected",
            recheck["expected"].as_str().unwrap(),
            "--yes"
        ])
        .status
        .success()
    );
    let (_, draft) = f.http("GET", "", Value::Null).await;
    assert_eq!(draft["entries"][0]["status"], "blocked");
    assert_eq!(f.attempts(), 0);
    // Even a newly unreadable search must not lower the sticky conflict.
    std::fs::write(f.root.join("worklog-blocked"), "ambiguous_search").unwrap();
    let (_, recheck) = f.http("GET", "/preview", Value::Null).await;
    let (_, draft) = f
        .http(
            "POST",
            "/send",
            json!({"expected":recheck["expected"],"confirmed":true}),
        )
        .await;
    assert_eq!(
        draft["entries"][0]["receipt"]["blocked_reason"],
        "existing_marker_conflict"
    );
    std::fs::remove_file(f.root.join("worklog-blocked")).unwrap();
    std::fs::write(f.root.join("worklog-observed-marker"), "").unwrap();
    let (_, recheck) = f.http("GET", "/preview", Value::Null).await;
    assert_eq!(recheck["observe_only"], true);
    let (_, confirmed) = f
        .http(
            "POST",
            "/send",
            json!({"expected":recheck["expected"],"confirmed":true}),
        )
        .await;
    assert_eq!(confirmed["entries"][0]["status"], "sent");
    assert_eq!(confirmed["entries"][0]["receipt"]["outcome"], "observed");
    assert_eq!(confirmed["entries"][0]["receipt"]["id"], "42");
    assert_eq!(confirmed["entries"][1]["status"], "draft");
    assert_eq!(f.attempts(), 0);
    assert_eq!(
        std::fs::read_to_string(f.root.join("worklog-observe-checks"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    f.close().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worklog_confirmed_post_local_persistence_failure_retries_only_local_file() {
    use std::os::unix::fs::PermissionsExt;
    for permanent in [false, true] {
        let f = Fixture::new("jira").await;
        let (_, draft) = f.http("GET", "", Value::Null).await;
        let (status,_)=f.http("PUT","",json!({"revision":draft["revision"],"entries":[{"key":"DEMO-1","minutes":60,"comment":"single"}]})).await;
        assert!(status.contains("200"));
        let (_, preview) = f.http("GET", "/preview", Value::Null).await;
        let expected = preview["expected"].as_str().unwrap();
        std::fs::write(f.root.join("worklog-response-gate"), "").unwrap();
        let mut child = f
            .cli_command(&["send", "--expected", expected, "--yes"])
            .spawn()
            .unwrap();
        for _ in 0..300 {
            if f.root.join("worklog-response-ready").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(f.root.join("worklog-response-ready").exists());
        assert_eq!(f.attempts(), 1);
        let dir = f.state.join("worklog");
        let old = std::fs::metadata(&dir).unwrap().permissions();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let denied = std::fs::write(dir.join("permission-probe"), "").is_err();
        std::fs::write(f.root.join("worklog-response-release"), "").unwrap();
        if !denied {
            // Privileged Unix runners may bypass discretionary permissions;
            // portable unit test above independently injects local save errors.
            std::fs::set_permissions(&dir, old).unwrap();
            child.wait().unwrap();
            f.close().await;
            continue;
        }
        let result = if permanent {
            let result = child.wait().unwrap();
            std::fs::set_permissions(&dir, old).unwrap();
            result
        } else {
            tokio::time::sleep(Duration::from_millis(200)).await;
            std::fs::set_permissions(&dir, old).unwrap();
            child.wait().unwrap()
        };
        assert_eq!(result.success(), !permanent);
        let stored = Store::new(&f.state).load(DATE).unwrap().unwrap();
        assert_eq!(
            stored.entries[0].status,
            if permanent {
                ted::worklog::EntryStatus::Uncertain
            } else {
                ted::worklog::EntryStatus::Sent
            }
        );
        assert_eq!(
            f.attempts(),
            1,
            "local receipt retries must never dispatch again"
        );
        assert!(
            !f.cli(&["send", "--expected", expected, "--yes"])
                .status
                .success()
        );
        assert_eq!(f.attempts(), 1);
        f.close().await;
    }
}

/// Construct receipts with the exact same typed serialization and digest as
/// production, not a loose JSON hash. All identities and diagnostics are fake.
fn inventory_entry(
    key: &str,
    backend: &str,
    status: &str,
    outcome: &str,
    id: Value,
    blocker: Value,
) -> Value {
    let payload: ted::worklog::Payload = serde_json::from_value(json!({
        "backend":backend, "context":{"profile":"SECRET_PROFILE","site":"https://SECRET_USER:SECRET_PASSWORD@example.invalid","actor":"SECRET_ACTOR"},
        "issue":key,"date":DATE,"start":"2026-12-15T09:00:00.000+0300","utc_offset":"+0300",
        "minutes":30,"comment":"SECRET_COMMENT","attributes":[["SECRET_ATTR","SECRET_VALUE"]],"marker":"SECRET_MARKER"
    })).unwrap();
    use sha2::{Digest, Sha256};
    let token = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&payload).unwrap())
    );
    json!({"key":key,"minutes":30,"status":status,"comment":"SECRET_COMMENT","summary":"SECRET_SUMMARY",
        "error":"SECRET_ERROR","note":"SECRET_NOTE","receipt":{"payload":payload,"token":token,
        "outcome":outcome,"id":id,"blocked_reason":blocker}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_inventory_actual_cli_mcp_http_redacts_and_never_dispatches() {
    let f = Fixture::new("jira").await;
    let path = f.state.join("worklog").join(format!("{DATE}.json"));
    let mut raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    // Canonically hashed but over the shared 32 KiB preview boundary:
    // the inventory must not advertise it as a usable proof candidate.
    let mut oversized = inventory_entry(
        "DEMO-8",
        "jira",
        "uncertain",
        "attempted",
        Value::Null,
        Value::Null,
    );
    oversized["comment"] = json!("SECRET_秘密".repeat(4000));
    oversized["receipt"]["payload"]["comment"] = oversized["comment"].clone();
    let payload: ted::worklog::Payload =
        serde_json::from_value(oversized["receipt"]["payload"].clone()).unwrap();
    use sha2::{Digest, Sha256};
    oversized["receipt"]["token"] = json!(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&payload).unwrap())
    ));
    // A valid synthetic annotation as stored by the native-only flow.
    // Its ID is local metadata only and must contribute to a distinct held bucket.
    let mut annotated = inventory_entry(
        "DEMO-11",
        "jira",
        "uncertain",
        "attempted",
        Value::Null,
        Value::Null,
    );
    // Legacy malformed IDs elsewhere in this fixture deliberately remain opaque.
    // Use a separate synthetic context so the annotation does not conflict
    // with an unidentified legacy receipt in the same backend/context.
    annotated["receipt"]["payload"]["context"]["profile"] = json!("OTHER_FIXTURE_CONTEXT");
    let payload: ted::worklog::Payload =
        serde_json::from_value(annotated["receipt"]["payload"].clone()).unwrap();
    annotated["receipt"]["token"] = json!(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&payload).unwrap())
    ));
    let context: ted::worklog::Identity =
        serde_json::from_value(annotated["receipt"]["payload"]["context"].clone()).unwrap();
    let context_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&context).unwrap())
    );
    let revision = "a".repeat(64);
    let token = annotated["receipt"]["token"].as_str().unwrap();
    let evidence = (
        "worklog.native_local_observation.v1",
        1_u32,
        &revision,
        token,
        &context_digest,
        "jira",
        "DEMO-11",
        DATE,
        "77",
    );
    let evidence_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&evidence).unwrap())
    );
    annotated["receipt"]["local_observation"] = json!({
        "schema":1, "receipt_id":"77", "original_revision":revision,
        "receipt_token":token, "context_digest":context_digest,
        "evidence_digest":evidence_digest, "reviewed_at":"2026-12-15T00:00:00Z"
    });
    raw["entries"] = json!([
        inventory_entry("DEMO-1","jira","uncertain","SECRET_OUTCOME",json!("SECRET_ID"),json!("SECRET_BLOCKER")),
        inventory_entry("DEMO-2","tempo","blocked","blocked",Value::Null,json!("ambiguous_search")),
        inventory_entry("DEMO-3","jira","sent","confirmed",json!("42"),Value::Null),
        inventory_entry("DEMO-4","jira","failed","not_dispatched",Value::Null,Value::Null),
        inventory_entry("DEMO-5","SECRET_BACKEND","uncertain","confirmed",json!("00042"),Value::Null),
        {"key":"DEMO-6","minutes":45,"status":"failed","error":"SECRET_LEGACY"},
        {"key":"DEMO-7","minutes":120,"status":"sent","comment":"SECRET_LEGACY"},
        oversized,
        inventory_entry("DEMO-9","jira","uncertain","attempted",json!("42"),Value::Null),
        {"key":"DEMO-10","minutes":15,"status":"draft","comment":"SECRET_DRAFT"},
        annotated
    ]);
    let before = serde_json::to_vec_pretty(&raw).unwrap();
    std::fs::write(&path, &before).unwrap();
    // A claim elsewhere must not prevent inventory; no new lock is acquired.
    let claim = Store::new(&f.state).claim(DATE).unwrap();
    let (status, http) = f.http("GET", "/inventory", Value::Null).await;
    assert!(status.contains("200"), "{status} {http}");
    let cli = f.cli(&["inventory"]);
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    assert_eq!(serde_json::from_slice::<Value>(&cli.stdout).unwrap(), http);
    let mcp = f.mcp_inventory(json!({"date":DATE}));
    assert_ne!(mcp["isError"], true);
    assert_eq!(
        serde_json::from_str::<Value>(mcp["content"][0]["text"].as_str().unwrap()).unwrap(),
        http
    );
    let listing = f.rpc("tools/list", json!({}));
    let tool = listing["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "ted_worklog_inventory")
        .unwrap();
    assert_eq!(
        tool["annotations"],
        json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false})
    );
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    let contract: Value =
        serde_json::from_str(include_str!("../docs/contracts/worklog-inventory.json")).unwrap();
    let op = &contract["operations"][0];
    assert_eq!(tool["name"], op["mcp"]);
    assert_eq!(tool["inputSchema"]["required"], op["mcp_required"]);
    assert_eq!(op["effect"], "read");
    assert_eq!(op["confirmation"], Value::Null);
    assert!(!listing["tools"].as_array().unwrap().iter().any(|t| {
        t["name"].as_str().is_some_and(|name| {
            name.starts_with("ted_worklog_")
                && !matches!(
                    name,
                    "ted_worklog_inventory" | "ted_worklog_reconcile_preview"
                )
        })
    }));

    assert_eq!(
        http["evidence"],
        "saved_local_only_not_remote_proof_or_retry_permission"
    );
    assert_eq!(http["full_day_blocked"], true);
    let rows = http["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 11);
    assert_eq!(
        http["summary"],
        json!({
            "draft":1,"sent":2,"failed":1,"blocked":1,"uncertain":6,
            "held_jira_id_review":1,"held_tempo_marker_review":1,"held_no_usable_receipt":4,"held_local_observation_review":1
        })
    );
    assert_eq!(
        http["saved_minutes"],
        json!({
            "total":420,"draft":15,"sent_recorded":150,"failed":30,"blocked":30,
            "uncertain":195,"held":225
        })
    );
    assert_eq!(rows[0]["receipt_outcome"], "unknown_legacy");
    assert_eq!(rows[0]["blocked_reason"], "unknown_legacy");
    assert_eq!(rows[0]["receipt_id"], Value::Null);
    assert_eq!(rows[0]["next_action"], "blocked_no_usable_receipt");
    assert_eq!(
        rows[1]["next_action"],
        "verify_exact_tempo_marker_separately"
    );
    assert_eq!(rows[2]["receipt_id"], "42");
    assert_eq!(rows[2]["next_action"], "recorded_sent_read_only");
    assert_eq!(
        rows[3]["next_action"],
        "recorded_not_dispatched_review_only"
    );
    assert_eq!(rows[4]["receipt_backend"], "unknown_legacy");
    assert_eq!(rows[4]["receipt_id"], Value::Null);
    assert_eq!(rows[4]["next_action"], "blocked_no_usable_receipt");
    assert_eq!(rows[5]["status"], "uncertain");
    assert_eq!(rows[5]["next_action"], "blocked_no_usable_receipt");
    assert_eq!(rows[6]["next_action"], "legacy_sent_unverified");
    assert_eq!(rows[7]["next_action"], "blocked_no_usable_receipt");
    assert_eq!(rows[8]["next_action"], "verify_exact_jira_id_separately");
    assert_eq!(rows[9]["next_action"], "review_saved_draft");
    assert_eq!(
        rows[10]["next_action"],
        "recorded_local_observation_review_only"
    );
    assert_eq!(rows[10]["status"], "uncertain");
    assert_eq!(rows[10]["receipt_id"], Value::Null);
    assert_eq!(rows[10]["local_observation_id"], "77");
    assert!(rows[9].get("local_observation_id").is_none());
    let request = json!({"date":DATE,"issue":"DEMO-8","revision":http["revision"],"jira_id":"42"});
    let (status, denied) = f.http("POST", "/reconcile/preview", request.clone()).await;
    assert!(!status.contains("200"));
    assert!(!denied.to_string().contains("SECRET"));
    let preview = f.cli(&[
        "reconcile-preview",
        "--issue",
        "DEMO-8",
        "--revision",
        http["revision"].as_str().unwrap(),
        "--jira-id",
        "42",
    ]);
    assert!(!preview.status.success());
    assert!(!String::from_utf8_lossy(&preview.stderr).contains("SECRET"));
    let mcp_preview = f.rpc(
        "tools/call",
        json!({"name":"ted_worklog_reconcile_preview","arguments":request}),
    );
    assert_eq!(mcp_preview["isError"], true);
    assert!(!mcp_preview.to_string().contains("SECRET"));
    assert!(!http.to_string().contains("SECRET"));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(f.attempts(), 0);
    assert!(
        !f.root.join("executed").exists(),
        "inventory must not call Radar"
    );
    assert_eq!(
        f.mcp_inventory(json!({"date":DATE,"confirmed":true}))["isError"],
        true
    );
    assert_eq!(
        f.mcp_inventory(json!({"date":"../unsafe"}))["isError"],
        true
    );
    assert_eq!(f.mcp_inventory(json!([DATE]))["isError"], true);
    for args in [
        json!({"date":"SECRET_invalid_date"}),
        json!({"SECRET_UNKNOWN":"value"}),
        json!({"date":["SECRET_wrong_type"]}),
    ] {
        let result = f.mcp_inventory(args);
        assert_eq!(result["isError"], true);
        assert!(!result.to_string().contains("SECRET"));
    }

    let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", f.port))
        .await
        .unwrap();
    sock.write_all(format!("GET /api/worklog/{DATE}/inventory HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nConnection: close\r\n\r\n",f.port,f.port).as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), sock.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    assert!(
        String::from_utf8(bytes)
            .unwrap()
            .starts_with("HTTP/1.1 401 ")
    );
    drop(claim);
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_inventory_invalid_and_oversized_state_fail_closed() {
    let f = Fixture::new("tempo").await;
    let path = f.state.join("worklog").join(format!("{DATE}.json"));
    let original: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let check = |message: &str| assert!(!message.contains("SECRET"));
    let mut raw = original.clone();
    raw["entries"] = json!([inventory_entry(
        "DEMO-1",
        "jira",
        "uncertain",
        "SECRET_outcome",
        Value::Null,
        Value::Null
    )]);
    raw["entries"][0]["receipt"]["token"] = json!("SECRET_INVALID");
    std::fs::write(&path, raw.to_string()).unwrap();
    let (status, view) = f.http("GET", "/inventory", Value::Null).await;
    assert!(!status.contains("200"));
    check(&view.to_string());
    let cli = f.cli(&["inventory"]);
    assert!(!cli.status.success());
    check(&String::from_utf8_lossy(&cli.stderr));
    let mcp = f.mcp_inventory(json!({"date":DATE}));
    assert_eq!(mcp["isError"], true);
    check(&mcp.to_string());
    raw = original.clone();
    raw["entries"] = Value::Array(
        (1..=1001)
            .map(|n| json!({"key":format!("DEMO-{n}"),"minutes":1,"status":"draft"}))
            .collect(),
    );
    std::fs::write(&path, raw.to_string()).unwrap();
    assert!(
        !f.http("GET", "/inventory", Value::Null)
            .await
            .0
            .contains("200")
    );
    let bytes = vec![b' '; 16 * 1024 * 1024 + 1];
    std::fs::write(&path, &bytes).unwrap();
    assert!(
        !f.http("GET", "/inventory", Value::Null)
            .await
            .0
            .contains("200")
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(f.attempts(), 0);
    assert!(
        !f.root.join("executed").exists(),
        "inventory must not call Radar"
    );
    // Preserve the original target after rejecting aliased state.
    #[cfg(unix)]
    {
        let foreign = f.root.join("foreign.json");
        std::fs::write(&foreign, original.to_string()).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&foreign, &path).unwrap();
        assert!(
            !f.http("GET", "/inventory", Value::Null)
                .await
                .0
                .contains("200")
        );
        assert_eq!(
            std::fs::read_to_string(&foreign).unwrap(),
            original.to_string()
        );
    }
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_preview_parity_preserves_fence_and_never_replays() {
    use sha2::{Digest, Sha256};
    let f = Fixture::new("jira").await;
    let path = f.state.join("worklog").join(format!("{DATE}.json"));
    let mut raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut entries = Vec::new();
    for (backend, key) in [("jira", "DEMO-1"), ("tempo", "DEMO-2")] {
        let payload:ted::worklog::Payload=serde_json::from_value(json!({
            "backend":backend,"context":{"profile":"fixture","site":"https://jira.example/rest/api/2","actor":"fixture"},
            "issue":key,"date":DATE,"start":"09:00","utc_offset":if backend=="jira"{"+00:00"}else{""},
            "minutes":60,"comment":"SECRET_COMMENT","attributes":[],
            "marker":if backend=="tempo"{"[ted:2026-12-15:DEMO-2]"}else{""}
        })).unwrap();
        let token = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&payload).unwrap())
        );
        entries.push(json!({"key":key,"minutes":60,"status":"uncertain","comment":"SECRET_COMMENT","error":"SECRET_DIAGNOSTIC",
            "receipt":{"payload":payload,"token":token,"outcome":"attempted","id":null}}));
    }
    raw["entries"] = json!(entries);
    let before = serde_json::to_vec_pretty(&raw).unwrap();
    std::fs::write(&path, &before).unwrap();
    let (_, inventory) = f.http("GET", "/inventory", Value::Null).await;
    let revision = inventory["revision"].as_str().unwrap();
    let request = json!({"date":DATE,"issue":"DEMO-1","revision":revision,"jira_id":"42"});
    let mcp = |args| {
        f.rpc(
            "tools/call",
            json!({"name":"ted_worklog_reconcile_preview","arguments":args}),
        )
    };
    let _claim = Store::new(&f.state).claim(DATE).unwrap(); // evidence never acquires or writes a lock.
    std::fs::write(f.root.join("worklog-proof-mode"), "positive").unwrap();
    let (status, http) = f.http("POST", "/reconcile/preview", request.clone()).await;
    assert!(status.contains("200"), "{status} {http}");
    assert_eq!(http["outcome"], "positive");
    assert_eq!(http["receipt_id"], "42");
    assert_eq!(http["diagnosis"], "exact_positive_observation");
    assert_eq!(
        http["review_plan"],
        json!({
            "action":"record_positive_observation_only","unchanged_status":"uncertain",
            "native_confirmation_required":true,"local_write_available":false,
            "remote_write_available":false,"day_unlock_available":false
        })
    );
    assert_eq!(http["apply_available"], false);
    assert_eq!(http["retry_allowed"], false);
    assert_eq!(http["full_day_blocked"], true);
    assert_eq!(http["status"], "uncertain");
    assert!(!http.to_string().contains("SECRET"));
    assert!(http.get("context").is_none());
    let cli = f.cli(&[
        "reconcile-preview",
        "--issue",
        "DEMO-1",
        "--revision",
        revision,
        "--jira-id",
        "42",
    ]);
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    assert_eq!(serde_json::from_slice::<Value>(&cli.stdout).unwrap(), http);
    let listing = f.rpc("tools/list", json!({}));
    let tools = listing["tools"].as_array().unwrap();
    let tool = tools
        .iter()
        .find(|t| t["name"] == "ted_worklog_reconcile_preview")
        .unwrap();
    let contract: Value =
        serde_json::from_str(include_str!("../docs/contracts/worklog-recovery.json")).unwrap();
    assert_eq!(tool["name"], contract["operations"][0]["mcp"]);
    assert_eq!(
        tool["inputSchema"]["required"],
        contract["operations"][0]["mcp_required"]
    );
    assert_eq!(
        tool["annotations"],
        json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true})
    );
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    assert!(!tools.iter().any(|t| {
        t["name"]
            .as_str()
            .unwrap_or_default()
            .starts_with("ted_worklog_")
            && t["name"].as_str().unwrap_or_default().ends_with("apply")
    }));
    let result = mcp(request.clone());
    assert_ne!(result["isError"], true);
    assert_eq!(
        serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap(),
        http
    );

    let tempo = json!({"date":DATE,"issue":"DEMO-2","revision":revision});
    let (status, value) = f.http("POST", "/reconcile/preview", tempo.clone()).await;
    assert!(status.contains("200"), "{status} {value}");
    assert_eq!(value["outcome"], "positive");
    assert_eq!(value["backend"], "tempo");
    assert_eq!(value["receipt_id"], "42");
    assert_eq!(value["review_plan"], http["review_plan"]);

    // A real locally saved *preflight-blocked* receipt can have positive
    // evidence, but never receives the uncertain-attempt review proposal.
    let mut blocked = raw.clone();
    blocked["entries"][1]["status"] = json!("blocked");
    blocked["entries"][1]["receipt"]["outcome"] = json!("blocked");
    blocked["entries"][1]["receipt"]["blocked_reason"] = json!("ambiguous_search");
    let blocked_bytes = serde_json::to_vec_pretty(&blocked).unwrap();
    std::fs::write(&path, &blocked_bytes).unwrap();
    let (_, inventory) = f.http("GET", "/inventory", Value::Null).await;
    let blocked_request = json!({"date":DATE,"issue":"DEMO-2","revision":inventory["revision"]});
    let (status, blocked_view) = f.http("POST", "/reconcile/preview", blocked_request).await;
    assert!(status.contains("200"), "{status} {blocked_view}");
    assert_eq!(blocked_view["outcome"], "positive");
    assert_eq!(
        blocked_view["diagnosis"],
        "exact_positive_preflight_blocked"
    );
    assert_eq!(blocked_view["review_plan"], Value::Null);
    assert_eq!(blocked_view["full_day_blocked"], true);
    assert_eq!(blocked_view["retry_allowed"], false);
    assert_eq!(std::fs::read(&path).unwrap(), blocked_bytes);
    std::fs::write(&path, &before).unwrap();
    for mode in [
        "wrong-id",
        "wrong-token",
        "wrong-identity",
        "old-version",
        "duplicate-proof",
        "duplicate-identity",
        "oversized",
        "exit-secret",
        "unknown",
    ] {
        std::fs::write(f.root.join("worklog-proof-mode"), mode).unwrap();
        let (status, view) = f.http("POST", "/reconcile/preview", request.clone()).await;
        assert!(status.contains("200"), "{mode}: {status} {view}");
        assert_eq!(view["outcome"], "unknown", "{mode}");
        assert_eq!(view["receipt_id"], Value::Null);
        let expected_diagnosis = match mode {
            "wrong-id" | "wrong-token" | "wrong-identity" | "old-version" => {
                "proof_binding_mismatch"
            }
            "unknown" => "remote_facts_unverified",
            _ => "proof_unavailable",
        };
        assert_eq!(view["diagnosis"], expected_diagnosis, "{mode}");
        assert_eq!(view["review_plan"], Value::Null);
        assert_eq!(view["retry_allowed"], false);
        assert!(!view.to_string().contains("SECRET"));
    }
    let count = || {
        std::fs::read_to_string(f.root.join("worklog-proof-reads"))
            .unwrap()
            .lines()
            .count()
    };
    let n = count();
    for invalid in [
        json!({"date":DATE,"issue":"DEMO-1","revision":"0".repeat(64),"jira_id":"42"}),
        json!({"date":DATE,"issue":"DEMO-1","revision":revision}),
        json!({"date":DATE,"issue":"DEMO-2","revision":revision,"jira_id":"42"}),
        json!({"date":DATE,"issue":"DEMO-1","revision":revision,"jira_id":"00042"}),
        json!({"date":DATE,"issue":"DEMO-1","revision":revision,"jira_id":"42","confirmed":true}),
        json!({"date":DATE,"issue":"DEMO-1","revision":revision,"jira_id":"42","payload":{"comment":"SECRET"}}),
        json!([DATE, "DEMO-1", revision, "42"]),
    ] {
        assert!(
            !f.http("POST", "/reconcile/preview", invalid.clone())
                .await
                .0
                .contains("200")
        );
        assert_eq!(mcp(invalid)["isError"], true);
    }
    assert_eq!(count(), n);
    assert!(
        !f.http("POST", "/reconcile/apply", request.clone())
            .await
            .0
            .contains("200")
    );
    assert_eq!(f.attempts(), 0);
    assert_eq!(std::fs::read(&path).unwrap(), before);

    // The local revision must still be current at the end of the query.
    std::fs::write(f.root.join("worklog-proof-mode"), "positive").unwrap();
    std::fs::write(f.root.join("worklog-proof-delay"), "yes").unwrap();
    let (http, ()) = tokio::join!(f.http("POST", "/reconcile/preview", request), async {
        for _ in 0..100 {
            if count() > n {
                raw["warnings"] = json!(["changed while remote observation was in flight"]);
                std::fs::write(&path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("proof did not start")
    });
    assert!(!http.0.contains("200"), "{http:?}");
    assert_eq!(f.attempts(), 0);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        serde_json::to_vec_pretty(&raw).unwrap()
    );
    drop(_claim);
    f.close().await;
}
