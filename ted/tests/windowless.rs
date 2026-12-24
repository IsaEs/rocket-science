//! Real Windows console checks using only a synthetic Radar executable.
#![cfg(windows)]

use ted::{
    background_process,
    config::RadarConfig,
    radar_bridge::{RadarBridge, ReadRequest},
};

#[tokio::test]
async fn background_processes_have_no_console_and_keep_json_pipes() {
    let cwd = tempfile::tempdir().unwrap();
    let binary = cwd.path().join("fake-radar.exe");
    let output = background_process::command("rustc")
        .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "fixture compiler failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::write(cwd.path().join("assert-console-less"), "").unwrap();

    let cfg = RadarConfig {
        executable: binary.clone(),
        timeout_seconds: 10,
        max_output_bytes: 1024,
        no_daemon: true,
    };
    let issue = RadarBridge::new(&cfg, cwd.path())
        .read(ReadRequest::JiraIssue { key: "DEMO-1" })
        .await
        .unwrap();
    assert_eq!(issue["key"], "DEMO-1");

    // Cover the synchronous constructor as well as RadarBridge's async path.
    // The fixture fails before producing JSON if it has a console.
    let output = background_process::command(&binary)
        .current_dir(cwd.path())
        .args(["--json", "--fresh", "jira", "view", "DEMO-2"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    let issue: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(issue["key"], "DEMO-2");
    let proof = std::fs::read_to_string(cwd.path().join("windowless-probe")).unwrap();
    assert!(proof.contains("jira view DEMO-1"));
    assert!(proof.contains("jira view DEMO-2"));
}
