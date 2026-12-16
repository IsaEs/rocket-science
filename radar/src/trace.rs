//! `radar trace`: bir correlation/trace id'yi Graylog arşivinde ve OpenShift
//! pod loglarında aynı anda arar, sonuçları zamana göre tek bir akışta birleştirir.
//!
//! Kaynaklardan biri hata verirse diğerinin sonucu yine döner; her kaynağın
//! durumu raporda ayrı görünür.

use crate::client::RadarHttp;
use crate::config::{ProfileConfig, ServiceEndpoint};
use crate::tools::graylog::GraylogClient;
use crate::tools::openshift::OpenShiftClient;
use crate::tools::{opt_bool, opt_str, opt_u32, req_str, McpToolSpec};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use tokio::task::JoinSet;

/// Tek seferde taranacak en fazla pod sayısı; daha fazlası `truncated` olarak bildirilir.
const MAX_PODS: usize = 40;

#[derive(Debug, Clone)]
pub struct TraceOptions {
    pub id: String,
    pub namespace: Option<String>,
    /// Pod adında geçmesi gereken parça (örn. servis adı); verilmezse tüm çalışan pod'lar.
    pub pod_filter: Option<String>,
    pub range_seconds: u32,
    pub limit: u32,
    pub tail: u32,
    pub skip_pods: bool,
    pub graylog_environment: Option<String>,
    pub cluster: Option<String>,
}

impl TraceOptions {
    pub fn from_mcp_args(
        args: &Value,
        graylog_environment: Option<&str>,
        cluster: Option<&str>,
    ) -> Result<Self> {
        Ok(Self {
            id: req_str(args, "id")?.to_string(),
            namespace: opt_str(args, "namespace").map(str::to_string),
            pod_filter: opt_str(args, "pod_filter").map(str::to_string),
            range_seconds: opt_u32(args, "range", 3600),
            limit: opt_u32(args, "limit", 200),
            tail: opt_u32(args, "tail", 2000),
            skip_pods: opt_bool(args, "skip_pods"),
            graylog_environment: graylog_environment.map(str::to_string),
            cluster: cluster.map(str::to_string),
        })
    }
}

pub fn trace_tool_spec() -> McpToolSpec {
    McpToolSpec {
        name: "radar_trace",
        description: "Bir correlation/trace id'yi Graylog ve OpenShift pod loglarında paralel arar; olayları zamana göre tek akışta birleştirir, art arda tekrarlanan satırları sıkıştırır.",
        input_schema: json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "Correlation id, trace id veya aranacak benzersiz metin" },
                "namespace": { "type": "string", "description": "OpenShift namespace (varsayılan: cluster ayarı)" },
                "pod_filter": { "type": "string", "description": "Yalnız adında bu metin geçen pod'ları tara (örn. servis adı)" },
                "range": { "type": "integer", "description": "Graylog arama süresi, saniye (varsayılan 3600)", "default": 3600 },
                "limit": { "type": "integer", "description": "Graylog en fazla mesaj (varsayılan 200)", "default": 200 },
                "tail": { "type": "integer", "description": "Pod başına okunacak son satır (varsayılan 2000)", "default": 2000 },
                "skip_pods": { "type": "boolean", "description": "true ise yalnız Graylog aranır", "default": false },
                "graylog_environment": { "type": "string" },
                "cluster": { "type": "string" }
            },
            "required": ["id"]
        }),
    }
}

/// Graylog sorgusunda tırnak içine alınabilecek, tek satırlık bir arama değeri ister.
fn validate_id(id: &str) -> Result<&str> {
    let id = id.trim();
    if id.len() < 4 {
        bail!("Trace id en az 4 karakter olmalı");
    }
    if id.chars().any(|c| c.is_control() || c == '"' || c == '\\') {
        bail!("Trace id tırnak, ters bölü veya kontrol karakteri içeremez");
    }
    Ok(id)
}

fn status_ok(extra: Value) -> Value {
    let mut out = json!({ "status": "ok" });
    if let (Some(out), Some(extra)) = (out.as_object_mut(), extra.as_object()) {
        out.extend(extra.clone());
    }
    out
}

fn status_error(err: anyhow::Error) -> Value {
    json!({ "status": "error", "error": err.to_string() })
}

pub async fn trace(
    http: &RadarHttp,
    profile: &ProfileConfig,
    opts: &TraceOptions,
) -> Result<Value> {
    let id = validate_id(&opts.id)?.to_string();

    let graylog_fut = async {
        let cfg = match profile.graylog_endpoint(opts.graylog_environment.as_deref()) {
            Ok(Some(cfg)) => cfg,
            Ok(None) => return (json!({ "status": "not_configured" }), Vec::new()),
            Err(err) => return (status_error(err), Vec::new()),
        };
        match graylog_events(http, cfg, &id, opts).await {
            Ok(events) => (status_ok(json!({ "matches": events.len() })), events),
            Err(err) => (status_error(err), Vec::new()),
        }
    };

    let pods_fut = async {
        if opts.skip_pods {
            return (json!({ "status": "skipped" }), Vec::new());
        }
        let cfg = match profile.openshift_endpoint(opts.cluster.as_deref()) {
            Ok(Some(cfg)) => cfg.clone(),
            Ok(None) => return (json!({ "status": "not_configured" }), Vec::new()),
            Err(err) => return (status_error(err), Vec::new()),
        };
        match pod_events(http, cfg, &id, opts).await {
            Ok((summary, events)) => (status_ok(summary), events),
            Err(err) => (status_error(err), Vec::new()),
        }
    };

    let ((graylog, graylog_events), (openshift, pod_events)) = tokio::join!(graylog_fut, pods_fut);
    let mut events = graylog_events;
    events.extend(pod_events);
    let total = events.len();
    let timeline = merge_timeline(events);

    Ok(json!({
        "id": id,
        "graylog": graylog,
        "openshift": openshift,
        "matches": total,
        "timeline": timeline
    }))
}

async fn graylog_events(
    http: &RadarHttp,
    cfg: &ServiceEndpoint,
    id: &str,
    opts: &TraceOptions,
) -> Result<Vec<Value>> {
    let client = GraylogClient::new(http, cfg)?;
    let data = client
        .search_relative(&format!("\"{id}\""), opts.range_seconds, opts.limit)
        .await?;
    Ok(data["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let msg = &entry["message"];
            json!({
                "timestamp": msg["timestamp"].as_str().unwrap_or(""),
                "origin": "graylog",
                "source": msg["source"].as_str().unwrap_or("-"),
                "level": msg["level"].clone(),
                "message": msg["message"].as_str().or_else(|| msg["full_message"].as_str()).unwrap_or("")
            })
        })
        .collect())
}

async fn pod_events(
    http: &RadarHttp,
    cfg: ServiceEndpoint,
    id: &str,
    opts: &TraceOptions,
) -> Result<(Value, Vec<Value>)> {
    let client = OpenShiftClient::new(http, &cfg)?;
    let namespace = client
        .resolve_namespace(opts.namespace.as_deref())
        .to_string();
    let pods = client.list_pods(Some(&namespace)).await?;
    let filter = opts.pod_filter.as_deref().map(str::to_ascii_lowercase);
    let mut names: Vec<String> = pods["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|pod| pod["status"]["phase"].as_str() == Some("Running"))
        .filter_map(|pod| pod["metadata"]["name"].as_str())
        .filter(|name| {
            filter
                .as_deref()
                .is_none_or(|f| name.to_ascii_lowercase().contains(f))
        })
        .map(str::to_string)
        .collect();
    let running = names.len();
    let truncated = running > MAX_PODS;
    names.truncate(MAX_PODS);

    let mut tasks = JoinSet::new();
    for name in names.iter().cloned() {
        let http = http.clone();
        let cfg = cfg.clone();
        let namespace = namespace.clone();
        let id = id.to_string();
        let tail = opts.tail;
        tasks.spawn(async move {
            let result = async {
                let client = OpenShiftClient::new(&http, &cfg)?;
                client
                    .pod_logs_timestamped(&name, Some(&namespace), tail)
                    .await
            }
            .await;
            (name, result.map(|text| matching_lines(&text, &id)))
        });
    }

    let mut events = Vec::new();
    let mut failed = Vec::new();
    let mut matched_pods = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        let Ok((pod, result)) = joined else {
            continue;
        };
        match result {
            Ok(lines) => {
                if !lines.is_empty() {
                    matched_pods.push(pod.clone());
                }
                events.extend(lines.into_iter().map(|(timestamp, message)| {
                    json!({
                        "timestamp": timestamp,
                        "origin": "pod",
                        "source": pod,
                        "message": message
                    })
                }));
            }
            Err(err) => failed.push(json!({ "pod": pod, "error": err.to_string() })),
        }
    }
    matched_pods.sort();
    Ok((
        json!({
            "namespace": namespace,
            "pods_scanned": names.len(),
            "pods_running": running,
            "truncated": truncated,
            "matched_pods": matched_pods,
            "failed_pods": failed,
            "matches": events.len()
        }),
        events,
    ))
}

/// `timestamps=true` ile gelen satırlardan id'yi içerenleri `(zaman, mesaj)` olarak ayırır.
fn matching_lines(text: &str, id: &str) -> Vec<(String, String)> {
    text.lines()
        .filter(|line| line.contains(id))
        .map(|line| match line.split_once(' ') {
            Some((ts, rest)) if ts.len() >= 20 && ts.as_bytes()[4] == b'-' => {
                (ts.to_string(), rest.to_string())
            }
            _ => (String::new(), line.to_string()),
        })
        .collect()
}

/// Zaman damgasını milisaniyeye kadar `YYYY-MM-DDTHH:MM:SS.mmmZ` biçimine getirir (sıralama anahtarı).
fn sort_key(timestamp: &str) -> String {
    let ts = timestamp.trim().replace(' ', "T");
    if ts.len() < 19 {
        return ts;
    }
    let (base, rest) = ts.split_at(19);
    let fraction: String = rest
        .strip_prefix('.')
        .unwrap_or("")
        .chars()
        .take_while(char::is_ascii_digit)
        .chain(std::iter::repeat('0'))
        .take(3)
        .collect();
    format!("{base}.{fraction}Z")
}

/// Olayları zamana göre sıralar; aynı kaynaktan art arda gelen aynı mesajları tek satıra indirir.
fn merge_timeline(mut events: Vec<Value>) -> Vec<Value> {
    events.sort_by_cached_key(|e| sort_key(e["timestamp"].as_str().unwrap_or("")));
    let mut out: Vec<Value> = Vec::with_capacity(events.len());
    for event in events {
        if let Some(last) = out.last_mut() {
            if last["source"] == event["source"] && last["message"] == event["message"] {
                let count = last["repeat"].as_u64().unwrap_or(1) + 1;
                last["repeat"] = json!(count);
                continue;
            }
        }
        out.push(event);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_validated_for_graylog_quoting() {
        assert!(validate_id("abc-123").is_ok());
        assert!(validate_id("ab").is_err());
        assert!(validate_id("abc\"def").is_err());
        assert!(validate_id("abc\ndef").is_err());
    }

    #[test]
    fn timeline_sorts_mixed_precision_and_collapses_repeats() {
        let events = vec![
            json!({"timestamp": "2026-12-15T07:00:01.500Z", "source": "a", "message": "x"}),
            json!({"timestamp": "2026-12-15T07:00:01.123456789Z", "source": "b", "message": "y"}),
            json!({"timestamp": "2026-12-15T07:00:02Z", "source": "b", "message": "z"}),
            json!({"timestamp": "2026-12-15T07:00:02.100Z", "source": "b", "message": "z"}),
        ];
        let timeline = merge_timeline(events);
        assert_eq!(timeline.len(), 3);
        assert_eq!(timeline[0]["source"], "b");
        assert_eq!(timeline[1]["source"], "a");
        assert_eq!(timeline[2]["repeat"], 2);
    }

    #[test]
    fn pod_lines_split_timestamp_and_message() {
        let text = "2026-12-15T07:00:01.123456789Z INFO start\n2026-12-15T07:00:02.000000000Z ERROR id-42 failed\nno-ts id-42";
        let lines = matching_lines(text, "id-42");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].0, "2026-12-15T07:00:02.000000000Z");
        assert_eq!(lines[0].1, "ERROR id-42 failed");
        assert_eq!(lines[1].0, "");
    }
}
