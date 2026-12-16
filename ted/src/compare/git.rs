//! Branch information for compared files. The fast path reads `.git`
//! directly (dashboard); the detailed path runs read-only git commands.

use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

#[derive(Debug, Serialize, Clone, Default)]
pub struct GitInfo {
    pub root: Option<PathBuf>,
    pub branch: Option<String>,
    pub commit: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    /// The compared file has uncommitted changes.
    pub dirty: bool,
    pub error: Option<String>,
}

/// Repository root and git directory of `path`.
fn find_repo(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut dir = if path.is_dir() { path } else { path.parent()? };
    loop {
        let dot = dir.join(".git");
        if dot.is_dir() {
            return Some((dir.to_path_buf(), dot));
        }
        if dot.is_file() {
            let text = std::fs::read_to_string(&dot).ok()?;
            let target = text.trim().strip_prefix("gitdir:")?.trim();
            let gitdir = dir.join(target);
            return Some((dir.to_path_buf(), gitdir));
        }
        dir = dir.parent()?;
    }
}

/// Branch and commit from `.git` files only (no process).
pub fn fast(path: &Path) -> GitInfo {
    let Some((root, gitdir)) = find_repo(path) else {
        return GitInfo::default();
    };
    let common = std::fs::read_to_string(gitdir.join("commondir"))
        .map(|c| gitdir.join(c.trim()))
        .unwrap_or_else(|_| gitdir.clone());
    let head = std::fs::read_to_string(gitdir.join("HEAD")).unwrap_or_default();
    let head = head.trim();
    let (branch, commit) = match head.strip_prefix("ref: ") {
        Some(reference) => {
            let commit = std::fs::read_to_string(common.join(reference))
                .ok()
                .map(|c| c.trim().to_string())
                .or_else(|| {
                    std::fs::read_to_string(common.join("packed-refs"))
                        .ok()?
                        .lines()
                        .find_map(|l| {
                            let (hash, name) = l.split_once(' ')?;
                            (name == reference).then(|| hash.to_string())
                        })
                });
            (
                Some(reference.trim_start_matches("refs/heads/").to_string()),
                commit,
            )
        }
        None if !head.is_empty() => (None, Some(head.to_string())),
        None => (None, None),
    };
    GitInfo {
        root: Some(root),
        branch,
        commit: commit.map(|c| c.chars().take(10).collect()),
        ..GitInfo::default()
    }
}

async fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let run = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(10), run).await {
        Ok(Ok(out)) if out.status.success() => {
            Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
        }
        Ok(Ok(out)) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Ok(Err(e)) => Err(format!("git çalıştırılamadı: {e}")),
        Err(_) => Err("git zaman aşımı".into()),
    }
}

/// Branch, commit, ahead/behind of upstream and whether `file` is modified.
pub async fn detail(file: &Path) -> GitInfo {
    let mut info = fast(file);
    let Some(root) = info.root.clone() else {
        return info;
    };
    if let Ok(counts) = git(
        &root,
        &["rev-list", "--left-right", "--count", "HEAD...@{u}"],
    )
    .await
    {
        let mut parts = counts.split_whitespace().map(|n| n.parse().ok());
        info.ahead = parts.next().flatten();
        info.behind = parts.next().flatten();
    }
    match git(&root, &["status", "--porcelain", "--"]).await {
        Ok(status) => {
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(file)
                .to_string_lossy()
                .replace('\\', "/");
            info.dirty = status
                .lines()
                .any(|l| l.get(3..).is_some_and(|p| p.trim_matches('"') == rel));
        }
        Err(e) => info.error = Some(e),
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_branch_and_packed_commit() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join(".git");
        std::fs::create_dir_all(git.join("refs/heads")).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/release/r1\n").unwrap();
        std::fs::write(
            git.join("packed-refs"),
            "# pack\n0123456789abcdef0123 refs/heads/release/r1\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let info = fast(&dir.path().join("src/app.yml"));
        assert_eq!(info.branch.as_deref(), Some("release/r1"));
        assert_eq!(info.commit.as_deref(), Some("0123456789"));
    }
}

/// Changes, branches and state of a repository for the git dialogs.
#[derive(Debug, Serialize, Default)]
pub struct RepoState {
    pub root: PathBuf,
    pub branch: Option<String>,
    pub local: Vec<String>,
    pub remote: Vec<String>,
    /// `git status --porcelain` lines: (code, path).
    pub changes: Vec<(String, String)>,
    pub conflicts: bool,
}

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum GitAction {
    Fetch,
    /// Switch to a local branch or `origin/<name>` (creates a tracking branch).
    Checkout {
        branch: String,
    },
    /// Create a branch from the current commit and switch to it (changes move along).
    Branch {
        branch: String,
    },
    /// Commit only the given files. Never pushes.
    Commit {
        files: Vec<String>,
        message: String,
    },
}

fn err(e: String) -> anyhow::Error {
    anyhow::anyhow!(e)
}

pub fn repo_root(file: &Path) -> anyhow::Result<PathBuf> {
    find_repo(file)
        .map(|(root, _)| root)
        .ok_or_else(|| anyhow::anyhow!("{} bir git deposunda değil", file.display()))
}

fn parse_status(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter(|l| l.len() > 3)
        .map(|l| (l[..2].to_string(), l[3..].trim_matches('"').to_string()))
        .collect()
}

pub async fn state(root: &Path) -> anyhow::Result<RepoState> {
    let refs = git(
        root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes/origin",
        ],
    )
    .await
    .map_err(err)?;
    let mut s = RepoState {
        root: root.to_path_buf(),
        branch: fast(root).branch,
        ..RepoState::default()
    };
    for r in refs.lines() {
        if let Some(b) = r.strip_prefix("refs/heads/") {
            s.local.push(b.into());
        } else if let Some(b) = r.strip_prefix("refs/remotes/")
            && b != "origin/HEAD"
        {
            s.remote.push(b.into());
        }
    }
    s.changes = parse_status(
        &git(root, &["status", "--porcelain", "--untracked-files=all"])
            .await
            .map_err(err)?,
    );
    s.conflicts = s
        .changes
        .iter()
        .any(|(c, _)| matches!(c.as_str(), "UU" | "AA" | "DD" | "AU" | "UA" | "DU" | "UD"));
    Ok(s)
}

async fn valid_branch_name(root: &Path, name: &str) -> anyhow::Result<()> {
    if name.is_empty() || name.starts_with('-') || name.len() > 200 {
        anyhow::bail!("Geçersiz branch adı");
    }
    git(root, &["check-ref-format", "--branch", name])
        .await
        .map(|_| ())
        .map_err(|_| anyhow::anyhow!("Geçersiz branch adı: {name}"))
}

/// Runs one git action. Never pushes, pulls, stashes or discards changes.
pub async fn run(root: &Path, action: &GitAction) -> anyhow::Result<String> {
    match action {
        GitAction::Fetch => {
            git(root, &["fetch", "--prune", "origin"])
                .await
                .map_err(err)?;
            Ok("origin fetch edildi".into())
        }
        GitAction::Checkout { branch } => {
            let current = state(root).await?;
            if !current.changes.is_empty() {
                anyhow::bail!(
                    "Repoda commitlenmemiş veya takipsiz dosya var; önce commitleyin (otomatik stash yapılmaz)"
                );
            }
            if let Some(name) = branch.strip_prefix("origin/") {
                valid_branch_name(root, name).await?;
                if current.local.iter().any(|b| b == name) {
                    anyhow::bail!("{name} yerelde zaten var; yerel branch'i seçin");
                }
                git(root, &["switch", "-c", name, "--track", branch])
                    .await
                    .map_err(err)?;
                Ok(format!(
                    "{name} oluşturuldu ve geçildi ({branch} takip ediliyor)"
                ))
            } else {
                valid_branch_name(root, branch).await?;
                if !current.local.iter().any(|b| b == branch) {
                    anyhow::bail!("{branch} yerelde yok");
                }
                git(root, &["switch", branch]).await.map_err(err)?;
                Ok(format!("{branch} branch'ine geçildi"))
            }
        }
        GitAction::Branch { branch } => {
            valid_branch_name(root, branch).await?;
            let current = state(root).await?;
            if current.local.iter().any(|b| b == branch) {
                anyhow::bail!("{branch} zaten var");
            }
            git(root, &["switch", "-c", branch]).await.map_err(err)?;
            Ok(format!("{branch} açıldı; değişiklikler yeni branch'te"))
        }
        GitAction::Commit { files, message } => {
            if message.trim().is_empty() || message.len() > 2000 {
                anyhow::bail!("Commit mesajı gerekli");
            }
            if files.is_empty() {
                anyhow::bail!("Commitlenecek dosya seçilmedi");
            }
            let current = state(root).await?;
            if current.branch.is_none() {
                anyhow::bail!("Detached HEAD üzerinde commit yapılmaz; önce branch açın");
            }
            if current.conflicts {
                anyhow::bail!("Çözülmemiş conflict var");
            }
            let changed: Vec<&String> = current.changes.iter().map(|(_, p)| p).collect();
            if let Some(f) = files.iter().find(|f| !changed.contains(f)) {
                anyhow::bail!("{f} değişmiş dosyalar arasında yok");
            }
            let mut add = vec!["add", "--"];
            add.extend(files.iter().map(String::as_str));
            git(root, &add).await.map_err(err)?;
            let mut commit = vec!["commit", "-m", message.as_str(), "--only", "--"];
            commit.extend(files.iter().map(String::as_str));
            git(root, &commit).await.map_err(err)?;
            Ok(format!(
                "{} dosya commitlendi (push yapılmadı)",
                files.len()
            ))
        }
    }
}
