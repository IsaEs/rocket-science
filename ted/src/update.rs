//! Updates ted and the radar / pist executables next to it from one release.

use crate::config::TedConfig;
use crate::selfupdate::{self, Outcome, Source};
use anyhow::{Result, anyhow};
use serde::Serialize;
use std::path::PathBuf;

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
pub fn run(config: &TedConfig, check_only: bool, force: bool) -> Result<Report> {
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
            match selfupdate::install(&source, tool, &latest, &path) {
                Ok(Outcome::Installed) => "installed".to_string(),
                Ok(Outcome::AlreadyCurrent) => "current".to_string(),
                Err(error) => format!("failed: {error}"),
            }
        };
        tools.push(ToolReport { tool, path, result });
    }
    Ok(Report {
        current,
        latest,
        tools,
    })
}
