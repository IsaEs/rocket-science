//! Editing `ted.toml` from the UI: validate the text, back up the old file, write atomically.
//!
//! The file is edited as text, so comments and key order survive untouched.

use crate::config::TedConfig;
use anyhow::{Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

const KEEP_BACKUPS: usize = 10;

#[derive(Debug, Serialize)]
pub struct Loaded {
    pub path: String,
    pub text: String,
    pub sections: Vec<String>,
}

/// Parses and validates configuration text without touching the disk.
pub fn validate_text(text: &str) -> Result<()> {
    TedConfig::parse(text)?.validate()
}

/// Top-level `[section]` / `[[section]]` names, in file order, without duplicates.
pub fn sections(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('[') else {
            continue;
        };
        let rest = rest.trim_start_matches('[');
        let name = rest.split([']', '.']).next().unwrap_or("").trim();
        if !name.is_empty() && !out.iter().any(|s| s == name) {
            out.push(name.to_string());
        }
    }
    out
}

pub fn load(path: &Path) -> Result<Loaded> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("Cannot read {}", path.display()))?;
    Ok(Loaded {
        path: path.display().to_string(),
        sections: sections(&text),
        text,
    })
}

fn backup_dir(path: &Path) -> PathBuf {
    path.parent()
        .unwrap_or_else(|| Path::new("."))
        .join("config-backups")
}

/// Validates `text`, copies the current file to `config-backups/` and replaces it.
/// Returns the backup path (if there was a file to back up).
pub fn save(path: &Path, text: &str) -> Result<Option<PathBuf>> {
    validate_text(text)?;
    let backup = if path.exists() {
        let dir = backup_dir(path);
        std::fs::create_dir_all(&dir)?;
        let stamp = chrono::Local::now().format("%Y%m%dT%H%M%S%.3f");
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("ted.toml");
        let target = dir.join(format!("{name}.{stamp}.bak"));
        std::fs::copy(path, &target).context("Cannot back up the current configuration")?;
        prune(&dir);
        Some(target)
    } else {
        None
    };
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).context("Cannot replace the configuration file")?;
    Ok(backup)
}

fn prune(dir: &Path) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    files.sort();
    if files.len() > KEEP_BACKUPS {
        for old in &files[..files.len() - KEEP_BACKUPS] {
            std::fs::remove_file(old).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = include_str!("../ted.example.toml");

    #[test]
    fn example_is_valid_and_sections_found() {
        validate_text(GOOD).unwrap();
        let s = sections(GOOD);
        assert!(s.contains(&"radar".to_string()));
        assert!(s.contains(&"workflows".to_string()));
    }

    #[test]
    fn invalid_is_rejected_and_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ted.toml");
        std::fs::write(&path, GOOD).unwrap();
        assert!(save(&path, "version = 1\nbogus = true\n").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), GOOD);
        assert!(!backup_dir(&path).exists());
    }

    #[test]
    fn save_backs_up_and_keeps_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ted.toml");
        std::fs::write(&path, GOOD).unwrap();
        let edited = format!("# my note\n{GOOD}");
        let backup = save(&path, &edited).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(backup).unwrap(), GOOD);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
    }
}
