use crate::radar_bridge::read_limited;
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::time::timeout;

const OUTPUT_LIMIT: usize = 16 * 1024 * 1024;
const STDERR_LIMIT: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Serialize)]
pub struct CommitDiff {
    pub base: String,
    pub head: String,
    pub merge_base: String,
    pub patch: String,
}

#[derive(Debug, Serialize)]
pub struct WorktreeDiff {
    pub head: String,
    pub patch: String,
    pub untracked: Vec<String>,
}

pub async fn worktree_diff(repo: &Path) -> Result<WorktreeDiff> {
    let head = git(repo, &["rev-parse", "--verify", "HEAD"], 128)
        .await
        .context("Cannot determine worktree HEAD")?;
    let head = head.trim().to_owned();
    validate_object_id(&head)?;
    let unmerged = git(
        repo,
        &[
            "ls-files",
            "--unmerged",
            "--full-name",
            "-z",
            "--",
            ":(top)**",
        ],
        OUTPUT_LIMIT,
    )
    .await
    .context("Cannot inspect the index")?;
    if !unmerged.is_empty() {
        bail!("Cannot generate a worktree diff with unmerged index entries");
    }
    let patch = git(
        repo,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--no-relative",
            "--full-index",
            "--binary",
            "--ignore-submodules=none",
            "--diff-algorithm=myers",
            "--no-indent-heuristic",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            &head,
            "--",
            ":(top)**",
            ":(top,exclude).ted",
            ":(top,exclude).ted/**",
        ],
        OUTPUT_LIMIT,
    )
    .await
    .context("Cannot generate worktree diff")?;
    let untracked = git(
        repo,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "--full-name",
            "-z",
            "--",
            ":(top)**",
            ":(top,exclude).ted",
            ":(top,exclude).ted/**",
        ],
        OUTPUT_LIMIT,
    )
    .await
    .context("Cannot list untracked files")?;
    let current_head = git(repo, &["rev-parse", "--verify", "HEAD"], 128)
        .await
        .context("Cannot recheck worktree HEAD")?;
    if current_head.trim() != head {
        bail!("Worktree HEAD changed while collecting the diff");
    }
    let mut untracked: Vec<String> = untracked
        .split_terminator('\0')
        .map(str::to_owned)
        .collect();
    untracked.sort();
    Ok(WorktreeDiff {
        head,
        patch,
        untracked,
    })
}

pub async fn committed_diff(repo: &Path, base: &str, head: &str) -> Result<CommitDiff> {
    validate_object_id(base)?;
    validate_object_id(head)?;
    if base.len() != head.len() {
        bail!("Base and head object IDs must use the same hash format");
    }

    for (name, id) in [("base", base), ("head", head)] {
        let kind = git(repo, &["cat-file", "-t", id], 128)
            .await
            .with_context(|| format!("Cannot inspect {name} commit"))?;
        if kind.trim() != "commit" {
            bail!("{name} object is not a commit");
        }
    }
    let bases = git(repo, &["merge-base", "--all", base, head], 4096)
        .await
        .context("Cannot determine merge base")?;
    let mut bases = bases.lines();
    let merge_base = bases.next().context("Git returned no merge base")?;
    validate_object_id(merge_base)?;
    if merge_base.len() != base.len() || bases.next().is_some() {
        bail!("Git returned an ambiguous or invalid merge base");
    }
    let patch = git(
        repo,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--no-relative",
            "--full-index",
            "--binary",
            "--diff-algorithm=myers",
            "--no-indent-heuristic",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            merge_base,
            head,
            "--",
        ],
        OUTPUT_LIMIT,
    )
    .await
    .context("Cannot generate commit diff")?;
    Ok(CommitDiff {
        base: base.to_ascii_lowercase(),
        head: head.to_ascii_lowercase(),
        merge_base: merge_base.to_owned(),
        patch,
    })
}

pub(crate) fn validate_object_id(id: &str) -> Result<()> {
    if !matches!(id.len(), 40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("Commit must be a full 40- or 64-character hexadecimal object ID");
    }
    Ok(())
}

pub(crate) async fn git(repo: &Path, args: &[&str], output_limit: usize) -> Result<String> {
    let mut command = crate::background_process::async_tool_command("git");
    command
        .arg("--no-pager")
        .args(args)
        .current_dir(repo)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().context("Cannot start git")?;
    let stdout = child.stdout.take().context("Git stdout is unavailable")?;
    let stderr = child.stderr.take().context("Git stderr is unavailable")?;
    let result = timeout(TIMEOUT, async {
        tokio::try_join!(
            child.wait(),
            read_limited(stdout, output_limit),
            read_limited(stderr, STDERR_LIMIT)
        )
    })
    .await;
    let (status, stdout, stderr) = match result {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            let _ = child.kill().await;
            return Err(error).context("Failed to read git output");
        }
        Err(_) => {
            let _ = child.kill().await;
            bail!("Git command timed out after 30 seconds");
        }
    };
    if !status.success() {
        bail!(
            "Git exited with {status}: {}",
            String::from_utf8_lossy(&stderr).trim()
        );
    }
    String::from_utf8(stdout).context("Git output is not valid UTF-8")
}
