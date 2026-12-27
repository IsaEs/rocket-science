//! The request pist sends when a service crashes, against a real daemon: right token and
//! loopback Origin start exactly one run; a missing token or a foreign Origin is refused.
use serde_json::json;
use std::time::Duration;
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Same bytes as `pist::ted_link::request` (keep in step with pist/src/ted_link.rs).
fn pist_request(port: u16, token: &str, origin: Option<&str>, body: &str) -> String {
    let authority = format!("127.0.0.1:{port}");
    let origin = origin.map_or(String::new(), |o| format!("Origin: {o}\r\n"));
    format!(
        "POST /api/workflow/trigger HTTP/1.1\r\nHost: {authority}\r\n{origin}X-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

async fn send(port: u16, request: String) -> (u16, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, text.split_once("\r\n\r\n").unwrap().1.to_owned())
}

async fn start(
    root: &std::path::Path,
    cfg: &str,
) -> (
    String,
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<anyhow::Result<daemon::Exit>>,
) {
    let cfg_path = root.join("ted.toml");
    std::fs::write(&cfg_path, cfg).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(cfg).unwrap(),
            config_path: cfg_path,
            radar_cwd: root.to_owned(),
            state_dir: root.join("state"),
            open_browser: false,
            keep_session: false,
        },
        ready_tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    (
        url.split_once("#token=").unwrap().1.to_owned(),
        stop_tx,
        server,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pist_crash_request_starts_one_run_and_foreign_requests_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let wf = root.path().join("workflows");
    std::fs::create_dir_all(&wf).unwrap();
    std::fs::write(
        wf.join("crash.toml"),
        r#"
version = 1
id = "crash-note"
[[triggers]]
type = "event"
source = "pist.service_crashed"
[[steps]]
id = "name"
action = { type = "extract", from = "${event.service}", pattern = "[a-z-]+" }
"#,
    )
    .unwrap();
    std::fs::write(
        wf.join("slow.toml"),
        r#"
version = 1
id = "slow-poll"
[[triggers]]
type = "event"
source = "jira.assigned"
[[steps]]
id = "name"
action = { type = "extract", from = "${event.key}", pattern = "[a-z-]+" }
"#,
    )
    .unwrap();

    // Real Radar subprocess blocks the actual daemon tick for >5 seconds.
    let src = root.path().join("slow-radar.rs");
    let fake = root
        .path()
        .join(if cfg!(windows) { "radar.exe" } else { "radar" });
    std::fs::write(
        &src,
        r##"
fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.iter().any(|a| a == "search") {
        std::fs::write("slow-started","yes").unwrap();
        let until = std::time::Instant::now()+std::time::Duration::from_secs(20);
        while !std::path::Path::new("release-poll").exists() && std::time::Instant::now()<until {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        println!("{}", r#"{"issues":[]}"#);
    } else { println!("{{}}"); }
}
"##,
    )
    .unwrap();
    assert!(
        std::process::Command::new("rustc")
            .arg(&src)
            .arg("-o")
            .arg(&fake)
            .status()
            .unwrap()
            .success()
    );
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let cfg = format!(
        "version=1\n[radar]\nexecutable='{}'\nno_daemon=true\n[workflows]\ndirectory='workflows'\nrunner=true\nevent_sources=['jira.assigned']\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nauto_send=false\nnotify=false\nrun_at='23:59'\n[update]\nenabled=false\n",
        fake.display()
    );
    let (token, stop_tx, server) = start(root.path(), &cfg).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !root.path().join("slow-started").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let body=json!({"trigger":"pist.service_crashed","inputs":{"profile":"dev","service":"payment-api","detail":"exit 1","at":"1"}}).to_string();
    let origin = format!("http://127.0.0.1:{port}");
    let runs = ted::workflow_run::RunStore::new(&root.path().join("state"));
    let (status, reply) = tokio::time::timeout(
        Duration::from_secs(2),
        send(port, pist_request(port, &token, Some(&origin), &body)),
    )
    .await
    .unwrap();
    assert_eq!(status, 202, "{reply}");
    let accepted: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(accepted["status"], "queued");
    assert_eq!(accepted["duplicate"], false);
    let id = accepted["event"].as_str().unwrap().to_owned();
    assert!(
        root.path()
            .join(format!("state/workflow-events/pending/{id}.json"))
            .exists()
    );
    let (status, reply) = send(port, pist_request(port, &token, Some(&origin), &body)).await;
    assert_eq!(status, 202);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&reply).unwrap()["duplicate"],
        true
    );
    // Prior implementation timed out at 5s and lost the event.
    tokio::time::sleep(Duration::from_millis(5300)).await;
    assert!(runs.list().unwrap().is_empty());
    assert!(
        root.path()
            .join(format!("state/workflow-events/pending/{id}.json"))
            .exists()
    );
    // No foreign/unauthenticated event may be added.
    assert_eq!(
        send(port, pist_request(port, &token, None, &body)).await.0,
        403
    );
    assert_eq!(
        send(
            port,
            pist_request(port, &token, Some("http://evil.example"), &body)
        )
        .await
        .0,
        403
    );
    assert_eq!(
        send(port, pist_request(port, "wrong", Some(&origin), &body))
            .await
            .0,
        401
    );

    // Stop during the blocked tick, then restart the same state directory.
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    std::fs::write(root.path().join("release-poll"), "yes").unwrap();
    let (token, stop_tx, server) = start(root.path(), &cfg).await;
    tokio::time::timeout(Duration::from_secs(8), async {
        while !root
            .path()
            .join(format!("state/workflow-events/receipts/{id}.json"))
            .exists()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(runs.list().unwrap().len(), 1);
    let received = runs.list().unwrap().pop().unwrap();
    assert_eq!(received.workflow, "crash-note");
    assert!(received.status.is_final());
    let (status, reply) = send(port, pist_request(port, &token, Some(&origin), &body)).await;
    assert_eq!(status, 202);
    let receipt: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(receipt["event"], id);
    assert_eq!(receipt["status"], "delivered");
    assert_eq!(receipt["duplicate"], true);
    assert_eq!(runs.list().unwrap().len(), 1);
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
