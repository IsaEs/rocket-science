//! Background runner for workflow files: fires `event` / `schedule` triggers,
//! resumes runs whose agent has written `result.json`, and (optionally) starts
//! the configured `[agent]` command for a waiting step.
//!
//! The runner is read-only towards the outside world. Anything that would be
//! written to Bitbucket or Jira is queued as an approval (see `approvals`).
//!
//! Trigger bookkeeping lives in `<state_dir>/workflow-triggers.json`.

use crate::{
    agent_run::{Launcher, RunMode},
    config::TedConfig,
    prs,
    radar_bridge::RadarBridge,
    review_task::write_atomic,
    workflow::{Trigger, Workflow},
    workflow_run::{RunStatus, RunStore},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const PR_SOURCE: &str = "bitbucket.pr.assigned_or_updated";
pub const JIRA_SOURCE: &str = "jira.assigned";
pub const GRAYLOG_SOURCE: &str = "graylog.error_spike";
const DEFAULT_JIRA_JQL: &str =
    "assignee = currentUser() AND resolution = Unresolved AND updated >= -1d ORDER BY updated DESC";
const DEFAULT_INTERVAL: u64 = 300;
/// New runs started per tick, so a first poll cannot start a hundred agents.
const MAX_NEW_RUNS: usize = 20;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Triggers {
    /// `workflow|source` -> unix time of the last poll.
    #[serde(default)]
    polled: BTreeMap<String, i64>,
    /// `workflow|name` -> last schedule slot that fired (`2026-12-25` or a tick number).
    #[serde(default)]
    slots: BTreeMap<String, String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub started: usize,
    pub resumed: usize,
    pub agents_started: usize,
    /// Held approvals sent after their undo window.
    pub sent: usize,
    pub errors: Vec<String>,
}

pub struct Runner<'a> {
    pub config: &'a TedConfig,
    pub state_dir: &'a Path,
    pub radar_cwd: &'a Path,
    pub launcher: Option<&'a Arc<Launcher>>,
}

/// Workflow files (`*.toml`) of the configured directory; broken files are reported, not fatal.
pub fn load_all(dir: &Path) -> (Vec<(PathBuf, Workflow)>, Vec<String>) {
    let mut found = Vec::new();
    let mut errors = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (found, errors);
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    paths.sort();
    for path in paths {
        let parsed = std::fs::read_to_string(&path)
            .map_err(anyhow::Error::from)
            .and_then(|t| Workflow::parse(&t))
            .and_then(|w| w.validate().map(|()| w));
        match parsed {
            Ok(w) => found.push((path, w)),
            Err(e) => errors.push(format!("{}: {e:#}", path.display())),
        }
    }
    (found, errors)
}

/// What a polled event source needs besides its name.
struct EventParams<'a> {
    query: Option<&'a str>,
    threshold: Option<u32>,
    range_seconds: Option<u32>,
    environment: &'a str,
    stream_id: &'a str,
    now: chrono::DateTime<chrono::Local>,
}

/// Inputs of one Jira issue assigned to me; `updated` makes a changed issue a new event.
pub fn jira_event(issue: &Value) -> Value {
    json!({
        "key": issue["key"],
        "summary": issue["fields"]["summary"],
        "status": issue["fields"]["status"]["name"],
        "type": issue["fields"]["issuetype"]["name"],
        "updated": issue["fields"]["updated"],
    })
}

/// One event when the search returned at least `threshold` messages. `window` is the
/// number of the time window, so a long spike fires once per window, not every poll.
fn graylog_event(
    data: &Value,
    query: &str,
    threshold: u32,
    range: u32,
    params: &EventParams<'_>,
) -> Option<Value> {
    let messages = data["messages"].as_array()?;
    let count = u32::try_from(messages.len()).unwrap_or(u32::MAX);
    if count < threshold.clamp(1, 300) {
        return None;
    }
    // No message text: truncating is not redaction, and log lines carry tokens and personal
    // data that must not land in run inputs or agent prompts. The agent can search Graylog.
    Some(json!({
        "query": query,
        "count": count,
        "range_seconds": range,
        "environment": params.environment,
        "stream_id": params.stream_id,
        "window": params.now.timestamp() / i64::from(range.max(1)),
    }))
}

/// Inputs of the PR event for one PR waiting for my review.
pub fn pr_event(item: &prs::PrItem) -> Value {
    json!({
        "project": item.project,
        "repo": item.repo,
        "pr": item.id,
        "head": item.source_commit,
        "title": item.title,
        "from": item.from,
        "to": item.to,
        "author": item.author,
        "issue": item.issue.clone().unwrap_or_default(),
        // Bitbucket Data Center has no draft state; kept so policies can name it.
        "draft": false,
    })
}

impl Runner<'_> {
    fn dir(&self) -> PathBuf {
        let d = &self.config.workflows.directory;
        if d.is_absolute() {
            d.clone()
        } else {
            self.radar_cwd.join(d)
        }
    }

    fn review<'s>(
        &'s self,
        store: &'s crate::review_task::Store,
    ) -> crate::workflow::ReviewContext<'s> {
        crate::workflow::ReviewContext {
            store,
            config: &self.config.prs,
            gate: Some(&self.config.pr_gate),
        }
    }

    fn triggers_path(&self) -> PathBuf {
        self.state_dir.join("workflow-triggers.json")
    }

    fn load_triggers(&self) -> Triggers {
        std::fs::read_to_string(self.triggers_path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// One pass: fire due triggers, then resume/advance waiting runs.
    pub async fn tick(&self, now: chrono::DateTime<chrono::Local>) -> Report {
        self.tick_observed(now, None).await
    }
    pub async fn tick_observed(
        &self,
        now: chrono::DateTime<chrono::Local>,
        output: Option<&crate::output::OutputLog>,
    ) -> Report {
        let mut report = Report::default();
        let (workflows, errors) = load_all(&self.dir());
        report.errors.extend(errors);
        let store = RunStore::new(self.state_dir);
        let bridge = RadarBridge::new(&self.config.radar, self.radar_cwd).observed(output);
        let review_store = crate::review_task::Store::new(self.state_dir);
        let review = self.review(&review_store);
        let mut triggers = self.load_triggers();
        let mut budget = MAX_NEW_RUNS;

        for (path, workflow) in &workflows {
            let base = path.parent().unwrap_or(Path::new("."));
            for trigger in &workflow.triggers {
                if budget == 0 {
                    break;
                }
                let fired = match trigger {
                    Trigger::Event {
                        source,
                        interval_seconds,
                        query,
                        threshold,
                        range_seconds,
                        environment,
                        stream_id,
                    } => {
                        let key = format!("{}|{source}", workflow.id);
                        let every = i64::try_from(interval_seconds.unwrap_or(DEFAULT_INTERVAL))
                            .unwrap_or(300);
                        if now.timestamp() - triggers.polled.get(&key).copied().unwrap_or(0) < every
                        {
                            continue;
                        }
                        triggers.polled.insert(key, now.timestamp());
                        let params = EventParams {
                            query: query.as_deref(),
                            threshold: *threshold,
                            range_seconds: *range_seconds,
                            environment: environment.as_deref().unwrap_or_default(),
                            stream_id: stream_id.as_deref().unwrap_or_default(),
                            now,
                        };
                        match self.events(source, &params, &bridge).await {
                            Ok(events) => events.into_iter().map(|e| (source.clone(), e)).collect(),
                            Err(e) => {
                                report
                                    .errors
                                    .push(format!("{}: {source}: {e:#}", workflow.id));
                                continue;
                            }
                        }
                    }
                    Trigger::Schedule {
                        name,
                        at,
                        every_seconds,
                    } => match schedule_slot(at.as_deref(), *every_seconds, now) {
                        Ok(Some((slot, inputs))) => {
                            let key = format!("{}|{name}", workflow.id);
                            if triggers.slots.get(&key) == Some(&slot) {
                                continue;
                            }
                            triggers.slots.insert(key, slot);
                            vec![(name.clone(), inputs)]
                        }
                        Ok(None) => continue,
                        Err(e) => {
                            report
                                .errors
                                .push(format!("{}: {name}: {e:#}", workflow.id));
                            continue;
                        }
                    },
                    Trigger::Cli { .. } | Trigger::Manual { .. } => continue,
                };
                for (name, inputs) in fired {
                    if budget == 0 {
                        break;
                    }
                    let known = store.list().unwrap_or_default().iter().any(|r| {
                        r.dedupe_key == workflow.idempotency_key(&inputs).unwrap_or_default()
                    });
                    if known {
                        continue;
                    }
                    budget -= 1;
                    match workflow
                        .execute(
                            &name,
                            &inputs,
                            &bridge,
                            Some(&review),
                            &store,
                            self.state_dir,
                            base,
                        )
                        .await
                    {
                        Ok((_, Some(run))) => {
                            report.started += 1;
                            self.after_run(&run, &mut report);
                        }
                        Ok((_, None)) => {}
                        Err(e) => report
                            .errors
                            .push(format!("{}: {name}: {e:#}", workflow.id)),
                    }
                }
            }
        }
        if let Ok(text) = serde_json::to_vec_pretty(&triggers) {
            let _ = write_atomic(&self.triggers_path(), &text);
        }

        // `auto_with_undo` approvals whose hold passed without a cancel: send them.
        // This is the only automatic outward write, and only for workflows the person
        // configured with that mode.
        let approvals = crate::approvals::Store::new(self.state_dir);
        for due in approvals.due(now) {
            match approvals.approve_due(&bridge, &due, now).await {
                Ok(a) if a.status == crate::approvals::Status::Sent => report.sent += 1,
                Ok(a) => report.errors.push(format!(
                    "approval {} not sent: {}",
                    a.id,
                    a.error.unwrap_or_default()
                )),
                Err(e) => report.errors.push(format!("approval {}: {e:#}", due.id)),
            }
        }

        // Resume runs that wait for an agent.
        for state in store.list().unwrap_or_default() {
            if state.status != RunStatus::Deciding {
                continue;
            }
            let Some((path, workflow)) = workflows.iter().find(|(_, w)| w.id == state.workflow)
            else {
                continue;
            };
            let Ok(inputs) = store.load_inputs(&state.id) else {
                continue;
            };
            let base = path.parent().unwrap_or(Path::new("."));
            let review_store = crate::review_task::Store::new(self.state_dir);
            let review = self.review(&review_store);
            match workflow
                .execute(
                    &state.trigger,
                    &inputs,
                    &bridge,
                    Some(&review),
                    &store,
                    self.state_dir,
                    base,
                )
                .await
            {
                Ok((_, Some(run))) => {
                    if run.waiting_on.is_none() {
                        report.resumed += 1;
                    }
                    self.after_run(&run, &mut report);
                    self.check_agent_failure(&store, &state.id, &run);
                }
                Ok((_, None)) => {}
                Err(e) => report
                    .errors
                    .push(format!("{}: resume {}: {e:#}", workflow.id, state.id)),
            }
        }
        report
    }

    /// Starts every workflow that lists `trigger` (any trigger type) with these inputs, e.g. a
    /// local request from pist (`pist.service_crashed`) or the UI. Runs are idempotent per key.
    ///
    /// `workflow_id` narrows a request to exactly one workflow id (the UI's manual start button):
    /// only that workflow runs, and only if it really lists the trigger. Without it every
    /// workflow listening to the trigger runs (event fan-out, e.g. from pist).
    pub async fn fire(
        &self,
        trigger: &str,
        inputs: &Value,
        workflow_id: Option<&str>,
    ) -> Result<Vec<Value>> {
        self.fire_observed(trigger, inputs, workflow_id, None).await
    }
    pub async fn fire_observed(
        &self,
        trigger: &str,
        inputs: &Value,
        workflow_id: Option<&str>,
        output: Option<&crate::output::OutputLog>,
    ) -> Result<Vec<Value>> {
        let (workflows, _) = load_all(&self.dir());
        let store = RunStore::new(self.state_dir);
        let bridge = RadarBridge::new(&self.config.radar, self.radar_cwd).observed(output);
        let review_store = crate::review_task::Store::new(self.state_dir);
        let review = self.review(&review_store);
        let mut out = Vec::new();
        for (path, workflow) in &workflows {
            if workflow_id.is_some_and(|id| id != workflow.id) {
                continue;
            }
            if !workflow.triggers.iter().any(|t| t.name() == trigger) {
                continue;
            }
            let base = path.parent().unwrap_or(Path::new("."));
            let (state, run) = workflow
                .execute(
                    trigger,
                    inputs,
                    &bridge,
                    Some(&review),
                    &store,
                    self.state_dir,
                    base,
                )
                .await
                .with_context(|| format!("workflow {}", workflow.id))?;
            let mut report = Report::default();
            if let Some(run) = &run {
                self.after_run(run, &mut report);
            }
            out.push(json!({
                "workflow": workflow.id,
                "run": state.id,
                "status": state.status,
                "already_ran": run.is_none(),
                "waiting_on": run.as_ref().and_then(|r| r.waiting_on.clone()),
            }));
        }
        Ok(out)
    }

    async fn events(
        &self,
        source: &str,
        params: &EventParams<'_>,
        bridge: &RadarBridge<'_>,
    ) -> Result<Vec<Value>> {
        if !self
            .config
            .workflows
            .event_sources
            .iter()
            .any(|s| s == source)
        {
            anyhow::bail!(
                "Event source {source:?} is off; list it in [workflows] event_sources to enable it"
            );
        }
        match source {
            JIRA_SOURCE => {
                let jql = params.query.unwrap_or(DEFAULT_JIRA_JQL);
                let data = bridge
                    .read(crate::radar_bridge::ReadRequest::JiraSearch {
                        jql,
                        fields: "summary,status,issuetype,updated",
                        limit: 50,
                    })
                    .await?;
                Ok(data["issues"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(jira_event)
                    .collect())
            }
            GRAYLOG_SOURCE => {
                let query = params
                    .query
                    .context("graylog.error_spike needs `query` in the trigger")?;
                let threshold = params.threshold.unwrap_or(20);
                let range = params.range_seconds.unwrap_or(300);
                let data = bridge
                    .read(crate::radar_bridge::ReadRequest::GraylogSearch {
                        environment: params.environment,
                        query,
                        range_seconds: range,
                        limit: 300,
                        stream_id: params.stream_id,
                    })
                    .await?;
                Ok(graylog_event(&data, query, threshold, range, params)
                    .into_iter()
                    .collect())
            }
            PR_SOURCE => {
                let items = prs::list(bridge, &self.config.prs).await?;
                Ok(items
                    .iter()
                    .filter(|i| i.group == prs::WAITING)
                    .map(pr_event)
                    .collect())
            }
            other => anyhow::bail!("Event source {other:?} is not implemented yet"),
        }
    }

    /// Starts the agent for a waiting step, once (opt-in: `workflows.start_agent`).
    fn after_run(&self, run: &crate::workflow::WorkflowRun, report: &mut Report) {
        let (Some(dir), Some(launcher)) = (&run.agent_dir, self.launcher) else {
            return;
        };
        let marker = dir.join("agent-started");
        if !self.config.workflows.start_agent || !self.config.agent.enabled() || marker.exists() {
            return;
        }
        match launcher.start(&self.config.agent, dir, Some(RunMode::Background), None) {
            Ok(started) => {
                let _ = std::fs::write(&marker, &started.id);
                report.agents_started += 1;
            }
            Err(e) => report
                .errors
                .push(format!("agent for {}: {e:#}", run.workflow)),
        }
    }

    /// An agent that finished without a usable result fails the run instead of waiting forever.
    fn check_agent_failure(
        &self,
        store: &RunStore,
        run_id: &str,
        run: &crate::workflow::WorkflowRun,
    ) {
        let (Some(dir), Some(launcher)) = (&run.agent_dir, self.launcher) else {
            return;
        };
        if !dir.join("agent-started").exists() || dir.join("result.json").exists() {
            return;
        }
        let runs = launcher.for_dir(dir).unwrap_or_default();
        if !runs.is_empty()
            && runs
                .iter()
                .all(|r| r.status != crate::agent_run::RunStatus::Running)
        {
            let why = run
                .waiting_error
                .clone()
                .unwrap_or_else(|| "agent finished without writing result.json".into());
            let _ = store.fail(run_id, &why);
        }
    }
}

/// `Some((slot, inputs))` when a schedule trigger is due now. `at = "HH:MM"` fires once a
/// day after that time; `every_seconds` fires once per elapsed period.
fn schedule_slot(
    at: Option<&str>,
    every: Option<u64>,
    now: chrono::DateTime<chrono::Local>,
) -> Result<Option<(String, Value)>> {
    use chrono::Timelike;
    match (at, every) {
        (Some(at), None) => {
            let (h, m) = at.split_once(':').context("at must look like 08:45")?;
            let (h, m): (u32, u32) = (h.parse()?, m.parse()?);
            if now.hour() * 60 + now.minute() < h * 60 + m {
                return Ok(None);
            }
            let day = now.format("%Y-%m-%d").to_string();
            Ok(Some((day.clone(), json!({ "date": day }))))
        }
        (None, Some(secs)) if secs > 0 => {
            let tick = now.timestamp() / i64::try_from(secs)?;
            Ok(Some((tick.to_string(), json!({ "tick": tick }))))
        }
        _ => anyhow::bail!("schedule needs exactly one of at or every_seconds"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn schedule_fires_once_per_day_after_the_time() {
        let at = |h, m| {
            chrono::Local
                .with_ymd_and_hms(2026, 12, 25, h, m, 0)
                .unwrap()
        };
        assert!(
            schedule_slot(Some("08:45"), None, at(8, 44))
                .unwrap()
                .is_none()
        );
        let (slot, inputs) = schedule_slot(Some("08:45"), None, at(9, 10))
            .unwrap()
            .unwrap();
        assert_eq!(slot, "2026-12-25");
        assert_eq!(inputs["date"], "2026-12-25");
        assert!(schedule_slot(Some("8h"), None, at(9, 0)).is_err());
        assert!(schedule_slot(None, None, at(9, 0)).is_err());
        let (a, _) = schedule_slot(None, Some(600), at(9, 0)).unwrap().unwrap();
        let (b, _) = schedule_slot(None, Some(600), at(9, 5)).unwrap().unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn jira_and_graylog_events() {
        let issue = json!({"key":"PROJ-1","fields":{"summary":"S","status":{"name":"Open"},"issuetype":{"name":"Bug"},"updated":"2026-12-25T10:00:00"}});
        let e = jira_event(&issue);
        assert_eq!(
            (e["key"].as_str(), e["status"].as_str()),
            (Some("PROJ-1"), Some("Open"))
        );
        let params = EventParams {
            query: None,
            threshold: None,
            range_seconds: None,
            environment: "",
            stream_id: "",
            now: chrono::Local
                .with_ymd_and_hms(2026, 12, 25, 9, 0, 0)
                .unwrap(),
        };
        let few = json!({"messages":[{"message":"boom"}]});
        assert!(graylog_event(&few, "level:3", 2, 300, &params).is_none());
        let spike = json!({"messages":[
            {"message":"token=sk-live-123 user ada@example.com failed"},
            {"message":"boom"}
        ]});
        let e = graylog_event(&spike, "level:3", 2, 300, &params).unwrap();
        assert_eq!(e["count"].as_u64(), Some(2));
        let stored = e.to_string();
        assert!(!stored.contains("sk-live-123") && !stored.contains("ada@example.com"));
        assert!(e.get("sample").is_none());
        assert_eq!(e["window"], params.now.timestamp() / 300);
    }

    #[test]
    fn broken_workflow_files_are_reported_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("bad.toml"), "version = 1\nid = \"x\"").unwrap();
        std::fs::write(dir.path().join("notes.md"), "ignored").unwrap();
        let (ok, errors) = load_all(dir.path());
        assert!(ok.is_empty());
        assert_eq!(errors.len(), 1);
    }
}
