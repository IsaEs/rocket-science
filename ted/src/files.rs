//! Read-only view of the files TED keeps for agents and analysis.
//!
//! Only a fixed set of entries under the state folder is reachable (review tasks, story work
//! folders, agent run logs, analyzer reports). Settings and the daemon token are never exposed.
//! Paths are relative to the state folder, use `/`, and may not contain `..`.

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::path::{Component, Path, PathBuf};

/// Top-level entries of the state folder that the viewer may show.
pub const ROOTS: &[&str] = &[
    "review-tasks",
    "work",
    "agent-runs",
    "analyzer-reports.json",
    "analyzer-queries.json",
];

/// A text read returns at most this many bytes (the tail when the file is bigger).
const MAX_READ: u64 = 512 * 1024;

#[derive(Serialize, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    /// Unix seconds.
    pub modified: u64,
}

#[derive(Serialize, Debug)]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
}

#[derive(Serialize, Debug)]
pub struct Content {
    pub path: String,
    pub size: u64,
    pub modified: u64,
    pub text: String,
    /// True when only the end of a big file is returned.
    pub truncated: bool,
    pub binary: bool,
}

fn unix(time: std::io::Result<std::time::SystemTime>) -> u64 {
    time.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// Turn a relative viewer path into a real one, refusing anything outside the allowed roots.
pub fn resolve(state_dir: &Path, rel: &str) -> Result<PathBuf> {
    let mut parts = Vec::new();
    for piece in rel.split(['/', '\\']).filter(|p| !p.is_empty()) {
        if piece == "." {
            continue;
        }
        if piece == ".." || piece.contains(':') || piece.contains('\0') {
            bail!("Geçersiz yol");
        }
        parts.push(piece);
    }
    let Some(first) = parts.first() else {
        return Ok(state_dir.to_path_buf());
    };
    if !ROOTS.contains(first) {
        bail!("Bu klasör görüntülenemez");
    }
    let mut path = state_dir.to_path_buf();
    for p in &parts {
        path.push(p);
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("Geçersiz yol");
    }
    // A link inside the state folder must not lead out of it.
    if let (Ok(real), Ok(base)) = (path.canonicalize(), state_dir.canonicalize()) {
        ensure!(real.starts_with(&base), "Geçersiz yol");
    }
    Ok(path)
}

pub fn list(state_dir: &Path, rel: &str) -> Result<Listing> {
    let path = resolve(state_dir, rel)?;
    let at_top = path == state_dir;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&path).with_context(|| format!("{rel}: klasör okunamadı"))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if at_top && !ROOTS.contains(&name.as_str()) {
            continue;
        }
        let meta = entry.metadata()?;
        entries.push(Entry {
            name,
            dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified: unix(meta.modified()),
        });
    }
    // Newest first: the run you just started is what you look for.
    entries.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then(b.modified.cmp(&a.modified))
            .then(a.name.cmp(&b.name))
    });
    Ok(Listing {
        path: rel.trim_matches('/').to_string(),
        entries,
    })
}

pub fn read(state_dir: &Path, rel: &str) -> Result<Content> {
    use std::io::{Read, Seek, SeekFrom};
    let path = resolve(state_dir, rel)?;
    if !path.is_file() {
        bail!("{rel}: dosya bulunamadı");
    }
    let mut file = std::fs::File::open(&path)?;
    let meta = file.metadata()?;
    let size = meta.len();
    let truncated = size > MAX_READ;
    if truncated {
        file.seek(SeekFrom::Start(size - MAX_READ))?;
    }
    let mut bytes = Vec::new();
    file.take(MAX_READ).read_to_end(&mut bytes)?;
    let binary = bytes.contains(&0);
    let text = if binary {
        String::new()
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok(Content {
        path: rel.trim_matches('/').to_string(),
        size,
        modified: unix(meta.modified()),
        text,
        truncated,
        binary,
    })
}

/// Open a folder (or the folder of a file) in the system file manager.
pub fn open_folder(state_dir: &Path, rel: &str) -> Result<()> {
    let mut path = resolve(state_dir, rel)?;
    if path.is_file() {
        path.pop();
    }
    if !path.is_dir() {
        bail!("{rel}: klasör bulunamadı");
    }
    #[cfg(windows)]
    let result = crate::background_process::command("explorer")
        .arg(&path)
        .spawn();
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(&path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = std::process::Command::new("xdg-open")
        .arg(&path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    result.map(|_| ()).context("Klasör açılamadı")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("review-tasks/r1")).unwrap();
        std::fs::write(dir.path().join("review-tasks/r1/TASK.md"), "# Görev").unwrap();
        std::fs::write(dir.path().join("settings.json"), "secret").unwrap();
        std::fs::write(dir.path().join("daemon.url"), "http://x#token=abc").unwrap();
        dir
    }

    #[test]
    fn top_level_shows_only_allowed_roots() {
        let dir = setup();
        let names: Vec<_> = list(dir.path(), "")
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, vec!["review-tasks"]);
    }

    #[test]
    fn refuses_escapes_and_secrets() {
        let dir = setup();
        for bad in [
            "settings.json",
            "daemon.url",
            "../x",
            "review-tasks/../settings.json",
            "/etc/passwd",
            "C:/x",
        ] {
            assert!(read(dir.path(), bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_text_and_truncates_big_files() {
        let dir = setup();
        assert_eq!(
            read(dir.path(), "review-tasks/r1/TASK.md").unwrap().text,
            "# Görev"
        );
        let big = "x".repeat(MAX_READ as usize + 10);
        std::fs::write(dir.path().join("review-tasks/r1/agent-1.log"), &big).unwrap();
        let c = read(dir.path(), "review-tasks/r1/agent-1.log").unwrap();
        assert!(c.truncated);
        assert_eq!(c.text.len() as u64, MAX_READ);
    }
}
