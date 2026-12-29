//! Authorized local mirror excerpt parity, with an isolated settings/profile
//! and synthetic document trees. No real mirror, token or remote connection.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio},
};

const MARKDOWN: &str = "# Fixture\nalpha one\nalpha two\nthird\n";

fn sha(data: &str) -> String {
    Sha256::digest(data.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct Fixture {
    _temp: tempfile::TempDir,
    cwd: PathBuf,
    root: PathBuf,
    outside: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("client");
        fs::create_dir(&cwd).unwrap();
        let root = temp.path().join("approved");
        let outside = temp.path().join("other");
        for p in [&root, &outside] {
            fs::create_dir_all(p.join("page")).unwrap();
            fs::write(p.join(".radar-mirror"), r#"{"schema":2,"sources":[]}"#).unwrap();
        }
        doc(&root.join("page"), "1", MARKDOWN);
        doc(&outside.join("page"), "9", "UNAPPROVED_CONTENT");
        let f = Self {
            _temp: temp,
            cwd,
            root,
            outside,
        };
        f.settings(true, &f.root);
        f
    }

    fn settings(&self, enabled: bool, root: &Path) {
        fs::write(self.cwd.join("settings.json"), json!({
            "active_profile":"fixture",
            "profiles":{
                "fixture":{
                    "confluence_local":{"enabled":enabled,"root":root},
                    "confluence":{"url":"http://127.0.0.1:1","token":"ENV:NONEXISTENT_LOCAL_MIRROR_TOKEN"}
                },
                "other":{"confluence_local":{"enabled":true,"root":self.outside}}
            },
            "network":{"accept_invalid_certs":false,"timeout_seconds":1,"bypass_proxy":true},
            "cache":{"enabled":false}
        }).to_string()).unwrap();
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_radar"));
        c.current_dir(&self.cwd).env_clear();
        for name in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "TMP",
            "TEMP",
        ] {
            c.env(name, &self.cwd);
        }
        for name in ["SystemRoot", "WINDIR", "COMSPEC"] {
            if let Some(value) = std::env::var_os(name) {
                c.env(name, value);
            }
        }
        c
    }

    fn cli(&self, args: &[&str], confirmed: &Path) -> Output {
        self.cmd()
            .args(["--json", "--no-daemon", "confluence"])
            .args(args)
            .arg("--confirm-root")
            .arg(confirmed)
            .output()
            .unwrap()
    }

    fn mcp(&self, root: Option<&Path>) -> Client {
        let mut c = self.cmd();
        c.arg("mcp");
        if let Some(root) = root {
            c.arg("--allow-local-mirror").arg(root);
        }
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Client {
            child,
            input: Some(input),
            output,
        }
    }

    fn invalid_launch(&self, root: &Path) -> Output {
        self.cmd()
            .arg("mcp")
            .arg("--allow-local-mirror")
            .arg(root)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

fn doc(path: &Path, id: &str, md: &str) {
    fs::create_dir_all(path).unwrap();
    fs::write(path.join("page.md"), md).unwrap();
    fs::write(path.join("raw.xhtml"), "RAW_DO_NOT_EXPOSE").unwrap();
    fs::write(
        path.join("meta.json"),
        json!({
            "id":id,"title":"Fixture","space":"DEMO","version":3,
            "parent_id":null,"ancestors":[],"pulled_at":0,
            "contentHash":sha(md),"baselineHash":sha("RAW_DO_NOT_EXPOSE"),
            "renderVersion":1,"raw_blocks":0
        })
        .to_string(),
    )
    .unwrap();
}

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}
impl Client {
    fn request(&mut self, method: &str, params: Value) -> Value {
        let stdin = self.input.as_mut().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
        )
        .unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        assert!(!line.is_empty(), "MCP terminated unexpectedly");
        serde_json::from_str(&line).unwrap()
    }
    fn list(&mut self) -> Value {
        self.request("tools/list", json!({}))["result"]["tools"].clone()
    }
    fn call(&mut self, name: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":args}))["result"].clone()
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        // Closing stdin ends the dedicated synthetic MCP process.
        self.input.take();
        let _ = self.child.wait();
    }
}
fn cli_value(out: Output, code: i32) -> Value {
    assert_eq!(
        out.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn mcp_value(result: &Value, error: bool) -> Value {
    assert_eq!(result["isError"], error, "{result}");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn listed(list: &Value, name: &str) -> bool {
    list.as_array().unwrap().iter().any(|t| t["name"] == name)
}

#[test]
fn default_registration_absent_and_exact_configured_opt_in_required() {
    let f = Fixture::new();
    let mut client = f.mcp(None);
    assert!(!listed(&client.list(), "confluence_local_search"));
    assert_eq!(
        client.call("confluence_local_page", json!({"page_id":"1"}))["isError"],
        true
    );
    assert!(!f.invalid_launch(&f.outside).status.success());
    assert!(!f.cli(&["local-page", "1"], &f.outside).status.success());
    for profile in ["missing", "other"] {
        let out = f
            .cmd()
            .args(["--profile", profile, "mcp", "--allow-local-mirror"])
            .arg(&f.root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "profile {profile} silently fell back"
        );
    }
    f.settings(false, &f.root);
    assert!(!f.invalid_launch(&f.root).status.success());
    assert!(!f.cli(&["local-page", "1"], &f.root).status.success());
    f.settings(true, Path::new("relative"));
    assert!(!f.invalid_launch(&f.root).status.success());
}

#[test]
fn exact_cli_mcp_parity_pinned_scope_and_bounded_excerpts() {
    let f = Fixture::new();
    let before = fs::read(f.root.join("page/page.md")).unwrap();
    let mut client = f.mcp(Some(&f.root));
    let names = client.list();
    assert!(listed(&names, "confluence_local_search") && listed(&names, "confluence_local_page"));
    let cli = cli_value(f.cli(&["local-search", "alpha"], &f.root), 0);
    let mcp = client.call("confluence_local_search", json!({"term":"alpha"}));
    assert_eq!(cli, mcp_value(&mcp, false));
    assert_eq!(cli["count"], 2);
    assert_eq!(cli["scope_profile"], "fixture");
    assert_eq!(cli["hits"][0]["version"], 3);
    assert_eq!(cli["hits"][0]["content_sha256"], sha(MARKDOWN));
    assert_eq!(cli["hits"][0]["dirty"], false);
    let cli = cli_value(
        f.cli(
            &["local-page", "1", "--start-line", "2", "--line-count", "1"],
            &f.root,
        ),
        0,
    );
    let mcp = client.call(
        "confluence_local_page",
        json!({"page_id":"1","start_line":2,"line_count":1}),
    );
    assert_eq!(cli, mcp_value(&mcp, false));
    assert_eq!(cli["lines"][0]["excerpt"], "alpha one");
    assert_eq!(cli["next_line"], 3);
    assert_eq!(cli["remote_checked"], false);
    assert!(cli.get("markdown").is_none());
    assert!(!cli.to_string().contains("RAW_DO_NOT_EXPOSE"));
    for args in [
        json!({"page_id":"../other/page"}),
        json!({"page_id":"1","root":f.outside}),
        json!({"page_id":"1","profile":"other"}),
        json!({"page_id":"1","line_count":101}),
        json!({"page_id":"1","start_line":0}),
    ] {
        assert_eq!(client.call("confluence_local_page", args)["isError"], true);
    }
    assert_eq!(
        client.call(
            "confluence_local_search",
            json!({"term":"alpha","limit":51})
        )["isError"],
        true
    );
    assert_eq!(
        client.call(
            "confluence_local_search",
            json!({"term":"alpha","path":f.outside})
        )["isError"],
        true
    );
    // A settings replacement cannot broaden a running MCP's pinned scope.
    f.settings(true, &f.outside);
    assert_eq!(
        client.call("confluence_local_page", json!({"page_id":"9"}))["isError"],
        true
    );
    let still = mcp_value(
        &client.call(
            "confluence_local_page",
            json!({"page_id":"1","line_count":1}),
        ),
        false,
    );
    assert_eq!(still["lines"][0]["excerpt"], "# Fixture");
    assert_eq!(fs::read(f.root.join("page/page.md")).unwrap(), before);
}

#[test]
fn changed_content_and_partial_boundaries_are_not_current_remote_evidence() {
    let f = Fixture::new();
    let body = format!("alpha {}\nsecond\n", "ç".repeat(1200));
    fs::write(f.root.join("page/page.md"), &body).unwrap();
    let mut client = f.mcp(Some(&f.root));
    let cli = cli_value(f.cli(&["local-page", "1", "--line-count", "1"], &f.root), 0);
    let mcp = mcp_value(
        &client.call(
            "confluence_local_page",
            json!({"page_id":"1","line_count":1}),
        ),
        false,
    );
    assert_eq!(cli, mcp);
    assert_eq!(cli["complete"], false);
    assert_eq!(cli["dirty"], true);
    assert_eq!(cli["content_sha256"], sha(&body));
    assert_eq!(cli["lines"][0]["excerpt_truncated"], true);
    assert!(cli["lines"][0]["excerpt"].as_str().unwrap().len() <= 1024);
    assert_eq!(cli["next_line"], 2);
    // Missing content must remain partial/failed, never clean.
    doc(&f.root.join("missing"), "2", "gone");
    fs::remove_file(f.root.join("missing/page.md")).unwrap();
    let cli = cli_value(f.cli(&["local-search", "alpha"], &f.root), 3);
    let mcp = mcp_value(
        &client.call("confluence_local_search", json!({"term":"alpha"})),
        true,
    );
    assert_eq!(cli, mcp);
    assert_eq!(cli["complete"], false);
    assert!(cli["issue_count"].as_u64().unwrap() > 0);
    assert_eq!(
        client.call("confluence_local_page", json!({"page_id":"100"}))["isError"],
        true
    );
}

#[cfg(unix)]
fn directory_link(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}
#[cfg(windows)]
fn directory_link(target: &Path, link: &Path) {
    let out = Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
#[cfg(unix)]
fn unlink_dir(link: &Path) {
    fs::remove_file(link).unwrap();
}
#[cfg(windows)]
fn unlink_dir(link: &Path) {
    fs::remove_dir(link).unwrap();
}

#[test]
#[cfg(any(unix, windows))]
fn opted_in_root_does_not_read_symlinks_junctions_or_hardlinks() {
    let f = Fixture::new();
    let mut client = f.mcp(Some(&f.root));
    let dir_link = f.root.join("escape");
    directory_link(&f.outside, &dir_link);
    let cli = cli_value(f.cli(&["local-search", "UNAPPROVED_CONTENT"], &f.root), 3);
    let mcp = mcp_value(
        &client.call(
            "confluence_local_search",
            json!({"term":"UNAPPROVED_CONTENT"}),
        ),
        true,
    );
    assert_eq!(cli, mcp);
    assert_eq!(cli["count"], 0);
    assert!(!cli.to_string().contains("UNAPPROVED_CONTENT"));
    // CLI and MCP exact ID fail closed while lookup incomplete.
    assert!(!f.cli(&["local-page", "9"], &f.root).status.success());
    assert_eq!(
        client.call("confluence_local_page", json!({"page_id":"9"}))["isError"],
        true
    );
    unlink_dir(&dir_link);
    // Replace approved Markdown with a second hardlink to a private file.
    fs::remove_file(f.root.join("page/page.md")).unwrap();
    fs::hard_link(f.outside.join("page/page.md"), f.root.join("page/page.md")).unwrap();
    let cli = cli_value(f.cli(&["local-search", "UNAPPROVED_CONTENT"], &f.root), 3);
    let mcp = mcp_value(
        &client.call(
            "confluence_local_search",
            json!({"term":"UNAPPROVED_CONTENT"}),
        ),
        true,
    );
    assert_eq!(cli, mcp);
    assert_eq!(cli["count"], 0);
    assert_eq!(
        client.call("confluence_local_page", json!({"page_id":"1"}))["isError"],
        true
    );
    // Even if the profile and launch flag both say a junction root, reject.
    let root_link = f.cwd.join("root-link");
    directory_link(&f.outside, &root_link);
    f.settings(true, &root_link);
    assert!(!f.invalid_launch(&root_link).status.success());
    unlink_dir(&root_link);
}

#[test]
#[cfg(any(unix, windows))]
fn pinned_directory_identity_rejects_same_path_replacement_and_alias() {
    let f = Fixture::new();
    let mut client = f.mcp(Some(&f.root));
    assert!(listed(&client.list(), "confluence_local_page"));
    let old = f.cwd.join("original-root");
    // Keep the original inode/handle alive while replacing its old path.
    // Windows may itself deny a rename of an open directory; in that case
    // replacement is impossible while the scope is held and the test still
    // verifies no unintended content was exposed.
    if let Err(e) = fs::rename(&f.root, &old) {
        #[cfg(windows)]
        {
            assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
            let original = mcp_value(
                &client.call(
                    "confluence_local_page",
                    json!({"page_id":"1","line_count":1}),
                ),
                false,
            );
            assert_eq!(original["lines"][0]["excerpt"], "# Fixture");
            return;
        }
        #[cfg(not(windows))]
        panic!("setup rename failed: {e}");
    }
    fs::create_dir_all(f.root.join("page")).unwrap();
    fs::write(f.root.join(".radar-mirror"), r#"{"schema":2,"sources":[]}"#).unwrap();
    doc(&f.root.join("page"), "1", "REPLACEMENT_PRIVATE");
    let out = client.call("confluence_local_page", json!({"page_id":"1"}));
    assert_eq!(out["isError"], true, "{out}");
    assert!(!out.to_string().contains("REPLACEMENT_PRIVATE"));
    assert!(out["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("kimliği değişti"));
    fs::remove_dir_all(&f.root).unwrap();
    directory_link(&f.outside, &f.root);
    let out = client.call(
        "confluence_local_search",
        json!({"term":"UNAPPROVED_CONTENT"}),
    );
    assert_eq!(out["isError"], true);
    assert!(!out.to_string().contains("UNAPPROVED_CONTENT"));
    unlink_dir(&f.root);
    // Restore the original approved directory before cleanup.
    fs::rename(old, &f.root).unwrap();
}

#[test]
fn malformed_arguments_and_new_local_startup_errors_never_echo_supplied_values() {
    const SECRET: &str = "SYNTHETIC_SENSITIVE_INPUT_DO_NOT_ECHO";
    let f = Fixture::new();
    let mut client = f.mcp(Some(&f.root));
    assert!(listed(&client.list(), "confluence_local_page"));
    // Remove the marker after startup. A valid request must fail upon root
    // validation, but malformed arguments must stop even before that read.
    fs::remove_file(f.root.join(".radar-mirror")).unwrap();
    let valid = client.call("confluence_local_page", json!({"page_id":"1"}));
    assert_eq!(valid["isError"], true);
    assert!(!valid["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("argümanları"));
    for (name, args, diagnostic) in [
        (
            "confluence_local_search",
            json!({"term":"fixture","limit":SECRET}),
            "Hata: Geçersiz yerel ayna arama argümanları (term, limit)",
        ),
        (
            "confluence_local_search",
            json!({"term":"fixture", (SECRET):SECRET}),
            "Hata: Geçersiz yerel ayna arama argümanları (term, limit)",
        ),
        (
            "confluence_local_page",
            json!({"page_id":"1","line_count":SECRET}),
            "Hata: Geçersiz yerel ayna sayfa argümanları (page_id, start_line, line_count)",
        ),
        (
            "confluence_local_page",
            json!({"page_id":"1", (SECRET):SECRET}),
            "Hata: Geçersiz yerel ayna sayfa argümanları (page_id, start_line, line_count)",
        ),
    ] {
        let result = client.call(name, args);
        assert_eq!(result["isError"], true);
        assert_eq!(result["content"][0]["text"], diagnostic);
        assert!(!result.to_string().contains(SECRET));
    }
    drop(client);

    // serde_json's wrong-type diagnostics can quote input strings; entry
    // points for new local authority must not relay raw settings failures.
    fs::write(
        f.cwd.join("settings.json"),
        json!({
            "active_profile":"fixture","profiles":{},
            "network":{"accept_invalid_certs":false,"timeout_seconds":SECRET,"bypass_proxy":true}
        })
        .to_string(),
    )
    .unwrap();
    for out in [
        f.invalid_launch(&f.root),
        f.cli(&["local-page", "1"], &f.root),
    ] {
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Yerel ajan ayarları okunamadı veya geçersiz"),
            "{stderr}"
        );
        assert!(!stderr.contains(SECRET));
        assert!(!String::from_utf8_lossy(&out.stdout).contains(SECRET));
    }
}
