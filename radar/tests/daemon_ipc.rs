//! Daemon lifecycle over the platform transport (Unix socket / Windows named
//! pipe): start, status, stop, using a private runtime directory.

use std::process::Command;

fn radar(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_radar"))
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("LOCALAPPDATA", dir)
        .env("RADAR_SETTINGS_PATH", dir.join("settings.json"))
        .output()
        .unwrap()
}

#[test]
fn daemon_starts_reports_status_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let start = radar(dir.path(), &["daemon", "start"]);
    assert!(
        start.status.success(),
        "start failed: {}{}",
        String::from_utf8_lossy(&start.stdout),
        String::from_utf8_lossy(&start.stderr)
    );
    let status = radar(dir.path(), &["daemon", "status"]);
    assert!(status.status.success());
    let text = String::from_utf8_lossy(&status.stdout);
    assert!(text.contains("PID"), "{text}");
    let stop = radar(dir.path(), &["daemon", "stop"]);
    assert!(
        stop.status.success(),
        "stop failed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
    // A stopped daemon reports as not running without failing.
    std::thread::sleep(std::time::Duration::from_millis(300));
    let after = radar(dir.path(), &["daemon", "status"]);
    assert!(after.status.success());
    assert!(String::from_utf8_lossy(&after.stdout).contains("çalışmıyor"));
}
