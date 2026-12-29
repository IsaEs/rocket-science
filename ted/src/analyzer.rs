//! Graylog analyzer: scans a long time span of Graylog logs (through radar) in
//! windows, groups errors by Java exception class (or by any configured field),
//! counts distinct occurrences and keeps reports the user can work through.
//! Queries, field names and the ignore list come from `[analyzer]`, never from
//! code. ted calls no AI: the result is plain JSON an external agent can read.

use crate::config::{TraceConfig, TraceEnvironment};
use crate::radar_bridge::{RadarBridge, ReadRequest};
use crate::trace::{valid_field, valid_token};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use futures_util::{StreamExt, stream};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

const PARALLELISM: usize = 3;
const MAX_FRAMES: usize = 30;
const MAX_SAMPLES: usize = 3;
const MAX_OCCURRENCES: usize = 50;
const MAX_LISTED: usize = 20;
const MAX_FULL_MESSAGE: usize = 6000;
const MAX_REPORTS: usize = 50;
const MAX_AGENT_REPORT_BYTES: u64 = 8 * 1024 * 1024;
pub(crate) const MAX_SUMMARY_STREAMS: usize = 16;

/// A single policy for configured summary environments, shared by live summary
/// reads and provenance capture/read. Never infer an environment or all streams.
pub(crate) fn summary_eligible_environment(env: &TraceEnvironment) -> bool {
    env.mcp_summary
        && !env.name.is_empty()
        && env.name.len() <= 128
        && !env.name.chars().any(char::is_control)
        && valid_token(&env.graylog_environment)
        && !env.streams.is_empty()
        && env.streams.len() <= MAX_SUMMARY_STREAMS
        && env.streams.iter().all(|s| valid_token(&s.id))
        && env
            .streams
            .iter()
            .map(|s| &s.id)
            .collect::<HashSet<_>>()
            .len()
            == env.streams.len()
}

fn summary_scope<'a>(
    environments: &'a [TraceEnvironment],
    name: &str,
) -> Option<&'a TraceEnvironment> {
    let mut matching = environments.iter().filter(|e| e.name == name);
    let env = matching
        .next()
        .filter(|e| summary_eligible_environment(e))?;
    matching.next().is_none().then_some(env)
}

fn allowed_streams(env: &TraceEnvironment, streams: &[String]) -> bool {
    !streams.is_empty()
        && streams.len() <= MAX_SUMMARY_STREAMS
        && streams.iter().collect::<HashSet<_>>().len() == streams.len()
        && streams
            .iter()
            .all(|id| env.streams.iter().any(|s| &s.id == id))
}

pub(crate) fn valid_provenance_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

// Stream the canonical serde encoding into SHA-256, avoiding a second raw
// report-sized buffer. These are integrity/scope digests, not authentication
// signatures against a same-user process that can directly edit the file.
fn provenance_digest<T: Serialize>(data: &T) -> Result<String> {
    struct HashWriter(Sha256);
    impl Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = HashWriter(Sha256::new());
    serde_json::to_writer(&mut writer, data)?;
    Ok(format!("{:x}", writer.0.finalize()))
}

fn query_scope_digest(cfg: &AnalyzerConfig, q: &AnalyzerQuery) -> Result<String> {
    provenance_digest(&(
        "ted-analyzer-query-v1",
        &q.id,
        &q.query,
        &q.kind,
        &q.group_field,
        &cfg.message_fields,
        &cfg.url_fields,
        &cfg.ignore,
        cfg.limit,
        cfg.max_messages,
        cfg.max_requests,
        cfg.window_seconds,
        cfg.min_window_seconds,
    ))
}

fn window_digest(query: &str, from: &str, to: &str, limit: u32, stream: &str) -> Result<String> {
    provenance_digest(&("radar-graylog-window-v1", query, from, to, limit, stream))
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct CaptureEvidence {
    version: u8,
    source_id: String,
    graylog_environment: String,
    streams: Vec<String>,
    query_id: String,
    query_digest: String,
    grouped: usize,
    ignored: usize,
    requests: u32,
    partial: bool,
    warning_count: usize,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct ReportProvenance {
    capture: CaptureEvidence,
    immutable_digest: String,
}

async fn current_source(bridge: &RadarBridge<'_>, environment: &str) -> Result<String> {
    let v = bridge
        .read(ReadRequest::GraylogSourceId { environment })
        .await?;
    v["source_id"]
        .as_str()
        .filter(|s| valid_provenance_digest(s))
        .map(str::to_owned)
        .context("Configured Graylog source evidence unavailable")
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct AnalyzerConfig {
    /// Default span in days.
    pub days: u32,
    /// Messages per radar request (radar caps it at 300).
    pub limit: u32,
    /// A run stops after this many messages.
    pub max_messages: usize,
    /// A run stops after this many radar requests.
    pub max_requests: u32,
    /// Size of the first windows the span is cut into; a window that returns a
    /// full page is split in half until `min_window_seconds`.
    pub window_seconds: u32,
    pub min_window_seconds: u32,
    /// Fields tried in order for the log text (the stack trace).
    pub message_fields: Vec<String>,
    /// Fields tried in order for the request URL of a log.
    pub url_fields: Vec<String>,
    /// A group whose key or message contains one of these (case-insensitive) is dropped.
    pub ignore: Vec<String>,
    pub queries: Vec<AnalyzerQuery>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct AnalyzerQuery {
    pub id: String,
    pub label: String,
    pub query: String,
    #[serde(default)]
    pub description: String,
    /// "exception" groups by the Java exception class found in the log text;
    /// "field" groups by the value of `group_field`.
    #[serde(default = "default_kind")]
    pub kind: String,
    /// Field to group by. If a log has no such field, the log text is read as JSON
    /// and the (dotted) path is looked up there, e.g. `method` or `payload.method`.
    #[serde(default)]
    pub group_field: String,
    /// Added in the UI (editable, kept in the state dir) rather than in the settings file.
    #[serde(default)]
    pub user: bool,
}

impl AnalyzerQuery {
    pub fn validate(&self) -> Result<()> {
        if !valid_token(&self.id) {
            bail!("analyzer: query ids use letters, digits, - _ . only");
        }
        if self.label.trim().is_empty() || self.label.len() > 120 || self.description.len() > 500 {
            bail!(
                "analyzer: query {} needs a label (max 120 characters)",
                self.id
            );
        }
        if self.query.trim().is_empty()
            || self.query.len() > 4000
            || self.query.contains(['\n', '\r'])
        {
            bail!("analyzer: query {} must be one non-empty line", self.id);
        }
        match self.kind.as_str() {
            "exception" => Ok(()),
            "field" if valid_field(&self.group_field) => Ok(()),
            _ => bail!(
                "analyzer: query {} needs kind \"exception\" or kind \"field\" with a valid group_field",
                self.id
            ),
        }
    }
}

fn default_kind() -> String {
    "exception".into()
}

impl Default for AnalyzerConfig {
    fn default() -> Self {
        let strings = |items: &[&str]| items.iter().map(|s| s.to_string()).collect();
        Self {
            days: 3,
            limit: 300,
            max_messages: 6000,
            max_requests: 80,
            window_seconds: 86400,
            min_window_seconds: 60,
            message_fields: strings(&["full_message", "message"]),
            url_fields: strings(&["fullUrl", "url"]),
            ignore: Vec::new(),
            queries: vec![AnalyzerQuery {
                id: "errors".into(),
                label: "Hatalar".into(),
                query: "level:[0 TO 3]".into(),
                description: "Error seviyesi ve üstü loglar".into(),
                kind: default_kind(),
                group_field: String::new(),
                user: false,
            }],
        }
    }
}

impl AnalyzerConfig {
    pub fn validate(&self) -> Result<()> {
        if !(1..=300).contains(&self.limit)
            || !(1..=31).contains(&self.days)
            || self.max_messages == 0
            || self.max_requests == 0
        {
            bail!(
                "analyzer: days 1..31, limit 1..300, max_messages and max_requests must be positive"
            );
        }
        if self.min_window_seconds == 0 || self.window_seconds < self.min_window_seconds {
            bail!("analyzer: window_seconds must be >= min_window_seconds > 0");
        }
        if self.message_fields.is_empty()
            || self
                .message_fields
                .iter()
                .chain(&self.url_fields)
                .any(|f| !valid_field(f))
        {
            bail!("analyzer: message_fields must not be empty and fields must be valid names");
        }
        let mut ids = HashSet::new();
        for q in &self.queries {
            if !ids.insert(q.id.as_str()) {
                bail!("analyzer.queries need unique ids");
            }
            q.validate()?;
        }
        Ok(())
    }
}

// ---------- Java exception parsing ----------

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct Frame {
    pub method: String,
    pub file: Option<String>,
    pub line: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct ParsedException {
    pub class: String,
    pub message: Option<String>,
    pub frames: Vec<Frame>,
    pub caused_by: Vec<String>,
}

fn frame_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*at\s+(.+?)\((.*?)(?::(\d+))?\)\s*$").unwrap())
}

fn header_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^([A-Za-z_$][A-Za-z0-9_$]*(?:\.[A-Za-z_$][A-Za-z0-9_$]*)+)(?::\s*(.*))?$")
            .unwrap()
    })
}

/// Parses the top-level exception of a Java stack trace; `Caused by:` lines are
/// kept verbatim. `None` when the text has no exception header and stack frame.
pub fn parse_exception(text: &str) -> Option<ParsedException> {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.lines().collect();
    if !lines.iter().any(|l| frame_re().is_match(l)) {
        return None;
    }
    let (index, caps) = lines
        .iter()
        .enumerate()
        .find_map(|(i, l)| header_re().captures(l.trim()).map(|c| (i, c)))?;
    let class = caps[1].to_string();
    let mut message_parts: Vec<String> = Vec::new();
    if let Some(m) = caps
        .get(2)
        .map(|m| m.as_str().trim())
        .filter(|m| !m.is_empty())
    {
        message_parts.push(m.to_string());
    }
    for line in &lines[index + 1..] {
        let t = line.trim();
        if frame_re().is_match(line) || t.starts_with("Caused by:") {
            break;
        }
        if !t.is_empty() {
            message_parts.push(t.to_string());
        }
    }
    let mut frames = Vec::new();
    let mut caused_by = Vec::new();
    let mut in_cause = false;
    for line in &lines[index + 1..] {
        let t = line.trim();
        if t.starts_with("Caused by:") {
            in_cause = true;
            caused_by.push(t.to_string());
            continue;
        }
        if in_cause || frames.len() >= MAX_FRAMES {
            continue;
        }
        if let Some(c) = frame_re().captures(line) {
            let file = c[2].trim();
            let native = file.is_empty() || file == "Native Method" || file == "...";
            frames.push(Frame {
                method: c[1].to_string(),
                file: (!native).then(|| file.to_string()),
                line: c.get(3).map(|m| m.as_str().to_string()),
            });
        }
    }
    Some(ParsedException {
        class,
        message: (!message_parts.is_empty()).then(|| message_parts.join("\n")),
        frames,
        caused_by,
    })
}

fn volatile_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}|\d+",
        )
        .unwrap()
    })
}

/// Replaces ids and numbers with `#`, so "Duplicate key 17" and "Duplicate key 18" are one occurrence.
fn fingerprint(text: &str) -> String {
    let first_line = text.lines().next().unwrap_or("").trim();
    volatile_re().replace_all(first_line, "#").into_owned()
}

fn url_path(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    volatile_re().replace_all(path, "#").into_owned()
}

// ---------- Grouping ----------

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Sample {
    pub id: String,
    pub timestamp: String,
    pub source: String,
    pub url: Option<String>,
    pub message: Option<String>,
    pub full_message: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Occurrence {
    pub key: String,
    pub message: Option<String>,
    pub url: Option<String>,
    pub count: u32,
    pub first: String,
    pub last: String,
    pub samples: Vec<Sample>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Group {
    pub key: String,
    pub count: u32,
    pub first: String,
    pub last: String,
    /// Distinct messages, most frequent occurrence first.
    pub messages: Vec<String>,
    pub urls: Vec<String>,
    pub frames: Vec<Frame>,
    pub caused_by: Vec<String>,
    pub occurrences: Vec<Occurrence>,
    /// Count per UTC day (YYYY-MM-DD), for the trend bars.
    pub daily: BTreeMap<String, u32>,
}

#[derive(Debug, Serialize, Default)]
pub struct Analysis {
    pub scanned: usize,
    pub grouped: usize,
    pub ignored: usize,
    pub groups: Vec<Group>,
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

fn cap(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => text[..i].to_string(),
        None => text.to_string(),
    }
}

fn push_distinct(list: &mut Vec<String>, value: Option<&String>) {
    if let Some(v) = value
        && list.len() < MAX_LISTED
        && !list.contains(v)
    {
        list.push(v.clone());
    }
}

/// Reads `path` (dotted) from the JSON object inside `text` (from the first `{`).
fn json_value(text: &str, path: &str) -> Option<String> {
    let start = text.find('{')?;
    let mut de = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
    let mut value = de.next()?.ok()?;
    for part in path.split('.') {
        value = value.get_mut(part)?.take();
    }
    match value {
        Value::String(s) if !s.is_empty() => Some(s),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Groups radar's Graylog messages for one query.
pub fn analyze(cfg: &AnalyzerConfig, query: &AnalyzerQuery, messages: &[Value]) -> Analysis {
    let ignore: Vec<String> = cfg.ignore.iter().map(|s| s.to_lowercase()).collect();
    let mut analysis = Analysis::default();
    let mut groups: HashMap<String, Group> = HashMap::new();
    let mut by_occurrence: HashMap<(String, String), usize> = HashMap::new();
    for entry in messages {
        let Some(fields) = entry.get("message").unwrap_or(entry).as_object() else {
            continue;
        };
        analysis.scanned += 1;
        let full = first_text(fields, &cfg.message_fields).unwrap_or_default();
        let (key, message, frames, caused_by) = if query.kind == "field" {
            let Some(key) =
                text(fields, &query.group_field).or_else(|| json_value(&full, &query.group_field))
            else {
                continue;
            };
            let message = full.lines().next().map(|l| cap(l.trim(), 300));
            (key, message, Vec::new(), Vec::new())
        } else {
            let Some(parsed) = parse_exception(&full) else {
                continue;
            };
            (
                parsed.class,
                parsed.message,
                parsed.frames,
                parsed.caused_by,
            )
        };
        let haystack = format!("{key}\n{}", message.as_deref().unwrap_or("")).to_lowercase();
        if ignore.iter().any(|i| haystack.contains(i)) {
            analysis.ignored += 1;
            continue;
        }
        analysis.grouped += 1;
        let timestamp = text(fields, "timestamp").unwrap_or_default();
        let url = first_text(fields, &cfg.url_fields);
        let group = groups.entry(key.clone()).or_insert_with(|| Group {
            key: key.clone(),
            count: 0,
            first: timestamp.clone(),
            last: timestamp.clone(),
            messages: Vec::new(),
            urls: Vec::new(),
            frames,
            caused_by,
            occurrences: Vec::new(),
            daily: BTreeMap::new(),
        });
        group.count += 1;
        if !timestamp.is_empty() {
            if group.first.is_empty() || timestamp < group.first {
                group.first = timestamp.clone();
            }
            if timestamp > group.last {
                group.last = timestamp.clone();
            }
            *group.daily.entry(cap(&timestamp, 10)).or_default() += 1;
        }
        push_distinct(&mut group.messages, message.as_ref());
        push_distinct(&mut group.urls, url.as_ref());
        let occurrence_key = format!(
            "{}|{}",
            fingerprint(message.as_deref().unwrap_or("")),
            url.as_deref().map(url_path).unwrap_or_default()
        );
        let slot = by_occurrence
            .entry((key.clone(), occurrence_key.clone()))
            .or_insert_with(|| {
                group.occurrences.push(Occurrence {
                    key: occurrence_key.clone(),
                    message: message.clone(),
                    url: url.clone(),
                    count: 0,
                    first: timestamp.clone(),
                    last: timestamp.clone(),
                    samples: Vec::new(),
                });
                group.occurrences.len() - 1
            });
        let occurrence = &mut group.occurrences[*slot];
        occurrence.count += 1;
        if !timestamp.is_empty() {
            if occurrence.first.is_empty() || timestamp < occurrence.first {
                occurrence.first = timestamp.clone();
            }
            if timestamp > occurrence.last {
                occurrence.last = timestamp.clone();
            }
        }
        if occurrence.samples.len() < MAX_SAMPLES {
            occurrence.samples.push(Sample {
                id: text(fields, "_id").unwrap_or_default(),
                timestamp,
                source: text(fields, "source").unwrap_or_default(),
                url,
                message,
                full_message: cap(&full, MAX_FULL_MESSAGE),
            });
        }
    }
    let mut groups: Vec<Group> = groups.into_values().collect();
    for g in &mut groups {
        g.occurrences
            .sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.key.cmp(&b.key)));
        g.occurrences.truncate(MAX_OCCURRENCES);
        // The most frequent occurrence's message first.
        let mut messages: Vec<String> = Vec::new();
        for o in &g.occurrences {
            push_distinct(&mut messages, o.message.as_ref());
        }
        g.messages = messages;
    }
    groups.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.key.cmp(&b.key)));
    analysis.groups = groups;
    analysis
}

// ---------- Running a scan ----------

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct RunRequest {
    pub query_id: String,
    /// A configured environment name (`[[trace.environments]]`); empty uses radar's default.
    pub environment: String,
    /// Stream ids to scan; empty scans every stream.
    pub streams: Vec<String>,
    pub days: Option<u32>,
    /// Absolute span (UTC, `YYYY-MM-DDTHH:MM:SSZ`); overrides `days`.
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Debug, Serialize, Clone, Default)]
pub struct Progress {
    pub phase: String,
    pub requests: u32,
    pub messages: usize,
    pub windows_done: usize,
    pub windows_estimate: usize,
}

#[derive(Debug, Serialize, Clone)]
pub struct Stats {
    pub requests: u32,
    pub took_ms: u128,
    /// The run stopped at max_messages/max_requests or was cancelled.
    pub partial: bool,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct RunResult {
    pub query_id: String,
    pub query_label: String,
    pub environment: String,
    pub from: String,
    pub to: String,
    pub scanned: usize,
    pub grouped: usize,
    pub ignored: usize,
    pub groups: Vec<Group>,
    pub stats: Stats,
    pub warnings: Vec<String>,
    // Run-time provenance only; not a field a client can supply when saving.
    #[serde(skip)]
    provenance: Option<CaptureEvidence>,
}

#[derive(Clone)]
struct Window {
    from: i64,
    to: i64,
    stream: String,
}

fn iso(secs: i64) -> String {
    DateTime::<Utc>::from_timestamp(secs, 0)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%S.000Z")
        .to_string()
}

fn parse_iso(value: &str) -> Result<i64> {
    DateTime::parse_from_rfc3339(value)
        .map(|d| d.timestamp())
        .with_context(|| format!("Geçersiz tarih: {value}"))
}

/// Scans the span and groups it. `progress` is called after every batch of
/// requests; setting `cancel` stops the scan and returns what was gathered.
pub async fn run(
    bridge: &RadarBridge<'_>,
    cfg: &AnalyzerConfig,
    environments: &[TraceEnvironment],
    request: &RunRequest,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<RunResult> {
    run_inner(bridge, cfg, environments, request, cancel, progress, false).await
}

/// Summary reads enforce the message budget inside each batch instead of
/// allowing overshoot from its already-started parallel requests.
pub(crate) async fn run_summary(
    bridge: &RadarBridge<'_>,
    cfg: &AnalyzerConfig,
    environments: &[TraceEnvironment],
    request: &RunRequest,
    cancel: &AtomicBool,
) -> Result<RunResult> {
    run_inner(bridge, cfg, environments, request, cancel, &|_| {}, true).await
}

async fn run_inner(
    bridge: &RadarBridge<'_>,
    cfg: &AnalyzerConfig,
    environments: &[TraceEnvironment],
    request: &RunRequest,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
    strict_limit: bool,
) -> Result<RunResult> {
    let query = cfg
        .queries
        .iter()
        .find(|q| q.id == request.query_id)
        .with_context(|| format!("Sorgu ayarlarda yok: {}", request.query_id))?;
    let graylog_environment = if request.environment.is_empty() {
        String::new()
    } else {
        environments
            .iter()
            .find(|e| e.name == request.environment)
            .map(|e| e.graylog_environment.clone())
            .with_context(|| format!("Ortam ayarlarda yok: {}", request.environment))?
    };
    if request.streams.len() > crate::trace::MAX_STREAMS
        || request.streams.iter().any(|s| !valid_token(s))
    {
        bail!("Geçersiz stream seçimi");
    }
    let (from, to) = match (&request.from, &request.to) {
        (Some(from), Some(to)) => (parse_iso(from)?, parse_iso(to)?),
        (None, None) => {
            let days = request.days.unwrap_or(cfg.days);
            if !(1..=31).contains(&days) {
                bail!("Aralık 1 ile 31 gün arasında olmalı");
            }
            let to = Utc::now().timestamp();
            (to - i64::from(days) * 86400, to)
        }
        _ => bail!("Başlangıç ve bitiş birlikte verilmeli"),
    };
    if from >= to || to - from > 31 * 86400 {
        bail!("Zaman aralığı geçersiz (en fazla 31 gün)");
    }

    // No stream picked: scan each configured stream one by one; an unfiltered
    // search needs permission on every stream, so it is only the last resort.
    let streams: Vec<String> = if !request.streams.is_empty() {
        request.streams.clone()
    } else {
        let configured: Vec<String> = environments
            .iter()
            .find(|e| e.name == request.environment)
            .map(|e| e.streams.iter().map(|s| s.id.clone()).collect())
            .unwrap_or_default();
        if configured.is_empty()
            || configured.len() > crate::trace::MAX_STREAMS
            || configured.iter().any(|s| !valid_token(s))
        {
            vec![String::new()]
        } else {
            configured
        }
    };
    // Only a human UI/CLI detailed run in an explicitly opted-in, uniquely
    // configured scope can mint saved-report evidence. Old Radar versions
    // lack the local source-id command, so keep their legacy scan available
    // but never promote it to an agent-visible report.
    let source_id = if !strict_limit
        && summary_scope(environments, &request.environment)
            .is_some_and(|e| allowed_streams(e, &streams))
        && cfg
            .queries
            .iter()
            .filter(|q| q.id == request.query_id)
            .count()
            == 1
    {
        current_source(bridge, &graylog_environment).await.ok()
    } else {
        None
    };
    let provenance_requested = source_id.is_some();
    let mut provenance_intact = provenance_requested;
    let started = std::time::Instant::now();
    // Newest window is pushed last, so it is searched first.
    let mut stack: Vec<Window> = Vec::new();
    for stream_id in &streams {
        let mut start = from;
        while start < to {
            let end = (start + i64::from(cfg.window_seconds)).min(to);
            stack.push(Window {
                from: start,
                to: end,
                stream: stream_id.clone(),
            });
            start = end;
        }
    }
    let mut done = 0usize;
    let mut requests = 0u32;
    let mut messages: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut failures = 0u32;
    let mut reason = String::new();
    'scan: while !stack.is_empty() {
        if cancel.load(Ordering::Relaxed) {
            reason = "İptal edildi".into();
            break;
        }
        if messages.len() >= cfg.max_messages {
            reason = format!("{} mesaj sınırına ulaşıldı", cfg.max_messages);
            break;
        }
        if requests >= cfg.max_requests {
            reason = format!("{} istek sınırına ulaşıldı", cfg.max_requests);
            break;
        }
        let room = (cfg.max_requests - requests) as usize;
        let batch: Vec<Window> = (0..PARALLELISM.min(room))
            .filter_map(|_| stack.pop())
            .collect();
        requests += batch.len() as u32;
        let results = stream::iter(batch.into_iter().map(|w| {
            let environment = graylog_environment.clone();
            let query_text = query.query.clone();
            async move {
                let (a, b) = (iso(w.from), iso(w.to));
                let result = bridge
                    .read(ReadRequest::GraylogSearchAbsolute {
                        environment: &environment,
                        query: &query_text,
                        from: &a,
                        to: &b,
                        limit: cfg.limit,
                        stream_id: &w.stream,
                        provenance: provenance_requested,
                    })
                    .await;
                (w, result)
            }
        }))
        .buffer_unordered(PARALLELISM)
        .collect::<Vec<_>>()
        .await;
        for (w, result) in results {
            done += 1;
            match result {
                Ok(data) => {
                    if let Some(source) = source_id.as_deref() {
                        let expected = window_digest(
                            &query.query,
                            &iso(w.from),
                            &iso(w.to),
                            cfg.limit,
                            &w.stream,
                        )?;
                        let marker = &data["_radar_provenance"];
                        if marker["version"] != 2
                            || marker["source_id"] != source
                            || marker["window_id"] != expected
                            || data.get("_radar_cache").is_some()
                            || data.get("_error").is_some()
                        {
                            provenance_intact = false;
                        }
                    }
                    let page = data["messages"].as_array().cloned().unwrap_or_default();
                    let full = page.len() >= cfg.limit as usize;
                    for m in page {
                        let id = m
                            .get("message")
                            .and_then(|f| f.get("_id"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if id.is_empty() || seen.insert(id.to_string()) {
                            if strict_limit && messages.len() >= cfg.max_messages {
                                reason = format!("{} mesaj sınırına ulaşıldı", cfg.max_messages);
                                break 'scan;
                            }
                            messages.push(m);
                        }
                    }
                    if full && w.to - w.from > i64::from(cfg.min_window_seconds) {
                        let mid = w.from + (w.to - w.from) / 2;
                        stack.push(Window {
                            from: w.from,
                            to: mid,
                            stream: w.stream.clone(),
                        });
                        stack.push(Window {
                            from: mid,
                            to: w.to,
                            stream: w.stream,
                        });
                    } else if full {
                        let note = format!(
                            "{} ile {} arası {} mesajdan yoğun; fazlası alınamadı",
                            iso(w.from),
                            iso(w.to),
                            cfg.limit
                        );
                        if warnings.len() < 5 && !warnings.contains(&note) {
                            warnings.push(note);
                        }
                    }
                }
                Err(err) => {
                    provenance_intact = false;
                    failures += 1;
                    if warnings.len() < 5 {
                        warnings.push(format!("{}: {err:#}", iso(w.from)));
                    }
                }
            }
        }
        progress(Progress {
            phase: "fetching".into(),
            requests,
            messages: messages.len(),
            windows_done: done,
            windows_estimate: done + stack.len(),
        });
    }
    if failures > 0 && failures == requests {
        bail!("Graylog taraması başarısız: {}", warnings.join("; "));
    }
    progress(Progress {
        phase: "analyzing".into(),
        requests,
        messages: messages.len(),
        windows_done: done,
        windows_estimate: done,
    });
    let analysis = analyze(cfg, query, &messages);
    // Final source re-read is local-only. A changed/missing source means the
    // human report still exists but its agent metadata remains unavailable.
    let provenance = if provenance_intact && requests > 0 {
        if let Some(source_id) = source_id
            && current_source(bridge, &graylog_environment)
                .await
                .ok()
                .as_deref()
                == Some(source_id.as_str())
        {
            Some(CaptureEvidence {
                version: 2,
                source_id,
                graylog_environment: graylog_environment.clone(),
                streams,
                query_id: query.id.clone(),
                query_digest: query_scope_digest(cfg, query)?,
                grouped: analysis.grouped,
                ignored: analysis.ignored,
                requests,
                partial: !reason.is_empty() || !warnings.is_empty(),
                warning_count: warnings.len(),
            })
        } else {
            None
        }
    } else {
        None
    };
    Ok(RunResult {
        query_id: query.id.clone(),
        query_label: query.label.clone(),
        environment: request.environment.clone(),
        from: iso(from),
        to: iso(to),
        scanned: analysis.scanned,
        grouped: analysis.grouped,
        ignored: analysis.ignored,
        groups: analysis.groups,
        stats: Stats {
            requests,
            took_ms: started.elapsed().as_millis(),
            partial: !reason.is_empty(),
            reason,
        },
        warnings,
        provenance,
    })
}

// ---------- Saved reports ----------

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    #[default]
    New,
    InProgress,
    Done,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Report {
    pub id: String,
    pub created_at: String,
    pub name: String,
    pub environment: String,
    pub query_label: String,
    pub from: String,
    pub to: String,
    pub scanned: usize,
    #[serde(default)]
    pub status: Status,
    pub groups: Vec<Group>,
    /// Group keys the user has investigated.
    #[serde(default)]
    pub examined: BTreeMap<String, bool>,
    /// Notes per group key (by the user or an external agent).
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provenance: Option<ReportProvenance>,
}

impl Report {
    /// The authenticated detailed UI already has its own report content; the
    /// new private receipt is internal storage evidence, not UI payload.
    pub(crate) fn human_view(mut self) -> Self {
        self.provenance = None;
        self
    }
}

fn report_immutable_digest(report: &Report, capture: &CaptureEvidence) -> Result<String> {
    provenance_digest(&(
        "ted-analyzer-report-v1",
        &report.id,
        &report.created_at,
        &report.environment,
        &report.query_label,
        &report.from,
        &report.to,
        report.scanned,
        &report.groups,
        capture,
    ))
}

/// Agent-visible counts and typed metadata only. Free-text report name, labels,
/// group identifiers, notes, raw source/stream IDs and digests are omitted.
#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct AgentReportSummary {
    id: String,
    created_at: String,
    environment: String,
    query_id: String,
    from: String,
    to: String,
    status: Status,
    scanned: usize,
    grouped: usize,
    ignored: usize,
    groups: usize,
    examined: usize,
    requests: u32,
    partial: bool,
    warning_count: usize,
    provenance_verified: bool,
}

#[derive(Debug, Serialize)]
pub struct ReportSummary {
    pub id: String,
    pub created_at: String,
    pub name: String,
    pub environment: String,
    pub query_label: String,
    pub from: String,
    pub to: String,
    pub status: Status,
    pub groups: usize,
    pub examined: usize,
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct ReportPatch {
    pub name: Option<String>,
    pub status: Option<Status>,
    /// Group key to mark (together with `examined`).
    pub key: Option<String>,
    pub examined: Option<bool>,
    pub note: Option<String>,
}

pub struct ReportStore {
    path: PathBuf,
}

// Agent views must not load arbitrarily large or linked local query
// stores. Legacy human UI/CLI store behavior remains unchanged.
fn bounded_local_list<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<Vec<T>> {
    use cap_fs_ext::{FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
    use cap_std::{
        ambient_authority,
        fs::{Dir, OpenOptions},
    };
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        bail!("MCP analyzer local store unavailable");
    };
    let dir = match Dir::open_ambient_dir(parent, ambient_authority()) {
        Ok(value) => value,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => bail!("MCP analyzer local store unavailable"),
    };
    let meta = match dir.symlink_metadata(name) {
        Ok(value) => value,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => bail!("MCP analyzer local store unavailable"),
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.nlink() != 1 || meta.len() > limit {
        bail!("MCP analyzer local store exceeds bounds or is not a regular unlinked file");
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    // A replaced named pipe must not block the STDIO caller before validation.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = dir
        .open_with(name, &options)
        .map_err(|_| anyhow::anyhow!("MCP analyzer local store unavailable"))?;
    let snapshot = file
        .metadata()
        .map_err(|_| anyhow::anyhow!("MCP analyzer local store unavailable"))?;
    let same = |other: &cap_std::fs::Metadata| {
        other.is_file()
            && !other.file_type().is_symlink()
            && other.nlink() == 1
            && other.dev() == meta.dev()
            && other.ino() == meta.ino()
            && other.len() == meta.len()
            && other
                .modified()
                .ok()
                .zip(meta.modified().ok())
                .is_some_and(|(a, b)| a == b)
    };
    if !same(&snapshot) {
        bail!("MCP analyzer local store changed during read");
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("MCP analyzer local store unavailable"))?;
    if bytes.len() as u64 > limit {
        bail!("MCP analyzer local store exceeds bounds");
    }
    if !file.metadata().is_ok_and(|m| same(&m))
        || !dir.symlink_metadata(name).is_ok_and(|m| same(&m))
        || bytes.len() as u64 != meta.len()
    {
        bail!("MCP analyzer local store changed during read");
    }
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("MCP analyzer local store invalid"))
}

impl ReportStore {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("analyzer-reports.json"),
        }
    }

    fn load(&self) -> Vec<Report> {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn save(&self, reports: &[Report]) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(reports)?)
            .with_context(|| format!("Cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("Cannot write {}", self.path.display()))
    }

    pub fn list(&self) -> Vec<ReportSummary> {
        self.load()
            .into_iter()
            .map(|r| ReportSummary {
                examined: r.examined.values().filter(|v| **v).count(),
                groups: r.groups.len(),
                id: r.id,
                created_at: r.created_at,
                name: r.name,
                environment: r.environment,
                query_label: r.query_label,
                from: r.from,
                to: r.to,
                status: r.status,
            })
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<Report> {
        self.load().into_iter().find(|r| r.id == id)
    }

    fn agent_report_candidates(
        &self,
        cfg: &AnalyzerConfig,
        env: &TraceEnvironment,
        id: Option<&str>,
    ) -> Result<Vec<(String, String, AgentReportSummary)>> {
        let environment = &env.name;
        let reports: Vec<Report> = bounded_local_list(&self.path, MAX_AGENT_REPORT_BYTES)?;
        if reports.len() > MAX_REPORTS {
            bail!("MCP analyzer report count exceeds bounds");
        }
        let mut candidates = Vec::new();
        for r in &reports {
            if &r.environment != environment
                || id.is_some_and(|id| id != r.id)
                || r.id.is_empty()
                || r.id.len() > 20
                || !r.id.bytes().all(|b| b.is_ascii_digit())
                || reports.iter().filter(|other| other.id == r.id).count() != 1
            {
                continue;
            }
            let Some(proof) = &r.provenance else {
                continue;
            };
            let c = &proof.capture;
            if c.version != 2
                || c.graylog_environment != env.graylog_environment
                || !valid_provenance_digest(&c.source_id)
                || !valid_provenance_digest(&c.query_digest)
                || !valid_provenance_digest(&proof.immutable_digest)
                || !valid_token(&c.query_id)
                || !allowed_streams(env, &c.streams)
                || c.requests == 0
            {
                continue;
            }
            let mut queries = cfg.queries.iter().filter(|q| q.id == c.query_id);
            let Some(q) = queries.next() else {
                continue;
            };
            if queries.next().is_some()
                || query_scope_digest(cfg, q)? != c.query_digest
                || report_immutable_digest(r, c)? != proof.immutable_digest
            {
                continue;
            }
            let (Ok(created), Ok(from), Ok(to)) = (
                DateTime::parse_from_rfc3339(&r.created_at),
                parse_iso(&r.from),
                parse_iso(&r.to),
            ) else {
                continue;
            };
            if from >= to || to - from > 31 * 86400 {
                continue;
            }
            candidates.push((
                c.source_id.clone(),
                proof.immutable_digest.clone(),
                AgentReportSummary {
                    id: r.id.clone(),
                    created_at: created
                        .with_timezone(&Utc)
                        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                    environment: environment.to_owned(),
                    query_id: c.query_id.clone(),
                    from: iso(from),
                    to: iso(to),
                    status: r.status.clone(),
                    scanned: r.scanned,
                    grouped: c.grouped,
                    ignored: c.ignored,
                    groups: r.groups.len(),
                    examined: r
                        .groups
                        .iter()
                        .filter(|g| r.examined.get(&g.key) == Some(&true))
                        .count(),
                    requests: c.requests,
                    partial: c.partial,
                    warning_count: c.warning_count,
                    provenance_verified: true,
                },
            ));
        }
        Ok(candidates)
    }

    /// Local source-id only, never a Graylog query. Recheck mutable query and
    /// report stores around the source observation; only identical scoped
    /// candidates on both passes are eligible. A newly saved/deleted, patched
    /// or remapped record can be retried but is not treated as a stable view.
    pub(crate) async fn agent_reports(
        &self,
        bridge: &RadarBridge<'_>,
        base_cfg: &AnalyzerConfig,
        state_dir: &Path,
        environments: &[TraceEnvironment],
        environment: &str,
        id: Option<&str>,
    ) -> Result<Vec<AgentReportSummary>> {
        let Some(env) = summary_scope(environments, environment) else {
            return Ok(Vec::new());
        };
        let effective = || -> Result<AnalyzerConfig> {
            let cfg = QueryStore::new(state_dir).agent_effective(base_cfg)?;
            cfg.validate()
                .map_err(|_| anyhow::anyhow!("MCP analyzer local query configuration invalid"))?;
            Ok(cfg)
        };
        let first = self.agent_report_candidates(&effective()?, env, id)?;
        if first.is_empty() {
            return Ok(Vec::new());
        }
        let Ok(source) = current_source(bridge, &env.graylog_environment).await else {
            return Ok(Vec::new());
        };
        let second = self.agent_report_candidates(&effective()?, env, id)?;
        let matched: Vec<_> = second
            .into_iter()
            .filter(|candidate| candidate.0 == source && first.contains(candidate))
            .map(|(_, _, summary)| summary)
            .collect();
        if matched.is_empty() {
            return Ok(matched);
        }
        if current_source(bridge, &env.graylog_environment)
            .await
            .ok()
            .as_deref()
            != Some(source.as_str())
        {
            return Ok(Vec::new());
        }
        Ok(matched)
    }

    /// Saves a run as a report (newest first, at most `MAX_REPORTS`).
    pub fn add(&self, result: &RunResult, name: &str) -> Result<Report> {
        let now = Utc::now();
        let name = name.trim();
        let mut report = Report {
            id: format!("{}", now.timestamp_millis()),
            created_at: now.to_rfc3339(),
            name: if name.is_empty() {
                format!("{} {}", result.query_label, now.format("%Y-%m-%d %H:%M"))
            } else {
                cap(name, 120)
            },
            environment: result.environment.clone(),
            query_label: result.query_label.clone(),
            from: result.from.clone(),
            to: result.to.clone(),
            scanned: result.scanned,
            status: Status::New,
            groups: result.groups.clone(),
            examined: BTreeMap::new(),
            notes: BTreeMap::new(),
            provenance: None,
        };
        if let Some(capture) = &result.provenance {
            report.provenance = Some(ReportProvenance {
                immutable_digest: report_immutable_digest(&report, capture)?,
                capture: capture.clone(),
            });
        }
        let mut reports = self.load();
        reports.insert(0, report.clone());
        reports.truncate(MAX_REPORTS);
        self.save(&reports)?;
        Ok(report)
    }

    pub fn patch(&self, id: &str, patch: &ReportPatch) -> Result<Report> {
        let mut reports = self.load();
        let report = reports
            .iter_mut()
            .find(|r| r.id == id)
            .context("Rapor bulunamadı")?;
        if let Some(name) = &patch.name
            && !name.trim().is_empty()
        {
            report.name = cap(name.trim(), 120);
        }
        if let Some(status) = &patch.status {
            report.status = status.clone();
        }
        if let Some(key) = &patch.key {
            if !report.groups.iter().any(|g| &g.key == key) {
                bail!("Grup raporda yok");
            }
            if let Some(examined) = patch.examined {
                report.examined.insert(key.clone(), examined);
            }
            if let Some(note) = &patch.note {
                if note.trim().is_empty() {
                    report.notes.remove(key);
                } else {
                    report.notes.insert(key.clone(), cap(note.trim(), 4000));
                }
            }
        }
        let updated = report.clone();
        self.save(&reports)?;
        Ok(updated)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let mut reports = self.load();
        let before = reports.len();
        reports.retain(|r| r.id != id);
        if reports.len() == before {
            bail!("Rapor bulunamadı");
        }
        self.save(&reports)
    }
}

/// Queries added in the UI, kept in `analyzer-queries.json`.
pub struct QueryStore {
    path: PathBuf,
}

const MAX_USER_QUERIES: usize = 50;

impl QueryStore {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("analyzer-queries.json"),
        }
    }

    pub fn load(&self) -> Vec<AnalyzerQuery> {
        let mut list: Vec<AnalyzerQuery> = std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        list.retain(|q| q.validate().is_ok());
        for q in &mut list {
            q.user = true;
        }
        list
    }

    fn save(&self, list: &[AnalyzerQuery]) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(list)?)
            .with_context(|| format!("Cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("Cannot write {}", self.path.display()))
    }

    /// Adds a query (empty id) or replaces one of the user's own. Settings-file queries
    /// are read-only here.
    pub fn upsert(&self, cfg: &AnalyzerConfig, mut query: AnalyzerQuery) -> Result<AnalyzerQuery> {
        query.user = true;
        query.label = query.label.trim().to_string();
        let mut list = self.load();
        if query.id.is_empty() {
            query.id = format!("u-{}", Utc::now().timestamp_millis());
        } else if cfg.queries.iter().any(|q| q.id == query.id) {
            bail!("Ayar dosyasındaki sorgu arayüzden değiştirilemez");
        } else if !list.iter().any(|q| q.id == query.id) {
            bail!("Sorgu bulunamadı");
        }
        query.validate()?;
        if let Some(i) = list.iter().position(|q| q.id == query.id) {
            list[i] = query.clone();
        } else if list.len() >= MAX_USER_QUERIES {
            bail!("En fazla {MAX_USER_QUERIES} sorgu eklenebilir");
        } else {
            list.push(query.clone());
        }
        self.save(&list)?;
        Ok(query)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let mut list = self.load();
        let before = list.len();
        list.retain(|q| q.id != id);
        if list.len() == before {
            bail!("Sorgu bulunamadı");
        }
        self.save(&list)
    }

    /// The settings with the user's queries appended (settings-file ids win).
    pub fn effective(&self, cfg: &AnalyzerConfig) -> AnalyzerConfig {
        Self::merge(cfg, self.load())
    }

    pub(crate) fn agent_effective(&self, cfg: &AnalyzerConfig) -> Result<AnalyzerConfig> {
        let mut list: Vec<AnalyzerQuery> = bounded_local_list(&self.path, 512 * 1024)?;
        if list.len() > MAX_USER_QUERIES {
            bail!("MCP analyzer query count exceeds bounds");
        }
        let mut ids = HashSet::new();
        if list
            .iter()
            .any(|q| q.validate().is_err() || !ids.insert(q.id.as_str()))
        {
            bail!("MCP analyzer local query store invalid or ambiguous");
        }
        for q in &mut list {
            q.user = true;
        }
        Ok(Self::merge(cfg, list))
    }

    fn merge(cfg: &AnalyzerConfig, list: Vec<AnalyzerQuery>) -> AnalyzerConfig {
        let mut merged = cfg.clone();
        for q in &mut merged.queries {
            q.user = false;
        }
        for q in list {
            if !merged.queries.iter().any(|c| c.id == q.id) {
                merged.queries.push(q);
            }
        }
        merged
    }
}

/// What the screen needs before a scan: queries, environments with streams, defaults.
#[derive(Debug, Serialize)]
pub struct ConfigView<'a> {
    pub days: u32,
    pub queries: Vec<AnalyzerQuery>,
    pub environments: &'a [TraceEnvironment],
}

pub fn config_view<'a>(
    cfg: &AnalyzerConfig,
    store: &QueryStore,
    trace: &'a TraceConfig,
) -> ConfigView<'a> {
    ConfigView {
        days: cfg.days,
        queries: store.effective(cfg).queries,
        environments: &trace.environments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TRACE: &str = "Exception caught\njava.lang.IllegalStateException: Duplicate key A_1 (merging)\n\tat java.base/java.util.stream.Collectors.duplicateKeyException(Collectors.java:135)\n\tat org.example.orders.Helper.latest(Helper.java:300)\n\tat org.example.Native.call(Native Method)\nCaused by: java.lang.RuntimeException: boom\n\tat org.example.Cause.run(Cause.java:9)";

    fn log(id: &str, ts: &str, text: &str, url: &str) -> Value {
        json!({"message": {"_id": id, "timestamp": ts, "source": "pod-1", "full_message": text, "fullUrl": url}})
    }

    fn query() -> AnalyzerQuery {
        AnalyzerConfig::default().queries.remove(0)
    }

    #[test]
    fn parses_class_message_frames_and_causes() {
        let e = parse_exception(TRACE).unwrap();
        assert_eq!(e.class, "java.lang.IllegalStateException");
        assert_eq!(e.message.as_deref(), Some("Duplicate key A_1 (merging)"));
        assert_eq!(e.frames.len(), 3);
        assert_eq!(e.frames[1].file.as_deref(), Some("Helper.java"));
        assert_eq!(e.frames[1].line.as_deref(), Some("300"));
        assert_eq!(e.frames[2].file, None, "native frames carry no file");
        assert_eq!(e.caused_by, ["Caused by: java.lang.RuntimeException: boom"]);
        assert!(parse_exception("just a plain log line").is_none());
        assert!(parse_exception("com.example.Thing: no frames").is_none());
    }

    #[test]
    fn multi_line_message_stops_at_first_frame() {
        let e = parse_exception("java.io.IOException: first\nsecond line\n\tat a.B.c(B.java:1)")
            .unwrap();
        assert_eq!(e.message.as_deref(), Some("first\nsecond line"));
    }

    #[test]
    fn groups_by_class_and_merges_volatile_values() {
        let cfg = AnalyzerConfig::default();
        let t2 = TRACE.replace("A_1", "A_2");
        let messages = vec![
            log("1", "2026-12-17T10:00:00.000Z", TRACE, "/orders/12?x=1"),
            log("2", "2026-12-18T11:00:00.000Z", &t2, "/orders/99"),
            log(
                "3",
                "2026-12-18T09:00:00.000Z",
                "java.lang.NullPointerException\n\tat a.B.c(B.java:2)",
                "",
            ),
            log("4", "2026-12-18T09:00:00.000Z", "no stack trace here", ""),
        ];
        let a = analyze(&cfg, &query(), &messages);
        assert_eq!((a.scanned, a.grouped, a.ignored), (4, 3, 0));
        assert_eq!(a.groups.len(), 2);
        let g = &a.groups[0];
        assert_eq!(g.key, "java.lang.IllegalStateException");
        assert_eq!(g.count, 2);
        assert_eq!(g.first, "2026-12-17T10:00:00.000Z");
        assert_eq!(g.last, "2026-12-18T11:00:00.000Z");
        assert_eq!(
            g.occurrences.len(),
            1,
            "A_1/A_2 and /12 and /99 are one occurrence"
        );
        assert_eq!(g.occurrences[0].count, 2);
        assert_eq!(g.daily["2026-12-18"], 1);
        assert_eq!(g.frames.len(), 3);
        assert_eq!(a.groups[1].key, "java.lang.NullPointerException");
        assert_eq!(a.groups[1].messages.len(), 0);
    }

    #[test]
    fn ignore_list_drops_groups_case_insensitively() {
        let cfg = AnalyzerConfig {
            ignore: vec!["nullpointer".into(), "duplicate key".into()],
            ..AnalyzerConfig::default()
        };
        let messages = vec![
            log("1", "2026-12-18T10:00:00.000Z", TRACE, ""),
            log(
                "3",
                "2026-12-18T09:00:00.000Z",
                "java.lang.NullPointerException\n\tat a.B.c(B.java:2)",
                "",
            ),
        ];
        let a = analyze(&cfg, &query(), &messages);
        assert_eq!((a.grouped, a.ignored, a.groups.len()), (0, 2, 0));
    }

    #[test]
    fn field_queries_group_by_field_value() {
        let cfg = AnalyzerConfig::default();
        let q = AnalyzerQuery {
            kind: "field".into(),
            group_field: "errorCode".into(),
            ..query()
        };
        let m = |id: &str, code: Option<&str>| {
            let mut f = json!({"_id": id, "timestamp": "2026-12-18T10:00:00.000Z", "full_message": "Timeout 30s"});
            if let Some(c) = code {
                f["errorCode"] = json!(c);
            }
            json!({"message": f})
        };
        let a = analyze(
            &cfg,
            &q,
            &[m("1", Some("E1")), m("2", Some("E1")), m("3", None)],
        );
        assert_eq!(a.groups.len(), 1);
        assert_eq!((a.groups[0].key.as_str(), a.groups[0].count), ("E1", 2));
    }

    #[test]
    fn field_queries_read_json_in_the_log_text() {
        let cfg = AnalyzerConfig::default();
        let q = AnalyzerQuery {
            kind: "field".into(),
            group_field: "payload.method".into(),
            ..query()
        };
        let text = r#"Crash: {"payload":{"method":"render","n":1},"x":2} trailing"#;
        let a = analyze(
            &cfg,
            &q,
            &[
                log("1", "2026-12-18T10:00:00.000Z", text, ""),
                log("2", "2026-12-18T10:00:01.000Z", "no json", ""),
            ],
        );
        assert_eq!(a.groups.len(), 1);
        assert_eq!(a.groups[0].key, "render");
    }

    #[test]
    fn user_queries_are_stored_merged_and_protected() {
        let dir = tempfile::tempdir().unwrap();
        let store = QueryStore::new(dir.path());
        let cfg = AnalyzerConfig::default();
        let mut q = AnalyzerQuery {
            id: String::new(),
            label: "Crashes".into(),
            query: "logType:crash".into(),
            kind: "field".into(),
            group_field: "method".into(),
            ..query()
        };
        let saved = store.upsert(&cfg, q.clone()).unwrap();
        assert!(saved.user && saved.id.starts_with("u-"));
        assert_eq!(store.effective(&cfg).queries.len(), 2);
        q.id = saved.id.clone();
        q.label = "Crashes 2".into();
        store.upsert(&cfg, q.clone()).unwrap();
        assert_eq!(store.load()[0].label, "Crashes 2");
        q.id = "errors".into();
        assert!(
            store.upsert(&cfg, q.clone()).is_err(),
            "settings queries are read-only"
        );
        q.id = "u-missing".into();
        assert!(store.upsert(&cfg, q).is_err());
        let bad = AnalyzerQuery {
            id: String::new(),
            query: "a\nb".into(),
            ..query()
        };
        assert!(store.upsert(&cfg, bad).is_err());
        store.delete(&saved.id).unwrap();
        assert!(store.delete(&saved.id).is_err());
        assert_eq!(store.effective(&cfg).queries.len(), 1);
    }

    #[test]
    fn config_rejects_bad_queries() {
        let mut cfg = AnalyzerConfig::default();
        assert!(cfg.validate().is_ok());
        cfg.queries[0].kind = "field".into();
        assert!(cfg.validate().is_err(), "field kind needs group_field");
        cfg.queries[0].group_field = "errorCode".into();
        assert!(cfg.validate().is_ok());
        cfg.queries.push(cfg.queries[0].clone());
        assert!(cfg.validate().is_err(), "duplicate ids");
    }

    #[test]
    fn report_store_tracks_status_notes_and_examined() {
        let dir = tempfile::tempdir().unwrap();
        let store = ReportStore::new(dir.path());
        let cfg = AnalyzerConfig::default();
        let a = analyze(
            &cfg,
            &query(),
            &[log("1", "2026-12-18T10:00:00.000Z", TRACE, "")],
        );
        let result = RunResult {
            query_id: "errors".into(),
            query_label: "Hatalar".into(),
            environment: "test".into(),
            from: "a".into(),
            to: "b".into(),
            scanned: a.scanned,
            grouped: a.grouped,
            ignored: 0,
            groups: a.groups,
            stats: Stats {
                requests: 1,
                took_ms: 1,
                partial: false,
                reason: String::new(),
            },
            warnings: Vec::new(),
            provenance: None,
        };
        let r = store.add(&result, "  ").unwrap();
        assert!(r.name.starts_with("Hatalar "));
        let key = r.groups[0].key.clone();
        let patched = store
            .patch(
                &r.id,
                &ReportPatch {
                    key: Some(key.clone()),
                    examined: Some(true),
                    note: Some("known".into()),
                    status: Some(Status::InProgress),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(patched.status, Status::InProgress);
        assert_eq!(patched.notes[&key], "known");
        assert_eq!(store.list()[0].examined, 1);
        assert!(
            store
                .patch(
                    &r.id,
                    &ReportPatch {
                        key: Some("nope".into()),
                        ..Default::default()
                    }
                )
                .is_err()
        );
        store.delete(&r.id).unwrap();
        assert!(store.get(&r.id).is_none());
        assert!(store.delete(&r.id).is_err());
    }

    #[test]
    fn timestamps_round_trip() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            parse_iso("2026-12-18T00:00:00Z").unwrap(),
            parse_iso(&iso(parse_iso("2026-12-18T00:00:00Z").unwrap())).unwrap()
        );
        assert!(crate::radar_bridge::valid_timestamp(&iso(1_800_000_000)));
    }
}
