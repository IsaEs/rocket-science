//! Real UI-save, CLI, STDIO MCP and authenticated HTTP saved report provenance.
//! Synthetic local Radar process; no external calls.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn fake_radar(dir: &Path) -> PathBuf {
    let exe = dir.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args([
                "--edition=2021",
                "tests/fixtures/fake-graylog-provenance-radar.rs",
                "-o"
            ])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    exe
}

fn cli(cfg: &Path, cwd: &Path, group: &str, args: &[&str]) -> Result<Value, String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
    cmd.args([group, "--config"])
        .arg(cfg)
        .env("TED_TOOLS_LOG_DIR", cwd.join("error-logs"));
    cmd.arg("--cwd").arg(cwd);
    let out = cmd.args(args).output().unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn rpc(cfg: &Path, cwd: &Path, request: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["mcp", "--config"])
        .arg(cfg)
        .arg("--cwd")
        .arg(cwd)
        .env("TED_TOOLS_LOG_DIR", cwd.join("error-logs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
}

fn mcp(cfg: &Path, cwd: &Path, name: &str, args: Value) -> Result<Value, String> {
    let result = rpc(
        cfg,
        cwd,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
    );
    let body = result["content"][0]["text"].as_str().unwrap();
    if result["isError"] == true {
        Err(body.into())
    } else {
        Ok(serde_json::from_str(body).unwrap())
    }
}

async fn http(port: u16, token: &str, origin: &str, url: &str, body: Option<Value>) -> String {
    let method = if body.is_some() { "POST" } else { "GET" };
    http_method(port, token, origin, url, method, body).await
}
async fn http_method(
    port: u16,
    token: &str,
    origin: &str,
    url: &str,
    method: &str,
    body: Option<Value>,
) -> String {
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let request = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        method,
        url,
        body.len()
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(45), socket.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8(bytes).unwrap()
}
fn parse(response: String) -> Value {
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn digest(v: Value) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(serde_json::to_vec(&v).unwrap()))
}
fn write_json(path: &Path, data: Value) {
    std::fs::write(path, serde_json::to_vec(&data).unwrap()).unwrap();
}
const ENV: &str = "Fixture";
const QUERY: &str = "level:[0 TO 3]";
const FROM: &str = "2026-12-15T10:00:00.000Z";
const TO: &str = "2026-12-15T10:01:00.000Z";
const SOURCE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PRIVATE: &str = "SYNTHETIC_PRIVATE_LOG_OR_NOTE";

async fn run_and_save(port: u16, token: &str, origin: &str) -> Value {
    let job = parse(
        http(
            port,
            token,
            origin,
            "/api/analyzer/run",
            Some(json!({
                "query_id":"errors","environment":ENV,"streams":["s1"],"from":FROM,"to":TO
            })),
        )
        .await,
    );
    let route = format!("/api/analyzer/jobs/{}", job["id"].as_str().unwrap());
    tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            let result = parse(http(port, token, origin, &route, None).await);
            if result["done"] == true {
                assert!(result.get("error").is_none(), "{result}");
                // The detailed authenticated UI still sees its own report evidence,
                // but the in-process seed is never returned for a client to replay.
                assert!(result["result"].get("provenance").is_none());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    parse(
        http(
            port,
            token,
            origin,
            "/api/analyzer/reports",
            Some(json!({
                "job":job["id"],"name":PRIVATE
            })),
        )
        .await,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_report_metadata_requires_current_exact_source_query_stream_and_integrity() {
    use chrono::Datelike;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let radar = fake_radar(root);
    let cfg_path = root.join("ted.toml");
    let state = root.join("state");
    let path = state.join("analyzer-reports.json");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let other_day = (chrono::Local::now().weekday().num_days_from_monday() + 3) % 7 + 1;
    let toml = format!(
        r#"version=1
[radar]
executable={}
no_daemon=true
timeout_seconds=10
[workflows]
directory="workflows"
runner=false
[daemon]
port={port}
state_dir="state"
[worklog]
workdays=[{other_day}]
notify=false
auto_send=false
[update]
enabled=false
[deploy]
enabled=false
[pr_gate]
enabled=false
[jenkins]
enabled=false
[[trace.environments]]
name="{ENV}"
graylog_environment="fixture_source"
mcp_summary=true
streams=[{{id="s1",label="One"}},{{id="s2",label="Two"}}]
[analyzer]
window_seconds=60
min_window_seconds=60
max_requests=1
"#,
        serde_json::to_string(&radar.to_string_lossy()).unwrap()
    );
    std::fs::write(&cfg_path, &toml).unwrap();
    let page = json!({"messages":[{"message":{
        "_id":"synthetic-private-id","timestamp":FROM,
        "full_message":format!("java.lang.IllegalStateException: {PRIVATE}\n\tat x.App.run(App.java:1)"),
        "source":PRIVATE,"url":PRIVATE,"message":PRIVATE
    }}]});
    let mut proved = page.clone();
    proved["_radar_provenance"] = json!({"version":2,"source_id":SOURCE,
        "window_id":digest(json!(["radar-graylog-window-v1",QUERY,FROM,TO,300,"s1"]))});
    write_json(
        &root.join("source.json"),
        json!({"version":2,"source_id":SOURCE}),
    );
    write_json(&root.join("proved-page.json"), proved.clone());
    write_json(&root.join("legacy-page.json"), page);
    let (tx, rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&toml).unwrap(),
            config_path: cfg_path.clone(),
            radar_cwd: root.to_path_buf(),
            state_dir: state.clone(),
            open_browser: false,
            keep_session: false,
        },
        tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1;
    let origin = format!("http://127.0.0.1:{port}");
    let r = run_and_save(port, token, &origin).await;
    let id = r["id"].as_str().unwrap().to_owned();
    let disk = std::fs::read(&path).unwrap();
    assert!(String::from_utf8_lossy(&disk).contains(PRIVATE));
    assert!(
        r.get("provenance").is_none(),
        "private receipt is not a UI payload"
    );
    let stored: Value = serde_json::from_slice(&disk).unwrap();
    assert!(
        stored[0]["provenance"]["immutable_digest"]
            .as_str()
            .is_some()
    );
    let searches = std::fs::read(root.join("searches")).unwrap();
    assert!(String::from_utf8_lossy(&searches).contains("--provenance"));

    let inv_args = json!({"environment":ENV});
    let get_args = json!({"environment":ENV,"id":id});
    let via_cli = cli(
        &cfg_path,
        root,
        "log-inspect",
        &["analyzer-report-inventory", "--env", ENV],
    )
    .unwrap();
    assert_eq!(via_cli["reports"].as_array().unwrap().len(), 1);
    assert_eq!(via_cli["reports"][0]["id"], id);
    assert_eq!(via_cli["reports"][0]["scanned"], 1);
    assert_eq!(via_cli["reports"][0]["provenance_verified"], true);
    assert_eq!(
        via_cli,
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report_inventory",
            inv_args.clone()
        )
        .unwrap()
    );
    assert_eq!(
        via_cli,
        parse(
            http(
                port,
                token,
                &origin,
                "/api/log-inspect/analyzer-report-inventory",
                Some(inv_args.clone())
            )
            .await
        )
    );
    let detail = cli(
        &cfg_path,
        root,
        "log-inspect",
        &["analyzer-report-summary", "--env", ENV, "--id", &id],
    )
    .unwrap();
    assert_eq!(detail["report"], via_cli["reports"][0]);
    assert_eq!(
        detail,
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report_summary",
            get_args.clone()
        )
        .unwrap()
    );
    assert_eq!(
        detail,
        parse(
            http(
                port,
                token,
                &origin,
                "/api/log-inspect/analyzer-report-summary",
                Some(get_args.clone())
            )
            .await
        )
    );
    let serialized = format!("{via_cli}{detail}");
    for forbidden in [
        PRIVATE,
        SOURCE,
        "fixture_source",
        "synthetic-private-id",
        "immutable_digest",
        "query_digest",
        "full_message",
        "notes",
        "s1",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "unexpected {forbidden}: {serialized}"
        );
    }
    assert_eq!(
        std::fs::read(&path).unwrap(),
        disk,
        "reads must not edit saved reports"
    );
    assert_eq!(
        std::fs::read(root.join("searches")).unwrap(),
        searches,
        "report reads must not query Graylog"
    );
    assert!(
        !http(
            port,
            "bad-token",
            &origin,
            "/api/log-inspect/analyzer-report-summary",
            Some(get_args.clone())
        )
        .await
        .starts_with("HTTP/1.1 200")
    );

    // Exact current source change, unknown source, or a different query/stream
    // under the same environment label cannot unlock the saved report.
    let denied = mcp(
        &cfg_path,
        root,
        "ted_analyzer_report_summary",
        json!({"environment":ENV,"id":"1"}),
    )
    .unwrap_err();
    for source in [
        json!({"version":2,"source_id":"b".repeat(64)}),
        json!({"version":99,"source_id":SOURCE}),
        json!({"version":1,"source_id":SOURCE}),
    ] {
        write_json(&root.join("source.json"), source);
        assert_eq!(
            mcp(
                &cfg_path,
                root,
                "ted_analyzer_report_inventory",
                inv_args.clone()
            )
            .unwrap()["reports"],
            json!([])
        );
        assert_eq!(
            mcp(
                &cfg_path,
                root,
                "ted_analyzer_report_summary",
                get_args.clone()
            )
            .unwrap_err(),
            denied
        );
    }
    std::fs::remove_file(root.join("source.json")).unwrap();
    assert_eq!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report_summary",
            get_args.clone()
        )
        .unwrap_err(),
        denied
    );
    write_json(
        &root.join("source.json"),
        json!({"version":2,"source_id":SOURCE}),
    );
    // Source changes during the two-pass metadata read; first observation
    // alone is not enough. Simulate the change only within the fake process.
    write_json(
        &root.join("source2.json"),
        json!({"version":2,"source_id":"b".repeat(64)}),
    );
    assert_eq!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report_inventory",
            inv_args.clone()
        )
        .unwrap()["reports"],
        json!([])
    );
    std::fs::remove_file(root.join("source2.json")).unwrap();
    std::fs::remove_file(root.join("source-seen")).unwrap();
    // A report was deleted during the source observation: do not return the
    // original snapshot. The fake source process models concurrent local edit.
    write_json(&root.join("replace-report-during-source"), json!([]));
    assert_eq!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report_inventory",
            inv_args.clone()
        )
        .unwrap()["reports"],
        json!([])
    );
    std::fs::remove_file(root.join("replace-report-during-source")).unwrap();
    std::fs::write(&path, &disk).unwrap();
    for changed in [
        toml.replace("mcp_summary=true", "mcp_summary=false"),
        toml.replace("fixture_source", "different_source"),
        toml.replace("id=\"s1\"", "id=\"different\""),
        format!(
            "{toml}\n[[analyzer.queries]]\nid=\"errors\"\nlabel=\"Hatalar\"\nquery=\"level:7\"\n"
        ),
    ] {
        // Config changes are a new local CLI/MCP load, not a running daemon refresh.
        std::fs::write(&cfg_path, changed).unwrap();
        assert_eq!(
            mcp(
                &cfg_path,
                root,
                "ted_analyzer_report_inventory",
                inv_args.clone()
            )
            .unwrap()["reports"],
            json!([])
        );
        assert_eq!(
            mcp(
                &cfg_path,
                root,
                "ted_analyzer_report_summary",
                get_args.clone()
            )
            .unwrap_err(),
            denied
        );
    }
    std::fs::write(&cfg_path, &toml).unwrap();

    // Immutable payload or copied digest mutation, duplicate report IDs and
    // missing legacy provenance never expose aggregate metadata.
    let original: Value = serde_json::from_slice(&disk).unwrap();
    for modified in [
        {
            let mut x = original.clone();
            x[0]["scanned"] = json!(99);
            x
        },
        {
            let mut x = original.clone();
            x[0]["provenance"]["capture"]["query_id"] = json!("other");
            x
        },
        {
            let mut x = original.clone();
            // Earlier capture receipts cannot be promoted to strict evidence.
            x[0]["provenance"]["capture"]["version"] = json!(1);
            x
        },
        json!([original[0].clone(), original[0].clone()]),
        {
            let mut x = original.clone();
            x[0].as_object_mut().unwrap().remove("provenance");
            x
        },
    ] {
        write_json(&path, modified);
        assert_eq!(
            mcp(
                &cfg_path,
                root,
                "ted_analyzer_report_inventory",
                inv_args.clone()
            )
            .unwrap()["reports"],
            json!([])
        );
        assert_eq!(
            mcp(
                &cfg_path,
                root,
                "ted_analyzer_report_summary",
                get_args.clone()
            )
            .unwrap_err(),
            denied
        );
    }
    std::fs::write(&path, &disk).unwrap();

    // A new human run cannot become agent-visible if its exact returned window
    // proof is missing or mismatched (even with same environment label).
    let mut mismatch = proved.clone();
    mismatch["_radar_provenance"]["window_id"] = json!("c".repeat(64));
    write_json(&root.join("proved-page.json"), mismatch);
    tokio::time::sleep(Duration::from_millis(2)).await;
    let unverified = run_and_save(port, token, &origin).await;
    assert!(unverified.get("provenance").is_none());
    let stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored[0]["id"], unverified["id"]);
    assert!(stored[0].get("provenance").is_none());
    assert_eq!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report_inventory",
            inv_args.clone()
        )
        .unwrap(),
        via_cli
    );
    let mut old = proved.clone();
    old["_radar_provenance"]["version"] = json!(1);
    write_json(&root.join("proved-page.json"), old);
    tokio::time::sleep(Duration::from_millis(2)).await;
    let old_report = run_and_save(port, token, &origin).await;
    let stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored[0]["id"], old_report["id"]);
    assert!(stored[0].get("provenance").is_none());
    let mut stale = proved;
    stale["_radar_cache"] = json!({"status":"stale"});
    write_json(&root.join("proved-page.json"), stale);
    tokio::time::sleep(Duration::from_millis(2)).await;
    let stale_report = run_and_save(port, token, &origin).await;
    assert!(stale_report.get("provenance").is_none());
    let stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored[0]["id"], stale_report["id"]);
    assert!(stored[0].get("provenance").is_none());
    // Old Radar source-id unavailable: keep legacy human scan, never promote.
    std::fs::remove_file(root.join("source.json")).unwrap();
    tokio::time::sleep(Duration::from_millis(2)).await;
    let legacy = run_and_save(port, token, &origin).await;
    assert!(legacy.get("provenance").is_none());
    let stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored[0]["id"], legacy["id"]);
    assert!(stored[0].get("provenance").is_none());
    write_json(
        &root.join("source.json"),
        json!({"version":2,"source_id":SOURCE}),
    );
    assert_eq!(
        mcp(&cfg_path, root, "ted_analyzer_report_inventory", inv_args).unwrap(),
        via_cli
    );
    // Mutable human annotations stay separate from the immutable run evidence.
    let group_key = r["groups"][0]["key"].as_str().unwrap();
    let patched = parse(
        http_method(
            port,
            token,
            &origin,
            &format!("/api/analyzer/reports/{id}"),
            "PATCH",
            Some(json!({
                "name":PRIVATE,"status":"in-progress","key":group_key,"examined":true,"note":PRIVATE
            })),
        )
        .await,
    );
    assert!(patched.get("provenance").is_none());
    let stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let patched_record = stored
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .unwrap();
    assert_eq!(patched_record["provenance"], original[0]["provenance"]);
    let annotated = mcp(
        &cfg_path,
        root,
        "ted_analyzer_report_summary",
        get_args.clone(),
    )
    .unwrap();
    assert_eq!(annotated["report"]["status"], "in-progress");
    assert_eq!(annotated["report"]["examined"], 1);
    assert!(!annotated.to_string().contains(PRIVATE));

    // Bounded/no-follow local read cannot be widened to linked/huge stores.
    let alias = state.join("alias.json");
    std::fs::hard_link(&path, &alias).unwrap();
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report_inventory",
            json!({"environment":ENV})
        )
        .is_err()
    );
    std::fs::remove_file(alias).unwrap();
    let data = std::fs::read(&path).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(8 * 1024 * 1024 + 1)
        .unwrap();
    assert!(
        mcp(
            &cfg_path,
            root,
            "ted_analyzer_report_inventory",
            json!({"environment":ENV})
        )
        .is_err()
    );
    std::fs::write(&path, data).unwrap();
    let _ = stop_tx.send(());
    server.await.unwrap().unwrap();
}
