//! Local inventory and evidence-based reconciliation. There is intentionally
//! no worklog send, retry or override tool in this adapter.
use crate::{config::TedConfig, radar_bridge::RadarBridge, worklog};
use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn tools() -> Vec<Value> {
    let date = json!({"type":"string","description":"Exact YYYY-MM-DD saved draft day"});
    let issue = json!({"type":"string"});
    let id =
        json!({"type":"string","description":"Explicit positive Jira worklog ID; omit for Tempo"});
    vec![
        json!({"name":"ted_worklog_inventory","description":"Read exact saved-day status and receipt metadata without remote operations; never sends a worklog.",
            "inputSchema":{"type":"object","properties":{"date":date},"required":["date"],"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}}),
        json!({"name":"ted_worklog_reconcile_preview","description":"Read-only fresh positive evidence for an existing immutable uncertain worklog receipt. Absence, conflicts or invalid results remain unknown. Jira requires explicit positive ID.",
            "inputSchema":{"type":"object","properties":{"date":date,"issue":issue,"jira_id":id},"required":["date","issue"],"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true}}),
        json!({"name":"ted_worklog_correct_preview","description":"Preview a replacement draft payload ONLY for a verified no-dispatch receipt; no remote write. Uncertain, legacy failure, blocked and rate-limited receipts are ineligible.",
            "inputSchema":{"type":"object","properties":{"date":date,"issue":issue,"minutes":{"type":"integer","minimum":1,"maximum":1440},"comment":{"type":"string","maxLength":4000}},"required":["date","issue","minutes","comment"],"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true}}),
        json!({"name":"ted_worklog_correct_apply","description":"Always denied for agents; trusted approval is only in TED desktop. Do not request or relay proof. With trusted human approval of exact no-dispatch correction preview, preserve old receipt and create a new local draft. Never sends a worklog; new send needs a separate fresh confirmation.",
            "inputSchema":{"type":"object","properties":{"date":date,"issue":issue,"minutes":{"type":"integer","minimum":1,"maximum":1440},"comment":{"type":"string","maxLength":4000},"expected":{"type":"string"},"confirmed":{"type":"boolean"}},"required":["date","issue","minutes","comment","expected","confirmed"],"additionalProperties":false},
            "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true}}),
        json!({"name":"ted_worklog_reconcile_apply","description":"Always denied for agents; trusted approval is only in TED desktop. Do not request or relay proof. Only after trusted human approval of exact positive reconciliation preview: record locally after repeating the fresh proof under the day claim. Never adds, updates, deletes or resends a remote worklog.",
            "inputSchema":{"type":"object","properties":{"date":date,"issue":issue,"jira_id":id,"expected":{"type":"string"},"confirmed":{"type":"boolean"}},"required":["date","issue","expected","confirmed"],"additionalProperties":false},
            "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true}}),
    ]
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Date {
    date: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    date: String,
    issue: String,
    #[serde(default)]
    jira_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Apply {
    date: String,
    issue: String,
    #[serde(default)]
    jira_id: Option<String>,
    expected: String,
    confirmed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CorrectPreview {
    date: String,
    issue: String,
    minutes: u32,
    comment: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CorrectApply {
    date: String,
    issue: String,
    minutes: u32,
    comment: String,
    expected: String,
    confirmed: bool,
}
pub(crate) async fn call(
    name: &str,
    args: Value,
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
) -> Result<Value> {
    let store = worklog::Store::new(state_dir);
    let bridge = RadarBridge::new(&config.radar, cwd);
    match name {
        "ted_worklog_inventory" => {
            let req: Date = serde_json::from_value(args)?;
            Ok(serde_json::to_value(worklog::inventory(
                &store, &req.date,
            )?)?)
        }
        "ted_worklog_reconcile_preview" => {
            let req: Preview = serde_json::from_value(args)?;
            Ok(serde_json::to_value(
                worklog::recovery_preview(
                    &bridge,
                    &store,
                    &req.date,
                    &worklog::RecoveryRequest {
                        issue: req.issue,
                        jira_id: req.jira_id,
                    },
                )
                .await?,
            )?)
        }
        "ted_worklog_reconcile_apply" => {
            let req: Apply = serde_json::from_value(args)?;
            Ok(serde_json::to_value(
                worklog::recovery_apply(
                    &bridge,
                    &store,
                    &req.date,
                    &worklog::RecoveryApply {
                        issue: req.issue,
                        jira_id: req.jira_id,
                        expected: req.expected,
                        confirmed: req.confirmed,
                        proof: None,
                    },
                )
                .await?,
            )?)
        }
        "ted_worklog_correct_preview" => {
            let req: CorrectPreview = serde_json::from_value(args)?;
            Ok(serde_json::to_value(
                worklog::correction_preview(
                    &bridge,
                    &config.worklog,
                    &store,
                    &req.date,
                    &worklog::CorrectionRequest {
                        issue: req.issue,
                        minutes: req.minutes,
                        comment: req.comment,
                    },
                )
                .await?,
            )?)
        }
        "ted_worklog_correct_apply" => {
            let req: CorrectApply = serde_json::from_value(args)?;
            Ok(serde_json::to_value(
                worklog::correction_apply(
                    &bridge,
                    &config.worklog,
                    &store,
                    &req.date,
                    &worklog::CorrectionApply {
                        issue: req.issue,
                        minutes: req.minutes,
                        comment: req.comment,
                        expected: req.expected,
                        confirmed: req.confirmed,
                        proof: None,
                    },
                )
                .await?,
            )?)
        }
        _ => bail!("Unknown worklog tool"),
    }
}
