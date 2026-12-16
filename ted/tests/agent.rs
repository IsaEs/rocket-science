use std::{path::PathBuf, process::Command, sync::OnceLock};
use ted::agent::{Provider, start};
use tempfile::TempDir;

fn fake_agent() -> PathBuf {
    static BINARY: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            let binary = dir
                .path()
                .join(format!("fake-agent{}", std::env::consts::EXE_SUFFIX));
            let status = Command::new("rustc")
                .args(["--edition=2021", "tests/fixtures/fake-agent.rs", "-o"])
                .arg(&binary)
                .status()
                .unwrap();
            assert!(status.success());
            (dir, binary)
        })
        .1
        .clone()
}

#[test]
fn launches_provider_with_interactive_arguments() {
    let cwd = tempfile::tempdir().unwrap();
    start(
        Provider::Claude,
        &fake_agent(),
        cwd.path(),
        Some("example"),
        Some("reviewer"),
    )
    .unwrap();
    let args = std::fs::read_to_string(cwd.path().join("agent-args.json")).unwrap();
    assert_eq!(
        args,
        r#"["--permission-mode", "manual", "--model", "example", "--agent", "reviewer"]"#
    );
    start(Provider::Copilot, &fake_agent(), cwd.path(), None, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(cwd.path().join("agent-args.json")).unwrap(),
        "[]"
    );
    assert_eq!(
        std::fs::read_to_string(cwd.path().join("allow-all")).unwrap(),
        "false"
    );
}

#[test]
fn invalid_arguments_and_child_failures_are_reported() {
    let cwd = tempfile::tempdir().unwrap();
    assert!(
        start(
            Provider::Copilot,
            &fake_agent(),
            cwd.path(),
            Some("--bad"),
            None
        )
        .is_err()
    );
    assert!(!cwd.path().join("agent-args.json").exists());
    assert!(
        start(
            Provider::Claude,
            &fake_agent(),
            cwd.path(),
            Some("fail"),
            None
        )
        .is_err()
    );
}

#[test]
fn cli_requires_per_run_consent_and_terminal() {
    let without_consent = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["agent", "start", "--provider", "claude"])
        .output()
        .unwrap();
    assert!(!without_consent.status.success());
    assert!(String::from_utf8_lossy(&without_consent.stderr).contains("--approve-data"));
    let without_terminal = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["agent", "start", "--provider", "claude", "--approve-data"])
        .output()
        .unwrap();
    assert!(!without_terminal.status.success());
    assert!(String::from_utf8_lossy(&without_terminal.stderr).contains("require a terminal"));
}
