//! The installed binary can give help without a configured profile.
use std::process::Command;

fn invoke(args: &[&str]) -> String {
    // Isolate cwd and every profile location, even on Windows. Invalid
    // local configs are intentional: help must not parse or create them.
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let temp = loop {
        let next = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rocket-manual-{}-{unique}-{next}",
            std::process::id()
        ));
        match std::fs::create_dir(&path) {
            Ok(()) => break path,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create isolated profile: {e}"),
        }
    };
    std::fs::write(temp.join("ted.toml"), "not valid TOML").unwrap();
    std::fs::write(temp.join("settings.json"), "not valid JSON").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_radar"));
    command.args(args).current_dir(&temp).env_clear();
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "TMP",
        "TEMP",
    ] {
        command.env(name, &temp);
    }
    for name in ["SystemRoot", "WINDIR", "COMSPEC"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let output = command.output();
    std::fs::remove_dir_all(temp).unwrap();
    let output = output.unwrap();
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
