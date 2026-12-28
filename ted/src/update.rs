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
        // The windowless desktop starter travels with ted. It is listed even when
        // missing so an update brings it to installs that predate it.
        targets.push((
            "ted-desktop",
            dir.join(format!("ted-desktop{}", std::env::consts::EXE_SUFFIX)),
        ));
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

/// True only when the starter is not installed and the release really does not ship it
/// (its SHA256SUMS lists no such file). Checksum or network errors are returned.
fn optional_starter(
    source: &Source,
    tool: &str,
    tag: &str,
    missing: bool,
) -> std::result::Result<bool, String> {
    if tool == "ted-desktop" && missing {
        selfupdate::release_lacks(source, tag, tool)
    } else {
        Ok(false)
    }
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
        selfupdate::cleanup(&path);
        // An optional companion that is not installed and not in the release is not an error.
        let optional_missing = tool == "ted-desktop" && !path.is_file();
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
            match optional_starter(&source, tool, &latest, optional_missing) {
                Ok(true) => continue,
                Err(error) => format!("failed: {error}"),
                Ok(false) => match selfupdate::install(&source, tool, &latest, &path) {
                    Ok(Outcome::Installed) => "installed".to_string(),
                    Ok(Outcome::AlreadyCurrent) => "current".to_string(),
                    Err(error) => format!("failed: {error}"),
                },
            }
        };
        if optional_missing && result == "available" {
            continue;
        }
        tools.push(ToolReport { tool, path, result });
    }
    Ok(Report {
        current,
        latest,
        tools,
    })
}

#[cfg(test)]
mod starter_tests {
    use super::*;

    #[test]
    fn the_desktop_starter_is_a_target_next_to_ted_even_when_missing() {
        let config = TedConfig::parse(
            "version = 1\n[radar]\nexecutable = 'nonexistent'\n[workflows]\ndirectory = 'workflows'\n[daemon]\nport = 4455\n[worklog]\nauto_send = false\nnotify = false\n[update]\nenabled = false\n[pr_gate]\nenabled = false\n[deploy]\nenabled = false\n[jenkins]\nenabled = false\n",
        )
        .unwrap();
        let targets = targets(&config).unwrap();
        let ted = std::env::current_exe().unwrap();
        let starter = targets
            .iter()
            .find(|(tool, _)| *tool == "ted-desktop")
            .expect("ted-desktop target");
        assert_eq!(starter.1.parent(), ted.parent());
        assert!(
            starter
                .1
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("ted-desktop")
        );
    }
}
