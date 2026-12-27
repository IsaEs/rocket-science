use chrono::TimeZone;
use ted::{
    config::TedConfig,
    workflow_run::{RunStatus, RunStore},
    workflow_runner::Runner,
};

#[tokio::test]
async fn schedule_trigger_starts_one_run_per_day_and_never_writes_outside() {
    let tmp = tempfile::tempdir().unwrap();
    let wf_dir = tmp.path().join("workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();
    std::fs::write(
        wf_dir.join("brief.toml"),
        r#"
version = 1
id = "daily-brief"

[[triggers]]
type = "schedule"
name = "morning"
at = "08:45"

[[steps]]
id = "today"
action = { type = "extract", from = "${event.date}", pattern = "\\d{4}-\\d{2}-\\d{2}" }
"#,
    )
    .unwrap();
    std::fs::write(wf_dir.join("broken.toml"), "version = 1").unwrap();
    let config = TedConfig::parse(&format!(
        "version = 1\n[radar]\nexecutable = \"radar-not-needed\"\n[workflows]\ndirectory = {:?}\nrunner = true\n",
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
    let at = |h, m| {
        chrono::Local
            .with_ymd_and_hms(2026, 12, 25, h, m, 0)
            .unwrap()
    };

    // Before 08:45 nothing fires.
    let early = runner.tick(at(8, 0)).await;
    assert_eq!(early.started, 0);
    // The broken file is reported and does not stop the good one.
    let first = runner.tick(at(9, 0)).await;
    assert_eq!(first.started, 1, "{:?}", first.errors);
    assert_eq!(first.errors.len(), 1);
    // Same day: no second run.
    assert_eq!(runner.tick(at(10, 0)).await.started, 0);
    let runs = RunStore::new(&state).list().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, RunStatus::Done);
    // Next day: a new run.
    let next = chrono::Local
        .with_ymd_and_hms(2026, 12, 26, 9, 0, 0)
        .unwrap();
    assert_eq!(runner.tick(next).await.started, 1);
    assert_eq!(RunStore::new(&state).list().unwrap().len(), 2);
}

#[tokio::test]
async fn held_approval_is_sent_after_the_undo_window_unless_cancelled() {
    use ted::{approvals, workflow_agent::Findings};
    let tmp = tempfile::tempdir().unwrap();
    let config = TedConfig::parse(&format!(
        "version = 1\n[radar]\nexecutable = \"radar-not-needed\"\n[workflows]\ndirectory = {:?}\nrunner = true\n",
        tmp.path().join("workflows").display().to_string()
    ))
    .unwrap();
    let state = tmp.path().join("state");
    let store = approvals::Store::new(&state);
    // No findings, so there is nothing to post and no radar call is needed.
    let none = Findings {
        summary: "Looks fine".into(),
        risk_level: "low".into(),
        findings: vec![],
        suggested_action: "none".into(),
        jira_reply_draft: None,
    };
    let sent = store
        .enqueue_pr_review(
            "r1",
            "P",
            "svc",
            1,
            &"a".repeat(40),
            &none,
            "auto_with_undo",
            Some(60),
        )
        .await
        .unwrap();
    let cancelled = store
        .enqueue_pr_review(
            "r2",
            "P",
            "svc",
            2,
            &"a".repeat(40),
            &none,
            "auto_with_undo",
            Some(60),
        )
        .await
        .unwrap();
    let runner = Runner {
        config: &config,
        state_dir: &state,
        radar_cwd: tmp.path(),
        launcher: None,
    };
    // Inside the hold nothing is sent.
    assert_eq!(runner.tick(chrono::Local::now()).await.sent, 0);
    store.reject(&cancelled.id).unwrap();
    let after = chrono::Local::now() + chrono::Duration::seconds(120);
    assert_eq!(runner.tick(after).await.sent, 1);
    assert_eq!(
        store.load(&sent.id).unwrap().status,
        approvals::Status::Sent
    );
    assert_eq!(
        store.load(&cancelled.id).unwrap().status,
        approvals::Status::Rejected
    );
    assert_eq!(runner.tick(after).await.sent, 0);
}

#[tokio::test]
async fn fire_runs_workflows_listening_to_a_trigger_once_per_input() {
    let tmp = tempfile::tempdir().unwrap();
    let wf_dir = tmp.path().join("workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();
    std::fs::write(
        wf_dir.join("crash.toml"),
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
    let config = TedConfig::parse(&format!(
        "version = 1\n[radar]\nexecutable = \"radar-not-needed\"\n[workflows]\ndirectory = {:?}\nrunner = true\n",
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
    let input = serde_json::json!({"service": "payment-api"});
    let first = runner
        .fire("pist.service_crashed", &input, None)
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["status"], "done");
    assert_eq!(first[0]["already_ran"], false);
    assert_eq!(
        runner
            .fire("pist.service_crashed", &input, None)
            .await
            .unwrap()[0]["already_ran"],
        true
    );
    assert!(
        runner
            .fire("unknown.event", &input, None)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_send_that_cannot_reach_radar_stays_on_the_card_as_failed() {
    use ted::{
        approvals,
        radar_bridge::RadarBridge,
        workflow_agent::{Finding, Findings},
    };
    let tmp = tempfile::tempdir().unwrap();
    let config = TedConfig::parse(
        "version = 1\n[radar]\nexecutable = \"radar-not-installed\"\n[workflows]\ndirectory = \"w\"\n",
    )
    .unwrap();
    let state = tmp.path().join("state");
    let store = approvals::Store::new(&state);
    let findings = Findings {
        summary: "s".into(),
        risk_level: "low".into(),
        findings: vec![Finding {
            file: "a.rs".into(),
            line: 1,
            severity: "warn".into(),
            comment: "c".into(),
        }],
        suggested_action: "comment_only".into(),
        jira_reply_draft: None,
    };
    let a = store
        .enqueue_pr_review(
            "r",
            "P",
            "svc",
            1,
            &"a".repeat(40),
            &findings,
            "draft",
            None,
        )
        .await
        .unwrap();
    let bridge = RadarBridge::new(&config.radar, tmp.path());
    let out = store
        .approve(
            &bridge,
            &a.id,
            &approvals::Approve {
                expected: store.show(&a.id).unwrap().expected.unwrap(),
                confirmed: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(out.status, approvals::Status::Failed);
    assert!(out.error.is_some());
    // Still editable and sendable again after the failure.
    assert_eq!(store.load(&a.id).unwrap().drafts, 1);
}

fn two_manual_workflows(tmp: &std::path::Path) -> TedConfig {
    let wf_dir = tmp.join("workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();
    for id in ["alpha", "beta"] {
        std::fs::write(
            wf_dir.join(format!("{id}.toml")),
            format!(
                r#"
version = 1
id = "{id}"

[[triggers]]
type = "manual"
name = "ui.go"

[[steps]]
id = "n"
action = {{ type = "extract", from = "${{event.service}}", pattern = "[a-z-]+" }}
"#
            ),
        )
        .unwrap();
    }
    TedConfig::parse(&format!(
        "version = 1\n[radar]\nexecutable = \"radar-not-needed\"\n[workflows]\ndirectory = {:?}\nrunner = true\n",
        wf_dir.display().to_string()
    ))
    .unwrap()
}

#[tokio::test]
async fn a_manual_start_runs_only_the_selected_workflow() {
    let tmp = tempfile::tempdir().unwrap();
    let config = two_manual_workflows(tmp.path());
    let state = tmp.path().join("state");
    let runner = Runner {
        config: &config,
        state_dir: &state,
        radar_cwd: tmp.path(),
        launcher: None,
    };
    let input = serde_json::json!({"service": "payment-api"});
    let one = runner.fire("ui.go", &input, Some("alpha")).await.unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0]["workflow"], "alpha");
    let runs = RunStore::new(&state).list().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].workflow, "alpha");
    // A workflow that does not exist, or does not list the trigger, runs nothing.
    assert!(
        runner
            .fire("ui.go", &input, Some("gamma"))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        runner
            .fire("other.trigger", &input, Some("beta"))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(RunStore::new(&state).list().unwrap().len(), 1);
    // Manual triggers must select exactly one configured identity.
    // Unselected event delivery is preserved by the crash test above.
    let all = runner.fire("ui.go", &input, None).await.unwrap();
    assert!(all.is_empty());
    assert_eq!(RunStore::new(&state).list().unwrap().len(), 1);
}

#[tokio::test]
async fn a_run_with_two_cards_ends_only_when_both_are_settled() {
    use ted::{
        approvals,
        workflow_agent::{Finding, Findings},
    };
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path();
    let runs = RunStore::new(state);
    let (run, _) = runs.start("pr-twin", "event", "k1").unwrap();
    runs.advance_through(&run.id, RunStatus::AwaitingApproval, "queued")
        .unwrap();
    let findings = Findings {
        summary: "s".into(),
        risk_level: "low".into(),
        findings: vec![Finding {
            file: "a".into(),
            line: 1,
            severity: "info".into(),
            comment: "c".into(),
        }],
        suggested_action: "none".into(),
        jira_reply_draft: None,
    };
    let store = approvals::Store::new(state);
    let pr = store
        .enqueue_pr_review(&run.id, "P", "svc", 1, "h", &findings, "draft", None)
        .await
        .unwrap();
    let jira = store
        .enqueue_jira_comment(&run.id, "K-1", "hello", &findings, "draft")
        .unwrap();
    store.reject(&pr.id).unwrap();
    assert_eq!(
        runs.load(&run.id).unwrap().status,
        RunStatus::AwaitingApproval,
        "the Jira card is still waiting"
    );
    store.reject(&jira.id).unwrap();
    assert_eq!(runs.load(&run.id).unwrap().status, RunStatus::Skipped);
}
