use crate::workflow_run::{RunState, RunStatus, RunStore};
use crate::{
    git_diff,
    prs::PrConfig,
    radar_bridge::{RadarBridge, ReadRequest},
    review_task,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub version: u32,
    pub id: String,
    pub triggers: Vec<Trigger>,
    pub steps: Vec<Step>,
    /// Same entity + version never runs twice, e.g. entity `${event.project}/${event.repo}/${event.pr}`,
    /// version `${event.head}` (the source commit).
    #[serde(default)]
    pub idempotency: Option<Idempotency>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Idempotency {
    pub entity: String,
    pub version: String,
}

/// Where a run keeps its state. Required by `agent` and `enqueue_approval` steps.
pub struct RunContext<'a> {
    pub store: &'a RunStore,
    pub run_id: &'a str,
    pub state_dir: &'a std::path::Path,
    /// Folder of the workflow file; `prompt_template` paths are relative to it.
    pub base_dir: &'a std::path::Path,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Trigger {
    #[serde(rename = "cli")]
    Cli { command: String },
    /// Fires when polling a source reports a changed entity (daemon wiring comes later).
    /// `source` is the name `run` is triggered with, e.g. `bitbucket.pr.assigned_or_updated`.
    #[serde(rename = "event")]
    Event {
        source: String,
        #[serde(default)]
        interval_seconds: Option<u64>,
        /// `jira.assigned`: JQL (default: my unresolved issues updated in the last day).
        /// `graylog.error_spike`: the Graylog query to count (required).
        #[serde(default)]
        query: Option<String>,
        /// `graylog.error_spike`: matching messages in the window that make a spike (1-300, default 20).
        #[serde(default)]
        threshold: Option<u32>,
        /// `graylog.error_spike`: window in seconds (default 300).
        #[serde(default)]
        range_seconds: Option<u32>,
        /// `graylog.error_spike`: radar Graylog environment and stream (empty = defaults / all).
        #[serde(default)]
        environment: Option<String>,
        #[serde(default)]
        stream_id: Option<String>,
    },
    /// Time based, e.g. `at = "08:45"` or `every_seconds = 600`.
    #[serde(rename = "schedule")]
    Schedule {
        name: String,
        #[serde(default)]
        at: Option<String>,
        #[serde(default)]
        every_seconds: Option<u64>,
    },
    /// Started from the UI or a local HTTP request.
    #[serde(rename = "manual")]
    Manual { name: String },
}

impl Trigger {
    /// The name a run is started with.
    pub fn name(&self) -> &str {
        match self {
            Trigger::Cli { command } => command,
            Trigger::Event { source, .. } => source,
            Trigger::Schedule { name, .. } | Trigger::Manual { name } => name,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    #[serde(default)]
    pub needs: Vec<String>,
    /// Condition such as `${steps.gate./decision} == 'review'`; a false
    /// condition (or a skipped dependency) skips the step.
    #[serde(default)]
    pub when: Option<String>,
    pub action: Action,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Action {
    #[serde(rename = "radar")]
    Radar { argv: Vec<String> },
    #[serde(rename = "git-diff")]
    GitDiff {
        repo: String,
        base: String,
        head: String,
    },
    /// Finds the first match of `pattern` in `from`: `{"match", "matches"}`.
    /// Fails the step when nothing matches.
    #[serde(rename = "extract")]
    Extract { from: String, pattern: String },
    /// Deterministic gate: the first rule whose `if` holds decides, else `default`.
    /// Output: `{"decision", "rule", "reason"}`. Decisions: skip, auto, review, blocked.
    ///
    /// Alternatively `pr` (+ optional `diff`, `comments`) evaluates the PR against the
    /// `[pr_gate]` rules of ted.toml (the same first-match rules that auto-approve PRs):
    /// `pr = "${steps.pr./pull_request}"`, `diff = "${steps.diff}"`,
    /// `comments = "${steps.comments}"` (output of `bb pr-comments`). Their
    /// `auto_approve` becomes decision `auto`; a PR the policy blocks becomes `blocked`.
    #[serde(rename = "policy")]
    Policy {
        #[serde(default)]
        rules: Vec<PolicyRule>,
        #[serde(default = "default_decision")]
        default: String,
        #[serde(default)]
        pr: Option<String>,
        #[serde(default)]
        diff: Option<String>,
        #[serde(default)]
        comments: Option<String>,
    },
    /// Hands the earlier steps' output to an outside agent (headless CLI) and waits
    /// for its `result.json`, validated against `output_schema`. The run is saved
    /// and resumed once the file exists. Exactly one of `prompt` or `prompt_template`.
    #[serde(rename = "agent")]
    Agent {
        #[serde(default)]
        prompt: Option<String>,
        #[serde(default)]
        prompt_template: Option<String>,
        output_schema: String,
    },
    /// Queues findings for the person's approval. Nothing is sent until they approve.
    #[serde(rename = "enqueue_approval")]
    EnqueueApproval {
        kind: String,
        #[serde(default = "default_mode")]
        mode: String,
        payload: String,
        project: String,
        repo: String,
        pr: String,
        head: String,
        #[serde(default)]
        notify: bool,
        /// `auto_with_undo`: seconds to wait before sending (default 300, 30 to 3600).
        #[serde(default)]
        hold_seconds: Option<u64>,
        /// With `jira_reply_draft` in the findings: also queue it as a comment on this
        /// issue (a reference such as `${steps.issue./match}`), as its own approval.
        #[serde(default)]
        jira_issue: Option<String>,
    },
    /// Prepares an approval-gated PR review task (input.json + TASK.md) for an
    /// external agent. Nothing is posted: drafts are submitted and approved
    /// through the review task flow afterwards.
    #[serde(rename = "review-draft")]
    ReviewDraft {
        project: String,
        repo: String,
        pr: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyRule {
    pub id: String,
    #[serde(rename = "if")]
    pub condition: String,
    pub decision: String,
    #[serde(default)]
    pub reason: Option<String>,
}

fn default_mode() -> String {
    "draft".into()
}

fn default_decision() -> String {
    "review".into()
}

const DECISIONS: [&str; 4] = ["skip", "auto", "review", "blocked"];

/// What a `review-draft` step needs to prepare a review task.
pub struct ReviewContext<'a> {
    pub store: &'a review_task::Store,
    pub config: &'a PrConfig,
    /// `[pr_gate]` rules for `policy` steps that evaluate a PR.
    pub gate: Option<&'a crate::pr_gate::PrGateConfig>,
}

#[derive(Debug, Serialize)]
pub struct WorkflowRun {
    pub workflow: String,
    pub trigger: String,
    pub steps: Vec<StepOutput>,
    /// Set when an agent step is waiting for its `result.json`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_dir: Option<std::path::PathBuf>,
    /// Why the last `result.json` was rejected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StepOutput {
    pub id: String,
    pub output: Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

impl Workflow {
    pub fn parse(text: &str) -> Result<Self> {
        toml::from_str(text).context("Invalid workflow")
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            bail!("Unsupported workflow version: {}", self.version);
        }
        validate_name("workflow id", &self.id)?;
        if self.triggers.is_empty() || self.steps.is_empty() {
            bail!("A workflow requires at least one trigger and one step");
        }
        let mut commands = HashSet::new();
        for trigger in &self.triggers {
            match trigger {
                Trigger::Cli { command } => validate_name("CLI command", command)?,
                Trigger::Event { source: name, .. }
                | Trigger::Schedule { name, .. }
                | Trigger::Manual { name } => validate_dotted_name("trigger name", name)?,
            }
            if !commands.insert(trigger.name()) {
                bail!("Duplicate trigger: {}", trigger.name());
            }
        }
        let mut steps = HashMap::new();
        for step in &self.steps {
            validate_name("step id", &step.id)?;
            if steps.insert(step.id.as_str(), step).is_some() {
                bail!("Duplicate step id: {}", step.id);
            }
            if let Some(when) = &step.when {
                parse_condition(when).with_context(|| format!("Step {} when", step.id))?;
            }
            match &step.action {
                Action::Extract { pattern, .. } => {
                    regex::Regex::new(pattern)
                        .with_context(|| format!("Step {}: invalid pattern", step.id))?;
                }
                Action::Agent {
                    prompt,
                    prompt_template,
                    output_schema,
                } => {
                    if prompt.is_some() == prompt_template.is_some() {
                        bail!(
                            "Agent step {} needs exactly one of prompt or prompt_template",
                            step.id
                        );
                    }
                    if !crate::workflow_agent::SCHEMAS.contains(&output_schema.as_str()) {
                        bail!(
                            "Agent step {}: unknown output_schema {output_schema:?}",
                            step.id
                        );
                    }
                }
                Action::EnqueueApproval {
                    kind,
                    mode,
                    payload,
                    ..
                } => {
                    // The Jira reply is queued through `jira_issue`, not as a step kind.
                    if kind != "bitbucket_review" {
                        bail!("Step {}: unknown approval kind {kind:?}", step.id);
                    }
                    if !crate::approvals::MODES.contains(&mode.as_str()) {
                        bail!(
                            "Step {}: unknown approval mode {mode:?} (use draft or auto_with_undo)",
                            step.id
                        );
                    }
                    if !payload.starts_with("${steps.") {
                        bail!("Step {}: payload must reference a step output", step.id);
                    }
                }
                Action::Policy {
                    rules,
                    default,
                    pr,
                    diff,
                    comments,
                } => {
                    if pr.is_some() != rules.is_empty() {
                        bail!(
                            "Policy step {} needs either inline rules or `pr` (the [pr_gate] rules), not both",
                            step.id
                        );
                    }
                    if pr.is_none() && (diff.is_some() || comments.is_some()) {
                        bail!("Policy step {}: diff and comments need `pr`", step.id);
                    }
                    let mut ids = HashSet::new();
                    for rule in rules {
                        validate_name("policy rule id", &rule.id)?;
                        if !ids.insert(rule.id.as_str()) {
                            bail!("Step {}: duplicate rule id {}", step.id, rule.id);
                        }
                        parse_condition(&rule.condition)
                            .with_context(|| format!("Step {} rule {}", step.id, rule.id))?;
                        check_decision(&rule.decision)?;
                    }
                    check_decision(default)?;
                }
                _ => {}
            }
            if let Action::Radar { argv } = &step.action {
                if argv.is_empty() || argv.iter().any(|arg| arg.is_empty()) {
                    bail!("Radar step {} requires non-empty argv", step.id);
                }
                if validate_radar_shape(argv).is_err()
                    && (argv[0].starts_with('-') || argv.iter().take(2).any(|a| a.contains("${")))
                {
                    bail!(
                        "Radar step {}: the command words must be literal (e.g. [\"jira\", \"search\", ...])",
                        step.id
                    );
                }
            }
        }
        for step in &self.steps {
            let mut needs = HashSet::new();
            for dependency in &step.needs {
                if !steps.contains_key(dependency.as_str()) {
                    bail!("Step {} has unknown dependency: {dependency}", step.id);
                }
                if !needs.insert(dependency) {
                    bail!("Step {} repeats dependency: {dependency}", step.id);
                }
            }
        }
        let mut visited = HashSet::new();
        let mut visiting = HashSet::new();
        for step in &self.steps {
            visit(&step.id, &steps, &mut visiting, &mut visited)?;
        }
        Ok(())
    }

    /// Execute supported read-only actions in dependency order.
    pub async fn run(
        &self,
        trigger: &str,
        inputs: &Value,
        radar: &RadarBridge<'_>,
    ) -> Result<WorkflowRun> {
        self.run_with(trigger, inputs, radar, None).await
    }

    /// Like `run`, with the review task store that `review-draft` steps need.
    pub async fn run_with(
        &self,
        trigger: &str,
        inputs: &Value,
        radar: &RadarBridge<'_>,
        review: Option<&ReviewContext<'_>>,
    ) -> Result<WorkflowRun> {
        self.run_inner(trigger, inputs, radar, review, None).await
    }

    /// True when a step needs a stored run (agent or approval queue).
    pub fn needs_run_store(&self) -> bool {
        self.steps.iter().any(|s| {
            matches!(
                s.action,
                Action::Agent { .. } | Action::EnqueueApproval { .. }
            )
        })
    }

    /// The idempotency key of a run: `(workflow, entity, version)`, or the inputs themselves.
    pub fn idempotency_key(&self, inputs: &Value) -> Result<String> {
        let map = inputs
            .as_object()
            .context("Workflow inputs must be a JSON object")?;
        match &self.idempotency {
            Some(i) => Ok(RunStore::key(
                &self.id,
                &interpolate(&i.entity, map)?,
                &interpolate(&i.version, map)?,
            )),
            None => Ok(RunStore::key(
                &self.id,
                &crate::workflow_events::canonical_json(inputs).to_string(),
                "",
            )),
        }
    }

    /// Starts a run (or picks up the one that already covers this key) and executes it
    /// until it finishes or waits for an agent. A finished or queued run is returned as is.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute(
        &self,
        trigger: &str,
        inputs: &Value,
        radar: &RadarBridge<'_>,
        review: Option<&ReviewContext<'_>>,
        store: &RunStore,
        state_dir: &std::path::Path,
        base_dir: &std::path::Path,
    ) -> Result<(RunState, Option<WorkflowRun>)> {
        self.execute_bound(
            trigger, inputs, radar, review, store, state_dir, base_dir, None,
        )
        .await
    }

    /// The configured runner owns the durable cross-process claim and passes
    /// the definition fingerprint captured at load time.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn execute_bound(
        &self,
        trigger: &str,
        inputs: &Value,
        radar: &RadarBridge<'_>,
        review: Option<&ReviewContext<'_>>,
        store: &RunStore,
        state_dir: &std::path::Path,
        base_dir: &std::path::Path,
        definition_sha256: Option<&str>,
    ) -> Result<(RunState, Option<WorkflowRun>)> {
        self.validate()?;
        if !self.triggers.iter().any(|t| t.name() == trigger) {
            bail!("Unknown trigger: {trigger}");
        }
        let key = self.idempotency_key(inputs)?;
        let inputs_sha256 = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(
                &crate::workflow_events::canonical_json(inputs)
            )?)
        );
        let (state, fresh) = store.start_bound(
            &self.id,
            trigger,
            &key,
            definition_sha256,
            Some(&inputs_sha256),
        )?;
        if fresh {
            store.save_inputs(&state.id, inputs)?;
        } else if state.status.is_final() || state.status == RunStatus::AwaitingApproval {
            return Ok((state, None));
        } else if state.definition_sha256.as_deref() != definition_sha256
            || state.inputs_sha256.as_deref() != Some(inputs_sha256.as_str())
            || state.trigger != trigger
            || store.load_inputs(&state.id)? != *inputs
        {
            bail!("Stored run definition, trigger or inputs differ; inspect the original run");
        }
        let ctx = RunContext {
            store,
            run_id: &state.id,
            state_dir,
            base_dir,
        };
        let run = self.run_in(trigger, inputs, radar, review, &ctx).await?;
        Ok((store.load(&state.id)?, Some(run)))
    }

    /// Runs inside a stored run: finished steps are replayed from disk, and the
    /// run's status follows the outcome. Any error marks the run failed.
    pub async fn run_in(
        &self,
        trigger: &str,
        inputs: &Value,
        radar: &RadarBridge<'_>,
        review: Option<&ReviewContext<'_>>,
        ctx: &RunContext<'_>,
    ) -> Result<WorkflowRun> {
        ctx.store
            .advance_through(ctx.run_id, RunStatus::Collecting, "collecting")?;
        let result = self
            .run_inner(trigger, inputs, radar, review, Some(ctx))
            .await;
        match &result {
            Err(err) => {
                let _ = ctx.store.fail(ctx.run_id, &format!("{err:#}"));
            }
            Ok(run) if run.waiting_on.is_some() => {
                let note = format!(
                    "waiting for agent step {}",
                    run.waiting_on.as_deref().unwrap_or("")
                );
                let _ = ctx
                    .store
                    .advance_through(ctx.run_id, RunStatus::Deciding, &note);
            }
            Ok(run) => {
                let state = ctx.store.load(ctx.run_id)?;
                if state.status != RunStatus::AwaitingApproval {
                    let skipped = run.steps.iter().any(|s| s.output["decision"] == "skip");
                    let _ = if skipped {
                        ctx.store
                            .advance(ctx.run_id, RunStatus::Skipped, "policy decided to skip")
                    } else {
                        ctx.store
                            .advance_through(ctx.run_id, RunStatus::Done, "finished")
                    };
                }
            }
        }
        result
    }

    async fn run_inner(
        &self,
        trigger: &str,
        inputs: &Value,
        radar: &RadarBridge<'_>,
        review: Option<&ReviewContext<'_>>,
        ctx: Option<&RunContext<'_>>,
    ) -> Result<WorkflowRun> {
        self.validate()?;
        if !self.triggers.iter().any(|t| t.name() == trigger) {
            bail!("Unknown trigger: {trigger}");
        }
        let inputs = inputs
            .as_object()
            .context("Workflow inputs must be a JSON object")?;

        // Commands beyond the typed adapters must be read-only per `radar capabilities`.
        let generic: Vec<&Step> = self
            .steps
            .iter()
            .filter(|s| matches!(&s.action, Action::Radar { argv } if validate_radar_shape(argv).is_err()))
            .collect();
        if !generic.is_empty() {
            let caps = radar.capabilities().await.context(
                "Cannot read radar capabilities (generic steps need a radar with `radar capabilities`)",
            )?;
            for step in generic {
                if let Action::Radar { argv } = &step.action {
                    crate::radar_bridge::check_read_command(&caps, argv)
                        .with_context(|| format!("Step {}", step.id))?;
                }
            }
        }

        // Check the entire workflow before starting any external process.
        for step in &self.steps {
            let values = match &step.action {
                Action::Radar { argv } => {
                    radar_values(argv).with_context(|| format!("Step {}", step.id))?
                }
                Action::GitDiff { repo, base, head } => {
                    if [repo, base, head].iter().any(|value| value.is_empty()) {
                        bail!("Step {}: git-diff arguments must not be empty", step.id);
                    }
                    vec![repo.as_str(), base.as_str(), head.as_str()]
                }
                Action::Extract { from, .. } => vec![from.as_str()],
                Action::Policy { .. } => Vec::new(),
                Action::Agent { .. } => {
                    if ctx.is_none() {
                        bail!(
                            "Step {}: agent steps need a stored run (configure a manual trigger and use `ted workflow start`)",
                            step.id
                        );
                    }
                    Vec::new()
                }
                Action::EnqueueApproval {
                    project,
                    repo,
                    pr,
                    head,
                    ..
                } => {
                    if ctx.is_none() {
                        bail!(
                            "Step {}: enqueue_approval needs a stored run (configure a manual trigger and use `ted workflow start`)",
                            step.id
                        );
                    }
                    vec![project.as_str(), repo.as_str(), pr.as_str(), head.as_str()]
                }
                Action::ReviewDraft { project, repo, pr } => {
                    if review.is_none() {
                        bail!(
                            "Step {}: review-draft needs a review task store (run it through the TED config)",
                            step.id
                        );
                    }
                    vec![project.as_str(), repo.as_str(), pr.as_str()]
                }
            };
            let mut refs: Vec<String> = values.iter().map(|v| (*v).to_owned()).collect();
            if let Some(when) = &step.when {
                refs.extend(condition_refs(when)?);
            }
            if let Action::Policy {
                rules,
                pr,
                diff,
                comments,
                ..
            } = &step.action
            {
                for rule in rules {
                    refs.extend(condition_refs(&rule.condition)?);
                }
                refs.extend([pr, diff, comments].into_iter().flatten().cloned());
            }
            if let Action::EnqueueApproval {
                payload,
                jira_issue,
                ..
            } = &step.action
            {
                refs.push(payload.clone());
                refs.extend(jira_issue.clone());
            }
            for arg in refs.iter().map(String::as_str) {
                match parse_reference(arg)? {
                    Some(Reference::Input(name)) => {
                        let value = inputs
                            .get(name)
                            .with_context(|| format!("Step {}: missing input {name}", step.id))?;
                        scalar(value).with_context(|| format!("Step {} input {name}", step.id))?;
                    }
                    Some(Reference::Step(id, _)) if !step.needs.iter().any(|need| need == id) => {
                        bail!(
                            "Step {} must directly depend on referenced step {id}",
                            step.id
                        );
                    }
                    Some(Reference::Step(_, _)) | None => {}
                }
            }
        }

        let mut outputs = HashMap::<&str, Value>::new();
        let mut skipped = HashSet::<&str>::new();
        let mut steps = Vec::with_capacity(self.steps.len());
        while steps.len() < self.steps.len() {
            let step = self
                .steps
                .iter()
                .find(|step| {
                    !outputs.contains_key(step.id.as_str())
                        && step
                            .needs
                            .iter()
                            .all(|need| outputs.contains_key(need.as_str()))
                })
                .context("No runnable workflow step")?;
            if let Some(ctx) = ctx
                && let Some(saved) = ctx.store.load_output(ctx.run_id, &step.id)?
            {
                let done: StepOutput = serde_json::from_value(saved)?;
                if done.skipped {
                    skipped.insert(&step.id);
                }
                outputs.insert(&step.id, done.output.clone());
                steps.push(done);
                continue;
            }
            // A false `when`, or a skipped dependency, skips the step (and so its dependents).
            let skip = if step
                .needs
                .iter()
                .any(|need| skipped.contains(need.as_str()))
            {
                true
            } else if let Some(when) = &step.when {
                !eval_condition(when, inputs, &outputs)
                    .with_context(|| format!("Step {} when", step.id))?
            } else {
                false
            };
            if skip {
                skipped.insert(&step.id);
                let output = serde_json::json!({ "skipped": true });
                outputs.insert(&step.id, output.clone());
                let done = StepOutput {
                    id: step.id.clone(),
                    output,
                    skipped: true,
                };
                if let Some(ctx) = ctx {
                    ctx.store
                        .save_output(ctx.run_id, &serde_json::to_value(&done)?)?;
                }
                steps.push(done);
                continue;
            }
            let values = match &step.action {
                Action::Radar { argv } => radar_values(argv)?,
                Action::Extract { from, .. } => vec![from.as_str()],
                Action::Policy { .. } | Action::Agent { .. } => Vec::new(),
                Action::EnqueueApproval {
                    project,
                    repo,
                    pr,
                    head,
                    ..
                } => vec![project.as_str(), repo.as_str(), pr.as_str(), head.as_str()],
                Action::GitDiff { repo, base, head } => {
                    vec![repo.as_str(), base.as_str(), head.as_str()]
                }
                Action::ReviewDraft { project, repo, pr } => {
                    vec![project.as_str(), repo.as_str(), pr.as_str()]
                }
            };
            let args = values
                .into_iter()
                .map(|arg| {
                    let value = resolve(arg, inputs, &outputs)?;
                    // A referenced value can never become an option of radar.
                    if !matches!(step.action, Action::Extract { .. })
                        && parse_reference(arg)?.is_some()
                        && value.starts_with('-')
                    {
                        bail!("Resolved value {value:?} must not start with '-'");
                    }
                    Ok(value)
                })
                .collect::<Result<Vec<_>>>()
                .with_context(|| format!("Step {}: cannot resolve arguments", step.id))?;
            let operation = radar.progress(
                crate::output::Channel::Workflow,
                match &step.action {
                    Action::Agent { .. } => "Workflow ajan sonucu",
                    Action::EnqueueApproval { .. } => "Workflow onay kuyruğu",
                    Action::Radar { .. } => "Workflow Radar adımı",
                    Action::GitDiff { .. } => "Workflow Git diff",
                    Action::Extract { .. } => "Workflow veri ayıklama",
                    Action::Policy { .. } => "Workflow kural değerlendirmesi",
                    Action::ReviewDraft { .. } => "Workflow review taslağı",
                },
            );
            let output = match &step.action {
                Action::Agent {
                    prompt,
                    prompt_template,
                    output_schema,
                } => {
                    let ctx = ctx.context("agent steps need a stored run")?;
                    let dir = ctx.store.step_dir(ctx.run_id, &step.id)?;
                    let mut waiting_error = None;
                    let mut value = None;
                    if let Ok(text) = std::fs::read_to_string(dir.join("result.json")) {
                        match crate::workflow_agent::parse_result(output_schema, &text) {
                            Ok(v) => value = Some(v),
                            Err(err) => {
                                // Keep the bad file aside so the agent can write a better one.
                                let problems = format!("{err:#}");
                                let _ = std::fs::rename(
                                    dir.join("result.json"),
                                    dir.join("result.rejected.json"),
                                );
                                let _ = std::fs::write(dir.join("REJECTED.txt"), &problems);
                                waiting_error = Some(problems);
                            }
                        }
                    }
                    match value {
                        Some(v) => v,
                        None => {
                            if !dir.join("TASK.md").exists() {
                                write_agent_task(
                                    ctx,
                                    step,
                                    prompt.as_deref(),
                                    prompt_template.as_deref(),
                                    output_schema,
                                    inputs,
                                    &outputs,
                                )?;
                            }
                            if let Some(op) = operation {
                                op.finish(
                                    crate::output::Status::Waiting,
                                    Some("Ajanın doğrulanmış result.json çıktısı bekleniyor"),
                                );
                            }
                            return Ok(WorkflowRun {
                                workflow: self.id.clone(),
                                trigger: trigger.to_owned(),
                                steps,
                                waiting_on: Some(step.id.clone()),
                                agent_dir: Some(dir),
                                waiting_error,
                            });
                        }
                    }
                }
                Action::EnqueueApproval {
                    mode,
                    payload,
                    notify,
                    hold_seconds,
                    jira_issue,
                    ..
                } => {
                    let ctx = ctx.context("enqueue_approval needs a stored run")?;
                    let findings: crate::workflow_agent::Findings =
                        serde_json::from_value(resolve_value(payload, inputs, &outputs)?)
                            .with_context(|| {
                                format!("Step {}: payload is not pr_findings output", step.id)
                            })?;
                    let pr: u64 = args[2].parse().context("PR must be a positive integer")?;
                    let approval = crate::approvals::Store::new(ctx.state_dir)
                        .enqueue_pr_review(
                            ctx.run_id,
                            &args[0],
                            &args[1],
                            pr,
                            &args[3],
                            &findings,
                            mode,
                            *hold_seconds,
                        )
                        .await
                        .with_context(|| format!("Step {} failed", step.id))?;
                    // The agent's Jira reply becomes its own approval (it is a different target).
                    let mut jira_approval = None;
                    if let (Some(issue_ref), Some(reply)) = (jira_issue, &findings.jira_reply_draft)
                        && !reply.trim().is_empty()
                    {
                        let issue = resolve(issue_ref, inputs, &outputs)?;
                        jira_approval = Some(
                            crate::approvals::Store::new(ctx.state_dir)
                                // A Jira comment cannot be undone: always a draft the person
                                // sends, whatever mode the PR review step uses.
                                .enqueue_jira_comment(ctx.run_id, &issue, reply, &findings, "draft")
                                .with_context(|| format!("Step {}: Jira reply", step.id))?
                                .id,
                        );
                    }
                    ctx.store.advance_through(
                        ctx.run_id,
                        RunStatus::AwaitingApproval,
                        "waiting for approval",
                    )?;
                    if *notify {
                        crate::notify::show(
                            format!("PR review ready: {}/{} #{pr}", args[0], args[1]),
                            if approval.send_at.is_some() {
                                format!(
                                    "Sent automatically unless you cancel: {}",
                                    findings.summary
                                )
                            } else {
                                findings.summary.clone()
                            },
                        )
                        .await;
                    }
                    serde_json::json!({
                        "approval": approval.id,
                        "jira_approval": jira_approval,
                        "status": "pending",
                        "drafts": approval.drafts,
                    })
                }
                Action::Extract { pattern, .. } => {
                    let re = regex::Regex::new(pattern)?;
                    let matches: Vec<&str> = re.find_iter(&args[0]).map(|m| m.as_str()).collect();
                    let first = matches.first().with_context(|| {
                        format!("Step {}: pattern {pattern:?} found no match", step.id)
                    })?;
                    serde_json::json!({ "match": first, "matches": matches })
                }
                Action::Policy {
                    pr: Some(pr),
                    diff,
                    comments,
                    ..
                } => {
                    let review = review
                        .and_then(|r| r.gate.map(|g| (g, r.config)))
                        .with_context(|| {
                            format!(
                                "Step {}: policy with `pr` needs the [pr_gate] rules (run through the TED config)",
                                step.id
                            )
                        })?;
                    let (gate, prs_cfg) = review;
                    if gate.rules.is_empty() {
                        bail!("Step {}: [pr_gate] has no rules in ted.toml", step.id);
                    }
                    let pr_value = resolve_value(pr, inputs, &outputs)?;
                    let mut snapshot =
                        crate::pr_policy::PrSnapshot::from_bitbucket(&pr_value, &prs_cfg.user_slug);
                    if let Some(diff) = diff {
                        snapshot.set_change_stats(crate::pr_gate::change_stats(&resolve_value(
                            diff, inputs, &outputs,
                        )?));
                    }
                    if let Some(comments) = comments {
                        snapshot.set_comments(crate::pr_gate::comments_since_last_push(
                            &resolve_value(comments, inputs, &outputs)?,
                        ));
                    }
                    let policy = crate::pr_policy::PrPolicy::from_rules(gate.rules.clone())?;
                    let eval = policy.evaluate(&snapshot)?;
                    use crate::pr_policy::Decision;
                    serde_json::json!({
                        "decision": match eval.decision {
                            Decision::Skip => "skip",
                            Decision::Blocked => "blocked",
                            Decision::AutoApprove => "auto",
                            Decision::Review => "review",
                        },
                        "rule": eval.rule,
                        "reason": eval.reason,
                    })
                }
                Action::Policy { rules, default, .. } => {
                    let hit = rules.iter().find_map(|rule| {
                        match eval_condition(&rule.condition, inputs, &outputs) {
                            Ok(true) => Some(Ok(rule)),
                            Ok(false) => None,
                            Err(e) => Some(Err(e)),
                        }
                    });
                    match hit
                        .transpose()
                        .with_context(|| format!("Step {}", step.id))?
                    {
                        Some(rule) => serde_json::json!({
                            "decision": rule.decision,
                            "rule": rule.id,
                            "reason": rule.reason,
                        }),
                        None => serde_json::json!({
                            "decision": default,
                            "rule": null,
                            "reason": "no rule matched",
                        }),
                    }
                }
                Action::GitDiff { .. } => serde_json::to_value(
                    git_diff::committed_diff(std::path::Path::new(&args[0]), &args[1], &args[2])
                        .await
                        .with_context(|| format!("Step {} failed", step.id))?,
                )?,
                Action::Radar { argv } => {
                    let request = match argv[0].as_str() {
                        _ if validate_radar_shape(argv).is_err() => {
                            ReadRequest::Raw { argv: &args }
                        }
                        "jira" => ReadRequest::JiraIssue { key: &args[0] },
                        "confluence" => ReadRequest::ConfluencePage { id: &args[0] },
                        "bb" if argv[1] == "diff" => ReadRequest::BitbucketDiff {
                            project: &args[0],
                            repo: &args[1],
                            pr: args[2].parse().context("PR must be a positive integer")?,
                        },
                        "bb" if argv[1] == "view-pr" => ReadRequest::BitbucketPr {
                            project: &args[0],
                            repo: &args[1],
                            pr: args[2].parse().context("PR must be a positive integer")?,
                        },
                        "bb" if argv[1] == "pr-comments" => ReadRequest::BitbucketActivities {
                            project: &args[0],
                            repo: &args[1],
                            pr: args[2].parse().context("PR must be a positive integer")?,
                        },
                        _ => unreachable!("command shape is validated before execution"),
                    };
                    radar
                        .read(request)
                        .await
                        .with_context(|| format!("Step {} failed", step.id))?
                }
                Action::ReviewDraft { .. } => {
                    let ctx = review.context("review-draft needs a review task store")?;
                    let pr: u64 = args[2].parse().context("PR must be a positive integer")?;
                    let run = ctx
                        .store
                        .prepare(radar, ctx.config, &args[0], &args[1], pr)
                        .await
                        .with_context(|| format!("Step {} failed", step.id))?;
                    serde_json::json!({
                        "id": run.id,
                        "status": run.status,
                        "head": run.head,
                        "dir": run.dir,
                        "task": run.dir.join("TASK.md"),
                        "input": run.dir.join("input.json"),
                        "result": run.dir.join("result.json"),
                    })
                }
            };
            if let Some(op) = operation {
                op.finish(crate::output::Status::Success, None);
            }
            outputs.insert(&step.id, output.clone());
            let done = StepOutput {
                id: step.id.clone(),
                output,
                skipped: false,
            };
            if let Some(ctx) = ctx {
                ctx.store
                    .save_output(ctx.run_id, &serde_json::to_value(&done)?)?;
            }
            steps.push(done);
        }
        Ok(WorkflowRun {
            workflow: self.id.clone(),
            trigger: trigger.to_owned(),
            steps,
            waiting_on: None,
            agent_dir: None,
            waiting_error: None,
        })
    }
}

fn validate_radar_shape(argv: &[String]) -> Result<()> {
    match argv {
        [jira, view, _] if jira == "jira" && view == "view" => Ok(()),
        [confluence, read, _] if confluence == "confluence" && read == "read" => Ok(()),
        [bb, operation, project, _, repo, _, pr, _]
            if bb == "bb"
                && matches!(operation.as_str(), "diff" | "view-pr" | "pr-comments")
                && project == "--project"
                && repo == "--repo"
                && pr == "--pr" =>
        {
            Ok(())
        }
        _ => bail!(
            "Only jira view, confluence read, bb diff, bb view-pr and bb pr-comments are supported as read-only workflow actions"
        ),
    }
}

/// Arguments that may hold references: the typed adapters' value slots, or
/// every argument of a generic (capabilities-checked) command.
fn radar_values(argv: &[String]) -> Result<Vec<&str>> {
    if validate_radar_shape(argv).is_err() {
        return Ok(argv.iter().map(String::as_str).collect());
    }
    if argv[0] != "bb" {
        Ok(vec![&argv[2]])
    } else {
        Ok(vec![&argv[3], &argv[5], &argv[7]])
    }
}

enum Reference<'a> {
    Input(&'a str),
    Step(&'a str, &'a str),
}

fn parse_reference(arg: &str) -> Result<Option<Reference<'_>>> {
    if !arg.contains("${") {
        return Ok(None);
    }
    let inner = arg
        .strip_prefix("${")
        .and_then(|s| s.strip_suffix('}'))
        .context("A variable reference must occupy the entire argument")?;
    // `${event.x}` reads the trigger payload, which is passed in as the inputs.
    if let Some(name) = inner
        .strip_prefix("inputs.")
        .or_else(|| inner.strip_prefix("event."))
    {
        validate_name("input name", name)?;
        return Ok(Some(Reference::Input(name)));
    }
    if let Some(rest) = inner.strip_prefix("steps.") {
        // `${steps.id}` (no pointer) is the whole output; only `payload` uses it.
        let (id, pointer) = rest.split_once('.').unwrap_or((rest, ""));
        validate_name("referenced step id", id)?;
        if !pointer.is_empty() && !pointer.starts_with('/') {
            bail!("Step reference requires a JSON pointer starting with /");
        }
        return Ok(Some(Reference::Step(id, pointer)));
    }
    bail!("Unsupported variable reference: {arg}")
}

fn scalar(value: &Value) -> Result<String> {
    match value {
        Value::String(value) => Ok(value.clone()),
        Value::Number(_) | Value::Bool(_) => Ok(value.to_string()),
        _ => bail!("Workflow arguments must resolve to a string, number, or boolean"),
    }
}

/// Replaces every `${event.x}` / `${inputs.x}` inside a template (step outputs are not allowed).
fn interpolate(template: &str, inputs: &serde_json::Map<String, Value>) -> Result<String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let end = rest[start..].find('}').context("Unclosed ${ in template")? + start;
        let token = &rest[start..=end];
        match parse_reference(token)? {
            Some(Reference::Input(name)) => out.push_str(&scalar(
                inputs
                    .get(name)
                    .with_context(|| format!("Missing input {name}"))?,
            )?),
            _ => bail!("Only ${{event.*}} and ${{inputs.*}} are allowed in {template:?}"),
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Like `resolve`, but returns the JSON value (objects included).
fn resolve_value(
    arg: &str,
    inputs: &serde_json::Map<String, Value>,
    outputs: &HashMap<&str, Value>,
) -> Result<Value> {
    match parse_reference(arg)? {
        Some(Reference::Step(id, pointer)) => Ok(outputs
            .get(id)
            .context("Dependency output is missing")?
            .pointer(pointer)
            .with_context(|| format!("JSON pointer {pointer} not found in step {id}"))?
            .clone()),
        _ => Ok(Value::String(resolve(arg, inputs, outputs)?)),
    }
}

/// Writes `input.json` (what earlier steps produced) and `TASK.md` for an outside agent.
fn write_agent_task(
    ctx: &RunContext<'_>,
    step: &Step,
    prompt: Option<&str>,
    template: Option<&str>,
    schema: &str,
    inputs: &serde_json::Map<String, Value>,
    outputs: &HashMap<&str, Value>,
) -> Result<()> {
    const MAX_BYTES: usize = 400_000;
    let dir = ctx.store.step_dir(ctx.run_id, &step.id)?;
    let mut context = serde_json::Map::new();
    for need in &step.needs {
        let value = outputs.get(need.as_str()).cloned().unwrap_or(Value::Null);
        let text = value.to_string();
        let value = if text.len() > MAX_BYTES {
            let cut: String = text.chars().take(MAX_BYTES).collect();
            serde_json::json!({ "truncated": true, "bytes": text.len(), "start": cut })
        } else {
            value
        };
        context.insert(need.clone(), value);
    }
    let input = serde_json::json!({
        "run": ctx.run_id,
        "step": step.id,
        "inputs": inputs,
        "context": context,
    });
    crate::review_task::write_atomic(&dir.join("input.json"), &serde_json::to_vec_pretty(&input)?)?;
    let prompt = match (prompt, template) {
        (Some(text), None) => text.to_owned(),
        (None, Some(path)) => {
            let path = ctx.base_dir.join(path);
            std::fs::read_to_string(&path)
                .with_context(|| format!("Cannot read prompt_template {}", path.display()))?
        }
        _ => bail!("Agent step needs exactly one of prompt or prompt_template"),
    };
    let memory = if schema == "pr_findings" {
        crate::review_memory::Memory::new(ctx.state_dir).examples_markdown(12)
    } else {
        String::new()
    };
    let task =
        crate::workflow_agent::task_text(ctx.run_id, &step.id, schema, prompt.trim(), &memory);
    // TASK.md last: its existence marks the folder as prepared.
    crate::review_task::write_atomic(&dir.join("TASK.md"), task.as_bytes())
}

fn resolve(
    arg: &str,
    inputs: &serde_json::Map<String, Value>,
    outputs: &HashMap<&str, Value>,
) -> Result<String> {
    match parse_reference(arg)? {
        None => Ok(arg.to_owned()),
        Some(Reference::Input(name)) => scalar(inputs.get(name).context("Input is missing")?),
        Some(Reference::Step(id, pointer)) => {
            let value = outputs
                .get(id)
                .context("Dependency output is missing")?
                .pointer(pointer)
                .with_context(|| format!("JSON pointer {pointer} not found in step {id}"))?;
            scalar(value)
        }
    }
}

fn check_decision(decision: &str) -> Result<()> {
    if !DECISIONS.contains(&decision) {
        bail!("Unknown policy decision {decision:?} (use skip, auto, review or blocked)");
    }
    Ok(())
}

/// Like `validate_name`, but dots are allowed (`bitbucket.pr.assigned`).
fn validate_dotted_name(kind: &str, name: &str) -> Result<()> {
    if name.is_empty()
        || name.starts_with('.')
        || name.ends_with('.')
        || !name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.' || b == b'_'
        })
        || !name.as_bytes()[0].is_ascii_lowercase()
    {
        bail!(
            "{kind} must start with a lowercase letter and use only lowercase letters, digits, '-', '_' or '.'"
        );
    }
    Ok(())
}

enum Operand {
    Literal(String),
    Reference(String),
}

#[derive(Clone, Copy)]
enum Op {
    Eq,
    Ne,
    Contains,
    Ge,
    Le,
    Gt,
    Lt,
}

type Condition = (Operand, Option<(Op, Operand)>);

/// `<operand>` or `<operand> <op> <operand>`; operators: == != contains >= <= > <.
/// Operands are `${reference}`, a quoted literal or a bare word/number.
fn parse_condition(expr: &str) -> Result<Condition> {
    const OPS: [(&str, Op); 7] = [
        (" == ", Op::Eq),
        (" != ", Op::Ne),
        (" contains ", Op::Contains),
        (" >= ", Op::Ge),
        (" <= ", Op::Le),
        (" > ", Op::Gt),
        (" < ", Op::Lt),
    ];
    let mut quote: Option<char> = None;
    for (i, c) in expr.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None => {
                if let Some((text, op)) = OPS.iter().find(|(t, _)| expr[i..].starts_with(t)) {
                    let left = parse_operand(&expr[..i])?;
                    let right = parse_operand(&expr[i + text.len()..])?;
                    return Ok((left, Some((*op, right))));
                }
            }
        }
    }
    Ok((parse_operand(expr)?, None))
}

fn parse_operand(text: &str) -> Result<Operand> {
    let text = text.trim();
    if text.is_empty() {
        bail!("Empty operand in condition");
    }
    if text.contains("${") {
        parse_reference(text)?;
        return Ok(Operand::Reference(text.to_owned()));
    }
    for q in ['\'', '"'] {
        if let Some(inner) = text.strip_prefix(q).and_then(|t| t.strip_suffix(q)) {
            return Ok(Operand::Literal(inner.to_owned()));
        }
    }
    Ok(Operand::Literal(text.to_owned()))
}

fn condition_refs(expr: &str) -> Result<Vec<String>> {
    let (left, right) = parse_condition(expr)?;
    let mut refs = Vec::new();
    for operand in std::iter::once(left).chain(right.map(|(_, o)| o)) {
        if let Operand::Reference(r) = operand {
            refs.push(r);
        }
    }
    Ok(refs)
}

fn eval_condition(
    expr: &str,
    inputs: &serde_json::Map<String, Value>,
    outputs: &HashMap<&str, Value>,
) -> Result<bool> {
    let value = |operand: &Operand| -> Result<String> {
        match operand {
            Operand::Literal(text) => Ok(text.clone()),
            Operand::Reference(r) => resolve(r, inputs, outputs),
        }
    };
    let (left, right) = parse_condition(expr)?;
    let left = value(&left)?;
    let Some((op, right)) = right else {
        return Ok(left == "true");
    };
    let right = value(&right)?;
    let numbers = || -> Result<(f64, f64)> {
        let parse = |t: &str| {
            t.trim()
                .parse::<f64>()
                .with_context(|| format!("{t:?} is not a number"))
        };
        Ok((parse(&left)?, parse(&right)?))
    };
    Ok(match op {
        Op::Eq => left == right,
        Op::Ne => left != right,
        Op::Contains => left.contains(&right),
        Op::Ge => numbers().map(|(a, b)| a >= b)?,
        Op::Le => numbers().map(|(a, b)| a <= b)?,
        Op::Gt => numbers().map(|(a, b)| a > b)?,
        Op::Lt => numbers().map(|(a, b)| a < b)?,
    })
}

fn validate_name(kind: &str, name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || !name.as_bytes()[0].is_ascii_lowercase()
    {
        bail!(
            "{kind} must start with a lowercase ASCII letter and contain only lowercase letters, digits or hyphens"
        );
    }
    Ok(())
}

fn visit<'a>(
    id: &'a str,
    steps: &HashMap<&'a str, &'a Step>,
    visiting: &mut HashSet<&'a str>,
    visited: &mut HashSet<&'a str>,
) -> Result<()> {
    if visited.contains(id) {
        return Ok(());
    }
    if !visiting.insert(id) {
        bail!("Workflow dependency cycle includes {id}");
    }
    for dependency in &steps[id].needs {
        visit(dependency, steps, visiting, visited)?;
    }
    visiting.remove(id);
    visited.insert(id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(expr: &str) -> Result<bool> {
        let inputs = serde_json::json!({"n": 3, "s": "a-b"});
        eval_condition(expr, inputs.as_object().unwrap(), &HashMap::new())
    }

    #[test]
    fn shipped_pr_twin_example_is_valid() {
        let w = Workflow::parse(include_str!("../docs/examples/pr-twin.toml")).unwrap();
        w.validate().unwrap();
        assert!(w.needs_run_store());
        let inputs = serde_json::json!({"project":"P","repo":"r","pr":1,"head":"abc"});
        assert_eq!(
            w.idempotency_key(&inputs).unwrap(),
            "pr-twin-review|P/r/1|abc"
        );
    }

    #[test]
    fn conditions() {
        assert!(eval("${inputs.n} >= 3").unwrap());
        assert!(!eval("${event.n} > 3").unwrap());
        assert!(eval("${event.s} == 'a-b'").unwrap());
        assert!(eval("${event.s} contains \"-\"").unwrap());
        assert!(eval("${event.s} != 'x == y'").unwrap());
        assert!(eval("true").unwrap());
        assert!(eval("${event.s} > 1").is_err());
        assert!(parse_condition("${event.n} ==").is_err());
        assert!(parse_condition("${bad.x} == 1").is_err());
    }

    #[test]
    fn validation_rejects_bad_policy_and_pattern() {
        let base = |action: &str| {
            format!(
                "version = 1\nid = \"w\"\n[[triggers]]\ntype = \"manual\"\nname = \"go\"\n[[steps]]\nid = \"s\"\naction = {action}\n"
            )
        };
        let ok = base(r#"{ type = "extract", from = "x", pattern = "a+" }"#);
        Workflow::parse(&ok).unwrap().validate().unwrap();
        let bad = base(r#"{ type = "extract", from = "x", pattern = "(" }"#);
        assert!(Workflow::parse(&bad).unwrap().validate().is_err());
        let bad = base(
            r#"{ type = "policy", rules = [{ id = "r", if = "1 == 1", decision = "merge" }] }"#,
        );
        assert!(Workflow::parse(&bad).unwrap().validate().is_err());
    }
}
