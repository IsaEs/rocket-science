//! Read-only TED trace and analyzer operations for CLI, STDIO MCP and authenticated HTTP.
//! The same domain functions as desktop HTTP are used underneath strict
//! configured opt-in, stream bounds, deadlines and aggregate-only outputs.
//! No raw evidence or untrusted free text reaches the new log-inspect CLI/MCP/HTTP.
//! Legacy trace/analyze CLI and authenticated UI remain detailed.
//! No daemon job, arbitrary command or report mutation.
use crate::{analyzer, config::TedConfig, radar_bridge::RadarBridge, trace};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{future::Future, path::Path, sync::atomic::AtomicBool, time::Duration};

const MCP_DEADLINE: Duration = Duration::from_secs(30);
const MAX_METADATA: usize = 100;
const MAX_MCP_STREAMS: usize = analyzer::MAX_SUMMARY_STREAMS;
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
        "ted_analyzer_report_inventory",
        "List only provenance-verified saved Analyzer report counts in one explicitly opted-in environment. Local metadata; no Graylog query, endpoints, raw content or notes. Legacy/changed scope reports are omitted.",
        json!({"environment":{"type":"string","minLength":1,"maxLength":128}}),
        &["environment"],
        false,
    );
    tool(
        "ted_analyzer_report_summary",
        "Read one provenance-verified saved report's aggregate counts. Requires the exact environment and report ID; unavailable/legacy/mismatch/opted-out never reveal report content.",
        json!({"environment":{"type":"string","minLength":1,"maxLength":128},"id":{"type":"string","minLength":1,"maxLength":20}}),
        &["environment", "id"],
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
            | "ted_analyzer_report_inventory"
            | "ted_analyzer_report_summary"
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

// Explicitly named environments only. Never fall back to the Radar default or
// an unfiltered all-stream query. This is a local configuration decision, not
// an MCP argument that a caller can enable.
fn eligible(env: &crate::config::TraceEnvironment) -> bool {
    analyzer::summary_eligible_environment(env)
}

fn select(config: &TedConfig, name: &str, streams: &mut Vec<String>) -> Result<()> {
    let mut matching = config
        .trace
        .environments
        .iter()
        .filter(|env| env.name == name);
    let env = matching
        .next()
        .filter(|env| eligible(env))
        .context("MCP log summary environment is not explicitly enabled")?;
    if matching.next().is_some() {
        bail!("MCP log summary environment is ambiguous");
    }
    if streams.is_empty() {
        *streams = env.streams.iter().map(|s| s.id.clone()).collect();
    }
    if streams.len() > MAX_MCP_STREAMS
        || streams
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != streams.len()
        || streams
            .iter()
            .any(|s| !env.streams.iter().any(|v| v.id == *s))
    {
        bail!("MCP log stream is not explicitly allowed");
    }
    Ok(())
}

fn environments(config: &TedConfig) -> Vec<Value> {
    config.trace.environments.iter().filter(|e| eligible(e) && config.trace.environments.iter().filter(|other| other.name == e.name).count() == 1).take(MAX_METADATA)
        .map(|e| json!({"name":e.name,"streams":e.streams.iter().map(|s| &s.id).collect::<Vec<_>>()})).collect()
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

// Serde type/unknown-field errors may echo a caller's text verbatim. Do
// not retain that error as a source, since MCP logs display error chains.
fn decode_args<T: serde::de::DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|_| anyhow::anyhow!("Invalid log inspection arguments"))
}

/// Shared bounded/redacted metadata contract for CLI and MCP. No remote
/// operation or raw evidence branch is available through this entry point.
pub fn metadata_view(
    name: &str,
    args: Value,
    config: &TedConfig,
    state_dir: &Path,
) -> Result<Value> {
    if !args.is_object() {
        bail!("arguments must be an object");
    }
    match name {
        "ted_trace_config" => {
            let _: Empty = decode_args(args)?;
            let environments = environments(config);
            let fields = if environments.is_empty() {
                Vec::new()
            } else {
                config
                    .trace
                    .search_fields
                    .iter()
                    .filter(|f| trace::valid_field(&f.field))
                    .take(MAX_METADATA)
                    .map(|f| &f.field)
                    .collect::<Vec<_>>()
            };
            Ok(
                json!({"environments":environments,"fields":fields,"range_seconds":config.trace.range_seconds,
                "summary_only":true,"deadline_seconds":MCP_DEADLINE.as_secs()}),
            )
        }
        "ted_analyzer_config" => {
            let _: Empty = decode_args(args)?;
            let environments = environments(config);
            let query_ids = if environments.is_empty() {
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
                json!({"summary_only":true,"query_ids":query_ids,"environments":environments,
                "days":config.analyzer.days,"deadline_seconds":MCP_DEADLINE.as_secs()}),
            )
        }
        _ => bail!("Unknown log inspection metadata view"),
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
        "ted_analyzer_report_inventory" | "ted_analyzer_report_summary" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Inventory {
                environment: String,
            }
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Summary {
                environment: String,
                id: String,
            }
            let (environment, id) = if name == "ted_analyzer_report_inventory" {
                let a: Inventory = decode_args(args)?;
                (a.environment, None)
            } else {
                let a: Summary = decode_args(args)?;
                (a.environment, Some(a.id))
            };
            let mut streams = Vec::new();
            if select(config, &environment, &mut streams).is_err() {
                if id.is_some() {
                    bail!("MCP analyzer report unavailable");
                }
                return Ok(json!({"summary_only":true,"reports":[]}));
            }
            if id.as_ref().is_some_and(|s| {
                s.is_empty() || s.len() > 20 || !s.bytes().all(|b| b.is_ascii_digit())
            }) {
                bail!("MCP analyzer report unavailable");
            }
            // Current policy/query lookup and current source-id are local-only.
            // The result type cannot serialize raw saved report content or provenance hashes.
            let bridge = RadarBridge::new(&radar, cwd);
            let store = analyzer::ReportStore::new(state_dir);
            let mut reports = bounded(
                MCP_DEADLINE,
                store.agent_reports(
                    &bridge,
                    &config.analyzer,
                    state_dir,
                    &config.trace.environments,
                    &environment,
                    id.as_deref(),
                ),
            )
            .await?;
            if id.is_some() {
                if reports.len() != 1 {
                    bail!("MCP analyzer report unavailable");
                }
                Ok(json!({"summary_only":true,"report":reports.pop().unwrap()}))
            } else {
                Ok(json!({"summary_only":true,"reports":reports}))
            }
        }
        "ted_trace_search" => {
            let mut request: trace::SearchRequest = decode_args(args)?;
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
                trace::search_summary(&bridge, &config.trace, &request),
            )
            .await?;
            Ok(
                json!({"summary_only":true,"total":r.total,"truncated":r.truncated,
                "groups":r.groups.len(),"complete_groups":r.groups.iter().filter(|g|g.complete).count(),
                "error_groups":r.groups.iter().filter(|g|g.error).count(),
                "warning_count":r.warnings.len(),"partial":r.truncated || !r.warnings.is_empty()}),
            )
        }
        "ted_analyzer_run" => {
            let mut request: analyzer::RunRequest = decode_args(args)?;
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
                    let from = chrono::DateTime::parse_from_rfc3339(from)
                        .map_err(|_| anyhow::anyhow!("Invalid start time"))?;
                    let to = chrono::DateTime::parse_from_rfc3339(to)
                        .map_err(|_| anyhow::anyhow!("Invalid end time"))?;
                    to.timestamp() - from.timestamp()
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
                analyzer::run_summary(
                    &bridge,
                    &effective,
                    &config.trace.environments,
                    &request,
                    &cancel,
                ),
            )
            .await?;
            Ok(
                json!({"summary_only":true,"scanned":r.scanned,"grouped":r.grouped,"ignored":r.ignored,
                "groups":r.groups.len(),"requests":r.stats.requests,"partial":r.stats.partial || !r.warnings.is_empty(),
                "warning_count":r.warnings.len()}),
            )
        }
        "ted_trace_config" | "ted_analyzer_config" => metadata_view(name, args, config, state_dir),
        _ => bail!("Unknown TED log inspection tool"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_or_unbound_environment_has_no_summary_authority() {
        use crate::config::{TraceEnvironment, TraceStream};
        let valid = TraceEnvironment {
            name: "Fixture".into(),
            graylog_environment: "fixture".into(),
            streams: vec![TraceStream {
                id: "s1".into(),
                label: "fixture".into(),
            }],
            mcp_summary: true,
        };
        let mut config = TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        let mut streams = Vec::new();
        config.trace.environments = vec![valid.clone()];
        select(&config, "Fixture", &mut streams).unwrap();
        assert_eq!(streams, ["s1"]);
        assert!(select(&config, "Fixture", &mut vec!["s1".into(), "s1".into()]).is_err());

        let mut bad = valid.clone();
        bad.graylog_environment.clear();
        let mut duplicate_stream = valid.clone();
        duplicate_stream
            .streams
            .push(duplicate_stream.streams[0].clone());
        let mut no_stream = valid.clone();
        no_stream.streams.clear();
        let mut disabled = valid.clone();
        disabled.mcp_summary = false;
        for rows in [
            vec![bad],
            vec![duplicate_stream],
            vec![no_stream],
            vec![disabled.clone()],
            vec![disabled, valid],
        ] {
            config.trace.environments = rows;
            assert!(select(&config, "Fixture", &mut Vec::new()).is_err());
            assert!(environments(&config).is_empty());
        }
    }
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
