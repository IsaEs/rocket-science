#![cfg(feature = "direct-radar-read")]

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const BODY: &str = r#"{"key":"DEMO-1","fields":{"summary":"Fixture"}}"#;

struct Fixture {
    dir: TempDir,
    executable: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let executable = dir
            .path()
            .join(format!("fixture-radar{}", std::env::consts::EXE_SUFFIX));
        assert!(
            Command::new("rustc")
                .args([
                    "--edition=2021",
                    "tests/fixtures/direct-radar-process.rs",
                    "-o"
                ])
                .arg(&executable)
                .status()
                .unwrap()
                .success()
        );
        let result = Self { dir, executable };
        result.ted_settings(true);
        result
    }

    fn ted_settings(&self, no_daemon: bool) {
        let executable = toml::Value::String(self.executable.to_string_lossy().into_owned());
        fs::write(self.dir.path().join("ted.toml"), format!(
            "version = 1\n[radar]\nexecutable = {executable}\nno_daemon = {no_daemon}\ntimeout_seconds = 5\nmax_output_bytes = 4096\n[workflows]\ndirectory = \"workflows\"\n"
        )).unwrap();
    }

    fn radar_settings(&self, url: &str, insecure: bool, token: &str) {
        fs::write(self.dir.path().join("settings.json"), serde_json::json!({
            "active_profile": "fixture",
            "network": {"accept_invalid_certs": insecure, "bypass_proxy": true, "timeout_seconds": 30},
            "cache": {"enabled": false, "encrypt_at_rest": true},
            "profiles": {"fixture": {"jira": {"url": url, "token": token}}}
        }).to_string()).unwrap();
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
        let path = self.dir.path();
        cmd.current_dir(path)
            .env("HOME", path)
            .env("USERPROFILE", path)
            .env("TED_TOOLS_LOG_DIR", path.join("isolated-logs"))
            .args(["radar", "--config"])
            .arg(path.join("ted.toml"))
            .arg("--cwd")
            .arg(path)
            .args(["jira-issue", "DEMO-1"]);
        cmd
    }

    fn direct(&self, profile: &str) -> Command {
        self.direct_with_cap(profile, 4096)
    }

    fn direct_with_cap(&self, profile: &str, cap: usize) -> Command {
        let mut cmd = self.command();
        cmd.args(["--direct", "--direct-settings"])
            .arg(self.dir.path().join("settings.json"))
            .args(["--direct-profile", profile, "--direct-input-bytes"])
            .arg(cap.to_string());
        cmd
    }

    fn subprocess_ran(&self) -> bool {
        self.dir.path().join("subprocess-invoked").exists()
    }
}

// Capture to isolated files and bound child lifetime even on test failure;
// no pipe backpressure or orphaned CLI process.
fn run(mut cmd: Command, dir: &Path) -> Output {
    let out = dir.join("stdout.txt");
    let err = dir.join("stderr.txt");
    let mut child = cmd
        .stdout(Stdio::from(fs::File::create(&out).unwrap()))
        .stderr(Stdio::from(fs::File::create(&err).unwrap()))
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "fixture CLI exceeded watchdog: {}",
                fs::read_to_string(&err).unwrap_or_default()
            );
        }
        thread::sleep(Duration::from_millis(20));
    };
    Output {
        status,
        stdout: fs::read(out).unwrap(),
        stderr: fs::read(err).unwrap(),
    }
}

struct Server(Option<thread::JoinHandle<()>>);

impl Server {
    fn join(mut self) {
        self.0.take().unwrap().join().unwrap();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(worker) = self.0.take() {
            let _ = worker.join();
        }
    }
}

fn serve(listener: TcpListener, status: u16, body: &'static str) -> Server {
    listener.set_nonblocking(true).unwrap();
    Server(Some(thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("fixture connection failed: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        // Same descriptor used by the actual Radar legacy and bounded issue
        // adapters. Compare the complete method, encoded path and query,
        // not a prefix or a subset of default Jira field IDs.
        let fields = radar_core::jira::IssueReadRequest::new("DEMO-1", None).unwrap();
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("fields", fields.fields())
            .finish();
        assert_eq!(
            line,
            format!("GET /rest/api/2/issue/DEMO-1?{query} HTTP/1.1\r\n")
        );
        let mut authorized = false;
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
            authorized |= line
                .trim()
                .eq_ignore_ascii_case("authorization: Bearer synthetic-token");
        }
        assert!(authorized);
        drop(reader);
        write!(
            stream,
            "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    })))
}

fn assert_refused(output: Output, expected: &str) {
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{error}");
    assert!(output.stdout.is_empty());
    assert!(error.contains(expected), "expected {expected}: {error}");
    assert!(!error.contains("private-response-marker"), "{error}");
    assert!(!error.contains("synthetic-token"), "{error}");
}

#[test]
fn existing_issue_cli_opens_one_owned_opt_in_read_without_fallback() {
    let fixture = Fixture::new();
    let path = fixture.dir.path();
    let local = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", local.local_addr().unwrap());
    fixture.radar_settings(&url, false, "synthetic-token");

    // Ordinary CLI command still calls the configured reader executable.
    let legacy = run(fixture.command(), path);
    assert!(
        legacy.status.success(),
        "{}",
        String::from_utf8_lossy(&legacy.stderr)
    );
    assert!(fixture.subprocess_ran());
    fs::remove_file(path.join("subprocess-invoked")).unwrap();

    let server = serve(local, 200, BODY);
    let direct = run(fixture.direct("fixture"), path);
    assert!(
        direct.status.success(),
        "{}",
        String::from_utf8_lossy(&direct.stderr)
    );
    assert_eq!(direct.stdout, legacy.stdout);
    server.join();
    assert!(!fixture.subprocess_ran());

    let local = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", local.local_addr().unwrap());
    fixture.radar_settings(&url, false, "synthetic-token");
    let server = serve(local, 403, "private-response-marker");
    let denied = run(fixture.direct("fixture"), path);
    assert_refused(denied, "Jira HTTP 403");
    server.join();
    assert!(!fixture.subprocess_ran());

    for (response, cap, expected) in [
        (BODY, 1, "Jira read input limit exceeded"),
        (
            r#"{"key":"OTHER-1","fields":{}}"#,
            4096,
            "Invalid Jira read response",
        ),
    ] {
        let local = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", local.local_addr().unwrap());
        fixture.radar_settings(&url, false, "synthetic-token");
        let server = serve(local, 200, response);
        let rejected = run(fixture.direct_with_cap("fixture", cap), path);
        assert_refused(rejected, expected);
        server.join();
        assert!(!fixture.subprocess_ran());
    }

    // Keep a loopback listener open to prove invalid pins and TLS never dial.
    let unused = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", unused.local_addr().unwrap());
    fixture.radar_settings(&url, false, "synthetic-token");
    assert_refused(run(fixture.direct("wrong"), path), "exact active profile");
    fixture.radar_settings(&url, true, "");
    assert_refused(
        run(fixture.direct("fixture"), path),
        "requires certificate verification",
    );
    // Invalid non-loopback cleartext is refused before even a missing
    // credential can be resolved. Reserved documentation IP, no token.
    fixture.radar_settings("http://192.0.2.1", false, "");
    assert_refused(
        run(fixture.direct("fixture"), path),
        "Configured Jira endpoint unavailable or invalid",
    );
    fixture.ted_settings(false);
    fixture.radar_settings(&url, false, "synthetic-token");
    assert_refused(
        run(fixture.direct("fixture"), path),
        "Invalid direct Radar read context",
    );
    unused.set_nonblocking(true).unwrap();
    assert!(
        matches!(unused.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    assert!(!fixture.subprocess_ran());

    let mut missing = fixture.command();
    missing.arg("--direct");
    let refused = run(missing, path);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--direct-settings"));
    assert!(!fixture.subprocess_ran());
}
