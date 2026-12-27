//! Actual CLI text/JSON and MCP stdio against a loopback OpenShift fixture only.
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    process::Command,
    task::JoinSet,
    time::timeout,
};

const LOG: &str = "2026-12-27T10:00:00.000Z id-42 Türkçe\n";
const LIMIT: usize = 4 * 1024 * 1024;

async fn respond(socket: TcpStream) {
    let (reader, mut writer) = socket.into_split();
    let mut reader = BufReader::new(reader);
    let mut first = String::new();
    reader.read_line(&mut first).await.unwrap();
    assert!(first.starts_with("GET "));
    let path = first.split_whitespace().nth(1).unwrap();
    let url = reqwest::Url::parse(&format!("http://fixture{path}")).unwrap();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
            break;
        }
        headers.push(line.trim().to_ascii_lowercase());
    }
    assert!(headers
        .iter()
        .any(|h| h == "authorization: bearer synthetic-token"));
    assert!(url.path().starts_with("/api/v1/namespaces/fixture/pods"));
    if url.path().ends_with("/pods") {
        let body = json!({"items":[
            {"metadata":{"name":"small"},"status":{"phase":"Running"}},
            {"metadata":{"name":"forbidden"},"status":{"phase":"Running"}}
        ]})
        .to_string();
        writer.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        return;
    }
    let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
    if query.contains_key("timestamps") {
        assert_eq!(query["timestamps"], "true");
        assert!(matches!(&*query["tailLines"], "2000" | "7"));
    } else {
        assert_eq!(query["tailLines"], "7");
        assert_eq!(query["container"], "container-a");
    }
    let pod = url
        .path()
        .trim_end_matches("/log")
        .rsplit('/')
        .next()
        .unwrap();
    match pod {
        "small" => {
            writer
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            // Split a UTF-8 code unit across two HTTP chunks.
            let log = if query.contains_key("timestamps") && query["tailLines"] == "7" {
                "2026-12-27T10:00:00.000Z IllegalStateException: Türkçe 42\n"
            } else {
                LOG
            };
            let split = log.find('ü').unwrap() + 1;
            for bytes in [&log.as_bytes()[..split], &log.as_bytes()[split..]] {
                writer
                    .write_all(format!("{:x}\r\n", bytes.len()).as_bytes())
                    .await
                    .unwrap();
                writer.write_all(bytes).await.unwrap();
                writer.write_all(b"\r\n").await.unwrap();
            }
            writer.write_all(b"0\r\n\r\n").await.unwrap();
        }
        "too-large" => {
            writer.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\nprivate-body",LIMIT+1).as_bytes()).await.unwrap();
        }
        "chunked-large" => {
            writer
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            let chunk = vec![b'x'; 128 * 1024];
            for _ in 0..(LIMIT / chunk.len()) {
                if writer
                    .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                    .await
                    .is_err()
                    || writer.write_all(&chunk).await.is_err()
                    || writer.write_all(b"\r\n").await.is_err()
                {
                    return;
                }
            }
            let _ = writer.write_all(b"1\r\ny\r\n0\r\n\r\n").await;
        }
        "forbidden" => {
            writer.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 999999999\r\nConnection: close\r\n\r\nprivate-body").await.unwrap();
        }
        _ => panic!("unexpected fixture pod"),
    }
}

fn command(fixture: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_radar"));
    cmd.current_dir(fixture)
        .env("RADAR_SETTINGS_PATH", fixture.join("settings.json"))
        .args(["--fresh", "--no-daemon"])
        .kill_on_drop(true);
    cmd
}
async fn cli_log(fixture: &Path, pod: &str) -> std::process::Output {
    timeout(
        Duration::from_secs(20),
        command(fixture)
            .args([
                "--json",
                "oc",
                "logs",
                pod,
                "--tail",
                "7",
                "--container",
                "container-a",
            ])
            .output(),
    )
    .await
    .unwrap()
    .unwrap()
}
async fn mcp(fixture: &Path, name: &str, args: Value) -> Value {
    let mut child = command(fixture)
        .args(["--json", "mcp", "--cwd"])
        .arg(fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(format!("{}\n",json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})).as_bytes()).await.unwrap();
    drop(input);
    let out = timeout(Duration::from_secs(20), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let response: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(response["id"], 1);
    response["result"].clone()
}
fn mcp_log_args(pod: &str) -> Value {
    json!({"pod":pod,"tail":7,"container":"container-a"})
}
fn mcp_text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

#[tokio::test]
async fn cli_and_mcp_keep_exact_small_logs_and_explicit_bounded_partial_trace() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let fixture = tempfile::tempdir().unwrap();
    std::fs::write(fixture.path().join("settings.json"),json!({
        "active_profile":"fixture",
        "profiles":{"fixture":{"openshift":{"url":url,"token":"synthetic-token","default_namespace":"fixture"}}},
        "network":{"accept_invalid_certs":false,"timeout_seconds":5,"bypass_proxy":true},
        "cache":{"enabled":false}
    }).to_string()).unwrap();
    // Four log scenarios twice + five aggregate calls with list and two pod reads.
    let server = tokio::spawn(async move {
        let mut handlers = JoinSet::new();
        for _ in 0..23 {
            let (sock, _) = listener.accept().await.unwrap();
            handlers.spawn(respond(sock));
        }
        while let Some(result) = handlers.join_next().await {
            result.unwrap();
        }
    });
    let out = cli_log(fixture.path(), "small").await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let cli: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(cli["logs"], LOG);
    let result = mcp(fixture.path(), "oc_logs", mcp_log_args("small")).await;
    assert_eq!(result["isError"], false);
    assert_eq!(
        serde_json::from_str::<Value>(mcp_text(&result)).unwrap(),
        cli
    );
    for (pod, error) in [
        ("too-large", "bayt sınırını aştı"),
        ("chunked-large", "bayt sınırını aştı"),
        ("forbidden", "403"),
    ] {
        let out = cli_log(fixture.path(), pod).await;
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(error), "{stderr}");
        assert!(!stderr.contains("private-body"));
        assert!(out.stdout.is_empty());
        let result = mcp(fixture.path(), "oc_logs", mcp_log_args(pod)).await;
        assert_eq!(result["isError"], true);
        assert!(mcp_text(&result).contains(error));
        assert!(!mcp_text(&result).contains("private-body"));
    }
    let out = timeout(
        Duration::from_secs(20),
        command(fixture.path())
            .args(["--json", "trace", "id-42"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let cli: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(cli["openshift"]["status"], "ok");
    assert_eq!(cli["openshift"]["complete"], false);
    assert_eq!(cli["openshift"]["pods_scanned"], 2);
    assert_eq!(cli["openshift"]["pods_succeeded"], 1);
    assert!(cli["openshift"]["failed_pods"][0]["error"]
        .as_str()
        .unwrap()
        .contains("403"));
    assert!(!cli.to_string().contains("private-body"));
    assert_eq!(cli["matches"], 1);
    assert_eq!(cli["timeline"][0]["message"], "id-42 Türkçe");
    let result = mcp(fixture.path(), "radar_trace", json!({"id":"id-42"})).await;
    assert_eq!(result["isError"], false);
    assert_eq!(
        serde_json::from_str::<Value>(mcp_text(&result)).unwrap(),
        cli
    );
    let out = timeout(
        Duration::from_secs(20),
        command(fixture.path()).args(["trace", "no-match"]).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("kısmi kanıt"), "{text}");
    assert!(text.contains("eşleşme olmadığı doğrulanamadı"), "{text}");
    assert!(!text.contains("private-body"));
    assert!(!text.contains("Eşleşen kayıt yok."));
    // Exceptions is CLI-only today and its existing grouping stays intact.
    let out = timeout(
        Duration::from_secs(20),
        command(fixture.path())
            .args([
                "--json",
                "oc",
                "exceptions",
                "small",
                "forbidden",
                "--tail",
                "7",
            ])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["total"], 1);
    assert_eq!(report["groups_total"], 1);
    assert_eq!(report["groups"][0]["class"], "IllegalStateException");
    assert_eq!(report["groups"][0]["sources"], json!(["small"]));
    assert_eq!(report["pods_succeeded"], 1);
    assert_eq!(report["pods_attempted"], 2);
    assert_eq!(report["complete"], false);
    assert!(report["failed_pods"][0]["error"]
        .as_str()
        .unwrap()
        .contains("403"));
    assert!(!report.to_string().contains("private-body"));
    let out = timeout(
        Duration::from_secs(20),
        command(fixture.path())
            .args([
                "oc",
                "exceptions",
                "small",
                "forbidden",
                "--tail",
                "7",
                "--grep",
                "no-match",
            ])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("Kısmi kanıt"), "{text}");
    assert!(text.contains("exception olmadığı doğrulanamadı"), "{text}");
    assert!(stderr.contains("403"), "{stderr}");
    assert!(!stderr.contains("private-body"));
    timeout(Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap();
}
