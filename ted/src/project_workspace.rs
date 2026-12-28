//! Local Explorer for an explicitly selected Jira issue. No caller-supplied
//! absolute path, Git mutation, shell or remote write. Every operation
//! resolves a conventional PIST worktree under a configured workspace anew.
use crate::{
    config::TedConfig,
    issues,
    radar_bridge::{RadarBridge, valid_issue_key},
    read_cache::ReadCache,
    work::Store,
};
use anyhow::{Context, Result, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, File, Metadata, OpenOptions},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt};

mod history;
mod search;
mod structural;
mod symbols;

const MAX_FILES: usize = 20_000;
const MAX_TREES: usize = 32;
const MAX_LIST: usize = 4 * 1024 * 1024;
pub const MAX_TEXT: usize = 512 * 1024;
const MAX_DIFF: usize = 768 * 1024;

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    List,
    Inspect {
        tree: String,
    },
    Read {
        tree: String,
        path: String,
    },
    Diff {
        tree: String,
        path: String,
    },
    /// Read-only literal search over the verified worktree's allowlisted source files.
    SearchText {
        tree: String,
        query: String,
        #[serde(default)]
        limit: Option<usize>,
    },
    /// Read-only symbol (class/method/function) search over the verified worktree.
    SearchSymbols {
        tree: String,
        query: String,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    },
    /// Read-only impact and test candidates for one symbol name (name evidence).
    Impact {
        tree: String,
        symbol: String,
        #[serde(default)]
        limit: Option<usize>,
    },
    Save {
        tree: String,
        path: String,
        expected_revision: String,
        content: String,
        confirmed: bool,
    },
    OpenEditor {
        tree: String,
    },
    Baselines {
        tree: String,
    },
    History {
        tree: String,
        baseline: String,
    },
    HistoryCommit {
        tree: String,
        baseline: String,
        base_sha: String,
        head_sha: String,
        commit: String,
    },
    HistoryDiff {
        tree: String,
        baseline: String,
        base_sha: String,
        head_sha: String,
        path: String,
    },
    CommitDiff {
        tree: String,
        baseline: String,
        base_sha: String,
        head_sha: String,
        commit: String,
        path: String,
    },
    /// Syntax symbols in immutable live-to-HEAD or exact selected commit
    /// blobs. Dirty/untracked worktree contents are never consulted.
    StructuralDiff {
        tree: String,
        baseline: String,
        base_sha: String,
        head_sha: String,
        path: String,
    },
    StructuralCommitDiff {
        tree: String,
        baseline: String,
        base_sha: String,
        head_sha: String,
        commit: String,
        path: String,
    },
    /// Read-only PR review summary over the whole exact live→HEAD change
    /// list: changed Java/TypeScript symbols plus name-convention test
    /// candidates, with explicit partial status.
    ReviewSummary {
        tree: String,
        baseline: String,
        base_sha: String,
        head_sha: String,
    },
    ReviewCommitSummary {
        tree: String,
        baseline: String,
        base_sha: String,
        head_sha: String,
        commit: String,
    },
}

#[derive(Debug, Deserialize)]
pub struct Request {
    pub key: String,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Deserialize)]
struct PistWorkspace {
    workspace: PathBuf,
}

/// Prefer the already configured TED project root when it contains worktrees.
/// Fall back to PIST's standard workspace, not an arbitrary directory scan.
pub fn configured_roots(session_root: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if session_root.is_absolute() && session_root.parent().is_some() {
        if session_root.join(".worktrees").is_dir()
            && session_root
                .canonicalize()
                .is_ok_and(|p| p.parent().is_some())
        {
            return vec![session_root.to_path_buf()];
        }
        roots.push(session_root.to_path_buf());
    }
    let home = std::env::var_os("PIST_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|p| PathBuf::from(p).join(".pist"))
        });
    if let Some(home) = home
        && home.is_absolute()
        && let Ok(file) = std::fs::File::open(home.join("pist.toml"))
    {
        // Read bounded config, deserialize just the workspace field; never
        // return settings contents or copy secrets.
        let mut text = String::new();
        if file.take(1024 * 1024).read_to_string(&mut text).is_ok()
            && let Ok(config) = toml::from_str::<PistWorkspace>(&text)
            && config.workspace.is_absolute()
            && config.workspace.parent().is_some()
        {
            roots.push(config.workspace);
        }
    }
    let mut seen = BTreeSet::new();
    roots.retain(|p| {
        p.canonicalize()
            .is_ok_and(|canonical| canonical.parent().is_some() && seen.insert(canonical))
    });
    roots
}

fn bounded_key(key: &str) -> bool {
    key.len() <= 80 && valid_issue_key(key)
}

/// Include only exact Jira children obtained from the existing authenticated
/// Jira cache and package mappings already persisted in this issue's work.json.
pub struct Profiles {
    selected: String,
    keys: BTreeSet<String>,
}

impl Profiles {
    fn branch_keys(&self, folder: &str) -> BTreeSet<String> {
        // PIST may group several service worktrees under the parent task,
        // while their branches use the individual development task keys.
        // A child folder still authorizes only its own exact branch key.
        if folder == self.selected {
            self.keys.clone()
        } else {
            BTreeSet::from([folder.to_owned()])
        }
    }
}

pub fn profiles(store: &Store, key: &str, cached_children: &[String]) -> Result<Profiles> {
    ensure!(bounded_key(key), "Geçersiz Jira anahtarı");
    let mut profiles = BTreeSet::from([key.to_owned()]);
    let work = store.load(key)?;
    for child in cached_children
        .iter()
        .chain(work.packages.iter().map(|p| &p.subtask))
    {
        if bounded_key(child) {
            profiles.insert(child.clone());
        }
    }
    ensure!(
        profiles.len() <= 128,
        "Çok fazla ilişkili iş; alt görevi doğrudan seçin"
    );
    Ok(Profiles {
        selected: key.to_owned(),
        keys: profiles,
    })
}

/// Single project use case for the HTTP, CLI and MCP adapters. Jira's exact
/// parent detail is the authoritative remote child list; a failed remote read
/// does not widen the selection (the existing local parent/package mappings
/// still work). Read operations coalesce through the caller's bounded-age
/// cache; a confirmed save must recheck remote child evidence. The downstream
/// project-save.lock and content revision protect the same file across processes.
pub async fn execute_request(
    config: &TedConfig,
    bridge: &RadarBridge<'_>,
    cache: &ReadCache,
    state_dir: &Path,
    req: Request,
    desktop_git_lock: Option<&tokio::sync::Mutex<()>>,
) -> Result<Value> {
    ensure!(bounded_key(&req.key), "Geçersiz Jira anahtarı");
    let save = matches!(&req.action, Action::Save { .. });
    if let Action::Save { confirmed, .. } = &req.action {
        ensure!(*confirmed, "Dosya kaydı için açık onay gerekli");
    }
    let detail = cache
        .get(&format!("issue:{}", req.key), save, || async {
            issues::detail(bridge, &req.key).await
        })
        .await;
    let children = detail
        .ok()
        .filter(|d| d["key"].as_str() == Some(req.key.as_str()))
        .and_then(|d| d["subtasks"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| row["key"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    let session_root = config.agent.session_root.clone();
    let state = state_dir.to_owned();
    let key = req.key;
    let (roots, profiles) = tokio::task::spawn_blocking(move || {
        Ok::<_, anyhow::Error>((
            configured_roots(&session_root),
            profiles(&Store::new(&state), &key, &children)?,
        ))
    })
    .await??;
    // The desktop's other local Git/config operations must not wait for a
    // Jira request. Serialize only the local, verified save after discovery.
    let _desktop_guard = match (save, desktop_git_lock) {
        (true, Some(lock)) => Some(lock.lock().await),
        _ => None,
    };
    execute_with_releases(state_dir, roots, profiles, req.action, &config.releases).await
}

fn component_ok(piece: &str) -> bool {
    if piece.is_empty()
        || piece == "."
        || piece == ".."
        || piece.ends_with(['.', ' '])
        || piece.chars().any(|c| {
            c.is_control() || matches!(c, '\\' | '/' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
    {
        return false;
    }
    let name = piece.to_ascii_lowercase();
    let stem = name.split('.').next().unwrap_or_default();
    ![
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ]
    .contains(&stem)
}
fn visible_component(piece: &str) -> bool {
    let name = piece.to_ascii_lowercase();
    component_ok(piece)
        && ![
            ".git",
            ".ted",
            ".pist",
            ".ssh",
            ".aws",
            ".gnupg",
            "node_modules",
            "id_rsa",
            "id_ed25519",
        ]
        .contains(&name.as_str())
        && !name.starts_with(".env")
        && !name.starts_with(".ted-edit-")
        && ![".pem", ".pfx", ".p12", ".key", ".jks", ".keystore"]
            .iter()
            .any(|ext| name.ends_with(ext))
}
fn safe_path(path: &str) -> bool {
    !path.is_empty() && path.len() <= 2048 && path.split('/').all(visible_component)
}
fn service_name(name: &str) -> bool {
    component_ok(name)
        && name.len() <= 128
        && !name.starts_with(['.', '-'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn branch_mentions(branch: &str, key: &str) -> bool {
    let branch = branch.to_ascii_uppercase();
    branch.match_indices(key).any(|(at, found)| {
        !branch[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric())
            && !branch[at + found.len()..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
    })
}
fn hash(parts: &[&[u8]]) -> String {
    let mut h = Sha256::new();
    for part in parts {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part);
    }
    format!("{:x}", h.finalize())
}
fn same_id(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

struct Candidate {
    id: String,
    profile: String,
    branch_keys: BTreeSet<String>,
    service: String,
    path: PathBuf,
    dir: Dir,
}

/// No recursive filesystem scan: only configured .worktrees/<exact Jira key>/<service>.
fn candidates(roots: &[PathBuf], profiles: &Profiles) -> Result<Vec<Candidate>> {
    let mut found = Vec::new();
    for root in roots {
        let Ok(canonical) = root.canonicalize() else {
            continue;
        };
        if canonical.parent().is_none() {
            continue;
        }
        let Ok(base) = Dir::open_ambient_dir(root, ambient_authority()) else {
            continue;
        };
        let Ok(trees) = base.open_dir_nofollow(".worktrees") else {
            continue;
        };
        for profile in &profiles.keys {
            let Ok(profile_dir) = trees.open_dir_nofollow(profile) else {
                continue;
            };
            for entry in profile_dir.entries()? {
                let entry = entry?;
                let Ok(service) = entry.file_name().into_string() else {
                    continue;
                };
                if !service_name(&service) {
                    continue;
                }
                let Ok(dir) = profile_dir.open_dir_nofollow(&service) else {
                    continue;
                };
                // linked Git worktrees have a regular .git marker; never the main clone
                let Ok(marker) = dir.symlink_metadata(".git") else {
                    continue;
                };
                if !marker.is_file() || marker.file_type().is_symlink() {
                    continue;
                }
                let path = root.join(".worktrees").join(profile).join(&service);
                let id = hash(&[
                    canonical.to_string_lossy().as_bytes(),
                    profile.as_bytes(),
                    service.as_bytes(),
                ]);
                found.push(Candidate {
                    id,
                    profile: profile.clone(),
                    branch_keys: profiles.branch_keys(profile),
                    service,
                    path,
                    dir,
                });
                ensure!(
                    found.len() <= MAX_TREES,
                    "Çok fazla worktree; alt görevi doğrudan seçin"
                );
            }
        }
    }
    found.sort_by(|a, b| (&a.profile, &a.service, &a.id).cmp(&(&b.profile, &b.service, &b.id)));
    Ok(found)
}
async fn read_bound(mut reader: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    (&mut reader)
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(bytes.len() <= limit, "Git çıktısı sınırı aşıldı");
    Ok(bytes)
}
/// Fixed Git subcommands only, literal paths, no Git environment overrides
/// inherited from agent shells, no optional index writes, no textconv/ext-diff.
async fn git(path: &Path, args: &[&str], limit: usize) -> Result<Vec<u8>> {
    let mut cmd = crate::background_process::async_tool_command("git");
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            cmd.env_remove(key);
        }
    }
    cmd.arg("--no-optional-locks")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(path)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().context("Git çalıştırılamadı")?;
    let stdout = child.stdout.take().context("Git stdout")?;
    let stderr = child.stderr.take().context("Git stderr")?;

    tokio::time::timeout(Duration::from_secs(12), async {
        let (out, _) = tokio::try_join!(read_bound(stdout, limit), read_bound(stderr, 32 * 1024))?;
        ensure!(child.wait().await?.success(), "Git komutu başarısız");
        Ok::<_, anyhow::Error>(out)
    })
    .await
    .context("Git zaman aşımı")?
}

#[derive(Clone, Serialize)]
pub struct Tree {
    id: String,
    profile: String,
    service: String,
    path: PathBuf,
    branch: String,
    head: String,
}
struct Verified {
    tree: Tree,
    branch_keys: BTreeSet<String>,
    dir: Dir,
}

fn utf8(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).context("UTF-8 olmayan Git çıktısı")
}
fn still_same_dir(candidate: &Candidate) -> Result<()> {
    let current = Dir::open_ambient_dir(&candidate.path, ambient_authority())?;
    ensure!(
        same_id(&current.dir_metadata()?, &candidate.dir.dir_metadata()?),
        "Worktree dizini değişti"
    );
    Ok(())
}
async fn verify(candidate: Candidate) -> Result<Verified> {
    still_same_dir(&candidate)?;
    let info = git(
        &candidate.path,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
        ],
        16 * 1024,
    )
    .await?;
    let mut lines = utf8(&info)?.lines();
    let root = PathBuf::from(lines.next().context("Git kökü yok")?).canonicalize()?;
    let gitdir = PathBuf::from(lines.next().context("Git dizini yok")?).canonicalize()?;
    let common = PathBuf::from(lines.next().context("Ortak Git dizini yok")?).canonicalize()?;
    ensure!(
        lines.next().is_none()
            && root == candidate.path.canonicalize()?
            && gitdir != common
            && gitdir.starts_with(common.join("worktrees")),
        "Bağlı worktree doğrulanamadı"
    );
    let list = git(
        &candidate.path,
        &["worktree", "list", "--porcelain", "-z"],
        MAX_LIST,
    )
    .await?;
    let mut found = None;
    let mut first = true;
    for record in list
        .split(|b| *b == 0)
        .collect::<Vec<_>>()
        .split(|r| r.is_empty())
    {
        if record.is_empty() {
            continue;
        }
        let mut path = None;
        let mut head = None;
        let mut branch = None;
        let mut prunable = false;
        for field in record {
            let Ok(field) = utf8(field) else { continue };
            if let Some(v) = field.strip_prefix("worktree ") {
                path = Some(v)
            } else if let Some(v) = field.strip_prefix("HEAD ") {
                head = Some(v)
            } else if let Some(v) = field.strip_prefix("branch refs/heads/") {
                branch = Some(v)
            } else if field.starts_with("prunable") {
                prunable = true
            }
        }
        if !first
            && !prunable
            && path
                .and_then(|p| PathBuf::from(p).canonicalize().ok())
                .as_ref()
                == Some(&root)
            && let (Some(head), Some(branch)) = (head, branch)
        {
            ensure!(found.is_none(), "Birden fazla worktree kaydı");
            found = Some((head.to_owned(), branch.to_owned()));
        }
        first = false;
    }
    let (head, branch) = found.context("Git worktree kaydı veya iş branch'i bulunamadı")?;
    ensure!(
        matches!(head.len(), 40 | 64)
            && head.bytes().all(|b| b.is_ascii_hexdigit())
            && candidate
                .branch_keys
                .iter()
                .any(|key| branch_mentions(&branch, key)),
        "Branch seçili Jira işiyle birebir ilişkilendirilemedi"
    );
    still_same_dir(&candidate)?;
    Ok(Verified {
        tree: Tree {
            id: candidate.id,
            profile: candidate.profile,
            service: candidate.service,
            path: candidate.path,
            branch,
            head,
        },
        branch_keys: candidate.branch_keys,
        dir: candidate.dir,
    })
}

#[derive(Clone, Serialize, Debug, PartialEq)]
struct Change {
    path: String,
    status: String,
    old_path: Option<String>,
}
fn changes_from(bytes: &[u8]) -> Vec<Change> {
    let mut records = bytes.split(|b| *b == 0);
    let mut result = Vec::new();
    while let Some(row) = records.next() {
        if row.len() < 4 || row[2] != b' ' {
            continue;
        }
        let status = String::from_utf8_lossy(&row[..2]).to_string();
        let rename = status.contains(['R', 'C']);
        let old = if rename {
            records
                .next()
                .and_then(|p| std::str::from_utf8(p).ok())
                .filter(|p| safe_path(p))
                .map(str::to_owned)
        } else {
            None
        };
        if let Ok(path) = std::str::from_utf8(&row[3..])
            && safe_path(path)
        {
            result.push(Change {
                path: path.to_owned(),
                status,
                old_path: old,
            });
        }
    }
    result
}
async fn changes(tree: &Verified) -> Result<Vec<Change>> {
    let output = git(
        &tree.tree.path,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=all",
        ],
        MAX_LIST,
    )
    .await?;
    Ok(changes_from(&output))
}
async fn files(tree: &Verified, path: Option<&str>) -> Result<Vec<String>> {
    let mut args = vec![
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ];
    if let Some(path) = path {
        ensure!(safe_path(path), "Geçersiz dosya yolu");
        args.extend(["--", path]);
    }
    let output = git(&tree.tree.path, &args, MAX_LIST).await?;
    Ok(output
        .split(|b| *b == 0)
        .filter_map(|b| std::str::from_utf8(b).ok())
        .filter(|p| safe_path(p))
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}
async fn require_member(tree: &Verified, path: &str) -> Result<()> {
    ensure!(safe_path(path), "Geçersiz dosya yolu");
    ensure!(
        files(tree, Some(path)).await?.iter().any(|p| p == path),
        "Dosya bu worktree'nin Git dosyaları arasında değil"
    );
    Ok(())
}

fn parent(dir: &Dir, path: &str) -> Result<(Dir, String)> {
    ensure!(safe_path(path), "Geçersiz dosya yolu");
    let mut parts: Vec<_> = path.split('/').collect();
    let name = parts.pop().context("Dosya adı yok")?.to_owned();
    let mut dir = dir.try_clone()?;
    for segment in parts {
        dir = dir
            .open_dir_nofollow(segment)
            .context("Bağlantı veya izin dışı klasör")?;
    }
    Ok((dir, name))
}
fn regular(dir: &Dir, name: &str) -> Result<(File, Metadata)> {
    let meta = dir.symlink_metadata(name)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        "Yalnız normal dosyalar okunabilir"
    );
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = dir.open_with(name, &options)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1,
        "Bağlantılı veya normal olmayan dosya"
    );
    Ok((file, meta))
}
struct Bytes {
    bytes: Vec<u8>,
    meta: Metadata,
}
fn read_existing(dir: &Dir, name: &str) -> Result<Bytes> {
    let (mut file, meta) = regular(dir, name)?;
    ensure!(
        meta.len() <= MAX_TEXT as u64,
        "Dosya küçük editör sınırını aşıyor (512 KiB)"
    );
    let mut bytes = Vec::new();
    (&mut file)
        .take((MAX_TEXT + 1) as u64)
        .read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    ensure!(
        same_id(&meta, &after)
            && meta.len() == after.len()
            && meta.modified().ok() == after.modified().ok(),
        "Dosya okuma sırasında değişti; yeniden açın"
    );
    ensure!(
        bytes.len() <= MAX_TEXT,
        "Dosya küçük editör sınırını aşıyor"
    );
    Ok(Bytes { bytes, meta })
}
fn text_content(bytes: &[u8]) -> Result<&str> {
    ensure!(!bytes.contains(&0), "İkili dosya editörde açılamaz");
    utf8(bytes).context("Yalnız UTF-8 metin dosyaları")
}
fn revision(tree: &Tree, file: &Bytes) -> String {
    hash(&[
        tree.id.as_bytes(),
        tree.branch.as_bytes(),
        tree.head.as_bytes(),
        &file.meta.dev().to_le_bytes(),
        &file.meta.ino().to_le_bytes(),
        &file.bytes,
    ])
}
fn line_ending(text: &str) -> &'static str {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count();
    let cr = text.matches('\r').count();
    if crlf == 0 && cr == 0 {
        "lf"
    } else if crlf == lf && crlf == cr {
        "crlf"
    } else {
        "mixed"
    }
}
fn read_response(tree: &Tree, path: &str, file: Bytes) -> Result<Value> {
    let text = text_content(&file.bytes)?;
    let ending = line_ending(text);
    Ok(
        json!({"path":path,"text":text,"revision":revision(tree,&file),"size":file.bytes.len(),
        "line_ending":ending,"editable":!file.meta.permissions().readonly() && ending!="mixed",
        "branch":tree.branch,"head":tree.head}),
    )
}

async fn save(
    tree: Verified,
    path: &str,
    expected: &str,
    content: &str,
    confirmed: bool,
) -> Result<Value> {
    ensure!(confirmed, "Kaydetme açıkça onaylanmalı");
    ensure!(
        expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()),
        "Geçersiz revizyon"
    );
    ensure!(
        content.len() <= MAX_TEXT && !content.contains('\0'),
        "Dosya boyutu veya içeriği geçersiz"
    );
    require_member(&tree, path).await?;
    let (parent_dir, name) = parent(&tree.dir, path)?;
    let before = read_existing(&parent_dir, &name)?;
    let old = text_content(&before.bytes)?;
    ensure!(
        revision(&tree.tree, &before) == expected,
        "Dosya veya iş branch'i değişti; yenile ve değişiklikleri birleştir"
    );
    ensure!(
        !before.meta.permissions().readonly() && line_ending(old) != "mixed",
        "Dosya salt okunur"
    );
    let normal = content.replace("\r\n", "\n");
    ensure!(
        !normal.contains('\r'),
        "Karışık satır sonları desteklenmiyor"
    );
    let new = if line_ending(old) == "crlf" {
        normal.replace('\n', "\r\n")
    } else {
        normal
    };
    ensure!(new.len() <= MAX_TEXT, "Dosya boyutu sınırı aşıldı");
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| anyhow::anyhow!("Geçici dosya adı üretilemedi"))?;
    let tmp = format!(".ted-edit-{:032x}", u128::from_le_bytes(random));
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    let mut file = parent_dir.open_with(&tmp, &options)?;
    let result = async {
        file.write_all(new.as_bytes())?;
        file.set_permissions(before.meta.permissions())?;
        file.sync_all()?;
        let saved_meta = file.metadata()?;
        drop(file);
        // Revalidate both Git branch/HEAD and the exact parent + file identity
        // immediately before the atomic replacement. No silent conflict write.
        let candidate = Candidate {
            id: tree.tree.id.clone(),
            profile: tree.tree.profile.clone(),
            branch_keys: tree.branch_keys.clone(),
            service: tree.tree.service.clone(),
            path: tree.tree.path.clone(),
            dir: tree.dir.try_clone()?,
        };
        let current = verify(candidate).await?;
        let (current_parent, current_name) = parent(&current.dir, path)?;
        ensure!(
            same_id(&parent_dir.dir_metadata()?, &current_parent.dir_metadata()?),
            "Dosya klasörü değişti"
        );
        let latest = read_existing(&current_parent, &current_name)?;
        ensure!(
            revision(&current.tree, &latest) == expected,
            "Dosya veya iş branch'i değişti; yenile ve değişiklikleri birleştir"
        );
        parent_dir.rename(&tmp, &current_parent, &current_name)?;
        read_response(
            &current.tree,
            path,
            Bytes {
                bytes: new.into_bytes(),
                meta: saved_meta,
            },
        )
    }
    .await;
    if result.is_err() {
        let _ = parent_dir.remove_file(&tmp);
    }
    result
}

fn open_editor(tree: &Tree) -> Result<()> {
    #[cfg(windows)]
    {
        let mut executable = None;
        for (var, tail) in [
            ("LOCALAPPDATA", "Programs/Microsoft VS Code/Code.exe"),
            ("ProgramFiles", "Microsoft VS Code/Code.exe"),
            ("ProgramFiles(x86)", "Microsoft VS Code/Code.exe"),
        ] {
            if let Some(root) = std::env::var_os(var) {
                let path = PathBuf::from(root).join(tail);
                if path.is_file() {
                    executable = Some(path);
                    break;
                }
            }
        }
        let exe = executable.context("VS Code standart kurulumda bulunamadı")?;
        std::process::Command::new(exe)
            .arg("--new-window")
            .arg(&tree.path)
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .args(["-a", "Visual Studio Code"])
            .arg(&tree.path)
            .spawn()?;
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        std::process::Command::new("code")
            .arg("--new-window")
            .arg(&tree.path)
            .spawn()?;
    }
    Ok(())
}

pub async fn execute(
    state_dir: &Path,
    roots: Vec<PathBuf>,
    profiles: Profiles,
    action: Action,
) -> Result<Value> {
    execute_with_releases(
        state_dir,
        roots,
        profiles,
        action,
        &crate::releases::ReleasesConfig::default(),
    )
    .await
}

pub async fn execute_with_releases(
    state_dir: &Path,
    roots: Vec<PathBuf>,
    profiles: Profiles,
    action: Action,
    releases: &crate::releases::ReleasesConfig,
) -> Result<Value> {
    let _save_lock = if matches!(
        &action,
        Action::Save {
            confirmed: true,
            ..
        }
    ) {
        Some(
            crate::file_lock::FileLock::try_acquire(&state_dir.join("project-save.lock"))?
                .context("Başka bir TED dosya kaydı çalışıyor")?,
        )
    } else {
        None
    };
    let candidates = candidates(&roots, &profiles)?;
    if matches!(&action, Action::List) {
        use futures_util::{StreamExt, stream};
        let results = stream::iter(candidates)
            .map(verify)
            .buffered(4)
            .collect::<Vec<_>>()
            .await;
        let mut trees = Vec::new();
        let mut skipped = 0;
        for result in results {
            match result {
                Ok(v) => trees.push(v.tree),
                Err(_) => skipped += 1,
            }
        }
        return Ok(json!({"trees":trees,"skipped":skipped,"configured":!roots.is_empty()}));
    }
    let id = match &action {
        Action::Inspect { tree }
        | Action::Read { tree, .. }
        | Action::Diff { tree, .. }
        | Action::SearchText { tree, .. }
        | Action::SearchSymbols { tree, .. }
        | Action::Impact { tree, .. }
        | Action::Save { tree, .. }
        | Action::OpenEditor { tree }
        | Action::Baselines { tree }
        | Action::History { tree, .. }
        | Action::HistoryCommit { tree, .. }
        | Action::HistoryDiff { tree, .. }
        | Action::CommitDiff { tree, .. }
        | Action::StructuralDiff { tree, .. }
        | Action::StructuralCommitDiff { tree, .. }
        | Action::ReviewSummary { tree, .. }
        | Action::ReviewCommitSummary { tree, .. } => tree,
        Action::List => unreachable!(),
    };
    ensure!(
        id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Geçersiz worktree kimliği"
    );
    let tree = verify(
        candidates
            .into_iter()
            .find(|c| &c.id == id)
            .context("Seçili işe ait worktree bulunamadı")?,
    )
    .await?;
    match action {
        Action::Inspect { .. } => {
            let (mut files, changes) = tokio::try_join!(files(&tree, None), changes(&tree))?;
            let truncated = files.len() > MAX_FILES;
            files.truncate(MAX_FILES);
            Ok(json!({"tree":tree.tree,"files":files,"changes":changes,"truncated":truncated}))
        }
        Action::Read { path, .. } => {
            require_member(&tree, &path).await?;
            let (dir, name) = parent(&tree.dir, &path)?;
            read_response(&tree.tree, &path, read_existing(&dir, &name)?)
        }
        Action::SearchText { query, limit, .. } => {
            search::search_text(&tree, query, limit, search::Limits::default()).await
        }
        Action::SearchSymbols {
            query, kind, limit, ..
        } => symbols::search_symbols(&tree, query, kind, limit, search::Limits::default()).await,
        Action::Impact { symbol, limit, .. } => {
            symbols::impact_candidates(&tree, symbol, limit, search::Limits::default()).await
        }
        Action::Diff { path, .. } => {
            ensure!(safe_path(&path), "Geçersiz dosya yolu");
            let status = changes(&tree).await?;
            let change = status
                .iter()
                .find(|c| c.path == path)
                .context("Bu dosya değişiklik listesinde değil")?;
            if change.status == "??" {
                require_member(&tree, &path).await?;
                let (dir, name) = parent(&tree.dir, &path)?;
                let file = read_existing(&dir, &name)?;
                let text = text_content(&file.bytes)?;
                return Ok(
                    json!({"path":path,"text":text.lines().map(|line|format!("+{line}\n")).collect::<String>(),"kind":"untracked"}),
                );
            }
            // Deleted tracked files may be diffed from Git objects; an existing
            // file must still be an ordinary, single-link file under the tree.
            match parent(&tree.dir, &path) {
                Ok((directory, name)) => match directory.symlink_metadata(&name) {
                    Ok(_) => {
                        regular(&directory, &name)?;
                    }
                    Err(e)
                        if e.kind() == std::io::ErrorKind::NotFound
                            && change.status.contains('D') => {}
                    Err(e) => return Err(e.into()),
                },
                Err(e)
                    if change.status.contains('D')
                        && e.chain().any(|cause| {
                            cause
                                .downcast_ref::<std::io::Error>()
                                .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
                        }) => {}
                Err(e) => return Err(e),
            }
            let mut args = vec![
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--ignore-submodules=all",
                "HEAD",
                "--",
                &path,
            ];
            if let Some(old) = &change.old_path {
                args.push(old);
            }
            let diff = git(&tree.tree.path, &args, MAX_DIFF).await?;
            Ok(json!({"path":path,"text":utf8(&diff)?,"kind":"tracked"}))
        }
        Action::Save {
            path,
            expected_revision,
            content,
            confirmed,
            ..
        } => save(tree, &path, &expected_revision, &content, confirmed).await,
        Action::OpenEditor { .. } => {
            open_editor(&tree.tree)?;
            Ok(json!({"ok":true}))
        }
        action @ (Action::Baselines { .. }
        | Action::History { .. }
        | Action::HistoryCommit { .. }
        | Action::HistoryDiff { .. }
        | Action::CommitDiff { .. }
        | Action::StructuralDiff { .. }
        | Action::StructuralCommitDiff { .. }
        | Action::ReviewSummary { .. }
        | Action::ReviewCommitSummary { .. }) => history::execute(&tree, releases, action).await,
        Action::List => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    fn run(path: &Path, args: &[&str]) {
        let result = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    struct Fixture {
        _tmp: TempDir,
        root: PathBuf,
        repo: PathBuf,
        tree: PathBuf,
        other: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("workspace");
            let repo = root.join("repos/service");
            let tree = root.join(".worktrees/DEMO-12/service");
            let other = root.join(".worktrees/DEMO-123/service");
            std::fs::create_dir_all(&repo).unwrap();
            std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
            std::fs::create_dir_all(other.parent().unwrap()).unwrap();
            run(&repo, &["init", "-q"]);
            run(&repo, &["config", "user.name", "Fixture"]);
            run(&repo, &["config", "user.email", "fixture@example.invalid"]);
            run(&repo, &["config", "core.autocrlf", "false"]);
            std::fs::write(repo.join("code.java"), b"class Demo {}\r\n").unwrap();
            std::fs::write(repo.join(".gitignore"), "build/\n").unwrap();
            std::fs::write(repo.join("remove.txt"), "deleted\n").unwrap();
            run(&repo, &["add", "."]);
            run(&repo, &["commit", "-qm", "fixture"]);
            run(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-qb",
                    "feature/DEMO-12",
                    tree.to_str().unwrap(),
                ],
            );
            run(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-qb",
                    "feature/DEMO-123",
                    other.to_str().unwrap(),
                ],
            );
            Self {
                _tmp: tmp,
                root,
                repo,
                tree,
                other,
            }
        }
        async fn list(&self) -> Value {
            execute(
                &self._tmp.path().join("state"),
                vec![self.root.clone()],
                profiles(&Store::new(&self._tmp.path().join("state")), "DEMO-12", &[]).unwrap(),
                Action::List,
            )
            .await
            .unwrap()
        }
        async fn call(&self, action: Action) -> Result<Value> {
            execute(
                &self._tmp.path().join("state"),
                vec![self.root.clone()],
                profiles(&Store::new(&self._tmp.path().join("state")), "DEMO-12", &[]).unwrap(),
                action,
            )
            .await
        }
    }
    #[test]
    fn valid_paths_and_strict_protocol() {
        for bad in [
            "",
            "../outside",
            "a/../b",
            "/etc/passwd",
            "C:/foo",
            "a\\b",
            ".git/config",
            ".GIT/config",
            ".env",
            "a/secret.pem",
            "foo:stream",
            "a/NUL.txt",
            "a/abc.",
            "a/./b",
            "a//b",
        ] {
            assert!(!safe_path(bad), "{bad}")
        }
        assert!(safe_path("src/Example file.java"));
        assert!(branch_mentions("feature/DEMO-12-fix", "DEMO-12"));
        assert!(!branch_mentions("feature/DEMO-123", "DEMO-12"));
        let req: Request =
            serde_json::from_value(json!({"key":"DEMO-12","action":"inspect","tree":"id"}))
                .unwrap();
        assert!(matches!(req.action, Action::Inspect { .. }));
        assert!(
            serde_json::from_value::<Request>(
                json!({"key":"DEMO-12","action":"inspect","tree":"id","extra":"C:/other"})
            )
            .is_err()
        );
    }
    #[tokio::test]
    async fn exact_worktree_discovery_changes_and_conflict_safe_save() {
        let f = Fixture::new();
        let listed = f.list().await;
        assert_eq!(listed["trees"].as_array().unwrap().len(), 1, "{listed:?}");
        let id = listed["trees"][0]["id"].as_str().unwrap().to_owned();
        assert_eq!(listed["trees"][0]["profile"], "DEMO-12");
        std::fs::write(f.tree.join("code.java"), "class Changed {}\r\n").unwrap();
        std::fs::remove_file(f.tree.join("remove.txt")).unwrap();
        std::fs::write(f.tree.join("added.txt"), "new\n").unwrap();
        std::fs::create_dir(f.tree.join("build")).unwrap();
        std::fs::write(f.tree.join("build/ignored.txt"), "ignored").unwrap();
        std::fs::write(f.tree.join(".env"), "fixture-secret").unwrap();
        let data = f.call(Action::Inspect { tree: id.clone() }).await.unwrap();
        let files = data["files"].as_array().unwrap();
        assert!(files.contains(&json!("code.java")) && files.contains(&json!("added.txt")));
        assert!(!files.contains(&json!("build/ignored.txt")) && !files.contains(&json!(".env")));
        assert!(
            data["changes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["path"] == "remove.txt" && c["status"] == " D")
        );
        let diff = f
            .call(Action::Diff {
                tree: id.clone(),
                path: "code.java".into(),
            })
            .await
            .unwrap();
        assert!(diff["text"].as_str().unwrap().contains("+class Changed"));
        let deleted = f
            .call(Action::Diff {
                tree: id.clone(),
                path: "remove.txt".into(),
            })
            .await
            .unwrap();
        assert!(deleted["text"].as_str().unwrap().contains("-deleted"));
        let read = f
            .call(Action::Read {
                tree: id.clone(),
                path: "code.java".into(),
            })
            .await
            .unwrap();
        assert_eq!(read["line_ending"], "crlf");
        let version = read["revision"].as_str().unwrap().to_owned();
        assert!(
            f.call(Action::Save {
                tree: id.clone(),
                path: "code.java".into(),
                expected_revision: version.clone(),
                content: "denied".into(),
                confirmed: false
            })
            .await
            .is_err()
        );
        let saved = f
            .call(Action::Save {
                tree: id.clone(),
                path: "code.java".into(),
                expected_revision: version.clone(),
                content: "class Manual {}\n".into(),
                confirmed: true,
            })
            .await
            .unwrap();
        assert_ne!(saved["revision"], version);
        assert_eq!(
            std::fs::read(f.tree.join("code.java")).unwrap(),
            b"class Manual {}\r\n"
        );
        std::fs::write(f.tree.join("code.java"), "agent newer\r\n").unwrap();
        assert!(
            f.call(Action::Save {
                tree: id.clone(),
                path: "code.java".into(),
                expected_revision: saved["revision"].as_str().unwrap().into(),
                content: "stale".into(),
                confirmed: true
            })
            .await
            .is_err()
        );
        assert_eq!(
            std::fs::read(f.tree.join("code.java")).unwrap(),
            b"agent newer\r\n"
        );
        assert_eq!(
            std::fs::read(f.repo.join("code.java")).unwrap(),
            b"class Demo {}\r\n"
        );
        assert_eq!(
            std::fs::read(f.other.join("code.java")).unwrap(),
            b"class Demo {}\r\n"
        );
        assert!(
            f.call(Action::Read {
                tree: id.clone(),
                path: "../DEMO-123/service/code.java".into()
            })
            .await
            .is_err()
        );
        run(&f.tree, &["switch", "-qc", "feature/DEMO-123-other"]);
        assert!(
            f.call(Action::Read {
                tree: id,
                path: "code.java".into()
            })
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn parent_folder_accepts_only_verified_child_branch_and_rechecks_writes() {
        let f = Fixture::new();
        run(&f.tree, &["switch", "-qc", "feature/DEMO-22-continuation"]);
        let denied = f.list().await;
        assert_eq!(denied["trees"].as_array().unwrap().len(), 0);
        assert_eq!(denied["skipped"], 1);
        let state = f._tmp.path().join("state");
        let store = Store::new(&state);
        let allowed = || profiles(&store, "DEMO-12", &["DEMO-22".into()]).unwrap();
        let listed = execute(&state, vec![f.root.clone()], allowed(), Action::List)
            .await
            .unwrap();
        assert_eq!(listed["trees"].as_array().unwrap().len(), 1, "{listed:?}");
        assert_eq!(listed["trees"][0]["profile"], "DEMO-12");
        assert_eq!(listed["trees"][0]["branch"], "feature/DEMO-22-continuation");
        let id = listed["trees"][0]["id"].as_str().unwrap().to_owned();
        let mut read = execute(
            &state,
            vec![f.root.clone()],
            allowed(),
            Action::Read {
                tree: id.clone(),
                path: "code.java".into(),
            },
        )
        .await
        .unwrap();
        let revision = read["revision"].as_str().unwrap().to_owned();
        assert!(
            f.call(Action::Save {
                tree: id.clone(),
                path: "code.java".into(),
                expected_revision: revision.clone(),
                content: "must not write".into(),
                confirmed: true
            })
            .await
            .is_err()
        );
        read = execute(
            &state,
            vec![f.root.clone()],
            allowed(),
            Action::Save {
                tree: id.clone(),
                path: "code.java".into(),
                expected_revision: revision,
                content: "class Updated {}\n".into(),
                confirmed: true,
            },
        )
        .await
        .unwrap();
        run(&f.tree, &["switch", "-qc", "feature/DEMO-222-unrelated"]);
        assert!(
            execute(
                &state,
                vec![f.root.clone()],
                allowed(),
                Action::Save {
                    tree: id,
                    path: "code.java".into(),
                    expected_revision: read["revision"].as_str().unwrap().into(),
                    content: "must not write".into(),
                    confirmed: true
                }
            )
            .await
            .is_err()
        );
        assert_eq!(
            std::fs::read(f.tree.join("code.java")).unwrap(),
            b"class Updated {}\r\n"
        );
        // Even among the parent's verified children, a child folder cannot
        // point to a sibling's branch.
        let siblings = profiles(&store, "DEMO-12", &["DEMO-22".into(), "DEMO-123".into()]).unwrap();
        run(&f.other, &["switch", "-qc", "feature/DEMO-22-wrong-folder"]);
        let listed = execute(&state, vec![f.root.clone()], siblings, Action::List)
            .await
            .unwrap();
        assert_eq!(listed["trees"].as_array().unwrap().len(), 0);
        assert_eq!(listed["skipped"], 2);
    }

    #[tokio::test]
    async fn linked_paths_and_main_clone_rejected() {
        let f = Fixture::new();
        let id = f.list().await["trees"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        // Hardlink within the tree must not expose or mutate the original clone.
        std::fs::hard_link(f.repo.join("code.java"), f.tree.join("linked.java")).unwrap();
        assert!(
            f.call(Action::Read {
                tree: id.clone(),
                path: "linked.java".into()
            })
            .await
            .is_err()
        );
        assert!(
            f.call(Action::Diff {
                tree: id.clone(),
                path: "linked.java".into()
            })
            .await
            .is_err()
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(f.repo.join("code.java"), f.tree.join("alias.java"))
                .unwrap();
            assert!(
                f.call(Action::Read {
                    tree: id.clone(),
                    path: "alias.java".into()
                })
                .await
                .is_err()
            );
            std::os::unix::fs::symlink(&f.repo, f.tree.join("alias-dir")).unwrap();
            assert!(
                f.call(Action::Read {
                    tree: id.clone(),
                    path: "alias-dir/code.java".into()
                })
                .await
                .is_err()
            );
            std::os::unix::fs::symlink(&f.repo, f.tree.parent().unwrap().join("clone-link"))
                .unwrap();
        }
        let clone = f.tree.parent().unwrap().join("regular-clone");
        std::fs::create_dir(&clone).unwrap();
        run(&clone, &["init", "-q"]);
        assert_eq!(f.list().await["trees"].as_array().unwrap().len(), 1);
    }
}
