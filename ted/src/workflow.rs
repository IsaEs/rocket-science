use crate::{
    git_diff,
    prs::PrConfig,
    radar_bridge::{RadarBridge, ReadRequest},
    review_task,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub version: u32,
    pub id: String,
    pub triggers: Vec<Trigger>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Trigger {
    #[serde(rename = "cli")]
    Cli { command: String },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    #[serde(default)]
    pub needs: Vec<String>,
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

/// What a `review-draft` step needs to prepare a review task.
pub struct ReviewContext<'a> {
    pub store: &'a review_task::Store,
    pub config: &'a PrConfig,
}

#[derive(Debug, Serialize)]
pub struct WorkflowRun {
    pub workflow: String,
    pub trigger: String,
    pub steps: Vec<StepOutput>,
}

#[derive(Debug, Serialize)]
pub struct StepOutput {
    pub id: String,
    pub output: Value,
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
        for Trigger::Cli { command } in &self.triggers {
            validate_name("CLI command", command)?;
            if !commands.insert(command) {
                bail!("Duplicate CLI trigger: {command}");
            }
        }
        let mut steps = HashMap::new();
        for step in &self.steps {
            validate_name("step id", &step.id)?;
            if steps.insert(step.id.as_str(), step).is_some() {
                bail!("Duplicate step id: {}", step.id);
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
        self.validate()?;
        if !self
            .triggers
            .iter()
            .any(|Trigger::Cli { command }| command == trigger)
        {
            bail!("Unknown CLI trigger: {trigger}");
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
            for arg in values {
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
            let values = match &step.action {
                Action::Radar { argv } => radar_values(argv)?,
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
                    if parse_reference(arg)?.is_some() && value.starts_with('-') {
                        bail!("Resolved value {value:?} must not start with '-'");
                    }
                    Ok(value)
                })
                .collect::<Result<Vec<_>>>()
                .with_context(|| format!("Step {}: cannot resolve arguments", step.id))?;
            let output = match &step.action {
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
            outputs.insert(&step.id, output.clone());
            steps.push(StepOutput {
                id: step.id.clone(),
                output,
            });
        }
        Ok(WorkflowRun {
            workflow: self.id.clone(),
            trigger: trigger.to_owned(),
            steps,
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
    if let Some(name) = inner.strip_prefix("inputs.") {
        validate_name("input name", name)?;
        return Ok(Some(Reference::Input(name)));
    }
    if let Some(rest) = inner.strip_prefix("steps.") {
        let (id, pointer) = rest
            .split_once('.')
            .context("Step reference requires a JSON pointer")?;
        validate_name("referenced step id", id)?;
        if !pointer.starts_with('/') {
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
