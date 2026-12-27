//! Typed configured workflow lifecycle. No arbitrary file path, shell or approval
//! send. A configured desktop daemon owns automatic agent process execution.
use crate::{config::TedConfig, workflow_runner::Runner};
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

pub fn tools() -> Vec<Value> {
    [
        ("triggers", "List exact/manual configured workflows and runner gate; local read.", json!({}), vec![], true),
        ("list", "List recorded workflow run statuses, newest first.", json!({}), vec![], true),
        ("status", "Read one exact stored workflow run.", json!({"run":{"type":"string"}}), vec!["run"], true),
        ("start", "After explicit user approval start only the selected configured manual workflow. May prepare waiting agent/approval tasks; the configured auto_with_undo policy can send later through the enabled daemon. No approval send or automatic agent process in MCP.", json!({"workflow":{"type":"string"},"trigger":{"type":"string"},"inputs":{"type":"object"},"confirmed":{"type":"boolean"}}), vec!["workflow","trigger","inputs","confirmed"], false),
        ("abandon", "After explicit user approval and stopping/reconciling any external agent, abandon a stale pre-action run only if no linked approval/action exists; preserves artifacts and permits a separate explicit manual start. Does not stop a provider process.", json!({"run":{"type":"string"},"confirmed":{"type":"boolean"}}), vec!["run","confirmed"], false),
        ("resume", "After explicit user approval resume the exact configured stored workflow and inputs; unchanged definition/review configuration only. May queue the configured approval policy; no approval send or agent launch in MCP.", json!({"run":{"type":"string"},"confirmed":{"type":"boolean"}}), vec!["run","confirmed"], false),
    ].into_iter().map(|(name,desc,props,required,ro)| json!({
        "name":format!("ted_workflow_{name}"),"description":desc,
        "inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":ro,"destructiveHint":false,"openWorldHint":!ro}
    })).collect()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Status {
    run: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    workflow: String,
    trigger: String,
    inputs: Value,
    confirmed: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resume {
    run: String,
    confirmed: bool,
}
pub async fn call(
    name: &str,
    args: Value,
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
) -> Result<Value> {
    let runner = Runner {
        config,
        state_dir,
        radar_cwd: cwd,
        launcher: None,
    };
    match name {
        "ted_workflow_triggers" => {
            let _: NoArgs = serde_json::from_value(args)?;
            Ok(runner.manual_triggers())
        }
        "ted_workflow_list" => {
            let _: NoArgs = serde_json::from_value(args)?;
            Ok(json!({"runs":runner.runs()?}))
        }
        "ted_workflow_status" => {
            let request: Status = serde_json::from_value(args)?;
            Ok(serde_json::to_value(runner.status(&request.run)?)?)
        }
        "ted_workflow_start" => {
            let request: Start = serde_json::from_value(args)?;
            ensure!(
                request.confirmed,
                "Explicit workflow start approval required"
            );
            let runs = runner
                .fire(&request.trigger, &request.inputs, Some(&request.workflow))
                .await?;
            ensure!(!runs.is_empty(), "No workflow listens to that trigger");
            Ok(json!({"runs":runs}))
        }
        "ted_workflow_abandon" => {
            let request: Resume = serde_json::from_value(args)?;
            ensure!(
                request.confirmed,
                "Explicit pre-action abandon approval required; stop/reconcile the agent first"
            );
            Ok(serde_json::to_value(runner.abandon(&request.run)?)?)
        }
        "ted_workflow_resume" => {
            let request: Resume = serde_json::from_value(args)?;
            ensure!(
                request.confirmed,
                "Explicit workflow resume approval required"
            );
            runner.resume(&request.run, None).await
        }
        _ => bail!("Unknown configured workflow tool"),
    }
}
