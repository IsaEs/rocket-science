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
    deploy::trigger(&bridge, &cfg, &mut state.items[0], true, 2060)
        .await
        .unwrap();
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
    let (state, events) = deploy::refresh(&bridge, &cfg, &state, 2100).await;
    assert_eq!(state.items[0].phase, Phase::Deploying);
    assert_eq!(state.items[0].build, Build::Running);
    assert!(events.is_empty());
    file("deploy-build", "SUCCESS");
    file("deploy-version", "app-1.1-bbbbbbb1");
    let (state, events) = deploy::refresh(&bridge, &cfg, &state, 2200).await;
    let item = &state.items[0];
    assert_eq!(item.phase, Phase::UpToDate, "{item:?}");
    assert!(item.last.as_ref().unwrap().ok);
    assert!(matches!(events.as_slice(), [Event::Deployed { .. }]));
    assert!(!item.auto_deploy_due(9999, 0));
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
    deploy::trigger(&bridge, &cfg, &mut state.items[0], true, 200)
        .await
        .unwrap();
    file("deploy-build", "FAILURE");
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
        assert!(deploy::trigger(&bridge, &cfg, p, true, 300).await.is_err());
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
