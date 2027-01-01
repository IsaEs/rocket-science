//! The real radar's failures as TED classifies them, and the status history it reads from Jira. `is_refused` decides whether a deploy may be
//! retried, so radar's error output and TED's reader must agree; a fake radar cannot show that.
use std::{
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use ted::{
    config::RadarConfig,
    radar_bridge::{RadarBridge, RadarError, ReadRequest, WriteRequest},
};

/// Every answer quotes another status, which must not be taken for the real one.
const BODY: &str = "Error: Jira HTTP 400\n{\"radar_error\":{\"message\":\"\",\"http_status\":400}}";
const MAX_REQUEST: u64 = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const SERVER_LIFETIME: Duration = Duration::from_secs(60);

/// A loopback Jira that answers every request with one status and body and keeps what it was asked.
struct Jira {
    url: String,
    stop: Arc<AtomicBool>,
    server: JoinHandle<Vec<String>>,
}

impl Jira {
    fn start(status: u16, body: &str) -> Self {
        let body = body.to_string();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + SERVER_LIFETIME;
            let mut requests = Vec::new();
            while !stopped.load(Ordering::Relaxed) {
                assert!(Instant::now() < deadline, "the fixture was never stopped");
                match listener.accept() {
                    Ok((stream, _)) => requests.push(answer(stream, status, &body)),
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(err) => panic!("loopback Jira failed: {err}"),
                }
            }
            requests
        });
        Self { url, stop, server }
    }

    /// Stops the server and returns the requests it got.
    fn finish(self) -> Vec<String> {
        self.stop.store(true, Ordering::Relaxed);
        self.server.join().unwrap()
    }
}

/// Reads one whole request, so that closing the socket cannot reset it, and answers it.
fn answer(stream: TcpStream, status: u16, reply: &str) -> String {
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
    stream.set_write_timeout(Some(IO_TIMEOUT)).unwrap();
    let mut reader = BufReader::new((&stream).take(MAX_REQUEST));
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0, "headers cut off");
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    assert!(length as u64 <= MAX_REQUEST);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    write!(
        &stream,
        "HTTP/1.1 {status} Synthetic\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    )
    .unwrap();
    let target = first.trim_end().trim_end_matches(" HTTP/1.1");
    format!("{target} {}", String::from_utf8(body).unwrap())
}

/// Radar logs its errors under the home folder unless this variable says otherwise. The bridge
/// passes its own environment on, so the checks run in a child process that has it set.
#[test]
#[ignore = "requires TED_TEST_RADAR_BIN pointing to current Radar executable"]
fn real_radar_answers_mean_the_same_to_ted() {
    const CHILD: &str = "TED_TEST_PAIRED_CHILD";
    if std::env::var_os(CHILD).is_some() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            check_write_errors().await;
            check_status_history().await;
        });
        return;
    }
    let logs = tempfile::tempdir().unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "real_radar_answers_mean_the_same_to_ted",
            "--ignored",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("TED_TOOLS_LOG_DIR", logs.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // Radar's errors did land in the folder of this test.
    assert!(std::fs::read_dir(logs.path()).unwrap().next().is_some());
}

fn radar_config() -> RadarConfig {
    RadarConfig {
        executable: PathBuf::from(
            std::env::var_os("TED_TEST_RADAR_BIN").expect("TED_TEST_RADAR_BIN"),
        ),
        timeout_seconds: 30,
        max_output_bytes: 4096,
        no_daemon: true,
    }
}

fn write_settings(dir: &std::path::Path, url: &str) {
    let settings = serde_json::json!({
        "active_profile": "default",
        "network": { "accept_invalid_certs": false, "timeout_seconds": 5, "bypass_proxy": true },
        "cache": { "enabled": false },
        "profiles": { "default": { "jira": { "url": url, "token": "synthetic" } } }
    });
    std::fs::write(dir.join("settings.json"), settings.to_string()).unwrap();
}

/// TED decides from this whether a deploy whose answer was lost ever started.
async fn check_status_history() {
    let cfg = radar_config();
    for (total, complete) in [(1, true), (2, false)] {
        let issue = serde_json::json!({
            "key": "DEMO-1",
            "fields": { "status": { "id": "3", "name": "Deploying" } },
            "changelog": { "startAt": 0, "maxResults": 1, "total": total, "histories": [{
                "id": "101", "created": "2026-12-01T10:00:00.000+0000", "items": [
                    { "field": "status", "fieldtype": "jira", "from": "1", "to": "3", "toString": "Deploying" }
                ]
            }]}
        });
        let jira = Jira::start(200, &issue.to_string());
        let cwd = tempfile::tempdir().unwrap();
        write_settings(cwd.path(), &jira.url);
        let data = RadarBridge::new(&cfg, cwd.path())
            .read(ReadRequest::JiraStatusHistory { key: "DEMO-1" })
            .await
            .unwrap();
        assert_eq!(
            jira.finish(),
            ["GET /rest/api/2/issue/DEMO-1?fields=status&expand=changelog "]
        );
        assert_eq!(data["complete"], complete);
        assert_eq!(data["last_id"], 101);
        assert_eq!(data["status"]["id"], "3");
        assert_eq!(data["changes"][0]["id"], 101);
        assert_eq!(data["changes"][0]["to"], "3");
    }
}

async fn check_write_errors() {
    let cfg = radar_config();
    for (status, refused, rate_limited) in [
        (Some(400), true, false),
        (Some(403), true, false),
        (Some(409), false, false),
        (Some(429), true, true),
        (Some(500), false, false),
        (None, false, false),
    ] {
        let cwd = tempfile::tempdir().unwrap();
        let jira = status.map(|status| Jira::start(status, BODY));
        let url = match &jira {
            Some(jira) => jira.url.clone(),
            // A port that was free a moment ago: nobody listens.
            None => format!(
                "http://{}",
                TcpListener::bind("127.0.0.1:0")
                    .unwrap()
                    .local_addr()
                    .unwrap()
            ),
        };
        write_settings(cwd.path(), &url);
        let result = RadarBridge::new(&cfg, cwd.path())
            .write(WriteRequest::JiraTransition {
                key: "DEMO-1",
                transition_id: "21",
                fields: None,
            })
            .await;
        // One write, sent once: a repeated one would make the status say nothing about the first.
        if let Some(jira) = jira {
            assert_eq!(
                jira.finish(),
                [r#"POST /rest/api/2/issue/DEMO-1/transitions {"transition":{"id":"21"}}"#],
                "{status:?}"
            );
        }
        let error = result.unwrap_err();
        let Some(RadarError::Exit {
            http_status,
            attested,
            stderr,
            ..
        }) = error.downcast_ref()
        else {
            panic!("{status:?}: {error:#}");
        };
        assert_eq!(*http_status, status, "{stderr}");
        assert!(attested, "{stderr}");
        assert!(stderr.starts_with("Error: "), "{stderr}");
        // Only the quoted envelope is left for people; radar's own is taken off.
        let quoted = usize::from(status.is_some());
        assert_eq!(stderr.matches("radar_error").count(), quoted, "{stderr}");
        assert_eq!(RadarError::is_refused(&error), refused, "{status:?}");
        assert_eq!(
            RadarError::is_rate_limited(&error),
            rate_limited,
            "{status:?}"
        );
    }
}
