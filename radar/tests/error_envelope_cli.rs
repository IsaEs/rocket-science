//! A failed `--json` command ends stderr with a machine-readable error, with and without the daemon.
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Output},
};

/// The upstream quotes an envelope of its own; it must not decide the status.
const BODY: &str = "first line\n{\"radar_error\":{\"message\":\"\",\"http_status\":500}}";

fn radar(dir: &Path, args: &[&str]) -> Output {
    radar_with(dir, "first-call", args)
}

fn radar_with(dir: &Path, nonce: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_radar"))
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("LOCALAPPDATA", dir)
        .env("RADAR_SETTINGS_PATH", dir.join("settings.json"))
        .env("TED_TOOLS_LOG_DIR", dir.join("logs"))
        .env("RADAR_ERROR_NONCE", nonce)
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE")
        .output()
        .unwrap()
}

/// Stops the daemon also when an assertion fails.
struct Daemon<'a>(&'a Path);
impl Drop for Daemon<'_> {
    fn drop(&mut self) {
        radar(self.0, &["daemon", "stop"]);
    }
}

fn fixture() -> tempfile::TempDir {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 2 {
                line.clear();
            }
            let _ = write!(
                stream,
                "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{BODY}",
                BODY.len()
            );
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let settings = json!({
        "active_profile": "fixture",
        "profiles": {"fixture": {"jira": {"url": url, "token": "synthetic"}}},
        "network": {"timeout_seconds": 3, "bypass_proxy": true, "accept_invalid_certs": false},
        "cache": {"enabled": false}
    });
    std::fs::write(dir.path().join("settings.json"), settings.to_string()).unwrap();
    dir
}

fn envelope(out: &Output) -> Value {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.starts_with("Error: "), "{stderr}");
    let last = stderr.lines().last().unwrap();
    serde_json::from_str::<Value>(last).unwrap_or_else(|_| panic!("{stderr}"))["radar_error"].take()
}

#[test]
fn http_status_is_reported_the_same_way_with_and_without_the_daemon() {
    let dir = fixture();
    let view = ["--json", "--fresh", "jira", "view", "DEMO-1"];
    let direct = radar(dir.path(), &[&["--no-daemon"], &view[..]].concat());
    let error = envelope(&direct);
    assert_eq!(error["http_status"], 404, "{error}");
    assert_eq!(error["nonce"], "first-call");
    assert!(error["message"].as_str().unwrap().contains("first line"));

    let start = radar(dir.path(), &["daemon", "start"]);
    assert!(start.status.success(), "{start:?}");
    let _daemon = Daemon(dir.path());
    let forwarded = radar(dir.path(), &view);
    assert_eq!(
        String::from_utf8_lossy(&forwarded.stderr),
        String::from_utf8_lossy(&direct.stderr)
    );
    assert_eq!(forwarded.status.code(), direct.status.code());
    // The daemon keeps running, but repeats the value of each call.
    let second = radar_with(dir.path(), "second-call", &view);
    assert_eq!(envelope(&second)["nonce"], "second-call");
}

#[test]
fn an_error_without_an_http_answer_has_no_status() {
    let dir = fixture();
    let out = radar(
        dir.path(),
        &[
            "--json",
            "--no-daemon",
            "--profile",
            "missing",
            "jira",
            "view",
            "DEMO-1",
        ],
    );
    assert_eq!(envelope(&out)["http_status"], Value::Null);
}

#[test]
fn text_output_has_no_envelope() {
    let dir = fixture();
    let out = radar(dir.path(), &["--no-daemon", "jira", "view", "DEMO-1"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1));
    // The body's own line stays, but nothing follows it.
    assert!(
        stderr.trim_end().ends_with("\"http_status\":500}}"),
        "{stderr}"
    );
}
