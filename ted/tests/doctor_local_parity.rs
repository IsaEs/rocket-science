// Actual CLI, stdio MCP and loopback authenticated HTTP using disposable executables.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    exe: PathBuf,
    config: PathBuf,
    raw: String,
    port: u16,
}
impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let exe = root.join(format!("ted{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(env!("CARGO_BIN_EXE_ted"), &exe).unwrap();
        let radar = root.join(format!("radar{}", std::env::consts::EXE_SUFFIX));
        let pist = root.join(format!("pist{}", std::env::consts::EXE_SUFFIX));
        assert!(
            Command::new("rustc")
                .args([
                    "--edition=2021",
                    "tests/fixtures/doctor-local-tool.rs",
                    "-o"
                ])
                .arg(&radar)
                .status()
                .unwrap()
                .success()
        );
        std::fs::copy(&radar, &pist).unwrap();
        std::fs::create_dir(root.join("workflows")).unwrap();
        std::fs::create_dir(root.join("pist-home")).unwrap();
        std::fs::write(root.join("pist-home/pist.toml"), "SYNTHETIC_PRIVATE_CONFIG").unwrap();
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let config = root.join("ted.toml");
        let raw = format!(
            r#"version=1
[radar]
executable={}
no_daemon=true
[daemon]
port={port}
state_dir="state"
[worklog]
auto_send=false
notify=false
run_at="23:59"
[workflows]
directory="workflows"
runner=false
[deploy]
enabled=false
[jenkins]
enabled=false
[pr_gate]
enabled=false
[update]
enabled=false
"#,
            serde_json::to_string(&radar.to_string_lossy()).unwrap()
        );
        std::fs::write(&config, &raw).unwrap();
        Self {
            _temp: tmp,
            root,
            exe,
            config,
            raw,
            port,
        }
    }
    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.current_dir(&self.root).env_clear();
        // Necessary system paths only; no user profile or credentials.
        for key in ["SystemRoot", "WINDIR", "COMSPEC"] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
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
        ] {
            cmd.env(key, &self.root);
        }
        cmd.env("PIST_HOME", self.root.join("pist-home"))
            .env("TED_TOOLS_LOG_DIR", self.root.join("logs"))
            .env("PATH", &self.root);
        cmd
    }
    fn cli(&self, path: &Path) -> Output {
        self.command()
            .args(["doctor", "--config"])
            .arg(path)
            .output()
            .unwrap()
    }
    fn mcp(&self, args: Value) -> Value {
        let mut p = self
            .command()
            .args(["mcp", "--config"])
            .arg(&self.config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(p.stdin.take().unwrap(),"{}",json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ted_doctor_local","arguments":args}})).unwrap();
        let out = p.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
    }
    fn calls(&self) -> String {
        std::fs::read_to_string(self.root.join("doctor-radar-calls")).unwrap_or_default()
            + &std::fs::read_to_string(self.root.join("doctor-pist-calls")).unwrap_or_default()
    }
    fn scenario(&self, s: &str) {
        std::fs::write(self.root.join("scenario"), s).unwrap();
    }
}
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
async fn http(port: u16, token: &str, path: &str) -> (u16, Value) {
    http_method(port, token, path, "GET").await
}
async fn http_method(port: u16, token: &str, path: &str, method: &str) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    tokio::time::timeout(
        Duration::from_secs(30),
        stream.read_to_string(&mut response),
    )
    .await
    .unwrap()
    .unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(body).unwrap_or(Value::Null),
    )
}
fn decode(out: Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn decoded_mcp(res: Value) -> Value {
    assert_eq!(res["isError"], false);
    serde_json::from_str(res["content"][0]["text"].as_str().unwrap()).unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_doctor_uses_fixed_local_probes_and_exact_safe_parity() {
    let f = Fixture::new();
    let mut daemon = Running(
        f.command()
            .args(["daemon", "--no-open", "--config"])
            .arg(&f.config)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stdout = daemon.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut sent = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if !sent && let Some(token) = line.split_once("#token=").map(|(_, s)| s.to_owned()) {
                let _ = tx.send(token);
                sent = true;
            }
        }
    });
    let token = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(20)))
        .await
        .unwrap()
        .unwrap();
    let before = f.calls();
    assert_eq!(http(f.port, "invalid", "/api/doctor/summary").await.0, 401);
    assert_eq!(f.mcp(json!({"remote":true}))["isError"], true);
    assert_eq!(f.calls(), before);
    for (scenario, state) in [
        ("success", "ready"),
        ("invalid_json", "unavailable"),
        ("oversize", "unavailable"),
        ("many_rows", "unavailable"),
        ("duplicate", "unavailable"),
        ("duplicate_field", "unavailable"),
        ("command_error", "unavailable"),
        ("missing_config", "missing"),
        ("wrong_version", "not_checked"),
        ("bad_version", "not_checked"),
        ("oversize_version", "not_checked"),
    ] {
        f.scenario(scenario);
        let cli = decode(f.cli(&f.config));
        assert_eq!(cli["scope"], "local_installation_only");
        assert_eq!(cli["radar_config"], state, "{scenario}");
        assert_eq!(cli["ted_config"], "ready");
        assert_eq!(cli["pist_config"], "present");
        assert_eq!(cli["workflows"], "present");
        assert_eq!(cli["remote_checked"], false);
        assert_eq!(cli["write_authorized"], false);
        assert_eq!(cli["instance_labels_redacted"], true);
        assert_eq!(cli["version_details_redacted"], true);
        assert_eq!(decoded_mcp(f.mcp(json!({}))), cli, "{scenario}");
        assert_eq!(
            http(f.port, &token, "/api/doctor/summary").await,
            (200, cli.clone()),
            "{scenario}"
        );
        let serialized = cli.to_string();
        assert!(!serialized.contains("SYNTHETIC_PRIVATE"));
        assert!(!serialized.contains("SYNTHETIC_SECRET"));
        assert!(!serialized.contains("fixture.invalid"));
        assert!(!serialized.contains(f.root.to_str().unwrap()));
        if scenario == "success" {
            assert_eq!(cli["tools"][1]["version"], "0.10.0 (v2026.12.29.2)");
            assert_eq!(cli["tools"][2]["version"], "0.3.3");
            assert_eq!(
                cli["radar_services"],
                json!([
                    {"name":"graylog","status":"ready","count":2},
                    {"name":"jira","status":"missing_token","count":1},
                    {"name":"openshift","status":"invalid_selection","count":1},
                    {"name":"openshift","status":"not_configured","count":1}
                ])
            );
            // Private desktop detail remains compatible, not copied to agent summary.
            let (status, desktop) = http(f.port, &token, "/api/doctor").await;
            assert_eq!(status, 200);
            assert!(
                desktop["radar_services"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["instance"] == "SYNTHETIC_PRIVATE_INSTANCE")
            );
        } else {
            assert_eq!(cli["radar_services"], json!([]));
        }
    }
    // Editing only the workflow directory must not report old runtime
    // evidence. Fresh CLI and MCP inspect the current directory; the daemon
    // returns an explicit stale result without either child probe.
    f.scenario("success");
    let changed_workflows = f
        .raw
        .replace("directory=\"workflows\"", "directory=\"missing-workflows\"");
    assert_ne!(changed_workflows, f.raw);
    std::fs::write(&f.config, &changed_workflows).unwrap();
    let cli = decode(f.cli(&f.config));
    assert_eq!(cli["ted_config"], "ready");
    assert_eq!(cli["workflows"], "missing");
    assert_eq!(decoded_mcp(f.mcp(json!({}))), cli);
    let calls = f.calls();
    let (status, stale) = http(f.port, &token, "/api/doctor/summary").await;
    assert_eq!(status, 200);
    assert_eq!(stale["ted_config"], "changed");
    assert_eq!(stale["workflows"], "not_checked");
    assert_eq!(stale["radar_config"], "not_checked");
    assert_eq!(stale["pist_config"], "not_checked");
    assert_eq!(stale["tools"][1]["status"], "not_checked");
    assert_eq!(stale["tools"][2]["status"], "not_checked");
    assert_eq!(f.calls(), calls, "stale daemon must not run child probes");
    let (status, desktop) = http(f.port, &token, "/api/doctor").await;
    assert_eq!(status, 200);
    assert_eq!(desktop["ted_config"], "changed");
    assert_eq!(desktop["workflows"], "not_checked");
    assert_eq!(desktop["tools"][2]["status"], "not_checked");
    assert_eq!(f.calls(), calls);
    // Editing the loaded daemon config never makes it launch the new executable.
    let changed = f.raw.replace(
        &serde_json::to_string(
            &f.root
                .join(format!("radar{}", std::env::consts::EXE_SUFFIX))
                .to_string_lossy(),
        )
        .unwrap(),
        "\"other-radar\"",
    );
    assert_ne!(changed, f.raw);
    std::fs::write(&f.config, &changed).unwrap();
    let stale = http(f.port, &token, "/api/doctor/summary").await.1;
    assert_eq!(stale["ted_config"], "changed");
    assert_eq!(stale["radar_config"], "not_checked");
    assert_eq!(stale["tools"][2]["status"], "not_checked");
    assert_eq!(
        f.calls(),
        calls,
        "changed executable also suppresses all probes"
    );
    std::fs::write(&f.config, "invalid config").unwrap();
    let stale = http(f.port, &token, "/api/doctor/summary").await.1;
    assert_eq!(stale["ted_config"], "invalid");
    assert_eq!(stale["tools"][1]["status"], "not_checked");
    assert_eq!(stale["tools"][2]["status"], "not_checked");
    assert_eq!(f.calls(), calls);
    std::fs::write(&f.config, &f.raw).unwrap();
    let missing = f.root.join("never-created.toml");
    let cli = decode(f.cli(&missing));
    assert_eq!(cli["ted_config"], "missing");
    assert_eq!(cli["radar_config"], "not_checked");
    assert!(!missing.exists());
    let invalid = f.root.join("invalid.toml");
    std::fs::write(&invalid, "SYNTHETIC_PRIVATE_CONFIG").unwrap();
    let cli = decode(f.cli(&invalid));
    assert_eq!(cli["ted_config"], "invalid");
    assert_eq!(cli["radar_config"], "not_checked");
    assert!(!cli.to_string().contains("SYNTHETIC_PRIVATE"));
    let oversized = f.root.join("oversized.toml");
    std::fs::write(&oversized, vec![b'x'; 1024 * 1024 + 1]).unwrap();
    let cli = decode(f.cli(&oversized));
    assert_eq!(cli["ted_config"], "unavailable");
    assert_eq!(cli["radar_config"], "not_checked");
    #[cfg(unix)]
    {
        let linked = f.root.join("linked.toml");
        std::os::unix::fs::symlink(&f.config, &linked).unwrap();
        let cli = decode(f.cli(&linked));
        assert_eq!(cli["ted_config"], "unavailable");
        assert_eq!(cli["radar_config"], "not_checked");
    }
    assert_eq!(std::fs::read_to_string(&f.config).unwrap(), f.raw);
    assert_eq!(
        std::fs::read_to_string(f.root.join("pist-home/pist.toml")).unwrap(),
        "SYNTHETIC_PRIVATE_CONFIG"
    );
    assert!(!f.root.join("unexpected-doctor-operation").exists());
    for call in f.calls().lines() {
        assert!(
            matches!(
                call,
                "radar --version" | "radar --json --no-daemon doctor" | "pist --version"
            ),
            "unexpected call: {call}"
        );
    }
    // Only the explicit authenticated POST may perform the new, fixed Jira query;
    // local doctor calls above are independently proved not to touch it.
    let previous = f.calls();
    assert_eq!(http(f.port, &token, "/api/doctor/jira").await.0, 405);
    assert_eq!(
        http_method(f.port, "invalid", "/api/doctor/jira", "POST")
            .await
            .0,
        401
    );
    assert_eq!(previous, f.calls());
    for (scenario, expected) in [
        ("jira_empty", "reachable_empty"),
        ("jira_one", "reachable"),
        ("jira_denied", "access_denied"),
        ("jira_error", "unavailable"),
        ("jira_invalid", "unavailable"),
    ] {
        f.scenario(scenario);
        let before = f
            .calls()
            .lines()
            .filter(|call| call.contains("jira search"))
            .count();
        let (status, data) = http_method(f.port, &token, "/api/doctor/jira", "POST").await;
        assert_eq!(
            (status, data),
            (200, json!({"name":"jira", "status":expected})),
            "{scenario}"
        );
        assert_eq!(
            f.calls()
                .lines()
                .filter(|call| call.contains("jira search"))
                .count(),
            before + 1
        );
    }
    assert!(!f.root.join("unexpected-doctor-operation").exists());
    drop(daemon);
    reader.join().unwrap();
}
