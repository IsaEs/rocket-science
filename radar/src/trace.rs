//! `radar trace`: bir correlation/trace id'yi Graylog arşivinde ve OpenShift
//! pod loglarında aynı anda arar, sonuçları zamana göre tek bir akışta birleştirir.
//!
//! Kaynaklardan biri hata verirse diğerinin sonucu yine döner; her kaynağın
//! durumu raporda ayrı görünür.

use crate::client::{BoundedBodyError, RadarHttp};
use crate::config::{ProfileConfig, ServiceEndpoint};
use crate::tools::graylog::GraylogClient;
use crate::tools::openshift::OpenShiftClient;
use crate::tools::{opt_bool, opt_str, opt_u32, req_str, McpToolSpec};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;
use tokio::task::JoinSet;
use tokio::time::{timeout_at, Instant};

/// Tek seferde taranacak en fazla pod sayısı; daha fazlası `truncated` olarak bildirilir.
const MAX_PODS: usize = 40;
const MAX_CONCURRENT_PODS: usize = 4;
const MAX_MATCHES_PER_POD: usize = 2000;
const MAX_EVENT_BYTES_PER_POD: usize = 1024 * 1024;
const MAX_POD_MATCHES: usize = 10_000;
const MAX_POD_EVENT_BYTES: usize = 6 * 1024 * 1024;
const POD_SCAN_DEADLINE: Duration = Duration::from_secs(45);
const POD_REQUEST_DEADLINE: Duration = Duration::from_secs(15);

#[derive(Clone, Copy)]
struct PodScanLimits {
    scan: Duration,
    request: Duration,
}
const POD_LIMITS: PodScanLimits = PodScanLimits {
    scan: POD_SCAN_DEADLINE,
    request: POD_REQUEST_DEADLINE,
};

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
        effect: crate::tools::McpEffect::RemoteRead,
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
    pod_events_with_limits(http, cfg, id, opts, POD_LIMITS).await
}

struct PodMatches {
    events: Vec<Value>,
    encoded_bytes: usize,
}

struct PodFailure {
    reason: &'static str,
    message: String,
}
type PodScanResult = std::result::Result<PodMatches, PodFailure>;

impl PodFailure {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }
}

async fn pod_events_with_limits(
    http: &RadarHttp,
    cfg: ServiceEndpoint,
    id: &str,
    opts: &TraceOptions,
    limits: PodScanLimits,
) -> Result<(Value, Vec<Value>)> {
    let deadline = Instant::now() + limits.scan;
    let client = OpenShiftClient::new(http, &cfg)?;
    let namespace = client
        .resolve_namespace(opts.namespace.as_deref())
        .to_string();
    let pods = timeout_at(deadline, client.list_pods_for_trace(&namespace))
        .await
        .map_err(|_| anyhow::anyhow!("OpenShift pod listesi zaman sınırını aştı"))??;
    let items = pods["items"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("OpenShift pod listesi geçersiz"))?;
    let mut partial_reasons = inventory_partial_reasons(&pods);
    let filter = opts.pod_filter.as_deref().map(str::to_ascii_lowercase);
    let mut names = BTreeSet::new();
    for pod in items {
        match pod["status"]["phase"].as_str() {
            Some("Running") => {}
            Some(_) => continue,
            None => {
                partial_reasons.insert("pod_list_entry_invalid");
                continue;
            }
        }
        let Some(name) = valid_pod_name(pod) else {
            partial_reasons.insert("pod_list_entry_invalid");
            continue;
        };
        if filter
            .as_deref()
            .is_some_and(|f| !name.to_ascii_lowercase().contains(f))
        {
            continue;
        }
        if !names.insert(name.to_owned()) {
            partial_reasons.insert("duplicate_pod_name");
        }
    }
    let running = names.len();
    let truncated = running > MAX_PODS;
    if truncated {
        partial_reasons.insert("pod_limit");
    }
    // Stable order for selected pods and deterministic budget allocation,
    // independently of HTTP completion order.
    let names: Vec<_> = names.into_iter().take(MAX_PODS).collect();
    let mut succeeded = 0;
    let mut event_bytes = 0;
    let mut events = Vec::new();
    let mut failed = Vec::new();
    let mut matched_pods = Vec::new();

    // Refill each freed slot immediately. The indexed reorder buffer is
    // bounded by MAX_PODS * MAX_EVENT_BYTES_PER_POD (rather than by time
    // or response size); aggregate admission is still in pod-name order.
    let (attempted_count, mut completed) = scan_pod_results(
        http,
        &cfg,
        &namespace,
        &names,
        opts.tail,
        (deadline, limits.request),
        {
            let id = id.to_owned();
            move |pod, text, request_deadline| {
                matching_events(pod, text, &id, Some(request_deadline))
            }
        },
    )
    .await;
    let attempted = attempted_count;
    for (index, pod) in names.iter().take(attempted).enumerate() {
        let result = completed.remove(&index).unwrap_or_else(|| {
            Err(PodFailure::new(
                "pod_task_failed",
                "Pod log sonucu alınamadı",
            ))
        });
        let result = result.and_then(|matched| {
            if matched.events.len() > MAX_POD_MATCHES.saturating_sub(events.len())
                || matched.encoded_bytes > MAX_POD_EVENT_BYTES.saturating_sub(event_bytes)
            {
                // Never present a truncated pod as a successful scan.
                Err(PodFailure::new(
                    "trace_match_limit",
                    "Trace pod eşleşmeleri toplam sınırı aştı; pod filtresini daraltın",
                ))
            } else {
                Ok(matched)
            }
        });
        match result {
            Ok(matched) => {
                succeeded += 1;
                if !matched.events.is_empty() {
                    matched_pods.push(pod.clone());
                }
                event_bytes += matched.encoded_bytes;
                events.extend(matched.events);
            }
            Err(failure) => {
                partial_reasons.insert(failure.reason);
                failed.push(json!({"pod": pod, "error": failure.message, "reason": failure.reason, "attempted": true}));
            }
        }
    }
    // A total deadline may leave selected pods unattempted. Record each as
    // explicit missing evidence rather than silently counting it as scanned.
    for pod in names.iter().skip(attempted) {
        partial_reasons.insert("trace_deadline");
        failed.push(json!({"pod": pod, "error": "Trace pod zaman bütçesi doldu; istek gönderilmedi", "reason": "trace_deadline", "attempted": false}));
    }
    Ok((
        json!({
            "namespace": namespace,
            "pods_scanned": attempted,
            "pods_attempted": attempted,
            "pods_selected": names.len(),
            "pods_succeeded": succeeded,
            "pods_unattempted": names.len() - attempted,
            "pods_running": running,
            "truncated": truncated,
            "complete": partial_reasons.is_empty(),
            "partial_reasons": partial_reasons,
            "matched_pods": matched_pods,
            "failed_pods": failed,
            "matches": events.len()
        }),
        events,
    ))
}

fn inventory_partial_reasons(pods: &Value) -> BTreeSet<&'static str> {
    let mut partial_reasons = BTreeSet::new();
    if pods["metadata"]["continue"]
        .as_str()
        .is_some_and(|v| !v.is_empty())
        || pods["metadata"]["remainingItemCount"]
            .as_u64()
            .is_some_and(|v| v > 0)
    {
        partial_reasons.insert("pod_list_partial");
    }
    if pods["_radar_cache"]["status"] == "stale" {
        partial_reasons.insert("pod_list_stale");
    }
    partial_reasons
}

fn valid_pod_name(pod: &Value) -> Option<&str> {
    pod["metadata"]["name"].as_str().filter(|name| {
        !name.is_empty()
            && name.len() <= 253
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    })
}

/// Shared streaming fan-out for bounded pod consumers. Each consumer must
/// bound its own result size because completed results wait for ordered admission.
type IndexedPodResults<T> = (usize, BTreeMap<usize, std::result::Result<T, PodFailure>>);

async fn scan_pod_results<T: Send + 'static>(
    http: &RadarHttp,
    cfg: &ServiceEndpoint,
    namespace: &str,
    names: &[String],
    tail: u32,
    deadlines: (Instant, Duration),
    consume: impl Fn(&str, &str, Instant) -> std::result::Result<T, PodFailure> + Clone + Send + 'static,
) -> IndexedPodResults<T> {
    let (deadline, request_budget) = deadlines;
    let mut attempted = 0;
    let mut tasks = JoinSet::new();
    let mut task_indexes = HashMap::new();
    let mut completed = BTreeMap::new();
    loop {
        while tasks.len() < MAX_CONCURRENT_PODS
            && attempted < names.len()
            && Instant::now() < deadline
        {
            let index = attempted;
            let name = names[index].clone();
            let http = http.clone();
            let cfg = cfg.clone();
            let namespace = namespace.to_owned();
            let consume = consume.clone();
            let request_deadline = deadline.min(Instant::now() + request_budget);
            let handle = tasks.spawn(async move {
                let result = timeout_at(request_deadline, async {
                    let client = OpenShiftClient::new(&http, &cfg)?;
                    client
                        .pod_logs_timestamped(&name, Some(&namespace), tail)
                        .await
                })
                .await;
                match result {
                    Ok(Ok(text)) => consume(&name, &text, request_deadline),
                    Ok(Err(err)) => Err(PodFailure::new(
                        if err.downcast_ref::<BoundedBodyError>().is_some() {
                            "pod_log_limit"
                        } else {
                            "pod_read_error"
                        },
                        err.to_string(),
                    )),
                    Err(_) => Err(PodFailure::new(
                        "pod_timeout",
                        "Pod log isteği zaman sınırını aştı",
                    )),
                }
            });
            task_indexes.insert(handle.id(), index);
            attempted += 1;
        }
        let Some(joined) = tasks.join_next_with_id().await else {
            break;
        };
        match joined {
            Ok((task_id, result)) => {
                if let Some(index) = task_indexes.remove(&task_id) {
                    completed.insert(index, result);
                }
            }
            Err(err) => {
                if let Some(index) = task_indexes.remove(&err.id()) {
                    completed.insert(
                        index,
                        Err(PodFailure::new(
                            "pod_task_failed",
                            "Pod log görevi tamamlanamadı",
                        )),
                    );
                }
            }
        }
    }
    (attempted, completed)
}

/// Existing exceptions command scans all prefix-matching pods (including
/// non-Running pods). Keep that selection and group semantics while bounding
/// inventory, log fetches, retained exception lines and deadline.
pub async fn pod_exceptions(
    http: &RadarHttp,
    cfg: &ServiceEndpoint,
    namespace: Option<&str>,
    services: &[String],
    tail: u32,
    grep: Option<&str>,
) -> Result<(Value, crate::exceptions::Grouper)> {
    let deadline = Instant::now() + POD_LIMITS.scan;
    let client = OpenShiftClient::new(http, cfg)?;
    let namespace = client.resolve_namespace(namespace).to_owned();
    let pods = timeout_at(deadline, client.list_pods_for_trace(&namespace))
        .await
        .map_err(|_| anyhow::anyhow!("OpenShift pod listesi zaman sınırını aştı"))??;
    let items = pods["items"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("OpenShift pod listesi geçersiz"))?;
    let mut partial = inventory_partial_reasons(&pods);
    let mut selected = BTreeMap::<String, String>::new();
    for pod in items {
        let Some(name) = valid_pod_name(pod) else {
            partial.insert("pod_list_entry_invalid");
            continue;
        };
        let Some(svc) = services.iter().find(|s| name.starts_with(s.as_str())) else {
            continue;
        };
        if selected.insert(name.to_owned(), svc.clone()).is_some() {
            partial.insert("duplicate_pod_name");
        }
    }
    let candidate_count = selected.len();
    let truncated = candidate_count > MAX_PODS;
    if truncated {
        partial.insert("pod_limit");
    }
    let names: Vec<_> = selected.keys().take(MAX_PODS).cloned().collect();
    let grep_owned = grep.map(str::to_lowercase).filter(|g| !g.trim().is_empty());
    let service_names = std::sync::Arc::new(
        selected
            .into_iter()
            .take(MAX_PODS)
            .collect::<BTreeMap<_, _>>(),
    );
    let (attempted, mut completed) = scan_pod_results(
        http,
        cfg,
        &namespace,
        &names,
        tail,
        (deadline, POD_LIMITS.request),
        move |pod, text, deadline| {
            exception_groups(&service_names[pod], text, grep_owned.as_deref(), deadline)
        },
    )
    .await;
    let mut grouper = crate::exceptions::Grouper::new(grep);
    let mut succeeded = 0;
    let mut accepted_lines = 0;
    let mut accepted_bytes = 0;
    let mut failed = Vec::new();
    for (index, pod) in names.iter().enumerate() {
        let attempted_pod = index < attempted;
        let result = if attempted_pod {
            completed.remove(&index).unwrap_or_else(|| {
                Err(PodFailure::new(
                    "pod_task_failed",
                    "Pod log sonucu alınamadı",
                ))
            })
        } else {
            Err(PodFailure::new(
                "trace_deadline",
                "Pod tarama zaman bütçesi doldu; istek gönderilmedi",
            ))
        };
        let result = result.and_then(|(groups, lines, bytes)| {
            if lines > MAX_POD_MATCHES.saturating_sub(accepted_lines)
                || bytes > MAX_POD_EVENT_BYTES.saturating_sub(accepted_bytes)
            {
                return Err(PodFailure::new(
                    "exception_match_limit",
                    "Exception kayıtları toplam sınırı aştı; pod filtresini daraltın",
                ));
            }
            Ok((groups, lines, bytes))
        });
        match result {
            Ok((groups, lines, bytes)) => {
                succeeded += 1;
                accepted_lines += lines;
                accepted_bytes += bytes;
                grouper.merge_from(groups);
            }
            Err(failure) => {
                partial.insert(failure.reason);
                failed.push(json!({"pod":pod, "error":failure.message, "reason":failure.reason, "attempted":attempted_pod}));
            }
        }
    }
    Ok((
        json!({
            "namespace":namespace, "pods_scanned":attempted, "pods_attempted":attempted,
            "pods_selected":names.len(), "pods_succeeded":succeeded, "pods_unattempted":names.len()-attempted,
            "pods_candidates":candidate_count, "truncated":truncated, "complete":partial.is_empty(),
            "partial_reasons":partial, "failed_pods":failed,
        }),
        grouper,
    ))
}

/// Group only complete matching exception lines, capped before admitting.
fn exception_groups(
    source: &str,
    text: &str,
    grep: Option<&str>,
    deadline: Instant,
) -> std::result::Result<(crate::exceptions::Grouper, usize, usize), PodFailure> {
    let mut groups = crate::exceptions::Grouper::new(None);
    let mut lines = 0;
    let mut bytes: usize = 0;
    for line in text.lines() {
        if Instant::now() >= deadline {
            return Err(PodFailure::new(
                "pod_timeout",
                "Pod log eşleşme süresi sınırı aşıldı",
            ));
        }
        let (ts, rest) = match line.split_once(' ') {
            Some((t, r)) if t.len() >= 20 && t.as_bytes()[4] == b'-' && t.contains('T') => {
                (Some(t), r)
            }
            _ => (None, line),
        };
        if grep.is_some_and(|g| !rest.to_lowercase().contains(g)) {
            continue;
        }
        let Some((class, msg)) = crate::exceptions::find_exception(rest) else {
            continue;
        };
        bytes = bytes.saturating_add(line.len());
        if lines >= MAX_MATCHES_PER_POD || bytes > MAX_EVENT_BYTES_PER_POD {
            return Err(PodFailure::new(
                "pod_match_limit",
                "Pod exception kayıtları sınırı aştı; tail değerini azaltın",
            ));
        }
        groups.add_parsed(source, ts, class, msg);
        lines += 1;
    }
    if Instant::now() >= deadline {
        return Err(PodFailure::new(
            "pod_timeout",
            "Pod log eşleşme süresi sınırı aşıldı",
        ));
    }
    Ok((groups, lines, bytes))
}

/// `timestamps=true` ile gelen satırlardan id'yi içerenleri ayırır.
/// Borrowed slices only; the caller caps serialized events before admitting them.
fn matching_lines<'a>(text: &'a str, id: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    text.lines()
        .filter(move |line| line.contains(id))
        .map(|line| match line.split_once(' ') {
            Some((ts, rest)) if ts.len() >= 20 && ts.as_bytes()[4] == b'-' => (ts, rest),
            _ => ("", line),
        })
}

fn matching_events(pod: &str, text: &str, id: &str, deadline: Option<Instant>) -> PodScanResult {
    let timed_out = || deadline.is_some_and(|d| Instant::now() >= d);
    let timeout = || PodFailure::new("pod_timeout", "Pod log eşleşme süresi sınırı aşıldı");
    let limit = || {
        PodFailure::new(
            "pod_match_limit",
            "Pod eşleşme/bayt sınırı aşıldı; tail değerini azaltın",
        )
    };
    let mut events = Vec::new();
    let mut encoded_bytes = 0;
    for (timestamp, message) in matching_lines(text, id) {
        if timed_out() {
            return Err(timeout());
        }
        if events.len() >= MAX_MATCHES_PER_POD
            || timestamp.len().saturating_add(message.len()) > MAX_EVENT_BYTES_PER_POD
        {
            return Err(limit());
        }
        let event =
            json!({"timestamp": timestamp, "origin": "pod", "source": pod, "message": message});
        let size = serde_json::to_vec(&event)
            .map_err(|_| PodFailure::new("pod_task_failed", "Pod eşleşmesi kodlanamadı"))?
            .len()
            + 1;
        if size > MAX_EVENT_BYTES_PER_POD.saturating_sub(encoded_bytes) {
            return Err(limit());
        }
        encoded_bytes += size;
        events.push(event);
    }
    // Also check a large no-match scan or the final JSON event encoding.
    if timed_out() {
        return Err(timeout());
    }
    Ok(PodMatches {
        events,
        encoded_bytes,
    })
}

/// Zaman damgasını milisaniyeye kadar `YYYY-MM-DDTHH:MM:SS.mmmZ` biçimine getirir (sıralama anahtarı).
fn sort_key(timestamp: &str) -> String {
    let ts = timestamp.trim().replace(' ', "T");
    if ts.len() < 19 {
        return ts;
    }
    let Some((base, rest)) = ts.get(..19).zip(ts.get(19..)) else {
        return ts;
    };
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

    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    fn fixture_options() -> TraceOptions {
        TraceOptions {
            id: "id-42".into(),
            namespace: None,
            pod_filter: None,
            range_seconds: 600,
            limit: 50,
            tail: 2000,
            skip_pods: false,
            graylog_environment: None,
            cluster: None,
        }
    }
    fn fixture_cfg(url: &str) -> ServiceEndpoint {
        serde_json::from_value(json!({
            "url": url,
            "token": "synthetic-token",
            "default_namespace": "fixture"
        }))
        .unwrap()
    }
    fn fixture_http() -> RadarHttp {
        RadarHttp::new(&crate::config::NetworkConfig {
            accept_invalid_certs: false,
            timeout_seconds: 5,
            bypass_proxy: true,
        })
        .unwrap()
    }
    fn pod_list(names: &[&str]) -> String {
        json!({"items": names.iter().map(|name| json!({
            "metadata": {"name": name},
            "status": {"phase": "Running"}
        })).collect::<Vec<_>>()})
        .to_string()
    }

    /// Concurrent synthetic HTTP fixture, observing connection cancellation
    /// before releasing the active-request counter.
    async fn trace_fixture(
        names: Vec<String>,
    ) -> (
        String,
        Arc<AtomicUsize>,
        Arc<Mutex<Vec<String>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let list = pod_list(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let (peak_out, calls_out) = (peak.clone(), calls.clone());
        let server = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (socket, _) = accepted.unwrap();
                        let active = active.clone();
                        let peak = peak.clone();
                        let calls = calls.clone();
                        let list = list.clone();
                        connections.spawn(async move {
                            let (reader, mut writer) = socket.into_split();
                            let mut reader = BufReader::new(reader);
                            let mut request = String::new();
                            reader.read_line(&mut request).await.unwrap();
                            let path = request.split_whitespace().nth(1).unwrap().split('?').next().unwrap();
                            let mut authorized = false;
                            loop {
                                let mut line = String::new();
                                if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                                    break;
                                }
                                authorized |= line.trim().eq_ignore_ascii_case("authorization: Bearer synthetic-token");
                            }
                            assert!(authorized);
                            if path.ends_with("/pods") {
                                let raw = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}", list.len());
                                writer.write_all(raw.as_bytes()).await.unwrap();
                                return;
                            }
                            assert!(path.ends_with("/log"));
                            let name = path.trim_end_matches("/log").rsplit('/').next().unwrap();
                            calls.lock().unwrap().push(name.to_owned());
                            let n = active.fetch_add(1, Ordering::SeqCst)+1;
                            peak.fetch_max(n, Ordering::SeqCst);
                            struct Release(Arc<AtomicUsize>);
                            impl Drop for Release {
                                fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); }
                            }
                            let _guard = Release(active);
                            let delay = if name.ends_with("late") {
                                Duration::from_secs(3)
                            } else if name.ends_with("slow") {
                                Duration::from_millis(100)
                            } else {
                                Duration::from_millis(20)
                            };
                            let mut byte = [0u8; 1];
                            tokio::select! {
                                _ = tokio::time::sleep(delay) => {},
                                read = reader.read(&mut byte) => { assert!(read.unwrap_or(0)==0); return; }
                            }
                            let (status, body, length) = if name.ends_with("forbidden") {
                                ("403 Forbidden", "private-error-fixture".to_owned(), 999999999)
                            } else if name.ends_with("oversized") {
                                ("200 OK", String::new(), 4 * 1024 * 1024 + 1)
                            } else {
                                let body = format!("2026-12-15T07:00:01.000Z id-42 {name} matched\nother line\n");
                                let length = body.len();
                                ("200 OK", body, length)
                            };
                            let raw = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}");
                            let _ = writer.write_all(raw.as_bytes()).await;
                        });
                    }
                    Some(joined) = connections.join_next(), if !connections.is_empty() => {
                        joined.unwrap();
                    }
                }
            }
        });
        (url, peak_out, calls_out, server)
    }

    #[tokio::test]
    async fn actual_http_trace_caps_concurrency_and_reports_failed_late_and_oversize() {
        let names = [
            "pod-05-fast",
            "pod-03-late",
            "pod-01-fast",
            "pod-02-forbidden",
            "pod-04-oversized",
            "pod-00-slow",
        ]
        .map(str::to_owned)
        .to_vec();
        let (url, peak, calls, server) = trace_fixture(names).await;
        let started = Instant::now();
        let (summary, events) = pod_events_with_limits(
            &fixture_http(),
            fixture_cfg(&url),
            "id-42",
            &fixture_options(),
            PodScanLimits {
                scan: Duration::from_secs(5),
                request: Duration::from_millis(500),
            },
        )
        .await
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(4));
        assert!(
            (2..=MAX_CONCURRENT_PODS).contains(&peak.load(Ordering::SeqCst)),
            "observed peak {}",
            peak.load(Ordering::SeqCst)
        );
        assert_eq!(calls.lock().unwrap().len(), 6);
        assert_eq!(summary["pods_attempted"], 6);
        assert_eq!(summary["pods_succeeded"], 3);
        assert_eq!(summary["complete"], false);
        assert_eq!(summary["truncated"], false);
        assert_eq!(
            summary["matched_pods"],
            json!(["pod-00-slow", "pod-01-fast", "pod-05-fast"])
        );
        assert_eq!(
            events
                .iter()
                .map(|v| v["source"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["pod-00-slow", "pod-01-fast", "pod-05-fast"]
        );
        let failed = summary["failed_pods"].as_array().unwrap();
        assert_eq!(failed.len(), 3);
        assert_eq!(failed[0]["pod"], "pod-02-forbidden");
        assert!(failed[0]["error"].as_str().unwrap().contains("403"));
        assert_eq!(failed[1]["reason"], "pod_timeout");
        assert_eq!(failed[2]["pod"], "pod-04-oversized");
        assert_eq!(failed[2]["reason"], "pod_log_limit");
        assert!(failed[2]["error"]
            .as_str()
            .unwrap()
            .contains("bayt sınırını aştı"));
        assert!(!summary.to_string().contains("private-error-fixture"));
        server.abort();
        let _ = server.await;
    }

    #[tokio::test]
    async fn a_slow_first_pod_does_not_block_refill_before_total_deadline() {
        // The old batch barrier waits for pod-00 until the total deadline;
        // now the other slots visit every remaining fast pod before that.
        let names = std::iter::once("pod-00-late".to_owned())
            .chain((1..10).map(|i| format!("pod-{i:02}-fast")))
            .collect();
        let (url, peak, calls, server) = trace_fixture(names).await;
        let (summary, events) = pod_events_with_limits(
            &fixture_http(),
            fixture_cfg(&url),
            "id-42",
            &fixture_options(),
            PodScanLimits {
                scan: Duration::from_millis(900),
                request: Duration::from_secs(2),
            },
        )
        .await
        .unwrap();
        assert_eq!(summary["pods_attempted"], 10);
        assert_eq!(summary["pods_succeeded"], 9);
        assert_eq!(summary["pods_unattempted"], 0);
        assert_eq!(summary["failed_pods"][0]["reason"], "pod_timeout");
        assert_eq!(
            events
                .iter()
                .map(|e| e["source"].as_str().unwrap())
                .collect::<Vec<_>>(),
            (1..10)
                .map(|i| format!("pod-{i:02}-fast"))
                .collect::<Vec<_>>()
        );
        assert_eq!(calls.lock().unwrap().len(), 10);
        assert!(peak.load(Ordering::SeqCst) <= MAX_CONCURRENT_PODS);
        server.abort();
        let _ = server.await;
    }

    #[test]
    fn exception_groups_match_legacy_and_reject_whole_oversize_pod() {
        let log = "2026-12-15T07:00:01.000Z java.lang.IllegalStateException: güzel 42\n2026-12-15T07:00:02.000Z java.lang.IllegalStateException: güzel 43\nother line";
        let mut legacy = crate::exceptions::Grouper::new(Some("GÜZEL"));
        legacy.add_log_text("service", log);
        let (group, lines, _) = exception_groups(
            "service",
            log,
            Some("güzel"),
            Instant::now() + Duration::from_secs(1),
        )
        .ok()
        .unwrap();
        assert_eq!(lines, 2);
        assert_eq!(group.to_json(20), legacy.to_json(20));
        let (g1, _, _) = exception_groups("a", log, None, Instant::now() + Duration::from_secs(1))
            .ok()
            .unwrap();
        let (g2, _, _) = exception_groups("b", log, None, Instant::now() + Duration::from_secs(1))
            .ok()
            .unwrap();
        let mut sequential = crate::exceptions::Grouper::new(None);
        sequential.add_log_text("a", log);
        sequential.add_log_text("b", log);
        let mut combined = g1;
        combined.merge_from(g2);
        assert_eq!(combined.to_json(20), sequential.to_json(20));
        let large = "IllegalStateException: a\n".repeat(MAX_MATCHES_PER_POD + 1);
        assert_eq!(
            exception_groups(
                "service",
                &large,
                None,
                Instant::now() + Duration::from_secs(5)
            )
            .err()
            .unwrap()
            .reason,
            "pod_match_limit"
        );
        assert_eq!(
            exception_groups("service", log, None, Instant::now())
                .err()
                .unwrap()
                .reason,
            "pod_timeout"
        );
    }

    #[tokio::test]
    async fn total_deadline_marks_unattempted_pods_explicitly() {
        let names = (0..6).map(|i| format!("pod-{i}-late")).collect();
        let (url, _peak, calls, server) = trace_fixture(names).await;
        let started = Instant::now();
        let (summary, events) = pod_events_with_limits(
            &fixture_http(),
            fixture_cfg(&url),
            "id-42",
            &fixture_options(),
            PodScanLimits {
                scan: Duration::from_millis(750),
                request: Duration::from_secs(2),
            },
        )
        .await
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(summary["pods_selected"], 6);
        assert_eq!(summary["pods_attempted"], 4);
        assert_eq!(calls.lock().unwrap().len(), 4);
        assert_eq!(summary["pods_unattempted"], 2);
        assert_eq!(summary["pods_succeeded"], 0);
        assert_eq!(summary["matches"], 0);
        assert!(!summary["complete"].as_bool().unwrap());
        let failed = summary["failed_pods"].as_array().unwrap();
        assert_eq!(failed.len(), 6);
        assert_eq!(failed[4]["attempted"], false);
        assert_eq!(failed[4]["reason"], "trace_deadline");
        assert_eq!(failed[5]["reason"], "trace_deadline");
        assert!(events.is_empty());
        server.abort();
        let _ = server.await;
    }

    #[tokio::test]
    async fn max_pods_and_total_match_budget_keep_exact_deterministic_partial_rows() {
        for (count, body, expected_success, reason) in [
            (45, "id-42\n".to_owned(), MAX_PODS, "pod_limit"),
            (
                6,
                "id-42\n".repeat(MAX_MATCHES_PER_POD),
                5,
                "trace_match_limit",
            ),
        ] {
            let names = (0..count)
                .rev()
                .map(|i| format!("pod-{i:02}"))
                .collect::<Vec<_>>();
            let list = pod_list(&names.iter().map(String::as_str).collect::<Vec<_>>());
            let recorded = Arc::new(Mutex::new(Vec::new()));
            let calls = recorded.clone();
            let http = RadarHttp::with_mock(Arc::new(move |request| {
                if request.url().path().ends_with("/pods") {
                    (200, list.clone())
                } else {
                    calls.lock().unwrap().push(request.url().path().to_owned());
                    (200, body.clone())
                }
            }));
            let (summary, events) = pod_events(
                &http,
                fixture_cfg("https://fixture.invalid"),
                "id-42",
                &fixture_options(),
            )
            .await
            .unwrap();
            assert_eq!(summary["pods_selected"], count.min(MAX_PODS));
            assert_eq!(recorded.lock().unwrap().len(), count.min(MAX_PODS));
            assert_eq!(summary["pods_succeeded"], expected_success);
            assert_eq!(summary["complete"], false);
            assert!(summary["partial_reasons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r == reason));
            assert_eq!(events.first().unwrap()["source"], "pod-00");
            if count == 45 {
                assert_eq!(summary["truncated"], true);
                assert_eq!(events.last().unwrap()["source"], "pod-39");
            } else {
                assert_eq!(summary["truncated"], false);
                assert_eq!(events.len(), MAX_POD_MATCHES);
                assert_eq!(events.last().unwrap()["source"], "pod-04");
                assert_eq!(summary["failed_pods"][0]["pod"], "pod-05");
            }
        }
    }

    #[tokio::test]
    async fn bounded_trace_list_refuses_errors_and_marks_incomplete_inventory() {
        for (code, body) in [
            (403, "private-list-error".to_owned()),
            (200, "x".repeat(8 * 1024 * 1024 + 1)),
        ] {
            let http = RadarHttp::with_mock(Arc::new(move |req| {
                assert!(req.url().path().ends_with("/pods"));
                (code, body.clone())
            }));
            let err = pod_events(
                &http,
                fixture_cfg("https://fixture.invalid"),
                "id-42",
                &fixture_options(),
            )
            .await
            .unwrap_err();
            if code == 403 {
                assert!(err.to_string().contains("403"));
                assert!(!err.to_string().contains("private-list-error"));
            } else {
                assert!(err.downcast_ref::<BoundedBodyError>().is_some());
            }
        }
        let http = RadarHttp::with_mock(Arc::new(|req| {
            if req.url().path().ends_with("/pods") {
                (
                    200,
                    json!({"metadata":{"continue":"opaque-token-fixture"},"items":[
                        {"metadata":{"name":"pod-ok"},"status":{"phase":"Running"}},
                        {"metadata":{"name":"pod-ok"},"status":{"phase":"Running"}},
                        {"metadata":{"name":"bad/no"},"status":{"phase":"Running"}},
                        {"metadata":{"name":"unknown-phase"}}
                    ]})
                    .to_string(),
                )
            } else {
                assert!(req.url().path().ends_with("/pod-ok/log"));
                (200, "id-42 match".into())
            }
        }));
        let (summary, events) = pod_events(
            &http,
            fixture_cfg("https://fixture.invalid"),
            "id-42",
            &fixture_options(),
        )
        .await
        .unwrap();
        assert_eq!(summary["pods_selected"], 1);
        assert_eq!(summary["pods_succeeded"], 1);
        assert_eq!(summary["complete"], false);
        assert_eq!(
            summary["partial_reasons"],
            json!([
                "duplicate_pod_name",
                "pod_list_entry_invalid",
                "pod_list_partial"
            ])
        );
        assert_eq!(events.len(), 1);
        assert!(!summary.to_string().contains("opaque-token-fixture"));
    }

    #[test]
    fn per_pod_match_and_serialized_byte_limits_reject_whole_result() {
        assert!(matches!(
            matching_events("pod", "no matching line", "id-42", Some(Instant::now())),
            Err(PodFailure {
                reason: "pod_timeout",
                ..
            })
        ));
        let too_many = "id-42\n".repeat(MAX_MATCHES_PER_POD + 1);
        let result = matching_events("pod", &too_many, "id-42", None);
        assert!(matches!(
            result,
            Err(PodFailure {
                reason: "pod_match_limit",
                ..
            })
        ));
        // Even a raw body under the log-byte bound expands when JSON escaped.
        let too_large = format!("id-42 {}", "\"".repeat(MAX_EVENT_BYTES_PER_POD / 2));
        let result = matching_events("pod", &too_large, "id-42", None);
        assert!(matches!(
            result,
            Err(PodFailure {
                reason: "pod_match_limit",
                ..
            })
        ));
        assert_eq!(
            matching_events("pod", "id-42 good\n", "id-42", None)
                .ok()
                .unwrap()
                .events
                .len(),
            1
        );
    }

    #[test]
    fn malformed_unicode_timestamps_cannot_panic_timeline_merge() {
        let event =
            json!({"timestamp":"2026-12-15T07:00:1éZ","source":"fixture","message":"id-42"});
        assert_eq!(
            merge_timeline(vec![event.clone(), event.clone()])[0]["repeat"],
            2
        );
    }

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
        let lines: Vec<_> = matching_lines(text, "id-42").collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].0, "2026-12-15T07:00:02.000000000Z");
        assert_eq!(lines[0].1, "ERROR id-42 failed");
        assert_eq!(lines[1].0, "");
    }
}
