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
    // TEST ONLY: in the same process as the synthetic HTTP daemon, mint via
    // the exact prepare binding used by the real native dialog. No tool/API
    // can obtain this proof; actual native MessageBox needs Windows validation.
    async fn mint_for(&self, action: &str, body: &Value) -> anyhow::Result<String> {
        let cfg = TedConfig::parse(&std::fs::read_to_string(&self.config)?)?;
        let bridge = ted::radar_bridge::RadarBridge::new(&cfg.radar, &self.root);
        let mut args = body.clone();
        args.as_object_mut().unwrap().remove("confirmed");
        args.as_object_mut().unwrap().remove("proof");
        let mut preview_args = args.clone();
        preview_args.as_object_mut().unwrap().remove("expected");
        let path = format!("/{action}/preview");
        let (_, view) = self.http("POST", &path, preview_args).await;
        let reviewed = view["review_digest"].as_str();
        args["action"] = json!(action);
        let epoch = ted::approval_proof::epoch();
        let request = serde_json::from_value(args)?;
        assert!(
            ted::worklog::worklog_approval_prepare(
                &bridge,
                &cfg.worklog,
                &Store::new(&self.state),
                DATE,
                &request,
                Some("wrong-screen-review")
            )
            .await
            .is_err()
        );

        let (binding, review) = ted::worklog::worklog_approval_prepare(
            &bridge,
            &cfg.worklog,
            &Store::new(&self.state),
            DATE,
            &request,
            reviewed,
        )
        .await?;
        assert!(review.contains("Jira/Tempo'ya yazılmaz"));
        ted::approval_proof::mint_in_epoch(binding, epoch)
    }
    // Direct Rust calls exercise the same day-claim and redeem core, for
    // races that cannot be forced at a deterministic HTTP boundary.
    async fn core_recovery(&self, body: Value) -> anyhow::Result<Value> {
        let cfg = TedConfig::parse(&std::fs::read_to_string(&self.config)?)?;
        let bridge = ted::radar_bridge::RadarBridge::new(&cfg.radar, &self.root);
        Ok(serde_json::to_value(
            ted::worklog::recovery_apply(
                &bridge,
                &Store::new(&self.state),
                DATE,
                &serde_json::from_value(body)?,
            )
            .await?,
        )?)
    }
    async fn core_correction(&self, body: Value) -> anyhow::Result<Value> {
        let cfg = TedConfig::parse(&std::fs::read_to_string(&self.config)?)?;
        let bridge = ted::radar_bridge::RadarBridge::new(&cfg.radar, &self.root);
        Ok(serde_json::to_value(
            ted::worklog::correction_apply(
                &bridge,
                &cfg.worklog,
                &Store::new(&self.state),
                DATE,
                &serde_json::from_value(body)?,
            )
            .await?,
        )?)
    }
    async fn http(&self, method: &str, suffix: &str, body: Value) -> (String, Value) {
        self.http_date(method, DATE, suffix, body).await
    }
    async fn http_date(
        &self,
        method: &str,
        date: &str,
        suffix: &str,
        body: Value,
    ) -> (String, Value) {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", self.port))
            .await
            .unwrap();
        let b = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let req = format!(
            "{method} /api/worklog/{date}{suffix} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nX-Ted-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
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
    fn mcp(&self, name: &str, args: Value) -> Result<Value, String> {
        use std::io::Write;
        let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
            .args(["mcp", "--config"])
            .arg(&self.config)
            .arg("--cwd")
            .arg(&self.root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{}",json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        let body = result["result"]["content"][0]["text"].as_str().unwrap();
        if result["result"]["isError"] == true {
            Err(body.into())
        } else {
            Ok(serde_json::from_str(body).unwrap())
        }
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_positive_cli_http_mcp_and_no_replay() {
    for backend in ["jira", "tempo"] {
        let f = Fixture::new(backend).await;
        let (_, preview) = f.http("GET", "/preview", Value::Null).await;
        std::fs::write(f.root.join("worklog-lost-reply"), "").unwrap();
        let (_, draft) = f
            .http(
                "POST",
                "/send",
                json!({"expected":preview["expected"],"confirmed":true}),
            )
            .await;
        assert_eq!(draft["entries"][0]["status"], "uncertain");
        let old_receipt = draft["entries"][0]["receipt"].clone();
        assert_eq!(f.attempts(), 1);
        // Legacy Radar stderr may have contained arbitrary credentials.
        // The new preview must not copy this text to IPC or any tool.
        let diagnostic = "fixture secret Authorization: Bearer never-display-this";
        let legacy_outcome = "fixture outcome password=never-display-outcome";
        let legacy_blocked = "fixture blocker Authorization: Bearer never-display-blocker";
        let path = f.state.join("worklog").join(format!("{DATE}.json"));
        let mut with_diagnostic: Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        with_diagnostic["entries"][0]["error"] = json!(diagnostic);
        with_diagnostic["entries"][0]["receipt"]["outcome"] = json!(legacy_outcome);
        with_diagnostic["entries"][0]["receipt"]["blocked_reason"] = json!(legacy_blocked);
        std::fs::write(&path, serde_json::to_vec(&with_diagnostic).unwrap()).unwrap();

        std::fs::remove_file(f.root.join("worklog-lost-reply")).unwrap();
        let (_, inv) = f.http("GET", "/inventory", Value::Null).await;
        assert_eq!(inv["full_day_blocked"], true);
        assert_eq!(inv["entries"][0]["receipt_outcome"], "unknown_legacy");
        assert_eq!(inv["entries"][0]["blocked_reason"], "unknown_legacy");
        for secret in [diagnostic, legacy_outcome, legacy_blocked] {
            assert!(!inv.to_string().contains(secret));
        }
        let cli = f.cli(&["inventory"]);
        assert!(
            cli.status.success(),
            "{}",
            String::from_utf8_lossy(&cli.stderr)
        );
        assert_eq!(serde_json::from_slice::<Value>(&cli.stdout).unwrap(), inv);
        assert_eq!(
            f.mcp("ted_worklog_inventory", json!({"date":DATE}))
                .unwrap(),
            inv
        );
        assert!(inv["entries"][0].get("comment").is_none());
        let mut req = json!({"issue":"DEMO-1"});
        let mut cli_args = vec!["reconcile-preview", "--issue", "DEMO-1"];
        if backend == "jira" {
            assert!(
                !f.cli(&["reconcile-preview", "--issue", "DEMO-1"])
                    .status
                    .success()
            );
            req["jira_id"] = json!("42");
            cli_args.extend(["--jira-id", "42"]);
        }
        let (_, unknown) = f.http("POST", "/reconcile/preview", req.clone()).await;
        assert_eq!(unknown["outcome"], "unknown");
        assert!(unknown["expected"].is_null());
        assert!(!f.cli(&["preview"]).status.success());
        std::fs::write(f.root.join("worklog-proof-mode"), "positive").unwrap();
        let (_, exact) = f.http("POST", "/reconcile/preview", req.clone()).await;
        assert_eq!(exact["receipt_id"], "42");
        assert_eq!(exact["outcome"], "positive");
        assert_eq!(exact["apply_available"], true);
        assert!(exact["review"].as_str().unwrap().contains("fixture"));
        for secret in [diagnostic, legacy_outcome, legacy_blocked] {
            assert!(!exact.to_string().contains(secret));
        }
        assert!(exact["review"].as_str().unwrap().contains("unknown_legacy"));
        assert!(
            exact["review"]
                .as_str()
                .unwrap()
                .contains("hassas metin gösterilmez")
        );
        assert_ne!(exact["expected"], preview["expected"]);
        for mode in ["oversized", "duplicate-proof", "duplicate-identity"] {
            std::fs::write(f.root.join("worklog-proof-mode"), mode).unwrap();
            let (_, rejected) = f.http("POST", "/reconcile/preview", req.clone()).await;
            assert_eq!(rejected["outcome"], "unknown", "{mode}: {rejected}");
            assert!(rejected["expected"].is_null());
        }
        std::fs::write(f.root.join("worklog-proof-mode"), "positive").unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&f.cli(&cli_args).stdout).unwrap(),
            exact
        );
        let mut mcp_req = req.clone();
        mcp_req["date"] = json!(DATE);
        assert_eq!(
            f.mcp("ted_worklog_reconcile_preview", mcp_req.clone())
                .unwrap(),
            exact
        );
        req["expected"] = exact["expected"].clone();
        req["confirmed"] = json!(false);
        assert!(
            !f.http("POST", "/reconcile/apply", req.clone())
                .await
                .0
                .contains("200")
        );
        req["confirmed"] = json!(true);
        let mut approved = req.clone();
        approved["proof"] = json!(f.mint_for("reconcile", &req).await.unwrap());
        // Proof must be re-read at apply; a changed identity or absent ID
        // does not leak old preview approval into a local state update.
        std::fs::write(f.root.join("worklog-actor"), "other").unwrap();
        assert!(f.core_recovery(approved.clone()).await.is_err());
        assert!(
            !f.http("POST", "/reconcile/apply", req.clone())
                .await
                .0
                .contains("200")
        );
        std::fs::remove_file(f.root.join("worklog-actor")).unwrap();
        std::fs::write(f.root.join("worklog-proof-mode"), "unknown").unwrap();
        assert!(f.core_recovery(approved.clone()).await.is_err());
        assert!(
            !f.http("POST", "/reconcile/apply", req.clone())
                .await
                .0
                .contains("200")
        );
        std::fs::write(f.root.join("worklog-proof-mode"), "wrong-token").unwrap();
        assert!(f.core_recovery(approved.clone()).await.is_err());
        assert!(
            !f.http("POST", "/reconcile/apply", req.clone())
                .await
                .0
                .contains("200")
        );
        std::fs::write(f.root.join("worklog-proof-mode"), "positive").unwrap();
        assert_eq!(f.attempts(), 1);
        let (_, still) = f.http("GET", "/inventory", Value::Null).await;
        assert_eq!(still, inv);
        // MCP and CLI apply cannot use a mismatched/stale approval.
        let mut incorrect = req.clone();
        incorrect["date"] = json!(DATE);
        incorrect["expected"] = json!("0".repeat(64));
        assert!(f.mcp("ted_worklog_reconcile_apply", incorrect).is_err());
        let mut args = vec![
            "reconcile-apply",
            "--issue",
            "DEMO-1",
            "--expected",
            req["expected"].as_str().unwrap(),
        ];
        if backend == "jira" {
            args.extend(["--jira-id", "42"]);
        }
        assert!(!f.cli(&args).status.success());
        args.push("--yes");
        /* external apply is denied, even if copied from exact preview */
        assert!(!f.cli(&args).status.success());
        let mut actual = req.clone();
        actual["date"] = json!(DATE);
        assert!(f.mcp("ted_worklog_reconcile_apply", actual).is_err());
        assert!(
            f.http("POST", "/reconcile/apply", req.clone())
                .await
                .0
                .contains("403")
        );
        assert_eq!(f.http("GET", "/inventory", Value::Null).await.1, inv);
        let mut stale = approved.clone();
        stale["expected"] = json!("0".repeat(64));
        assert!(f.core_recovery(stale).await.is_err());
        std::fs::write(f.root.join("worklog-proof-mode"), "wrong-id").unwrap();
        assert!(f.core_recovery(approved.clone()).await.is_err());
        std::fs::write(f.root.join("worklog-proof-mode"), "positive").unwrap();
        let mut forged = req.clone();
        forged["proof"] = json!("0".repeat(32));
        assert!(
            !f.http("POST", "/reconcile/apply", forged)
                .await
                .0
                .contains("200")
        );
        let mut wrong = req.clone();
        wrong["proof"] = json!(
            ted::approval_proof::mint(ted::approval_proof::binding(
                "analysis.approve",
                &["fixture"]
            ))
            .unwrap()
        );
        assert!(
            !f.http("POST", "/reconcile/apply", wrong)
                .await
                .0
                .contains("200")
        );
        let mut mcp_proof = approved.clone();
        mcp_proof["date"] = json!(DATE);
        assert!(f.mcp("ted_worklog_reconcile_apply", mcp_proof).is_err());
        let path = f.state.join("worklog").join(format!("{DATE}.json"));
        let original = std::fs::read(&path).unwrap();
        let mut changed_receipt: Value = serde_json::from_slice(&original).unwrap();
        changed_receipt["entries"][0]["receipt"]["outcome"] = json!("unknown");
        std::fs::write(&path, serde_json::to_vec(&changed_receipt).unwrap()).unwrap();
        let (_, fresh_receipt) = f
            .http(
                "POST",
                "/reconcile/preview",
                mcp_req
                    .as_object()
                    .map(|m| {
                        let mut m = m.clone();
                        m.remove("date");
                        Value::Object(m)
                    })
                    .unwrap(),
            )
            .await;
        assert_ne!(fresh_receipt["expected"], req["expected"]);
        let mut wrong_receipt = approved.clone();
        wrong_receipt["expected"] = fresh_receipt["expected"].clone();
        assert!(
            !f.http("POST", "/reconcile/apply", wrong_receipt)
                .await
                .0
                .contains("200")
        );
        std::fs::write(&path, original).unwrap();
        approved["proof"] = json!(f.mint_for("reconcile", &req).await.unwrap());
        let (status, reconciled) = f.http("POST", "/reconcile/apply", approved.clone()).await;
        assert!(status.contains("200"), "{status} {reconciled}");
        assert!(
            !f.http("POST", "/reconcile/apply", approved.clone())
                .await
                .0
                .contains("200")
        );

        let (_, final_inv) = f.http("GET", "/inventory", Value::Null).await;
        assert_eq!(reconciled, final_inv);
        assert_eq!(reconciled["entries"][0]["status"], "sent");
        assert_eq!(reconciled["entries"][0]["receipt_id"], "42");
        assert_eq!(reconciled["entries"][0]["reconciled"], true);
        assert_eq!(reconciled["full_day_blocked"], false);
        let (_, final_draft) = f.http("GET", "", Value::Null).await;
        let receipt = &final_draft["entries"][0]["receipt"];
        assert_eq!(receipt["payload"], old_receipt["payload"]);
        assert_eq!(receipt["token"], old_receipt["token"]);
        assert_eq!(receipt["reconciled_from"]["prior_outcome"], legacy_outcome);
        assert_eq!(
            receipt["reconciled_from"]["prior_blocked_reason"],
            legacy_blocked
        );
        assert_eq!(receipt["reconciled_from"]["prior_error"], diagnostic);
        assert_eq!(
            receipt["reconciled_from"]["draft_revision"],
            inv["revision"]
        );
        assert_eq!(final_draft["auto_send_attempted"], true);
        assert_eq!(final_draft["auto_rate_retries"], 1);
        assert_eq!(f.attempts(), 1);
        assert!(!f.cli(&args).status.success());
        assert_eq!(f.attempts(), 1);
        f.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn correction_only_verified_no_dispatch_preserves_history_and_requires_new_send_preview() {
    for backend in ["jira", "tempo"] {
        let f = Fixture::new(backend).await;
        let (_, original_preview) = f.http("GET", "/preview", Value::Null).await;
        // The first remote operation is confirmed. The second is definitely
        // not dispatched. Correction must preserve the first receipt/timeline.
        std::fs::write(f.root.join("worklog-no-dispatch"), "DEMO-2").unwrap();
        let (_, draft) = f
            .http(
                "POST",
                "/send",
                json!({"expected":original_preview["expected"],"confirmed":true}),
            )
            .await;
        assert_eq!(draft["entries"][0]["status"], "sent");
        assert_eq!(draft["entries"][1]["status"], "failed");
        assert_eq!(draft["entries"][1]["receipt"]["outcome"], "not_dispatched");
        assert_eq!(f.attempts(), 1);
        let first_receipt = draft["entries"][0]["receipt"].clone();
        let failed_receipt = draft["entries"][1]["receipt"].clone();
        assert!(
            !f.cli(&[
                "correct-preview",
                "--issue",
                "DEMO-1",
                "--minutes",
                "45",
                "--comment",
                "changed"
            ])
            .status
            .success()
        );
        let req = json!({"issue":"DEMO-2","minutes":45,"comment":"changed"});
        let (_, view) = f.http("POST", "/correct/preview", req.clone()).await;
        assert_eq!(view["replacement"]["minutes"], 45);
        assert_eq!(view["previous"]["minutes"], 60);
        let cmd = f.cli(&[
            "correct-preview",
            "--issue",
            "DEMO-2",
            "--minutes",
            "45",
            "--comment",
            "changed",
        ]);
        assert!(
            cmd.status.success(),
            "{}",
            String::from_utf8_lossy(&cmd.stderr)
        );
        assert_eq!(serde_json::from_slice::<Value>(&cmd.stdout).unwrap(), view);
        let mut mcp = req.clone();
        mcp["date"] = json!(DATE);
        assert_eq!(
            f.mcp("ted_worklog_correct_preview", mcp.clone()).unwrap(),
            view
        );
        let (_, large) = f
            .http(
                "POST",
                "/correct/preview",
                json!({"issue":"DEMO-2","minutes":45,"comment":"x".repeat(4000)}),
            )
            .await;
        assert_eq!(large["apply_available"], false);
        assert!(large.get("review").is_none());
        let mut large_request = json!({"issue":"DEMO-2","minutes":45,"comment":"x".repeat(4000)});
        large_request["expected"] = large["expected"].clone();
        assert!(f.mint_for("correct", &large_request).await.is_err());
        let mut apply = req.clone();
        apply["expected"] = view["expected"].clone();
        apply["confirmed"] = json!(false);
        assert!(
            !f.http("POST", "/correct/apply", apply.clone())
                .await
                .0
                .contains("200")
        );
        apply["confirmed"] = json!(true);
        let mut approved = apply.clone();
        approved["proof"] = json!(f.mint_for("correct", &apply).await.unwrap());
        let mut bad = mcp.clone();
        bad["expected"] = json!("0".repeat(64));
        bad["confirmed"] = json!(true);
        assert!(f.mcp("ted_worklog_correct_apply", bad).is_err());
        std::fs::write(f.root.join("worklog-actor"), "other").unwrap();
        assert!(
            !f.http("POST", "/correct/apply", approved.clone())
                .await
                .0
                .contains("200")
        );
        std::fs::remove_file(f.root.join("worklog-actor")).unwrap();
        assert_eq!(f.attempts(), 1);
        let mut exact_mcp = apply.clone();
        exact_mcp["date"] = json!(DATE);
        assert!(f.mcp("ted_worklog_correct_apply", exact_mcp).is_err());
        assert!(
            f.http("POST", "/correct/apply", apply.clone())
                .await
                .0
                .contains("403")
        );
        assert!(
            !f.cli(&[
                "correct-apply",
                "--issue",
                "DEMO-2",
                "--minutes",
                "45",
                "--comment",
                "changed",
                "--expected",
                view["expected"].as_str().unwrap(),
                "--yes"
            ])
            .status
            .success()
        );
        assert_eq!(f.http("GET", "", Value::Null).await.1, draft);
        assert_eq!(view["apply_available"], true);
        assert!(view["review"].as_str().unwrap().contains("changed"));
        let mut changed = approved.clone();
        changed["comment"] = json!("different");
        assert!(f.core_correction(changed).await.is_err());
        let mut wrong_domain = approved.clone();
        wrong_domain["expected"] = original_preview["expected"].clone();
        assert!(f.core_correction(wrong_domain).await.is_err());
        let mut forged = apply.clone();
        forged["proof"] = json!("0".repeat(32));
        assert!(
            !f.http("POST", "/correct/apply", forged)
                .await
                .0
                .contains("200")
        );
        let mut wrong = apply.clone();
        wrong["proof"] = json!(
            ted::approval_proof::mint(ted::approval_proof::binding(
                "worklog.reconcile.local",
                &["fixture"]
            ))
            .unwrap()
        );
        assert!(
            !f.http("POST", "/correct/apply", wrong)
                .await
                .0
                .contains("200")
        );
        let mut mcp_proof = approved.clone();
        mcp_proof["date"] = json!(DATE);
        assert!(f.mcp("ted_worklog_correct_apply", mcp_proof).is_err());
        let (_, changed_view) = f
            .http(
                "POST",
                "/correct/preview",
                json!({"issue":"DEMO-2","minutes":46,"comment":"changed"}),
            )
            .await;
        let mut wrong_effect = approved.clone();
        wrong_effect["minutes"] = json!(46);
        wrong_effect["expected"] = changed_view["expected"].clone();
        assert!(
            !f.http("POST", "/correct/apply", wrong_effect)
                .await
                .0
                .contains("200")
        );
        approved["proof"] = json!(f.mint_for("correct", &apply).await.unwrap());
        let (status, final_view) = f.http("POST", "/correct/apply", approved.clone()).await;
        assert!(status.contains("200"), "{status} {final_view}");
        assert!(
            !f.http("POST", "/correct/apply", approved)
                .await
                .0
                .contains("200")
        );

        assert_eq!(final_view["correction_count"], 1);
        let (_, after) = f.http("GET", "", Value::Null).await;
        assert_eq!(after["entries"][0]["receipt"], first_receipt);
        assert_eq!(after["entries"][1]["status"], "draft");
        assert!(after["entries"][1]["receipt"].is_null());
        assert_eq!(after["corrections"][0]["receipt_before"], failed_receipt);
        assert_eq!(after["corrections"][0]["new_payload"]["minutes"], 45);
        assert_eq!(after["corrections"][0]["new_payload"]["comment"], "changed");
        assert_eq!(after["auto_send_attempted"], true);
        assert_eq!(after["auto_rate_retries"], 1);
        assert!(!f.cli(&["prepare", "--force"]).status.success());
        assert!(
            !f.cli(&[
                "send",
                "--expected",
                original_preview["expected"].as_str().unwrap(),
                "--yes"
            ])
            .status
            .success()
        );
        assert_eq!(f.attempts(), 1);
        // A newly confirmed exact send preview may send only the draft, not
        // the previously confirmed row. Correction itself sent nothing.
        std::fs::remove_file(f.root.join("worklog-no-dispatch")).unwrap();
        let (_, next) = f.http("GET", "/preview", Value::Null).await;
        assert_eq!(next["entries"].as_array().unwrap().len(), 1);
        assert_eq!(next["entries"][0]["issue"], "DEMO-2");
        assert_eq!(next["entries"][0]["minutes"], 45);
        let (_, sent) = f
            .http(
                "POST",
                "/send",
                json!({"expected":next["expected"],"confirmed":true}),
            )
            .await;
        assert_eq!(f.attempts(), 2);
        assert_eq!(sent["entries"][0]["receipt"], first_receipt);
        assert_eq!(sent["entries"][1]["status"], "sent");
        assert_eq!(sent["corrections"][0]["receipt_before"], failed_receipt);
        // A corrupt retained digest is not silently accepted as a valid history.
        let path = f.state.join("worklog").join(format!("{DATE}.json"));
        let raw = std::fs::read(&path).unwrap();
        let mut corrupt: Value = serde_json::from_slice(&raw).unwrap();
        corrupt["corrections"][0]["confirmation"] = json!("0".repeat(64));
        std::fs::write(&path, serde_json::to_vec(&corrupt).unwrap()).unwrap();
        assert!(Store::new(&f.state).load(DATE).is_err());
        std::fs::write(path, raw).unwrap();
        f.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_apply_claim_conflict_and_stale_revision_no_mutation() {
    let f = Fixture::new("jira").await;
    let (_, preview) = f.http("GET", "/preview", Value::Null).await;
    std::fs::write(f.root.join("worklog-lost-reply"), "").unwrap();
    let (_, draft) = f
        .http(
            "POST",
            "/send",
            json!({"expected":preview["expected"],"confirmed":true}),
        )
        .await;
    assert_eq!(draft["entries"][0]["status"], "uncertain");
    std::fs::remove_file(f.root.join("worklog-lost-reply")).unwrap();
    std::fs::write(f.root.join("worklog-proof-mode"), "positive").unwrap();
    let (_, exact) = f
        .http(
            "POST",
            "/reconcile/preview",
            json!({"issue":"DEMO-1","jira_id":"42"}),
        )
        .await;
    let mut stale =
        json!({"issue":"DEMO-1","jira_id":"42","confirmed":true,"expected":exact["expected"]});
    stale["proof"] = json!(f.mint_for("reconcile", &stale).await.unwrap());
    // Any newly saved draft revision invalidates the prior confirmation.
    let (status,_)=f.http("PUT","",json!({"revision":draft["revision"],"entries":[{"key":"DEMO-1","minutes":60,"comment":"first"},{"key":"DEMO-2","minutes":60,"comment":"changed"}]})).await;
    assert!(status.contains("200"));
    assert!(
        !f.http("POST", "/reconcile/apply", stale.clone())
            .await
            .0
            .contains("200")
    );
    let (_, fresh) = f
        .http(
            "POST",
            "/reconcile/preview",
            json!({"issue":"DEMO-1","jira_id":"42"}),
        )
        .await;
    let expected = fresh["expected"].as_str().unwrap();
    let count = || {
        std::fs::read_to_string(f.root.join("worklog-proof-reads"))
            .unwrap()
            .lines()
            .count()
    };
    let mut req = json!({"issue":"DEMO-1","jira_id":"42","confirmed":true,"expected":expected});
    req["proof"] = json!(f.mint_for("reconcile", &req).await.unwrap());
    assert!(f.core_recovery(stale).await.is_err());
    let baseline = count();
    std::fs::write(f.root.join("worklog-proof-delay"), "").unwrap();
    let first = f.core_recovery(req.clone());
    let second = async {
        for _ in 0..100 {
            if count() > baseline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(count() > baseline);
        assert!(f.core_recovery(req.clone()).await.is_err());
    };
    let (result, ()) = tokio::join!(first, second);
    assert!(result.is_ok());
    assert_eq!(f.attempts(), 1);
    let (_, view) = f.http("GET", "/inventory", Value::Null).await;
    assert_eq!(view["entries"][0]["status"], "sent");
    assert_eq!(view["entries"][1]["status"], "draft");
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_rejects_malformed_date_before_state_access_or_remote_evidence() {
    let f = Fixture::new("jira").await;
    let store = Store::new(&f.state);
    let before = f.http("GET", "/inventory", Value::Null).await.1;
    for date in [
        "2026-02-30",
        "2026-2-03",
        "2026-13-01",
        "..%2Fother",
        "%2e%2e%2fother",
        "2026-12-15%2F..",
    ] {
        assert!(store.load(date).is_err());
        assert!(store.claim(date).is_err());
        assert!(
            !f.http_date("GET", date, "/inventory", Value::Null)
                .await
                .0
                .contains("200")
        );
        assert!(
            !f.http_date(
                "POST",
                date,
                "/reconcile/preview",
                json!({"issue":"DEMO-1","jira_id":"42"})
            )
            .await
            .0
            .contains("200")
        );
        assert!(
            !f.http_date(
                "POST",
                date,
                "/reconcile/apply",
                json!({"issue":"DEMO-1","jira_id":"42","expected":"0".repeat(64),"confirmed":true})
            )
            .await
            .0
            .contains("200")
        );
        assert!(
            !f.http_date(
                "POST",
                date,
                "/correct/preview",
                json!({"issue":"DEMO-1","minutes":45,"comment":"test"})
            )
            .await
            .0
            .contains("200")
        );
        assert!(!f.http_date("POST", date, "/correct/apply", json!({"issue":"DEMO-1","minutes":45,"comment":"test","expected":"0".repeat(64),"confirmed":true})).await.0.contains("200"));
        assert!(
            f.mcp("ted_worklog_inventory", json!({"date":date}))
                .is_err()
        );
        assert!(
            f.mcp(
                "ted_worklog_reconcile_preview",
                json!({"date":date,"issue":"DEMO-1","jira_id":"42"})
            )
            .is_err()
        );
        assert!(
            f.mcp(
                "ted_worklog_correct_preview",
                json!({"date":date,"issue":"DEMO-1","minutes":45,"comment":"test"})
            )
            .is_err()
        );
    }
    assert!(!f.root.join("worklog-proof-reads").exists());
    assert_eq!(f.http("GET", "/inventory", Value::Null).await.1, before);
    assert_eq!(f.attempts(), 0);
    f.close().await;
}
