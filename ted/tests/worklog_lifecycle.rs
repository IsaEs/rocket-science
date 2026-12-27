//! Actual daemon/CLI on the same local state dir; no company endpoints.
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::{Command, Output},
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
            .args(args)
            .args(["--date", DATE]);
        cmd
    }
    fn cli(&self, args: &[&str]) -> Output {
        self.cli_command(args).output().unwrap()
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
