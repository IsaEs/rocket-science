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
    file_lock::FileLock,
    prs,
    radar_bridge::RadarBridge,
    review_task::write_atomic,
    workflow::{Action, Trigger, Workflow, WorkflowRun},
    workflow_run::{RunState, RunStatus, RunStore},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Component, Path, PathBuf},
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

const MAX_DEFINITION_BYTES: usize = 1024 * 1024;

pub struct LoadedWorkflow {
    path: PathBuf,
    workflow: Workflow,
    definition: String,
}

fn bounded_text(path: &Path) -> Result<String> {
    ensure!(
        std::fs::symlink_metadata(path)?.is_file(),
        "Not a regular workflow file"
    );
    let mut text = String::new();
    std::fs::File::open(path)?
        .take((MAX_DEFINITION_BYTES + 1) as u64)
        .read_to_string(&mut text)?;
    ensure!(
        text.len() <= MAX_DEFINITION_BYTES,
        "Workflow file exceeds 1 MiB"
    );
    Ok(text)
}
fn hash_field(hash: &mut Sha256, field: &[u8]) {
    hash.update((field.len() as u64).to_be_bytes());
    hash.update(field);
}

fn load_configured(path: &Path, root: &Path) -> Result<LoadedWorkflow> {
    let path = path.canonicalize()?;
    ensure!(
        path.parent() == Some(root),
        "Workflow file is outside configured directory"
    );
    let raw = bounded_text(&path)?;
    let mut workflow = Workflow::parse(&raw)?;
    workflow.validate()?;
    let mut hash = Sha256::new();
    hash_field(
        &mut hash,
        path.to_str().context("Non-UTF-8 workflow path")?.as_bytes(),
    );
    hash_field(&mut hash, raw.as_bytes());
    let mut total = raw.len();
    for step in &mut workflow.steps {
        if let Action::Agent {
            prompt,
            prompt_template,
            ..
        } = &mut step.action
            && let Some(template) = prompt_template.take()
        {
            let template_path = Path::new(&template);
            ensure!(
                template_path
                    .components()
                    .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
                "prompt_template must be relative to configured workflow directory"
            );
            let template_path = root.join(template_path).canonicalize()?;
            ensure!(
                template_path.starts_with(root),
                "prompt_template escapes workflow directory"
            );
            let text = bounded_text(&template_path)?;
            total = total
                .checked_add(text.len())
                .context("Workflow definition too large")?;
            ensure!(
                total <= MAX_DEFINITION_BYTES,
                "Workflow with templates exceeds 1 MiB"
            );
            hash_field(&mut hash, text.as_bytes());
            // Use exactly the content that was hashed, never reopen the file during execution.
            *prompt = Some(text);
        }
    }
    Ok(LoadedWorkflow {
        path,
        workflow,
        definition: format!("{:x}", hash.finalize()),
    })
}

/// Only regular *.toml files under the configured directory, exact unique IDs.
/// Broken files and duplicate identities are reported; neither duplicate runs.
pub fn load_all(dir: &Path) -> (Vec<LoadedWorkflow>, Vec<String>) {
    let mut found = Vec::new();
    let mut errors = Vec::new();
    let Ok(root) = dir.canonicalize() else {
        return (found, errors);
    };
    let Ok(entries) = std::fs::read_dir(&root) else {
        return (found, errors);
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    paths.sort();
    for path in paths {
        let parsed = (|| {
            ensure!(
                std::fs::symlink_metadata(&path)?.is_file(),
                "Workflow file is not a regular file"
            );
            load_configured(&path, &root)
        })();
        match parsed {
            Ok(w) => found.push(w),
            Err(e) => errors.push(format!("{}: {e:#}", path.display())),
        }
    }
    let mut counts = BTreeMap::new();
    for w in &found {
        *counts.entry(w.workflow.id.clone()).or_insert(0usize) += 1;
    }
    for (id, count) in &counts {
        if *count > 1 {
            errors.push(format!(
                "Duplicate configured workflow id {id}: {count} files; none will run"
            ));
        }
    }
    found.retain(|w| counts[&w.workflow.id] == 1);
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

    fn enabled(&self) -> Result<()> {
        ensure!(
            self.config.workflows.runner,
            "workflows.runner is off in ted.toml"
        );
        Ok(())
    }

    fn claim(&self) -> Result<Option<FileLock>> {
        FileLock::try_acquire(&self.state_dir.join("workflow-runner.lock"))
    }

    /// List exactly the manual triggers that this configured runner can start.
    pub fn manual_triggers(&self) -> Value {
        let (workflows, errors) = load_all(&self.dir());
        let triggers: Vec<_> = workflows
            .iter()
            .flat_map(|w| {
                w.workflow.triggers.iter().filter_map(move |t| match t {
                    Trigger::Manual { name } => {
                        Some(json!({"workflow":w.workflow.id,"trigger":name}))
                    }
                    _ => None,
                })
            })
            .collect();
        json!({"runner":self.config.workflows.runner, "triggers":triggers, "errors":errors})
    }

    pub fn runs(&self) -> Result<Vec<RunState>> {
        RunStore::new(self.state_dir).list()
    }

    pub fn status(&self, id: &str) -> Result<RunState> {
        RunStore::new(self.state_dir).load(id)
    }

    fn revision(&self, loaded: &LoadedWorkflow) -> Result<String> {
        // Bind the workflow and its exact review policy/context. Only the
        // fingerprint is persisted, never config contents or credentials.
        let mut hash = Sha256::new();
        hash_field(&mut hash, loaded.definition.as_bytes());
        hash_field(
            &mut hash,
            &serde_json::to_vec(&crate::workflow_events::canonical_json(
                &serde_json::to_value(&self.config.prs)?,
            ))?,
        );
        hash_field(
            &mut hash,
            &serde_json::to_vec(&crate::workflow_events::canonical_json(
                &serde_json::to_value(&self.config.pr_gate)?,
            ))?,
        );
        Ok(format!("{:x}", hash.finalize()))
    }

    fn summary(state: &RunState, result: Option<&WorkflowRun>, reused: bool) -> Value {
        json!({"workflow":state.workflow,"run":state.id,"status":state.status,
            "already_ran":reused,"waiting_on":result.and_then(|r|r.waiting_on.clone())})
    }

    /// Freeze subscribed target identities before acknowledging a local
    /// authenticated event. This never waits for the long-running tick.
    pub async fn enqueue_event(&self, trigger: &str, inputs: &Value) -> Result<Option<Value>> {
        self.enabled()?;
        let (workflows, _) = load_all(&self.dir());
        let mut targets = Vec::new();
        for w in &workflows {
            if w.workflow
                .triggers
                .iter()
                .any(|t| matches!(t, Trigger::Event { source, .. } if source == trigger))
            {
                targets.push(crate::workflow_events::Target {
                    workflow: w.workflow.id.clone(),
                    key: w.workflow.idempotency_key(inputs)?,
                    revision: self.revision(w)?,
                });
            }
        }
        crate::workflow_events::Inbox::new(self.state_dir)
            .accept(trigger, inputs, targets)
            .await
    }

    async fn drain_events(
        &self,
        workflows: &[LoadedWorkflow],
        store: &RunStore,
        bridge: &RadarBridge<'_>,
        review: &crate::workflow::ReviewContext<'_>,
        report: &mut Report,
        budget: &mut usize,
    ) -> Result<()> {
        let inbox = crate::workflow_events::Inbox::new(self.state_dir);
        for event in inbox.pending()? {
            if event.targets.len() > *budget {
                break;
            }
            let mut results = Vec::new();
            let mut blocked = false;
            for target in &event.targets {
                // Any historical run with the key is a delivery receipt,
                // including Failed/Abandoned. Never retry uncertain actions.
                if let Some(run) = store
                    .list_strict()?
                    .into_iter()
                    .find(|r| r.dedupe_key == target.key)
                {
                    if matches!(run.status, RunStatus::Failed | RunStatus::Abandoned) {
                        blocked = true;
                    }
                    results.push(json!({"workflow":target.workflow,"run":run.id,"status":run.status,"already_ran":true}));
                    continue;
                }
                let loaded = workflows.iter().find(|w| w.workflow.id == target.workflow);
                let valid = match loaded {
                    Some(w) => self.revision(w)? == target.revision
                        && w.workflow.idempotency_key(&event.inputs)? == target.key
                        && w.workflow.triggers.iter().any(
                            |t| matches!(t, Trigger::Event {source,..} if source == &event.trigger),
                        ),
                    None => false,
                };
                if !valid {
                    blocked = true;
                    let why = format!(
                        "Queued event {}: {} definition changed; inspect receipt",
                        event.id, target.workflow
                    );
                    report.errors.push(why.clone());
                    results.push(json!({"workflow":target.workflow,"error":why}));
                    continue;
                }
                let w = loaded.expect("valid target");
                *budget -= 1;
                match w
                    .workflow
                    .execute_bound(
                        &event.trigger,
                        &event.inputs,
                        bridge,
                        Some(review),
                        store,
                        self.state_dir,
                        w.path.parent().unwrap_or(Path::new(".")),
                        Some(&target.revision),
                    )
                    .await
                {
                    Ok((state, result)) => {
                        if let Some(run) = &result {
                            report.started += 1;
                            self.after_run(run, report);
                        }
                        results.push(Self::summary(&state, result.as_ref(), result.is_none()));
                    }
                    Err(e) => {
                        blocked = true;
                        let why = format!("Queued event {}: {}: {e:#}", event.id, target.workflow);
                        let safe: String = why.chars().take(1000).collect();
                        report.errors.push(safe.clone());
                        results.push(json!({"workflow":target.workflow,"error":safe}));
                    }
                }
            }
            inbox.complete(
                &event,
                &crate::workflow_events::Receipt {
                    event: event.id.clone(),
                    status: if blocked { "blocked" } else { "delivered" }.into(),
                    results,
                },
            )?;
        }
        Ok(())
    }

    /// Explicit recovery of an obsolete pre-action run. The caller must
    /// have stopped/reconciled its external agent, if one was launched.
    pub fn abandon(&self, id: &str) -> Result<RunState> {
        let _claim = self.claim()?.context("Workflow runner busy; retry")?;
        let store = RunStore::new(self.state_dir);
        let state = store.load(id)?;
        ensure!(
            state.status == RunStatus::Deciding,
            "Only pre-action Deciding runs can be abandoned"
        );
        let (workflows, _) = load_all(&self.dir());
        let current = workflows.iter().find(|w| w.workflow.id == state.workflow);
        let changed = match current {
            Some(w) => state.definition_sha256.as_deref() != Some(self.revision(w)?.as_str()),
            None => true,
        };
        ensure!(
            changed || state.inputs_sha256.is_none(),
            "Run still has its configured definition; resume it instead"
        );
        let events = store.events(id)?;
        ensure!(
            !events.is_empty()
                && events
                    .last()
                    .is_some_and(|e| e.status == RunStatus::Deciding)
                && events.iter().all(|e| matches!(
                    e.status,
                    RunStatus::Triggered | RunStatus::Collecting | RunStatus::Deciding
                )),
            "Cannot prove this run stayed pre-action; reconcile manually"
        );
        // Never clear a key if another historical run may already have
        // written outward. This deliberately makes uncertainty fail closed.
        ensure!(
            store.list_strict()?.iter().all(|r| r.id == id
                || r.dedupe_key != state.dedupe_key
                || r.status == RunStatus::Abandoned),
            "Another run covers this key; reconcile before recovery"
        );
        // A known running provider is not a recovery candidate. This is
        // not cancellation and never promises to stop an untracked agent.
        match std::fs::read_dir(self.state_dir.join("agent-runs")) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?;
                    if entry.path().extension().is_some_and(|ext| ext == "json") {
                        let agent: crate::agent_run::Run =
                            serde_json::from_slice(&std::fs::read(entry.path())?)?;
                        ensure!(
                            !agent.dir.starts_with(&state.dir)
                                || agent.status != crate::agent_run::RunStatus::Running,
                            "A TED-managed agent is still running; stop and reconcile it before abandoning"
                        );
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        crate::approvals::Store::new(self.state_dir).without_linked_approval(id, || {
            store.advance(
                id,
                RunStatus::Abandoned,
                "Explicitly abandoned pre-action; artifacts preserved; late agent results ignored",
            )
        })
    }

    /// Advance one exact configured run using the saved definition and inputs.
    /// Never starts a new run, and never sends an approval.
    pub async fn resume(&self, id: &str, legacy_path: Option<&Path>) -> Result<Value> {
        self.resume_observed(id, legacy_path, None).await
    }

    pub async fn resume_observed(
        &self,
        id: &str,
        legacy_path: Option<&Path>,
        output: Option<&crate::output::OutputLog>,
    ) -> Result<Value> {
        self.enabled()?;
        let _claim = self.claim()?.context("Workflow runner busy; retry")?;
        let store = RunStore::new(self.state_dir);
        let state = store.load(id)?;
        let (workflows, _) = load_all(&self.dir());
        let loaded = workflows
            .iter()
            .find(|w| w.workflow.id == state.workflow)
            .context("Stored run has no unique configured workflow")?;
        if let Some(path) = legacy_path {
            ensure!(
                path.canonicalize()? == loaded.path,
                "Resume file is not the exact configured workflow"
            );
        }
        let bridge = RadarBridge::new(&self.config.radar, self.radar_cwd).observed(output);
        let review_store = crate::review_task::Store::new(self.state_dir);
        let review = self.review(&review_store);
        let (state, result) = self
            .resume_one(&store, &state, loaded, &bridge, &review)
            .await?;
        if let Some(run) = &result {
            self.after_run(run, &mut Report::default());
        }
        Ok(Self::summary(&state, result.as_ref(), result.is_none()))
    }

    async fn resume_one(
        &self,
        store: &RunStore,
        state: &RunState,
        loaded: &LoadedWorkflow,
        bridge: &RadarBridge<'_>,
        review: &crate::workflow::ReviewContext<'_>,
    ) -> Result<(RunState, Option<WorkflowRun>)> {
        if state.status.is_final() || state.status == RunStatus::AwaitingApproval {
            return Ok((state.clone(), None));
        }
        ensure!(
            state.status == RunStatus::Deciding,
            "Run is not waiting for an agent result"
        );
        let revision = self.revision(loaded)?;
        ensure!(
            state.definition_sha256.as_deref() == Some(revision.as_str()),
            "Workflow definition/review-policy fingerprint changed or legacy run is unbound; inspect original run and use explicit abandon only if pre-action"
        );
        let inputs = store.load_inputs(&state.id)?;
        let key = loaded.workflow.idempotency_key(&inputs)?;
        ensure!(
            key == state.dedupe_key && store.existing_for(&key)?.is_some_and(|r| r.id == state.id),
            "Run identity or inputs do not match the stored run"
        );
        loaded
            .workflow
            .execute_bound(
                &state.trigger,
                &inputs,
                bridge,
                Some(review),
                store,
                self.state_dir,
                loaded.path.parent().unwrap_or(Path::new(".")),
                Some(&revision),
            )
            .await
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
        if !self.config.workflows.runner {
            return report;
        }
        let _claim = match self.claim() {
            Ok(Some(claim)) => claim,
            Ok(None) => return report,
            Err(err) => {
                report.errors.push(format!("Workflow claim: {err:#}"));
                return report;
            }
        };
        let (workflows, errors) = load_all(&self.dir());
        report.errors.extend(errors);
        let store = RunStore::new(self.state_dir);
        let bridge = RadarBridge::new(&self.config.radar, self.radar_cwd).observed(output);
        let review_store = crate::review_task::Store::new(self.state_dir);
        let review = self.review(&review_store);
        let mut triggers = self.load_triggers();
        let mut budget = MAX_NEW_RUNS;
        if let Err(err) = self
            .drain_events(
                &workflows,
                &store,
                &bridge,
                &review,
                &mut report,
                &mut budget,
            )
            .await
        {
            report.errors.push(format!("Workflow event inbox: {err:#}"));
        }

        for loaded in &workflows {
            let workflow = &loaded.workflow;
            let base = loaded.path.parent().unwrap_or(Path::new("."));
            let revision = match self.revision(loaded) {
                Ok(revision) => revision,
                Err(err) => {
                    report.errors.push(format!("{}: {err:#}", workflow.id));
                    continue;
                }
            };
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
                        // Pist is push-only. Never poll it through Radar.
                        if source == "pist.service_crashed" {
                            continue;
                        }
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
                        .execute_bound(
                            &name,
                            &inputs,
                            &bridge,
                            Some(&review),
                            &store,
                            self.state_dir,
                            base,
                            Some(&revision),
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
            let Some(loaded) = workflows.iter().find(|w| w.workflow.id == state.workflow) else {
                continue;
            };
            match self
                .resume_one(&store, &state, loaded, &bridge, &review)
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
                Err(e) => report.errors.push(format!(
                    "{}: resume {}: {e:#}",
                    loaded.workflow.id, state.id
                )),
            }
        }
        report
    }

    /// A selected id starts only its exact manual trigger. Without it only
    /// explicitly configured event subscriptions fan out (Pist delivery).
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
        self.enabled()?;
        ensure!(inputs.is_object(), "Workflow inputs must be a JSON object");
        let _claim = self.claim()?.context("Workflow runner busy; retry")?;
        let (workflows, _) = load_all(&self.dir());
        let store = RunStore::new(self.state_dir);
        let bridge = RadarBridge::new(&self.config.radar, self.radar_cwd).observed(output);
        let review_store = crate::review_task::Store::new(self.state_dir);
        let review = self.review(&review_store);
        let mut out = Vec::new();
        for loaded in &workflows {
            let workflow = &loaded.workflow;
            if workflow_id.is_some_and(|id| id != workflow.id) {
                continue;
            }
            if !workflow.triggers.iter().any(|t| {
                t.name() == trigger
                    && match t {
                        Trigger::Manual { .. } => workflow_id.is_some(),
                        Trigger::Event { .. } => workflow_id.is_none(),
                        _ => false,
                    }
            }) {
                continue;
            }
            // Start never implicitly resumes an existing waiting run.
            let key = workflow.idempotency_key(inputs)?;
            let existing = if workflow_id.is_none() {
                store
                    .list_strict()?
                    .into_iter()
                    .find(|r| r.dedupe_key == key)
            } else {
                store.existing_for(&key)?
            };
            if let Some(state) = existing {
                out.push(Self::summary(&state, None, true));
                continue;
            }
            let revision = self.revision(loaded)?;
            let base = loaded.path.parent().unwrap_or(Path::new("."));
            let (state, result) = workflow
                .execute_bound(
                    trigger,
                    inputs,
                    &bridge,
                    Some(&review),
                    &store,
                    self.state_dir,
                    base,
                    Some(&revision),
                )
                .await
                .with_context(|| format!("workflow {}", workflow.id))?;
            if let Some(run) = &result {
                self.after_run(run, &mut Report::default());
            }
            out.push(Self::summary(&state, result.as_ref(), result.is_none()));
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
