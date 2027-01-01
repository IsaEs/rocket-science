use std::{path::PathBuf, process::Command, sync::OnceLock};
use ted::{
    config::RadarConfig,
    deployment::Comparison,
    radar_bridge::{RadarBridge, ReadRequest, WriteRequest},
    story::StoryChecks,
    workflow::Workflow,
};
use tempfile::TempDir;

fn fake_radar() -> PathBuf {
    static BINARY: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            let binary = dir
                .path()
                .join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
            let status = Command::new("rustc")
                .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
                .arg(&binary)
                .status()
                .unwrap();
            assert!(status.success());
            (dir, binary)
        })
        .1
        .clone()
}

#[test]
fn morning_cli_shows_fresh_prs_and_unavailable_jenkins_separately() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = cwd.path().join("ted.toml");
    let executable = toml::Value::String(fake_radar().to_string_lossy().into_owned());
    std::fs::write(
        &cfg,
        format!("version = 1\n[radar]\nexecutable = {executable}\n[workflows]\ndirectory = \"workflows\"\n"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["morning", "--json", "--config"])
        .arg(&cfg)
        .arg("--cwd")
        .arg(cwd.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["prs"]["review"][0]["title"], "DEMO-1 add coupon");
    assert_eq!(report["prs"]["mine"][0]["title"], "DEMO-7 timeout");
    let rows = report["decision_rows"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|r| r["source"] == "Jira" && r["verified_at"].is_i64())
    );
    assert!(rows.iter().any(|r| r["source"] == "Jenkins (daemon cache)"
        && r["state"] == "unavailable"
        && r["verified_at"].is_null()));
}

#[tokio::test]
async fn deployment_comparison_reports_matches_and_failed_build_without_declaring_readiness() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let input = Comparison::parse(include_str!("../examples/deployment-compare.toml")).unwrap();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let report = serde_json::to_value(input.inspect(&bridge).await.unwrap()).unwrap();
    assert_eq!(report["commit_comparison"], "match");
    assert_eq!(report["build"]["value"]["state"], "SUCCESSFUL");
    assert_eq!(report["deployment_readiness"], "not_assessed");
    assert_eq!(report["freshness"], "not_assessed");
    std::fs::write(cwd.path().join("build-scenario"), "failed").unwrap();
    let report = serde_json::to_value(input.inspect(&bridge).await.unwrap()).unwrap();
    assert_eq!(report["build"]["value"]["state"], "FAILED");
    assert_eq!(report["deployment_readiness"], "not_assessed");
}

#[tokio::test]
async fn deployment_comparison_preserves_partial_errors_and_detects_changed_pr() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let example = include_str!("../examples/deployment-compare.toml");
    std::fs::write(cwd.path().join("build-scenario"), "partial").unwrap();
    let input = Comparison::parse(&example.replace("DEMO-1", "MISSING-1")).unwrap();
    let report = input.inspect(&bridge).await.unwrap();
    assert!(!report.complete());
    let report = serde_json::to_value(report).unwrap();
    assert_eq!(report["jira"]["status"], "error");
    assert_eq!(report["build"]["status"], "error");
    assert_eq!(report["pr"]["status"], "ok");
    assert_eq!(report["commit_comparison"], "unknown");
    let changing = Comparison::parse(&example.replace("sample", "changing")).unwrap();
    let report = serde_json::to_value(changing.inspect(&bridge).await.unwrap()).unwrap();
    assert_eq!(report["commit_comparison"], "unknown");
    assert_ne!(
        report["pr"]["value"]["source_commit"],
        report["pr_recheck"]["value"]["source_commit"]
    );
}

#[tokio::test]
async fn deployment_comparison_distinguishes_mismatched_hash_and_rejects_bad_input() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let example = include_str!("../examples/deployment-compare.toml");
    let input = Comparison::parse(&example.replace(
        "0123456789abcdef0123456789abcdef01234567",
        "1111111111111111111111111111111111111111",
    ))
    .unwrap();
    let report = input
        .inspect(&RadarBridge::new(&cfg, cwd.path()))
        .await
        .unwrap();
    assert!(report.complete());
    assert_eq!(
        serde_json::to_value(report).unwrap()["commit_comparison"],
        "mismatch"
    );
    assert!(Comparison::parse(&example.replace("customfield_12345", "bad~2field")).is_err());
    assert!(
        Comparison::parse(&example.replace("0123456789abcdef0123456789abcdef01234567", "abc"))
            .is_err()
    );
    let bad =
        Comparison::parse(&example.replace("repo = \"sample\"", "repo = \"../other\"")).unwrap();
    let new_cwd = tempfile::tempdir().unwrap();
    assert!(
        bad.inspect(&RadarBridge::new(&cfg, new_cwd.path()))
            .await
            .is_err()
    );
    assert!(!new_cwd.path().join("executed").exists());
}

#[test]
fn deployment_compare_cli_outputs_partial_evidence_on_failure() {
    let cwd = tempfile::tempdir().unwrap();
    let config = cwd.path().join("ted.toml");
    let input = cwd.path().join("compare.toml");
    let executable = toml::Value::String(fake_radar().to_string_lossy().into_owned());
    std::fs::write(&config, format!(
        "version = 1\n[radar]\nexecutable = {executable}\n[workflows]\ndirectory = \"workflows\"\n"
    )).unwrap();
    std::fs::write(&input, include_str!("../examples/deployment-compare.toml")).unwrap();
    std::fs::write(cwd.path().join("build-scenario"), "partial").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["deployment", "compare", "--input"])
        .arg(&input)
        .arg("--config")
        .arg(&config)
        .arg("--cwd")
        .arg(cwd.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["build"]["status"], "error");
    assert_eq!(report["jira"]["status"], "ok");
    assert_eq!(report["pr"]["status"], "ok");
}

#[test]
fn story_checks_distinguish_empty_missing_and_present_without_assuming_maturity() {
    let checks = StoryChecks::parse(include_str!("../examples/story-checks.toml")).unwrap();
    let issue = serde_json::json!({
        "key": "DEMO-1",
        "fields": {"description": "Example", "subtasks": [], "labels": ["something"]}
    });
    let report = serde_json::to_value(checks.evaluate(&issue).unwrap()).unwrap();
    assert_eq!(report["assessment"], "not_assessed");
    assert_eq!(report["checks"][0]["presence"], "present");
    assert_eq!(report["checks"][0]["value"], "Example");
    assert!(report["checks"][0]["question"].is_null());
    assert_eq!(report["checks"][1]["presence"], "empty");
    assert!(report["checks"][1]["question"].is_string());
    assert_eq!(report["checks"][2]["presence"], "present");
    assert_eq!(report["checks"][3]["presence"], "missing_or_unreturned");
}

#[test]
fn story_prepare_cli_reads_from_radar_and_rejects_bad_config_before_spawn() {
    let cwd = tempfile::tempdir().unwrap();
    let config = cwd.path().join("ted.toml");
    let checks = cwd.path().join("checks.toml");
    let executable = toml::Value::String(fake_radar().to_string_lossy().into_owned());
    std::fs::write(&config, format!(
        "version = 1\n[radar]\nexecutable = {executable}\n[workflows]\ndirectory = \"workflows\"\n"
    )).unwrap();
    std::fs::write(&checks, include_str!("../examples/story-checks.toml")).unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_ted"))
            .args(["story", "prepare", "DEMO-1", "--checks"])
            .arg(&checks)
            .arg("--config")
            .arg(&config)
            .arg("--cwd")
            .arg(cwd.path())
            .output()
            .unwrap()
    };
    let output = run();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["issue"], "DEMO-1");
    assert_eq!(report["checks"][0]["presence"], "missing_or_unreturned");
    std::fs::remove_file(cwd.path().join("executed")).unwrap();
    std::fs::write(&checks, "version = 1\nchecks = []").unwrap();
    assert!(!run().status.success());
    assert!(!cwd.path().join("executed").exists());
}

#[test]
fn story_checks_reject_invalid_pointers_and_duplicate_ids() {
    let example = include_str!("../examples/story-checks.toml");
    assert!(
        StoryChecks::parse(&example.replace("/fields/description", "fields/description")).is_err()
    );
    assert!(
        StoryChecks::parse(&example.replace("/fields/description", "/fields/bad~2escape")).is_err()
    );
    assert!(
        StoryChecks::parse(&example.replace("id = \"subtasks\"", "id = \"description\"")).is_err()
    );
}

fn config() -> RadarConfig {
    RadarConfig {
        executable: fake_radar(),
        timeout_seconds: 5,
        max_output_bytes: 1024,
        no_daemon: true,
    }
}

#[tokio::test]
async fn reads_issue_and_diff_with_fresh_json_and_configured_cwd() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let issue = bridge
        .read(ReadRequest::JiraIssue { key: "DEMO-1" })
        .await
        .unwrap();
    assert_eq!(issue["key"], "DEMO-1");
    let diff = bridge
        .read(ReadRequest::BitbucketDiff {
            project: "EXAMPLE",
            repo: "sample",
            pr: 42,
        })
        .await
        .unwrap();
    assert_eq!(diff["diffs"], serde_json::json!([]));
    assert!(cwd.path().join("executed").exists());
}

#[tokio::test]
async fn rejects_invalid_requests_before_spawning() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    assert!(
        bridge
            .read(ReadRequest::JiraIssue { key: "--help" })
            .await
            .is_err()
    );
    assert!(
        bridge
            .read(ReadRequest::BitbucketDiff {
                project: "EXAMPLE",
                repo: "../other",
                pr: 1
            })
            .await
            .is_err()
    );
    assert!(
        bridge
            .read(ReadRequest::ConfluencePage { id: "../1" })
            .await
            .is_err()
    );
    assert!(!cwd.path().join("executed").exists());
}

#[tokio::test]
async fn reads_confluence_page_and_rejects_missing_content() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let page = bridge
        .read(ReadRequest::ConfluencePage { id: "42" })
        .await
        .unwrap();
    assert_eq!(page["body"]["storage"]["value"], "Example");
    let error = bridge
        .read(ReadRequest::ConfluencePage { id: "999" })
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("invalid or mismatched Confluence page"));
}

#[tokio::test]
async fn reads_pr_details_and_activities_and_rejects_bad_responses() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    for repo in ["sample", "bad"] {
        let pr = bridge
            .read(ReadRequest::BitbucketPr {
                project: "EXAMPLE",
                repo,
                pr: 42,
            })
            .await;
        let activities = bridge
            .read(ReadRequest::BitbucketActivities {
                project: "EXAMPLE",
                repo,
                pr: 42,
            })
            .await;
        if repo == "bad" {
            assert!(
                format!("{:#}", pr.unwrap_err()).contains("invalid or mismatched Bitbucket PR")
            );
            assert!(
                format!("{:#}", activities.unwrap_err())
                    .contains("invalid Bitbucket PR activities")
            );
        } else {
            assert_eq!(pr.unwrap()["pull_request"]["id"], 42);
            assert_eq!(activities.unwrap()["activities"], serde_json::json!([]));
        }
    }
}

#[tokio::test]
async fn surfaces_process_errors_invalid_json_and_wrong_response() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    for (key, expected) in [
        ("ERROR-1", "simulated radar error"),
        ("INVALID-1", "invalid JSON"),
        ("MISMATCH-1", "mismatched Jira issue"),
        ("LONG-1", "exceeded"),
        ("STDERR-1", "exceeded 65536 bytes"),
    ] {
        let error = bridge
            .read(ReadRequest::JiraIssue { key })
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    }
}

#[test]
fn rejects_invalid_bridge_limits() {
    let mut cfg = config();
    for timeout in [0, 601] {
        cfg.timeout_seconds = timeout;
        assert!(cfg.validate().is_err());
    }
    cfg.timeout_seconds = 5;
    for limit in [0, 64 * 1024 * 1024 + 1] {
        cfg.max_output_bytes = limit;
        assert!(cfg.validate().is_err());
    }
}

#[tokio::test]
async fn workflow_executes_dependencies_and_resolves_step_output() {
    let text = r#"
version = 1
id = "context"
[[triggers]]
type = "cli"
command = "run"
[[steps]]
id = "second"
needs = ["first"]
action = { type = "radar", argv = ["jira", "view", "${steps.first./key}"] }
[[steps]]
id = "first"
action = { type = "radar", argv = ["jira", "view", "${inputs.issue}"] }
"#;
    let workflow = Workflow::parse(text).unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let result = workflow
        .run(
            "run",
            &serde_json::json!({"issue": "DEMO-1"}),
            &RadarBridge::new(&cfg, cwd.path()),
        )
        .await
        .unwrap();
    assert_eq!(result.steps[0].id, "first");
    assert_eq!(result.steps[1].id, "second");
    assert_eq!(result.steps[1].output["key"], "DEMO-1");
}

#[tokio::test]
async fn workflow_preflight_rejects_unsafe_and_invalid_workflows_before_spawning() {
    let base = r#"
version = 1
id = "context"
[[triggers]]
type = "cli"
command = "run"
[[steps]]
id = "first"
action = { type = "radar", argv = ["jira", "view", "${inputs.issue}"] }
[[steps]]
id = "second"
needs = ["first"]
action = { type = "radar", argv = ["jira", "view", "${steps.first./key}"] }
"#;
    let cases = [
        (
            base.replace(
                "jira\", \"view\", \"${steps.first./key}",
                "jira\", \"delete\", \"${steps.first./key}",
            ),
            serde_json::json!({"issue":"DEMO-1"}),
            "run",
        ),
        (
            base.replace("needs = [\"first\"]", ""),
            serde_json::json!({"issue":"DEMO-1"}),
            "run",
        ),
        (base.to_owned(), serde_json::json!({}), "run"),
        (base.to_owned(), serde_json::json!({"issue": {}}), "run"),
        (
            base.to_owned(),
            serde_json::json!({"issue":"DEMO-1"}),
            "other",
        ),
        (
            base.replace("${steps.first./key}", "prefix-${steps.first./key}"),
            serde_json::json!({"issue":"DEMO-1"}),
            "run",
        ),
        (
            base.replace(
                "type = \"radar\", argv = [\"jira\", \"view\", \"${steps.first./key}\"]",
                "type = \"review-draft\", project = \"DEMO\", repo = \"coupon-svc\", pr = \"42\"",
            ),
            serde_json::json!({"issue":"DEMO-1"}),
            "run",
        ),
        (
            base.replace(
                "[\"jira\", \"view\", \"${steps.first./key}\"]",
                "[\"jira\", \"create\", \"--project\", \"EXAMPLE\", \"--summary\", \"x\"]",
            ),
            serde_json::json!({"issue":"DEMO-1"}),
            "run",
        ),
    ];
    let extra = [
        // Unknown option of a read command.
        base.replace(
            "[\"jira\", \"view\", \"${steps.first./key}\"]",
            "[\"jira\", \"search\", \"--jql\", \"x\", \"--delete\"]",
        ),
        // Global flags are ted's.
        base.replace(
            "[\"jira\", \"view\", \"${steps.first./key}\"]",
            "[\"jira\", \"search\", \"--jql\", \"x\", \"--profile\", \"p\"]",
        ),
    ];
    let cases = cases.into_iter().chain(
        extra
            .into_iter()
            .map(|t| (t, serde_json::json!({"issue":"DEMO-1"}), "run")),
    );
    for (text, inputs, trigger) in cases {
        let cwd = tempfile::tempdir().unwrap();
        let cfg = config();
        let error = Workflow::parse(&text)
            .unwrap()
            .run(trigger, &inputs, &RadarBridge::new(&cfg, cwd.path()))
            .await;
        assert!(error.is_err(), "workflow unexpectedly succeeded: {text}");
        assert!(!cwd.path().join("executed").exists());
    }
}

#[test]
fn workflow_cli_runs_context_example() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = cwd.path().join("ted.toml");
    let executable = toml::Value::String(fake_radar().to_string_lossy().into_owned());
    std::fs::write(
        &cfg,
        format!("version = 1\n[radar]\nexecutable = {executable}\n[workflows]\ndirectory = \"workflows\"\n"),
    ).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args([
            "workflow",
            "run",
            "workflows/context.example.toml",
            "--config",
        ])
        .arg(&cfg)
        .args([
            "--inputs",
            "examples/workflow-inputs.json",
            "--trigger",
            "context",
            "--cwd",
        ])
        .arg(cwd.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["steps"][0]["id"], "diff");
    assert_eq!(result["steps"][1]["output"]["pull_request"]["id"], 42);
    assert_eq!(
        result["steps"][2]["output"]["activities"],
        serde_json::json!([])
    );
    assert_eq!(result["steps"][3]["output"]["key"], "DEMO-1");
    assert_eq!(result["steps"][4]["output"]["key"], "DEMO-2");
    assert_eq!(result["steps"][5]["output"]["id"], "42");
}

#[tokio::test]
async fn terminates_timed_out_process() {
    let cwd = tempfile::tempdir().unwrap();
    let mut cfg = config();
    cfg.timeout_seconds = 1;
    let start = std::time::Instant::now();
    let error = RadarBridge::new(&cfg, cwd.path())
        .read(ReadRequest::JiraIssue { key: "SLOW-1" })
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("timed out"));
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
}

#[tokio::test]
async fn output_records_running_and_timeout_without_raw_arguments() {
    let cwd = tempfile::tempdir().unwrap();
    let mut cfg = config();
    cfg.timeout_seconds = 1;
    let log = ted::output::OutputLog::default();
    let bridge = RadarBridge::new(&cfg, cwd.path()).observed(Some(&log));
    let work = bridge.read(ReadRequest::JiraIssue { key: "SLOW-1" });
    let observe = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let v = serde_json::to_value(log.snapshot()).unwrap();
        assert_eq!(v["active"][0]["status"], "running");
        assert!(!v.to_string().contains("SLOW-1"));
    };
    let (result, ()) = tokio::join!(work, observe);
    assert!(result.is_err());
    let v = serde_json::to_value(log.snapshot()).unwrap();
    assert_eq!(v["active"], serde_json::json!([]));
    assert_eq!(v["history"][0]["status"], "error");
    assert_eq!(v["history"][0]["detail"], "Zaman aşımı");
    assert_eq!(v["history"][0]["net"]["error"], "timeout");
    assert!(!v.to_string().contains("SLOW-1"));
}

#[test]
fn cli_uses_configured_radar_and_cwd() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = cwd.path().join("ted.toml");
    let executable = toml::Value::String(fake_radar().to_string_lossy().into_owned());
    std::fs::write(
        &cfg,
        format!("version = 1\n[radar]\nexecutable = {executable}\n[workflows]\ndirectory = \"workflows\"\n"),
    ).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["radar", "--config"])
        .arg(&cfg)
        .arg("--cwd")
        .arg(cwd.path())
        .args(["jira-issue", "DEMO-1"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["key"], "DEMO-1");
    assert!(cwd.path().join("executed").exists());
}

#[tokio::test]
#[ignore = "requires TED_TEST_RADAR_BIN pointing to a radar executable"]
async fn real_radar_contract_against_local_http() {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };

    let binary = PathBuf::from(std::env::var_os("TED_TEST_RADAR_BIN").expect("TED_TEST_RADAR_BIN"));
    let cwd = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut paths = Vec::new();
        while paths.len() < 14 && Instant::now() < deadline {
            let (mut stream, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("Local mock server failed: {error}"),
            };
            // BSD/Windows accepted sockets can inherit nonblocking mode.
            // The timeout alone does not reset it; wait for actual request bytes.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.split_whitespace().next(), Some("GET"));
            let path = line.split_whitespace().nth(1).unwrap().to_string();
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let body = if path.starts_with("/rest/api/2/issue/DEMO-1") {
                assert!(path.contains("parent"));
                r#"{"key":"DEMO-1","fields":{"summary":"Synthetic","parent":{"key":"DEMO-2"},"customfield_12345":"0123456789abcdef0123456789abcdef01234567"}}"#
            } else if path.starts_with("/rest/api/2/issue/DEMO-2") {
                assert!(path.contains("parent"));
                r#"{"key":"DEMO-2","fields":{"summary":"Parent"}}"#
            } else if path
                .starts_with("/rest/api/1.0/projects/DEMO/repos/sample/pull-requests/42/diff")
            {
                r#"{"diffs":[]}"#
            } else if path
                .starts_with("/rest/api/1.0/projects/DEMO/repos/sample/pull-requests/42/changes")
            {
                r#"{"values":[{"path":{"toString":"src/example.rs"}}],"isLastPage":true}"#
            } else if path
                .starts_with("/rest/api/1.0/projects/DEMO/repos/sample/pull-requests/42/activities")
            {
                r#"{"values":[{"action":"COMMENTED"}],"isLastPage":true}"#
            } else if path.starts_with(
                "/rest/build-status/1.0/commits/0123456789abcdef0123456789abcdef01234567",
            ) {
                r#"{"values":[{"key":"example-build","state":"SUCCESSFUL","updatedDate":123}],"isLastPage":true}"#
            } else if path == "/rest/api/1.0/projects/DEMO/repos/sample/pull-requests/42" {
                r#"{"id":42,"state":"OPEN","fromRef":{"latestCommit":"0123456789abcdef0123456789abcdef01234567"},"toRef":{"latestCommit":"1111111111111111111111111111111111111111"}}"#
            } else if path.starts_with("/rest/api/content/42") {
                r#"{"id":"42","body":{"storage":{"value":"<p>Synthetic</p>"}}}"#
            } else {
                panic!("Unexpected request path: {path}");
            };
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
            paths.push(path);
        }
        paths
    });
    let settings = serde_json::json!({
        "active_profile": "default",
        "network": { "accept_invalid_certs": false, "timeout_seconds": 5, "bypass_proxy": true },
        "cache": { "enabled": false },
        "profiles": { "default": {
            "jira": { "url": format!("http://{address}"), "token": "synthetic" },
            "bitbucket": { "url": format!("http://{address}"), "token": "synthetic" },
            "confluence": { "url": format!("http://{address}"), "token": "synthetic" }
        }}
    });
    std::fs::write(cwd.path().join("settings.json"), settings.to_string()).unwrap();
    let cfg = RadarConfig {
        executable: binary,
        timeout_seconds: 10,
        max_output_bytes: 4096,
        no_daemon: true,
    };
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let workflow = Workflow::parse(
        r#"
version = 1
id = "context"
[[triggers]]
type = "cli"
command = "run"
[[steps]]
id = "task"
action = { type = "radar", argv = ["jira", "view", "${inputs.issue}"] }
[[steps]]
id = "story"
needs = ["task"]
action = { type = "radar", argv = ["jira", "view", "${steps.task./fields/parent/key}"] }
[[steps]]
id = "diff"
action = { type = "radar", argv = ["bb", "diff", "--project", "DEMO", "--repo", "sample", "--pr", "42"] }
[[steps]]
id = "document"
action = { type = "radar", argv = ["confluence", "read", "42"] }
[[steps]]
id = "pr"
action = { type = "radar", argv = ["bb", "view-pr", "--project", "DEMO", "--repo", "sample", "--pr", "42"] }
[[steps]]
id = "activities"
action = { type = "radar", argv = ["bb", "pr-comments", "--project", "DEMO", "--repo", "sample", "--pr", "42"] }
"#,
    )
    .unwrap();
    let result = workflow
        .run("run", &serde_json::json!({"issue": "DEMO-1"}), &bridge)
        .await
        .unwrap();
    assert_eq!(result.steps[0].output["fields"]["parent"]["key"], "DEMO-2");
    assert_eq!(result.steps[1].output["key"], "DEMO-2");
    assert_eq!(result.steps[2].output["diffs"], serde_json::json!([]));
    assert_eq!(result.steps[3].output["body_markdown"], "Synthetic");
    assert_eq!(result.steps[4].output["pull_request"]["id"], 42);
    assert_eq!(
        result.steps[4].output["changes"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        result.steps[5].output["activities"][0]["action"],
        "COMMENTED"
    );
    let checks = StoryChecks::parse(include_str!("../examples/story-checks.toml")).unwrap();
    let fields = checks.fields();
    let issue = bridge
        .read(ReadRequest::JiraIssueFields {
            key: "DEMO-1",
            extra_fields: &fields,
        })
        .await
        .unwrap();
    let story_report = serde_json::to_value(checks.evaluate(&issue).unwrap()).unwrap();
    assert_eq!(
        story_report["checks"][0]["presence"],
        "missing_or_unreturned"
    );
    let comparison =
        Comparison::parse(include_str!("../examples/deployment-compare.toml")).unwrap();
    let report = serde_json::to_value(comparison.inspect(&bridge).await.unwrap()).unwrap();
    assert_eq!(report["commit_comparison"], "match");
    assert_eq!(report["build"]["value"]["state"], "SUCCESSFUL");
    let paths = server.join().unwrap();
    assert_eq!(paths.len(), 14);
    assert!(
        paths
            .iter()
            .any(|path| path.starts_with("/rest/api/2/issue/DEMO-1")
                && path.contains("customfield_12345"))
    );
}

#[tokio::test]
async fn worklog_prepare_and_send_use_radar_and_never_duplicate_sent_entries() {
    use ted::{
        config::{JiraListConfig, MeetingConfig, WorklogConfig},
        issues,
        worklog::{self, EntryStatus, Store},
    };
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());

    let tasks = issues::list(&bridge, &JiraListConfig::default())
        .await
        .unwrap();
    let keys: Vec<_> = tasks.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(
        keys,
        ["DEMO-1", "DEMO-8"],
        "sub-tasks fold into their parent"
    );

    let wl = WorklogConfig {
        issue_types: vec!["dev task".into(), "Ops Task".into()],
        commit_authors: vec!["dev".into()],
        meeting: MeetingConfig {
            issue_type: Some("Ops Task".into()),
            ..MeetingConfig::default()
        },
        ..WorklogConfig::default()
    };
    let state = tempfile::tempdir().unwrap();
    let cache = worklog::Store::new(&state.path().canonicalize().unwrap()).commit_cache();
    let mut draft = worklog::prepare(&bridge, &wl, &cache, "2026-12-15")
        .await
        .unwrap();
    assert_eq!(draft.already_logged_minutes, 60);
    assert_eq!(
        draft.total_minutes(),
        wl.day_minutes - 60,
        "fills the day exactly"
    );
    assert!(draft.entries[0].meeting);
    assert_eq!(draft.entries[0].key, "DEMO-9");
    assert_eq!(draft.entries[0].minutes, 30);
    let work: Vec<_> = draft.entries[1..]
        .iter()
        .map(|e| (e.key.as_str(), e.commits))
        .collect();
    assert_eq!(
        work,
        [("DEMO-3", 2), ("DEMO-5", 1)],
        "only commit-related sub-tasks"
    );
    assert!(draft.entries[1].minutes > draft.entries[2].minutes);
    assert!(draft.entries.iter().all(|e| e.status == EntryStatus::Draft));

    let state = tempfile::tempdir().unwrap();
    let store = Store::new(&state.path().canonicalize().unwrap());
    let claim = store.claim(&draft.date).unwrap();
    store.save_claimed(&draft, &claim).unwrap();
    let preview = worklog::preview(&bridge, &wl, &draft).await.unwrap();
    worklog::send(&bridge, &wl, &store, &mut draft, &preview.expected, &claim)
        .await
        .unwrap();
    drop(claim);
    assert!(draft.entries.iter().all(|e| e.status == EntryStatus::Sent));
    let sent = std::fs::read_to_string(cwd.path().join("worklog-add")).unwrap();
    assert!(sent.contains("[ted:2026-12-15:"));

    std::fs::remove_file(cwd.path().join("worklog-add")).unwrap();
    let claim = store.claim(&draft.date).unwrap();
    store.save_claimed(&draft, &claim).unwrap();
    let preview = worklog::preview(&bridge, &wl, &draft).await.unwrap();
    worklog::send(&bridge, &wl, &store, &mut draft, &preview.expected, &claim)
        .await
        .unwrap();
    drop(claim);
    assert!(
        !cwd.path().join("worklog-add").exists(),
        "sent entries are not resent"
    );
    assert!(store.load("2026-12-15").unwrap().is_some());
}

#[tokio::test]
async fn reads_and_writes_live_versions_through_radar() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let live = bridge.read(ReadRequest::LiveVersions).await.unwrap();
    assert_eq!(live["services"]["order"], "origin/release/DEMO-1");
    bridge
        .write(WriteRequest::LiveSet {
            service: "order",
            reference: "origin/release/DEMO-2",
        })
        .await
        .unwrap();
    let written = std::fs::read_to_string(cwd.path().join("live-write")).unwrap();
    assert_eq!(written, "set order origin/release/DEMO-2");
    bridge
        .write(WriteRequest::LiveSet {
            service: "order",
            reference: "",
        })
        .await
        .unwrap();
    let written = std::fs::read_to_string(cwd.path().join("live-write")).unwrap();
    assert_eq!(written, "unset order");
    for (service, reference) in [
        ("../x", "v1"),
        ("order", "--upload-pack=x"),
        ("order", "a..b"),
    ] {
        assert!(
            bridge
                .write(WriteRequest::LiveSet { service, reference })
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn trace_search_merges_streams_dedupes_and_reports_failed_stream() {
    use ted::{
        config::{TraceConfig, TraceEnvironment, TraceStream},
        trace::{self, SearchRequest},
    };
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let trace_cfg = TraceConfig {
        environments: vec![TraceEnvironment {
            name: "Test".into(),
            graylog_environment: "test".into(),
            mcp_summary: false,
            streams: vec![TraceStream {
                id: "s1".into(),
                label: "App".into(),
            }],
        }],
        ..TraceConfig::default()
    };
    let request = SearchRequest {
        value: "abc-1".into(),
        field: "correlationId".into(),
        environment: "Test".into(),
        streams: vec!["s1".into(), "s2".into(), "bad".into()],
        range_seconds: Some(900),
    };
    let result = trace::search(&bridge, &trace_cfg, &request).await.unwrap();
    assert_eq!(result.query, r#"correlationId:"abc-1""#);
    assert_eq!(result.total, 2, "duplicate message ids are merged");
    assert_eq!(result.groups.len(), 1);
    assert!(result.groups[0].complete);
    assert_eq!(result.groups[0].logs[0].log_type, "feRequest");
    assert_eq!(result.warnings.len(), 1, "failed stream becomes a warning");
    let args = std::fs::read_to_string(cwd.path().join("graylog-args")).unwrap();
    assert!(args.contains("--graylog-environment test graylog search"));
    assert!(args.contains("--range 900 --limit 300"));

    let unknown = SearchRequest {
        environment: "Prod".into(),
        ..request
    };
    assert!(trace::search(&bridge, &trace_cfg, &unknown).await.is_err());
    let only_bad = SearchRequest {
        value: "x".into(),
        streams: vec!["bad".into()],
        ..SearchRequest::default()
    };
    assert!(trace::search(&bridge, &trace_cfg, &only_bad).await.is_err());

    // "All" (no field): a UUID goes to Graylog quoted, over up to 60 days.
    let uuid = "3f2b8c1e-9a4d-4e6b-8c2f-1d0e5a7b9c3d";
    let all = SearchRequest {
        value: uuid.into(),
        environment: "Test".into(),
        streams: vec!["s1".into()],
        range_seconds: Some(60 * 86400),
        ..SearchRequest::default()
    };
    let result = trace::search(&bridge, &trace_cfg, &all).await.unwrap();
    assert_eq!(result.query, format!("\"{uuid}\""));
    let args = std::fs::read_to_string(cwd.path().join("graylog-args")).unwrap();
    assert!(args.contains(&format!("--query=\"{uuid}\"")), "{args}");
    assert!(args.contains("--range 5184000 --limit 300"), "{args}");
    let too_long = SearchRequest {
        range_seconds: Some(60 * 86400 + 1),
        ..all
    };
    assert!(trace::search(&bridge, &trace_cfg, &too_long).await.is_err());
}

#[tokio::test]
async fn analyzer_scans_daily_windows_and_groups_exceptions() {
    use std::sync::atomic::AtomicBool;
    use ted::analyzer::{self, AnalyzerConfig, RunRequest};
    use ted::config::TraceConfig;
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let acfg = AnalyzerConfig::default();
    let request = RunRequest {
        query_id: "errors".into(),
        days: Some(2),
        ..Default::default()
    };
    let cancel = AtomicBool::new(false);
    let result = analyzer::run(
        &bridge,
        &acfg,
        &TraceConfig::default().environments,
        &request,
        &cancel,
        &|_| {},
    )
    .await
    .unwrap();
    assert_eq!(result.stats.requests, 2, "two daily windows");
    assert_eq!(result.scanned, 2);
    assert_eq!(result.groups.len(), 1);
    assert_eq!(result.groups[0].key, "java.lang.IllegalStateException");
    assert_eq!(result.groups[0].count, 2);
    assert_eq!(
        result.groups[0].occurrences.len(),
        1,
        "Duplicate key 7 is one occurrence"
    );
    assert!(!result.stats.partial);
    let args = std::fs::read_to_string(cwd.path().join("graylog-args")).unwrap();
    assert!(args.contains("--from ") && args.contains("--to ") && args.contains("--limit 300"));

    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let stopped = analyzer::run(&bridge, &acfg, &[], &request, &cancel, &|_| {})
        .await
        .unwrap();
    assert!(stopped.stats.partial && stopped.scanned == 0);
    let unknown = RunRequest {
        query_id: "nope".into(),
        ..Default::default()
    };
    assert!(
        analyzer::run(&bridge, &acfg, &[], &unknown, &cancel, &|_| {})
            .await
            .is_err()
    );
}

#[tokio::test]
async fn review_draft_step_prepares_a_waiting_review_task() {
    use ted::{
        prs::PrConfig,
        review_task::{RunStatus, Store},
        workflow::ReviewContext,
    };
    let cwd = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let pc = PrConfig {
        user_slug: "me".into(),
        ..PrConfig::default()
    };
    let store = Store::new(state.path());
    let ctx = ReviewContext {
        store: &store,
        config: &pc,
        gate: None,
    };
    let workflow = Workflow::parse(
        r#"
version = 1
id = "pr-review"
[[triggers]]
type = "cli"
command = "review"
[[steps]]
id = "draft"
action = { type = "review-draft", project = "${inputs.project}", repo = "${inputs.repo}", pr = "${inputs.pr}" }
"#,
    )
    .unwrap();
    let inputs = serde_json::json!({"project": "DEMO", "repo": "coupon-svc", "pr": 42});
    // Without a store the step is refused before anything runs.
    assert!(workflow.run("review", &inputs, &bridge).await.is_err());
    let result = workflow
        .run_with("review", &inputs, &bridge, Some(&ctx))
        .await
        .unwrap();
    let out = &result.steps[0].output;
    assert_eq!(out["status"], "waiting");
    let run = store.load(out["id"].as_str().unwrap()).unwrap();
    assert_eq!(run.status, RunStatus::Waiting);
    assert!(run.dir.join("TASK.md").exists());
    assert!(run.dir.join("input.json").exists());
    // Nothing is posted: no result yet, no drafts.
    assert!(!run.dir.join("result.json").exists());
    assert_eq!(run.drafts, 0);
}

#[tokio::test]
async fn pr_screen_lists_details_and_publishes_only_selected_drafts() {
    use ted::prs::{self, Draft, Drafts, PrConfig};
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let pc = PrConfig {
        user_slug: "me".into(),
        ..PrConfig::default()
    };
    let list = prs::list(&bridge, &pc).await.unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].group, "Benden review bekleyen");
    assert_eq!(list[0].issue.as_deref(), Some("DEMO-1"));
    assert_eq!(list[0].approvals, 1);
    assert_eq!(list[0].review_people[0].name, "Reviewer Other");
    assert_eq!(list[0].my_review, Some(prs::ReviewStatus::Waiting));

    let d = prs::detail(&bridge, &pc, "DEMO", "coupon-svc", 42)
        .await
        .unwrap();
    assert_eq!(d.item.my_review, Some(prs::ReviewStatus::Waiting));
    assert!(d.can_approve);
    let sonar = d.sonar.as_ref().unwrap();
    assert!(sonar.applies, "release target");
    assert_eq!(sonar.status.as_deref(), Some("OK"));
    assert_eq!(d.config_files, ["src/main/resources/application.yml"]);
    assert!(
        !std::fs::read_to_string(cwd.path().join("sonar-args"))
            .unwrap()
            .contains("--branch")
    );

    let feature_target = PrConfig {
        release_branch_pattern: "^main$".into(),
        ..pc.clone()
    };
    std::fs::remove_file(cwd.path().join("sonar-args")).unwrap();
    let d2 = prs::detail(&bridge, &feature_target, "DEMO", "coupon-svc", 42)
        .await
        .unwrap();
    assert!(!d2.sonar.unwrap().applies);
    assert!(
        !cwd.path().join("sonar-args").exists(),
        "no Sonar call for non-release targets"
    );

    let files = prs::diff(&bridge, "DEMO", "coupon-svc", 42).await.unwrap();
    let mut drafts = Drafts {
        head: d.head.clone(),
        drafts: vec![
            Draft {
                severity: "Önemli".into(),
                path: "src/main/resources/application.yml".into(),
                line: 2,
                text: "limit?".into(),
                published: false,
            },
            Draft {
                severity: "Not".into(),
                path: "x".into(),
                line: 0,
                text: "skip".into(),
                published: false,
            },
        ],
    };
    let errors = prs::publish(&bridge, "DEMO", "coupon-svc", 42, &mut drafts, &[0], &files)
        .await
        .unwrap();
    assert!(errors.is_empty());
    assert!(drafts.drafts[0].published && !drafts.drafts[1].published);
    let written = std::fs::read_to_string(cwd.path().join("bb-write")).unwrap();
    assert!(
        written.contains("--path=src/main/resources/application.yml --line 2 --line-type ADDED")
    );
    let cfg = ted::config::TedConfig {
        prs: pc.clone(),
        ..ted::config::TedConfig::parse(
            "version=1\n[radar]\nexecutable='radar'\n[workflows]\ndirectory='workflows'",
        )
        .unwrap()
    };
    let state = cwd.path().join("state");
    let preview = ted::pr_approval::manual_preview(&bridge, &state, "DEMO", "coupon-svc", 42, "me")
        .await
        .unwrap();
    let result = ted::pr_ops::approve_pr(
        &bridge,
        &cfg,
        &state,
        "DEMO",
        "coupon-svc",
        42,
        &ted::pr_approval::ApproveRequest {
            expected: preview.expected,
            confirmed: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(result["dispatched"], true);
    let refreshed = prs::list(&bridge, &pc).await.unwrap();
    assert_eq!(refreshed[0].group, prs::APPROVED);
    assert_eq!(refreshed[0].approvals, 2);
    let detail = prs::detail(&bridge, &pc, "DEMO", "coupon-svc", 42)
        .await
        .unwrap();
    assert_eq!(detail.item.my_review, Some(prs::ReviewStatus::Approved));
    assert!(!detail.can_approve);
}

#[tokio::test]
async fn workflow_runs_read_commands_listed_by_radar_capabilities() {
    let text = r#"
version = 1
id = "search"
[[triggers]]
type = "cli"
command = "run"
[[steps]]
id = "list"
action = { type = "radar", argv = ["jira", "search", "--jql", "${inputs.jql}", "--all"] }
"#;
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let run = Workflow::parse(text)
        .unwrap()
        .run(
            "run",
            &serde_json::json!({"jql": "project = DEMO"}),
            &bridge,
        )
        .await
        .unwrap();
    assert_eq!(run.steps[0].output["issues"][0]["key"], "DEMO-1");

    // A referenced value can never turn into an option.
    let cwd = tempfile::tempdir().unwrap();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let injected = Workflow::parse(text)
        .unwrap()
        .run("run", &serde_json::json!({"jql": "--fields"}), &bridge)
        .await;
    assert!(injected.is_err());
    assert!(!cwd.path().join("executed").exists());
}

#[test]
fn incomplete_search_is_reported() {
    use ted::radar_bridge::incomplete_search;
    assert!(
        incomplete_search(&serde_json::json!({"issues": []})).is_none(),
        "old radar"
    );
    assert!(incomplete_search(&serde_json::json!({"complete": true, "issues": []})).is_none());
    let note =
        incomplete_search(&serde_json::json!({"complete": false, "total": 250, "issues": [1, 2]}))
            .unwrap();
    assert!(note.contains("2 of 250"), "{note}");
}

#[tokio::test]
async fn worklog_429_retries_same_marker_then_pauses_batch_and_preserves_sent_rows() {
    use ted::{
        config::WorklogConfig,
        worklog::{self, Draft, Entry, EntryEdit, EntryStatus, Store},
    };
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let store = Store::new(&cwd.path().canonicalize().unwrap());
    let mut draft: Draft = serde_json::from_value(serde_json::json!({
        "date":"2026-12-15","prepared_at":"","target_minutes":180,"already_logged_minutes":0,
        "entries":[{"key":"DEMO-1","minutes":60,"comment":"first","status":"draft"},
            {"key":"DEMO-2","minutes":60,"comment":"middle","status":"draft"},
            {"key":"DEMO-3","minutes":60,"comment":"last","status":"draft"}]
    }))
    .unwrap();
    // Ensure the type is the normal persisted Worklog entry, not a test shim.
    let _: &Entry = &draft.entries[0];
    std::fs::write(cwd.path().join("worklog-429-once"), "DEMO-1").unwrap();
    std::fs::write(cwd.path().join("worklog-429-long"), "DEMO-2").unwrap();
    let wl = WorklogConfig::default();
    let claim = store.claim(&draft.date).unwrap();
    store.save_claimed(&draft, &claim).unwrap();
    let preview = worklog::preview(&bridge, &wl, &draft).await.unwrap();
    worklog::send(&bridge, &wl, &store, &mut draft, &preview.expected, &claim)
        .await
        .unwrap();
    drop(claim);
    assert_eq!(draft.entries[0].status, EntryStatus::Sent);
    assert_eq!(draft.entries[1].status, EntryStatus::Failed);
    assert_eq!(draft.entries[2].status, EntryStatus::Draft);
    assert!(draft.retry_not_before.unwrap() >= chrono::Utc::now().timestamp() + 115);
    let attempts = std::fs::read_to_string(cwd.path().join("worklog-attempts")).unwrap();
    let entries: Vec<_> = attempts.lines().collect();
    assert_eq!(entries.len(), 3);
    assert_eq!(
        entries[0], entries[1],
        "same idempotency key/start on the only retry"
    );
    assert!(entries[0].contains("[ted:2026-12-15:DEMO-1]"));
    let claim = store.claim(&draft.date).unwrap();
    store.save_claimed(&draft, &claim).unwrap();
    let preview = worklog::preview(&bridge, &wl, &draft).await.unwrap();
    let error = worklog::send(&bridge, &wl, &store, &mut draft, &preview.expected, &claim)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("cooldown active"));
    drop(claim);
    assert_eq!(
        attempts,
        std::fs::read_to_string(cwd.path().join("worklog-attempts")).unwrap(),
        "no requests during server cooldown"
    );
    // Simulate a historic draft with a failed middle row and a later row already sent.
    draft.entries[2].status = EntryStatus::Sent;
    let edits = draft
        .entries
        .iter()
        .map(|e| EntryEdit {
            key: e.key.clone(),
            minutes: e.minutes,
            comment: e.comment.clone(),
        })
        .collect();
    worklog::apply_edits(&mut draft, edits).unwrap();
    assert_eq!(
        draft
            .entries
            .iter()
            .map(|e| e.key.as_str())
            .collect::<Vec<_>>(),
        ["DEMO-1", "DEMO-2", "DEMO-3"]
    );
    assert_eq!(draft.entries[1].status, EntryStatus::Failed);
    std::fs::remove_file(cwd.path().join("worklog-429-long")).unwrap();
    draft.retry_not_before = Some(0);
    let claim = store.claim(&draft.date).unwrap();
    store.save_claimed(&draft, &claim).unwrap();
    let preview = worklog::preview(&bridge, &wl, &draft).await.unwrap();
    worklog::send(&bridge, &wl, &store, &mut draft, &preview.expected, &claim)
        .await
        .unwrap();
    drop(claim);
    let attempts = std::fs::read_to_string(cwd.path().join("worklog-attempts")).unwrap();
    assert_eq!(attempts.lines().count(), 4);
    assert!(attempts.lines().last().unwrap().contains("--start 09:00"));
    assert!(draft.entries.iter().all(|e| e.status == EntryStatus::Sent));
    assert!(draft.retry_not_before.is_none());
}

#[test]
fn ted_mcp_confluence_uses_typed_bridge_and_denies_unapproved_operations() {
    use std::io::Write;
    use std::process::Stdio;
    let cwd = tempfile::tempdir().unwrap();
    let cfg = cwd.path().join("ted.toml");
    let executable = toml::Value::String(fake_radar().to_string_lossy().into_owned());
    let mirror = toml::Value::String(
        cwd.path()
            .join("mirror with space")
            .to_string_lossy()
            .into_owned(),
    );
    std::fs::write(&cfg, format!("version = 1\n[radar]\nexecutable = {executable}\n[workflows]\ndirectory = \"workflows\"\n[confluence]\nmirror_dir = {mirror}\n")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["mcp", "--config"])
        .arg(&cfg)
        .arg("--cwd")
        .arg(cwd.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let inputs = [
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ted_confluence_search","arguments":{"cql":"type = page","limit":10}}}),
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"ted_confluence_read","arguments":{"id":"42"}}}),
        serde_json::json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"ted_confluence_wiki_lint","arguments":{}}}),
        serde_json::json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"ted_confluence_push","arguments":{"id":"42","preview_sha256":"a".repeat(64),"confirmed":true}}}),
        serde_json::json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"ted_confluence_pull","arguments":{"id":"42","depth":1,"children":true,"overwrite_dirty":true}}}),
    ];
    {
        let mut pipe = child.stdin.take().unwrap();
        for input in inputs {
            writeln!(pipe, "{input}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let replies: Vec<serde_json::Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 7);
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    let unique: std::collections::BTreeSet<_> = names.iter().collect();
    assert_eq!(unique.len(), names.len(), "tool names are unique");
    assert!(names.contains(&"ted_epic_pr_check"));
    assert!(names.contains(&"ted_epic_integration_check"));
    assert_eq!(names.len(), 122);
    let inventory = tools
        .iter()
        .find(|tool| tool["name"] == "ted_worklog_inventory")
        .expect("read-only worklog inventory is advertised");
    assert_eq!(
        inventory["annotations"],
        serde_json::json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false})
    );
    assert_eq!(
        inventory["inputSchema"]["required"],
        serde_json::json!(["date"])
    );
    assert_eq!(inventory["inputSchema"]["additionalProperties"], false);
    assert!(
        names.contains(&"ted_workspace_package_set")
            && names.contains(&"ted_workspace_package_review")
    );
    for name in [
        "list",
        "inspect",
        "read",
        "diff",
        "save",
        "baselines",
        "history",
        "history_commit",
        "history_diff",
        "commit_diff",
        "structural_diff",
        "structural_commit_diff",
        "review_summary",
        "review_commit_summary",
    ] {
        assert!(
            tools
                .iter()
                .any(|tool| tool["name"] == format!("ted_project_{name}"))
        );
    }
    for r in &replies[2..5] {
        assert_eq!(r["result"]["isError"], false, "{r}");
    }
    assert!(
        replies[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Example Doc")
    );
    assert!(
        replies[4]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Missing source")
    );
    assert_eq!(replies[5]["result"]["isError"], true);
    assert_eq!(replies[6]["result"]["isError"], true);
    let args = std::fs::read_to_string(cwd.path().join("confluence-args")).unwrap();
    assert!(args.contains("wiki\nlint\n--mirror="));
    assert!(args.contains("mirror with space"));
    assert!(!args.contains("push"));
}

#[test]
fn ted_workspace_mcp_preserves_existing_claude_session_and_focus() {
    use std::io::Write;
    use std::process::Stdio;
    let cwd = tempfile::tempdir().unwrap();
    let cfg = cwd.path().join("ted.toml");
    let executable = toml::Value::String(fake_radar().to_string_lossy().into_owned());
    std::fs::write(&cfg,format!("version = 1\n[radar]\nexecutable = {executable}\n[workflows]\ndirectory = \"workflows\"\n")).unwrap();
    let state = cwd.path().join(".ted/work/DEMO-1");
    std::fs::create_dir_all(&state).unwrap();
    let uuid = "8bafb3ab-7ab1-4cd6-b0f4-ff10ff231234";
    let original=serde_json::to_vec_pretty(&serde_json::json!({"key":"DEMO-1","packages":[],"sessions":[{"id":"s7","agent":"Claude","external_id":uuid,"url":"","package":"","started_at":"2026-12-20T10:00:00+03:00","note":"old note"}]})).unwrap();
    std::fs::write(state.join("work.json"), &original).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["mcp", "--config"])
        .arg(&cfg)
        .arg("--cwd")
        .arg(cwd.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let call = |id: u32, name: &str, arguments: serde_json::Value| serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}});
    let inputs = [
        call(
            1,
            "ted_workspace_focus_add",
            serde_json::json!({"key":"DEMO-1"}),
        ),
        call(
            2,
            "ted_workspace_session_attach",
            serde_json::json!({"key":"DEMO-1","external_id":uuid,"cwd":cwd.path(),"repo":"example","branch":"feature/DEMO-1"}),
        ),
        call(
            3,
            "ted_workspace_session_checkpoint",
            serde_json::json!({"key":"DEMO-1","external_id":uuid,"summary":"Review ready","next_action":"Run tests"}),
        ),
        call(4, "ted_workspace_overview", serde_json::json!({})),
        call(
            5,
            "ted_workspace_resume_info",
            serde_json::json!({"key":"DEMO-1","id":"s7"}),
        ),
        call(
            6,
            "ted_workspace_resume",
            serde_json::json!({"key":"DEMO-1","id":"s7","confirmed":false}),
        ),
        call(
            7,
            "ted_workspace_work_get",
            serde_json::json!({"key":"DEMO-1"}),
        ),
        call(8, "ted_workspace_live_versions", serde_json::json!({})),
    ];
    {
        let mut pipe = child.stdin.take().unwrap();
        for i in inputs {
            writeln!(pipe, "{i}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let replies: Vec<serde_json::Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 8);
    for (idx, r) in replies.iter().enumerate() {
        assert_eq!(r["result"]["isError"], idx == 5, "{r}");
    }
    let val = |i: usize| {
        serde_json::from_str::<serde_json::Value>(
            replies[i]["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap()
    };
    assert_eq!(val(1)["id"], "s7");
    assert_eq!(val(3)["focus"][0], "DEMO-1");
    assert_eq!(val(3)["focus_sessions"][0]["next_action"], "Run tests");
    assert_eq!(val(4)["args"], serde_json::json!(["--resume", uuid]));
    assert!(
        val(4)["initial_prompt"].is_null(),
        "resume must not replay startup"
    );
    assert_eq!(val(7)["services"]["order"], "origin/release/DEMO-1");
    assert_eq!(val(7)["services"]["order-dev"], "origin/release/dev");
    assert_eq!(val(7)["services"]["order-test"], "origin/release/test");
    assert_eq!(val(4)["cwd"].as_str(), cwd.path().to_str());
    assert!(!cwd.path().join("live-write").exists());
    assert_eq!(val(6)["work"]["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(val(6)["work"]["sessions"][0]["note"], "old note");
    assert_eq!(
        std::fs::read(state.join("work.pre-workspace.json")).unwrap(),
        original
    );
}

#[tokio::test]
async fn workflow_event_inputs_extract_policy_and_when_skip() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let workflow = ted::workflow::Workflow::parse(
        r#"
version = 1
id = "gate-demo"

[[triggers]]
type = "event"
source = "bitbucket.pr.assigned_or_updated"
interval_seconds = 300

[[steps]]
id = "issue"
action = { type = "extract", from = "${event.title}", pattern = "[A-Z][A-Z0-9]+-\\d+" }

[[steps]]
id = "gate"
needs = ["issue"]
action = { type = "policy", default = "review", rules = [
  { id = "draft", if = "${event.draft} == 'true'", decision = "skip", reason = "draft PR" },
  { id = "tiny", if = "${event.files} < 2", decision = "auto", reason = "tiny change" },
] }

[[steps]]
id = "analyze"
needs = ["gate", "issue"]
when = "${steps.gate./decision} == 'review'"
action = { type = "extract", from = "${steps.issue./match}", pattern = "[A-Z]+" }

[[steps]]
id = "queue"
needs = ["analyze"]
action = { type = "extract", from = "${steps.analyze./match}", pattern = ".+" }
"#,
    )
    .unwrap();
    let run = |files: u32, draft: bool| {
        let workflow = &workflow;
        let bridge = &bridge;
        async move {
            let inputs =
                serde_json::json!({"title": "PROJ-12 fix retry", "files": files, "draft": draft});
            let out = workflow
                .run("bitbucket.pr.assigned_or_updated", &inputs, bridge)
                .await
                .unwrap();
            serde_json::to_value(out).unwrap()
        }
    };
    let big = run(5, false).await;
    assert_eq!(big["steps"][0]["output"]["match"], "PROJ-12");
    assert_eq!(big["steps"][1]["output"]["decision"], "review");
    assert!(big["steps"][2].get("skipped").is_none());
    assert_eq!(big["steps"][3]["output"]["match"], "PROJ");

    let tiny = run(1, false).await;
    assert_eq!(tiny["steps"][1]["output"]["rule"], "tiny");
    assert_eq!(tiny["steps"][2]["skipped"], true);
    // Dependents of a skipped step are skipped too.
    assert_eq!(tiny["steps"][3]["skipped"], true);

    let draft = run(9, true).await;
    assert_eq!(draft["steps"][1]["output"]["reason"], "draft PR");
}

#[tokio::test]
async fn workflow_agent_waits_resumes_and_queues_approval_once_per_commit() {
    use ted::{
        approvals,
        prs::DraftStore,
        workflow_run::{RunStatus, RunStore},
    };
    let cwd = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let workflow = ted::workflow::Workflow::parse(
        r#"
version = 1
id = "pr-twin"

[idempotency]
entity = "${event.project}/${event.repo}/${event.pr}"
version = "${event.head}"

[[triggers]]
type = "event"
source = "bitbucket.pr.assigned_or_updated"

[[steps]]
id = "gate"
action = { type = "policy", default = "review", rules = [
  { id = "draft", if = "${event.draft} == 'true'", decision = "skip" },
] }

[[steps]]
id = "analyze"
needs = ["gate"]
when = "${steps.gate./decision} == 'review'"
action = { type = "agent", prompt = "Review the PR.", output_schema = "pr_findings" }

[[steps]]
id = "queue"
needs = ["analyze"]
action = { type = "enqueue_approval", kind = "bitbucket_review", payload = "${steps.analyze}", project = "${event.project}", repo = "${event.repo}", pr = "${event.pr}", head = "${event.head}" }
"#,
    )
    .unwrap();
    let store = RunStore::new(state.path());
    let go = |inputs: serde_json::Value| {
        let (workflow, bridge, store) = (&workflow, &bridge, &store);
        let (state, base) = (state.path(), cwd.path());
        async move {
            workflow
                .execute(
                    "bitbucket.pr.assigned_or_updated",
                    &inputs,
                    bridge,
                    None,
                    store,
                    state,
                    base,
                )
                .await
                .unwrap()
        }
    };
    let inputs = serde_json::json!({"project":"P","repo":"svc","pr":7,"head":"abc","draft":false});

    // 1. The agent step prepares its folder and the run waits.
    let (run, out) = go(inputs.clone()).await;
    let out = out.unwrap();
    assert_eq!(out.waiting_on.as_deref(), Some("analyze"));
    let dir = out.agent_dir.unwrap();
    assert!(dir.join("TASK.md").is_file() && dir.join("input.json").is_file());
    assert_eq!(run.status, RunStatus::Deciding);

    // 2. A bad result is set aside and the agent is asked again.
    std::fs::write(dir.join("result.json"), r#"{"summary":"x"}"#).unwrap();
    let (_, out) = go(inputs.clone()).await;
    let out = out.unwrap();
    assert!(out.waiting_error.is_some() && dir.join("result.rejected.json").is_file());

    // 3. A valid result resumes the run and queues the approval.
    std::fs::write(
        dir.join("result.json"),
        r#"{"summary":"Retry added","risk_level":"medium","findings":[{"file":"A.java","line":4,"severity":"warn","comment":"Read the timeout from config."}],"suggested_action":"comment_only"}"#,
    )
    .unwrap();
    let (run, out) = go(inputs.clone()).await;
    assert!(out.unwrap().waiting_on.is_none());
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    let approvals = approvals::Store::new(state.path()).list().unwrap();
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].status, approvals::Status::Pending);
    let drafts = DraftStore::new(state.path()).load("P", "svc", 7).unwrap();
    assert_eq!((drafts.head.as_str(), drafts.drafts.len()), ("abc", 1));
    assert!(!drafts.drafts[0].published);

    // 4. The same commit never runs again; a new commit does.
    let (again, out) = go(inputs.clone()).await;
    assert!(out.is_none() && again.id == run.id);
    let mut next = inputs.clone();
    next["head"] = "def".into();
    let (other, out) = go(next).await;
    assert_ne!(other.id, run.id);
    assert!(out.unwrap().waiting_on.is_some());

    // 5. A draft PR is skipped by the policy and never reaches the agent.
    let draft = serde_json::json!({"project":"P","repo":"svc","pr":8,"head":"abc","draft":true});
    let (skipped, out) = go(draft).await;
    assert_eq!(skipped.status, RunStatus::Skipped);
    assert!(
        out.unwrap()
            .steps
            .iter()
            .all(|s| s.id == "gate" || s.skipped)
    );
}

#[tokio::test]
async fn policy_step_uses_the_pr_gate_rules_of_ted_toml() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let ted = ted::config::TedConfig::parse(
        r#"
version = 1
[radar]
executable = "radar"
[workflows]
directory = "workflows"
[pr_gate]
enabled = true
[[pr_gate.rules]]
id = "any"
target_pattern = ".*"
decision = "auto_approve"
"#,
    )
    .unwrap();
    let state = tempfile::tempdir().unwrap();
    let store = ted::review_task::Store::new(state.path());
    let ctx = ted::workflow::ReviewContext {
        store: &store,
        config: &ted.prs,
        gate: Some(&ted.pr_gate),
    };
    let workflow = Workflow::parse(
        r#"
version = 1
id = "gate-pr"
[[triggers]]
type = "cli"
command = "run"
[[steps]]
id = "pr"
action = { type = "radar", argv = ["bb", "view-pr", "--project", "DEMO", "--repo", "coupon-svc", "--pr", "42"] }
[[steps]]
id = "diff"
action = { type = "radar", argv = ["bb", "diff", "--project", "DEMO", "--repo", "coupon-svc", "--pr", "42"] }
[[steps]]
id = "gate"
needs = ["pr", "diff"]
action = { type = "policy", pr = "${steps.pr./pull_request}", diff = "${steps.diff}" }
"#,
    )
    .unwrap();
    let out = workflow
        .run_with("run", &serde_json::json!({}), &bridge, Some(&ctx))
        .await
        .unwrap();
    let gate = &out.steps[2].output;
    assert!(
        ["auto", "review", "skip", "blocked"].contains(&gate["decision"].as_str().unwrap()),
        "{gate}"
    );
    assert!(gate["reason"].is_string(), "{gate}");
    // Without the [pr_gate] context the step is rejected, never silently approved.
    let err = workflow
        .run("run", &serde_json::json!({}), &bridge)
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("pr_gate"), "{err:#}");
}

fn finding() -> ted::workflow_agent::Findings {
    ted::workflow_agent::Findings {
        summary: "s".into(),
        risk_level: "low".into(),
        findings: vec![ted::workflow_agent::Finding {
            file: "src/main/resources/application.yml".into(),
            line: 2,
            severity: "warn".into(),
            comment: "Keep the limit in config.".into(),
        }],
        suggested_action: "comment_only".into(),
        jira_reply_draft: None,
    }
}

const LIVE_HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

#[tokio::test]
async fn approval_sends_only_what_was_previewed_and_only_once() {
    use ted::{approvals, prs::DraftStore};
    let cwd = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cfg = config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let store = approvals::Store::new(state.path());
    let wrote = || cwd.path().join("bb-write").exists();

    // A newer PR commit than the one the drafts were written for: nothing is sent.
    let old = store
        .enqueue_pr_review(
            "r1",
            "DEMO",
            "coupon-svc",
            42,
            &"a".repeat(40),
            &finding(),
            "draft",
            None,
        )
        .await
        .unwrap();
    let out = store
        .approve(
            &bridge,
            &old.id,
            &approvals::Approve {
                expected: store.show(&old.id).unwrap().expected.unwrap(),
                confirmed: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(out.status, approvals::Status::Failed);
    assert!(
        out.error.as_deref().unwrap().contains("new commit"),
        "{:?}",
        out.error
    );
    assert!(!wrote(), "stale head must not write");
    store.reject(&old.id).unwrap();

    // The drafts are edited behind the card's back: refused before anything happens.
    let a = store
        .enqueue_pr_review(
            "r2",
            "DEMO",
            "coupon-svc",
            42,
            LIVE_HEAD,
            &finding(),
            "draft",
            None,
        )
        .await
        .unwrap();
    let drafts = DraftStore::new(state.path());
    let mut changed = drafts.load("DEMO", "coupon-svc", 42).unwrap();
    changed.drafts[0].text = "Something else".into();
    drafts.save("DEMO", "coupon-svc", 42, &changed).unwrap();
    assert!(
        store
            .approve(
                &bridge,
                &a.id,
                &approvals::Approve {
                    expected: a.snapshot.clone().unwrap(),
                    confirmed: true
                }
            )
            .await
            .is_err()
    );
    assert_eq!(
        store.load(&a.id).unwrap().status,
        approvals::Status::Pending
    );
    assert!(!wrote());

    // Out-of-band changes invalidate the card; editing must not legitimize them.
    assert!(store.show(&a.id).unwrap().expected.is_none());
    assert!(
        store
            .edit(
                &a.id,
                &approvals::Edit {
                    expected: a.snapshot.clone().unwrap(),
                    drafts: vec![approvals::DraftEdit {
                        index: 0,
                        text: Some("stale".into()),
                        delete: false
                    }],
                    text: None
                }
            )
            .is_err()
    );
    store.reject(&a.id).unwrap();
    // A new review is required. An edit through the queue creates a new preview.
    let a = store
        .enqueue_pr_review(
            "r3",
            "DEMO",
            "coupon-svc",
            42,
            LIVE_HEAD,
            &finding(),
            "draft",
            None,
        )
        .await
        .unwrap();
    let seen = store.show(&a.id).unwrap().expected.unwrap();
    let edited = store
        .edit(
            &a.id,
            &approvals::Edit {
                drafts: vec![approvals::DraftEdit {
                    index: 0,
                    text: Some("Final text".into()),
                    delete: false,
                }],
                expected: seen.clone(),
                text: None,
            },
        )
        .unwrap();
    assert_ne!(edited.snapshot.as_deref(), Some(seen.as_str()));
    assert!(
        store
            .approve(
                &bridge,
                &a.id,
                &approvals::Approve {
                    expected: seen.clone(),
                    confirmed: true
                }
            )
            .await
            .is_err()
    );
    assert!(!wrote());

    // The previewed version goes out exactly once, even when two sends race.
    let fresh = edited.snapshot.clone().unwrap();
    let request = approvals::Approve {
        expected: fresh,
        confirmed: true,
    };
    let (x, y) = tokio::join!(
        store.approve(&bridge, &a.id, &request),
        store.approve(&bridge, &a.id, &request),
    );
    assert_eq!([x.is_ok(), y.is_ok()].iter().filter(|ok| **ok).count(), 1);
    assert_eq!(store.load(&a.id).unwrap().status, approvals::Status::Sent);
    let sent = std::fs::read_to_string(cwd.path().join("bb-write")).unwrap();
    assert!(sent.contains("Final text"), "{sent}");
    assert!(store.reject(&a.id).is_err());
    assert!(store.edit(&a.id, &approvals::Edit::default()).is_err());
}

#[tokio::test]
async fn a_waiting_run_with_a_review_draft_step_resumes_after_the_agent_answers() {
    use ted::{
        config::TedConfig,
        workflow_run::{RunStatus, RunStore},
        workflow_runner::Runner,
    };
    let tmp = tempfile::tempdir().unwrap();
    let wf_dir = tmp.path().join("workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();
    std::fs::write(
        wf_dir.join("twin.toml"),
        r#"
version = 1
id = "twin"
[[triggers]]
type = "manual"
name = "ui.review"
[[steps]]
id = "draft"
action = { type = "review-draft", project = "${event.project}", repo = "${event.repo}", pr = "${event.pr}" }
[[steps]]
id = "analyze"
needs = ["draft"]
action = { type = "agent", prompt = "Review the PR.", output_schema = "pr_findings" }
"#,
    )
    .unwrap();
    let executable = toml::Value::String(fake_radar().to_string_lossy().into_owned());
    let config = TedConfig::parse(&format!(
        "version = 1\n[radar]\nexecutable = {executable}\n[workflows]\ndirectory = {:?}\nrunner = true\n",
        wf_dir.display().to_string()
    ))
    .unwrap();
    let state = tmp.path().join("state");
    let runner = Runner {
        config: &config,
        state_dir: &state,
        radar_cwd: tmp.path(),
        launcher: None,
    };
    let input = serde_json::json!({"project": "DEMO", "repo": "coupon-svc", "pr": 42});
    let first = runner
        .fire("ui.review", &input, Some("twin"))
        .await
        .unwrap();
    assert_eq!(first[0]["waiting_on"], "analyze", "{first:?}");
    let runs = RunStore::new(&state);
    let id = first[0]["run"].as_str().unwrap().to_owned();
    assert_eq!(runs.load(&id).unwrap().status, RunStatus::Deciding);
    std::fs::write(
        runs.step_dir(&id, "analyze").unwrap().join("result.json"),
        r#"{"summary":"ok","risk_level":"low","findings":[],"suggested_action":"none"}"#,
    )
    .unwrap();
    // The daemon's next pass resumes it with the same review context; it must not stop at
    // "review-draft needs a review task store".
    let report = runner.tick(chrono::Local::now()).await;
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.resumed, 1);
    assert_ne!(runs.load(&id).unwrap().status, RunStatus::Deciding);
}

#[tokio::test]
async fn output_marks_a_wrongly_shaped_answer_as_error_not_success() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let log = ted::output::OutputLog::default();
    let bridge = RadarBridge::new(&cfg, cwd.path()).observed(Some(&log));
    // Exit 0 and valid JSON, but not a pull request answer: the typed read refuses it.
    let bad = bridge
        .read(ReadRequest::BitbucketPr {
            project: "DEMO",
            repo: "bad",
            pr: 42,
        })
        .await;
    assert!(bad.is_err());
    let v = serde_json::to_value(log.snapshot()).unwrap();
    assert_eq!(v["history"][0]["status"], "error");
    assert_eq!(v["history"][0]["detail"], "Yanıt doğrulaması reddetti");
    assert_eq!(v["history"][0]["net"]["error"], "validation");
    assert!(
        !v["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["status"] == "success"),
        "no last success from a refused answer"
    );
    // A well-formed answer is still recorded as a success.
    bridge
        .read(ReadRequest::BitbucketPr {
            project: "DEMO",
            repo: "coupon-svc",
            pr: 42,
        })
        .await
        .unwrap();
    let v = serde_json::to_value(log.snapshot()).unwrap();
    assert_eq!(
        v["history"].as_array().unwrap().last().unwrap()["status"],
        "success"
    );
}

#[tokio::test]
async fn generic_read_rejects_known_mutators_even_with_stale_radar_read_labels() {
    let commands: &[&[&str]] = &[
        &[
            "bb",
            "review-status",
            "--project",
            "DEMO",
            "--repo",
            "svc",
            "--pr",
            "7",
            "--user-slug",
            "fixture",
            "--status",
            "APPROVED",
        ],
        &[
            "bitbucket",
            "review-status",
            "--project",
            "DEMO",
            "--repo",
            "svc",
            "--pr",
            "7",
            "--user-slug",
            "fixture",
            "--status",
            "APPROVED",
        ],
        &[
            "confluence",
            "pull",
            "1",
            "--mirror",
            "fixture-mirror",
            "--overwrite-dirty",
        ],
        &["confluence", "sync", "--mirror", "fixture-mirror"],
        &["confluence", "graph", "build", "--mirror", "fixture-mirror"],
        &["payload", "store", "fixture.txt"],
    ];
    let cfg = config();
    for words in commands {
        let cwd = tempfile::tempdir().unwrap();
        let bridge = RadarBridge::new(&cfg, cwd.path());
        let argv: Vec<String> = words.iter().map(|s| (*s).into()).collect();
        let caps = bridge.capabilities().await.unwrap();
        assert!(
            caps["commands"].as_array().unwrap().iter().any(|c| {
                c["access"] == "read" && argv.join(" ").starts_with(c["path"].as_str().unwrap())
            }),
            "fixture must actually advertise the old false-read: {argv:?}"
        );
        let definition = format!(
            "version = 1\nid = \"stale-capability\"\n[[triggers]]\ntype = \"cli\"\ncommand = \"run\"\n[[steps]]\nid = \"unsafe\"\naction = {{ type = \"radar\", argv = {} }}\n",
            serde_json::to_string(&argv).unwrap()
        );
        let result = Workflow::parse(&definition)
            .unwrap()
            .run("run", &serde_json::json!({}), &bridge)
            .await;
        let error = format!("{:#}", result.unwrap_err());
        assert!(
            error.contains("legacy capability false-read"),
            "{argv:?}: {error}"
        );
        // Defense at the resolved raw-read boundary as well; not just a
        // manifest/help test. The fake records every substantive command.
        let error = bridge
            .read(ReadRequest::Raw { argv: &argv })
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("legacy capability false-read"));
        assert!(!cwd.path().join("executed").exists(), "{argv:?}");
        assert!(!cwd.path().join("bb-write").exists(), "{argv:?}");
    }
    // Exact command matching, not a prefix ban on the genuinely read-only
    // sync-preview sibling.
    let safe = serde_json::json!({"schema":"radar.capabilities","schema_version":1,
        "commands":[{"path":"confluence sync-preview","access":"read","options":[]}]});
    assert_eq!(
        ted::radar_bridge::check_read_command(
            &safe,
            &["confluence".into(), "sync-preview".into(), "1".into()]
        )
        .unwrap(),
        "confluence sync-preview"
    );
}

#[tokio::test]
async fn output_records_radar_call_class_without_inventing_status_or_leaking() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = config();
    let log = ted::output::OutputLog::default();
    let bridge = RadarBridge::new(&cfg, cwd.path()).observed(Some(&log));
    bridge
        .read(ReadRequest::JiraIssue { key: "DEMO-1" })
        .await
        .unwrap();
    // Fails with an unattested exit: no HTTP status may be shown.
    assert!(
        bridge
            .read(ReadRequest::JiraIssue { key: "ERROR-1" })
            .await
            .is_err()
    );
    let j = serde_json::to_string(&log.snapshot()).unwrap();
    assert!(j.contains("\"source\":\"radar.jira\""), "{j}");
    assert!(j.contains("\"status\":\"success\"") && j.contains("\"status\":\"error\""));
    assert!(j.contains("\"http_status\":null") && !j.contains("\"http_status\":7"));
    // The successful call really reached radar: sent, not "local, not sent".
    let v = serde_json::to_value(log.snapshot()).unwrap();
    let ok = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["status"] == "success")
        .unwrap();
    assert_eq!(ok["net"]["sent"], true);
    assert_eq!(ok["net"]["stage"], "response_validation");
    let bad = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["status"] == "error")
        .unwrap();
    assert_eq!(bad["net"]["sent"], true);
    assert!(j.contains("\"error\":\"transport\""), "{j}");
    assert!(!j.contains("simulated radar error") && !j.contains("ERROR-1"));
}
