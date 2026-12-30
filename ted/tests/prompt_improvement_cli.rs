//! Actual CLI dispatch, local preview and stale proposal/model admission.
//! No user profile, external network, agent, or terminal is used.
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

const PRIVATE: &str = "synthetic-private-prompt";
const TOKEN: &str = "synthetic-secret-token-623";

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
token_env="TED_TEST_PROMPT_TOKEN"
"#
            ),
        )
        .unwrap();
        Self { _tmp: temp, root }
    }

    fn invoke(&self, args: &[&str], input: &[u8]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
        cmd.args(["agent", "prompt"])
            .args(args)
            .current_dir(&self.root)
            .env_clear();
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
            "XDG_CONFIG_HOME",
            "TMP",
            "TEMP",
            "TED_TOOLS_LOG_DIR",
        ] {
            cmd.env(key, &self.root);
        }
        cmd.env("TED_TEST_PROMPT_TOKEN", TOKEN);
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(input);
        child.wait_with_output().unwrap()
    }

    fn json(&self, args: &[&str], input: &Value) -> Value {
        let result = self.invoke(args, &serde_json::to_vec(input).unwrap());
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }

    fn fail(&self, args: &[&str], input: &[u8], reason: &str) {
        let out = self.invoke(args, input);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(error.contains(reason), "{error}");
        assert!(!error.contains(PRIVATE) && !error.contains(TOKEN));
    }

    fn assert_logs_redacted(&self) {
        let mut count = 0;
        for entry in std::fs::read_dir(&self.root).unwrap() {
            let entry = entry.unwrap();
            if entry.path().extension().is_some_and(|e| e == "jsonl") {
                let log = std::fs::read_to_string(entry.path()).unwrap();
                assert!(log.contains("agent prompt [arguments omitted]"));
                assert!(log.contains("Prompt operation failed; diagnostic omitted"));
                assert!(!log.contains(PRIVATE) && !log.contains(TOKEN));
                count += 1;
            }
        }
        assert!(count > 0, "actual error log not exercised");
    }
}

#[test]
fn actual_prepare_compare_and_stale_revision() {
    let fixture = Fixture::new(false, "https://gateway.example.invalid/v1");
    let draft = json!({
        "original": "Metni düzenle.\nNDCUI-11914 için checkout\nMerge etme.",
        "protected": ["checkout"]
    });
    let prepared = fixture.json(&["prepare"], &draft);
    assert_eq!(prepared["original"], draft["original"]);
    assert_eq!(prepared["schema_version"], 1);
    assert_eq!(prepared["human_review_required"], true);
    assert_eq!(prepared["outbound_sha256"].as_str().unwrap().len(), 64);
    let good = fixture.json(
        &["compare"],
        &json!({
            "draft": draft,
            "expected_revision": prepared["revision"],
            "proposal":"Metni açık biçimde düzenle.\nNDCUI-11914 için checkout\nMerge etme."
        }),
    );
    assert_eq!(good["decision"], "review_required");
    assert_eq!(good["human_review_required"], true);
    assert_eq!(good["protected_sequence_changed"], false);
    let bad = fixture.json(
        &["compare"],
        &json!({
            "draft": draft,
            "expected_revision": prepared["revision"],
            "proposal":"Metni açık biçimde düzenle.\nNDCUI-11915 için checkout\nMerge et."
        }),
    );
    assert_eq!(bad["decision"], "blocked");
    assert!(!bad["count_changes"].as_array().unwrap().is_empty());
    let stale = json!({
        "draft": {"original": PRIVATE, "protected":[]},
        "expected_revision": prepared["revision"],
        "proposal": PRIVATE
    });
    fixture.fail(
        &["compare"],
        &serde_json::to_vec(&stale).unwrap(),
        "revision changed",
    );
    fixture.fail(
        &["prepare"],
        br#"{"original":"synthetic-private-prompt","extra":"synthetic-secret-token-623"}"#,
        "expected JSON schema",
    );
    fixture.assert_logs_redacted();
}

#[test]
fn actual_improve_requires_explicit_exact_review_and_https_gate() {
    let listener_a = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener_a.set_nonblocking(true).unwrap();
    let listener_b = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener_b.set_nonblocking(true).unwrap();
    let base_a = format!("https://{}/v1", listener_a.local_addr().unwrap());
    let base_b = format!("https://{}/v1", listener_b.local_addr().unwrap());
    let fixture = Fixture::new(true, &base_a);
    let draft = json!({"original": "Metni düzenle.", "protected":[]});
    let prepared = fixture.json(&["prepare"], &draft);
    let target = fixture.json(&["target", "--config", "ted.toml"], &draft);
    assert_eq!(
        target["canonical_endpoint"],
        format!("{base_a}/chat/completions")
    );
    assert_eq!(target["requested_model"], "model-a");
    assert_eq!(target["token_env"], "TED_TEST_PROMPT_TOKEN");
    assert_eq!(target["draft_revision"], prepared["revision"]);
    assert_eq!(target["outbound_sha256"], prepared["outbound_sha256"]);
    assert!(!target.to_string().contains(TOKEN));
    let input = json!({
        "draft": draft,
        "expected_revision": prepared["revision"],
        "expected_outbound_sha256": prepared["outbound_sha256"],
        "expected_target_sha256": target["target_sha256"]
    });
    let input_bytes = serde_json::to_vec(&input).unwrap();
    fixture.fail(&["improve", "--config", "ted.toml"], &input_bytes, "--send");
    let stale = json!({
        "draft":{"original":PRIVATE,"protected":[]},
        "expected_revision": prepared["revision"],
        "expected_outbound_sha256": prepared["outbound_sha256"],
        "expected_target_sha256": target["target_sha256"]
    });
    fixture.fail(
        &["improve", "--config", "ted.toml", "--send"],
        &serde_json::to_vec(&stale).unwrap(),
        "preview changed",
    );
    let mut wrong_digest = input.clone();
    wrong_digest["expected_outbound_sha256"] = json!("f".repeat(64));
    fixture.fail(
        &["improve", "--config", "ted.toml", "--send"],
        &serde_json::to_vec(&wrong_digest).unwrap(),
        "preview changed",
    );

    // The same chosen config path now describes B instead of the reviewed A.
    let config = fixture.root.join("ted.toml");
    let raw_a = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, raw_a.replace(&base_a, &base_b)).unwrap();
    fixture.fail(
        &["improve", "--config", "ted.toml", "--send"],
        &input_bytes,
        "target changed",
    );
    let target_b = fixture.json(&["target", "--config", "ted.toml"], &draft);
    assert_eq!(
        target_b["canonical_endpoint"],
        format!("{base_b}/chat/completions")
    );
    assert_ne!(target_b["target_sha256"], target["target_sha256"]);
    // Model and token reference changes at the same endpoint also invalidate.
    std::fs::write(&config, raw_a.replace("model-a", "model-b")).unwrap();
    fixture.fail(
        &["improve", "--config", "ted.toml", "--send"],
        &input_bytes,
        "target changed",
    );
    std::fs::write(
        &config,
        raw_a.replace("TED_TEST_PROMPT_TOKEN", "TED_TEST_OTHER"),
    )
    .unwrap();
    fixture.fail(
        &["improve", "--config", "ted.toml", "--send"],
        &input_bytes,
        "target changed",
    );
    // Unrelated settings/comment changes do not invalidate exact selected target.
    std::fs::write(&config, format!("# unrelated comment\n{raw_a}")).unwrap();
    assert_eq!(
        fixture.json(&["target", "--config", "ted.toml"], &draft)["target_sha256"],
        target["target_sha256"]
    );

    let plaintext = format!("http://{}/v1", listener_a.local_addr().unwrap());
    std::fs::write(&config, raw_a.replace(&base_a, &plaintext)).unwrap();
    fixture.fail(
        &["target", "--config", "ted.toml"],
        &serde_json::to_vec(&draft).unwrap(),
        "configured HTTPS",
    );
    fixture.fail(
        &["improve", "--config", "ted.toml", "--send"],
        &input_bytes,
        "configured HTTPS",
    );
    std::fs::write(
        &config,
        raw_a.replace("text_chat_enabled=true", "text_chat_enabled=false"),
    )
    .unwrap();
    fixture.fail(
        &["improve", "--config", "ted.toml", "--send"],
        &input_bytes,
        "disabled",
    );
    for listener in [listener_a, listener_b] {
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    fixture.assert_logs_redacted();
}
