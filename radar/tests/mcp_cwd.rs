use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn mcp_cwd_pins_local_settings_before_tools_run() {
    let fixture = std::env::temp_dir().join(format!(
        "radar-mcp-cwd-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&fixture).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(fixture.clone());
    let original = fixture.join("original");
    let target = fixture.join("pinned with space");
    std::fs::create_dir(&original).unwrap();
    std::fs::create_dir(&target).unwrap();
    // If the default directory were used, its deliberately invalid JSON would be parsed.
    std::fs::write(original.join("settings.json"), "not json").unwrap();
    std::fs::write(
        target.join("settings.json"),
        r#"{"active_profile":"missing-profile","profiles":{},"network":{"accept_invalid_certs":false,"timeout_seconds":1,"bypass_proxy":false}}"#,
    )
    .unwrap();
    let exe = env!("CARGO_BIN_EXE_radar");
    let mut child = Command::new(exe)
        .current_dir(&original)
        .args(["mcp", "--cwd"])
        .arg(&target)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"jira_view\",\"arguments\":{\"key\":\"DEMO-1\"}}}\n").unwrap();
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("missing-profile") || text.contains("pinned with space"),
        "{text}"
    );
    let bad = Command::new(exe)
        .current_dir(&original)
        .args(["mcp", "--cwd", "relative"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!bad.status.success());
}
