//! Exact, read-only PR activity observations through real CLI and STDIO MCP.
//! Every request targets a local synthetic fixture.
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(15);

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

async fn cli(dir: &Path, pr: u64, complete: bool) -> std::process::Output {
    let mut cmd = command(dir);
    cmd.args([
        "bb",
        "pr-comments",
        "--project",
        "DEMO",
        "--repo",
        "fixture",
        "--pr",
        &pr.to_string(),
    ]);
    if complete {
        cmd.arg("--complete");
    }
    timeout(LIMIT, cmd.output()).await.unwrap().unwrap()
}

fn call(id: u64, pr: u64, complete: Option<Value>) -> Value {
    let mut args = json!({"project":"DEMO","repo":"fixture","pr":pr});
    if let Some(complete) = complete {
        args["complete"] = complete;
    }
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"bitbucket_pr_comments","arguments":args}})
}

fn result_json(response: &Value) -> Value {
    assert_eq!(response["result"]["isError"], false, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn page(pr: u64, start: u64) -> Value {
    let mut page = json!({
        "values":[{"id":start+1,"action":"COMMENTED","comment":{"text":"synthetic review"}}],
        "start":start,"size":1,"limit":100,"isLastPage":true
    });
    match pr {
        7 | 9 if start == 0 => {
            page["isLastPage"] = json!(false);
            page["nextPageStart"] = json!(9);
        }
        9 => page["values"][0]["id"] = json!(1), // duplicate across pages
        8 | 12 => {
            page.as_object_mut().unwrap().remove("isLastPage");
        }
        10 => page["_radar_cache"] = json!({"status":"stale"}),
        11 => {
            page["isLastPage"] = json!(false);
            page["nextPageStart"] = json!(start + 1); // force the page budget
        }
        _ => {}
    }
    page
}

#[tokio::test]
async fn complete_activity_cli_mcp_parity_and_legacy_default() {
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
    let mut expected_calls = vec![(7, 0), (7, 9), (8, 0), (9, 0), (9, 9), (10, 0)];
    expected_calls.extend((0..20).map(|start| (11, start)));
    expected_calls.push((12, 0));
    expected_calls.extend(expected_calls.clone());
    expected_calls.push((12, 0)); // explicit false, in addition to omitted
    let server = tokio::spawn(async move {
        for (pr, start) in expected_calls {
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
                format!("/rest/api/1.0/projects/DEMO/repos/fixture/pull-requests/{pr}/activities")
            );
            let query: std::collections::HashMap<_, _> = parsed.query_pairs().collect();
            assert_eq!(query.len(), 2);
            assert_eq!(query["start"], start.to_string());
            assert_eq!(query["limit"], "100");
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
            let body = page(pr, start).to_string();
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            timeout(LIMIT, writer.write_all(response.as_bytes()))
                .await
                .unwrap()
                .unwrap();
            writer.shutdown().await.unwrap();
        }
        // No extra reads on invalid booleans or over-budget pagination.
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
        .find(|tool| tool["name"] == "bitbucket_pr_comments")
        .unwrap();
    assert_eq!(tool["access"], "read");
    assert_eq!(tool["effect"], "remote_read");

    let successful = cli(dir, 7, true).await;
    assert!(
        successful.status.success(),
        "{}",
        String::from_utf8_lossy(&successful.stderr)
    );
    let expected_json: Value = serde_json::from_slice(&successful.stdout).unwrap();
    assert_eq!(
        expected_json,
        json!({
            "activities":[page(7,0)["values"][0],page(7,9)["values"][0]],
            "exact_complete":true
        })
    );
    for (pr, error) in [
        (8, "pagination metadata missing"),
        (9, "Duplicate"),
        (10, "stale"),
        (11, "page limit reached"),
    ] {
        let incomplete = cli(dir, pr, true).await;
        assert_eq!(incomplete.status.code(), Some(1));
        assert!(incomplete.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&incomplete.stderr).contains(error),
            "{pr}: {}",
            String::from_utf8_lossy(&incomplete.stderr)
        );
    }
    let legacy = cli(dir, 12, false).await;
    assert!(legacy.status.success());
    let legacy_json: Value = serde_json::from_slice(&legacy.stdout).unwrap();
    assert_eq!(legacy_json, json!({"activities":[page(12,0)["values"][0]]}));

    let mut mcp = command(dir)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        call(2, 7, Some(json!(true))),
        call(3, 8, Some(json!(true))),
        call(4, 9, Some(json!(true))),
        call(5, 10, Some(json!(true))),
        call(6, 11, Some(json!(true))),
        call(7, 12, None),
        call(8, 12, Some(json!(false))),
        call(9, 12, Some(json!("true"))),
        call(10, 12, Some(Value::Null)),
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
        .find(|tool| tool["name"] == "bitbucket_pr_comments")
        .unwrap();
    assert_eq!(
        spec["inputSchema"]["properties"]["complete"]["type"],
        "boolean"
    );
    assert_eq!(
        spec["inputSchema"]["properties"]["complete"]["default"],
        false
    );
    assert_eq!(
        spec["inputSchema"]["required"],
        json!(["project", "repo", "pr"])
    );
    assert_eq!(result_json(&responses[1]), expected_json);
    for (response, error) in responses[2..6].iter().zip([
        "pagination metadata missing",
        "Duplicate",
        "stale",
        "page limit reached",
    ]) {
        assert_eq!(response["result"]["isError"], true);
        assert!(
            response["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains(error),
            "{response}"
        );
    }
    assert_eq!(result_json(&responses[6]), legacy_json);
    assert_eq!(result_json(&responses[7]), legacy_json);
    for response in &responses[8..] {
        assert_eq!(response["result"]["isError"], true);
        assert!(response["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("boolean"));
    }
    finished.send(()).unwrap();
    timeout(LIMIT, server).await.unwrap().unwrap();
}
