//! The installed binary can give help without a configured profile.
use std::process::Command;

fn invoke(args: &[&str]) -> String {
    // No configured project or settings, and no inherited HOME/USERPROFILE.
    let temp = std::env::temp_dir();
    let output = Command::new(env!("CARGO_BIN_EXE_radar"))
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
    assert!(invoke(&["--help"]).contains("radar manual"));
    let manual = invoke(&["manual"]);
    assert!(manual.starts_with("# Radar Manual"));
    assert!(manual.contains("radar jenkins build --job team/app --build 42 --summary"));
    assert!(invoke(&["manual", "ayarlar"]).contains("openshift_clusters"));
    let section = invoke(&["manual", "guvenlik"]);
    assert!(section.starts_with("## guvenlik"));
    assert!(!section.contains("## kurulum"));
    assert!(invoke(&["manual", "--help"]).contains("guvenlik"));
}

#[test]
fn manual_json_and_capability_are_local() {
    let value: serde_json::Value = serde_json::from_str(&invoke(&["--json", "manual"])).unwrap();
    assert!(value["manual"]
        .as_str()
        .unwrap()
        .starts_with("# Radar Manual"));
    let capability: serde_json::Value = serde_json::from_str(&invoke(&["capabilities"])).unwrap();
    assert!(capability["commands"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["path"] == "manual" && c["access"] == "local"));
}
