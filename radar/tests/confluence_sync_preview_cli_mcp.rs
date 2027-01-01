//! Actual CLI/STDIO MCP with synthetic files and loopback GET-only endpoint.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

const RAW: &str = "<p>SECRET_BASELINE</p>";
const MD: &str =
    "---\nid: 1\ntitle: \"SECRET_TITLE\"\nversion: 3\nspace: DEMO\n---\n\nSECRET_BASELINE\n";
const TOOL: &str = "confluence_mirror_sync_preview";
fn sha(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
fn doc(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::write(path.join("page.md"), MD).unwrap();
    fs::write(path.join("raw.xhtml"), RAW).unwrap();
    fs::write(path.join("meta.json"), json!({"id":"1","title":"SECRET_TITLE","space":"DEMO","version":3,"parent_id":null,"ancestors":[],"pulled_at":0,"contentHash":sha(MD),"baselineHash":sha(RAW),"renderVersion":1,"raw_blocks":0}).to_string()).unwrap();
}
fn remote(version: u64, raw: &str) -> Value {
    json!({"id":"1","title":"SECRET_TITLE","type":"page","status":"current","version":{"number":version},"space":{"key":"DEMO"},"ancestors":[],"body":{"storage":{"representation":"storage","value":raw}}})
}
type Reply = (u16, String, Vec<u8>);
fn ok(value: Value) -> Reply {
    (200, String::new(), value.to_string().into_bytes())
}
struct Server {
    endpoint: String,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    accepted: Arc<AtomicUsize>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn new(replies: Vec<Reply>, mutate: Option<PathBuf>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let accepted = Arc::new(AtomicUsize::new(0));
        let connections = accepted.clone();
        let thread = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // Accepted sockets may inherit nonblocking listener state
                        // (notably BSD/Windows). A read timeout does not reset it.
                        // Wait for the complete request rather than failing on a
                        // transient WouldBlock before the client sends bytes.
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(3)))
                            .unwrap();
                        connections.fetch_add(1, Ordering::Release);
                        let first = request_line(&mut stream);
                        let i = {
                            let mut s = seen.lock().unwrap();
                            s.push(first);
                            s.len() - 1
                        };
                        if i == 0 {
                            if let Some(path) = &mutate {
                                fs::write(path, "changed while remote checked").unwrap();
                            }
                        }
                        let fallback = (500, String::new(), Vec::new());
                        let (code, extra, body) = replies
                            .get(i)
                            .or_else(|| replies.last())
                            .unwrap_or(&fallback);
                        let header = format!("HTTP/1.1 {code} Status\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}\r\n", body.len());
                        let _ = stream
                            .write_all(header.as_bytes())
                            .and_then(|_| stream.write_all(body));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(3))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        });
        Self {
            endpoint,
            requests,
            stop,
            accepted,
            thread: Some(thread),
        }
    }
    fn count(&self) -> usize {
        let requests = self.requests.lock().unwrap();
        for request in requests.iter() {
            assert!(
                request.starts_with("GET /rest/api/content/1?expand="),
                "unexpected request path or method"
            );
        }
        requests.len()
    }
}
fn request_line(s: &mut TcpStream) -> String {
    let mut reader = BufReader::new(s);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
    }
    first
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let joined = self.thread.take().unwrap().join();
        // If an evidence assertion already failed, preserve its diagnostic
        // instead of aborting the entire harness with a second panic in Drop.
        // A fixture panic during normal completion is still a test failure.
        if !thread::panicking() {
            joined.expect("loopback preview fixture server failed");
        }
    }
}
struct Fixture {
    _tmp: tempfile::TempDir,
    cwd: PathBuf,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("client");
        let root = tmp.path().join("mirror");
        fs::create_dir_all(&cwd).unwrap();
        doc(&root.join("page"));
        fs::write(root.join(".radar-mirror"), r#"{"schema":2,"sources":[]}"#).unwrap();
        Self {
            _tmp: tmp,
            cwd,
            root,
        }
    }
    fn settings(&self, endpoint: &str) {
        fs::write(self.cwd.join("settings.json"), json!({"active_profile":"fixture","profiles":{"fixture":{"confluence_local":{"enabled":true,"root":self.root},"confluence":{"url":endpoint,"token":"SECRET_TOKEN"}}},"network":{"accept_invalid_certs":false,"timeout_seconds":3,"bypass_proxy":true},"cache":{"enabled":true}}).to_string()).unwrap();
    }
    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_radar"));
        c.current_dir(&self.cwd).env_clear();
        for key in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "TMP",
            "TEMP",
        ] {
            c.env(key, &self.cwd);
        }
        for key in ["SystemRoot", "WINDIR", "COMSPEC"] {
            if let Some(v) = std::env::var_os(key) {
                c.env(key, v);
            }
        }
        c
    }
    fn cli(&self, endpoint: &str) -> Output {
        let output = self
            .cmd()
            .args([
                "--json",
                "--no-daemon",
                "confluence",
                "sync-preview",
                "1",
                "--confirm-root",
            ])
            .arg(&self.root)
            .arg("--confirm-endpoint")
            .arg(endpoint)
            .output()
            .unwrap();
        assert!(!self.cwd.join("radar/cache.redb").exists());
        output
    }
    fn mcp(&self, endpoint: Option<&str>, requests: &[Value]) -> Vec<Value> {
        let mut cmd = self.cmd();
        cmd.arg("mcp").arg("--allow-local-mirror").arg(&self.root);
        if let Some(endpoint) = endpoint {
            cmd.arg("--allow-mirror-remote-preview").arg(endpoint);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let mut input = child.stdin.take().unwrap();
            for r in requests {
                writeln!(input, "{r}").unwrap();
            }
        }
        let o = child.wait_with_output().unwrap();
        assert!(o.status.success(), "{:?}", o.status);
        redact(&o);
        assert!(!self.cwd.join("radar/cache.redb").exists());
        String::from_utf8(o.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}
fn redact(o: &Output) {
    for bytes in [&o.stdout, &o.stderr] {
        let text = String::from_utf8_lossy(bytes);
        assert!(!text.contains("SECRET_"), "leaked fixture content");
    }
}
fn evidence(o: Output, expected: &str, complete: bool) -> Value {
    redact(&o);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| {
        panic!(
            "invalid result: {:?} {:?}",
            o.status,
            String::from_utf8_lossy(&o.stderr)
        )
    });
    assert_eq!(v["outcome"], expected, "{v}");
    assert_eq!(v["complete"], complete);
    assert_eq!(v["origin_verified"], false);
    assert_eq!(v["apply_available"], false);
    assert_eq!(v["write_allowed"], false);
    assert_eq!(o.status.success(), complete);
    v
}
#[test]
fn compare_exact_and_dirty_even_at_same_version() {
    for (edit, remote_v, remote_raw, expected) in [
        (false, 3, RAW, "matching_observation"),
        (true, 3, RAW, "local_dirty"),
        (false, 4, RAW, "remote_ahead_review"),
        (true, 4, RAW, "both_changed"),
        (false, 3, "<p>SECRET_OTHER</p>", "same_version_drift"),
        (false, 2, RAW, "remote_version_regressed"),
    ] {
        eprintln!("compare case: {expected}");
        let f = Fixture::new();
        let s = Server::new(vec![ok(remote(remote_v, remote_raw))], None);
        f.settings(&s.endpoint);
        if edit {
            fs::write(f.root.join("page/page.md"), "SECRET_EDIT").unwrap();
        }
        let before = fs::read(f.root.join("page/page.md")).unwrap();
        let v = evidence(f.cli(&s.endpoint), expected, true);
        assert_eq!(v["local"]["dirty"], edit);
        assert_eq!(v["remote"]["version"], remote_v);
        assert_eq!(s.count(), 2);
        assert_eq!(fs::read(f.root.join("page/page.md")).unwrap(), before);
    }
}
#[test]
fn fail_closed_on_remote_failure_or_drift() {
    let mut moved = remote(3, RAW);
    moved["ancestors"] = json!([{"id":"2","title":"SECRET_PARENT"}]);
    let mut wrong = remote(3, RAW);
    wrong["id"] = json!("2");
    let mut incomplete = remote(3, RAW);
    incomplete["body"] = Value::Null;
    let mut stale = remote(3, RAW);
    stale["status"] = json!("trashed");
    let cases = vec![
        (vec![ok(moved)], "remote_location_changed", true, 2),
        (
            vec![(404, String::new(), vec![])],
            "remote_not_found_unconfirmed",
            false,
            1,
        ),
        (
            vec![(403, String::new(), vec![])],
            "remote_access_denied",
            false,
            1,
        ),
        (
            vec![(206, String::new(), vec![])],
            "remote_partial",
            false,
            1,
        ),
        (
            vec![(200, "Content-Range: bytes 0-2/4\r\n".into(), vec![])],
            "remote_partial",
            false,
            1,
        ),
        (vec![ok(incomplete)], "remote_partial", false, 1),
        (
            vec![(
                200,
                "Age: 8\r\n".into(),
                remote(3, RAW).to_string().into_bytes(),
            )],
            "remote_stale_response",
            false,
            1,
        ),
        (
            vec![(
                200,
                "Link: <other>; rel=next\r\n".into(),
                remote(3, RAW).to_string().into_bytes(),
            )],
            "remote_partial",
            false,
            1,
        ),
        (vec![ok(wrong)], "remote_identity_mismatch", false, 1),
        (vec![ok(stale)], "remote_not_current", false, 1),
        (
            vec![(200, String::new(), vec![255])],
            "remote_partial",
            false,
            1,
        ),
        (
            vec![(200, String::new(), vec![b' '; 2 * 1024 * 1024 + 1])],
            "remote_partial",
            false,
            1,
        ),
        (
            vec![(
                200,
                String::new(),
                remote(3, RAW)
                    .to_string()
                    .replacen("\"id\":\"1\"", "\"id\":\"1\",\"id\":\"1\"", 1)
                    .into_bytes(),
            )],
            "remote_partial",
            false,
            1,
        ),
        (
            vec![ok(remote(3, RAW)), ok(remote(4, RAW))],
            "remote_changed_during_check",
            false,
            2,
        ),
    ];
    for (replies, outcome, complete, count) in cases {
        eprintln!("remote case: {outcome}, complete={complete}, requests={count}");
        let f = Fixture::new();
        let s = Server::new(replies, None);
        f.settings(&s.endpoint);
        evidence(f.cli(&s.endpoint), outcome, complete);
        assert_eq!(s.count(), count);
    }
}
#[test]
fn local_ambiguity_stale_corruption_and_race() {
    for case in 0..6 {
        eprintln!("local case: {case}");
        let f = Fixture::new();
        let mutation = match case {
            0 => {
                doc(&f.root.join("duplicate"));
                None
            }
            1 => {
                fs::create_dir(f.root.join("_stale")).unwrap();
                fs::rename(f.root.join("page"), f.root.join("_stale/page")).unwrap();
                None
            }
            2 => {
                doc(&f.root.join("_stale/page"));
                None
            }
            3 => {
                fs::write(f.root.join("page/raw.xhtml"), "corrupt").unwrap();
                None
            }
            4 => {
                fs::remove_dir_all(f.root.join("page")).unwrap();
                None
            }
            _ => Some(f.root.join("page/page.md")),
        };
        let s = Server::new(vec![ok(remote(3, RAW))], mutation);
        f.settings(&s.endpoint);
        let outcome = [
            "local_ambiguous",
            "local_stale",
            "local_ambiguous",
            "local_incomplete",
            "local_missing",
            "local_changed_during_check",
        ][case];
        evidence(f.cli(&s.endpoint), outcome, false);
        assert_eq!(s.count(), if case == 5 { 2 } else { 0 });
    }
}
#[test]
fn actual_mcp_requires_separate_endpoint_and_same_evidence() {
    let f = Fixture::new();
    let s = Server::new(vec![ok(remote(3, RAW))], None);
    f.settings(&s.endpoint);
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}});
    let call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":TOOL,"arguments":{"page_id":"1"}}});
    let bad = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":TOOL,"arguments":{"page_id":"1","url":"http://127.0.0.1:3"}}});
    let mut plain = f
        .cmd()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(plain.stdin.take().unwrap(), "{list}").unwrap();
    let result = plain.wait_with_output().unwrap();
    assert!(result.status.success());
    redact(&result);
    let base: Value = serde_json::from_slice(&result.stdout).unwrap();
    let names = |v: &Value| -> std::collections::BTreeSet<String> {
        let tools = v["result"]["tools"].as_array().unwrap();
        let names: std::collections::BTreeSet<String> = tools
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(tools.len(), names.len());
        names
    };
    let base_names = names(&base);
    assert_eq!(base_names.len(), 64);
    let local = f.mcp(None, &[list.clone(), call.clone()]);
    let local_names = names(&local[0]);
    assert_eq!(local_names.len(), 70);
    assert!(base_names.is_subset(&local_names));
    assert_eq!(
        local_names
            .difference(&base_names)
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "confluence_local_bundle_readiness",
            "confluence_local_context",
            "confluence_local_graph_neighbors",
            "confluence_local_page",
            "confluence_local_search",
            "confluence_local_wiki_provenance"
        ]
    );
    assert!(!local[0].to_string().contains(TOOL));
    assert_eq!(local[1]["result"]["isError"], true);
    assert_eq!(s.count(), 0);
    let wrong = f.cli("http://127.0.0.1:1");
    assert!(!wrong.status.success());
    redact(&wrong);
    assert_eq!(s.count(), 0);
    let cli = evidence(f.cli(&s.endpoint), "matching_observation", true);
    let results = f.mcp(Some(&s.endpoint), &[list, call, bad]);
    assert!(results[0].to_string().contains(TOOL));
    let remote_names = names(&results[0]);
    assert_eq!(remote_names.len(), 71);
    assert!(local_names.is_subset(&remote_names));
    assert_eq!(
        remote_names
            .difference(&local_names)
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [TOOL]
    );
    assert_eq!(results[1]["result"]["isError"], false);
    let mcp: Value =
        serde_json::from_str(results[1]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(cli, mcp);
    assert_eq!(results[2]["result"]["isError"], true);
    assert_eq!(s.count(), 4);
}

#[test]
fn mcp_scope_cannot_be_redirected_by_settings_reload() {
    let f = Fixture::new();
    let original = Server::new(vec![ok(remote(3, RAW))], None);
    let redirected = Server::new(vec![ok(remote(4, RAW))], None);
    f.settings(&original.endpoint);
    let mut child = f
        .cmd()
        .arg("mcp")
        .arg("--allow-local-mirror")
        .arg(&f.root)
        .arg("--allow-mirror-remote-preview")
        .arg(&original.endpoint)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}})
    )
    .unwrap();
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    assert!(line.contains(TOOL));
    assert_eq!(original.count(), 0);
    f.settings(&redirected.endpoint);
    writeln!(input,"{}",json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":TOOL,"arguments":{"page_id":"1"}}})).unwrap();
    line.clear();
    output.read_line(&mut line).unwrap();
    assert!(!line.contains("SECRET_"));
    let result: Value = serde_json::from_str(&line).unwrap();
    let evidence: Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(evidence["outcome"], "matching_observation");
    assert_eq!(original.count(), 2);
    assert_eq!(redirected.count(), 0);
    drop(input);
    drop(output);
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    redact(&result);
}

#[test]
fn fixture_waits_for_delayed_request_bytes() {
    use std::{io::Read, time::Instant};

    let server = Server::new(vec![ok(remote(3, RAW))], None);
    let mut client = TcpStream::connect(server.endpoint.strip_prefix("http://").unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while server.accepted.load(Ordering::Acquire) == 0 {
        assert!(
            Instant::now() < deadline,
            "loopback fixture never accepted connection"
        );
        thread::sleep(Duration::from_millis(3));
    }
    // Leave the accepted socket idle long enough for the handler to enter
    // read_line. This must not produce an immediate WouldBlock.
    thread::sleep(Duration::from_millis(30));
    client.write_all(b"GET /rest/api/content/1?expand=fixture HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = String::new();
    client.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_eq!(server.count(), 1);
}

#[test]
fn capabilities_matches_optional_mcp_inventory_without_contacting_endpoint() {
    use std::collections::BTreeSet;

    let f = Fixture::new();
    // Capabilities itself needs neither profile nor remote configuration.
    let cap = f
        .cmd()
        .args(["--json", "--no-daemon", "capabilities"])
        .output()
        .unwrap();
    assert!(cap.status.success());
    redact(&cap);
    let cap: Value = serde_json::from_slice(&cap.stdout).unwrap();
    let optional = cap["mcp_optional_tools"].as_array().unwrap();
    let local: BTreeSet<_> = optional
        .iter()
        .filter(|row| row["scope"] == "local_mirror")
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    let remote: Vec<_> = optional
        .iter()
        .filter(|row| row["scope"] == "local_mirror_remote_preview")
        .collect();
    assert!(local.contains("confluence_local_search"));
    assert!(local.contains("confluence_local_page"));
    assert!(local.contains("confluence_local_context"));
    assert_eq!(optional.len(), local.len() + 1);
    assert_eq!(remote.len(), 1);
    assert_eq!(remote[0]["name"], TOOL);
    assert!(remote[0]["requires"]
        .as_str()
        .unwrap()
        .contains("--allow-mirror-remote-preview CONFIRMED_ENDPOINT"));
    for row in optional {
        assert_eq!(row["access"], "read");
        assert_eq!(row["requires_local_mirror"], true);
        assert_eq!(row["local_write"], false);
        assert_eq!(row["remote_write"], false);
        let is_remote = row["name"] == TOOL;
        assert_eq!(
            row["effect"],
            if is_remote {
                "remote_read"
            } else {
                "local_read"
            }
        );
        assert_eq!(row["requires_remote_endpoint"], is_remote);
        assert_eq!(row["remote_read"], is_remote);
        assert!(row["requires"]
            .as_str()
            .unwrap()
            .contains("--allow-local-mirror ABSOLUTE_ROOT"));
        if !is_remote {
            assert!(!row["requires"]
                .as_str()
                .unwrap()
                .contains("--allow-mirror-remote-preview"));
        }
    }
    let command = cap["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["path"] == "confluence sync-preview")
        .unwrap();
    assert_eq!(command["access"], "read");
    assert!(command["options"]
        .as_array()
        .unwrap()
        .contains(&json!("confirm-root")));
    assert!(command["options"]
        .as_array()
        .unwrap()
        .contains(&json!("confirm-endpoint")));
    assert!(!f.root.join("_graph").exists());
    assert!(!f.root.join("_wiki").exists());
    assert!(!f.cwd.join("settings.json").exists());
    let paths = [
        ".radar-mirror",
        "page/page.md",
        "page/raw.xhtml",
        "page/meta.json",
    ];
    let before = paths.map(|p| fs::read(f.root.join(p)).unwrap());

    // The listener only proves inventory reads never make even a connection.
    // No tools/call and no GET are performed.
    let server = Server::new(vec![], None);
    f.settings(&server.endpoint);
    let request = json!({"jsonrpc":"2.0","id":7,"method":"tools/list","params":{}});
    let mut child = f
        .cmd()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{request}").unwrap();
    }
    let default = child.wait_with_output().unwrap();
    assert!(default.status.success());
    redact(&default);
    let default: Value = serde_json::from_slice(&default.stdout).unwrap();
    let local_only = f.mcp(None, std::slice::from_ref(&request));
    let both = f.mcp(Some(&server.endpoint), std::slice::from_ref(&request));
    fn names(response: &Value) -> BTreeSet<String> {
        let list = response["result"]["tools"].as_array().unwrap();
        let names: BTreeSet<_> = list
            .iter()
            .map(|row| row["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names.len(), list.len(), "duplicate MCP tool");
        names
    }
    let default_names = names(&default);
    let advertised_default: BTreeSet<_> = cap["mcp_tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(default_names, advertised_default);
    let declared = cap["mcp_tools"].as_array().unwrap();
    assert_eq!(
        advertised_default.len(),
        declared.len(),
        "duplicate capability"
    );
    for row in declared {
        let effect = row["effect"].as_str().expect("mandatory explicit effect");
        match effect {
            "local_read" | "remote_read" => assert_eq!(row["access"], "read"),
            "read_with_local_store" | "external_write" => assert_eq!(row["access"], "write"),
            _ => panic!("unknown tool effect: {row}"),
        }
    }
    // Representative destructive/writing operations from each integration and
    // explicitly local evidence handles. Not a parallel exhaustive name table.
    let effect = |name: &str| {
        declared.iter().find(|r| r["name"] == name).unwrap()["effect"]
            .as_str()
            .unwrap()
    };
    for name in [
        "jira_create",
        "confluence_create_page",
        "bitbucket_approve_pr",
        "bitbucket_review_status",
        "oc_rollout_restart",
        "tempo_worklog_add",
        "db_execute",
    ] {
        assert_eq!(effect(name), "external_write", "{name}");
    }
    assert_eq!(effect("graylog_payloads"), "read_with_local_store");
    assert_eq!(effect("payload_outline"), "local_read");
    assert_eq!(effect("radar_live_versions"), "local_read");
    assert_eq!(effect("jira_search"), "remote_read");
    assert_eq!(effect("db_list"), "local_read");
    // Historically misclassified commands actually modify remote/local state.
    // The generic TED read workflow consumes this legacy CLI access field.
    let command_access = |path: &str| {
        cap["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["path"] == path)
            .unwrap()["access"]
            .as_str()
            .unwrap()
    };
    assert_eq!(command_access("bb review-status"), "write");
    for path in [
        "confluence pull",
        "confluence sync",
        "confluence graph build",
        "payload store",
    ] {
        assert_eq!(command_access(path), "local", "{path}");
    }
    assert_eq!(command_access("confluence sync-preview"), "read");
    let local_names = names(&local_only[0]);
    let both_names = names(&both[0]);
    assert!(default_names.is_subset(&local_names));
    assert!(local_names.is_subset(&both_names));
    assert!(!default_names.contains(TOOL));
    assert!(local.iter().all(|name| !default_names.contains(*name)));
    assert_eq!(
        local_names
            .difference(&default_names)
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        local
    );
    assert_eq!(
        both_names
            .difference(&local_names)
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([TOOL])
    );
    assert_eq!(server.count(), 0);
    assert_eq!(server.accepted.load(Ordering::Acquire), 0);
    assert_eq!(paths.map(|p| fs::read(f.root.join(p)).unwrap()), before);
    assert!(!f.root.join("_graph").exists());
    assert!(!f.root.join("_wiki").exists());
}
