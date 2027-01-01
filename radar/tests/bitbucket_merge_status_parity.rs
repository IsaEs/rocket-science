//! Read-only merge-status capability parity using real Radar CLI and STDIO MCP.
//! Every request targets an isolated loopback fixture; no real credentials.
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(15);

fn fixture_command(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_radar"));
    command.current_dir(dir).env_clear().kill_on_drop(true);
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "TMP",
        "TEMP",
    ] {
        command.env(name, dir);
    }
    for name in ["SystemRoot", "WINDIR", "COMSPEC"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.env("RADAR_SETTINGS_PATH", dir.join("settings.json"));
    command.env("TED_TOOLS_LOG_DIR", dir.join("logs"));
    command.args(["--no-daemon", "--fresh", "--json"]);
    command
}

async fn cli(dir: &Path, pr: &str) -> std::process::Output {
    timeout(
        LIMIT,
        fixture_command(dir)
            .args([
                "bb",
                "merge-status",
                "--project",
                "DEMO",
                "--repo",
                "fixture",
                "--pr",
                pr,
            ])
            .output(),
    )
    .await
    .unwrap()
    .unwrap()
}

fn call(id: u64, args: Value) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "method":"tools/call", "params":{"name":"bitbucket_merge_status","arguments":args}})
}

fn result_json(response: &Value) -> Value {
    assert_eq!(response["result"]["isError"], false, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn bitbucket_merge_status_cli_mcp_observations_match() {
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
    let expected = json!({"canMerge":false,"conflicted":true,"vetoes":[{"summaryMessage":"fixture conflict"}],"fixture_field":"preserved"});
    let expected_server = expected.clone();
    let (finished, complete) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        // Three CLI calls and the same three MCP calls. Malformed parameters
        // must not dispatch a seventh query, and none may use a write method.
        let mut calls = Vec::new();
        for _ in 0..6 {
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
            let path = parts.next().unwrap();
            let pr = path
                .strip_prefix("/rest/api/1.0/projects/DEMO/repos/fixture/pull-requests/")
                .unwrap()
                .strip_suffix("/merge")
                .unwrap();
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
                assert!(headers.len() < 16_384);
            }
            assert!(headers.contains("authorization: bearer synthetic-token"));
            calls.push(pr.to_string());
            let (status, body) = match pr {
                "7" => ("200 OK", expected_server.clone()),
                "8" => (
                    "403 Forbidden",
                    json!({"errors":[{"message":"fixture refused"}]}),
                ),
                "9" => ("200 OK", json!({"unknown":"fixture missing evidence"})),
                other => panic!("Unexpected PR {other}"),
            };
            let body = body.to_string();
            timeout(LIMIT, writer.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes())).await.unwrap().unwrap();
            writer.shutdown().await.unwrap();
        }
        assert_eq!(calls, ["7", "8", "9", "7", "8", "9"]);
        // Keep accepting until the real client has exited. Any attempt to
        // dispatch malformed arguments is a test failure, not a server timeout.
        tokio::select! {
            biased;
            incoming = listener.accept() => panic!("Unexpected extra dispatch: {incoming:?}"),
            done = complete => done.unwrap(),
        }
    });

    let capability = timeout(LIMIT, fixture_command(dir).arg("capabilities").output())
        .await
        .unwrap()
        .unwrap();
    assert!(capability.status.success());
    let inventory: Value = serde_json::from_slice(&capability.stdout).unwrap();
    let tool = inventory["mcp_tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "bitbucket_merge_status")
        .unwrap();
    assert_eq!(tool["access"], "read");
    assert_eq!(tool["effect"], "remote_read");
    let ok = cli(dir, "7").await;
    assert!(ok.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&ok.stdout).unwrap(),
        expected
    );
    let denied = cli(dir, "8").await;
    assert_eq!(denied.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&denied.stderr).contains("fixture refused"));
    assert!(denied.stdout.is_empty());
    let incomplete = cli(dir, "9").await;
    assert!(incomplete.status.success());
    let incomplete_json: Value = serde_json::from_slice(&incomplete.stdout).unwrap();
    assert_eq!(
        incomplete_json,
        json!({"unknown":"fixture missing evidence"})
    );

    let mut child = fixture_command(dir)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        call(2, json!({"project":"DEMO","repo":"fixture","pr":7})),
        call(3, json!({"project":"DEMO","repo":"fixture","pr":8})),
        call(4, json!({"project":"DEMO","repo":"fixture","pr":9})),
        call(5, json!({"project":"DEMO","repo":"fixture","pr":"7"})),
        call(6, json!({"project":"DEMO","repo":"fixture","pr":-1})),
        call(
            7,
            json!({"project":"DEMO","repo":"fixture","pr":7,"merge":true}),
        ),
        call(8, json!({"project":"DEMO","repo":"fixture"})),
    ];
    let mut input = child.stdin.take().unwrap();
    let mut lines = requests
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    lines.push('\n');
    timeout(LIMIT, input.write_all(lines.as_bytes()))
        .await
        .unwrap()
        .unwrap();
    drop(input);
    let output = timeout(LIMIT, child.wait_with_output())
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
    let listed = responses[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "bitbucket_merge_status")
        .unwrap();
    assert_eq!(
        listed["inputSchema"]["required"],
        json!(["project", "repo", "pr"])
    );
    assert_eq!(listed["inputSchema"]["additionalProperties"], false);
    assert_eq!(result_json(&responses[1]), expected);
    assert_eq!(responses[2]["result"]["isError"], true);
    assert!(responses[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("fixture refused"));
    assert_eq!(result_json(&responses[3]), incomplete_json);
    for response in &responses[4..] {
        assert_eq!(response["result"]["isError"], true, "{response}");
    }
    finished.send(()).unwrap();
    timeout(LIMIT, server).await.unwrap().unwrap();
}
