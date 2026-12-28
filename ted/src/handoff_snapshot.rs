//! Exact, immutable snapshot that a handoff approval is bound to (ADR 0001 §2.2/§2.3).
//! Read-only: runs `git rev-parse` / `git status` in the recorded worktree and hashes
//! bounded file bytes. Anything unreadable, over budget or ambiguous makes the
//! snapshot `unknown`, which can never be approved. Evidence is local and editable:
//! this binds an approval to what was shown, it is not authentication.
use crate::{agent_inventory::OwnershipView, work::AgentSession};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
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

const GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const MAX_GIT_OUTPUT: u64 = 8 * 1024 * 1024;

/// Canonical repository root of `cwd` (symlinks, junctions, drive aliases and case resolved),
/// or `None` when it is not a verifiable Git checkout.
pub fn canonical_toplevel(cwd: &Path) -> Option<PathBuf> {
    let raw = git(cwd, &["rev-parse", "--show-toplevel"])?;
    let text = String::from_utf8(raw).ok()?;
    let text = text.trim();
    (!text.is_empty())
        .then(|| std::fs::canonicalize(text).ok())
        .flatten()
}

/// Read-only git call with a hard time and output budget; failure or overrun is `None`.
fn git(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut command = Command::new("git");
    // Inherited repository selectors (GIT_DIR, GIT_WORK_TREE, GIT_INDEX_FILE, ...) would
    // silently point the evidence at another repository: only `-C <dir>` may choose it.
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(&name);
        }
    }
    let mut child = command
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let ok = (&mut stdout)
            .take(MAX_GIT_OUTPUT + 1)
            .read_to_end(&mut out)
            .is_ok()
            && out.len() as u64 <= MAX_GIT_OUTPUT;
        ok.then_some(out)
    });
    let deadline = std::time::Instant::now() + GIT_TIMEOUT;
    let status = loop {
        match child.try_wait().ok()? {
            Some(status) => break status,
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(std::time::Duration::from_millis(10)),
        }
    };
    let out = reader.join().ok()??;
    status.success().then_some(out)
}

/// Path + status code + exact content hash of every changed or untracked file.
/// The status text alone is not enough: unchanged status with changed bytes must differ.
fn dirty_fingerprint(top: &Path) -> Option<(String, usize)> {
    // Every Git call runs at the verified repository root, never at a subdirectory: a nested
    // cwd would list only its own part of the index and miss staged changes in siblings.
    let cwd = top;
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
    // Exact staged index entries (mode, blob id, stage, path): the same worktree bytes with a
    // different staged blob must differ. Any unmerged stage (non-zero) cannot be approved.
    // `assume-unchanged` (`h`) and `skip-worktree` (`S`) entries hide changes from `git status`:
    // an index with any such flag cannot be bound by this evidence and fails closed.
    let tagged = git(cwd, &["ls-files", "-v", "-z"])?;
    if tagged
        .split(|b| *b == 0)
        .filter(|e| !e.is_empty())
        .any(|e| e.first() != Some(&b'H'))
    {
        return None;
    }
    let staged = git(cwd, &["ls-files", "-s", "-z"])?;
    for entry in staged.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let meta = entry.split(|b| *b == b'\t').next()?;
        let mut parts = meta.split(|b| *b == b' ');
        let (_mode, _blob, stage) = (parts.next()?, parts.next()?, parts.next()?);
        if stage != b"0" {
            return None;
        }
    }
    hasher.update(b"S");
    hasher.update(&staged);
    // Status paths are relative to the repository root, not to a subdirectory cwd. Files are
    // read through a capability handle on that root: a path that would leave it (a symlinked
    // parent or a retarget mid-read) fails closed instead of being followed.
    let root = Dir::open_ambient_dir(top, ambient_authority()).ok()?;
    let mut files = 0usize;
    let mut total = 0u64;
    for entry in status.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        files += 1;
        if files > MAX_FILES || entry.len() < 4 {
            return None;
        }
        let rel = std::str::from_utf8(&entry[3..]).ok()?;
        hasher.update(&entry[..3]);
        hasher.update(rel.as_bytes());
        let meta = root.symlink_metadata(rel);
        match meta {
            Ok(m) if m.is_symlink() => {
                let target = root.read_link(rel).ok()?;
                hasher.update(b"L");
                hasher.update(target.to_string_lossy().as_bytes());
            }
            Ok(m) if m.is_file() => {
                total += m.len();
                if total > MAX_TOTAL_BYTES {
                    return None;
                }
                let mut options = OpenOptions::new();
                options.read(true).follow(FollowSymlinks::No);
                let file = root.open_with(rel, &options).ok()?;
                // The opened handle must still be the regular file that was checked.
                if !file.metadata().ok()?.is_file() {
                    return None;
                }
                let before = total - m.len();
                let mut limited = file.take(MAX_TOTAL_BYTES.saturating_sub(before) + 1);
                let mut buf = [0u8; 64 * 1024];
                let mut h = Sha256::new();
                let mut read = 0u64;
                loop {
                    let n = limited.read(&mut buf).ok()?;
                    if n == 0 {
                        break;
                    }
                    read += n as u64;
                    if before + read > MAX_TOTAL_BYTES {
                        return None;
                    }
                    h.update(&buf[..n]);
                }
                if read != m.len() {
                    // The file changed while it was read.
                    return None;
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
    // One verified root for all evidence; it must be the same before and after the reads.
    let root = cwd.and_then(canonical_toplevel);
    let dirty = root.as_deref().and_then(dirty_fingerprint);
    let dirty = dirty.filter(|_| cwd.and_then(canonical_toplevel) == root);
    let text = |args: &[&str]| {
        cwd.and_then(|p| git(p, args))
            .and_then(|b| String::from_utf8(b).ok())
            .map(|s| s.trim().to_string())
    };
    let toplevel = text(&["rev-parse", "--show-toplevel"]);
    // `branch --show-current` succeeds with empty output on a detached HEAD (a stable,
    // explicit state); a failing command is unknown, never silently "detached".
    let branch = text(&["branch", "--show-current"]);
    let ownership = crate::agent_inventory::source_ownership(state_dir, key, source);
    let checkpoint_hash = hex(format!("{}\0{}", source.checkpoint, source.next_action));
    let unknown_reason = if cwd.is_none() {
        Some("worktree_unreadable")
    } else if head.is_none() {
        Some("head_unknown")
    } else if toplevel.as_deref().is_none_or(str::is_empty) {
        Some("repository_identity_unknown")
    } else if branch.is_none() {
        Some("branch_unknown")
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
            "ted-handoff-snapshot-v1\0{key}\0{}\0{}\0{}\0{}\0{}\0{}\0{owner_generation}\0{}\0{}\0{:?}",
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
            toplevel.as_deref().unwrap_or(""),
            branch.as_deref().unwrap_or(""),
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

/// Final approval token: the source snapshot plus the exact reviewed payload (context
/// text, repo, branch) and the target intent. A token for one context never authorizes another.
pub fn approval_token(
    snapshot_hash: &str,
    context: &str,
    repo: &str,
    branch: &str,
    target: &str,
) -> String {
    hex(format!(
        "ted-handoff-approval-v1\0{snapshot_hash}\0{}\0{repo}\0{branch}\0{target}",
        hex(context)
    ))
}
