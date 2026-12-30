//! Real TED CLI, desktop HTTP and STDIO MCP against an isolated synthetic
//! mirror. Fast contract fixture on all CI; optional real Radar checks scope
//! pinning with the production bounded reader (no corporate requests/writes).
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Fixture {
    _temp: tempfile::TempDir,
    cwd: PathBuf,
    mirror: PathBuf,
    config: PathBuf,
    state: PathBuf,
    executable: PathBuf,
    port: u16,
}
impl Fixture {
    fn new(real_radar: Option<PathBuf>) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().to_owned();
        let mirror = cwd.join("mirror with space");
        fs::create_dir(&mirror).unwrap();
        let executable = if let Some(radar) = real_radar {
            radar
        } else {
            let exe = cwd.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
            assert!(
                Command::new("rustc")
                    .args([
                        "--edition=2021",
                        "tests/fixtures/fake-confluence-local.rs",
                        "-o"
                    ])
                    .arg(&exe)
                    .status()
                    .unwrap()
                    .success()
            );
            exe
        };
        fs::write(cwd.join("expected-root"), mirror.to_str().unwrap()).unwrap();
        fs::write(cwd.join("settings.json"), json!({
            "active_profile":"fixture","profiles":{"fixture":{"confluence_local":{"enabled":true,"root":mirror},"confluence":{"url":"http://127.0.0.1:1","token":"ENV:NONEXISTENT_FIXTURE_TOKEN"}}},
            "network":{"accept_invalid_certs":false,"timeout_seconds":1,"bypass_proxy":true},"cache":{"enabled":false}
        }).to_string()).unwrap();
        page(&mirror, "bounded synthetic\n");
        let config = cwd.join("ted.toml");
        let state = cwd.join("state");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let fixture = Self {
            _temp: tmp,
            cwd,
            mirror,
            config,
            state,
            executable,
            port,
        };
        fixture.config(true);
        fixture
    }
    fn config(&self, enabled: bool) {
        let path = |p: &Path| toml::Value::String(p.to_string_lossy().into_owned());
        fs::write(&self.config, format!("version=1\n[radar]\nexecutable={}\nno_daemon=true\ntimeout_seconds=5\n[workflows]\ndirectory='workflows'\n[confluence]\nmirror_dir={}\nallow_local_agent_reads={enabled}\n[daemon]\nport={}\nstate_dir={}\n[worklog]\nauto_send=false\nnotify=false\nrun_at='23:59'\n[update]\nenabled=false\n",path(&self.executable),path(&self.mirror),self.port,path(&self.state))).unwrap();
    }
    fn cmd(&self, group: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ted"));
        c.arg(group)
            .arg("--config")
            .arg(&self.config)
            .arg("--cwd")
            .arg(&self.cwd)
            .current_dir(&self.cwd)
            .env("TED_TOOLS_LOG_DIR", self.cwd.join("logs"))
            .env("HOME", &self.cwd)
            .env("USERPROFILE", &self.cwd)
            .env("APPDATA", &self.cwd)
            .env("LOCALAPPDATA", &self.cwd)
            .env("XDG_CONFIG_HOME", &self.cwd)
            .env_remove("RADAR_MIRROR_DIR");
        c
    }
    fn cli(&self, args: &[&str]) -> (bool, Value) {
        let out = self.cmd("confluence").args(args).output().unwrap();
        let value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        assert!(
            out.status.success() || value.is_null() || value["complete"] == false,
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), value)
    }
    fn mcp(&self, root: Option<&Path>) -> Client {
        let mut cmd = self.cmd("mcp");
        if let Some(root) = root {
            cmd.arg("--allow-local-mirror").arg(root);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Client {
            child,
            input,
            output,
            id: 0,
        }
    }
    async fn http(&self, token: &str, body: Value) -> (u16, Value) {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", self.port))
            .await
            .unwrap();
        let body = body.to_string();
        let web = format!("http://127.0.0.1:{}", self.port);
        let request = format!(
            "POST /api/confluence HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: {web}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.port,
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        let reply = String::from_utf8(bytes).unwrap();
        let (headers, body) = reply.split_once("\r\n\r\n").unwrap();
        (
            headers.split_whitespace().nth(1).unwrap().parse().unwrap(),
            serde_json::from_str(body).unwrap_or(Value::Null),
        )
    }
    async fn start(
        &self,
    ) -> (
        String,
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<anyhow::Result<daemon::Exit>>,
    ) {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(daemon::run_desktop(
            Options {
                config: TedConfig::parse(&fs::read_to_string(&self.config).unwrap()).unwrap(),
                config_path: self.config.clone(),
                radar_cwd: self.cwd.clone(),
                state_dir: self.state.clone(),
                open_browser: false,
                keep_session: false,
            },
            ready_tx,
            stop_rx,
        ));
        let url =
            tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(10)))
                .await
                .unwrap()
                .unwrap();
        (
            url.split_once("#token=").unwrap().1.to_owned(),
            stop_tx,
            server,
        )
    }
}
fn page(root: &Path, content: &str) {
    fn hash(s: &str) -> String {
        format!("{:x}", Sha256::digest(s.as_bytes()))
    }
    fs::create_dir_all(root.join("page")).unwrap();
    fs::write(root.join(".radar-mirror"), r#"{"schema":2,"sources":[]}"#).unwrap();
    fs::write(root.join("page/page.md"), content).unwrap();
    fs::write(root.join("page/raw.xhtml"), "RAW_STORAGE_NOT_EXPOSED").unwrap();
    fs::write(root.join("page/meta.json"),json!({
        "id":"42","title":"Fixture","space":"DEMO","version":3,"parent_id":null,"ancestors":[],"pulled_at":0,
        "contentHash":hash(content),"baselineHash":hash("RAW_STORAGE_NOT_EXPOSED"),"renderVersion":1,"raw_blocks":0
    }).to_string()).unwrap();
}
struct Client {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
}
impl Client {
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        writeln!(
            self.input,
            "{}",
            json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params})
        )
        .unwrap();
        self.input.flush().unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).expect("STDIO JSON response");
        assert_eq!(v["id"], self.id);
        v["result"].clone()
    }
    fn call(&mut self, name: &str, args: Value) -> (bool, Value) {
        let r = self.request("tools/call", json!({"name":name,"arguments":args}));
        let value =
            serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap_or(Value::Null);
        (r["isError"] == false, value)
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
const PAGE: &str = "ted_confluence_local_page";
fn page_args() -> Value {
    json!({"page_id":"42","start_line":1,"line_count":40})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configured_local_excerpt_entrypoints_and_denials() {
    let f = Fixture::new(None);
    let mut disabled = f.mcp(None);
    let listed = disabled.request("tools/list", json!({}));
    assert!(!listed.to_string().contains(PAGE));
    let base_names: std::collections::BTreeSet<_> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(listed["tools"].as_array().unwrap().len(), 118);
    assert_eq!(base_names.len(), 118);
    for expected in [
        "ted_doctor_local",
        "ted_workspace_package_live_proof",
        "ted_workspace_development_preflight",
        "ted_worklog_reconcile_preview",
        "ted_analyzer_report_inventory",
        "ted_analyzer_report_summary",
    ] {
        assert!(base_names.contains(expected));
    }
    assert!(!disabled.call(PAGE, page_args()).0);
    assert!(
        !disabled
            .call("ted_confluence_find", json!({"term":"bounded","limit":20}))
            .0
    );
    assert!(!f.cwd.join("mcp-starts").exists());
    drop(disabled);
    f.config(false);
    assert!(!f.cli(&["local-page", "42"]).0);
    // No local agent config opt-in: explicitly requesting a launch root is denied.
    let out = f
        .cmd("mcp")
        .arg("--allow-local-mirror")
        .arg(&f.mirror)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    f.config(true);
    let wrong = f
        .cmd("mcp")
        .arg("--allow-local-mirror")
        .arg(f.cwd.join("outside"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!wrong.status.success());
    assert!(!f.cwd.join("mcp-starts").exists());
    let (token, stop, server) = f.start().await;
    let req = json!({"action":"local_page","page_id":"42","start_line":1,"line_count":40});
    let (status, http) = f.http(&token, req).await;
    assert_eq!(status, 200);
    let (ok, cli) = f.cli(&["local-page", "42"]);
    assert!(ok);
    assert_eq!(cli, http);
    let mut scope = f.mcp(Some(&f.mirror));
    let tools = scope.request("tools/list", json!({}));
    assert!(tools.to_string().contains(PAGE));
    let opted_names: std::collections::BTreeSet<_> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(tools["tools"].as_array().unwrap().len(), 120);
    assert_eq!(opted_names.len(), 120);
    assert!(base_names.is_subset(&opted_names));
    assert_eq!(
        opted_names
            .difference(&base_names)
            .copied()
            .collect::<Vec<_>>(),
        ["ted_confluence_local_page", "ted_confluence_local_search"]
    );
    assert_eq!(scope.call(PAGE, page_args()), (true, cli.clone()));
    assert_eq!(scope.call(PAGE, page_args()), (true, cli));
    assert_eq!(
        scope.call("ted_confluence_find", json!({"term":"bounded","limit":20})),
        scope.call(
            "ted_confluence_local_search",
            json!({"term":"bounded","limit":20})
        )
    );
    assert_eq!(
        fs::read_to_string(f.cwd.join("mcp-starts")).unwrap(),
        "start\n"
    );
    assert!(
        !scope
            .call(
                PAGE,
                json!({"page_id":"../private","start_line":1,"line_count":40})
            )
            .0
    );
    assert!(
        !scope
            .call(
                PAGE,
                json!({"page_id":"42","start_line":1,"line_count":101})
            )
            .0
    );
    assert!(
        !scope
            .call(
                PAGE,
                json!({"page_id":"42","start_line":1,"line_count":40,"mirror":"/other"})
            )
            .0
    );
    assert_ne!(f.http(&token,json!({"action":"local_page","page_id":"42","start_line":1,"line_count":40,"mirror":"/other"})).await.0,200);
    assert_eq!(f.cli(&["show", "42"]).1["markdown"], "local only");
    // A mismatched response ID poisons the transport, never auto-reopens a scope.
    fs::write(f.cwd.join("invalid-rpc"), "").unwrap();
    assert!(!scope.call(PAGE, page_args()).0);
    fs::remove_file(f.cwd.join("invalid-rpc")).unwrap();
    assert!(!scope.call(PAGE, page_args()).0);
    assert_eq!(
        fs::read_to_string(f.cwd.join("mcp-starts")).unwrap(),
        "start\n"
    );
    drop(scope);
    fs::write(f.cwd.join("partial"), "").unwrap();
    let (ok, partial) = f.cli(&["local-page", "42"]);
    assert!(!ok);
    assert_eq!(partial["complete"], false);
    let (status, http) = f
        .http(
            &token,
            json!({"action":"local_page","page_id":"42","start_line":1,"line_count":40}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(http, partial);
    let mut scope = f.mcp(Some(&f.mirror));
    assert_eq!(scope.call(PAGE, page_args()), (false, partial));
    drop(scope);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires TED_TEST_RADAR_BIN pointing to current Radar executable"]
async fn real_radar_local_mirror_entrypoints_and_pinned_root() {
    let radar = PathBuf::from(std::env::var_os("TED_TEST_RADAR_BIN").unwrap());
    let f = Fixture::new(Some(radar));
    let (token, stop, server) = f.start().await;
    let (ok, cli) = f.cli(&["local-page", "42"]);
    assert!(ok, "{cli}");
    assert_eq!(cli["source"], "local_mirror");
    assert_eq!(cli["lines"][0]["excerpt"], "bounded synthetic");
    assert!(!cli.to_string().contains("RAW_STORAGE_NOT_EXPOSED"));
    let (status, http) = f
        .http(
            &token,
            json!({"action":"local_page","page_id":"42","start_line":1,"line_count":40}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(http, cli);
    let mut scope = f.mcp(Some(&f.mirror));
    assert_eq!(scope.call(PAGE, page_args()), (true, cli.clone()));
    assert_eq!(
        scope
            .call(
                "ted_confluence_local_search",
                json!({"term":"bounded","limit":20})
            )
            .1["hits"][0]["page_id"],
        "42"
    );
    #[cfg(unix)]
    {
        fs::rename(&f.mirror, f.cwd.join("previous")).unwrap();
        page(&f.mirror, "UNAPPROVED_REPLACEMENT");
        let (ok, denied) = scope.call(PAGE, page_args());
        assert!(!ok);
        assert!(!denied.to_string().contains("UNAPPROVED_REPLACEMENT"));
    }
    drop(scope);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}
