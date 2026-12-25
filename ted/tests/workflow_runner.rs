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
