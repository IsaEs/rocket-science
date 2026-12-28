//! Updates ted and the radar / pist executables next to it from one release.

use crate::config::TedConfig;
use crate::selfupdate::{self, Outcome, Source};
use anyhow::{Result, anyhow};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub current: Option<String>,
    pub latest: String,
    pub tools: Vec<ToolReport>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolReport {
    pub tool: &'static str,
    pub path: PathBuf,
    /// `installed`, `current`, `available` (check only) or `failed: ...`.
    pub result: String,
}

impl Report {
    /// ted itself was replaced; the running process should restart.
    pub fn ted_installed(&self) -> bool {
        self.tools
            .iter()
            .any(|t| t.tool == "ted" && t.result == "installed")
    }

    pub fn installed(&self) -> Vec<&'static str> {
        self.tools
            .iter()
            .filter(|t| t.result == "installed")
            .map(|t| t.tool)
            .collect()
    }
}

pub fn source(config: &TedConfig) -> Result<Source> {
    Source::resolve(
        config.update.repo.as_deref(),
        config.update.base.as_deref(),
        config.update.proxy.as_deref(),
    )
    .map_err(|e| anyhow!(e))
}

/// ted, then radar and pist when they exist as files (radar from `[radar] executable`,
/// pist next to ted).
pub fn targets(config: &TedConfig) -> Result<Vec<(&'static str, PathBuf)>> {
    let ted = std::env::current_exe()?;
    let mut targets = vec![("ted", ted.clone())];
    let radar = config.radar.resolved_executable();
    if radar.is_absolute() && radar.is_file() {
        targets.push(("radar", radar));
    }
    if let Some(dir) = ted.parent() {
        let pist = [
            format!("pist{}", std::env::consts::EXE_SUFFIX),
            "pist-windows-x86_64.exe".to_string(),
        ]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file());
        if let Some(pist) = pist {
            targets.push(("pist", pist));
        }
    }
    Ok(targets)
}

/// Blocking: checks the latest release and, unless `check_only`, installs it for every
/// target that does not already report that tag. A local (untagged) ted only installs
/// with `force`.
pub fn run(config: &TedConfig, state_dir: &Path, check_only: bool, force: bool) -> Result<Report> {
    let source = source(config)?;
    let latest = selfupdate::latest_tag(&source).map_err(|e| anyhow!(e))?;
    let current = selfupdate::current_tag().map(str::to_string);
    let install = !check_only && (current.is_some() || force);
    let mut tools = Vec::new();
    for (tool, path) in targets(config)? {
        // A read-only check never touches files.
        if !check_only {
            selfupdate::cleanup(&path);
        }
        let up_to_date = if tool == "ted" {
            current.as_deref() == Some(latest.as_str())
        } else {
            selfupdate::has_tag(&path, &latest)
        };
        let result = if up_to_date {
            "current".to_string()
        } else if !install {
            "available".to_string()
        } else {
            let gate = |staged: &Path| -> Result<(), String> {
                if tool == "ted" {
                    crate::terminal_host::update_gate(state_dir, staged)
                } else {
                    Ok(())
                }
            };
            match selfupdate::install_gated(&source, tool, &latest, &path, &gate) {
                Ok(Outcome::Installed) => "installed".to_string(),
                Ok(Outcome::AlreadyCurrent) => "current".to_string(),
                Err(error) => format!("failed: {error}"),
            }
        };
        tools.push(ToolReport { tool, path, result });
    }
    let report = Report {
        current,
        latest,
        tools,
    };
    let _ = record(config, state_dir, &report);
    Ok(report)
}

const STATUS_FILE: &str = "update-status.json";

/// What Settings / `ted update --status` show: kept on disk by every check.
#[derive(Debug, Clone, Serialize, serde::Deserialize, Default)]
pub struct Status {
    pub installed_version: String,
    /// Release tag this binary was built from; `None` for a local build.
    pub installed_tag: Option<String>,
    pub latest: Option<String>,
    /// `up_to_date`, `available`, `deferred`, `installed_restart_needed`, `failed` or `unknown`.
    pub state: String,
    pub detail: Option<String>,
    pub notes_url: Option<String>,
    pub checked_at: Option<String>,
    pub tools: Vec<ToolStatus>,
    /// Live state, never stored.
    #[serde(skip_deserializing)]
    pub terminal_host: Option<crate::terminal_host::HostStatus>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ToolStatus {
    pub tool: String,
    pub result: String,
}

fn classify(report: &Report) -> (&'static str, Option<String>) {
    let ted = report.tools.iter().find(|t| t.tool == "ted");
    match ted.map(|t| t.result.as_str()) {
        Some("installed") => ("installed_restart_needed", None),
        Some("current") => ("up_to_date", None),
        Some("available") => ("available", None),
        Some(other) if other.starts_with("failed: ertelendi") => (
            "deferred",
            Some(other.trim_start_matches("failed: ").to_string()),
        ),
        Some(other) => ("failed", Some(other.to_string())),
        None => ("unknown", None),
    }
}

/// Stores the outcome of a check/install; never fails the caller's work.
pub fn record(config: &TedConfig, state_dir: &Path, report: &Report) -> Result<()> {
    let (state, detail) = classify(report);
    let status = Status {
        installed_version: selfupdate::version().to_string(),
        installed_tag: selfupdate::current_tag().map(str::to_string),
        latest: Some(report.latest.clone()),
        state: state.into(),
        detail,
        notes_url: source(config)
            .ok()
            .map(|s| selfupdate::release_url(&s, &report.latest)),
        checked_at: Some(chrono::Utc::now().to_rfc3339()),
        tools: report
            .tools
            .iter()
            .map(|t| ToolStatus {
                tool: t.tool.into(),
                result: t.result.clone(),
            })
            .collect(),
        terminal_host: None,
    };
    std::fs::create_dir_all(state_dir)?;
    let path = state_dir.join(STATUS_FILE);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&status)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Last recorded check plus the live terminal host state. Reads only; no network.
pub fn status(state_dir: &Path) -> Status {
    let mut status: Status = std::fs::read(state_dir.join(STATUS_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| Status {
            state: "unknown".into(),
            ..Status::default()
        });
    status.installed_version = selfupdate::version().to_string();
    status.installed_tag = selfupdate::current_tag().map(str::to_string);
    status.terminal_host = Some(crate::terminal_host::status(state_dir));
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(result: &str) -> Report {
        Report {
            current: None,
            latest: "v1".into(),
            tools: vec![ToolReport {
                tool: "ted",
                path: PathBuf::from("ted"),
                result: result.into(),
            }],
        }
    }

    #[test]
    fn classifies_the_ted_result_for_the_settings_screen() {
        assert_eq!(classify(&report("available")).0, "available");
        assert_eq!(classify(&report("current")).0, "up_to_date");
        assert_eq!(classify(&report("installed")).0, "installed_restart_needed");
        let (state, detail) = classify(&report("failed: ertelendi: 2 açık terminal"));
        assert_eq!(state, "deferred");
        assert_eq!(detail.as_deref(), Some("ertelendi: 2 açık terminal"));
        assert_eq!(classify(&report("failed: özet tutmuyor")).0, "failed");
    }

    #[test]
    fn status_without_a_check_is_unknown_and_reads_no_network() {
        let dir = tempfile::tempdir().unwrap();
        let status = status(dir.path());
        assert_eq!(status.state, "unknown");
        assert_eq!(status.terminal_host.unwrap().state, "none");
        assert!(!dir.path().join(STATUS_FILE).exists());
        let json = serde_json::to_value(super::status(dir.path())).unwrap();
        assert_eq!(json["terminal_host"]["state"], "none");
    }
}
