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
