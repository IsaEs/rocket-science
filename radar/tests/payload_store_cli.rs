//! Each actual CLI child owns its environment. No host payload files are read.
use serde_json::Value;
use std::{path::Path, process::Command};

fn radar(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_radar"))
        .current_dir(dir)
        .env("USERPROFILE", dir)
        .env("HOME", dir)
        .env("RADAR_PAYLOAD_DIR", dir.join("payloads"))
        .args(["--json", "--no-daemon"])
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn payload_store_honors_child_environment_without_cross_directory_reads() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    std::fs::write(a.path().join("input.xml"), "<R><Id>42</Id></R>").unwrap();
    let out = radar(a.path(), &["payload", "store", "input.xml"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let handle = result["handle"].as_str().unwrap();
    assert!(a
        .path()
        .join("payloads")
        .join(format!("{handle}.txt"))
        .is_file());
    let arg = format!("@{handle}");
    let out = radar(a.path(), &["payload", "get", &arg, "Id"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["matches"][0]["value"], "42");
    let out = radar(b.path(), &["payload", "get", &arg, "Id"]);
    assert!(!out.status.success());
    assert!(!b.path().join("payloads").exists());
}
