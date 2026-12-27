//! Exact, immutable snapshot that a handoff approval is bound to (ADR 0001 §2.2/§2.3).
//! Read-only: runs `git rev-parse` / `git status` in the recorded worktree and hashes
//! bounded file bytes. Anything unreadable, over budget or ambiguous makes the
//! snapshot `unknown`, which can never be approved. Evidence is local and editable:
//! this binds an approval to what was shown, it is not authentication.
use crate::{agent_inventory::OwnershipView, work::AgentSession};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

const MAX_FILES: usize = 2000;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Snapshot {
    /// `None` when any part is unknown: such a snapshot cannot be approved.
    pub hash: Option<String>,
    pub unknown_reason: Option<&'static str>,
    pub worktree_head: Option<String>,
    pub dirty_fingerprint: Option<String>,
    pub dirty_files: usize,
    pub checkpoint_hash: String,
    pub owner_generation: u64,
    pub source: SourceView,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SourceView {
    pub record_id: String,
    pub external_id: String,
    pub cwd: Option<String>,
    pub ownership: OwnershipView,
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    Sha256::digest(bytes.as_ref())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn git(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// Path + status code + exact content hash of every changed or untracked file.
/// The status text alone is not enough: unchanged status with changed bytes must differ.
fn dirty_fingerprint(cwd: &Path) -> Option<(String, usize)> {
    let status = git(
        cwd,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ],
    )?;
    let mut hasher = Sha256::new();
    let mut files = 0usize;
    let mut total = 0u64;
    for entry in status.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        files += 1;
        if files > MAX_FILES || entry.len() < 4 {
            return None;
        }
        let rel = std::str::from_utf8(&entry[3..]).ok()?;
        let path: PathBuf = cwd.join(rel);
        hasher.update(&entry[..3]);
        hasher.update(rel.as_bytes());
        let meta = std::fs::symlink_metadata(&path);
        match meta {
            Ok(m) if m.is_symlink() => {
                let target = std::fs::read_link(&path).ok()?;
                hasher.update(b"L");
                hasher.update(target.to_string_lossy().as_bytes());
            }
            Ok(m) if m.is_file() => {
                total += m.len();
                if total > MAX_TOTAL_BYTES {
                    return None;
                }
                let mut file = std::fs::File::open(&path).ok()?;
                let mut buf = [0u8; 64 * 1024];
                let mut h = Sha256::new();
                loop {
                    let n = file.read(&mut buf).ok()?;
                    if n == 0 {
                        break;
                    }
                    h.update(&buf[..n]);
                }
                hasher.update(b"F");
                hasher.update(h.finalize());
            }
            // Deleted files have no bytes; the status code records that.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => hasher.update(b"D"),
            _ => return None,
        }
        hasher.update([0]);
    }
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Some((digest, files))
}

pub fn compute(
    state_dir: &Path,
    key: &str,
    source: &AgentSession,
    owner_generation: u64,
) -> Snapshot {
    let cwd = source
        .cwd
        .as_deref()
        .filter(|p| p.is_absolute() && p.is_dir());
    let head = cwd
        .and_then(|p| git(p, &["rev-parse", "--verify", "HEAD"]))
        .and_then(|b| String::from_utf8(b).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let dirty = cwd.and_then(dirty_fingerprint);
    let ownership = crate::agent_inventory::source_ownership(state_dir, key, source);
    let checkpoint_hash = hex(format!("{}\0{}", source.checkpoint, source.next_action));
    let unknown_reason = if cwd.is_none() {
        Some("worktree_unreadable")
    } else if head.is_none() {
        Some("head_unknown")
    } else if dirty.is_none() {
        Some("dirty_fingerprint_unknown")
    } else {
        None
    };
    let (dirty_fingerprint, dirty_files) = match &dirty {
        Some((d, n)) => (Some(d.clone()), *n),
        None => (None, 0),
    };
    let hash = unknown_reason.is_none().then(|| {
        hex(format!(
            "ted-handoff-snapshot-v1\0{key}\0{}\0{}\0{}\0{}\0{}\0{}\0{owner_generation}\0{:?}",
            source.id,
            source.external_id,
            source
                .cwd
                .as_deref()
                .map(|p| p.to_string_lossy())
                .unwrap_or_default(),
            head.as_deref().unwrap_or(""),
            dirty_fingerprint.as_deref().unwrap_or(""),
            checkpoint_hash,
            ownership,
        ))
    });
    Snapshot {
        hash,
        unknown_reason,
        worktree_head: head,
        dirty_fingerprint,
        dirty_files,
        checkpoint_hash,
        owner_generation,
        source: SourceView {
            record_id: source.id.clone(),
            external_id: source.external_id.clone(),
            cwd: source
                .cwd
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            ownership,
        },
    }
}
