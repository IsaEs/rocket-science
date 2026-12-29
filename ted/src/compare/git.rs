//! Branch information for compared files. The fast path reads `.git`
//! directly (dashboard); the detailed path runs read-only git commands.

use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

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
pub(crate) fn find_repo(path: &Path) -> Option<(PathBuf, PathBuf)> {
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
    let run = crate::background_process::async_tool_command("git")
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
/// The two git calls run side by side and `status` only looks at the one file.
pub async fn detail(file: &Path) -> GitInfo {
    let mut info = fast(file);
    let Some(root) = info.root.clone() else {
        return info;
    };
    let rel = file
        .strip_prefix(&root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/");
    let status_args = [
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--",
        rel.as_str(),
    ];
    let (counts, status) = tokio::join!(
        git(
            &root,
            &["rev-list", "--left-right", "--count", "HEAD...@{u}"]
        ),
        git(&root, &status_args)
    );
    if let Ok(counts) = counts {
        let mut parts = counts.split_whitespace().map(|n| n.parse().ok());
        info.ahead = parts.next().flatten();
        info.behind = parts.next().flatten();
    }
    match status {
        Ok(status) => info.dirty = !status.trim().is_empty(),
        Err(e) => info.error = Some(e),
    }
    info
}

/// Commit a ref (branch, tag, `origin/x`, hash) points to, read from `.git`
/// without a process; falls back to `git rev-parse`.
pub fn resolve_ref(root: &Path, gitdir: &Path, name: &str) -> Option<String> {
    let common = std::fs::read_to_string(gitdir.join("commondir"))
        .map(|c| gitdir.join(c.trim()))
        .unwrap_or_else(|_| gitdir.to_path_buf());
    let candidates = [
        name.to_string(),
        format!("refs/{name}"),
        format!("refs/heads/{name}"),
        format!("refs/tags/{name}"),
        format!("refs/remotes/{name}"),
    ];
    let packed = std::fs::read_to_string(common.join("packed-refs")).unwrap_or_default();
    for c in &candidates {
        if !c.starts_with("refs/") {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(common.join(c)) {
            let t = text.trim();
            if t.len() >= 40 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Some(t.to_string());
            }
        }
        let mut found = None;
        for line in packed.lines() {
            if let Some((hash, n)) = line.split_once(' ')
                && n == c
            {
                found = Some(hash.to_string());
            } else if let Some(peeled) = line.strip_prefix('^')
                && found.is_some()
            {
                found = Some(peeled.to_string());
                break;
            } else if found.is_some() {
                break;
            }
        }
        if found.is_some() {
            return found;
        }
    }
    let out = crate::background_process::tool_command("git")
        .arg("-C")
        .arg(root)
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{name}^{{commit}}"),
        ])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|h| !h.is_empty())
}

/// Content of `rel` at commit `sha`; `None` when the file is not there.
pub fn show(root: &Path, sha: &str, rel: &str) -> Option<String> {
    let out = crate::background_process::tool_command("git")
        .arg("-C")
        .arg(root)
        .arg("show")
        .arg(format!("{sha}:{rel}"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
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
    /// Paths with unresolved conflicts.
    pub conflict_files: Vec<String>,
    /// `git stash list`, newest first.
    pub stashes: Vec<Stash>,
    /// A merge, rebase, cherry-pick or revert is in progress.
    pub operation: Option<String>,
}

#[derive(Debug, serde::Serialize, Clone)]
pub struct Stash {
    pub index: usize,
    pub message: String,
}

fn is_conflict_code(code: &str) -> bool {
    matches!(code, "UU" | "AA" | "DD" | "AU" | "UA" | "DU" | "UD")
}

/// What git is in the middle of, from the marker files in the git directory.
fn operation(root: &Path) -> Option<String> {
    let (_, gitdir) = find_repo(root)?;
    [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ]
    .iter()
    .find(|(f, _)| gitdir.join(f).exists())
    .map(|(_, n)| n.to_string())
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
    /// Stash tracked and untracked changes (all, or only `files`).
    Stash {
        #[serde(default)]
        message: String,
        #[serde(default)]
        files: Vec<String>,
    },
    /// Apply a stash (`pop` also drops it when it applied cleanly).
    StashApply {
        index: usize,
        pop: bool,
    },
    StashDrop {
        index: usize,
    },
    /// Take one side of a conflicted file as a whole and mark it resolved.
    ResolveFile {
        file: String,
        take: Side,
    },
    /// Resolve the conflict blocks of a file, one choice per block, and mark it resolved.
    ResolveBlocks {
        file: String,
        choices: Vec<Choice>,
    },
}

#[derive(Debug, serde::Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// The current branch.
    Ours,
    /// The branch or stash being merged or applied.
    Theirs,
}

#[derive(Debug, serde::Deserialize, serde::Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Ours,
    Theirs,
    /// Ours, then theirs.
    Both,
    /// Theirs, then ours.
    BothReversed,
    /// Drop the block.
    Neither,
}

/// A conflicted file split into plain text and conflict blocks.
#[derive(Debug, serde::Serialize, PartialEq, Eq, Clone)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Segment {
    Text {
        lines: Vec<String>,
    },
    Conflict {
        ours: Vec<String>,
        theirs: Vec<String>,
        base: Vec<String>,
    },
}

pub fn parse_conflicts(text: &str) -> anyhow::Result<Vec<Segment>> {
    #[derive(PartialEq)]
    enum Part {
        Plain,
        Ours,
        Base,
        Theirs,
    }
    let mut out: Vec<Segment> = Vec::new();
    let mut plain = Vec::new();
    let (mut ours, mut theirs, mut base) = (Vec::new(), Vec::new(), Vec::new());
    let mut part = Part::Plain;
    for line in text.lines() {
        match part {
            Part::Plain if line.starts_with("<<<<<<< ") || line == "<<<<<<<" => {
                if !plain.is_empty() {
                    out.push(Segment::Text {
                        lines: std::mem::take(&mut plain),
                    });
                }
                part = Part::Ours;
            }
            Part::Plain => plain.push(line.to_string()),
            Part::Ours if line.starts_with("|||||||") => part = Part::Base,
            Part::Ours | Part::Base if line == "=======" => part = Part::Theirs,
            Part::Ours => ours.push(line.to_string()),
            Part::Base => base.push(line.to_string()),
            Part::Theirs if line.starts_with(">>>>>>>") => {
                out.push(Segment::Conflict {
                    ours: std::mem::take(&mut ours),
                    theirs: std::mem::take(&mut theirs),
                    base: std::mem::take(&mut base),
                });
                part = Part::Plain;
            }
            Part::Theirs => theirs.push(line.to_string()),
        }
    }
    if part != Part::Plain {
        anyhow::bail!("Conflict işaretleri bozuk (kapanmamış blok)");
    }
    if !plain.is_empty() {
        out.push(Segment::Text { lines: plain });
    }
    Ok(out)
}

/// The file text with every conflict block replaced by its choice.
pub fn resolve_blocks(text: &str, choices: &[Choice]) -> anyhow::Result<String> {
    let segments = parse_conflicts(text)?;
    let blocks = segments
        .iter()
        .filter(|s| matches!(s, Segment::Conflict { .. }))
        .count();
    if blocks != choices.len() {
        anyhow::bail!("{blocks} conflict bloğu var, {} seçim geldi", choices.len());
    }
    let mut lines: Vec<&str> = Vec::new();
    let mut next = 0;
    for segment in &segments {
        match segment {
            Segment::Text { lines: l } => lines.extend(l.iter().map(String::as_str)),
            Segment::Conflict { ours, theirs, .. } => {
                let (o, t) = (
                    ours.iter().map(String::as_str),
                    theirs.iter().map(String::as_str),
                );
                match choices[next] {
                    Choice::Ours => lines.extend(o),
                    Choice::Theirs => lines.extend(t),
                    Choice::Both => lines.extend(o.chain(t)),
                    Choice::BothReversed => lines.extend(t.chain(o)),
                    Choice::Neither => {}
                }
                next += 1;
            }
        }
    }
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = lines.join(eol);
    if text.ends_with('\n') && !lines.is_empty() {
        out.push_str(eol);
    }
    Ok(out)
}

/// A conflicted path that exists inside the repository (no `..`, no absolute paths).
fn conflict_path(root: &Path, current: &RepoState, file: &str) -> anyhow::Result<PathBuf> {
    if !current.conflict_files.iter().any(|f| f == file) || file.contains("..") {
        anyhow::bail!("{file} çözülmemiş conflict dosyaları arasında yok");
    }
    Ok(root.join(file))
}

/// Raw text of a conflicted file.
pub async fn conflict_text(root: &Path, file: &str) -> anyhow::Result<String> {
    let current = state(root).await?;
    let path = conflict_path(root, &current, file)?;
    std::fs::read_to_string(&path).map_err(|e| anyhow::anyhow!("{file} okunamadı: {e}"))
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
    s.conflict_files = s
        .changes
        .iter()
        .filter(|(c, _)| is_conflict_code(c))
        .map(|(_, p)| p.clone())
        .collect();
    s.conflicts = !s.conflict_files.is_empty();
    s.operation = operation(root);
    if let Ok(list) = git(root, &["stash", "list", "--format=%gs"]).await {
        s.stashes = list
            .lines()
            .enumerate()
            .map(|(index, message)| Stash {
                index,
                message: message.to_string(),
            })
            .collect();
    }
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

/// Runs one git action. Never pushes or pulls; stashes, applies and resolves only on request.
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
                    "Repoda commitlenmemiş veya takipsiz dosya var; önce commitleyin veya Stash'leyin (otomatik stash yapılmaz)"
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
        GitAction::Stash { message, files } => {
            let current = state(root).await?;
            if current.conflicts {
                anyhow::bail!("Çözülmemiş conflict varken stash yapılamaz; önce çözün");
            }
            if current.changes.is_empty() {
                anyhow::bail!("Stash'lenecek değişiklik yok");
            }
            if message.len() > 500 {
                anyhow::bail!("Stash mesajı çok uzun");
            }
            let changed: Vec<&String> = current.changes.iter().map(|(_, p)| p).collect();
            if let Some(f) = files.iter().find(|f| !changed.contains(f)) {
                anyhow::bail!("{f} değişmiş dosyalar arasında yok");
            }
            let mut args = vec!["stash", "push", "--include-untracked"];
            if !message.trim().is_empty() {
                args.extend(["-m", message.as_str()]);
            }
            if !files.is_empty() {
                args.push("--");
                args.extend(files.iter().map(String::as_str));
            }
            git(root, &args).await.map_err(err)?;
            Ok("Değişiklikler stash'lendi".into())
        }
        GitAction::StashApply { index, pop } => {
            let current = state(root).await?;
            if !current.stashes.iter().any(|s| s.index == *index) {
                anyhow::bail!("stash@{{{index}}} yok");
            }
            let name = format!("stash@{{{index}}}");
            let verb = if *pop { "pop" } else { "apply" };
            match git(root, &["stash", verb, &name]).await {
                Ok(_) => Ok(if *pop {
                    format!("{name} uygulandı ve silindi")
                } else {
                    format!("{name} uygulandı (stash saklandı)")
                }),
                Err(e) => {
                    // A conflicting apply leaves markers in the files; the stash is kept.
                    let after = state(root).await?;
                    if after.conflicts {
                        Ok(format!(
                            "{name} conflict ile uygulandı ({} dosya); stash silinmedi. Conflict'leri çözün.",
                            after.conflict_files.len()
                        ))
                    } else {
                        Err(err(e))
                    }
                }
            }
        }
        GitAction::StashDrop { index } => {
            let current = state(root).await?;
            if !current.stashes.iter().any(|s| s.index == *index) {
                anyhow::bail!("stash@{{{index}}} yok");
            }
            git(root, &["stash", "drop", &format!("stash@{{{index}}}")])
                .await
                .map_err(err)?;
            Ok(format!("stash@{{{index}}} silindi"))
        }
        GitAction::ResolveFile { file, take } => {
            let current = state(root).await?;
            conflict_path(root, &current, file)?;
            let flag = if *take == Side::Ours {
                "--ours"
            } else {
                "--theirs"
            };
            if git(root, &["checkout", flag, "--", file]).await.is_ok() {
                git(root, &["add", "--", file]).await.map_err(err)?;
            } else {
                // The chosen side deleted the file.
                git(root, &["rm", "-f", "--", file]).await.map_err(err)?;
            }
            Ok(format!(
                "{file}: {} tarafı alındı",
                if *take == Side::Ours {
                    "bizim"
                } else {
                    "gelen"
                }
            ))
        }
        GitAction::ResolveBlocks { file, choices } => {
            let current = state(root).await?;
            let path = conflict_path(root, &current, file)?;
            let text = std::fs::read_to_string(&path)
                .map_err(|e| anyhow::anyhow!("{file} okunamadı: {e}"))?;
            let resolved = resolve_blocks(&text, choices)?;
            std::fs::write(&path, resolved)
                .map_err(|e| anyhow::anyhow!("{file} yazılamadı: {e}"))?;
            git(root, &["add", "--", file]).await.map_err(err)?;
            Ok(format!("{file} çözüldü ve işaretlendi (commitlenmedi)"))
        }
    }
}

/// What an action would do, without changing anything (for `--dry-run` and the confirm step).
pub async fn preview(root: &Path, action: &GitAction) -> anyhow::Result<serde_json::Value> {
    use serde_json::json;
    let current = state(root).await?;
    Ok(match action {
        GitAction::Stash { files, .. } => {
            if current.conflicts {
                anyhow::bail!("Çözülmemiş conflict varken stash yapılamaz; önce çözün");
            }
            let all: Vec<&String> = current.changes.iter().map(|(_, p)| p).collect();
            let chosen: Vec<&String> = if files.is_empty() {
                all.clone()
            } else {
                files.iter().collect()
            };
            if let Some(f) = chosen.iter().find(|f| !all.contains(f)) {
                anyhow::bail!("{f} değişmiş dosyalar arasında yok");
            }
            json!({ "action": "stash", "files": chosen, "untracked_included": true })
        }
        GitAction::StashApply { index, pop } => {
            if !current.stashes.iter().any(|s| s.index == *index) {
                anyhow::bail!("stash@{{{index}}} yok");
            }
            let name = format!("stash@{{{index}}}");
            let mut files: Vec<String> = git(root, &["stash", "show", "--name-only", &name])
                .await
                .map_err(err)?
                .lines()
                .map(str::to_string)
                .collect();
            if let Ok(untracked) = git(
                root,
                &["show", "--name-only", "--format=", &format!("{name}^3")],
            )
            .await
            {
                files.extend(untracked.lines().map(str::to_string));
            }
            // Files the stash touches that also have changes now can conflict.
            let dirty: Vec<&String> = current.changes.iter().map(|(_, p)| p).collect();
            let overlap: Vec<&String> = files.iter().filter(|f| dirty.contains(f)).collect();
            json!({ "action": if *pop { "pop" } else { "apply" }, "stash": name, "files": files, "may_conflict": overlap })
        }
        GitAction::StashDrop { index } => {
            let Some(stash) = current.stashes.iter().find(|s| s.index == *index) else {
                anyhow::bail!("stash@{{{index}}} yok");
            };
            json!({ "action": "drop", "stash": format!("stash@{{{index}}}"), "message": stash.message })
        }
        GitAction::ResolveFile { file, take } => {
            conflict_path(root, &current, file)?;
            json!({ "action": "resolve_file", "file": file, "take": if *take == Side::Ours { "ours" } else { "theirs" } })
        }
        GitAction::ResolveBlocks { file, choices } => {
            let path = conflict_path(root, &current, file)?;
            let text = std::fs::read_to_string(&path)
                .map_err(|e| anyhow::anyhow!("{file} okunamadı: {e}"))?;
            let resolved = resolve_blocks(&text, choices)?;
            json!({ "action": "resolve_blocks", "file": file, "choices": choices.len(), "lines_after": resolved.lines().count() })
        }
        _ => anyhow::bail!("Bu eylem için önizleme yok"),
    })
}

#[cfg(test)]
mod conflict_tests {
    use super::*;

    const TEXT: &str = "a: 1\n<<<<<<< HEAD\nb: 2\n=======\nb: 3\n>>>>>>> stash\nc: 4\n<<<<<<< HEAD\nd: 5\n||||||| base\nd: 0\n=======\nd: 6\n>>>>>>> stash\n";

    #[test]
    fn parses_blocks_with_and_without_base() {
        let s = parse_conflicts(TEXT).unwrap();
        assert_eq!(s.len(), 4);
        assert!(matches!(&s[3], Segment::Conflict { base, .. } if base == &["d: 0"]));
        assert!(parse_conflicts("<<<<<<< x\na\n").is_err());
    }

    #[test]
    fn resolves_each_block_by_choice() {
        let out = resolve_blocks(TEXT, &[Choice::Theirs, Choice::Both]).unwrap();
        assert_eq!(out, "a: 1\nb: 3\nc: 4\nd: 5\nd: 6\n");
        let out = resolve_blocks(TEXT, &[Choice::Neither, Choice::BothReversed]).unwrap();
        assert_eq!(out, "a: 1\nc: 4\nd: 6\nd: 5\n");
        assert!(resolve_blocks(TEXT, &[Choice::Ours]).is_err());
    }
}
