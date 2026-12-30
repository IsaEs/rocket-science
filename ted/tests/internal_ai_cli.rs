//! Real CLI opt-in and input admission, isolated from user config and network.
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

const TOKEN: &str = "cli-synthetic-token-435f";

struct Fixture {
    _tmp: tempfile::TempDir,
    root: std::path::PathBuf,
}

impl Fixture {
    fn new(enabled: bool, base: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        std::fs::write(
            root.join("ted.toml"),
            format!(
                r#"version=1
[radar]
executable="radar"
[workflows]
directory="workflows"
[agent.ai]
text_chat_enabled={enabled}
base_url={base:?}
model="model-a"
[[agent.ai.models]]
name="model-a"
token_env="TED_TEST_TEXT_CHAT_TOKEN"
"#
            ),
        )
        .unwrap();
        Self { _tmp: temp, root }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
        cmd.current_dir(&self.root).env_clear();
        for key in ["SystemRoot", "WINDIR", "COMSPEC"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        for key in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TMP",
            "TEMP",
            "XDG_CONFIG_HOME",
            "TED_TOOLS_LOG_DIR",
        ] {
            cmd.env(key, &self.root);
        }
        cmd.env("TED_TEST_TEXT_CHAT_TOKEN", TOKEN);
        cmd
    }

    fn check_log(&self) {
        let mut count = 0;
        for entry in std::fs::read_dir(&self.root).unwrap() {
            let entry = entry.unwrap();
            if entry.path().extension().is_some_and(|e| e == "jsonl") {
                let log = std::fs::read_to_string(entry.path()).unwrap();
                assert!(log.contains("agent chat [arguments omitted]"));
                assert!(log.contains("Text chat failed; diagnostic omitted"));
                assert!(!log.contains(TOKEN) && !log.contains("synthetic-private-prompt"));
                count += 1;
            }
        }
        assert!(count > 0, "error log not exercised");
    }

    fn chat(&self, send: bool, input: &[u8]) -> Output {
        let mut cmd = self.command();
        cmd.args(["agent", "chat", "--config", "ted.toml"]);
        if send {
            cmd.arg("--send");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(input);
        child.wait_with_output().unwrap()
    }
}

fn refused(out: Output, reason: &str) {
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "no partial response");
    let details = String::from_utf8_lossy(&out.stderr);
    assert!(details.contains(reason), "{details}");
    assert!(!details.contains(TOKEN));
    assert!(!details.contains("synthetic-private-prompt"));
}

#[test]
fn explicit_send_opt_in_and_https_admission() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let http = format!("http://{}/v1", listener.local_addr().unwrap());
    let fixture = Fixture::new(true, &http);
    refused(fixture.chat(false, b"synthetic-private-prompt"), "--send");
    refused(
        fixture.chat(true, b"synthetic-private-prompt"),
        "requires a configured HTTPS",
    );
    let fixture = Fixture::new(false, &http);
    refused(fixture.chat(true, b"synthetic-private-prompt"), "disabled");
    fixture.check_log();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn invalid_utf8_oversize_credential_refused_before_network() {
    // Deliberately unresolvable reserved domain. Validation must stop before
    // transport is created; the specific fixed diagnostic proves admission.
    let fixture = Fixture::new(true, "https://gateway.example.invalid/v1");
    refused(fixture.chat(true, &[0xff]), "UTF-8");
    refused(fixture.chat(true, &[b'x'; 64 * 1024 + 1]), "64 KiB");
    refused(
        fixture.chat(true, TOKEN.as_bytes()),
        "contains the configured credential",
    );
    fixture.check_log();
}
