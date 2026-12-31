//! Exact, read-only baseline evidence for a single locally approved TED
//! development package and its explicitly configured Pist clone. Never
//! fetches into a checkout, creates a ref, starts Pist, or authorizes writes.
use crate::{config::TedConfig, work::Work};
use anyhow::{Context, Result, bail, ensure};
use cap_fs_ext::{FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt};

pub(crate) mod pist_context;

const MAX_RECORD: usize = 1024 * 1024;
const MAX_OUTPUT: usize = 64 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(20);

fn local_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with(['.', '-'])
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn full_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn valid_refname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && !s.starts_with('-')
        && !s.ends_with('.')
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        && s.split('/')
            .all(|p| !p.is_empty() && !p.starts_with('.') && !p.ends_with(".lock"))
}

#[derive(Deserialize)]
struct PistIdentity {
    workspace: PathBuf,
    repos: Option<PathBuf>,
    #[serde(default)]
    services: BTreeMap<String, PistService>,
    #[serde(default)]
    libs: BTreeMap<String, PistLib>,
    #[serde(default)]
    worktree: PistWorktree,
}

#[derive(Default, Deserialize)]
struct PistWorktree {
    #[serde(default)]
    legacy: BTreeMap<String, BTreeMap<String, toml::Value>>,
}
#[derive(Deserialize)]
struct PistService {
    repo: Option<PathBuf>,
    port: u16,
}
#[derive(Deserialize)]
struct PistLib {
    repo: Option<PathBuf>,
}
impl PistIdentity {
    fn new_target(&self, story: &str, package: &PackageIdentity) -> Result<()> {
        for profile in [story, package.subtask.as_str()] {
            ensure!(
                !self
                    .worktree
                    .legacy
                    .get(profile)
                    .is_some_and(|services| services.contains_key(&package.service)),
                "Mevcut legacy worktree için yeni iş kanıtı üretilemez"
            );
            let parent = self.workspace.join(".worktrees").join(profile);
            for dir in [self.workspace.join(".worktrees"), parent.clone()] {
                match std::fs::symlink_metadata(&dir) {
                    Ok(meta) => {
                        ensure!(
                            meta.is_dir() && !meta.file_type().is_symlink(),
                            "Worktree üst dizini normal değil"
                        );
                        #[cfg(windows)]
                        ensure!(
                            std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 == 0,
                            "Worktree üst dizini reparse point olamaz"
                        );
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => bail!("Worktree üst dizini doğrulanamadı"),
                }
            }
            let target = parent.join(&package.service);
            match std::fs::symlink_metadata(&target) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Ok(_) => {
                    bail!("Mevcut ebeveyn/alt görev worktree kaydı var; yerel çalışmayı koruyun")
                }
                Err(_) => bail!("Worktree hedefi doğrulanamadı"),
            }
        }
        Ok(())
    }
    // Same path resolution as Pist Config::repo; never scan similarly named
    // repositories. These fields prove identity, not full Pist config validity.
    fn clone_of(&self, service: &str) -> Result<(PathBuf, &'static str)> {
        ensure!(
            self.workspace.is_absolute(),
            "Pist workspace mutlak dizin olmalı"
        );
        let mut ports = BTreeSet::new();
        ensure!(
            self.services
                .iter()
                .all(|(id, s)| local_name(id) && s.port != 0 && ports.insert(s.port))
                && self
                    .libs
                    .keys()
                    .all(|id| local_name(id) && !self.services.contains_key(id)),
            "Pist servis/kütüphane kimlikleri çelişkili"
        );
        let (own, kind) = match (self.services.get(service), self.libs.get(service)) {
            (Some(s), None) => (s.repo.as_ref(), "service"),
            (None, Some(l)) => (l.repo.as_ref(), "library"),
            _ => bail!("Pist ayarında tam servis/kütüphane kimliği bulunamadı"),
        };
        let path = own.map(|p| self.workspace.join(p)).unwrap_or_else(|| {
            self.workspace
                .join(self.repos.as_deref().unwrap_or(Path::new("repos")))
                .join(service)
        });
        Ok((path, kind))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveFile {
    #[serde(default = "version_one")]
    version: u32,
    #[serde(default)]
    services: BTreeMap<String, String>,
}
fn version_one() -> u32 {
    1
}

fn home() -> Result<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .context("Kullanıcı klasörü ayarlı değil")
}
fn paths() -> Result<(PathBuf, PathBuf)> {
    let pist = match std::env::var_os("PIST_HOME") {
        Some(v) => PathBuf::from(v),
        None => home()?.join(".pist"),
    }
    .join("pist.toml");
    let live = match std::env::var_os("LIVE_VERSIONS_FILE") {
        Some(v) => PathBuf::from(v),
        None => home()?.join(".live-versions.toml"),
    };
    ensure!(
        pist.is_absolute() && live.is_absolute(),
        "Pist ve canlı kayıt yolları mutlak olmalı"
    );
    Ok((pist, live))
}

/// Bounded regular-file read, no linked leaf. Never return file contents/errors
/// from the user's configuration (could contain credentials).
fn read_file(path: &Path) -> Result<Vec<u8>> {
    let dir = Dir::open_ambient_dir(
        path.parent().context("Kayıt yolu geçersiz")?,
        ambient_authority(),
    )
    .context("Kayıt dizini açılamadı")?;
    let leaf = path.file_name().context("Kayıt adı geçersiz")?;
    let before = dir.symlink_metadata(leaf)?;
    ensure!(
        before.is_file() && !before.file_type().is_symlink() && before.nlink() == 1,
        "Kayıt normal ve tek bağlantılı dosya olmalı"
    );
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    let file = dir
        .open_with(leaf, &opts)
        .context("Kayıt okunamadı (bağlantılı dosya kabul edilmez)")?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && (before.dev(), before.ino()) == (meta.dev(), meta.ino()),
        "Kayıt dosyası kimliği değişti"
    );
    #[cfg(windows)]
    ensure!(
        cap_std::fs::MetadataExt::file_attributes(&meta) & 0x400 == 0,
        "Kayıt reparse point olamaz"
    );
    let mut bytes = Vec::new();
    file.take((MAX_RECORD + 1) as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_RECORD, "Kayıt boyutu sınırı aşıldı");
    Ok(bytes)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PackageIdentity {
    subtask: String,
    service: String,
    branch: String,
}
fn binding(
    bytes: &[u8],
    key: &str,
    id: &str,
    expected_revision: u64,
    expected_binding: &str,
) -> Result<PackageIdentity> {
    let w: Work =
        serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("İş kaydı geçersiz"))?;
    ensure!(
        w.key == key
            && w.analysis
                .as_ref()
                .is_some_and(|a| a.revision == expected_revision)
            && w.development_ready()
            && w.package_binding_digest() == expected_binding
            && w.package_target_ready(id),
        "Güncel analiz ve tekil paket bağının doğrulanması gerekli"
    );
    let p = w
        .packages
        .iter()
        .find(|p| p.id == id)
        .context("Paket bulunamadı")?;
    ensure!(
        local_name(&p.repo) && valid_refname(&p.branch) && !p.branch.starts_with("refs/"),
        "Paket servis/branch kimliği geçersiz"
    );
    Ok(PackageIdentity {
        subtask: p.subtask.clone(),
        service: p.repo.clone(),
        branch: p.branch.clone(),
    })
}

// Only credential-free HTTPS and explicitly configured absolute local paths.
// No helpers, query credentials, relative paths, or arbitrary caller URLs.
fn valid_origin(s: &str) -> bool {
    if s.is_empty()
        || s.len() > 2048
        || s.starts_with('-')
        || s.contains("::")
        || s.chars().any(|c| c.is_control())
    {
        return false;
    }
    if let Some(rest) = s.strip_prefix("https://") {
        let Some((authority, path)) = rest.split_once('/') else {
            return false;
        };
        !authority.is_empty()
            && !authority.contains(['@', '?', '#', '\\', '%'])
            && !path.is_empty()
            && !path.contains(['?', '#', '\\'])
            && !s.chars().any(char::is_whitespace)
    } else {
        let p = Path::new(s);
        p.is_absolute()
            && !s.contains("://")
            && !s.starts_with("//")
            && !s.starts_with("\\\\")
            && !p
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
    }
}

fn repo_identity(origin: &str) -> Option<String> {
    let (_, path) = origin.strip_prefix("https://")?.split_once('/')?;
    let mut parts = path.trim_end_matches('/').rsplit('/');
    let repo = parts.next()?;
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let project = parts.next()?;
    (local_name(project) && local_name(repo)).then(|| format!("{project}/{repo}"))
}
pub(crate) fn configured_https_repo(origin: &str) -> Option<String> {
    valid_origin(origin)
        .then(|| repo_identity(origin))
        .flatten()
}

fn live_ref(
    bytes: &[u8],
    service: &str,
    live_key: &str,
    config: &TedConfig,
    origin: &str,
) -> Result<String> {
    let file: LiveFile =
        toml::from_str(std::str::from_utf8(bytes).context("Canlı kayıt UTF-8 değil")?)
            .map_err(|_| anyhow::anyhow!("Canlı kayıt geçersiz"))?;
    ensure!(file.version == 1, "Canlı kayıt sürümü desteklenmiyor");
    // Exact service is an explicit identity. Other environment keys require
    // a configured releases.repos mapping to the configured origin's repo.
    // An explicitly contradictory map also blocks the exact service.
    let mapping = config.releases.repos.get(live_key);
    if let Some(mapped) = config.releases.repos.get(service) {
        ensure!(
            repo_identity(origin).is_some_and(|identity| mapped.eq_ignore_ascii_case(&identity)),
            "Servis releases.repos bağı origin ile çelişiyor"
        );
    }
    if live_key != service || mapping.is_some() {
        ensure!(
            mapping.is_some_and(|mapped| repo_identity(origin)
                .is_some_and(|identity| mapped.eq_ignore_ascii_case(&identity))),
            "Canlı kayıt için açık ve eşleşen releases.repos bağı gerekli"
        );
    }
    file.services
        .get(live_key)
        .cloned()
        .context("Tam canlı kayıt anahtarı bulunamadı")
}

fn refs(reference: &str) -> Result<Vec<String>> {
    ensure!(
        valid_refname(reference)
            && !full_sha(reference)
            && !matches!(
                reference,
                "HEAD" | "origin/HEAD" | "refs/remotes/origin/HEAD"
            ),
        "Tam uzak branch/tag gerekli; SHA, HEAD veya fallback kabul edilmez"
    );
    if let Some(branch) = reference
        .strip_prefix("origin/")
        .or_else(|| reference.strip_prefix("refs/remotes/origin/"))
    {
        ensure!(valid_refname(branch), "Uzak branch geçersiz");
        return Ok(vec![format!("refs/heads/{branch}")]);
    }
    if reference.starts_with("refs/") {
        ensure!(
            reference
                .strip_prefix("refs/heads/")
                .or_else(|| reference.strip_prefix("refs/tags/"))
                .is_some_and(valid_refname),
            "Ref türü geçersiz"
        );
        return Ok(vec![reference.into()]);
    }
    Ok(vec![
        format!("refs/heads/{reference}"),
        format!("refs/tags/{reference}"),
    ])
}

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self> {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce)
            .map_err(|_| anyhow::anyhow!("Geçici dizin kimliği oluşturulamadı"))?;
        let name: String = nonce.iter().map(|v| format!("{v:02x}")).collect();
        let p = std::env::temp_dir().join(format!("ted-live-proof-{name}"));
        std::fs::create_dir(&p)?;
        Ok(Self(p))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}
async fn read_bound(mut stream: impl AsyncRead + Unpin) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    (&mut stream)
        .take((MAX_OUTPUT + 1) as u64)
        .read_to_end(&mut out)
        .await?;
    ensure!(out.len() <= MAX_OUTPUT, "Git çıktısı sınırı aşıldı");
    Ok(out)
}

/// All Git calls are fixed plumbing. The remote call runs away from the
/// user's repository with no local/user/system configuration or helpers.
/// No lazy fetch, hook, URL rewrite, dynamic credential command or prompt.
async fn git(cwd: &Path, scratch: &Scratch, args: &[&str], remote: bool) -> Result<String> {
    let mut cmd = crate::background_process::async_tool_command("git");
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if name.starts_with("GIT_")
            || matches!(name.as_str(), "SSH_ASKPASS" | "SSH_ASKPASS_REQUIRE")
        {
            cmd.env_remove(key);
        }
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    cmd.current_dir(cwd)
        .args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "http.followRedirects=false",
            "-c",
            "credential.helper=",
            "-c",
            "core.askPass=",
        ])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_SYSTEM", null)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", if remote { "https:file" } else { "" })
        .env("HOME", &scratch.0)
        .env("USERPROFILE", &scratch.0)
        .env("XDG_CONFIG_HOME", &scratch.0)
        .env(
            "GIT_CEILING_DIRECTORIES",
            cwd.parent().context("Git dizini geçersiz")?,
        )
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().context("Git başlatılamadı")?;
    let out = child.stdout.take().context("Git stdout yok")?;
    let err = child.stderr.take().context("Git stderr yok")?;
    tokio::time::timeout(GIT_TIMEOUT, async {
        let (bytes, _) = tokio::try_join!(read_bound(out), read_bound(err))?;
        ensure!(
            child.wait().await?.success(),
            "Git doğrulaması başarısız; ref/izin veya güncel yerel nesne gerekli"
        );
        String::from_utf8(bytes).context("Git çıktısı geçersiz")
    })
    .await
    .context("Git doğrulaması zaman aşımı")?
}

async fn checkout(path: &Path, origin: &str, scratch: &Scratch) -> Result<()> {
    ensure!(path.is_absolute(), "Klon yolu mutlak olmalı");
    let dotgit = path.join(".git");
    let meta =
        std::fs::symlink_metadata(&dotgit).context("Pist ana klonu .git dizini bulunamadı")?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "Pist ana klonu bağlı worktree olamaz"
    );
    #[cfg(windows)]
    ensure!(
        std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 == 0,
        "Git dizini reparse point olamaz"
    );
    let out = git(
        path,
        scratch,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
        ],
        false,
    )
    .await?;
    let actual: Vec<PathBuf> = out
        .lines()
        .map(|p| PathBuf::from(p).canonicalize())
        .collect::<std::io::Result<_>>()?;
    let root = path.canonicalize()?;
    let metadata = dotgit.canonicalize()?;
    ensure!(
        actual == [root, metadata.clone(), metadata] && !dotgit.join("info/grafts").exists(),
        "Tam ana klon kimliği doğrulanamadı"
    );
    let raw = git(
        path,
        scratch,
        &["config", "--local", "--get-all", "remote.origin.url"],
        false,
    )
    .await?;
    let effective = git(
        path,
        scratch,
        &["remote", "get-url", "--all", "origin"],
        false,
    )
    .await?;
    ensure!(
        raw.lines().eq([origin]) && effective.lines().eq([origin]),
        "Tekil gerçek origin TED ayarıyla birebir eşleşmiyor"
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Advertisement {
    reference: String,
    object: String,
    commit: String,
    epic_sha: Option<String>,
}
fn parse_advertisement(out: &str, candidates: &[String]) -> Result<Advertisement> {
    let mut rows = BTreeMap::new();
    for line in out.lines() {
        let (sha, name) = line.split_once('\t').context("Uzak ref çıktısı geçersiz")?;
        ensure!(
            full_sha(sha) && sha.bytes().any(|b| b != b'0'),
            "Uzak nesne kimliği geçersiz"
        );
        let expected = candidates.iter().any(|r| {
            name == r
                || (r.starts_with("refs/tags/") && name.strip_suffix("^{}") == Some(r.as_str()))
        });
        ensure!(
            expected
                && rows
                    .insert(name.to_owned(), sha.to_ascii_lowercase())
                    .is_none(),
            "Uzak ref çıktısı çelişkili"
        );
    }
    let present: Vec<_> = candidates
        .iter()
        .filter(|r| rows.contains_key(*r))
        .collect();
    ensure!(
        present.len() == 1,
        "Canlı ref uzakta yok veya birden fazla branch/tag var"
    );
    let reference = present[0];
    let object = rows.get(reference).unwrap().clone();
    let commit = rows
        .get(&format!("{reference}^{{}}"))
        .cloned()
        .unwrap_or_else(|| object.clone());
    ensure!(
        rows.len() == 1 + usize::from(rows.contains_key(&format!("{reference}^{{}}")))
            && object.len() == commit.len(),
        "Uzak tag/ref kanıtı çelişkili"
    );
    Ok(Advertisement {
        reference: reference.clone(),
        object,
        commit,
        epic_sha: None,
    })
}

/// Internal pre-branch target, admitted by the exact configured epic allow
/// identity before invoking the proof. No endpoint or checkout from callers.
pub(crate) struct EpicTarget<'a> {
    pub reference: &'a str,
    pub expected_sha: Option<&'a str>,
}

fn split_epic_advertisement(
    out: &str,
    candidates: &[String],
    epic: Option<&EpicTarget<'_>>,
) -> Result<Advertisement> {
    let Some(epic) = epic else {
        return parse_advertisement(out, candidates);
    };
    let mut baseline = String::new();
    let mut epic_sha = None;
    for line in out.lines() {
        let (sha, name) = line.split_once('\t').context("Uzak ref çıktısı geçersiz")?;
        if name == epic.reference {
            ensure!(
                full_sha(sha) && sha.bytes().any(|b| b != b'0') && epic_sha.is_none(),
                "Epic uzak nesne kanıtı çelişkili"
            );
            epic_sha = Some(sha.to_ascii_lowercase());
        } else {
            baseline.push_str(line);
            baseline.push('\n');
        }
    }
    let sha = epic_sha.context("Tam epic branch uzakta bulunamadı")?;
    ensure!(
        epic.expected_sha
            .is_none_or(|expected| expected.eq_ignore_ascii_case(&sha)),
        "Beklenen epic SHA değişti; yeniden gözlem gerekli"
    );
    let mut parsed = parse_advertisement(&baseline, candidates)?;
    ensure!(
        parsed.commit.len() == sha.len(),
        "Epic/canlı SHA biçimi çelişkili"
    );
    parsed.epic_sha = Some(sha);
    Ok(parsed)
}

async fn advertise(
    origin: &str,
    candidates: &[String],
    package: &PackageIdentity,
    scratch: &Scratch,
    epic: Option<&EpicTarget<'_>>,
) -> Result<Advertisement> {
    // One remote advertisement checks the live ref and detects any visible
    // existing task branch; do not infer absence from stale local tracking
    // refs (or assert hidden refs do not exist). Both observations use
    // this exact same query.
    let task_ref = format!("refs/heads/{}", package.branch);
    let mut patterns = candidates.to_vec();
    if let Some(epic) = epic {
        ensure!(
            epic.reference != task_ref
                && !candidates.iter().any(|r| r == epic.reference)
                && epic
                    .reference
                    .strip_prefix("refs/heads/")
                    .is_some_and(valid_refname),
            "Epic, görev ve canlı ref kimlikleri bağımsız olmalı"
        );
        patterns.push(epic.reference.into());
    }
    if !patterns.contains(&task_ref) {
        patterns.push(task_ref.clone());
    }
    patterns.extend(
        candidates
            .iter()
            .filter(|r| r.starts_with("refs/tags/"))
            .map(|r| format!("{r}^{{}}")),
    );
    let mut args = vec!["ls-remote", "--", origin];
    args.extend(patterns.iter().map(String::as_str));
    let out = git(&scratch.0, scratch, &args, true).await?;
    ensure!(
        !out.lines().any(|line| line
            .split_once('\t')
            .is_some_and(|(_, name)| name == task_ref)),
        "Uzak görev branch'i zaten var; mevcut çalışmayı koruyun"
    );
    split_epic_advertisement(&out, candidates, epic)
}
async fn new_branch(path: &Path, package: &PackageIdentity, scratch: &Scratch) -> Result<()> {
    let branch = format!("refs/heads/{}", package.branch);
    let found = git(
        path,
        scratch,
        &["for-each-ref", "--format=%(refname)", &branch],
        false,
    )
    .await?;
    ensure!(
        found.trim().is_empty(),
        "Mevcut görev branch'i var; otomatik canlı taban seçimi yok"
    );
    Ok(())
}

async fn local_snapshot(path: &Path, a: &Advertisement, scratch: &Scratch) -> Result<()> {
    // Branches require *origin tracking*, never a local branch. Tags require
    // the exact advertised tag object (including annotated object identity).
    let local = if let Some(branch) = a.reference.strip_prefix("refs/heads/") {
        format!("refs/remotes/origin/{branch}")
    } else {
        a.reference.clone()
    };
    let observed = git(
        path,
        scratch,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(symref)",
            &local,
        ],
        false,
    )
    .await?;
    let mut lines = observed.lines();
    let mut fields = lines
        .next()
        .context("Yerel uzak-izleme ref/tag yok; yetkili fetch gerekli")?
        .split('\0');
    ensure!(
        fields.next() == Some(local.as_str())
            && fields.next() == Some(a.object.as_str())
            && fields.next() == Some("")
            && fields.next().is_none()
            && lines.next().is_none(),
        "Yerel tam uzak-izleme ref/tag güncel uzak nesneyle eşleşmiyor veya sembolik; yetkili fetch sonrası yeniden doğrulayın"
    );
    let kind = git(path, scratch, &["cat-file", "-t", &a.commit], false).await?;
    ensure!(
        kind.trim() == "commit",
        "Canlı ref gerçek commit nesnesine çözülmedi"
    );
    if a.object != a.commit {
        let kind = git(path, scratch, &["cat-file", "-t", &a.object], false).await?;
        ensure!(
            kind.trim() == "tag",
            "Uzak annotated tag nesnesi doğrulanamadı"
        );
        let peeled = format!("{}^{{commit}}", a.object);
        let local_commit = git(
            path,
            scratch,
            &["rev-parse", "--verify", "--end-of-options", &peeled],
            false,
        )
        .await?;
        ensure!(
            local_commit.trim() == a.commit,
            "Uzak annotated tag hedefi yerel nesneyle eşleşmiyor"
        );
    }
    Ok(())
}

pub(crate) struct ProofRequest<'a> {
    pub key: &'a str,
    pub package: &'a str,
    pub expected_revision: u64,
    pub expected_binding: &'a str,
    pub live_key: &'a str,
}

pub(crate) async fn prove(
    config: &TedConfig,
    state: &Path,
    key: &str,
    package: &str,
    expected_revision: u64,
    expected_binding: &str,
    live_key: &str,
) -> Result<Value> {
    tokio::time::timeout(
        Duration::from_secs(60),
        prove_inner(
            config,
            state,
            ProofRequest {
                key,
                package,
                expected_revision,
                expected_binding,
                live_key,
            },
            None,
        ),
    )
    .await
    .context("Canlı kanıt toplam zaman sınırı")?
}

pub(crate) async fn prove_with_epic(
    config: &TedConfig,
    state: &Path,
    request: ProofRequest<'_>,
    epic: &EpicTarget<'_>,
) -> Result<Value> {
    tokio::time::timeout(
        Duration::from_secs(60),
        prove_inner(config, state, request, Some(epic)),
    )
    .await
    .context("Canlı/epic kanıt toplam zaman sınırı")?
}

async fn prove_inner(
    config: &TedConfig,
    state: &Path,
    request: ProofRequest<'_>,
    epic: Option<&EpicTarget<'_>>,
) -> Result<Value> {
    let ProofRequest {
        key,
        package,
        expected_revision,
        expected_binding,
        live_key,
    } = request;
    ensure!(
        key.len() <= 80
            && crate::radar_bridge::valid_issue_key(key)
            && local_name(package)
            && expected_binding.len() == 64
            && expected_binding.bytes().all(|b| b.is_ascii_hexdigit())
            && local_name(live_key),
        "Paket canlı kanıt parametreleri geçersiz"
    );
    let state = state.canonicalize().context("İş durum dizini bulunamadı")?;
    let work_dir = crate::work::Store::new(&state).dir(key)?;
    ensure!(
        work_dir.canonicalize()? == work_dir,
        "Bağlantılı iş dizini kullanılamaz"
    );
    let work_path = work_dir.join("work.json");
    let work_bytes = read_file(&work_path)?;
    let identity = binding(
        &work_bytes,
        key,
        package,
        expected_revision,
        expected_binding,
    )?;
    let agent = config
        .agent
        .repos
        .get(&identity.service)
        .context("Tam TED agent.repos bağı gerekli")?;
    let origin = agent
        .origin_url
        .as_deref()
        .filter(|s| valid_origin(s))
        .context("Açık, kimlik bilgisiz HTTPS origin veya mutlak yerel repo yolu gerekli")?;
    if epic.is_some() {
        ensure!(
            configured_https_repo(origin).is_some(),
            "Epic evidence requires a configured credential-free HTTPS repository"
        );
    }
    let agent_path = agent
        .path
        .as_ref()
        .context("TED ayarında açık ana klon yolu gerekli")?;
    ensure!(agent_path.is_absolute(), "TED ana klon yolu mutlak olmalı");
    let (pist_path, live_path) = paths()?;
    let pist_bytes = read_file(&pist_path)?;
    let pist: PistIdentity =
        toml::from_str(std::str::from_utf8(&pist_bytes).context("Pist ayarı UTF-8 değil")?)
            .map_err(|_| anyhow::anyhow!("Pist ayarı geçersiz"))?;
    let (clone, kind) = pist.clone_of(&identity.service)?;
    pist.new_target(key, &identity)?;
    let canonical = clone.canonicalize()?;
    ensure!(
        canonical == agent_path.canonicalize()?,
        "TED/Pist ana klon kimlikleri eşleşmiyor"
    );
    let live_bytes = read_file(&live_path)?;
    let reference = live_ref(&live_bytes, &identity.service, live_key, config, origin)?;
    let candidates = refs(&reference)?;
    let scratch = Scratch::new()?;
    checkout(&clone, origin, &scratch).await?;
    new_branch(&clone, &identity, &scratch).await?;
    let before = advertise(origin, &candidates, &identity, &scratch, epic).await?;
    local_snapshot(&clone, &before, &scratch).await?;
    let after = advertise(origin, &candidates, &identity, &scratch, epic).await?;
    ensure!(
        before == after,
        "Uzak canlı/epic ref doğrulama sırasında değişti"
    );
    checkout(&clone, origin, &scratch).await?;
    local_snapshot(&clone, &after, &scratch).await?;
    new_branch(&clone, &identity, &scratch).await?;
    pist.new_target(key, &identity)?;
    ensure!(
        clone.canonicalize()? == canonical
            && agent_path.canonicalize()? == canonical
            && read_file(&work_path)? == work_bytes
            && read_file(&pist_path)? == pist_bytes
            && read_file(&live_path)? == live_bytes
            && binding(
                &work_bytes,
                key,
                package,
                expected_revision,
                expected_binding
            )? == identity,
        "Paket/ayar/canlı kayıt kanıtı değişti; tekrar doğrulayın"
    );
    let mut proof = json!({"schema":1,"story":key,"package":package,"analysis_revision":expected_revision,
        "package_binding_digest":expected_binding,"subtask":identity.subtask,"service":identity.service,
        "branch":identity.branch,"pist_kind":kind,"live_key":live_key,"configured_ref":reference,
        "remote_ref":after.reference,"remote_object_sha":after.object,"commit_sha":after.commit,
        "origin_verified":true,"local_snapshot_matches":true,"remote_rechecked":true,"task_branch_advertised":false,
        "checked_at":chrono::Utc::now().to_rfc3339(),"worktree_preparation_authorized":false,"write_authorized":false,"deploy_proven":false,"writes":"none",
        "note":"Snapshot only. Re-run before explicit authorized Pist strict worktree preparation; does not authorize or create a worktree."});
    if let Some(epic) = epic {
        use sha2::{Digest, Sha256};
        proof["work_snapshot_digest"] = json!(format!("{:x}", Sha256::digest(&work_bytes)));
        proof["epic_ref"] = json!(epic.reference);
        proof["epic_sha"] = json!(after.epic_sha.context("Epic gözlemi eksik")?);
    }
    Ok(proof)
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    #[test]
    fn environment_alias_requires_explicit_origin_repo_mapping() {
        let mut config = TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        config.releases.repos.clear();
        config.releases.default_project = "DEMO".into();
        let data = b"version=1\n[services]\nsvc='v1'\nsvc-test='v2'\n";
        let origin = "https://git.example.invalid/scm/DEMO/svc.git";
        assert_eq!(live_ref(data, "svc", "svc", &config, origin).unwrap(), "v1");
        assert!(live_ref(data, "svc", "svc-test", &config, origin).is_err());
        config
            .releases
            .repos
            .insert("svc-test".into(), "DEMO/svc".into());
        assert_eq!(
            live_ref(data, "svc", "svc-test", &config, origin).unwrap(),
            "v2"
        );
        assert!(
            live_ref(
                data,
                "svc",
                "svc-test",
                &config,
                "https://git.example.invalid/scm/DEMO/other.git"
            )
            .is_err()
        );
        config
            .releases
            .repos
            .insert("svc".into(), "OTHER/svc".into());
        assert!(live_ref(data, "svc", "svc-test", &config, origin).is_err());
    }

    #[test]
    fn exact_ref_candidates_and_advertisements_never_guess() {
        assert_eq!(refs("origin/release/1").unwrap(), ["refs/heads/release/1"]);
        assert_eq!(
            refs("refs/remotes/origin/release/1").unwrap(),
            ["refs/heads/release/1"]
        );
        assert_eq!(refs("refs/tags/v1").unwrap(), ["refs/tags/v1"]);
        for bad in [
            "HEAD",
            "origin/HEAD",
            "refs/remotes/origin/HEAD",
            A,
            "v1..v2",
            "refs/notes/foo",
            "refs/heads/",
            "foo.lock",
            "-foo",
            "refs/heads/.bad",
        ] {
            assert!(refs(bad).is_err(), "{bad}");
        }
        let choices = refs("v1").unwrap();
        let ann = format!("{A}\trefs/tags/v1\n{B}\trefs/tags/v1^{{}}\n");
        let report = parse_advertisement(&ann, &choices).unwrap();
        assert_eq!(report.object, A);
        assert_eq!(report.commit, B);
        for bad in [
            String::new(),
            format!("{A}\trefs/heads/v1\n{A}\trefs/tags/v1\n"),
            format!("{A}\trefs/tags/v1\n{A}\trefs/tags/v1\n"),
            format!("{A}\trefs/tags/v1^{{}}\n"),
            format!("{A}\trefs/tags/v2\n"),
            "0000000000000000000000000000000000000000\trefs/heads/v1\n".to_owned(),
        ] {
            assert!(parse_advertisement(&bad, &choices).is_err(), "{bad}");
        }
        assert!(!valid_origin("ext::touch"));
        assert!(!valid_origin("https://secret@example.test/p/s.git"));
        assert!(!valid_origin("https://example.test/p/s.git?token=secret"));
        assert!(valid_origin("https://example.test/p/s.git"));
    }
}
