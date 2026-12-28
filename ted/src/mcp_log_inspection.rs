//! Read-only TED trace and analyzer operations for the local STDIO MCP.
//! The same domain functions as desktop HTTP are used underneath strict
//! configured opt-in, stream bounds, deadlines and aggregate-only outputs.
//! No raw evidence or untrusted free text reaches an agent. Local CLI views
//! remain detailed. No daemon job, arbitrary command or report mutation.
use crate::{analyzer, config::TedConfig, radar_bridge::RadarBridge, trace};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{future::Future, path::Path, sync::atomic::AtomicBool, time::Duration};

const MCP_DEADLINE: Duration = Duration::from_secs(30);
const MAX_METADATA: usize = 100;
const MAX_MCP_STREAMS: usize = 16;
const MAX_MCP_REQUESTS: u32 = 32;
const MAX_MCP_MESSAGES: usize = 1000;
const MAX_MCP_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_MCP_WINDOWS: u64 = 8192;

pub fn tools() -> Vec<Value> {
    let mut entries = Vec::new();
    let mut tool = |name: &str, desc: &str, props: Value, required: &[&str], remote: bool| {
        entries.push(json!({
            "name": name, "description": desc,
            "inputSchema": {"type":"object","properties":props,"required":required,"additionalProperties":false},
            "annotations": {"readOnlyHint":true,"destructiveHint":false,"openWorldHint":remote}
        }));
    };
    let streams = || json!({"type":"array","items":{"type":"string","minLength":1,"maxLength":128},"maxItems":MAX_MCP_STREAMS});
    tool(
        "ted_trace_config",
        "List only explicitly opted-in MCP summary environments, allowed stream IDs and configured field names. No endpoints, raw query or credentials.",
        json!({}),
        &[],
        false,
    );
    tool(
        "ted_trace_search",
        "Search one explicitly opted-in environment and configured streams, returning counts and partial flags only. Explicit safe field required; no raw query, message bodies, identifiers or warning text. 30-second deadline.",
        json!({"value":{"type":"string","minLength":1,"maxLength":2000},"field":{"type":"string","minLength":1,"maxLength":128},"environment":{"type":"string","minLength":1,"maxLength":128},"streams":streams(),"range_seconds":{"type":"integer","minimum":60,"maximum":trace::MAX_RANGE_SECONDS}}),
        &["value", "environment", "field"],
        true,
    );
    tool(
        "ted_analyzer_config",
        "List only effective query IDs and explicitly opted-in summary environments/streams. Query text, labels and descriptions omitted.",
        json!({}),
        &[],
        false,
    );
    tool(
        "ted_analyzer_run",
        "Scan one exact configured query in an explicitly opted-in environment and allowed streams, up to 31 days, 30-second deadline. Counts and partial flags only; no messages, group keys, URLs, frames or warning text.",
        json!({"query_id":{"type":"string","minLength":1},"environment":{"type":"string","minLength":1,"maxLength":128},"streams":streams(),"days":{"type":"integer","minimum":1,"maximum":31},"from":{"type":"string"},"to":{"type":"string"}}),
        &["query_id", "environment"],
        true,
    );
    tool(
        "ted_analyzer_reports",
        "List bounded saved report IDs/status/counts for opted-in environments only. No report name, query label, notes or message content.",
        json!({}),
        &[],
        false,
    );
    tool(
        "ted_analyzer_report",
        "Read one numeric report ID in an opted-in environment; counts/status only, no free-form notes, body, group keys or URLs.",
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

// Explicitly named environments only. Never fall back to the Radar default or
// an unfiltered all-stream query. This is a local configuration decision, not
// an MCP argument that a caller can enable.
fn eligible(env: &crate::config::TraceEnvironment) -> bool {
    env.mcp_summary
        && !env.name.is_empty()
        && env.name.len() <= 128
        && !env.name.chars().any(char::is_control)
        && trace::valid_token(&env.graylog_environment)
        && !env.streams.is_empty()
        && env.streams.len() <= MAX_MCP_STREAMS
        && env.streams.iter().all(|s| trace::valid_token(&s.id))
}

fn select(config: &TedConfig, name: &str, streams: &mut Vec<String>) -> Result<()> {
    let env = config
        .trace
        .environments
        .iter()
        .find(|env| env.name == name && eligible(env))
        .context("MCP log summary environment is not explicitly enabled")?;
    if streams.is_empty() {
        *streams = env.streams.iter().map(|s| s.id.clone()).collect();
    }
    if streams.len() > MAX_MCP_STREAMS
        || streams
            .iter()
            .any(|s| !env.streams.iter().any(|v| v.id == *s))
    {
        bail!("MCP log stream is not explicitly allowed");
    }
    Ok(())
}

fn environments(config: &TedConfig) -> Vec<Value> {
    config.trace.environments.iter().filter(|e| eligible(e)).take(MAX_METADATA)
        .map(|e| json!({"name":e.name,"streams":e.streams.iter().map(|s| &s.id).collect::<Vec<_>>()})).collect()
}

fn report_allowed(config: &TedConfig, name: &str) -> bool {
    config
        .trace
        .environments
        .iter()
        .any(|e| e.name == name && eligible(e))
}

fn report_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

async fn bounded<T>(deadline: Duration, future: impl Future<Output = Result<T>>) -> Result<T> {
    // The future owns the Radar children (kill_on_drop). Dropping the bounded
    // future cancels all outstanding direct reads; no detached job is created.
    match tokio::time::timeout(deadline, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(_)) => bail!("MCP log summary failed; see local TED diagnostics"),
        Err(_) => bail!("MCP log summary exceeded its total deadline"),
    }
}

/// Local-only human CLI views keep exact UI/domain responses. This helper is
/// deliberately not registered as a tool.
pub fn local_view(name: &str, args: Value, config: &TedConfig, state_dir: &Path) -> Result<Value> {
    match name {
        "ted_trace_config" => Ok(serde_json::to_value(&config.trace)?),
        "ted_analyzer_config" => Ok(serde_json::to_value(analyzer::config_view(
            &config.analyzer,
            &analyzer::QueryStore::new(state_dir),
            &config.trace,
        ))?),
        "ted_analyzer_reports" => Ok(serde_json::to_value(
            analyzer::ReportStore::new(state_dir).list(),
        )?),
        "ted_analyzer_report" => {
            let ReportId { id } = serde_json::from_value(args)?;
            Ok(serde_json::to_value(
                analyzer::ReportStore::new(state_dir)
                    .get(&id)
                    .context("Rapor bulunamadı")?,
            )?)
        }
        _ => bail!("Unknown local log inspection view"),
    }
}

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
    // The direct subprocess has a kill-on-drop cancellation contract. Do not
    // schedule requests on a separately running Radar daemon.
    let mut radar = config.radar.clone();
    radar.no_daemon = true;
    radar.max_output_bytes = radar.max_output_bytes.min(MAX_MCP_RESPONSE_BYTES);
    match name {
        "ted_trace_config" => {
            let _: Empty = serde_json::from_value(args)?;
            let fields = config
                .trace
                .search_fields
                .iter()
                .filter(|f| trace::valid_field(&f.field))
                .take(MAX_METADATA)
                .map(|f| &f.field)
                .collect::<Vec<_>>();
            Ok(
                json!({"environments":environments(config),"fields":fields,"range_seconds":config.trace.range_seconds,
                "summary_only":true,"deadline_seconds":MCP_DEADLINE.as_secs()}),
            )
        }
        "ted_trace_search" => {
            let mut request: trace::SearchRequest = serde_json::from_value(args)?;
            select(config, &request.environment, &mut request.streams)?;
            if !trace::valid_field(&request.field)
                || !config
                    .trace
                    .search_fields
                    .iter()
                    .any(|f| f.field == request.field)
            {
                bail!("MCP trace requires an explicitly configured field, not a raw query");
            }
            let bridge = RadarBridge::new(&radar, cwd);
            let r = bounded(
                MCP_DEADLINE,
                trace::search(&bridge, &config.trace, &request),
            )
            .await?;
            Ok(
                json!({"summary_only":true,"total":r.total,"truncated":r.truncated,
                "groups":r.groups.len(),"complete_groups":r.groups.iter().filter(|g|g.complete).count(),
                "error_groups":r.groups.iter().filter(|g|g.error).count(),
                "warning_count":r.warnings.len(),"partial":r.truncated || !r.warnings.is_empty()}),
            )
        }
        "ted_analyzer_config" => {
            let _: Empty = serde_json::from_value(args)?;
            let query_ids = if environments(config).is_empty() {
                Vec::new()
            } else {
                analyzer::QueryStore::new(state_dir)
                    .agent_effective(&config.analyzer)?
                    .queries
                    .iter()
                    .filter(|q| trace::valid_token(&q.id))
                    .take(MAX_METADATA)
                    .map(|q| q.id.clone())
                    .collect::<Vec<_>>()
            };
            Ok(
                json!({"summary_only":true,"query_ids":query_ids,"environments":environments(config),
                "days":config.analyzer.days,"deadline_seconds":MCP_DEADLINE.as_secs()}),
            )
        }
        "ted_analyzer_run" => {
            let mut request: analyzer::RunRequest = serde_json::from_value(args)?;
            select(config, &request.environment, &mut request.streams)?;
            if request.query_id.is_empty() || !trace::valid_token(&request.query_id) {
                bail!("query_id is required");
            }
            if request.days.is_some() && (request.from.is_some() || request.to.is_some()) {
                bail!("Choose days or an absolute interval");
            }
            let mut effective =
                analyzer::QueryStore::new(state_dir).agent_effective(&config.analyzer)?;
            effective.max_requests = effective.max_requests.min(MAX_MCP_REQUESTS);
            effective.max_messages = effective.max_messages.min(MAX_MCP_MESSAGES);
            // Bound the synchronous window queue before entering the deadline future.
            let span = match (&request.from, &request.to) {
                (Some(from), Some(to)) => {
                    let from =
                        chrono::DateTime::parse_from_rfc3339(from).context("Invalid start time")?;
                    let to =
                        chrono::DateTime::parse_from_rfc3339(to).context("Invalid end time")?;
                    (to - from).num_seconds()
                }
                (None, None) => i64::from(request.days.unwrap_or(effective.days)) * 86400,
                _ => bail!("Start and end are both required"),
            };
            if effective.window_seconds == 0
                || !(1..=31 * 86400).contains(&span)
                || (span as u64).div_ceil(u64::from(effective.window_seconds))
                    * request.streams.len() as u64
                    > MAX_MCP_WINDOWS
            {
                bail!("MCP scan span/window budget exceeded; narrow the interval");
            }
            let bridge = RadarBridge::new(&radar, cwd);
            let cancel = AtomicBool::new(false);
            let r = bounded(
                MCP_DEADLINE,
                analyzer::run(
                    &bridge,
                    &effective,
                    &config.trace.environments,
                    &request,
                    &cancel,
                    &|_| {},
                ),
            )
            .await?;
            Ok(
                json!({"summary_only":true,"scanned":r.scanned,"grouped":r.grouped,"ignored":r.ignored,
                "groups":r.groups.len(),"requests":r.stats.requests,"partial":r.stats.partial || !r.warnings.is_empty(),
                "warning_count":r.warnings.len()}),
            )
        }
        "ted_analyzer_reports" => {
            let _: Empty = serde_json::from_value(args)?;
            // No store read unless at least one environment opts in.
            if environments(config).is_empty() {
                return Ok(json!([]));
            }
            let list = analyzer::ReportStore::new(state_dir).agent_reports()?.into_iter()
                .filter(|r| report_id(&r.id) && report_allowed(config,&r.environment)).take(MAX_METADATA)
                .map(|r|json!({"id":r.id,"status":r.status,"groups":r.groups.len(),"examined":r.examined.values().filter(|v| **v).count(),"summary_only":true})).collect::<Vec<_>>();
            Ok(json!(list))
        }
        "ted_analyzer_report" => {
            let ReportId { id } = serde_json::from_value(args)?;
            if !report_id(&id) || environments(config).is_empty() {
                bail!("Report unavailable for MCP summary");
            }
            let r = analyzer::ReportStore::new(state_dir)
                .agent_reports()?
                .into_iter()
                .find(|r| r.id == id && report_allowed(config, &r.environment))
                .context("Report unavailable for MCP summary")?;
            Ok(
                json!({"id":r.id,"status":r.status,"scanned":r.scanned,"groups":r.groups.len(),
                "examined":r.examined.values().filter(|v| **v).count(),"summary_only":true}),
            )
        }
        _ => bail!("Unknown TED log inspection tool"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn total_deadline_drops_pending_future_and_masks_upstream_error() {
        struct Dropped<'a>(&'a AtomicBool);
        impl Drop for Dropped<'_> {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let dropped = AtomicBool::new(false);
        let result = bounded(Duration::from_millis(10), async {
            let _guard = Dropped(&dropped);
            std::future::pending::<Result<()>>().await
        })
        .await;
        assert!(result.unwrap_err().to_string().contains("deadline"));
        assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
        let err = bounded(Duration::from_secs(1), async {
            Err::<(), _>(anyhow::anyhow!("Bearer SECRET"))
        })
        .await
        .unwrap_err();
        assert!(!err.to_string().contains("SECRET"));
    }
    #[tokio::test]
    async fn total_deadline_cancels_real_direct_radar_subprocess() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp
            .path()
            .join(format!("radar{}", std::env::consts::EXE_SUFFIX));
        assert!(
            std::process::Command::new("rustc")
                .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
                .arg(&exe)
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(tmp.path().join("graylog-slow-read"), "").unwrap();
        let radar = crate::config::RadarConfig {
            executable: exe,
            timeout_seconds: 60,
            max_output_bytes: MAX_MCP_RESPONSE_BYTES,
            no_daemon: true,
        };
        let bridge = RadarBridge::new(&radar, tmp.path());
        let request = trace::SearchRequest {
            value: "fixture".into(),
            field: "correlationId".into(),
            streams: vec!["s1".into()],
            ..Default::default()
        };
        let config = crate::config::TraceConfig::default();
        // Use a short test deadline on the exact production bounded primitive.
        let error = bounded(
            Duration::from_secs(2),
            trace::search(&bridge, &config, &request),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("deadline"));
        assert!(
            tmp.path().join("graylog-args").exists(),
            "fixture did not dispatch"
        );
        tokio::time::sleep(Duration::from_millis(3250)).await;
        assert!(
            !tmp.path().join("graylog-completed-after-deadline").exists(),
            "Radar child survived cancellation"
        );
    }
}
