//! Trace search: finds every log of a transaction in Graylog (through radar),
//! groups them by the configured transaction field and counts log types for
//! the filter chips. Field names come from `[trace]`, never from code.

use crate::config::TraceConfig;
use crate::radar_bridge::{RadarBridge, ReadRequest};
use anyhow::{Result, bail};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};

/// Default colours for log types that have none configured.
const PALETTE: [&str; 8] = [
    "#0969da", "#8250df", "#1a7f37", "#bf8700", "#cf222e", "#0a7ea4", "#bc4c00", "#57606a",
];
const STREAM_PARALLELISM: usize = 4;
/// Upper bound on streams searched one by one in a single request.
pub const MAX_STREAMS: usize = 200;
/// Longest relative range a trace search may cover (60 days).
pub const MAX_RANGE_SECONDS: u32 = 60 * 86400;

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct SearchRequest {
    pub value: String,
    /// A configured search field; empty ("All") searches every field: a single
    /// word (an id) is sent quoted, anything else as a raw Graylog query.
    pub field: String,
    /// A configured environment name; empty uses radar's default Graylog.
    pub environment: String,
    /// Stream ids to search; empty searches all streams.
    pub streams: Vec<String>,
    pub range_seconds: Option<u32>,
}

#[derive(Debug, Serialize, Clone)]
pub struct TraceLog {
    pub id: String,
    pub timestamp: String,
    pub group: String,
    pub log_type: String,
    pub message: String,
    pub summary: String,
    pub source: String,
    pub level: Value,
    pub error: bool,
    pub chunk: Option<i64>,
    pub chunk_key: String,
    pub fields: Map<String, Value>,
}

#[derive(Debug, Serialize)]
pub struct Group {
    pub id: String,
    pub complete: bool,
    pub error: bool,
    pub first: String,
    pub last: String,
    pub logs: Vec<TraceLog>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct TypeCount {
    pub value: String,
    pub label: String,
    pub color: String,
    pub direction: String,
    pub count: usize,
}

#[derive(Debug, Serialize)]
pub struct SearchResult {
    pub query: String,
    pub environment: String,
    pub range_seconds: u32,
    pub total: usize,
    /// A stream returned as many messages as the limit; older logs may be missing.
    pub truncated: bool,
    pub groups: Vec<Group>,
    pub types: Vec<TypeCount>,
    pub warnings: Vec<String>,
}

/// A Graylog field name.
pub fn valid_field(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'@' | b'-'))
        && !name.starts_with('-')
}

/// An environment name or stream id passed to radar as an argument.
pub fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// True when an "All" search value is a single word with no Graylog query
/// syntax (field, quote, wildcard, grouping, fuzzy, boost or escape), e.g. a
/// UUID. Graylog splits an unquoted UUID at its hyphens and matches any of the
/// pieces, so such a value is searched as an exact phrase instead.
fn is_plain_word(value: &str) -> bool {
    !value.chars().any(|c| {
        c.is_whitespace()
            || matches!(
                c,
                ':' | '"' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '~' | '^' | '\\'
            )
    })
}

/// Builds the Graylog query: `field:"value"` for a configured field. With no
/// field ("All"), a single word is sent quoted (`"value"`) so only that exact
/// value matches; anything else is sent as the raw Graylog query.
pub fn build_query(cfg: &TraceConfig, field: &str, value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 2000 || value.contains(['\n', '\r']) {
        bail!("Aranacak değer tek satır olmalı (en fazla 2000 karakter)");
    }
    if field.is_empty() {
        if is_plain_word(value) {
            return Ok(format!("\"{value}\""));
        }
        return Ok(value.to_string());
    }
    if !cfg.search_fields.iter().any(|f| f.field == field) {
        bail!("Arama alanı ayarlarda yok: {field}");
    }
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("{field}:\"{escaped}\""))
}

fn text(fields: &Map<String, Value>, name: &str) -> Option<String> {
    match fields.get(name)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn first_text(fields: &Map<String, Value>, names: &[String]) -> Option<String> {
    names.iter().find_map(|n| text(fields, n))
}

fn is_error_level(level: &Value) -> bool {
    match level {
        // Syslog levels: 0 emergency ... 3 error, 4 warning, 6 info.
        Value::Number(n) => n.as_i64().is_some_and(|l| l <= 3),
        Value::String(s) => {
            let s = s.to_ascii_uppercase();
            s == "ERROR" || s == "FATAL" || s.parse::<i64>().is_ok_and(|l| l <= 3)
        }
        _ => false,
    }
}

/// Turns radar's Graylog messages into trace logs. `fallback_group` is used
/// when none of the `group_by` fields is present (usually the searched value).
pub fn normalize(cfg: &TraceConfig, messages: &[Value], fallback_group: &str) -> Vec<TraceLog> {
    messages
        .iter()
        .filter_map(|entry| entry.get("message").unwrap_or(entry).as_object())
        .map(|fields| {
            let log_type = text(fields, &cfg.type_field).unwrap_or_else(|| "info".into());
            let level = fields.get("level").cloned().unwrap_or(Value::Null);
            let error = cfg.error_types.contains(&log_type) || is_error_level(&level);
            let chunk = if cfg.chunk_field.is_empty() {
                None
            } else {
                text(fields, &cfg.chunk_field).and_then(|c| c.parse().ok())
            };
            let chunk_key = cfg
                .chunk_key
                .iter()
                .map(|k| text(fields, k).unwrap_or_default())
                .collect::<Vec<_>>()
                .join("|");
            TraceLog {
                id: text(fields, "_id").unwrap_or_default(),
                timestamp: text(fields, "timestamp").unwrap_or_default(),
                group: first_text(fields, &cfg.group_by).unwrap_or_else(|| fallback_group.into()),
                message: first_text(fields, &cfg.message_fields).unwrap_or_default(),
                summary: first_text(fields, &cfg.summary_fields)
                    .map(|s| s.chars().take(200).collect())
                    .unwrap_or_default(),
                source: text(fields, "source").unwrap_or_default(),
                log_type,
                level,
                error,
                chunk,
                chunk_key,
                fields: fields.clone(),
            }
        })
        .collect()
}

/// Groups logs into transactions: inside a group by configured type order,
/// then time; groups by their first log's time.
pub fn group(cfg: &TraceConfig, logs: Vec<TraceLog>) -> Vec<Group> {
    let order = |t: &str| {
        cfg.types
            .iter()
            .position(|k| k.value == t)
            .unwrap_or(usize::MAX)
    };
    let mut map: BTreeMap<String, Vec<TraceLog>> = BTreeMap::new();
    for log in logs {
        map.entry(log.group.clone()).or_default().push(log);
    }
    let mut groups: Vec<Group> = map
        .into_iter()
        .map(|(id, mut logs)| {
            let first = logs
                .iter()
                .map(|l| l.timestamp.clone())
                .min()
                .unwrap_or_default();
            let last = logs
                .iter()
                .map(|l| l.timestamp.clone())
                .max()
                .unwrap_or_default();
            logs.sort_by(|a, b| {
                order(&a.log_type)
                    .cmp(&order(&b.log_type))
                    .then_with(|| a.timestamp.cmp(&b.timestamp))
                    .then_with(|| a.chunk.cmp(&b.chunk))
            });
            Group {
                complete: logs
                    .iter()
                    .any(|l| cfg.complete_types.contains(&l.log_type)),
                error: logs.iter().any(|l| l.error),
                id,
                first,
                last,
                logs,
            }
        })
        .collect();
    groups.sort_by(|a, b| a.first.cmp(&b.first).then_with(|| a.id.cmp(&b.id)));
    groups
}

/// Log type counts for the chips: configured types first (in order), then
/// the rest by count.
pub fn type_counts(cfg: &TraceConfig, groups: &[Group]) -> Vec<TypeCount> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for log in groups.iter().flat_map(|g| &g.logs) {
        *counts.entry(&log.log_type).or_default() += 1;
    }
    let mut out: Vec<TypeCount> = cfg
        .types
        .iter()
        .filter_map(|t| {
            counts.remove(t.value.as_str()).map(|count| TypeCount {
                value: t.value.clone(),
                label: if t.label.is_empty() {
                    t.value.clone()
                } else {
                    t.label.clone()
                },
                color: t.color.clone(),
                direction: t.direction.clone(),
                count,
            })
        })
        .collect();
    let mut rest: Vec<(&str, usize)> = counts.into_iter().collect();
    rest.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    out.extend(rest.into_iter().map(|(value, count)| TypeCount {
        value: value.into(),
        label: value.into(),
        color: String::new(),
        direction: String::new(),
        count,
    }));
    for (i, t) in out.iter_mut().enumerate() {
        if t.color.is_empty() {
            t.color = PALETTE[i % PALETTE.len()].into();
        }
    }
    out
}

/// Runs the search on every selected stream (in parallel) and groups the result.
pub async fn search(
    bridge: &RadarBridge<'_>,
    cfg: &TraceConfig,
    request: &SearchRequest,
) -> Result<SearchResult> {
    search_inner(bridge, cfg, request, false).await
}

/// Enforce the page cap even if an upstream response exceeds its requested limit.
pub(crate) async fn search_summary(
    bridge: &RadarBridge<'_>,
    cfg: &TraceConfig,
    request: &SearchRequest,
) -> Result<SearchResult> {
    search_inner(bridge, cfg, request, true).await
}

async fn search_inner(
    bridge: &RadarBridge<'_>,
    cfg: &TraceConfig,
    request: &SearchRequest,
    strict_limit: bool,
) -> Result<SearchResult> {
    let query = build_query(cfg, &request.field, &request.value)?;
    let range_seconds = request.range_seconds.unwrap_or(cfg.range_seconds);
    if !(60..=MAX_RANGE_SECONDS).contains(&range_seconds) {
        bail!("Zaman aralığı 1 dakika ile 60 gün arasında olmalı");
    }
    let graylog_environment = if request.environment.is_empty() {
        String::new()
    } else {
        match cfg
            .environments
            .iter()
            .find(|e| e.name == request.environment)
        {
            Some(env) => env.graylog_environment.clone(),
            None => bail!("Ortam ayarlarda yok: {}", request.environment),
        }
    };
    if request.streams.len() > MAX_STREAMS || request.streams.iter().any(|s| !valid_token(s)) {
        bail!("Geçersiz stream seçimi");
    }
    // No stream picked: search every stream configured for the environment.
    // An unfiltered Graylog search needs permission on all streams, which a
    // personal token often lacks, so it is only the fallback when none is set.
    let streams: Vec<String> = if !request.streams.is_empty() {
        request.streams.clone()
    } else {
        let configured: Vec<String> = cfg
            .environments
            .iter()
            .find(|e| e.name == request.environment)
            .map(|e| e.streams.iter().map(|s| s.id.clone()).collect())
            .unwrap_or_default();
        if configured.is_empty()
            || configured.len() > MAX_STREAMS
            || configured.iter().any(|s| !valid_token(s))
        {
            vec![String::new()]
        } else {
            configured
        }
    };
    let stream_count = streams.len();
    let results = stream::iter(streams.into_iter().map(|stream_id| {
        let query = query.clone();
        let environment = graylog_environment.clone();
        async move {
            let result = bridge
                .read(ReadRequest::GraylogSearch {
                    environment: &environment,
                    query: &query,
                    range_seconds,
                    limit: cfg.limit,
                    stream_id: &stream_id,
                })
                .await;
            (stream_id, result)
        }
    }))
    .buffer_unordered(STREAM_PARALLELISM)
    .collect::<Vec<_>>()
    .await;

    let mut warnings = Vec::new();
    let mut messages = Vec::new();
    let mut truncated = false;
    let mut failures = 0;
    for (stream_id, result) in results {
        match result {
            Ok(data) => {
                let mut batch = data["messages"].as_array().cloned().unwrap_or_default();
                truncated |= batch.len() >= cfg.limit as usize;
                if strict_limit {
                    batch.truncate(cfg.limit as usize);
                }
                messages.extend(batch);
            }
            Err(err) => {
                failures += 1;
                let name = if stream_id.is_empty() {
                    "tüm stream'ler"
                } else {
                    stream_id.as_str()
                };
                warnings.push(format!("{name}: {err:#}"));
            }
        }
    }
    if failures == stream_count {
        bail!("Graylog araması başarısız: {}", warnings.join("; "));
    }
    let mut seen = HashSet::new();
    let logs: Vec<TraceLog> = normalize(cfg, &messages, request.value.trim())
        .into_iter()
        .filter(|l| l.id.is_empty() || seen.insert(l.id.clone()))
        .collect();
    if truncated {
        warnings.push(format!(
            "Sonuç {} kayıt sınırına ulaştı; daha eski loglar eksik olabilir. Aralığı daraltın.",
            cfg.limit
        ));
    }
    let total = logs.len();
    let groups = group(cfg, logs);
    let types = type_counts(cfg, &groups);
    Ok(SearchResult {
        query,
        environment: request.environment.clone(),
        range_seconds,
        total,
        truncated,
        groups,
        types,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TraceType;
    use serde_json::json;

    fn cfg() -> TraceConfig {
        TraceConfig {
            types: vec![
                TraceType {
                    value: "feRequest".into(),
                    label: "1 FE Request".into(),
                    color: "blue".into(),
                    direction: "in".into(),
                },
                TraceType {
                    value: "feResponse".into(),
                    label: "".into(),
                    color: "".into(),
                    direction: "".into(),
                },
            ],
            ..TraceConfig::default()
        }
    }

    #[test]
    fn query_quotes_configured_fields_and_rejects_unknown() {
        let c = cfg();
        assert_eq!(build_query(&c, "", " abc ").unwrap(), "\"abc\"");
        assert_eq!(
            build_query(&c, "correlationId", r#"a"b\c"#).unwrap(),
            r#"correlationId:"a\"b\\c""#
        );
        assert!(build_query(&c, "secret", "x").is_err());
        assert!(build_query(&c, "", "a\nb").is_err());
        assert!(build_query(&c, "", "  ").is_err());
    }

    #[test]
    fn all_mode_quotes_a_single_word_and_keeps_queries_raw() {
        let c = cfg();
        let uuid = "3f2b8c1e-9a4d-4e6b-8c2f-1d0e5a7b9c3d";
        assert_eq!(build_query(&c, "", uuid).unwrap(), format!("\"{uuid}\""));
        assert_eq!(
            build_query(&c, "", " TRX-42.a_b ").unwrap(),
            "\"TRX-42.a_b\""
        );
        for raw in [
            "trxId:abc",
            "\"already quoted\"",
            "abc*",
            "foo bar",
            "level:3 AND app:x",
            "(a OR b)",
            r"a\-b",
        ] {
            assert_eq!(build_query(&c, "", raw).unwrap(), raw, "{raw}");
        }
    }

    #[test]
    fn groups_by_first_present_field_and_orders_by_type() {
        let c = cfg();
        let messages = vec![
            json!({"message": {"_id": "1", "timestamp": "2026-12-15T10:00:02Z", "trxId": "T1", "logType": "feResponse", "message": "out"}}),
            json!({"message": {"_id": "2", "timestamp": "2026-12-15T10:00:01Z", "trxId": "T1", "logType": "feRequest", "full_message": "in", "message": "short"}}),
            json!({"message": {"_id": "3", "timestamp": "2026-12-15T09:00:00Z", "correlationId": "C9", "logType": "error", "chunkId": "2"}}),
            json!({"message": {"_id": "4", "timestamp": "2026-12-15T09:00:05Z", "level": 3}}),
        ];
        let logs = normalize(&c, &messages, "Q");
        assert_eq!(logs[1].message, "in");
        assert_eq!(logs[2].chunk, Some(2));
        assert_eq!(logs[3].group, "Q");
        assert_eq!(logs[3].log_type, "info");
        let groups = group(&c, logs);
        let ids: Vec<_> = groups.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["C9", "Q", "T1"]);
        let t1 = &groups[2];
        assert!(t1.complete && !t1.error);
        assert_eq!(t1.logs[0].log_type, "feRequest");
        assert!(groups[0].error && !groups[0].complete);
        assert!(groups[1].error, "syslog level 3 is an error");

        let types = type_counts(&c, &groups);
        assert_eq!(types[0].label, "1 FE Request");
        assert_eq!(types[0].color, "blue");
        assert_eq!(types[1].label, "feResponse");
        assert!(!types[1].color.is_empty());
        assert_eq!(types.len(), 4);
    }

    #[test]
    fn rejects_unsafe_names() {
        assert!(valid_field("correlationId") && valid_field("http.status"));
        assert!(!valid_field("a b") && !valid_field("-x") && !valid_field(""));
        assert!(valid_token("dev-1") && !valid_token("-dev") && !valid_token("a/b"));
    }
}
