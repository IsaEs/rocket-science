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
    let sections = vec![context_ref("9", 3, "UNAPPROVED_CONTENT", 1, 1)];
    let context = cli_context(&f, &sections, 3);
    assert_eq!(
        context,
        mcp_value(
            &client.call("confluence_local_context", json!({"sections":sections})),
            true
        )
    );
    assert_eq!(context["sections"][0]["status"], "catalog_incomplete");
    assert!(!context.to_string().contains("UNAPPROVED_CONTENT"));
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
    let sections = vec![context_ref("1", 3, "UNAPPROVED_CONTENT", 1, 1)];
    let context = cli_context(&f, &sections, 3);
    assert_eq!(
        context,
        mcp_value(
            &client.call("confluence_local_context", json!({"sections":sections})),
            true
        )
    );
    assert_eq!(context["sections"][0]["status"], "unreadable_content");
    assert!(!context.to_string().contains("UNAPPROVED_CONTENT"));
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
    let out = client.call(
        "confluence_local_context",
        json!({"sections":[context_ref("1",3,"REPLACEMENT_PRIVATE",1,1)]}),
    );
    assert_eq!(out["isError"], true);
    assert!(!out.to_string().contains("REPLACEMENT_PRIVATE"));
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

fn context_ref(id: &str, version: u64, body: &str, start: usize, count: usize) -> Value {
    json!({
        "page_id":id,"expected_version":version,"expected_content_sha256":sha(body),
        "start_line":start,"line_count":count
    })
}

fn cli_context(f: &Fixture, sections: &[Value], code: i32) -> Value {
    let mut args = vec!["local-context".to_owned()];
    for s in sections {
        args.push("--section".into());
        args.push(format!(
            "{}:{}:{}:{}:{}",
            s["page_id"].as_str().unwrap(),
            s["expected_version"],
            s["expected_content_sha256"].as_str().unwrap(),
            s["start_line"],
            s["line_count"]
        ));
    }
    cli_value(
        f.cli(
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            &f.root,
        ),
        code,
    )
}

#[test]
fn context_bundle_exact_local_citations_and_mentions_cli_mcp_parity() {
    let f = Fixture::new();
    let body = "# Second\nSee DEMO-42 for this behavior.\n";
    doc(&f.root.join("second"), "2", body);
    let meta_path = f.root.join("second/meta.json");
    let mut meta: Value = serde_json::from_slice(&fs::read(&meta_path).unwrap()).unwrap();
    meta["parent_id"] = json!("1");
    meta["ancestors"] = json!([{"id":"1","title":"DO_NOT_EMIT_RAW_METADATA"}]);
    fs::write(&meta_path, meta.to_string()).unwrap();
    // Hidden derived content must not contaminate the exact active page catalog.
    doc(
        &f.root.join("_wiki/derived"),
        "2",
        "UNAPPROVED_DERIVED_NOTE",
    );
    doc(&f.root.join("_stale/retired"), "9", "RETIRED_BODY");
    let refs = vec![
        context_ref("1", 3, MARKDOWN, 2, 1),
        context_ref("2", 3, body, 2, 1),
        context_ref("1", 3, MARKDOWN, 4, 1),
    ];
    let mut client = f.mcp(Some(&f.root));
    assert!(listed(&client.list(), "confluence_local_context"));
    let cli = cli_context(&f, &refs, 0);
    let mcp = mcp_value(
        &client.call("confluence_local_context", json!({"sections":refs})),
        false,
    );
    assert_eq!(cli, mcp);
    assert_eq!(cli["complete"], true);
    assert_eq!(cli["catalog_complete"], true);
    assert_eq!(
        cli["sections"][0]["citation"],
        format!("confluence-local:1@v3:sha256:{}#L2-L2", sha(MARKDOWN))
    );
    assert_eq!(cli["sections"][0]["lines"][0]["excerpt"], "alpha one");
    assert_eq!(cli["sections"][1]["provenance"]["dirty"], false);
    assert_eq!(cli["sections"][1]["provenance"]["remote_checked"], false);
    assert_eq!(cli["sections"][1]["provenance"]["derived_wiki"], false);
    assert_eq!(cli["sections"][1]["relation_claims"]["parent_page_id"], "1");
    assert_eq!(
        cli["sections"][1]["relation_claims"]["ancestor_page_ids"],
        json!(["1"])
    );
    assert_eq!(
        cli["sections"][1]["relation_claims"]["jira_mentions"],
        json!(["DEMO-42"])
    );
    assert_eq!(
        cli["sections"][1]["relation_claims"]["verified_graph"],
        false
    );
    let wire = cli.to_string();
    for hidden in [
        "RAW_DO_NOT_EXPOSE",
        "DO_NOT_EMIT_RAW_METADATA",
        "UNAPPROVED_DERIVED_NOTE",
        "RETIRED_BODY",
    ] {
        assert!(!wire.contains(hidden));
    }
    assert!(!wire.contains(&f.root.to_string_lossy().to_string()));
    assert_eq!(cli["untrusted_text"], true);
    assert_eq!(
        fs::read_to_string(f.root.join("page/page.md")).unwrap(),
        MARKDOWN
    );
    assert_eq!(
        fs::read_to_string(f.root.join("second/page.md")).unwrap(),
        body
    );
    f.settings(true, &f.outside);
    let out = client.call(
        "confluence_local_context",
        json!({"sections":[context_ref("9",3,"UNAPPROVED_CONTENT",1,1)]}),
    );
    assert_eq!(out["isError"], true);
    assert!(!out.to_string().contains("UNAPPROVED_CONTENT"));
    let old = mcp_value(
        &client.call(
            "confluence_local_context",
            json!({"sections":[context_ref("1",3,MARKDOWN,2,1)]}),
        ),
        false,
    );
    assert_eq!(old["sections"][0]["lines"][0]["excerpt"], "alpha one");
}

#[test]
fn context_stale_partial_dirty_and_restricted_sections_return_no_unreviewed_body() {
    let f = Fixture::new();
    let mut client = f.mcp(Some(&f.root));
    let original = context_ref("1", 3, MARKDOWN, 1, 2);
    let changed = "# Fixture\nNEW_UNREVIEWED_BODY\n";
    fs::write(f.root.join("page/page.md"), changed).unwrap();
    let refs = vec![original.clone()];
    let cli = cli_context(&f, &refs, 3);
    assert_eq!(
        cli,
        mcp_value(
            &client.call("confluence_local_context", json!({"sections":refs})),
            true
        )
    );
    assert_eq!(cli["sections"][0]["status"], "stale_content");
    assert_eq!(cli["sections"][0]["lines"], json!([]));
    assert!(!cli.to_string().contains("NEW_UNREVIEWED_BODY"));
    let fresh = vec![context_ref("1", 3, changed, 2, 1)];
    let cli = cli_context(&f, &fresh, 0);
    assert_eq!(cli["sections"][0]["provenance"]["dirty"], true);
    assert_eq!(cli["sections"][0]["provenance"]["mirrored_version"], 3);
    assert_eq!(
        cli["sections"][0]["lines"][0]["excerpt"],
        "NEW_UNREVIEWED_BODY"
    );
    let path = f.root.join("page/meta.json");
    let mut meta: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    meta["version"] = json!(4);
    fs::write(&path, meta.to_string()).unwrap();
    let cli = cli_context(&f, &fresh, 3);
    assert_eq!(cli["sections"][0]["status"], "stale_version");
    assert!(!cli.to_string().contains("NEW_UNREVIEWED_BODY"));
    // Credential label outside the selected section still withholds the whole page.
    let protected = "# Sensitive fixture\npassword:\n  NEVER_EMIT_CONTINUATION\nordinary text";
    doc(&f.root.join("protected"), "3", protected);
    let refs = vec![
        context_ref("1", 4, changed, 1, 1),
        context_ref("3", 3, protected, 3, 1),
    ];
    let cli = cli_context(&f, &refs, 3);
    assert_eq!(
        cli,
        mcp_value(
            &client.call("confluence_local_context", json!({"sections":refs})),
            true
        )
    );
    assert_eq!(cli["complete"], false);
    assert_eq!(cli["sections"][0]["status"], "ok");
    assert_eq!(cli["sections"][1]["status"], "restricted_content");
    assert_eq!(cli["sections"][1]["lines"], json!([]));
    assert!(!cli.to_string().contains("NEVER_EMIT_CONTINUATION"));
    assert!(cli["sections"][1]["citation"].is_string());
    let beyond = vec![context_ref("1", 4, changed, 2, 2)];
    assert_eq!(
        cli_context(&f, &beyond, 3)["sections"][0]["status"],
        "range_outside_page"
    );
}

#[test]
fn context_refuses_unknown_scope_duplicate_catalog_and_malformed_or_over_budget_refs() {
    let f = Fixture::new();
    let good = context_ref("1", 3, MARKDOWN, 1, 1);
    let mut off = f.mcp(None);
    assert!(!listed(&off.list(), "confluence_local_context"));
    assert_eq!(
        off.call("confluence_local_context", json!({"sections":[good]}))["isError"],
        true
    );
    drop(off);
    let mut client = f.mcp(Some(&f.root));
    for refs in [
        json!([]),
        json!([good, good]),
        json!([context_ref("../outside", 3, MARKDOWN, 1, 1)]),
        json!([context_ref("1", 0, MARKDOWN, 1, 1)]),
        json!([context_ref("1", 3, MARKDOWN, 0, 1)]),
        json!([context_ref("1", 3, MARKDOWN, 1, 51)]),
        json!([
            context_ref("1", 3, MARKDOWN, 1, 50),
            context_ref("1", 3, MARKDOWN, 51, 50),
            context_ref("1", 3, MARKDOWN, 101, 1)
        ]),
        json!([
            context_ref("1", 3, MARKDOWN, 1, 1),
            context_ref("1", 4, MARKDOWN, 2, 1)
        ]),
        json!([{"page_id":"1","expected_version":3,"expected_content_sha256":"abc","start_line":1,"line_count":1}]),
        json!([{"page_id":"1","expected_version":3,"expected_content_sha256":sha(MARKDOWN),"start_line":1,"line_count":1,"path":f.outside}]),
    ] {
        assert_eq!(
            client.call("confluence_local_context", json!({"sections":refs}))["isError"],
            true
        );
    }
    assert_eq!(
        client.call(
            "confluence_local_context",
            json!({"sections":[good],"root":f.outside})
        )["isError"],
        true
    );
    doc(&f.root.join("_stale/retired"), "9", "RETIRED");
    let refs = vec![context_ref("9", 3, "RETIRED", 1, 1)];
    let cli = cli_context(&f, &refs, 3);
    assert_eq!(cli["sections"][0]["status"], "not_found_active_catalog");
    assert!(!cli.to_string().contains("RETIRED"));
    doc(&f.root.join("duplicate"), "1", "OTHER_BODY");
    let cli = cli_context(&f, std::slice::from_ref(&good), 3);
    assert_eq!(
        cli,
        mcp_value(
            &client.call("confluence_local_context", json!({"sections":[good]})),
            true
        )
    );
    assert_eq!(cli["catalog_complete"], false);
    assert_eq!(cli["sections"][0]["status"], "catalog_incomplete");
    assert_eq!(cli["sections"][0]["lines"], json!([]));
    assert!(
        cli.get("issues").is_none(),
        "raw path/error diagnostics not exposed"
    );
    assert!(!cli.to_string().contains("OTHER_BODY"));
}

#[test]
fn context_output_limit_and_clipped_lines_are_explicit_partial() {
    let f = Fixture::new();
    let body = format!("{}\n", "ç".repeat(900)).repeat(100);
    doc(&f.root.join("large"), "2", &body);
    let a = context_ref("2", 3, &body, 1, 50);
    let b = context_ref("2", 3, &body, 51, 50);
    let refs = vec![a, b];
    let cli = cli_context(&f, &refs, 3);
    let mut client = f.mcp(Some(&f.root));
    assert_eq!(
        cli,
        mcp_value(
            &client.call("confluence_local_context", json!({"sections":refs})),
            true
        )
    );
    assert_eq!(cli["complete"], false);
    assert!(serde_json::to_string_pretty(&cli).unwrap().len() <= 64 * 1024);
    assert!(cli["sections"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["status"] == "excerpt_truncated" || s["status"] == "output_limit"));
    let clipped_id = format!("{} DEMO-1234567890\n", "x".repeat(1012));
    doc(&f.root.join("clipped"), "3", &clipped_id);
    let cli = cli_context(&f, &[context_ref("3", 3, &clipped_id, 1, 1)], 3);
    assert_eq!(cli["sections"][0]["status"], "excerpt_truncated");
    assert_eq!(
        cli["sections"][0]["relation_claims"]["jira_mentions"],
        json!([])
    );
    assert_eq!(
        cli["sections"][0]["relation_claims"]["jira_mentions_limited"],
        true
    );
}

fn graph_fixture(f: &Fixture, nodes: &[Value], edges: &[Value]) {
    let graph = f.root.join("_graph");
    fs::create_dir_all(&graph).unwrap();
    let lines = |vs: &[Value]| {
        vs.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    };
    fs::write(graph.join("nodes.jsonl"), lines(nodes)).unwrap();
    fs::write(graph.join("edges.jsonl"), lines(edges)).unwrap();
}

#[test]
fn derived_graph_is_opt_in_redacted_bounded_and_cli_mcp_identical() {
    let f = Fixture::new();
    let nodes = vec![
        json!({"id":"page:1","type":"page","title":"SECRET_TITLE","path":"SECRET_PATH","version":3}),
        json!({"id":"page:2","type":"page","token":"SECRET_TOKEN"}),
        json!({"id":"page:3","type":"page"}),
        json!({"id":"page:4","type":"page"}),
        json!({"id":"site:SECRET_HOST","type":"site","host":"SECRET_HOST"}),
        json!({"id":"jira:SECRET-123","type":"jira","key":"SECRET-123"}),
    ];
    let edges = vec![
        json!({"from":"page:1","to":"page:2","type":"links_to","raw":"SECRET_RAW"}),
        json!({"from":"page:3","to":"page:1","type":"parent_of"}),
        json!({"from":"page:2","to":"page:4","type":"links_to"}),
        json!({"from":"page:1","to":"site:SECRET_HOST","type":"links_site"}),
        json!({"from":"page:1","to":"jira:SECRET-123","type":"mentions_jira"}),
    ];
    graph_fixture(&f, &nodes, &edges);
    let graph = f.root.join("_graph");
    let before = ["nodes.jsonl", "edges.jsonl"].map(|n| fs::read(graph.join(n)).unwrap());
    let mut off = f.mcp(None);
    assert!(!listed(&off.list(), "confluence_local_graph_neighbors"));
    assert_eq!(
        off.call("confluence_local_graph_neighbors", json!({"page_id":"1"}))["isError"],
        true
    );
    let mut client = f.mcp(Some(&f.root));
    assert!(listed(&client.list(), "confluence_local_graph_neighbors"));
    let cli = cli_value(
        f.cli(&["local-graph-neighbors", "1", "--depth", "2"], &f.root),
        0,
    );
    let mcp = mcp_value(
        &client.call(
            "confluence_local_graph_neighbors",
            json!({"page_id":"1","depth":2}),
        ),
        false,
    );
    assert_eq!(cli, mcp);
    assert_eq!(
        cli["nodes"],
        json!([{"page_id":"1","distance":0},{"page_id":"2","distance":1},{"page_id":"3","distance":1},{"page_id":"4","distance":2}])
    );
    assert_eq!(cli["edges"].as_array().unwrap().len(), 3);
    assert_eq!(cli["cached_traversal_complete"], true);
    assert_eq!(cli["authoritative"], false);
    assert_eq!(cli["source_revision_verified"], false);
    assert!(!cli.to_string().contains("SECRET"));
    let partial = cli_value(
        f.cli(
            &["local-graph-neighbors", "1", "--depth", "2", "--limit", "2"],
            &f.root,
        ),
        3,
    );
    assert_eq!(
        partial,
        mcp_value(
            &client.call(
                "confluence_local_graph_neighbors",
                json!({"page_id":"1","depth":2,"limit":2})
            ),
            true
        )
    );
    assert_eq!(partial["truncated"], true);
    assert_eq!(partial["cached_traversal_complete"], false);
    for args in [
        json!({"page_id":"1","path":f.outside}),
        json!({"page_id":"../1"}),
        json!({"page_id":"1","depth":4}),
        json!({"page_id":"1","limit":101}),
    ] {
        assert_eq!(
            client.call("confluence_local_graph_neighbors", args)["isError"],
            true
        );
    }
    assert!(!f
        .cli(&["local-graph-neighbors", "1"], &f.outside)
        .status
        .success());
    assert_eq!(
        before,
        ["nodes.jsonl", "edges.jsonl"].map(|n| fs::read(graph.join(n)).unwrap())
    );
    assert!(!f.root.join("_wiki").exists());
    // Same version edits to a source cannot turn legacy topology into a
    // verified graph: even before and after the edit it is advisory only.
    fs::write(f.root.join("page/page.md"), "same version changed content").unwrap();
    let next = mcp_value(
        &client.call(
            "confluence_local_graph_neighbors",
            json!({"page_id":"1","depth":2}),
        ),
        false,
    );
    assert_eq!(cli, next);
    assert_eq!(next["source_revision_verified"], false);
}

#[test]
fn derived_graph_refuses_corruption_links_and_oversize_without_secret_echo() {
    let f = Fixture::new();
    let graph = f.root.join("_graph");
    let nodes = vec![
        json!({"id":"page:1","type":"page"}),
        json!({"id":"page:2","type":"page"}),
    ];
    let edges = vec![json!({"from":"page:1","to":"page:2","type":"links_to"})];
    graph_fixture(&f, &nodes, &edges);
    let mut client = f.mcp(Some(&f.root));
    let mut reject = |name: &str, bytes: &[u8]| {
        let path = graph.join(name);
        let previous = fs::read(&path).unwrap();
        fs::write(&path, bytes).unwrap();
        let result = client.call("confluence_local_graph_neighbors", json!({"page_id":"1"}));
        assert_eq!(result["isError"], true);
        assert!(!result.to_string().contains("SECRET"));
        let cli = f.cli(&["local-graph-neighbors", "1"], &f.root);
        assert!(!cli.status.success());
        assert!(!String::from_utf8_lossy(&cli.stderr).contains("SECRET"));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::write(path, previous).unwrap();
    };
    reject(
        "nodes.jsonl",
        b"{\"id\":\"page:1\",\"type\":\"page\"}\n{\"id\":\"page:1\",\"type\":\"page\"}\n",
    );
    reject(
        "edges.jsonl",
        b"{\"from\":\"page:1\",\"to\":\"page:99\",\"type\":\"links_to\"}\n",
    );
    // The last required field would have produced an otherwise valid graph;
    // ambiguous prior fields must not be silently overwritten or echoed.
    reject("nodes.jsonl", b"{\"id\":\"SECRET_FIRST\",\"id\":\"page:1\",\"type\":\"page\"}\n{\"id\":\"page:2\",\"type\":\"page\"}\n");
    reject("nodes.jsonl", b"{\"id\":\"page:1\",\"type\":\"SECRET_TYPE\",\"type\":\"page\"}\n{\"id\":\"page:2\",\"type\":\"page\"}\n");
    reject(
        "edges.jsonl",
        b"{\"from\":\"SECRET_FROM\",\"from\":\"page:1\",\"to\":\"page:2\",\"type\":\"links_to\"}\n",
    );
    reject(
        "edges.jsonl",
        b"{\"from\":\"page:1\",\"to\":\"SECRET_TO\",\"to\":\"page:2\",\"type\":\"links_to\"}\n",
    );
    reject(
        "edges.jsonl",
        b"{\"from\":\"page:1\",\"to\":\"page:2\",\"type\":\"SECRET_TYPE\",\"type\":\"links_to\"}\n",
    );
    reject("edges.jsonl", b"SECRET_MALFORMED");
    reject("edges.jsonl", &vec![b'x'; 8 * 1024 * 1024 + 1]);
    let edge_path = graph.join("edges.jsonl");
    let outside = f.outside.join("secret.jsonl");
    fs::write(&outside, b"SECRET_OUTSIDE").unwrap();
    fs::remove_file(&edge_path).unwrap();
    fs::hard_link(&outside, &edge_path).unwrap();
    assert_eq!(
        client.call("confluence_local_graph_neighbors", json!({"page_id":"1"}))["isError"],
        true
    );
    assert_eq!(fs::read(&outside).unwrap(), b"SECRET_OUTSIDE");
    #[cfg(unix)]
    {
        fs::remove_file(&edge_path).unwrap();
        std::os::unix::fs::symlink(&outside, &edge_path).unwrap();
        assert_eq!(
            client.call("confluence_local_graph_neighbors", json!({"page_id":"1"}))["isError"],
            true
        );
    }
}

fn wiki_note(f: &Fixture, name: &str, refs: &str) -> PathBuf {
    let root = f.root.join("_wiki/concepts");
    fs::create_dir_all(&root).unwrap();
    let path = root.join(name);
    fs::write(
        &path,
        format!(
            "---\ntitle: SECRET_TITLE\n{refs}\nstatus: reviewed\n---\nSECRET_BODY private data\n"
        ),
    )
    .unwrap();
    path
}
fn wiki_row<'a>(value: &'a Value, name: &str) -> &'a Value {
    let note_ref = sha(&format!("concepts/{name}"));
    value["notes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["note_ref"] == note_ref)
        .unwrap()
}

#[test]
fn derived_wiki_provenance_requires_hash_and_never_claims_authority() {
    let f = Fixture::new();
    let mut off = f.mcp(None);
    assert!(!listed(&off.list(), "confluence_local_wiki_provenance"));
    assert_eq!(
        off.call("confluence_local_wiki_provenance", json!({}))["isError"],
        true
    );
    let mut client = f.mcp(Some(&f.root));
    assert!(listed(&client.list(), "confluence_local_wiki_provenance"));
    let missing = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 3);
    assert_eq!(
        missing,
        mcp_value(
            &client.call("confluence_local_wiki_provenance", json!({})),
            true
        )
    );
    assert_eq!(missing["status"], "wiki_missing");
    assert!(!f.root.join("_wiki").exists());
    let hash = sha(MARKDOWN);
    let note = wiki_note(
        &f,
        "SECRET_NOTE.md",
        &format!("sources:\n  - page:1@3#{hash}"),
    );
    let before = fs::read(&note).unwrap();
    let exact = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 0);
    assert_eq!(
        exact,
        mcp_value(
            &client.call("confluence_local_wiki_provenance", json!({})),
            false
        )
    );
    assert_eq!(exact["authoritative"], false);
    assert_eq!(exact["remote_checked"], false);
    assert_eq!(exact["source_generation_verified"], false);
    assert_eq!(exact["all_recorded_sources_match_local_observation"], true);
    assert_eq!(
        wiki_row(&exact, "SECRET_NOTE.md")["status"],
        "matches_local_observation"
    );
    assert_eq!(
        wiki_row(&exact, "SECRET_NOTE.md")["sources"][0]["local_dirty"],
        false
    );
    assert!(!exact.to_string().contains("SECRET"));
    assert!(!exact.to_string().contains(&hash));
    assert_eq!(fs::read(&note).unwrap(), before);
    let legacy = wiki_note(&f, "legacy.md", "sources:\n  - page:1@3");
    let old = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 3);
    assert_eq!(
        old,
        mcp_value(
            &client.call("confluence_local_wiki_provenance", json!({})),
            true
        )
    );
    assert_eq!(wiki_row(&old, "legacy.md")["status"], "unknown");
    assert_eq!(
        wiki_row(&old, "legacy.md")["sources"][0]["status"],
        "source_hash_missing"
    );
    // Same-version source edits must not be misreported as fresh.
    let changed = "same mirrored version, modified source";
    let changed_hash = sha(changed);
    fs::write(f.root.join("page/page.md"), changed).unwrap();
    wiki_note(
        &f,
        "current-local.md",
        &format!("sources: [page:1@3#{changed_hash}]"),
    );
    let stale = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 3);
    assert_eq!(
        stale,
        mcp_value(
            &client.call("confluence_local_wiki_provenance", json!({})),
            true
        )
    );
    assert_eq!(wiki_row(&stale, "SECRET_NOTE.md")["status"], "stale");
    assert_eq!(
        wiki_row(&stale, "SECRET_NOTE.md")["sources"][0]["status"],
        "stale_content"
    );
    assert_eq!(
        wiki_row(&stale, "current-local.md")["status"],
        "matches_local_observation"
    );
    assert_eq!(
        wiki_row(&stale, "current-local.md")["sources"][0]["local_dirty"],
        true
    );
    assert!(!stale.to_string().contains(&changed_hash));
    let meta = f.root.join("page/meta.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
    data["version"] = json!(4);
    fs::write(&meta, data.to_string()).unwrap();
    wiki_note(&f, "ahead.md", &format!("sources: [page:1@5#{hash}]"));
    wiki_note(
        &f,
        "missing.md",
        "sources: [page:999999999999999999999999@3]",
    );
    let version = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 3);
    assert_eq!(
        wiki_row(&version, "SECRET_NOTE.md")["sources"][0]["status"],
        "stale_version"
    );
    assert_eq!(
        wiki_row(&version, "ahead.md")["sources"][0]["status"],
        "source_version_ahead"
    );
    assert_eq!(
        wiki_row(&version, "missing.md")["sources"][0]["status"],
        "source_missing"
    );
    assert!(wiki_row(&version, "missing.md")["sources"][0]["page_id"].is_null());
    assert!(!version.to_string().contains("999999999999999999999999"));
    assert_eq!(fs::read(&note).unwrap(), before);
    assert!(fs::read_to_string(&legacy).unwrap().contains("page:1@3"));
    assert!(!f.root.join("_graph").exists());
    assert!(!f
        .cli(&["local-wiki-provenance"], &f.outside)
        .status
        .success());
    assert_eq!(
        client.call(
            "confluence_local_wiki_provenance",
            json!({"path":f.outside})
        )["isError"],
        true
    );
}

#[test]
fn derived_wiki_ambiguous_catalog_and_malformed_refs_fail_closed() {
    let f = Fixture::new();
    let hash = sha(MARKDOWN);
    wiki_note(
        &f,
        "duplicate.md",
        &format!("sources: [page:1@3#{hash}, page:1@3]"),
    );
    wiki_note(&f, "malformed.md", "sources: [page:1@3#SECRET_BAD_HASH]");
    wiki_note(&f, "unknown.md", "sources: [page:1@3]\n  - page:1@3");
    wiki_note(
        &f,
        "quoted-key.md",
        &format!("sources: [page:1@3#{hash}]\n\"sources\": [page:1@3]"),
    );
    wiki_note(
        &f,
        "merge-key.md",
        &format!("sources: [page:1@3#{hash}]\n<<: *SECRET_ALIAS"),
    );
    wiki_note(
        &f,
        "duplicate-key.md",
        &format!("sources: [page:1@3#{hash}]\nsources: [page:1@3]"),
    );
    let good = wiki_note(&f, "good.md", &format!("sources:\n  - page:1@3#{hash}"));
    let before = fs::read(&good).unwrap();
    let mut client = f.mcp(Some(&f.root));
    let partial = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 3);
    assert_eq!(
        partial,
        mcp_value(
            &client.call("confluence_local_wiki_provenance", json!({})),
            true
        )
    );
    assert_eq!(
        wiki_row(&partial, "duplicate.md")["reason"],
        "duplicate_source"
    );
    assert_eq!(
        wiki_row(&partial, "malformed.md")["reason"],
        "invalid_source_reference"
    );
    assert_eq!(
        wiki_row(&partial, "unknown.md")["reason"],
        "invalid_source_list"
    );
    for name in ["quoted-key.md", "merge-key.md"] {
        assert_eq!(
            wiki_row(&partial, name)["reason"],
            "unsupported_frontmatter"
        );
    }
    assert_eq!(
        wiki_row(&partial, "duplicate-key.md")["reason"],
        "ambiguous_sources_field"
    );
    assert_eq!(
        wiki_row(&partial, "good.md")["status"],
        "matches_local_observation"
    );
    assert!(!partial.to_string().contains("SECRET"));
    doc(&f.root.join("duplicate-page"), "1", MARKDOWN);
    let ambiguous = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 3);
    assert_eq!(
        ambiguous,
        mcp_value(
            &client.call("confluence_local_wiki_provenance", json!({})),
            true
        )
    );
    assert_eq!(ambiguous["catalog_complete"], false);
    assert_eq!(ambiguous["status"], "catalog_incomplete");
    assert_eq!(ambiguous["notes"], json!([]));
    assert_eq!(fs::read(&good).unwrap(), before);
}

#[test]
fn derived_wiki_links_and_note_limits_never_expose_outside_data() {
    let f = Fixture::new();
    let hash = sha(MARKDOWN);
    let note = wiki_note(&f, "valid.md", &format!("sources: [page:1@3#{hash}]"));
    let before = fs::read(&note).unwrap();
    let outside = f.outside.join("secret.md");
    fs::write(&outside, b"SECRET_OUTSIDE").unwrap();
    let linked = note.with_file_name("hardlink.md");
    fs::hard_link(&outside, &linked).unwrap();
    let mut client = f.mcp(Some(&f.root));
    let rejected = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 3);
    assert_eq!(
        rejected,
        mcp_value(
            &client.call("confluence_local_wiki_provenance", json!({})),
            true
        )
    );
    assert_eq!(
        wiki_row(&rejected, "hardlink.md")["reason"],
        "note_unreadable"
    );
    assert!(!rejected.to_string().contains("SECRET"));
    assert_eq!(fs::read(&outside).unwrap(), b"SECRET_OUTSIDE");
    fs::remove_file(&linked).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&f.outside, &linked).unwrap();
        let rejected = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 3);
        assert_eq!(rejected["wiki_scan_complete"], false);
        assert_eq!(rejected["notes"], json!([]));
        fs::remove_file(&linked).unwrap();
    }
    let markdown = f.root.join("page/page.md");
    fs::remove_file(&markdown).unwrap();
    fs::hard_link(&outside, &markdown).unwrap();
    let unavailable = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 3);
    assert_eq!(
        wiki_row(&unavailable, "valid.md")["sources"][0]["status"],
        "source_unreadable"
    );
    assert!(!unavailable.to_string().contains("SECRET"));
    fs::remove_file(&markdown).unwrap();
    fs::write(&markdown, MARKDOWN).unwrap();
    for i in 0..128 {
        wiki_note(&f, &format!("note-{i}.md"), "sources: [page:1@3]");
    }
    let limited = cli_value(f.cli(&["local-wiki-provenance"], &f.root), 3);
    assert_eq!(
        limited,
        mcp_value(
            &client.call("confluence_local_wiki_provenance", json!({})),
            true
        )
    );
    assert_eq!(limited["status"], "wiki_note_limit");
    assert_eq!(limited["notes"], json!([]));
    assert_eq!(fs::read(&note).unwrap(), before);
    assert_eq!(fs::read(&outside).unwrap(), b"SECRET_OUTSIDE");
}

#[test]
fn combined_opt_in_inventory_lists_exactly_six_unique_local_read_tools() {
    use std::collections::BTreeSet;
    let f = Fixture::new();
    let expected = BTreeSet::from([
        "confluence_local_search",
        "confluence_local_page",
        "confluence_local_context",
        "confluence_local_graph_neighbors",
        "confluence_local_wiki_provenance",
        "confluence_local_bundle_readiness",
    ]);
    let mut off = f.mcp(None);
    let off_list = off.list();
    assert!(!off_list.as_array().unwrap().iter().any(|row| row["name"]
        .as_str()
        .is_some_and(|name| name.starts_with("confluence_local_"))));
    let mut on = f.mcp(Some(&f.root));
    let on_list = on.list();
    let names: Vec<_> = on_list
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names.iter().copied().collect::<BTreeSet<_>>().len(),
        names.len()
    );
    let local: BTreeSet<_> = names
        .iter()
        .copied()
        .filter(|name| name.starts_with("confluence_local_"))
        .collect();
    assert_eq!(local, expected);
    let caps = cli_value(
        f.cmd()
            .args(["--json", "--no-daemon", "capabilities"])
            .output()
            .unwrap(),
        0,
    );
    let optional = caps["mcp_optional_tools"].as_array().unwrap();
    assert_eq!(optional.len(), expected.len() + 1);
    assert!(optional.iter().all(|row| row["access"] == "read"
        && row["requires_local_mirror"] == true
        && row["local_write"] == false
        && row["remote_write"] == false));
    let local_capabilities: Vec<_> = optional
        .iter()
        .filter(|row| row["scope"] == "local_mirror")
        .collect();
    assert_eq!(local_capabilities.len(), expected.len());
    assert!(local_capabilities
        .iter()
        .all(|row| row["requires_remote_endpoint"] == false && row["remote_read"] == false));
    assert_eq!(
        local_capabilities
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect::<BTreeSet<_>>(),
        expected
    );
    let preview: Vec<_> = optional
        .iter()
        .filter(|row| row["scope"] == "local_mirror_remote_preview")
        .collect();
    assert_eq!(preview.len(), 1);
    assert_eq!(preview[0]["name"], "confluence_mirror_sync_preview");
    assert_eq!(preview[0]["requires_remote_endpoint"], true);
    assert_eq!(preview[0]["remote_read"], true);
    assert!(!names.contains(&"confluence_mirror_sync_preview"));
    assert!(!off_list
        .to_string()
        .contains("confluence_mirror_sync_preview"));
    assert!(!f.root.join("_graph").exists());
    assert!(!f.root.join("_wiki").exists());
}

const BUNDLE_TOOL: &str = "confluence_local_bundle_readiness";
const BUNDLE_RAW: &str = "<p>SECRET_BUNDLE</p>";
fn bundle_page(path: &Path, id: &str, title: &str, ancestors: Value) {
    fs::create_dir_all(path).unwrap();
    let md = format!(
        "---\nid: {id}\ntitle: \"{title}\"\nversion: 3\nspace: DEMO\n---\n\nSECRET_BUNDLE\n"
    );
    fs::write(path.join("page.md"), &md).unwrap();
    fs::write(path.join("raw.xhtml"), BUNDLE_RAW).unwrap();
    fs::write(path.join("raw-blocks.json"), "{}\n").unwrap();
    fs::write(path.join("outline.md"), "# Anahat\n\n").unwrap();
    fs::write(
        path.join("meta.json"),
        json!({
            "id":id,"title":title,"space":"DEMO","version":3,
            "parent_id":ancestors.as_array().unwrap().last().map(|a| a["id"].clone()),
            "ancestors":ancestors,"pulled_at":0,"contentHash":sha(&md),
            "baselineHash":sha(BUNDLE_RAW),"renderVersion":1,"raw_blocks":0
        })
        .to_string(),
    )
    .unwrap();
}
fn bundle_fixture(f: &Fixture) -> PathBuf {
    let page = f.root.join("page");
    bundle_page(&page, "1", "SECRET_TITLE", json!([]));
    fs::write(f.root.join(".radar-mirror"), json!({
        "schema":2,"sources":[{"root_page_id":"1","root_title":"SECRET_TITLE","dir_name":"page"}]
    }).to_string()).unwrap();
    page
}
fn bundle_call(
    f: &Fixture,
    mcp: &mut Client,
    id: &str,
    expected: Option<&str>,
    outcome: &str,
    ok: bool,
) -> Value {
    let mut cli = vec!["local-bundle-readiness", id];
    let mut args = json!({"page_id":id});
    if let Some(expected) = expected {
        cli.extend(["--expected-revision", expected]);
        args["expected_revision"] = json!(expected);
    }
    let report = cli_value(f.cli(&cli, &f.root), if ok { 0 } else { 3 });
    assert_eq!(report, mcp_value(&mcp.call(BUNDLE_TOOL, args), !ok));
    assert_eq!(report["complete"], ok);
    assert_eq!(report["outcome"], outcome);
    assert_eq!(report["origin_verified"], false);
    assert_eq!(report["managed_generation_verified"], false);
    assert_eq!(report["checkout_state"], "unknown");
    assert_eq!(report["remote_checked"], false);
    assert_eq!(report["apply_available"], false);
    assert_eq!(report["write_allowed"], false);
    let text = report.to_string();
    for secret in [
        "SECRET_BUNDLE",
        "SECRET_TITLE",
        "UNAPPROVED_CONTENT",
        "ROOT_TOKEN",
        "raw.xhtml",
        ".radar-mirror",
    ] {
        assert!(!text.contains(secret), "unexpected output: {text}");
    }
    if !ok {
        assert!(report["local"].is_null());
    }
    report
}

#[test]
fn bundle_readiness_actual_cli_mcp_recheck_dirty_and_no_mutation() {
    let f = Fixture::new();
    let page = bundle_fixture(&f);
    let files = [
        "meta.json",
        "page.md",
        "raw.xhtml",
        "raw-blocks.json",
        "outline.md",
    ];
    let bytes = files.map(|name| fs::read(page.join(name)).unwrap());
    let marker = fs::read(f.root.join(".radar-mirror")).unwrap();
    let mut off = f.mcp(None);
    assert!(!listed(&off.list(), BUNDLE_TOOL));
    assert_eq!(
        off.call(BUNDLE_TOOL, json!({"page_id":"1"}))["isError"],
        true
    );
    let mut mcp = f.mcp(Some(&f.root));
    assert!(listed(&mcp.list(), BUNDLE_TOOL));
    let clean = bundle_call(&f, &mut mcp, "1", None, "clean_bundle_observed", true);
    assert_eq!(clean["local"]["dirty"], false);
    assert_eq!(clean["local"]["source_membership_observed"], true);
    assert_eq!(clean["local"]["all_five_files_observed"], true);
    assert_eq!(clean["local"]["derived_files_match_baseline"], true);
    let revision = clean["local"]["revision"].as_str().unwrap();
    assert_eq!(revision.len(), 64);
    assert_eq!(
        bundle_call(
            &f,
            &mut mcp,
            "1",
            Some(revision),
            "clean_bundle_observed",
            true
        ),
        clean
    );
    for (name, expected) in files.iter().zip(&bytes) {
        assert_eq!(fs::read(page.join(name)).unwrap(), *expected);
    }
    assert_eq!(fs::read(f.root.join(".radar-mirror")).unwrap(), marker);
    fs::write(page.join("page.md"), "SECRET_LOCAL_EDIT").unwrap();
    let dirty = bundle_call(&f, &mut mcp, "1", None, "local_dirty", true);
    assert_eq!(dirty["local"]["dirty"], true);
    assert!(!dirty.to_string().contains("SECRET_LOCAL_EDIT"));
    assert_ne!(dirty["local"]["revision"], revision);
    bundle_call(
        &f,
        &mut mcp,
        "1",
        Some(revision),
        "revision_mismatch",
        false,
    );
    assert_eq!(
        fs::read_to_string(page.join("page.md")).unwrap(),
        "SECRET_LOCAL_EDIT"
    );
    for (name, expected) in files
        .iter()
        .zip(&bytes)
        .filter(|(name, _)| **name != "page.md")
    {
        assert_eq!(fs::read(page.join(name)).unwrap(), *expected);
    }
    assert!(!f.root.join("_graph").exists());
    assert!(!f.root.join("_wiki").exists());
    for args in [
        json!({"page_id":"0"}),
        json!({"page_id":"01"}),
        json!({"page_id":"../outside"}),
        json!({"page_id":"1","path":"../other"}),
        json!({"page_id":"1","expected_revision":null}),
        json!({"page_id":"1","expected_revision":"not-a-sha"}),
    ] {
        assert_eq!(mcp.call(BUNDLE_TOOL, args)["isError"], true);
    }
    assert!(!f
        .cli(&["local-bundle-readiness", "1"], &f.outside)
        .status
        .success());
}

#[test]
fn bundle_readiness_actual_cli_mcp_source_lineage_and_derived_negatives() {
    let f = Fixture::new();
    let parent = bundle_fixture(&f);
    let child = parent.join("child");
    bundle_page(
        &child,
        "2",
        "SECRET_CHILD",
        json!([{"id":"1","title":"SECRET_TITLE"}]),
    );
    let mut mcp = f.mcp(Some(&f.root));
    let child_clean = bundle_call(&f, &mut mcp, "2", None, "clean_bundle_observed", true);
    assert_eq!(child_clean["local"]["dirty"], false);
    assert!(!child_clean.to_string().contains("SECRET_CHILD"));
    let saved_marker = fs::read(f.root.join(".radar-mirror")).unwrap();
    let saved_meta = fs::read(child.join("meta.json")).unwrap();
    let mut meta: Value = serde_json::from_slice(&saved_meta).unwrap();
    meta["ancestors"][0]["title"] = json!("wrong title");
    fs::write(child.join("meta.json"), meta.to_string()).unwrap();
    bundle_call(
        &f,
        &mut mcp,
        "2",
        None,
        "source_membership_unverified",
        false,
    );
    fs::write(child.join("meta.json"), &saved_meta).unwrap();
    // Both source roots appear in this page's ancestry: never choose one.
    fs::write(
        f.root.join(".radar-mirror"),
        json!({"schema":2,"sources":[
            {"root_page_id":"1","root_title":"SECRET_TITLE","dir_name":"page"},
            {"root_page_id":"2","root_title":"SECRET_CHILD","dir_name":"child"}
        ]})
        .to_string(),
    )
    .unwrap();
    bundle_call(
        &f,
        &mut mcp,
        "2",
        None,
        "source_membership_unverified",
        false,
    );
    fs::write(
        f.root.join(".radar-mirror"),
        json!({"schema":2,"sources":[
            {"root_page_id":"1","root_title":"SECRET_TITLE","dir_name":"../other"}
        ]})
        .to_string(),
    )
    .unwrap();
    bundle_call(
        &f,
        &mut mcp,
        "2",
        None,
        "source_membership_unverified",
        false,
    );
    fs::write(
        f.root.join(".radar-mirror"),
        json!({"schema":2,"sources":[
            ["1","SECRET_TITLE","page"]
        ]})
        .to_string(),
    )
    .unwrap();
    bundle_call(
        &f,
        &mut mcp,
        "2",
        None,
        "source_membership_unverified",
        false,
    );
    fs::write(f.root.join(".radar-mirror"), &saved_marker).unwrap();
    fs::write(
        child.join("meta.json"),
        format!(
            "{{\"version\":3,{}",
            String::from_utf8_lossy(&saved_meta).trim_start_matches('{')
        ),
    )
    .unwrap();
    bundle_call(&f, &mut mcp, "2", None, "local_incomplete", false);
    fs::write(child.join("meta.json"), &saved_meta).unwrap();
    fs::write(child.join("raw-blocks.json"), "{\"R1\":\"SECRET_BAD\"}\n").unwrap();
    let altered = fs::read(child.join("raw-blocks.json")).unwrap();
    bundle_call(&f, &mut mcp, "2", None, "derived_files_mismatch", false);
    assert_eq!(fs::read(child.join("raw-blocks.json")).unwrap(), altered);
    fs::write(child.join("raw-blocks.json"), "{}\n").unwrap();
    fs::remove_file(child.join("outline.md")).unwrap();
    bundle_call(&f, &mut mcp, "2", None, "derived_files_unavailable", false);
    fs::write(child.join("outline.md"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    bundle_call(&f, &mut mcp, "2", None, "derived_files_unavailable", false);
    fs::write(child.join("outline.md"), "# Anahat\n\n").unwrap();
    // A hard link anywhere in the selected five files is not a normal local object.
    fs::remove_file(child.join("outline.md")).unwrap();
    let outside = f.outside.join("outline.md");
    fs::write(&outside, "# Anahat\n\n").unwrap();
    fs::hard_link(&outside, child.join("outline.md")).unwrap();
    bundle_call(&f, &mut mcp, "2", None, "derived_files_unavailable", false);
    assert_eq!(fs::read_to_string(&outside).unwrap(), "# Anahat\n\n");
    fs::remove_file(child.join("outline.md")).unwrap();
    fs::write(child.join("outline.md"), "# Anahat\n\n").unwrap();
    // A retirement note in the active catalog is contradictory even
    // if all selected page bytes match; a note-only orphan is also unknown.
    let orphan = f.root.join("retired-note-only");
    fs::create_dir(&orphan).unwrap();
    fs::create_dir_all(f.root.join("_stale")).unwrap();
    for dir in [&child, &orphan, &f.root, &f.root.join("_stale")] {
        let note = dir.join("stale.json");
        fs::write(&note, r#"{"reason":"synthetic retired"}"#).unwrap();
        bundle_call(&f, &mut mcp, "2", None, "local_incomplete", false);
        assert_eq!(
            fs::read_to_string(&note).unwrap(),
            r#"{"reason":"synthetic retired"}"#
        );
        fs::remove_file(note).unwrap();
    }
    fs::remove_dir(&orphan).unwrap();
    // Partial unrelated legacy files are uncertainty, not a clean catalog.
    for path in [f.root.join("incomplete"), f.root.join("_stale/incomplete")] {
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("raw.xhtml"), "incomplete").unwrap();
        bundle_call(&f, &mut mcp, "2", None, "local_incomplete", false);
        fs::remove_dir_all(&path).unwrap();
    }
    let stale = f.root.join("_stale/child");
    bundle_page(
        &stale,
        "2",
        "SECRET_CHILD",
        json!([{"id":"1","title":"SECRET_TITLE"}]),
    );
    bundle_call(&f, &mut mcp, "2", None, "local_ambiguous", false);
    fs::remove_dir_all(&child).unwrap();
    bundle_call(&f, &mut mcp, "2", None, "local_stale", false);
    bundle_call(&f, &mut mcp, "999", None, "local_missing", false);
}
