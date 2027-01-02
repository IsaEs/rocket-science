use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TedConfig {
    pub version: u32,
    pub radar: RadarConfig,
    pub workflows: WorkflowConfig,
    #[serde(default)]
    pub jira: JiraListConfig,
    #[serde(default)]
    pub confluence: crate::confluence::ConfluenceConfig,
    #[serde(default)]
    pub worklog: WorklogConfig,
    #[serde(default)]
    pub daemon: DaemonConfig,
    #[serde(default)]
    pub trace: TraceConfig,
    #[serde(default)]
    pub analyzer: crate::analyzer::AnalyzerConfig,
    #[serde(default)]
    pub compare: crate::compare::CompareConfig,
    #[serde(default)]
    pub prs: crate::prs::PrConfig,
    #[serde(default)]
    pub pr_gate: crate::pr_gate::PrGateConfig,
    #[serde(default)]
    pub epic_pr: crate::epic_pr::EpicPrConfig,
    #[serde(default)]
    pub update: UpdateConfig,
    #[serde(default)]
    pub deploy: crate::deploy::DeployConfig,
    #[serde(default)]
    pub releases: crate::releases::ReleasesConfig,
    #[serde(default)]
    pub triage: crate::triage::TriageConfig,
    #[serde(default)]
    pub jenkins: crate::jenkins::JenkinsConfig,
    #[serde(default)]
    pub release_notes: crate::release_notes::ReleaseNotesConfig,
    #[serde(default)]
    pub agent: crate::agent_run::AgentConfig,
    #[serde(default)]
    pub epic_integration: crate::epic_integration::EpicIntegrationConfig,
}

/// Self-update of ted and the radar/pist next to it from published releases.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct UpdateConfig {
    /// The daemon checks at start and every `interval_hours` and announces a new
    /// release. It never installs or restarts by itself, whatever an older config
    /// says; installing is the explicit `ted update`. Only tagged release builds check.
    pub enabled: bool,
    pub interval_hours: u32,
    /// Download and verify a newly found release in the background. Off by default.
    pub auto_prepare: bool,
    /// Install an already prepared release when TED is idle (no terminal, run or
    /// action), then reopen. Off by default; every install gate still applies.
    pub auto_install: bool,
    /// `owner/repo`; defaults to the repository that published this build.
    pub repo: Option<String>,
    /// GitHub or a mirror with the same paths; defaults to https://github.com.
    pub base: Option<String>,
    /// Proxy for curl, e.g. http://proxy:8080; otherwise HTTPS_PROXY applies.
    pub proxy: Option<String>,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_hours: 6,
            auto_prepare: false,
            auto_install: false,
            repo: None,
            base: None,
            proxy: None,
        }
    }
}

/// Jira list shown by the daemon UI.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct JiraListConfig {
    /// Issues to load; sub-tasks are folded into their parent (main) task.
    pub jql: String,
    pub limit: u32,
    /// Jira field that holds the sprint (usually customfield_10020 or similar); empty hides sprint info.
    pub sprint_field: String,
    pub development: crate::development_preflight::DevelopmentPreflightConfig,
    /// Optional named read-only views; selecting a view never changes the base JQL.
    pub filters: Vec<JiraListFilter>,
}

impl Default for JiraListConfig {
    fn default() -> Self {
        Self {
            jql: "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"
                .into(),
            limit: 50,
            sprint_field: "customfield_10020".into(),
            development: Default::default(),
            filters: Vec::new(),
        }
    }
}

/// A named issue-list view. The optional parent predicate is evaluated only
/// against exact parent keys returned by the child search.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct JiraListFilter {
    pub id: String,
    pub label: String,
    pub jql: String,
    #[serde(default)]
    pub parent_jql: String,
    #[serde(default)]
    pub enabled: bool,
}

impl JiraListConfig {
    pub const MAX_FILTERS: usize = 12;

    pub(crate) fn validate_filters(&self) -> Result<()> {
        if self.filters.len() > Self::MAX_FILTERS {
            bail!("jira.filters accepts at most {} entries", Self::MAX_FILTERS);
        }
        let mut ids = std::collections::HashSet::new();
        let mut labels = std::collections::HashSet::new();
        for filter in &self.filters {
            if !filter.valid_id()
                || !ids.insert(filter.id.as_str())
                || filter.label.trim() != filter.label
                || filter.label.is_empty()
                || filter.label.len() > 80
                || filter.label.chars().any(char::is_control)
                || filter.label.to_lowercase() == "tümü"
                || !labels.insert(filter.label.to_lowercase())
            {
                bail!("jira.filters requires unique valid IDs and nonempty unique labels");
            }
            if !valid_filter_jql(&filter.jql, false)
                || !valid_filter_jql(&filter.parent_jql, true)
                || !valid_parent_predicate(&filter.parent_jql)
            {
                bail!("jira.filters JQL must be a bounded single line (child JQL required)");
            }
        }
        Ok(())
    }
}

impl JiraListFilter {
    fn valid_id(&self) -> bool {
        let id = self.id.as_bytes();
        (1..=40).contains(&id.len())
            && id[0].is_ascii_lowercase()
            && id
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(*b, b'-' | b'_'))
            && self.id != "all"
    }
}

fn valid_filter_jql(jql: &str, optional: bool) -> bool {
    jql.len() <= 2048 && (optional || !jql.trim().is_empty()) && !jql.chars().any(char::is_control)
}

/// Ensure the exact scope conjunction cannot be escaped by unmatched
/// parentheses; ORDER BY belongs only to the child search. Jira itself
/// validates the actual predicate grammar and site-specific fields.
fn valid_parent_predicate(query: &str) -> bool {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut words = String::new();
    for ch in query.chars() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                words.push(' ');
            }
            '(' => {
                depth += 1;
                words.push(' ');
            }
            ')' => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
                words.push(' ');
            }
            c if c.is_ascii_alphanumeric() || c == '_' => words.push(c),
            _ => words.push(' '),
        }
    }
    let words = words.split_whitespace().collect::<Vec<_>>();
    quote.is_none()
        && depth == 0
        && !words
            .windows(2)
            .any(|pair| pair[0].eq_ignore_ascii_case("order") && pair[1].eq_ignore_ascii_case("by"))
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WorklogBackend {
    Tempo,
    Jira,
}

/// Daily worklog draft and submission settings.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct WorklogConfig {
    pub backend: WorklogBackend,
    /// Local time (HH:MM) at which the daemon prepares (and, with `auto_send`, sends) the day.
    pub run_at: String,
    /// Send the day's draft automatically at `run_at`. Can be switched off in the UI.
    pub auto_send: bool,
    /// Show a desktop notification after worklogs are sent. Can be switched off in the UI.
    pub notify: bool,
    /// ISO weekdays to log (1 = Monday ... 7 = Sunday).
    pub workdays: Vec<u8>,
    /// Minutes a full workday should add up to.
    pub day_minutes: u32,
    /// Local time (HH:MM) of the first entry; later entries follow it.
    pub start: String,
    pub rounding_minutes: u32,
    /// Jira issue types that accept worklogs (usually sub-task types).
    pub issue_types: Vec<String>,
    /// Candidate issues. `{issue_types}` and `{date}` (YYYY-MM-DD) are replaced.
    pub jql: String,
    /// Look up Bitbucket commits linked to each candidate (and its parent) through Jira.
    pub bitbucket_commits: bool,
    /// Count only commits whose author name or e-mail matches one of these
    /// (case-insensitive). Empty counts every linked commit.
    pub commit_authors: Vec<String>,
    /// Optional local repositories whose commits by the configured git user are counted.
    pub repos: Vec<PathBuf>,
    /// Regex for issue keys in local commit messages.
    pub key_pattern: String,
    pub default_comment: String,
    /// Daily meeting entry, added first every workday.
    pub meeting: MeetingConfig,
    /// Tempo work attributes sent with every entry (key = value).
    pub attributes: BTreeMap<String, String>,
}

impl Default for WorklogConfig {
    fn default() -> Self {
        Self {
            backend: WorklogBackend::Tempo,
            run_at: "16:50".into(),
            auto_send: true,
            notify: true,
            workdays: vec![1, 2, 3, 4, 5],
            day_minutes: 480,
            start: "08:00".into(),
            rounding_minutes: 15,
            issue_types: vec!["Sub-task".into()],
            jql: "assignee = currentUser() AND issuetype in ({issue_types}) AND (resolution = Unresolved OR resolved >= \"{date}\") ORDER BY updated DESC".into(),
            bitbucket_commits: true,
            commit_authors: Vec::new(),
            repos: Vec::new(),
            key_pattern: r"[A-Z][A-Z0-9]+-\d+".into(),
            default_comment: "Development".into(),
            meeting: MeetingConfig::default(),
            attributes: BTreeMap::new(),
        }
    }
}

/// A fixed daily meeting entry. Set `issue`, or `issue_type` to use the first
/// candidate of that type. `minutes = 0` disables it.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct MeetingConfig {
    pub issue: Option<String>,
    pub issue_type: Option<String>,
    pub minutes: u32,
    pub comment: String,
}

impl Default for MeetingConfig {
    fn default() -> Self {
        Self {
            issue: None,
            issue_type: None,
            minutes: 30,
            comment: "Meeting".into(),
        }
    }
}

/// Trace search over Graylog (through radar). Every field name is configurable,
/// so the screen works with any log schema.
#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct TraceConfig {
    /// Default relative range in seconds.
    pub range_seconds: u32,
    /// Messages fetched per stream (radar caps it at 300).
    pub limit: u32,
    /// Fields tried in order to put a log into a transaction group.
    pub group_by: Vec<String>,
    /// Field holding the log type (request/response/error...), used for the filter chips.
    pub type_field: String,
    /// Fields tried in order for the message body.
    pub message_fields: Vec<String>,
    /// Fields tried in order for the one-line summary of a log row.
    pub summary_fields: Vec<String>,
    /// Field with the chunk number of split messages; empty disables chunk merging.
    pub chunk_field: String,
    /// Fields that together identify one split message.
    pub chunk_key: Vec<String>,
    /// Log types that mark a transaction as complete.
    pub complete_types: Vec<String>,
    /// Log types that mark a transaction as failed (Graylog level <= 3 also does).
    pub error_types: Vec<String>,
    /// Field choices next to the search box ("All" searches the raw query).
    pub search_fields: Vec<TraceField>,
    /// Known log types: label, colour and order in a group. Unknown types still show.
    pub types: Vec<TraceType>,
    /// Fields shown at the top of the detail panel.
    pub detail_fields: Vec<TraceField>,
    /// Graylog environments (radar `--graylog-environment` names) and their streams.
    pub environments: Vec<TraceEnvironment>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TraceField {
    pub label: String,
    pub field: String,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TraceType {
    pub value: String,
    #[serde(default)]
    pub label: String,
    /// CSS colour name or #hex.
    #[serde(default)]
    pub color: String,
    /// "in" (incoming, shown as ←), "out" (outgoing, →) or empty.
    #[serde(default)]
    pub direction: String,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TraceEnvironment {
    pub name: String,
    /// radar Graylog environment; empty uses radar's default.
    #[serde(default)]
    pub graylog_environment: String,
    /// Explicit local administrator opt-in to MCP aggregate log evidence only.
    /// Requires a named Radar environment and an explicit stream allowlist.
    #[serde(default)]
    pub mcp_summary: bool,
    #[serde(default)]
    pub streams: Vec<TraceStream>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TraceStream {
    pub id: String,
    #[serde(default)]
    pub label: String,
}

impl Default for TraceConfig {
    fn default() -> Self {
        let field = |label: &str, field: &str| TraceField {
            label: label.into(),
            field: field.into(),
        };
        let strings = |items: &[&str]| items.iter().map(|s| s.to_string()).collect();
        Self {
            range_seconds: 3600,
            limit: 300,
            group_by: strings(&["trxId", "transactionId", "correlationId"]),
            type_field: "logType".into(),
            message_fields: strings(&["full_message", "message"]),
            summary_fields: strings(&["methodName", "url", "message"]),
            chunk_field: "chunkId".into(),
            chunk_key: strings(&["correlationId", "methodName", "logType"]),
            complete_types: strings(&["feResponse", "apiResponse", "restResponse"]),
            error_types: strings(&["error"]),
            search_fields: vec![
                field("Correlation ID", "correlationId"),
                field("Transaction ID", "trxId"),
            ],
            types: Vec::new(),
            detail_fields: vec![
                field("Servis", "serviceName"),
                field("Metot", "methodName"),
                field("URL", "url"),
                field("HTTP durum", "status"),
                field("Süre (ms)", "duration"),
            ],
            environments: Vec::new(),
        }
    }
}

impl TraceConfig {
    pub fn validate(&self) -> Result<()> {
        let field_ok = |f: &str| crate::trace::valid_field(f);
        if !(60..=crate::trace::MAX_RANGE_SECONDS).contains(&self.range_seconds)
            || !(1..=300).contains(&self.limit)
        {
            bail!("trace.range_seconds must be 60..5184000 and trace.limit 1..300");
        }
        if self.group_by.is_empty() || self.message_fields.is_empty() {
            bail!("trace.group_by and trace.message_fields must not be empty");
        }
        let names = self
            .group_by
            .iter()
            .chain(&self.message_fields)
            .chain(&self.summary_fields)
            .chain(&self.chunk_key)
            .chain(std::iter::once(&self.type_field))
            .chain(self.search_fields.iter().map(|f| &f.field))
            .chain(self.detail_fields.iter().map(|f| &f.field));
        for name in names {
            if !field_ok(name) {
                bail!("trace: invalid Graylog field name {name:?}");
            }
        }
        if !self.chunk_field.is_empty() && !field_ok(&self.chunk_field) {
            bail!("trace.chunk_field is not a valid field name");
        }
        if self
            .types
            .iter()
            .any(|t| t.value.is_empty() || !matches!(t.direction.as_str(), "" | "in" | "out"))
        {
            bail!("trace.types need a value and direction \"in\", \"out\" or empty");
        }
        if self.types.iter().any(|t| !valid_color(&t.color)) {
            bail!("trace.types colour must be a CSS colour name or #hex");
        }
        let mut seen = std::collections::HashSet::new();
        for env in &self.environments {
            if env.name.trim().is_empty() || !seen.insert(env.name.as_str()) {
                bail!("trace.environments need unique, non-empty names");
            }
            if !env.graylog_environment.is_empty()
                && !crate::trace::valid_token(&env.graylog_environment)
            {
                bail!(
                    "trace: invalid graylog_environment {:?}",
                    env.graylog_environment
                );
            }
            if env
                .streams
                .iter()
                .any(|s| !crate::trace::valid_token(&s.id))
            {
                bail!("trace: invalid stream id in environment {}", env.name);
            }
        }
        Ok(())
    }
}

fn valid_color(value: &str) -> bool {
    match value.strip_prefix('#') {
        Some(hex) => matches!(hex.len(), 3 | 6) && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        None => value.bytes().all(|b| b.is_ascii_alphabetic()),
    }
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct DaemonConfig {
    /// Loopback port for the local UI and API.
    pub port: u16,
    /// Directory for drafts and daemon state; relative paths resolve from the config file.
    pub state_dir: PathBuf,
    /// How long lists and details read through radar are reused before they are
    /// fetched again; the refresh buttons always fetch.
    pub cache_seconds: u64,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            port: 7878,
            state_dir: PathBuf::from(".ted"),
            cache_seconds: 300,
        }
    }
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RadarConfig {
    pub executable: PathBuf,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    #[serde(default = "default_output_limit")]
    pub max_output_bytes: usize,
    #[serde(default)]
    pub no_daemon: bool,
}

fn default_timeout() -> u64 {
    60
}

fn default_output_limit() -> usize {
    16 * 1024 * 1024
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct WorkflowConfig {
    pub directory: PathBuf,
    /// The daemon fires `event` / `schedule` triggers of the workflow files and resumes waiting runs.
    #[serde(default)]
    pub runner: bool,
    /// With the runner: start the `[agent] command` in the folder of a waiting agent step.
    #[serde(default)]
    pub start_agent: bool,
    /// Event sources the runner may poll. Others in a workflow file are ignored until listed here.
    #[serde(default = "default_event_sources")]
    pub event_sources: Vec<String>,
}

fn default_event_sources() -> Vec<String> {
    vec!["bitbucket.pr.assigned_or_updated".to_string()]
}

/// Settings removed in earlier versions: still accepted (and ignored) so an old `ted.toml` keeps loading.
const LEGACY_KEYS: &[(&str, &str)] =
    &[("prs", "review_command"), ("prs", "review_timeout_seconds")];

impl TedConfig {
    pub fn parse(text: &str) -> Result<Self> {
        let mut value: toml::Value = toml::from_str(text).context("Invalid TED configuration")?;
        for (table, key) in LEGACY_KEYS {
            let removed = value
                .get_mut(*table)
                .and_then(toml::Value::as_table_mut)
                .and_then(|t| t.remove(*key));
            if removed.is_some() {
                eprintln!(
                    "ted: ignoring removed setting `{table}.{key}` in the configuration (delete the line)."
                );
            }
        }
        value.try_into().context("Invalid TED configuration")
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            bail!("Unsupported TED configuration version: {}", self.version);
        }
        if !self.agent.session_root.as_os_str().is_empty()
            && (!self.agent.session_root.is_absolute()
                || self.agent.session_root.parent().is_none())
        {
            bail!(
                "agent.session_root must be an absolute project directory, not a filesystem root"
            );
        }
        self.radar.validate()?;
        self.confluence.validate()?;
        self.jenkins.validate()?;
        if self.workflows.directory.as_os_str().is_empty() {
            bail!("workflows.directory must not be empty");
        }
        if self.jira.jql.trim().is_empty() || !(1..=100).contains(&self.jira.limit) {
            bail!("jira.jql must not be empty and jira.limit must be between 1 and 100");
        }
        self.jira.validate_filters()?;
        self.worklog.validate()?;
        self.trace.validate()?;
        self.analyzer.validate()?;
        self.compare.validate()?;
        self.prs.validate()?;
        self.pr_gate.validate()?;
        self.epic_pr.validate()?;
        self.epic_pr.validate_against(&self.deploy)?;
        self.epic_integration.validate()?;
        self.deploy.validate()?;
        self.releases.validate()?;
        self.jira.development.validate(&self.releases.repos)?;
        self.triage.validate()?;
        if self.daemon.port == 0 {
            bail!("daemon.port must not be 0");
        }
        if !(1..=168).contains(&self.update.interval_hours) {
            bail!("update.interval_hours must be between 1 and 168");
        }
        Ok(())
    }
}

impl RadarConfig {
    /// A bare name such as `radar` is first looked up next to the TED executable
    /// (`radar.exe`, then the release asset name), so both tools can sit in one folder
    /// without PATH changes; otherwise the value is used as given (PATH lookup).
    pub fn resolved_executable(&self) -> PathBuf {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(PathBuf::from));
        self.resolved_executable_in(dir.as_deref())
    }

    /// `resolved_executable` for a TED executable that is not the running one
    /// (the in-app update helper runs from a copy, yet names the real TED it
    /// replaces): the bare name is looked up next to `dir`.
    pub fn resolved_executable_in(&self, dir: Option<&Path>) -> PathBuf {
        let bare = self.executable.components().count() == 1 && !self.executable.is_absolute();
        if bare && let Some(dir) = dir {
            let name = self.executable.to_string_lossy();
            let stem = name.strip_suffix(".exe").unwrap_or(&name);
            for candidate in [
                format!("{stem}{}", std::env::consts::EXE_SUFFIX),
                format!("{stem}-windows-x86_64.exe"),
            ] {
                let path = dir.join(candidate);
                if path.is_file() {
                    return path;
                }
            }
        }
        self.executable.clone()
    }

    pub fn validate(&self) -> Result<()> {
        if self.executable.as_os_str().is_empty() {
            bail!("radar.executable must not be empty");
        }
        if !(1..=600).contains(&self.timeout_seconds) {
            bail!("radar.timeout_seconds must be between 1 and 600");
        }
        if !(1..=64 * 1024 * 1024).contains(&self.max_output_bytes) {
            bail!("radar.max_output_bytes must be between 1 and 67108864");
        }
        Ok(())
    }
}

impl WorklogConfig {
    pub fn validate(&self) -> Result<()> {
        let clock = |v: &str| crate::radar_bridge::valid_clock(v);
        if !clock(&self.run_at) || !clock(&self.start) {
            bail!("worklog.run_at and worklog.start must use HH:MM");
        }
        if self.issue_types.is_empty()
            || self
                .issue_types
                .iter()
                .any(|t| t.trim().is_empty() || t.contains(['"', '\n']))
        {
            bail!("worklog.issue_types must list Jira issue type names");
        }
        if self.meeting.minutes > self.day_minutes {
            bail!("worklog.meeting.minutes cannot exceed worklog.day_minutes");
        }
        if let Some(key) = &self.meeting.issue
            && !crate::radar_bridge::valid_issue_key(key)
        {
            bail!("worklog.meeting.issue must be a Jira issue key");
        }
        if self.workdays.is_empty() || self.workdays.iter().any(|d| !(1..=7).contains(d)) {
            bail!("worklog.workdays must list ISO weekdays 1-7");
        }
        if !(15..=960).contains(&self.day_minutes) {
            bail!("worklog.day_minutes must be between 15 and 960");
        }
        if !(1..=60).contains(&self.rounding_minutes) {
            bail!("worklog.rounding_minutes must be between 1 and 60");
        }
        regex::Regex::new(&self.key_pattern).context("worklog.key_pattern is not a valid regex")?;
        if self
            .attributes
            .iter()
            .any(|(k, v)| k.is_empty() || k.contains('=') || v.is_empty())
        {
            bail!("worklog.attributes must be non-empty key = value pairs");
        }
        Ok(())
    }
}

#[cfg(test)]
mod legacy_tests {
    use super::*;

    #[test]
    fn removed_review_settings_are_ignored() {
        let text = include_str!("../ted.example.toml")
            .replace("\r\n", "\n")
            .replacen(
                "\n[prs]\n",
                "\n[prs]\nreview_command = []\nreview_timeout_seconds = 120\n",
                1,
            );
        TedConfig::parse(&text).expect("old keys must not fail parsing");
    }

    #[test]
    fn example_epic_integration_entry_parses_when_enabled() {
        let text = include_str!("../ted.example.toml").replace("\r\n", "\n");
        let start = text
            .find("# [[epic_integration.allow]]")
            .expect("example documents the epic_integration entry");
        let block: String = text[start..]
            .lines()
            .take_while(|l| l.starts_with('#'))
            .map(|l| l.trim_start_matches('#').trim_start_matches(' '))
            .collect::<Vec<_>>()
            .join("\n");
        let enabled = format!("{text}\n{block}\n");
        let cfg = TedConfig::parse(&enabled).expect("uncommented example must parse");
        assert_eq!(cfg.epic_integration.allow.len(), 1);
        cfg.epic_integration
            .validate()
            .expect("example entry is valid");
        // Left commented (the shipped default) nothing is allowed.
        let shipped = TedConfig::parse(&text).unwrap();
        assert!(shipped.epic_integration.allow.is_empty());
    }

    #[test]
    fn unknown_settings_still_fail() {
        assert!(
            TedConfig::parse(
                &include_str!("../ted.example.toml")
                    .replace("\r\n", "\n")
                    .replacen("\n[prs]\n", "\n[prs]\nbogus = 1\n", 1)
            )
            .is_err()
        );
    }
}
