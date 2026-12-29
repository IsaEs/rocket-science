//! Actual CLI and MCP dry-runs against synthetic Jira metadata, never a writer.
use serde_json::{json, Value};
use std::{
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
    time::timeout,
};

const TYPES: &str = "/rest/api/2/issue/createmeta/DEMO/issuetypes";
const FIELDS: &str = "/rest/api/2/issue/createmeta/DEMO/issuetypes/10001";
const LEGACY: &str = "/rest/api/2/issue/createmeta";

fn fields() -> Vec<Value> {
    vec![
        json!({"fieldId":"summary","name":"Summary","required":true}),
        json!({"fieldId":"parent","name":"Parent","required":true}),
        json!({"fieldId":"description","name":"Description","required":true}),
        json!({"fieldId":"customfield_42","name":"Content Type","required":true}),
        json!({"fieldId":"customfield_43","name":"Defaulted","required":true,"hasDefaultValue":true}),
        json!({"fieldId":"customfield_44","name":"Points","required":false}),
    ]
}

fn reply(path: &str, scenario: &str) -> (&'static str, &'static str, String) {
    let modern = json!({"id":"10001","name":"Development","subtask":true});
    match path {
        TYPES => {
            let status = match scenario {
                "legacy" | "wrong_project" | "legacy_duplicate" | "legacy_partial" => {
                    "404 Not Found"
                }
                "legacy_405" => "405 Method Not Allowed",
                "forbidden" => "403 Forbidden",
                "server_error" => "500 Internal Server Error",
                "redirect" => "307 Temporary Redirect",
                _ => "200 OK",
            };
            if status != "200 OK" {
                return (
                    status,
                    if scenario == "redirect" {
                        "Location: /redirect-target\r\n"
                    } else {
                        ""
                    },
                    "{}".into(),
                );
            }
            let mut data =
                json!({"startAt":0,"total":1,"isLast":true,"maxResults":200,"values":[modern]});
            match scenario {
                "types_partial" => data["total"] = json!(2),
                "unknown_paging" => {
                    data.as_object_mut().unwrap().remove("total");
                    data.as_object_mut().unwrap().remove("isLast");
                }
                "missing_start" => {
                    data.as_object_mut().unwrap().remove("startAt");
                }
                "duplicate_type" => {
                    data["values"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"id":"10002","name":"development","subtask":true}));
                    data["total"] = json!(2);
                }
                "duplicate_id" => {
                    data["values"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"id":"10001","name":"Other","subtask":false}));
                    data["total"] = json!(2);
                }
                "missing_subtask" => {
                    data["values"][0].as_object_mut().unwrap().remove("subtask");
                }
                "last_only" => {
                    data.as_object_mut().unwrap().remove("total");
                }
                "stale" => data["_radar_cache"] = json!({"status":"stale"}),
                _ => {}
            }
            (status, "", data.to_string())
        }
        FIELDS => {
            let rows = fields();
            let mut data = json!({"startAt":0,"total":rows.len(),"isLast":true,"values":rows});
            match scenario {
                "fields_partial" => data["isLast"] = json!(false),
                "next_page" => data["nextPage"] = json!("/unused"),
                "bad_total" => data["total"] = json!("6"),
                "duplicate_field" => {
                    data["values"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"fieldId":"customfield_42","name":"Other","required":false}));
                    data["total"] = json!(7);
                }
                "missing_required_flag" => {
                    data["values"][3]
                        .as_object_mut()
                        .unwrap()
                        .remove("required");
                }
                "option_valid" | "option_disabled" | "option_duplicate" | "option_malformed" => {
                    data["values"][3]["schema"] = json!({"type":"option"});
                    data["values"][3]["allowedValues"] = match scenario {
                        "option_valid" => {
                            json!([{"id":"10","value":"synthetic-private-label","disabled":false},{"id":"11","value":"other"}])
                        }
                        "option_disabled" => json!([{"id":"10","disabled":true}]),
                        "option_duplicate" => json!([{"id":"10"},{"id":"10"}]),
                        _ => json!([{"id":"10","disabled":"false"}]),
                    };
                }
                "bad_default_flag" => data["values"][3]["hasDefaultValue"] = json!("false"),
                "bad_field_id" => data["values"][3]["fieldId"] = json!(""),
                "empty_fields" => {
                    data["values"] = json!([]);
                    data["total"] = json!(0);
                }
                "oversized" => return ("200 OK", "", String::new()), // overridden Content-Length in fixture
                _ => {}
            }
            ("200 OK", "", data.to_string())
        }
        LEGACY => {
            let mut map = serde_json::Map::new();
            for mut row in fields() {
                let id = row["fieldId"].as_str().unwrap().to_string();
                row.as_object_mut().unwrap().remove("fieldId");
                map.insert(id, row);
            }
            let mut old_type = modern;
            old_type["fields"] = json!(map);
            let mut data = json!({"projects":[{"key":if scenario=="wrong_project" {"OTHER"} else {"DEMO"},"issuetypes":[old_type]}]});
            if scenario == "legacy_partial" {
                data["isLast"] = json!(false);
            }
            let body = data.to_string();
            if scenario == "legacy_duplicate" {
                return ("200 OK","",body.replacen("\"customfield_42\":", "\"customfield_42\":{\"name\":\"Fake\",\"required\":false},\"customfield_42\":",1));
            }
            ("200 OK", "", body)
        }
        _ => ("500 Internal Server Error", "", "{}".into()),
    }
}

fn command(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_radar"));
    cmd.current_dir(dir)
        .env("RADAR_SETTINGS_PATH", dir.join("settings.json"))
        .args(["--json", "--no-daemon"])
        .kill_on_drop(true);
    cmd
}

async fn cli(dir: &Path, fields: &Value) -> Value {
    let out = timeout(
        Duration::from_secs(20),
        command(dir)
            .args([
                "jira",
                "create",
                "-p",
                "DEMO",
                "-s",
                "Sample",
                "--description",
                "line 1\nline 2",
                "--issue-type",
                "Development",
                "--parent",
                "DEMO-1",
                "--fields",
                &fields.to_string(),
                "--dry-run",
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
    serde_json::from_slice(&out.stdout).unwrap()
}

async fn mcp(dir: &Path, fields: &Value) -> Value {
    let mut child = command(dir)
        .args(["mcp", "--cwd"])
        .arg(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(format!("{}\n",json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"jira_create","arguments":{"project":"DEMO","summary":"Sample","description":"line 1\nline 2","issue_type":"Development","parent":"DEMO-1","fields":fields,"dry_run":true}}})).as_bytes()).await.unwrap();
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
    assert_ne!(response["result"]["isError"], true, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn check(scenario: &str, supplied: &Value, expected_paths: &[&str]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::fs::write(dir.path().join("settings.json"),json!({"active_profile":"fixture","profiles":{"fixture":{"jira":{"url":url,"token":"synthetic"}}},"network":{"timeout_seconds":3,"bypass_proxy":true,"accept_invalid_certs":false},"cache":{"enabled":false}}).to_string()).unwrap();
    let calls = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let seen = Arc::clone(&calls);
    let scenario_owned = scenario.to_owned();
    let server = tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let (r, mut w) = socket.into_split();
            let mut r = BufReader::new(r);
            let mut first = String::new();
            if r.read_line(&mut first).await.unwrap() == 0 {
                continue;
            }
            let parts: Vec<_> = first.split_whitespace().collect();
            let method = parts[0];
            let uri = reqwest::Url::parse(&format!("http://fixture{}", parts[1])).unwrap();
            let path = uri.path();
            let mut auth = false;
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
                auth |= line
                    .trim()
                    .eq_ignore_ascii_case("Authorization: Bearer synthetic");
            }
            assert!(auth, "missing synthetic auth");
            seen.lock().unwrap().push((method.into(), path.into()));
            if method != "GET" {
                let _=w.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                continue;
            }
            let (status, extra, body) = reply(path, &scenario_owned);
            let len = if scenario_owned == "oversized" && path == FIELDS {
                8 * 1024 * 1024 + 1
            } else {
                body.len()
            };
            let _=w.write_all(format!("HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}").as_bytes()).await;
        }
    });
    let a = cli(dir.path(), supplied).await;
    let b = mcp(dir.path(), supplied).await;
    server.abort();
    let _ = server.await;
    assert_eq!(a, b, "CLI/MCP divergence for {scenario}");
    assert_eq!(a["dry_run"], true);
    assert_eq!(a["body"]["fields"]["parent"]["key"], "DEMO-1");
    let expected: Vec<_> = expected_paths
        .iter()
        .chain(expected_paths.iter())
        .map(|p| ("GET".to_owned(), p.to_string()))
        .collect();
    assert_eq!(
        *calls.lock().unwrap(),
        expected,
        "unexpected method/endpoint for {scenario}"
    );
    a["check"].clone()
}

#[tokio::test]
async fn complete_metadata_and_presence_are_evidence_not_authorization() {
    let valid = json!({"customfield_42":{"id":"10"},"customfield_44":0});
    for mode in ["modern", "last_only", "legacy", "legacy_405"] {
        let expected = if mode.starts_with("legacy") {
            [TYPES, LEGACY]
        } else {
            [TYPES, FIELDS]
        };
        let c = check(mode, &valid, &expected).await;
        assert_eq!(c["metadata_complete"], true, "{mode}: {c}");
        assert_eq!(c["ok"], true, "{mode}: {c}");
        assert_eq!(c["scope"], "field_presence_only");
        assert_eq!(c["subtask"], true);
        assert_eq!(c["issue_type_id"], "10001");
        assert_eq!(c["field_names"]["customfield_42"], "Content Type");
        assert_eq!(c["required_fields"].as_array().unwrap().len(), 5);
        assert_eq!(c["missing_required"], json!([]));
    }
    for blank in [
        Value::Null,
        json!("  "),
        json!({}),
        json!({"id":""}),
        json!({"id":"10","value":null}),
        json!([]),
        json!([Value::Null]),
    ] {
        let c = check("modern", &json!({"customfield_42":blank}), &[TYPES, FIELDS]).await;
        assert_eq!(c["checked"], true);
        assert_eq!(c["ok"], false, "{c}");
        assert_eq!(
            c["missing_required"],
            json!([{"id":"customfield_42","name":"Content Type"}])
        );
    }
    let c = check("modern", &json!({"customfield_99":true}), &[TYPES, FIELDS]).await;
    assert_eq!(c["missing_required"][0]["id"], "customfield_42");
    assert_eq!(c["unknown_fields"], json!(["customfield_99"]));
    let c = check(
        "modern",
        &json!({"customfield_42":false,"customfield_43":null}),
        &[TYPES, FIELDS],
    )
    .await;
    assert_eq!(
        c["missing_required"][0]["id"], "customfield_43",
        "explicit empty defaulted fields aren't present"
    );
    assert_eq!(c["missing_required"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn incomplete_or_ambiguous_metadata_cannot_pass_and_no_write_occurs() {
    let supplied = json!({"customfield_42":{"id":"1"}});
    for scenario in [
        "types_partial",
        "unknown_paging",
        "missing_start",
        "duplicate_type",
        "duplicate_id",
        "stale",
        "forbidden",
        "server_error",
        "redirect",
    ] {
        let c = check(scenario, &supplied, &[TYPES]).await;
        assert_eq!(c["metadata_complete"], false, "{scenario}: {c}");
        assert_eq!(c["checked"], false, "{scenario}: {c}");
        assert_eq!(c["ok"], false, "{scenario}: {c}");
    }
    for scenario in [
        "fields_partial",
        "next_page",
        "bad_total",
        "duplicate_field",
        "missing_required_flag",
        "bad_default_flag",
        "bad_field_id",
        "empty_fields",
        "missing_subtask",
        "oversized",
    ] {
        let c = check(scenario, &supplied, &[TYPES, FIELDS]).await;
        assert_eq!(c["metadata_complete"], false, "{scenario}: {c}");
        assert_eq!(c["checked"], false, "{scenario}: {c}");
        assert_eq!(c["ok"], false, "{scenario}: {c}");
    }
    for scenario in ["wrong_project", "legacy_duplicate", "legacy_partial"] {
        let c = check(scenario, &supplied, &[TYPES, LEGACY]).await;
        assert_eq!(c["metadata_complete"], false, "{scenario}: {c}");
        assert_eq!(c["ok"], false, "{scenario}: {c}");
    }
}

#[tokio::test]
async fn allowed_value_evidence_accepts_only_explicit_unique_enabled_option_ids() {
    let valid = json!({"customfield_42":{"id":"10"}});
    let c = check("option_valid", &valid, &[TYPES, FIELDS]).await;
    assert_eq!(c["value_check_version"], 1);
    assert_eq!(
        c["value_checks"]["customfield_42"],
        json!({"kind":"option","status":"verified"})
    );
    assert!(!c.to_string().contains("synthetic-private-label"));
    for v in [
        json!({"id":"99"}),
        json!({"value":"other"}),
        json!({"id":"10","value":"other"}),
        json!({"id":10}),
    ] {
        let c = check(
            "option_valid",
            &json!({"customfield_42":v}),
            &[TYPES, FIELDS],
        )
        .await;
        assert_eq!(c["value_checks"]["customfield_42"]["status"], "invalid");
    }
    for (mode, status) in [
        ("option_disabled", "invalid"),
        ("option_duplicate", "unverified"),
        ("option_malformed", "unverified"),
        ("modern", "unverified"),
    ] {
        let c = check(mode, &valid, &[TYPES, FIELDS]).await;
        assert_eq!(c["value_checks"]["customfield_42"]["status"], status);
        // Presence remains a separate backward-compatible signal.
        assert_eq!(c["scope"], "field_presence_only");
        assert_eq!(c["ok"], true);
    }
}
