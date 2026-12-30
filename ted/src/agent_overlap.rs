//! Advisory comparison of two explicitly selected recorded sessions. Only exact
//! configured conventional linked worktrees and Git's staged name delta are
//! observed: never a writer lock, exclusive ownership, or a complete dirty tree.
use crate::{config::TedConfig, project_memory, work::Work};
use anyhow::{Context, Result, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt};

const MAX_META: usize = 64 * 1024;
const MAX_INDEX: usize = 32 * 1024 * 1024;
const MAX_DIFF: usize = 1024 * 1024;
const MAX_PATHS: usize = 4096;
const MAX_SESSIONS: usize = 128;
const MAX_PACKAGES: usize = 128;
const MAX_EXAMPLES: usize = 32;
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub key: String,
    pub session: String,
}
#[derive(Debug, Serialize)]
pub struct Advisory {
    schema: &'static str,
    schema_version: u8,
    authority: &'static str,
    state: &'static str,
    reason: &'static str,
    coverage: &'static str,
    unstaged_untracked_and_committed_changes: &'static str,
    live_process_and_writer_exclusivity: &'static str,
    left: Observation,
    right: Observation,
    same_verified_worktree: Option<bool>,
    same_verified_local_repository: Option<bool>,
    same_branch_separate_worktrees: Option<bool>,
    staged_overlap_count: Option<usize>,
    /// Case-insensitive ASCII relative-name fingerprints, never raw paths.
    staged_overlap_path_sha256: Vec<String>,
    staged_overlap_examples_omitted: Option<usize>,
}
#[derive(Debug, Serialize)]
struct Observation {
    selection: Selection,
    state: &'static str,
    reason: &'static str,
    record_sha256: Option<String>,
    package_binding_revision: Option<u64>,
    package_binding_digest: Option<String>,
    tree_id: Option<String>,
    branch_sha256: Option<String>,
    head: Option<String>,
    staged_index_sha256: Option<String>,
    staged_path_count: Option<usize>,
}
impl Observation {
    fn empty(selection: Selection) -> Self {
        Self {
            selection,
            state: "unknown",
            reason: "record_unavailable",
            record_sha256: None,
            package_binding_revision: None,
            package_binding_digest: None,
            tree_id: None,
            branch_sha256: None,
            head: None,
            staged_index_sha256: None,
            staged_path_count: None,
        }
    }
}
struct Evidence {
    common: PathBuf,
    tree: PathBuf,
    branch: String,
    paths: Option<BTreeSet<String>>,
}
struct Bound {
    cwd: PathBuf,
    root: PathBuf,
    clone: PathBuf,
    profile: String,
    service: String,
    branch: String,
}

fn key(s: &str) -> bool {
    s.len() <= 80
        && crate::radar_bridge::valid_issue_key(s)
        && s.split_once('-').is_some_and(|(_, n)| !n.starts_with('0'))
}
fn id(s: &str, prefix: char) -> bool {
    s.strip_prefix(prefix).is_some_and(|n| {
        !n.is_empty()
            && n.len() <= 10
            && !n.starts_with('0')
            && n.bytes().all(|c| c.is_ascii_digit())
    })
}
fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with(['.', '-'])
        && !s.ends_with('.')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}
fn branch(s: &str, child: &str) -> bool {
    s.len() <= 512
        && crate::work::branch_matches_child(s, child)
        && s.split('/').all(|p| {
            component(p) && !p.to_ascii_lowercase().ends_with(".lock") && !p.contains("..")
        })
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn plain(path: &Path) -> bool {
    path.is_absolute()
        && path.parent().is_some()
        && !path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
}
fn bind(cfg: &TedConfig, w: &Work, s: &Selection) -> Result<Bound> {
    ensure!(
        w.key == s.key && w.sessions.len() <= MAX_SESSIONS && w.packages.len() <= MAX_PACKAGES,
        "record"
    );
    let mut matches = w.sessions.iter().filter(|r| r.id == s.session);
    let session = matches.next().context("session")?;
    ensure!(
        matches.next().is_none() && id(&session.package, 'p'),
        "session"
    );
    let mut packages = w.packages.iter().filter(|p| p.id == session.package);
    let p = packages.next().context("package")?;
    ensure!(
        packages.next().is_none()
            && component(&p.repo)
            && key(&p.subtask)
            && p.subtask != s.key
            && p.subtask
                .split_once('-')
                .zip(s.key.split_once('-'))
                .is_some_and(|((a, _), (b, _))| a == b)
            && branch(&p.branch, &p.subtask)
            && session.repo == p.repo
            && session.branch == p.branch,
        "binding"
    );
    let root = &cfg.agent.session_root;
    let clone = cfg
        .agent
        .repos
        .get(&p.repo)
        .and_then(|r| r.path.as_ref())
        .context("configured clone")?;
    ensure!(plain(root) && plain(clone), "configured directories");
    let cwd = session.cwd.as_ref().context("cwd")?;
    ensure!(plain(cwd), "cwd");
    let profile = [s.key.as_str(), p.subtask.as_str()]
        .into_iter()
        .find(|profile| *cwd == root.join(".worktrees").join(profile).join(&p.repo))
        .context("exact conventional worktree")?;
    Ok(Bound {
        cwd: cwd.clone(),
        root: root.clone(),
        clone: clone.clone(),
        profile: profile.into(),
        service: p.repo.clone(),
        branch: p.branch.clone(),
    })
}

fn normal(meta: &cap_std::fs::Metadata) -> bool {
    #[cfg(windows)]
    if cap_std::fs::MetadataExt::file_attributes(meta) & 0x400 != 0 {
        return false;
    }
    !meta.file_type().is_symlink()
}
fn dir_child(dir: &Dir, name: &str) -> Result<Dir> {
    let m = dir.symlink_metadata(name)?;
    ensure!(normal(&m) && m.is_dir(), "linked directory");
    let child = dir.open_dir_nofollow(name)?;
    let opened = child.dir_metadata()?;
    ensure!(
        normal(&opened) && (m.dev(), m.ino()) == (opened.dev(), opened.ino()),
        "directory replaced"
    );
    Ok(child)
}
fn ambient(path: &Path) -> Result<Dir> {
    let m = std::fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir() && !m.file_type().is_symlink(),
        "linked configured root"
    );
    #[cfg(windows)]
    ensure!(
        std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 == 0,
        "reparse root"
    );
    let dir = Dir::open_ambient_dir(path, ambient_authority())?;
    ensure!(normal(&dir.dir_metadata()?), "linked root");
    Ok(dir)
}
fn file(dir: &Dir, name: &str, max: usize) -> Result<Vec<u8>> {
    let before = dir.symlink_metadata(name)?;
    ensure!(
        normal(&before) && before.is_file() && before.nlink() == 1 && before.len() <= max as u64,
        "metadata bound"
    );
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    let f = dir.open_with(name, &opts)?;
    let opened = f.metadata()?;
    ensure!(
        normal(&opened)
            && opened.is_file()
            && opened.nlink() == 1
            && (before.dev(), before.ino()) == (opened.dev(), opened.ino()),
        "metadata replaced"
    );
    let mut data = Vec::new();
    (&f).take((max + 1) as u64).read_to_end(&mut data)?;
    let after = f.metadata()?;
    let current = dir.symlink_metadata(name)?;
    ensure!(
        data.len() <= max
            && opened.len() == data.len() as u64
            && opened.modified().ok() == after.modified().ok()
            && (opened.dev(), opened.ino(), opened.len())
                == (current.dev(), current.ino(), current.len())
            && opened.modified().ok() == current.modified().ok()
            && normal(&current),
        "metadata changed"
    );
    Ok(data)
}
fn absent(dir: &Dir, name: &str) -> bool {
    dir.symlink_metadata(name)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}
fn one_line(bytes: &[u8]) -> Result<&str> {
    let s = std::str::from_utf8(bytes)?.trim_end_matches(['\r', '\n']);
    ensure!(
        !s.is_empty() && !s.contains(['\r', '\n', '\0']),
        "invalid marker"
    );
    Ok(s)
}
fn marker_path(parent: &Path, s: &str) -> Result<PathBuf> {
    let p = Path::new(s);
    let path = if p.is_absolute() {
        p.to_path_buf()
    } else {
        parent.join(p)
    };
    ensure!(plain(&path), "invalid marker path");
    Ok(path)
}
struct Checkout {
    root: PathBuf,
    common: PathBuf,
    gitdir: PathBuf,
    tree: PathBuf,
    tree_id: String,
    marker: Vec<u8>,
    back: Vec<u8>,
    head: Vec<u8>,
    config: Vec<u8>,
    tree_identity: (u64, u64),
    common_identity: (u64, u64),
    git_identity: (u64, u64),
    index_digest: String,
}
fn snapshot(b: &Bound) -> Result<Checkout> {
    let root = ambient(&b.root)?;
    let worktrees = dir_child(&root, ".worktrees")?;
    let profile = dir_child(&worktrees, &b.profile)?;
    let tree = dir_child(&profile, &b.service)?;
    let canonical_root = b.root.canonicalize()?;
    ensure!(canonical_root.parent().is_some(), "root");
    let canonical_tree = canonical_root
        .join(".worktrees")
        .join(&b.profile)
        .join(&b.service);
    let tree_meta = tree.dir_metadata()?;
    let clone = ambient(&b.clone)?;
    let common = dir_child(&clone, ".git")?;
    let canonical_common = b.clone.canonicalize()?.join(".git");
    let common_meta = common.dir_metadata()?;
    let marker = file(&tree, ".git", MAX_META)?;
    let marker_path = marker_path(
        &b.cwd,
        one_line(&marker)?
            .strip_prefix("gitdir: ")
            .context("marker")?,
    )?;
    // Do not canonicalize the recorded/untrusted marker path: inspect only a
    // lexical child of the exact configured clone's already opened .git.
    let ids = marker_path
        .strip_prefix(b.clone.join(".git").join("worktrees"))
        .or_else(|_| marker_path.strip_prefix(canonical_common.join("worktrees")))?;
    let name = ids.to_str().context("marker name")?;
    ensure!(
        component(name) && ids.components().count() == 1,
        "marker outside configured clone"
    );
    let links = dir_child(&common, "worktrees")?;
    let linked = dir_child(&links, name)?;
    let git_meta = linked.dir_metadata()?;
    ensure!(
        one_line(&file(&linked, "commondir", MAX_META)?)? == "../..",
        "common redirect"
    );
    let back = file(&linked, "gitdir", MAX_META)?;
    let backpath = PathBuf::from(one_line(&back)?);
    ensure!(
        backpath == b.cwd.join(".git") || backpath == canonical_tree.join(".git"),
        "back pointer mismatch"
    );
    let head = file(&linked, "HEAD", MAX_META)?;
    ensure!(
        one_line(&head)? == format!("ref: refs/heads/{}", b.branch),
        "record branch mismatch"
    );
    // Avoid config includes/worktree overrides, externally redirected objects and
    // Git's split index. Config contents are never exposed.
    let config = file(&common, "config", MAX_META)?;
    let conf = std::str::from_utf8(&config)?;
    ensure!(
        conf.is_ascii()
            && !conf
                .bytes()
                .any(|b| b.is_ascii_control() && !b"\t\r\n".contains(&b))
            && !conf.lines().any(|line| {
                let l = line.trim().to_ascii_lowercase();
                if l.ends_with('\\') {
                    return true;
                }
                if let Some(header) = l.strip_prefix('[') {
                    let section = header
                        .trim_start()
                        .split(['.', ' ', '\t', ']'])
                        .next()
                        .unwrap_or("");
                    return section.is_empty()
                        || matches!(section, "include" | "includeif" | "extensions");
                }
                l.starts_with("worktree") || l.starts_with("splitindex")
            })
            && absent(&linked, "config.worktree"),
        "unsupported config"
    );
    let objects = dir_child(&common, "objects")?;
    let info = dir_child(&objects, "info")?;
    ensure!(
        absent(&info, "alternates") && absent(&info, "http-alternates"),
        "object redirect"
    );
    let index = file(&linked, "index", MAX_INDEX)?;
    // Split index extension can reference another index; reject it conservatively.
    ensure!(
        !index.windows(4).any(|w| w == b"link"),
        "split index possible"
    );
    let mut h = Sha256::new();
    for part in [
        canonical_root.to_string_lossy().as_bytes(),
        b.profile.as_bytes(),
        b.service.as_bytes(),
    ] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part);
    }
    Ok(Checkout {
        root: canonical_root,
        common: canonical_common.clone(),
        gitdir: canonical_common.join("worktrees").join(name),
        tree: canonical_tree,
        tree_id: format!("{:x}", h.finalize()),
        marker,
        back,
        head,
        config,
        tree_identity: (tree_meta.dev(), tree_meta.ino()),
        common_identity: (common_meta.dev(), common_meta.ino()),
        git_identity: (git_meta.dev(), git_meta.ino()),
        index_digest: hash(&index),
    })
}
impl Checkout {
    fn same(&self, b: &Self) -> bool {
        self.root == b.root
            && self.common == b.common
            && self.gitdir == b.gitdir
            && self.tree == b.tree
            && self.tree_identity == b.tree_identity
            && self.common_identity == b.common_identity
            && self.git_identity == b.git_identity
            && self.marker == b.marker
            && self.back == b.back
            && self.head == b.head
            && self.config == b.config
            && self.index_digest == b.index_digest
    }
}
async fn bounded(mut reader: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    (&mut reader)
        .take((limit + 1) as u64)
        .read_to_end(&mut out)
        .await?;
    ensure!(out.len() <= limit, "git output cap");
    Ok(out)
}
async fn git(checkout: &Checkout, args: &[&str], limit: usize) -> Result<Vec<u8>> {
    let mut cmd = crate::background_process::async_tool_command("git");
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            cmd.env_remove(name);
        }
    }
    cmd.arg("--no-optional-locks")
        .arg("--literal-pathspecs")
        .arg("--git-dir")
        .arg(&checkout.gitdir)
        .arg("--work-tree")
        .arg(&checkout.tree)
        .current_dir(&checkout.tree)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "core.splitIndex=false",
        ])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take().context("git stdout")?;
    let stderr = child.stderr.take().context("git stderr")?;
    tokio::time::timeout(TIMEOUT, async {
        let (out, _) = tokio::try_join!(bounded(stdout, limit), bounded(stderr, MAX_META))?;
        ensure!(child.wait().await?.success(), "git error");
        Ok(out)
    })
    .await?
}
async fn sha(c: &Checkout) -> Result<String> {
    let out = git(c, &["rev-parse", "--verify", "HEAD"], 256).await?;
    let s = one_line(&out)?;
    ensure!(
        matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()),
        "head"
    );
    Ok(s.into())
}
fn paths(out: &[u8]) -> Result<BTreeSet<String>> {
    let mut paths = BTreeSet::new();
    ensure!(out.is_empty() || out.ends_with(&[0]), "partial diff");
    if out.is_empty() {
        return Ok(paths);
    }
    for row in out[..out.len() - 1].split(|b| *b == 0) {
        let p = std::str::from_utf8(row)?;
        // Non-ASCII/ambiguous casing, path syntax, and incomplete output are
        // UNKNOWN, not false disjoint. Never inspect/raw-return a pathname.
        ensure!(
            p.len() <= 4096
                && p.is_ascii()
                && !p.contains(['\\', ':'])
                && !p.bytes().any(|c| c.is_ascii_control())
                && p.split('/')
                    .all(|part| !part.is_empty() && part != "." && part != ".."),
            "path encoding"
        );
        paths.insert(p.to_ascii_lowercase());
        ensure!(paths.len() <= MAX_PATHS, "path cap");
    }
    Ok(paths)
}
async fn observe(
    cfg: &TedConfig,
    state: &Path,
    selection: Selection,
) -> (Observation, Option<Evidence>) {
    let mut o = Observation::empty(selection);
    let record = project_memory::observe_work(state, &o.selection.key);
    let Some(bytes) = record.data else {
        return (o, None);
    };
    o.record_sha256 = Some(hash(&bytes));
    let Ok(w) = serde_json::from_slice::<Work>(&bytes) else {
        o.reason = "invalid_record";
        return (o, None);
    };
    let Ok(b) = bind(cfg, &w, &o.selection) else {
        o.reason = "unverified_session_package_binding";
        return (o, None);
    };
    o.package_binding_revision = Some(w.package_binding_revision);
    o.package_binding_digest = Some(w.package_binding_digest());
    let Ok(c) = snapshot(&b) else {
        o.reason = "unverified_configured_worktree";
        return (o, None);
    };
    let observed = async {
        let head = sha(&c).await?;
        let out = git(
            &c,
            &[
                "diff",
                "--cached",
                "--name-only",
                "-z",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=dirty",
                &head,
                "--",
            ],
            MAX_DIFF,
        )
        .await
        .and_then(|out| paths(&out))
        .ok();
        ensure!(
            sha(&c).await? == head && c.same(&snapshot(&b)?),
            "checkout changed"
        );
        let current = project_memory::observe_work(state, &o.selection.key);
        ensure!(
            current.data.as_deref() == Some(bytes.as_slice()),
            "record changed"
        );
        Ok::<_, anyhow::Error>((head, out))
    }
    .await;
    let Ok((head, names)) = observed else {
        o.reason = "git_observation_unavailable_or_changed";
        return (o, None);
    };
    if names.is_some() {
        o.state = "observed";
        o.reason = "verified_configured_linked_worktree_staged_names";
    } else {
        o.state = "identity_only";
        o.reason = "staged_names_unavailable_or_partial";
    }
    o.tree_id = Some(c.tree_id);
    o.branch_sha256 = Some(hash(b.branch.as_bytes()));
    o.head = Some(head);
    o.staged_index_sha256 = Some(c.index_digest);
    o.staged_path_count = names.as_ref().map(BTreeSet::len);
    (
        o,
        Some(Evidence {
            common: c.common,
            tree: c.tree,
            branch: b.branch,
            paths: names,
        }),
    )
}
pub async fn read(
    cfg: &TedConfig,
    state: &Path,
    left: Selection,
    right: Selection,
) -> Result<Advisory> {
    ensure!(
        key(&left.key)
            && key(&right.key)
            && id(&left.session, 's')
            && id(&right.session, 's')
            && left != right,
        "Two distinct exact story/session selections required"
    );
    let (left, a) = observe(cfg, state, left).await;
    let (right, b) = observe(cfg, state, right).await;
    let mut result = Advisory {
        schema: "ted.agent-overlap",
        schema_version: 1,
        authority: "advisory_only_no_takeover_or_writer_authority",
        state: "unknown",
        reason: "incomplete_observation",
        coverage: "two_explicit_sessions_staged_index_vs_head_only_sequential_non_atomic",
        unstaged_untracked_and_committed_changes: "not_observed",
        live_process_and_writer_exclusivity: "unknown",
        left,
        right,
        same_verified_worktree: None,
        same_verified_local_repository: None,
        same_branch_separate_worktrees: None,
        staged_overlap_count: None,
        staged_overlap_path_sha256: Vec::new(),
        staged_overlap_examples_omitted: None,
    };
    if let (Some(a), Some(b)) = (a, b) {
        let same_tree = a.tree == b.tree;
        let same_repo = a.common == b.common;
        let same_branch = !same_tree && same_repo && a.branch.eq_ignore_ascii_case(&b.branch);
        result.same_verified_worktree = Some(same_tree);
        result.same_verified_local_repository = Some(same_repo);
        result.same_branch_separate_worktrees = Some(same_branch);
        // Distinct local clones may point to the same remote; without observing
        // that relationship, do not claim that their names are disjoint.
        if !same_repo {
            result.reason = "different_local_repositories_remote_identity_unknown";
            return Ok(result);
        }
        // Positive identity warnings remain useful even if the staged names could
        // not be completely observed. Otherwise never claim disjoint on a partial result.
        if same_tree {
            result.state = "possible_overlap";
            result.reason = "same_verified_worktree";
        } else if same_branch {
            result.state = "possible_overlap";
            result.reason = "same_branch_separate_worktrees";
        }
        if result.left.selection.key == result.right.selection.key
            && result.left.record_sha256 != result.right.record_sha256
        {
            // The selected issue itself changed across the observations.
            result.state = "unknown";
            result.reason = "record_changed_between_observations";
            result.same_verified_worktree = None;
            result.same_verified_local_repository = None;
            result.same_branch_separate_worktrees = None;
            return Ok(result);
        }
        if let (Some(a_paths), Some(b_paths)) = (a.paths, b.paths) {
            let overlap: Vec<_> = a_paths.intersection(&b_paths).collect();
            result.staged_overlap_count = Some(overlap.len());
            result.staged_overlap_examples_omitted =
                Some(overlap.len().saturating_sub(MAX_EXAMPLES));
            result.staged_overlap_path_sha256 = overlap
                .iter()
                .take(MAX_EXAMPLES)
                .map(|p| hash(p.as_bytes()))
                .collect();
            if !same_tree && !same_branch {
                (result.state, result.reason) = if !overlap.is_empty() {
                    ("possible_overlap", "staged_name_intersection")
                } else {
                    (
                        "disjoint_observed",
                        "staged_names_only_no_writer_exclusivity",
                    )
                };
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_name_parser_never_treats_partial_or_ambiguous_data_as_empty() {
        assert!(paths(b"").unwrap().is_empty());
        assert_eq!(
            paths(b"A.txt\0a.txt\0").unwrap(),
            BTreeSet::from(["a.txt".into()])
        );
        for bad in [
            b"partial".as_slice(),
            b"../escape\0",
            b"dir\\file\0",
            b"/abs\0",
            b"\0",
            b"x\nq\0",
            "ç.txt\0".as_bytes(),
        ] {
            assert!(paths(bad).is_err());
        }
        let many = (0..=MAX_PATHS)
            .map(|i| format!("path{id}\0", id = i))
            .collect::<String>();
        assert!(paths(many.as_bytes()).is_err());
    }
}
