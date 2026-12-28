//! Read-only TED trace and analyzer operations for the local STDIO MCP.
//! Config, search, grouping and saved reports are the same domain functions as
//! the authenticated desktop HTTP routes. No daemon job, arbitrary command,
//! report mutation, or direct remote connection is exposed here.
use crate::{analyzer, config::TedConfig, radar_bridge::RadarBridge, trace};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, sync::atomic::AtomicBool};

pub fn tools() -> Vec<Value> {
    let mut entries = Vec::new();
    let mut tool = |name: &str, desc: &str, props: Value, required: &[&str], remote: bool| {
        entries.push(json!({
            "name": name, "description": desc,
            "inputSchema": {"type":"object","properties":props,"required":required,"additionalProperties":false},
            "annotations": {"readOnlyHint":true,"destructiveHint":false,"openWorldHint":remote}
        }));
    };
    let streams = || json!({"type":"array","items":{"type":"string","minLength":1,"maxLength":128},"maxItems":trace::MAX_STREAMS});
    tool(
        "ted_trace_config",
        "Read the configured TED trace fields, environments, streams and defaults. Local config only; no credentials or connection checks.",
        json!({}),
        &[],
        false,
    );
    tool(
        "ted_trace_search",
        "Read and group a transaction's logs using TED's configured Graylog fields and environment (via Radar). Same bounded search and warnings as the Trace panel; logs may contain sensitive data.",
        json!({"value":{"type":"string","minLength":1,"maxLength":2000},"field":{"type":"string"},"environment":{"type":"string"},"streams":streams(),"range_seconds":{"type":"integer","minimum":60,"maximum":trace::MAX_RANGE_SECONDS}}),
        &["value"],
        true,
    );
    tool(
        "ted_analyzer_config",
        "List effective TED analyzer queries, default span and configured environments/streams. Includes local UI-saved queries; no calls to Graylog.",
        json!({}),
        &[],
        false,
    );
    tool(
        "ted_analyzer_run",
        "Run one exact configured analyzer query via Radar, with configured message/request limits and partial-result warnings. Provide days or an absolute from/to pair (RFC3339), up to 31 days. Synchronous read-only scan, not a persistent UI job or saved report. Logs may contain sensitive data.",
        json!({"query_id":{"type":"string","minLength":1},"environment":{"type":"string"},"streams":streams(),"days":{"type":"integer","minimum":1,"maximum":31},"from":{"type":"string"},"to":{"type":"string"}}),
        &["query_id"],
        true,
    );
    tool(
        "ted_analyzer_reports",
        "List saved analyzer report summaries in this TED state directory, without rerunning scans or changing report status.",
        json!({}),
        &[],
        false,
    );
    tool(
        "ted_analyzer_report",
        "Read one saved analyzer report by exact ID returned from ted_analyzer_reports. No path lookup or new scan. Report evidence and user notes may contain sensitive data.",
        json!({"id":{"type":"string","minLength":1}}),
        &["id"],
        false,
    );
    entries
}

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "ted_trace_config"
            | "ted_trace_search"
            | "ted_analyzer_config"
            | "ted_analyzer_run"
            | "ted_analyzer_reports"
            | "ted_analyzer_report"
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportId {
    id: String,
}

/// Same read-only control-plane views as the authenticated HTTP handlers. The
/// CLI can invoke this exact dispatch with a fixed tool name and typed flags.
pub async fn call(
    name: &str,
    args: Value,
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
) -> Result<Value> {
    if !args.is_object() {
        bail!("arguments must be an object");
    }
    match name {
        "ted_trace_config" => {
            let _: Empty = serde_json::from_value(args)?;
            Ok(serde_json::to_value(&config.trace)?)
        }
        "ted_trace_search" => {
            let request: trace::SearchRequest = serde_json::from_value(args)?;
            let bridge = RadarBridge::new(&config.radar, cwd);
            Ok(serde_json::to_value(
                trace::search(&bridge, &config.trace, &request).await?,
            )?)
        }
        "ted_analyzer_config" => {
            let _: Empty = serde_json::from_value(args)?;
            let store = analyzer::QueryStore::new(state_dir);
            Ok(serde_json::to_value(analyzer::config_view(
                &config.analyzer,
                &store,
                &config.trace,
            ))?)
        }
        "ted_analyzer_run" => {
            let request: analyzer::RunRequest = serde_json::from_value(args)?;
            // Reject missing IDs rather than guessing a different query from the
            // agent's intent. The existing explicit CLI default remains unchanged.
            if request.query_id.is_empty() {
                bail!("query_id is required");
            }
            let effective = analyzer::QueryStore::new(state_dir).effective(&config.analyzer);
            let bridge = RadarBridge::new(&config.radar, cwd);
            Ok(serde_json::to_value(
                analyzer::run(
                    &bridge,
                    &effective,
                    &config.trace.environments,
                    &request,
                    &AtomicBool::new(false),
                    &|_| {},
                )
                .await?,
            )?)
        }
        "ted_analyzer_reports" => {
            let _: Empty = serde_json::from_value(args)?;
            Ok(serde_json::to_value(
                analyzer::ReportStore::new(state_dir).list(),
            )?)
        }
        "ted_analyzer_report" => {
            let ReportId { id } = serde_json::from_value(args)?;
            // This is only a value lookup in the fixed reports store.
            let report = analyzer::ReportStore::new(state_dir)
                .get(&id)
                .context("Rapor bulunamadı")?;
            Ok(serde_json::to_value(report)?)
        }
        _ => bail!("Unknown TED log inspection tool"),
    }
}
