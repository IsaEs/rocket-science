//! The installed binary can give help without a configured profile.
use std::process::Command;

fn invoke(args: &[&str]) -> String {
    // No configured project or settings, and no inherited HOME/USERPROFILE.
    let temp = std::env::temp_dir();
    let output = Command::new(env!("CARGO_BIN_EXE_pist"))
        .args(args)
        .current_dir(temp)
        .env_remove("HOME")
        .env_remove("USERPROFILE")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn help_and_manual_are_available_offline() {
    assert!(invoke(&["--help"]).contains("pist manual"));
    let manual = invoke(&["manual"]);
    assert!(manual.starts_with("# Pist Manual"));
    assert!(manual.contains("pist errors PROJ-123 --service shopping"));
    assert!(invoke(&["manual", "ayarlar"]).contains("workspace"));
    let section = invoke(&["manual", "guvenlik"]);
    assert!(section.starts_with("## guvenlik"));
    assert!(!section.contains("## kurulum"));
    assert!(invoke(&["manual", "--help"]).contains("guvenlik"));
}
