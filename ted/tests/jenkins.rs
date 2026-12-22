use std::{path::PathBuf, process::Command, sync::OnceLock};
use ted::{
    config::RadarConfig,
    jenkins::{self, Event, JenkinsConfig, Outcome},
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

fn radar() -> RadarConfig {
    RadarConfig {
        executable: fake_radar(),
        timeout_seconds: 5,
        max_output_bytes: 64 * 1024,
        no_daemon: true,
    }
}

fn config(jobs: &[&str]) -> JenkinsConfig {
    JenkinsConfig {
        enabled: true,
        jobs: jobs.iter().map(|j| j.to_string()).collect(),
        ..JenkinsConfig::default()
    }
}

#[tokio::test]
async fn first_sight_is_silent_then_failure_and_recovery_are_reported() {
    let cwd = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(cwd.path().join(name), text).unwrap();
    let radar = radar();
    let bridge = RadarBridge::new(&radar, cwd.path());
    let mut cfg = config(&["team/app"]);
    cfg.auto_failure_log = true;

    write("jenkins-number", "5");
    let (state, events) = jenkins::refresh(&bridge, &cfg, &Default::default(), 10).await;
    assert!(events.is_empty(), "first sight only sets the baseline");
    assert_eq!(
        std::fs::read_to_string(cwd.path().join("jenkins-requests"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(state.jobs[0].builds[0].number, 5);
    assert_eq!(state.jobs[0].builds[0].duration_seconds, 61);

    let (state, events) = jenkins::refresh(&bridge, &cfg, &state, 20).await;
    assert!(events.is_empty(), "same build is not reported again");

    write("jenkins-number", "6");
    write("jenkins-result", "BUILDING");
    let (state, events) = jenkins::refresh(&bridge, &cfg, &state, 30).await;
    assert!(events.is_empty(), "a running build is not finished");
    assert_eq!(state.jobs[0].builds[0].outcome, Outcome::Building);

    write("jenkins-result", "FAILURE");
    let (state, events) = jenkins::refresh(&bridge, &cfg, &state, 40).await;
    assert!(matches!(&events[..], [Event::Failed { build: 6, .. }]));
    assert!(
        state.jobs[0]
            .failure_log
            .as_ref()
            .unwrap()
            .lines
            .contains("BUILD FAILED")
    );
    let (title, _) = jenkins::notification(&cfg, &events[0]).unwrap();
    assert!(title.contains("başarısız"));

    write("jenkins-number", "7");
    write("jenkins-result", "SUCCESS");
    let (state, events) = jenkins::refresh(&bridge, &cfg, &state, 50).await;
    assert!(matches!(&events[..], [Event::Recovered { build: 7, .. }]));
    assert_eq!(
        state.jobs[0]
            .builds
            .iter()
            .map(|b| b.number)
            .collect::<Vec<_>>(),
        [7, 6, 5]
    );
}

#[tokio::test]
async fn folder_expands_to_enabled_jobs_and_success_is_quiet_by_default() {
    let cwd = tempfile::tempdir().unwrap();
    let radar = radar();
    let bridge = RadarBridge::new(&radar, cwd.path());
    let cfg = config(&["team"]);
    let (state, _) = jenkins::refresh(&bridge, &cfg, &Default::default(), 1).await;
    let names: Vec<_> = state.jobs.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(names, ["team/api"]);
    let requests = std::fs::read_to_string(cwd.path().join("jenkins-requests")).unwrap();
    assert_eq!(requests.lines().count(), 2);
    assert!(requests.lines().all(|l| l.contains("jenkins job")));
    let event = Event::Succeeded {
        job: "a".into(),
        build: 1,
    };
    assert!(jenkins::notification(&cfg, &event).is_none());
}

#[tokio::test]
async fn invalid_job_names_are_rejected_before_radar_runs() {
    use ted::radar_bridge::ReadRequest;
    let cwd = tempfile::tempdir().unwrap();
    let radar = radar();
    let bridge = RadarBridge::new(&radar, cwd.path());
    for job in ["../x", "a//b", "--job", "a\nb"] {
        assert!(
            bridge.read(ReadRequest::JenkinsJob { job }).await.is_err(),
            "{job}"
        );
    }
    assert!(!cwd.path().join("executed").exists());
}

#[tokio::test]
async fn failed_folder_discovery_preserves_last_verified_child_without_an_event() {
    let cwd = tempfile::tempdir().unwrap();
    let radar = radar();
    let bridge = RadarBridge::new(&radar, cwd.path());
    let cfg = config(&["team"]);
    let (first, _) = jenkins::refresh(&bridge, &cfg, &Default::default(), 10).await;
    assert_eq!(first.jobs[0].verified_at, Some(10));

    std::fs::write(cwd.path().join("jenkins-offline"), "").unwrap();
    let (offline, events) = jenkins::refresh(&bridge, &cfg, &first, 50).await;
    assert!(events.is_empty());
    assert!(!offline.errors.is_empty());
    assert_eq!(offline.jobs[0].name, "team/api");
    assert_eq!(offline.jobs[0].verified_at, Some(10));
    assert!(offline.jobs[0].error.is_some());
}

#[tokio::test]
async fn manual_default_does_not_download_failure_log() {
    let cwd = tempfile::tempdir().unwrap();
    let radar = radar();
    let bridge = RadarBridge::new(&radar, cwd.path());
    let cfg = config(&["team/app"]);
    assert!(!cfg.auto_poll);
    assert!(!cfg.auto_failure_log);
    let (state, _) = jenkins::refresh(&bridge, &cfg, &Default::default(), 10).await;
    std::fs::write(cwd.path().join("jenkins-number"), "6").unwrap();
    std::fs::write(cwd.path().join("jenkins-result"), "FAILURE").unwrap();
    let (state, events) = jenkins::refresh(&bridge, &cfg, &state, 20).await;
    assert!(matches!(&events[..], [Event::Failed { build: 6, .. }]));
    assert!(state.jobs[0].failure_log.is_none());
    assert_eq!(
        std::fs::read_to_string(cwd.path().join("jenkins-requests"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}
