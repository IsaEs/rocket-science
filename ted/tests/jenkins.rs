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

#[tokio::test]
async fn exact_discovery_identity_and_children_fail_closed_without_stale_logs() {
    let cwd = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(cwd.path().join(name), text).unwrap();
    let calls = || std::fs::read_to_string(cwd.path().join("jenkins-requests")).unwrap();
    let radar = radar();
    let bridge = RadarBridge::new(&radar, cwd.path());
    let mut cfg = config(&["team"]);
    cfg.auto_failure_log = true;
    let (state, _) = jenkins::refresh(&bridge, &cfg, &Default::default(), 10).await;
    write("jenkins-number", "6");
    write("jenkins-result", "FAILURE");
    let (state, events) = jenkins::refresh(&bridge, &cfg, &state, 20).await;
    assert!(matches!(&events[..], [Event::Failed { build: 6, .. }]));
    assert!(state.jobs[0].failure_log.is_some());

    // Wrong parent identity must not grant even the listed child.
    write("jenkins-requests", "");
    write("jenkins-folder-mode", "wrong-root");
    let (stale, events) = jenkins::refresh(&bridge, &cfg, &state, 30).await;
    assert!(events.is_empty());
    assert_eq!(stale.jobs[0].name, "team/api");
    assert_eq!(stale.jobs[0].verified_at, Some(20));
    assert!(stale.jobs[0].error.is_some());
    assert!(stale.jobs[0].failure_log.is_none());
    assert_eq!(calls().lines().count(), 1);
    assert!(!calls().contains("team/api"));
    assert!(
        jenkins::console_tail(&bridge, &cfg, "team/api", 6, 100)
            .await
            .is_err()
    );
    assert!(!calls().contains("jenkins log"));

    // Only valid direct enabled children may be read; a nested folder's
    // grandchildren, slash/backslash paths, control and encoded aliases never are.
    write("jenkins-requests", "");
    write("jenkins-folder-mode", "malformed");
    let (bounded, events) = jenkins::refresh(&bridge, &cfg, &state, 40).await;
    assert!(events.is_empty());
    assert_eq!(bounded.jobs.len(), 1);
    assert_eq!(bounded.jobs[0].name, "team/api");
    assert_eq!(bounded.jobs[0].verified_at, Some(40));
    assert!(bounded.errors.iter().any(|e| e.contains("invalid child")));
    assert_eq!(calls().lines().count(), 3);
    assert!(calls().contains("--job team/subfolder"));
    for forbidden in [
        "nested/", "nested\\", "/..", "%2e", "/old", "/escape", "bad",
    ] {
        assert!(!calls().contains(forbidden), "{forbidden}: {}", calls());
    }
    assert!(
        jenkins::console_tail(&bridge, &cfg, "team/subfolder", 6, 100)
            .await
            .is_err()
    );
    assert!(!calls().contains("jenkins log"));

    // Child metadata identifying another job cannot become fresh evidence or
    // drive a failure log, even if it contains valid build status.
    write("jenkins-requests", "");
    write("jenkins-folder-mode", "wrong-child");
    write("jenkins-number", "7");
    let (stale, events) = jenkins::refresh(&bridge, &cfg, &state, 50).await;
    assert!(events.is_empty());
    assert_eq!(stale.jobs[0].verified_at, Some(20));
    assert_eq!(stale.jobs[0].builds[0].number, 6);
    assert!(stale.jobs[0].error.is_some());
    assert!(stale.jobs[0].failure_log.is_none());
    assert!(
        jenkins::console_tail(&bridge, &cfg, "team/api", 7, 100)
            .await
            .is_err()
    );
    assert!(!calls().contains("jenkins log"));
}

#[tokio::test]
async fn automatic_failure_log_verifies_response_identity_and_masks_errors() {
    let cwd = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(cwd.path().join(name), text).unwrap();
    let radar = radar();
    let bridge = RadarBridge::new(&radar, cwd.path());
    let mut cfg = config(&["team/app"]);
    cfg.auto_failure_log = true;
    let (state, _) = jenkins::refresh(&bridge, &cfg, &Default::default(), 10).await;

    write("jenkins-number", "6");
    write("jenkins-result", "FAILURE");
    write("jenkins-wrong-log-identity", "");
    let (state, events) = jenkins::refresh(&bridge, &cfg, &state, 20).await;
    assert!(matches!(&events[..], [Event::Failed { build: 6, .. }]));
    assert!(state.jobs[0].failure_log.is_none());
    assert!(
        state
            .errors
            .iter()
            .any(|err| err.contains("different job or build"))
    );

    write("jenkins-wrong-log-identity", "build");
    write("jenkins-number", "7");
    let (state, events) = jenkins::refresh(&bridge, &cfg, &state, 30).await;
    assert!(matches!(&events[..], [Event::Failed { build: 7, .. }]));
    assert!(state.jobs[0].failure_log.is_none());
    assert!(
        state
            .errors
            .iter()
            .any(|err| err.contains("different job or build"))
    );

    std::fs::remove_file(cwd.path().join("jenkins-wrong-log-identity")).unwrap();
    write("jenkins-number", "8");
    write("jenkins-console-error", "");
    let (state, events) = jenkins::refresh(&bridge, &cfg, &state, 40).await;
    assert!(matches!(&events[..], [Event::Failed { build: 8, .. }]));
    assert!(state.jobs[0].failure_log.is_none());
    assert!(state.errors.join(" ").contains("password=***"));
    assert!(!state.errors.join(" ").contains("fixture-secret"));
}

#[tokio::test]
async fn discovered_children_require_unique_positive_color_in_folder_and_leaf() {
    let cwd = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(cwd.path().join(name), text).unwrap();
    let calls = || std::fs::read_to_string(cwd.path().join("jenkins-requests")).unwrap();
    let radar = radar();
    let bridge = RadarBridge::new(&radar, cwd.path());
    let cfg = config(&["team"]);
    write("jenkins-folder-mode", "ambiguous-colors");
    let (state, _) = jenkins::refresh(&bridge, &cfg, &Default::default(), 10).await;
    assert_eq!(state.jobs.len(), 1);
    assert_eq!(state.jobs[0].name, "team/good");
    assert!(state.errors.iter().any(|e| e.contains("duplicate")));
    assert_eq!(calls().lines().count(), 2);
    for child in ["api", "dup", "nocolor", "empty", "odd", "grey"] {
        let target = format!("team/{child}");
        assert!(
            jenkins::console_tail(&bridge, &cfg, &target, 5, 100)
                .await
                .is_err()
        );
        assert!(!calls().contains(&format!("--job {target}")));
    }
    assert!(!calls().contains("jenkins log"));

    // A positive listing is not enough: the exact leaf must also prove
    // usable color. Keep previously verified state as stale, not fresh.
    write("jenkins-folder-mode", "");
    let (first, _) = jenkins::refresh(&bridge, &cfg, &Default::default(), 20).await;
    assert_eq!(first.jobs[0].name, "team/api");
    assert_eq!(first.jobs[0].verified_at, Some(20));
    for mode in [
        "leaf-missing-color",
        "leaf-disabled-color",
        "leaf-unknown-color",
        "leaf-grey-color",
    ] {
        write("jenkins-folder-mode", mode);
        write("jenkins-requests", "");
        let (stale, events) = jenkins::refresh(&bridge, &cfg, &first, 30).await;
        assert!(events.is_empty());
        assert_eq!(stale.jobs[0].verified_at, Some(20));
        assert!(
            stale.jobs[0]
                .error
                .as_deref()
                .unwrap()
                .contains("unverified build color")
        );
        assert!(stale.jobs[0].failure_log.is_none());
        assert!(
            jenkins::console_tail(&bridge, &cfg, "team/api", 5, 100)
                .await
                .is_err()
        );
        assert!(!calls().contains("jenkins log"));
    }
    // Explicitly configured leaf jobs retain compatibility with plugin-specific
    // or missing colors, but still require exact metadata identity.
    write("jenkins-folder-mode", "leaf-missing-color");
    let explicit = config(&["team/api"]);
    let (state, _) = jenkins::refresh(&bridge, &explicit, &Default::default(), 40).await;
    assert_eq!(state.jobs[0].verified_at, Some(40));
    assert!(
        jenkins::console_tail(&bridge, &explicit, "team/api", 5, 100)
            .await
            .is_ok()
    );
}
