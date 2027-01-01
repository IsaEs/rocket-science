//! Bounded build-status reads via real CLI and STDIO MCP on a synthetic server.
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(30);

fn command(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_radar"));
    cmd.current_dir(dir).env_clear().kill_on_drop(true);
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "TMP",
        "TEMP",
    ] {
        cmd.env(name, dir);
    }
    for name in ["SystemRoot", "WINDIR", "COMSPEC"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd.env("RADAR_SETTINGS_PATH", dir.join("settings.json"));
    cmd.env("TED_TOOLS_LOG_DIR", dir.join("logs"));
    cmd.args(["--no-daemon", "--json"]);
    cmd
}

async fn cli(dir: &Path, commit: &str, all: bool) -> std::process::Output {
    let mut cmd = command(dir);
    cmd.args(["bb", "builds", commit]);
    if all {
        cmd.arg("--all");
    }
    timeout(LIMIT, cmd.output()).await.unwrap().unwrap()
}

fn call(id: u64, commit: &str, all: Option<Value>) -> Value {
    let mut args = json!({"commit":commit});
    if let Some(all) = all {
        args["all"] = all;
    }
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"bitbucket_builds","arguments":args}})
}

fn result_json(response: &Value) -> Value {
    assert_eq!(response["result"]["isError"], false, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn page(commit: &str, start: Option<u64>) -> Value {
    let Some(start) = start else {
        // Legacy callers receive the upstream shape, not a fabricated complete list.
        return json!({"values":[{"key":"one","state":"INPROGRESS"}], "start":0, "size":1,
                      "isLastPage":false, "nextPageStart":3, "custom":"preserved"});
    };
    let mut page = json!({"values":[{"key":format!("ci{start}"),"state":"INPROGRESS"}],
                          "start":start,"size":1,"isLastPage":true});
    match commit {
        "abc1" | "abc2" | "abc3" | "abc4" if start == 0 => {
            page["isLastPage"] = json!(false);
            page["nextPageStart"] = json!(3);
        }
        "abc2" => {
            page.as_object_mut().unwrap().remove("isLastPage");
        }
        "abc3" => {
            page["_radar_cache"] = json!({"status":"stale"});
        }
        "abc4" => {
            page["start"] = json!(start + 10);
        }
        "abc5" => {
            page["isLastPage"] = json!(false);
            page["nextPageStart"] = json!(start + 1); // never completes within budget
        }
        _ => {}
    }
    page
}

#[tokio::test]
async fn all_builds_cli_mcp_parity_and_legacy_default() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::fs::write(
        dir.join("settings.json"),
        json!({
            "active_profile":"fixture",
            "profiles":{"fixture":{"bitbucket":{"url":url,"token":"synthetic-token"}}},
            "network":{"accept_invalid_certs":false,"timeout_seconds":3,"bypass_proxy":true},
            "cache":{"enabled":false}
        })
        .to_string(),
    )
    .unwrap();
    let (finished, complete) = tokio::sync::oneshot::channel();
    let mut expected = Vec::new();
    for commit in ["abc1", "abc2", "abc3", "abc4"] {
        expected.extend([(commit, Some(0)), (commit, Some(3))]);
    }
    expected.extend((0..50).map(|start| ("abc5", Some(start))));
    expected.push(("abc6", None));
    expected.extend(expected.clone());
    expected.push(("abc6", None)); // explicit false as well as omitted
    let server = tokio::spawn(async move {
        for (commit, start) in expected {
            let (stream, _) = timeout(LIMIT, listener.accept()).await.unwrap().unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut reader = BufReader::new(reader);
            let mut first = String::new();
            timeout(LIMIT, reader.read_line(&mut first))
                .await
                .unwrap()
                .unwrap();
            let mut parts = first.split_whitespace();
            assert_eq!(parts.next(), Some("GET"));
            let target = parts.next().unwrap();
            let parsed = reqwest::Url::parse(&format!("http://fixture{target}")).unwrap();
            assert_eq!(
                parsed.path(),
                format!("/rest/build-status/1.0/commits/{commit}")
            );
            let query: std::collections::HashMap<_, _> = parsed.query_pairs().collect();
            if let Some(start) = start {
                assert_eq!(query.len(), 2);
                assert_eq!(query["start"], start.to_string());
                assert_eq!(query["limit"], "100");
            } else {
                assert!(query.is_empty());
            }
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                if timeout(LIMIT, reader.read_line(&mut line))
                    .await
                    .unwrap()
                    .unwrap()
                    == 0
                    || line == "\r\n"
                {
                    break;
                }
                headers.push_str(&line.to_ascii_lowercase());
                assert!(headers.len() < 16384);
            }
            assert!(headers.contains("authorization: bearer synthetic-token"));
            let body = page(commit, start).to_string();
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            timeout(LIMIT, writer.write_all(response.as_bytes()))
                .await
                .unwrap()
                .unwrap();
            writer.shutdown().await.unwrap();
        }
        tokio::select! {
            biased;
            incoming = listener.accept() => panic!("Unexpected extra dispatch: {incoming:?}"),
            done = complete => done.unwrap(),
        }
    });

    let capability = timeout(LIMIT, command(dir).arg("capabilities").output())
        .await
        .unwrap()
        .unwrap();
    assert!(capability.status.success());
    let inventory: Value = serde_json::from_slice(&capability.stdout).unwrap();
    let tool = inventory["mcp_tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "bitbucket_builds")
        .unwrap();
    assert_eq!(tool["access"], "read");
    assert_eq!(tool["effect"], "remote_read");

    let success = cli(dir, "abc1", true).await;
    assert!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    let expected_json: Value = serde_json::from_slice(&success.stdout).unwrap();
    assert_eq!(
        expected_json,
        json!({
            "values":[page("abc1",Some(0))["values"][0],page("abc1",Some(3))["values"][0]],
            "size":2,"start":0,"isLastPage":true
        })
    );
    let errors = [
        ("abc2", "isLastPage"),
        ("abc3", "stale"),
        ("abc4", "start does not match"),
        ("abc5", "50 sayfadan fazla"),
    ];
    for (commit, expected) in errors {
        let rejected = cli(dir, commit, true).await;
        assert_eq!(rejected.status.code(), Some(1));
        assert!(rejected.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains(expected),
            "{commit}: {}",
            String::from_utf8_lossy(&rejected.stderr)
        );
    }
    for invalid in ["not-a-hash", " "] {
        let rejected = cli(dir, invalid, true).await;
        assert_eq!(rejected.status.code(), Some(1));
        assert!(rejected.stdout.is_empty());
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("hexadecimal"));
    }
    let legacy = cli(dir, "abc6", false).await;
    assert!(legacy.status.success());
    let legacy_json: Value = serde_json::from_slice(&legacy.stdout).unwrap();
    assert_eq!(legacy_json, page("abc6", None));

    let mut mcp = command(dir)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        call(2, "abc1", Some(json!(true))),
        call(3, "abc2", Some(json!(true))),
        call(4, "abc3", Some(json!(true))),
        call(5, "abc4", Some(json!(true))),
        call(6, "abc5", Some(json!(true))),
        call(7, "abc6", None),
        call(8, "abc6", Some(json!(false))),
        call(9, "abc6", Some(json!("true"))),
        call(10, "abc6", Some(Value::Null)),
        call(11, "not-a-hash", Some(json!(true))),
    ];
    let mut input = mcp.stdin.take().unwrap();
    let lines = requests
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    timeout(LIMIT, input.write_all(format!("{lines}\n").as_bytes()))
        .await
        .unwrap()
        .unwrap();
    drop(input);
    let output = timeout(LIMIT, mcp.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let responses: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), requests.len());
    let spec = responses[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "bitbucket_builds")
        .unwrap();
    assert_eq!(spec["inputSchema"]["properties"]["all"]["type"], "boolean");
    assert_eq!(spec["inputSchema"]["properties"]["all"]["default"], false);
    assert_eq!(spec["inputSchema"]["required"], json!(["commit"]));
    assert_eq!(result_json(&responses[1]), expected_json);
    for (response, (_, expected)) in responses[2..6].iter().zip(errors) {
        assert_eq!(response["result"]["isError"], true);
        assert!(
            response["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains(expected),
            "{response}"
        );
    }
    assert_eq!(result_json(&responses[6]), legacy_json);
    assert_eq!(result_json(&responses[7]), legacy_json);
    for response in &responses[8..10] {
        assert_eq!(response["result"]["isError"], true);
        assert!(response["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("boolean"));
    }
    assert_eq!(responses[10]["result"]["isError"], true);
    assert!(responses[10]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("hexadecimal"));
    finished.send(()).unwrap();
    timeout(LIMIT, server).await.unwrap().unwrap();
}
