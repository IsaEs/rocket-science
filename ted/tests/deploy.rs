use std::{path::PathBuf, process::Command, sync::OnceLock};
use ted::{
    config::RadarConfig,
    deploy::{self, Build, DeployConfig, DeployEnvironment, Event, Phase},
    radar_bridge::RadarBridge,
};
use tempfile::TempDir;

fn fake_radar() -> PathBuf {
    static BINARY: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            let binary = dir
                .path()
                .join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
            let status = Command::new("rustc")
                .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
                .arg(&binary)
                .status()
                .unwrap();
            assert!(status.success());
            (dir, binary)
        })
        .1
        .clone()
}

/// `deploy::trigger` with a claim on a state directory of its own.
async fn trigger(
    bridge: &RadarBridge<'_>,
    cfg: &DeployConfig,
    state: &mut deploy::State,
    index: usize,
    auto: bool,
    now: i64,
) -> anyhow::Result<String> {
    let dir = tempfile::tempdir().unwrap();
    let claim = deploy::Store::new(dir.path()).claim().await.unwrap();
    deploy::trigger(bridge, cfg, &claim, state, index, auto, now).await
}

fn deploy_config() -> DeployConfig {
    let mut fields = serde_json::Map::new();
    fields.insert(
        "customfield_9".into(),
        serde_json::json!({"value": "app-dev"}),
    );
    DeployConfig {
        enabled: true,
        settle_seconds: 60,
        repos: vec!["DEMO/payments".into()],
        version_field: "customfield_1".into(),
        build_status_field: "customfield_2".into(),
        environments: vec![DeployEnvironment {
            name: "dev".into(),
            label: "DEV".into(),
            jql: "type = Deployment".into(),
            auto: true,
            transition_fields: fields,
            jenkins_target: String::new(),
        }],
        ..DeployConfig::default()
    }
}

#[tokio::test]
async fn new_push_is_deployed_once_and_confirmed_from_jira() {
    let cwd = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| std::fs::write(cwd.path().join(name), text).unwrap();
    let radar = RadarConfig {
        executable: fake_radar(),
        timeout_seconds: 5,
        max_output_bytes: 64 * 1024,
        no_daemon: true,
    };
    let bridge = RadarBridge::new(&radar, cwd.path());
    let cfg = deploy_config();
    cfg.validate().unwrap();

    // Deployed commit equals the branch head.
    let (state, _) = deploy::refresh(&bridge, &cfg, &deploy::State::default(), 1000).await;
    let item = &state.items[0];
    assert_eq!(item.service, "Payments");
    assert_eq!(item.branch.as_deref(), Some("epic/DEMO-5_dev"));
    assert_eq!(item.phase, Phase::UpToDate, "{item:?}");
    assert!(!item.auto_deploy_due(5000, cfg.settle_seconds));

    // A push: pending, but only due after it settled.
    let head = "bbbbbbb111111111111111111111111111111111";
    assert_eq!(head.len(), 40);
    file("deploy-head", head);
    let (mut state, _) = deploy::refresh(&bridge, &cfg, &state, 2000).await;
    let item = &state.items[0];
    assert_eq!(item.phase, Phase::Pending);
    assert_eq!(item.pending_count, 1);
    assert_eq!(item.pending[0].message, "fix payment");
    assert!(!item.auto_deploy_due(2030, cfg.settle_seconds));
    assert!(item.auto_deploy_due(2060, cfg.settle_seconds));

    // Deploy: the reset transition first, then deploy with the environment's fields.
    file("deploy-reset-needed", "");
    trigger(&bridge, &cfg, &mut state, 0, true, 2060)
        .await
        .unwrap();
    let binding = serde_json::to_value(&state.items[0].expected_commit_binding).unwrap();
    assert_eq!(binding["expected_sha"], head);
    assert_eq!(binding["accepted_at"], 2060);
    assert_eq!(binding["repo"], "DEMO/payments");
    assert_eq!(binding["branch"], "epic/DEMO-5_dev");
    let writes = std::fs::read_to_string(cwd.path().join("deploy-writes")).unwrap();
    let lines: Vec<_> = writes.lines().collect();
    assert_eq!(lines[0], "--transition-id 31 DEMO-5");
    assert_eq!(
        lines[1],
        r#"--transition-id 21 --fields={"customfield_9":{"value":"app-dev"}} DEMO-5"#
    );
    assert!(!state.items[0].auto_deploy_due(9999, 0));

    // Build running, then success with the new commit.
    file("deploy-build", "In Progress");
    let observed = deploy::read_task_status(&bridge, &cfg, &state, "dev", "DEMO-5", 2100)
        .await
        .unwrap();
    deploy::apply_task_status(&mut state, &observed);
    assert_eq!(state.items[0].phase, Phase::Deploying);
    assert_eq!(state.items[0].build, Build::Running);
    assert!(state.items[0].attempt.as_ref().unwrap().saw_running);
    assert!(state.items[0].last.is_none());
    assert!(state.items[0].expected_commit_binding.is_some());
    file("deploy-task-mode", "missing");
    let observed = deploy::read_task_status(&bridge, &cfg, &state, "dev", "DEMO-5", 2120)
        .await
        .unwrap();
    deploy::apply_task_status(&mut state, &observed);
    assert!(state.items[0].stale);
    assert!(state.items[0].expected_commit_binding.is_none());
    assert_eq!(state.items[0].checked_at, Some(2100));
    assert!(state.items[0].attempt.as_ref().unwrap().saw_running);
    assert!(state.items[0].last.is_none());
    assert!(!state.items[0].auto_deploy_due(9999, 0));
    std::fs::remove_file(cwd.path().join("deploy-task-mode")).unwrap();
    file("deploy-build", "SUCCESS");
    file("deploy-version", "app-1.1-bbbbbbb1");
    let observed = deploy::read_task_status(&bridge, &cfg, &state, "dev", "DEMO-5", 2150)
        .await
        .unwrap();
    deploy::apply_task_status(&mut state, &observed);
    assert!(
        state.items[0].attempt.is_some(),
        "scoped check must not consume success event"
    );
    assert!(state.items[0].last.is_none());
    let (state, events) = deploy::refresh(&bridge, &cfg, &state, 2200).await;
    let item = &state.items[0];
    assert_eq!(item.phase, Phase::UpToDate, "{item:?}");
    assert!(item.last.as_ref().unwrap().ok);
    assert!(
        item.expected_commit_binding.is_none(),
        "stale binding must not resurrect"
    );
    assert!(matches!(events.as_slice(), [Event::Deployed { .. }]));
    assert!(!item.auto_deploy_due(9999, 0));
    let (_, events) = deploy::refresh(&bridge, &cfg, &state, 2300).await;
    assert!(events.is_empty(), "full scheduler notified exactly once");
}

#[tokio::test]
async fn failed_deploy_is_not_retried_for_the_same_head() {
    let cwd = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| std::fs::write(cwd.path().join(name), text).unwrap();
    let radar = RadarConfig {
        executable: fake_radar(),
        timeout_seconds: 5,
        max_output_bytes: 64 * 1024,
        no_daemon: true,
    };
    let bridge = RadarBridge::new(&radar, cwd.path());
    let cfg = deploy_config();
    let (state, _) = deploy::refresh(&bridge, &cfg, &deploy::State::default(), 0).await;
    file("deploy-head", "ccccccc111111111111111111111111111111111");
    let (mut state, _) = deploy::refresh(&bridge, &cfg, &state, 100).await;
    trigger(&bridge, &cfg, &mut state, 0, true, 200)
        .await
        .unwrap();
    file("deploy-build", "FAILURE");
    let observed = deploy::read_task_status(&bridge, &cfg, &state, "dev", "DEMO-5", 250)
        .await
        .unwrap();
    deploy::apply_task_status(&mut state, &observed);
    assert!(
        state.items[0].attempt.is_some(),
        "scoped check must not consume failure event"
    );
    assert!(state.items[0].last.is_none());
    let (state, events) = deploy::refresh(&bridge, &cfg, &state, 300).await;
    assert!(matches!(events.as_slice(), [Event::Failed { .. }]));
    assert_eq!(state.items[0].phase, Phase::Failed);
    assert!(!state.items[0].auto_deploy_due(99_999, 0));
    // A fix pushed later is deployed again.
    file("deploy-head", "ddddddd111111111111111111111111111111111");
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 400).await;
    assert!(state.items[0].auto_deploy_due(400, 0));
}

#[tokio::test]
async fn jenkins_tag_resolves_real_commit_and_fails_closed() {
    let cwd = tempfile::tempdir().unwrap();
    let file = |name: &str, value: &str| std::fs::write(cwd.path().join(name), value).unwrap();
    let radar = RadarConfig {
        executable: fake_radar(),
        timeout_seconds: 5,
        max_output_bytes: 64 * 1024,
        no_daemon: true,
    };
    let bridge = RadarBridge::new(&radar, cwd.path());
    let mut cfg = deploy_config();
    cfg.commit_source = deploy::CommitSource::JenkinsTag;
    assert!(cfg.jenkins_base_url.is_empty());
    cfg.build_url_field = "customfield_3".into();
    cfg.environments[0].jenkins_target = "app-dev".into();
    cfg.validate().unwrap();

    let head = format!("bbbbbbb{}", "1".repeat(33));
    file("deploy-head", &head);
    file("deploy-version", "app-1.2-deadbee");
    file("deploy-build-url", "https://ci.example/job/deploy/123/");
    file("deploy-tag-commit", &head);
    let (mut previous, _) = deploy::refresh(&bridge, &cfg, &deploy::State::default(), 100).await;
    let item = &previous.items[0];
    assert_eq!(item.deployed.as_deref(), Some(head.as_str()), "{item:?}");
    assert_eq!(item.phase, Phase::UpToDate);
    assert_eq!(item.pending_count, 0);
    assert_eq!(
        item.deploy_tag.as_deref(),
        Some("deployto-demo-5-run1_app-dev")
    );
    assert!(
        std::fs::read_to_string(cwd.path().join("deploy-tag-read"))
            .unwrap()
            .contains("--ref refs/tags/deployto-demo-5-run1_app-dev --limit 1")
    );
    assert!(!item.auto_deploy_due(10000, 0));
    let request_count = || {
        std::fs::read_to_string(cwd.path().join("jenkins-requests"))
            .unwrap()
            .lines()
            .count()
    };
    assert_eq!(request_count(), 2);
    assert_eq!(
        std::fs::read_to_string(cwd.path().join("jenkins-endpoint-reads"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert!(
        std::fs::read_to_string(cwd.path().join("jenkins-requests"))
            .unwrap()
            .contains("--build 123 --summary")
    );
    // No API call may follow when the current Radar profile endpoint is unavailable.
    std::fs::write(cwd.path().join("jenkins-endpoint-unavailable"), "yes").unwrap();
    let (blocked, _) = deploy::refresh(&bridge, &cfg, &previous, 101).await;
    assert!(blocked.items[0].deployed.is_none());
    assert_eq!(request_count(), 2);
    assert!(!blocked.errors.is_empty());
    std::fs::remove_file(cwd.path().join("jenkins-endpoint-unavailable")).unwrap();

    // Restart/load persisted evidence: no Jenkins calls for the same build.
    let encoded = serde_json::to_string(&previous).unwrap();
    previous = serde_json::from_str(&encoded).unwrap();
    previous.items[0].last = Some(deploy::Outcome {
        at: 101,
        target: head.clone(),
        ok: false,
        auto: false,
        message: "old transition failure".into(),
        retry: false,
    });
    let (state, _) = deploy::refresh(&bridge, &cfg, &previous, 102).await;
    assert_eq!(
        state.items[0].phase,
        Phase::UpToDate,
        "verified success wins over old trigger error"
    );
    assert_eq!(request_count(), 2);

    for (index, (scenario, value)) in [
        ("deploy-target", "app-test"),
        ("deploy-repo-url", "https://git.example/scm/DEMO/other.git"),
        ("jenkins-build-result", "FAILURE"),
        ("deploy-build-url", "https://other.example/job/deploy/123/"),
        ("deploy-tag-missing", "yes"),
    ]
    .into_iter()
    .enumerate()
    {
        file(
            "deploy-build-url",
            &format!("https://ci.example/job/deploy/{}/", 200 + index),
        );
        file(scenario, value);
        let (mut result, _) = deploy::refresh(&bridge, &cfg, &state, 200).await;
        let p = &mut result.items[0];
        assert!(p.deployed.is_none(), "{scenario}: {p:?}");
        assert_eq!(p.pending_count, 0);
        assert!(p.verification_error.is_some());
        assert_eq!(p.phase, Phase::Unknown);
        assert!(!p.auto_deploy_due(10000, 0));
        assert!(
            trigger(&bridge, &cfg, &mut result, 0, true, 300)
                .await
                .is_err()
        );
        assert!(!cwd.path().join("deploy-writes").exists());
        if scenario == "deploy-build-url" {
            file(scenario, "https://ci.example/job/deploy/123/");
        } else {
            std::fs::remove_file(cwd.path().join(scenario)).unwrap();
        }
    }

    // A real earlier tag is an ancestor; only the newer commit is pending.
    let old = format!("aaaaaaa{}", "0".repeat(33));
    file("deploy-build-url", "https://ci.example/job/deploy/300/");
    file("deploy-tag-commit", &old);
    let (result, _) = deploy::refresh(&bridge, &cfg, &deploy::State::default(), 400).await;
    assert_eq!(result.items[0].phase, Phase::Pending);
    assert_eq!(result.items[0].pending_count, 1);
    assert!(result.items[0].auto_deploy_due(500, 0));
    // A tag outside the read branch history must not invent a commit count.
    file("deploy-tag-commit", &"c".repeat(40));
    file("deploy-build-url", "https://ci.example/job/deploy/301/");
    let (result, _) = deploy::refresh(&bridge, &cfg, &result, 500).await;
    assert_eq!(result.items[0].phase, Phase::Unknown);
    assert_eq!(result.items[0].pending_count, 0);
    assert!(!result.items[0].auto_deploy_due(600, 0));
}

#[tokio::test]
async fn shared_build_read_once_for_multiple_targets_and_retries_are_throttled() {
    let cwd = tempfile::tempdir().unwrap();
    let file = |name: &str, value: &str| std::fs::write(cwd.path().join(name), value).unwrap();
    let radar = RadarConfig {
        executable: fake_radar(),
        timeout_seconds: 5,
        max_output_bytes: 64 * 1024,
        no_daemon: true,
    };
    let bridge = RadarBridge::new(&radar, cwd.path());
    let mut cfg = deploy_config();
    cfg.commit_source = deploy::CommitSource::JenkinsTag;
    cfg.jenkins_base_url = "https://ci.example".into();
    cfg.build_url_field = "customfield_3".into();
    cfg.environments[0].jenkins_target = "app-dev".into();
    let mut test_env = cfg.environments[0].clone();
    test_env.name = "test".into();
    test_env.jenkins_target = "app-test".into();
    cfg.environments.push(test_env);
    file("deploy-second-target", "app-test");
    file("deploy-build-url", "https://ci.example/job/deploy/10/");
    file("jenkins-build-result", "FAILURE");
    let count = || {
        std::fs::read_to_string(cwd.path().join("jenkins-requests"))
            .unwrap()
            .lines()
            .count()
    };
    let (state, _) = deploy::refresh(&bridge, &cfg, &Default::default(), 100).await;
    assert!(state.items.iter().all(|i| i.verification_error.is_some()));
    assert_eq!(count(), 1);
    file("jenkins-build-result", "SUCCESS");
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 200).await;
    assert_eq!(count(), 1, "failed proof must not hammer Jenkins");
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 1900).await;
    assert_eq!(count(), 3);
    assert_eq!(
        state.items[0].deploy_tag.as_deref(),
        Some("deployto-demo-5-run1_app-dev")
    );
    assert_eq!(
        state.items[1].deploy_tag.as_deref(),
        Some("deployto-demo-5-run2_app-test")
    );
    assert!(state.items.iter().all(|i| i.phase == Phase::UpToDate));
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 2000).await;
    assert_eq!(count(), 3);
    file("deploy-tag-commit", &"b".repeat(40));
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 2100).await;
    assert_eq!(count(), 3);
    assert!(state.items.iter().all(|i| {
        i.verification_error
            .as_deref()
            .is_some_and(|e| e.contains("değişti"))
            && !i.auto_deploy_due(9999, 0)
    }));
    file("deploy-build-url", "https://ci.example/job/deploy/11/");
    let (_, _) = deploy::refresh(&bridge, &cfg, &state, 2200).await;
    assert_eq!(count(), 5, "new build gets a single summary and console");
}

#[tokio::test]
async fn jenkins_pretest_stage_uses_canonical_git_tag_and_cached_evidence() {
    let cwd = tempfile::tempdir().unwrap();
    let file = |name: &str, value: &str| std::fs::write(cwd.path().join(name), value).unwrap();
    let radar = RadarConfig {
        executable: fake_radar(),
        timeout_seconds: 5,
        max_output_bytes: 64 * 1024,
        no_daemon: true,
    };
    let bridge = RadarBridge::new(&radar, cwd.path());
    let mut cfg = deploy_config();
    cfg.commit_source = deploy::CommitSource::JenkinsTag;
    cfg.build_url_field = "customfield_3".into();
    cfg.environments[0].jenkins_target = "app-dev".into();
    const LOWER: &str = "deployto-demo-5-run1-pretest_app-dev";
    const UPPER: &str = "deployto-demo-5-run1-PRETEST_app-dev";
    let sha = "b".repeat(40);
    file("deploy-head", &sha);
    file("deploy-tag-commit", &sha);
    file("deploy-build-url", "https://ci.example/job/deploy/123/");
    file("deploy-tag", LOWER);
    file("deploy-tag-actual-ref", "refs/tags/unrelated");
    let (state, _) = deploy::refresh(&bridge, &cfg, &Default::default(), 100).await;
    assert!(state.items[0].deployed.is_none());
    assert_eq!(state.items[0].phase, Phase::Unknown);
    assert!(!state.items[0].auto_deploy_due(10000, 0));

    // Persist a previous failed lookup, then verify without reading Jenkins again.
    let mut old = serde_json::to_value(&state).unwrap();
    old["items"][0]["jenkins_evidence"]
        .as_object_mut()
        .unwrap()
        .remove("resolved_tag");
    let state = serde_json::from_value(old).unwrap();
    file("deploy-tag-actual-ref", &format!("refs/tags/{UPPER}"));
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 200).await;
    let item = &state.items[0];
    assert_eq!(item.deploy_tag.as_deref(), Some(UPPER), "{item:?}");
    assert_eq!(item.deployed.as_deref(), Some(sha.as_str()));
    assert_eq!(item.phase, Phase::UpToDate);
    assert_eq!(item.pending_count, 0);
    assert!(!item.auto_deploy_due(10000, 0));
    let count = std::fs::read_to_string(cwd.path().join("jenkins-requests"))
        .unwrap()
        .lines()
        .count();
    assert_eq!(count, 2, "same numbered build must not be fetched again");

    // A new exact lowercase ref must not replace the verified uppercase one,
    // even if its target SHA happens to be identical.
    file("deploy-tag-actual-ref", &format!("refs/tags/{LOWER}"));
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 300).await;
    let item = &state.items[0];
    assert!(
        item.verification_error
            .as_deref()
            .is_some_and(|e| e.contains("değişti"))
    );
    assert_eq!(item.phase, Phase::Unknown);
    assert!(!item.auto_deploy_due(10000, 0));
    assert!(!cwd.path().join("deploy-writes").exists());
}

/// The live HTTP entry point must not call Radar outside its polling window,
/// even when an automatic deploy preference is on. Explicit refresh remains
/// available at any hour and must never execute Jira transitions.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_window_scheduled_check_is_quiet_manual_refresh_reads_only() {
    use chrono::Timelike;
    use std::time::Duration;
    use ted::{
        config::TedConfig,
        daemon::{self, Options},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = tempfile::tempdir().unwrap();
    let mut deploy = deploy_config();
    deploy.auto = true;
    deploy.interval_seconds = 3600;
    deploy.settle_seconds = 0;
    let (start, end) = if chrono::Local::now().hour() < 12 {
        ("18:00", "19:00")
    } else {
        ("06:00", "07:00")
    };
    deploy.poll_window_start = start.into();
    deploy.poll_window_end = end.into();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let config = format!(
        "version=1\n[radar]\nexecutable={}\nno_daemon=true\n[workflows]\ndirectory='workflows'\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n",
        serde_json::to_string(&fake_radar().to_string_lossy()).unwrap()
    );
    let mut table: toml::Table = config.parse().unwrap();
    table.insert("deploy".into(), toml::Value::try_from(&deploy).unwrap());
    let config = toml::to_string(&table).unwrap();
    let config_path = dir.path().join("ted.toml");
    std::fs::write(&config_path, &config).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let state_dir = dir.path().join("state");
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&config).unwrap(),
            config_path,
            radar_cwd: dir.path().to_path_buf(),
            state_dir: state_dir.clone(),
            open_browser: false,
            keep_session: false,
        },
        ready_tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1;
    let refresh = || async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let request = format!(
            "POST /api/deploy/refresh HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        tokio::time::timeout(Duration::from_secs(15), stream.read_to_end(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        let response = String::from_utf8(bytes).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
        serde_json::from_str::<serde_json::Value>(response.split_once("\r\n\r\n").unwrap().1)
            .unwrap()
    };
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(
        !dir.path().join("executed").exists(),
        "no scheduled Radar request outside window"
    );
    let first = refresh().await;
    assert_eq!(first["state"]["items"][0]["phase"], "up_to_date");
    assert_eq!(first["poll_window_start"], start);
    assert_eq!(first["poll_window_end"], end);
    std::fs::write(
        dir.path().join("deploy-head"),
        "bbbbbbb111111111111111111111111111111111",
    )
    .unwrap();
    let second = refresh().await;
    assert_eq!(second["state"]["items"][0]["phase"], "pending");
    assert!(
        !dir.path().join("deploy-writes").exists(),
        "manual refresh never triggers a deploy"
    );
    let _ = stop_tx.send(());
    tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn linked_jenkins_success_does_not_override_running_jira_or_trigger_deploy() {
    let cwd = tempfile::tempdir().unwrap();
    let file = |name: &str, value: &str| std::fs::write(cwd.path().join(name), value).unwrap();
    let radar = RadarConfig {
        executable: fake_radar(),
        timeout_seconds: 5,
        max_output_bytes: 64 * 1024,
        no_daemon: true,
    };
    let bridge = RadarBridge::new(&radar, cwd.path());
    let mut cfg = deploy_config();
    cfg.commit_source = deploy::CommitSource::JenkinsTag;
    cfg.build_url_field = "customfield_3".into();
    cfg.environments[0].jenkins_target = "app-dev".into();
    cfg.running_values.push("Build Ongoing".into());
    let mut test_env = cfg.environments[0].clone();
    test_env.name = "test".into();
    test_env.jenkins_target = "app-test".into();
    cfg.environments.push(test_env);
    file("deploy-second-target", "app-test");
    file("deploy-build", "Build Ongoing");
    file("deploy-build-url", "https://ci.example/job/deploy/77/");
    file("jenkins-build-running", "true");
    let calls = || std::fs::read_to_string(cwd.path().join("jenkins-requests")).unwrap();
    let (state, _) = deploy::refresh(&bridge, &cfg, &Default::default(), 100).await;
    assert!(state.items.iter().all(|i| i.phase == Phase::Building));
    assert_eq!(calls().lines().count(), 1);
    file("jenkins-build-running", "false");
    let (mut state, events) = deploy::refresh(&bridge, &cfg, &state, 200).await;
    assert!(events.is_empty());
    assert_eq!(calls().lines().count(), 2);
    assert!(calls().lines().all(|line| line.contains("--summary")));
    for index in 0..state.items.len() {
        let i = &state.items[index];
        assert_eq!(i.phase, Phase::Building);
        assert_eq!(i.build, Build::Running);
        assert_eq!(i.build_status.as_deref(), Some("Build Ongoing"));
        let observed = i.linked_build.as_ref().unwrap();
        assert_eq!(observed.number, 77);
        assert_eq!(observed.result.as_deref(), Some("SUCCESS"));
        assert_eq!(observed.building, Some(false));
        assert!(i.deployed.is_none());
        assert!(!i.auto_deploy_due(10000, 0));
        assert!(
            trigger(&bridge, &cfg, &mut state, index, false, 200)
                .await
                .is_err()
        );
        assert!(
            trigger(&bridge, &cfg, &mut state, index, true, 200)
                .await
                .is_err()
        );
    }
    assert!(!cwd.path().join("deploy-writes").exists());
    let persisted = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
    let (state, _) = deploy::refresh(&bridge, &cfg, &persisted, 300).await;
    assert_eq!(
        calls().lines().count(),
        2,
        "terminal numbered build result is retained"
    );
    // A new URL isn't allowed to reuse old success; wrong response identity fails closed.
    file("deploy-build-url", "https://ci.example/job/deploy/78/");
    file("jenkins-response-url", "https://ci.example/job/deploy/77/");
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 400).await;
    assert!(state.items.iter().all(|i| i.phase == Phase::Building && i.linked_build.as_ref().unwrap().error.is_some()));
    assert_eq!(calls().lines().count(), 3);
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 500).await;
    assert_eq!(calls().lines().count(), 3, "failed reads respect backoff");
    std::fs::remove_file(cwd.path().join("jenkins-response-url")).unwrap();
    file("jenkins-build-result", "FAILURE");
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 2200).await;
    assert!(state.items.iter().all(|i| i.phase == Phase::Building
        && i.linked_build.as_ref().unwrap().result.as_deref() == Some("FAILURE")));
    assert_eq!(calls().lines().count(), 4);
    // The normal success path must revalidate summary and obtain repository/target tag.
    file("deploy-build", "SUCCESS");
    file("jenkins-build-result", "SUCCESS");
    let (state, _) = deploy::refresh(&bridge, &cfg, &state, 2300).await;
    assert!(
        state
            .items
            .iter()
            .all(|i| i.phase == Phase::UpToDate && i.linked_build.is_none())
    );
    assert_eq!(calls().lines().count(), 6);
    assert!(!cwd.path().join("deploy-writes").exists());
}

#[tokio::test]
async fn independent_environment_links_get_independent_build_results() {
    let cwd = tempfile::tempdir().unwrap();
    let file = |name: &str, value: &str| std::fs::write(cwd.path().join(name), value).unwrap();
    let radar = RadarConfig {
        executable: fake_radar(),
        timeout_seconds: 5,
        max_output_bytes: 64 * 1024,
        no_daemon: true,
    };
    let bridge = RadarBridge::new(&radar, cwd.path());
    let mut cfg = deploy_config();
    cfg.commit_source = deploy::CommitSource::JenkinsTag;
    cfg.build_url_field = "customfield_3".into();
    cfg.environments[0].jenkins_target = "app-dev".into();
    let mut test_env = cfg.environments[0].clone();
    test_env.name = "test".into();
    test_env.jql = "type = Deployment AND project = DEMO".into();
    test_env.jenkins_target = "app-test".into();
    cfg.environments.push(test_env);
    file("deploy-build", "Ongoing");
    file("deploy-build-url", "https://ci.example/job/deploy/71/");
    file("deploy-test-build-url", "https://ci.example/job/deploy/72/");
    file("jenkins-test-build-running", "true");
    let (state, _) = deploy::refresh(&bridge, &cfg, &Default::default(), 100).await;
    let a = state.items[0].linked_build.as_ref().unwrap();
    let b = state.items[1].linked_build.as_ref().unwrap();
    assert_eq!(
        (a.number, a.building, a.result.as_deref()),
        (71, Some(false), Some("SUCCESS"))
    );
    assert_eq!((b.number, b.building), (72, Some(true)));
    assert!(
        state
            .items
            .iter()
            .all(|i| i.build == Build::Running && !i.auto_deploy_due(10000, 0))
    );
    let calls = std::fs::read_to_string(cwd.path().join("jenkins-requests")).unwrap();
    assert_eq!(calls.lines().count(), 2);
    assert!(calls.contains("--build 71 --summary"));
    assert!(calls.contains("--build 72 --summary"));
    assert!(!cwd.path().join("deploy-writes").exists());
}

/// A project folder with a pending deploy (DEMO-5 on dev) for the real `ted deploy` command.
fn cli_project() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut table: toml::Table = format!(
        "version=1\n[radar]\nexecutable={}\nno_daemon=true\n[workflows]\ndirectory='workflows'\n[daemon]\nstate_dir='state'\n[update]\nenabled=false\n",
        serde_json::to_string(&fake_radar().to_string_lossy()).unwrap()
    )
    .parse()
    .unwrap();
    table.insert(
        "deploy".into(),
        toml::Value::try_from(deploy_config()).unwrap(),
    );
    std::fs::write(
        dir.path().join("ted.toml"),
        toml::to_string(&table).unwrap(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("state")).unwrap();
    std::fs::write(
        dir.path().join("deploy-head"),
        "bbbbbbb111111111111111111111111111111111",
    )
    .unwrap();
    dir
}

fn deploy_run(dir: &TempDir) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ted"));
    command
        .args([
            "deploy", "--config", "ted.toml", "run", "dev", "DEMO-5", "--yes",
        ])
        .current_dir(dir.path());
    command
}

fn writes(dir: &TempDir) -> usize {
    std::fs::read_to_string(dir.path().join("deploy-writes")).map_or(0, |t| t.lines().count())
}

#[test]
fn a_deploy_cut_off_after_the_transition_is_not_sent_again_after_a_restart() {
    let dir = cli_project();
    let mode = dir.path().join("deploy-transition-mode");
    std::fs::write(&mode, "hang").unwrap();
    let mut first = deploy_run(&dir).spawn().unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while writes(&dir) == 0 {
        assert!(
            std::time::Instant::now() < until,
            "the transition was never sent"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    first.kill().unwrap();
    first.wait().unwrap();

    let saved = deploy::Store::new(&dir.path().join("state"))
        .load()
        .unwrap();
    assert!(saved.items[0].attempt.as_ref().unwrap().unconfirmed);
    assert!(!saved.items[0].auto_deploy_due(i64::MAX, 0));

    std::fs::remove_file(&mode).unwrap();
    let again = deploy_run(&dir).output().unwrap();
    assert!(!again.status.success());
    let stderr = String::from_utf8_lossy(&again.stderr);
    assert!(stderr.contains("zaten sürüyor"), "{stderr}");
    assert_eq!(writes(&dir), 1);
}

#[tokio::test]
async fn a_second_process_cannot_deploy_while_the_list_is_claimed() {
    let dir = cli_project();
    let store = deploy::Store::new(&dir.path().join("state"));
    let claim = store.claim().await.unwrap();
    let busy = deploy_run(&dir).output().unwrap();
    assert!(!busy.status.success());
    let stderr = String::from_utf8_lossy(&busy.stderr);
    assert!(stderr.contains(deploy::DEPLOY_BUSY.0), "{stderr}");
    assert_eq!(writes(&dir), 0);
    drop(claim);
    let free = deploy_run(&dir).output().unwrap();
    assert!(
        free.status.success(),
        "{}",
        String::from_utf8_lossy(&free.stderr)
    );
    assert_eq!(writes(&dir), 1);
    let saved = store.load().unwrap();
    assert!(!saved.items[0].attempt.as_ref().unwrap().unconfirmed);
}

#[test]
fn an_unreadable_deploy_list_stops_the_deploy_and_is_kept() {
    let dir = cli_project();
    let path = dir.path().join("state/deploy.json");
    std::fs::write(&path, "{ half a fi").unwrap();
    let out = deploy_run(&dir).output().unwrap();
    assert!(!out.status.success());
    assert_eq!(writes(&dir), 0);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ half a fi");
}

#[tokio::test]
async fn only_a_refused_transition_counts_as_not_started() {
    for (mode, open) in [
        ("hang", true),
        ("refused", false),
        ("refused-old-radar", true),
    ] {
        let cwd = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| std::fs::write(cwd.path().join(name), text).unwrap();
        let radar = RadarConfig {
            executable: fake_radar(),
            timeout_seconds: 2,
            max_output_bytes: 64 * 1024,
            no_daemon: true,
        };
        let bridge = RadarBridge::new(&radar, cwd.path());
        let cfg = deploy_config();
        file("deploy-head", "bbbbbbb111111111111111111111111111111111");
        file("deploy-transition-mode", mode);
        let (mut state, _) = deploy::refresh(&bridge, &cfg, &deploy::State::default(), 100).await;
        let store = deploy::Store::new(cwd.path());
        let claim = store.claim().await.unwrap();
        let result = deploy::trigger(&bridge, &cfg, &claim, &mut state, 0, true, 200).await;
        assert!(result.is_err(), "{mode}");
        let saved = store.load().unwrap();
        let item = &saved.items[0];
        assert_eq!(item.attempt.is_some(), open, "{mode}: {item:?}");
        assert_eq!(item.last.is_none(), open, "{mode}: {item:?}");
        assert!(!item.auto_deploy_due(i64::MAX, 0), "{mode}");
    }
}

/// A pending deploy and what is needed to refresh, deploy and restart.
struct Scene {
    dir: TempDir,
    radar: RadarConfig,
    cfg: DeployConfig,
}

impl Scene {
    async fn new() -> Self {
        let scene = Self {
            dir: tempfile::tempdir().unwrap(),
            radar: RadarConfig {
                executable: fake_radar(),
                timeout_seconds: 5,
                max_output_bytes: 64 * 1024,
                no_daemon: true,
            },
            cfg: deploy_config(),
        };
        scene.file("deploy-history", "");
        scene.refresh(0).await;
        scene.file("deploy-head", "bbbbbbb111111111111111111111111111111111");
        scene.refresh(100).await;
        scene
    }
    fn file(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }
    fn remove(&self, name: &str) {
        std::fs::remove_file(self.dir.path().join(name)).unwrap();
    }
    fn store(&self) -> deploy::Store {
        deploy::Store::new(self.dir.path())
    }
    /// Loads and saves like a new process each time, so every step also covers a restart.
    async fn refresh(&self, now: i64) -> (deploy::State, Vec<Event>) {
        let bridge = RadarBridge::new(&self.radar, self.dir.path());
        let claim = self.store().claim().await.unwrap();
        let (state, events) =
            deploy::refresh(&bridge, &self.cfg, &claim.load().unwrap(), now).await;
        claim.save(&state).unwrap();
        (claim.load().unwrap(), events)
    }
    async fn trigger(&self, auto: bool, now: i64) -> anyhow::Result<String> {
        let bridge = RadarBridge::new(&self.radar, self.dir.path());
        let claim = self.store().claim().await.unwrap();
        let mut state = claim.load().unwrap();
        deploy::trigger(&bridge, &self.cfg, &claim, &mut state, 0, auto, now).await
    }
}

#[tokio::test]
async fn complete_history_without_change_never_authorizes_another_deploy() {
    for reset in [false, true] {
        let s = Scene::new().await;
        s.file("deploy-transition-mode", "lost");
        if reset {
            s.file("deploy-reset-needed", "");
        }
        assert!(s.trigger(true, 200).await.is_err());
        let (state, _) = s.refresh(300).await;
        assert_eq!(
            state.items[0]
                .attempt
                .as_ref()
                .unwrap()
                .sent
                .as_ref()
                .unwrap()
                .reset,
            reset
        );
        let (state, events) = s.refresh(1000).await;
        assert!(events.is_empty());
        assert!(state.items[0].attempt.as_ref().unwrap().unconfirmed);
        assert!(!state.items[0].auto_deploy_due(i64::MAX, 0));
        // A fresh, apparently matching history entry is not tied to this invocation.
        s.file("deploy-applied", if reset { "1\n" } else { "3\n" });
        s.file("deploy-head", "ccccccc111111111111111111111111111111111");
        s.file("deploy-build", "FAILURE");
        let late = 200 + 61 * 60;
        let (state, events) = s.refresh(late).await;
        assert!(matches!(events[..], [Event::NeedsReview { .. }]));
        assert!(state.items[0].attempt.as_ref().unwrap().unconfirmed);
        assert!(state.items[0].last.is_none());
        assert!(!state.items[0].auto_deploy_due(i64::MAX, 0));
        for auto in [false, true] {
            assert!(s.trigger(auto, late + 1).await.is_err());
        }
        assert_eq!(writes(&s.dir), 1);
    }
}

#[tokio::test]
async fn observed_success_does_not_clear_an_unanswered_transition() {
    let mut s = Scene::new().await;
    s.radar.timeout_seconds = 2;
    s.file("deploy-transition-mode", "hang");
    assert!(s.trigger(true, 200).await.is_err());
    s.radar.timeout_seconds = 5;
    let (state, events) = s.refresh(1000).await;
    assert!(state.items[0].attempt.as_ref().unwrap().unconfirmed && events.is_empty());
    s.file("deploy-version", "app-1.1-bbbbbbb1");
    let (state, events) = s.refresh(1100).await;
    assert!(state.items[0].attempt.as_ref().unwrap().unconfirmed && events.is_empty());
    assert!(state.items[0].last.is_none());
    assert!(!state.items[0].auto_deploy_due(i64::MAX, 0));
    assert_eq!(writes(&s.dir), 1);
}

#[tokio::test]
async fn without_evidence_nothing_is_deployed_until_the_user_closes_the_attempt() {
    // A cut history and a radar without the command both prove nothing.
    for old_radar in [false, true] {
        let s = Scene::new().await;
        if old_radar {
            s.remove("deploy-history");
        }
        s.file("deploy-transition-mode", "lost");
        assert!(s.trigger(true, 200).await.is_err());
        s.remove("deploy-transition-mode");
        if !old_radar {
            s.file("deploy-history", "cut");
        }
        let (mut state, _) = s.refresh(1000).await;
        assert!(deploy::resolve(&mut state, "dev", "DEMO-5", 1000).is_err());
        let late = 200 + 61 * 60;
        let (_, events) = s.refresh(late).await;
        assert!(matches!(events[..], [Event::NeedsReview { .. }]));
        s.file("deploy-head", "ccccccc111111111111111111111111111111111");
        let (state, events) = s.refresh(late + 100).await;
        assert!(events.is_empty(), "the user is told once");
        assert!(!state.items[0].auto_deploy_due(i64::MAX, 0));
        for auto in [false, true] {
            let err = s.trigger(auto, late + 200).await.unwrap_err();
            assert!(err.to_string().contains("sonucu bilinmiyor"), "{err}");
        }
        assert_eq!(writes(&s.dir), 1);

        let claim = s.store().claim().await.unwrap();
        let mut state = claim.load().unwrap();
        deploy::resolve(&mut state, "dev", "DEMO-5", late + 300).unwrap();
        claim.save(&state).unwrap();
        drop(claim);
        let (state, _) = s.refresh(late + 400).await;
        assert!(state.items[0].auto_deploy_due(late + 400, 60));
        s.trigger(true, late + 400).await.unwrap();
        assert_eq!(writes(&s.dir), 2);
    }
}

#[tokio::test]
async fn a_task_missing_from_the_list_keeps_its_deploy_and_its_result() {
    let s = Scene::new().await;
    s.trigger(true, 200).await.unwrap();
    // Gone from the query, and the query is known to be incomplete.
    s.file("deploy-unlisted", "120");
    let (state, _) = s.refresh(300).await;
    assert!(state.errors.iter().any(|e| e.contains("120")), "{state:?}");
    assert!(state.items[0].attempt.is_some() && state.items[0].error.is_some());
    assert!(!state.items[0].auto_deploy_due(i64::MAX, 0));
    assert!(s.trigger(false, 300).await.is_err());
    // Its result is still found.
    s.file("deploy-build", "FAILURE");
    let (state, events) = s.refresh(400).await;
    assert!(matches!(events[..], [Event::Failed { .. }]));
    assert!(state.items.is_empty() && state.unlisted.len() == 1);
    let (state, events) = s.refresh(500).await;
    assert!(events.is_empty() && state.unlisted.len() == 1);
    // Listed again: the failed head is remembered and not deployed a second time.
    s.remove("deploy-unlisted");
    s.file("deploy-build", "SUCCESS");
    let (state, _) = s.refresh(600).await;
    assert!(state.unlisted.is_empty());
    assert!(!state.items[0].last.as_ref().unwrap().ok);
    assert!(!state.items[0].auto_deploy_due(i64::MAX, 0));
    assert_eq!(writes(&s.dir), 1);
}

/// The transition outlasts the grace period; stopping the daemon must still wait for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_the_daemon_waits_for_a_transition_in_progress() {
    use std::time::{Duration, Instant};
    use ted::{
        config::TedConfig,
        daemon::{self, Options},
    };
    let dir = cli_project();
    let config_path = dir.path().join("ted.toml");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut table: toml::Table = std::fs::read_to_string(&config_path)
        .unwrap()
        .parse()
        .unwrap();
    table["daemon"]
        .as_table_mut()
        .unwrap()
        .insert("port".into(), i64::from(port).into());
    let deploy = table["deploy"].as_table_mut().unwrap();
    deploy.insert("auto".into(), true.into());
    deploy.insert("settle_seconds".into(), 0.into());
    deploy.insert("poll_window_start".into(), "".into());
    deploy.insert("poll_window_end".into(), "".into());
    let config = toml::to_string(&table).unwrap();
    std::fs::write(&config_path, &config).unwrap();
    std::fs::write(dir.path().join("deploy-transition-mode"), "slow").unwrap();
    let state_dir = dir.path().join("state");
    let (ready_tx, _ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&config).unwrap(),
            config_path,
            radar_cwd: dir.path().to_path_buf(),
            state_dir: state_dir.clone(),
            open_browser: false,
            keep_session: false,
        },
        ready_tx,
        stop_rx,
    ));
    let until = Instant::now() + Duration::from_secs(30);
    while writes(&dir) == 0 {
        assert!(Instant::now() < until, "auto deploy never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(20), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let saved = deploy::Store::new(&state_dir).load().unwrap();
    let attempt = saved.items[0].attempt.as_ref().unwrap();
    assert!(!attempt.unconfirmed, "the accepted result was saved");
    assert_eq!(writes(&dir), 1);
}
