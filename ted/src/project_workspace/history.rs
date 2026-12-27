//! Read-only local history. The caller selects a configured live record, never
//! an arbitrary ref; every read re-verifies the worktree and immutable commits.
use super::*;
use crate::releases::ReleasesConfig;
use std::collections::BTreeMap;

mod review;

const MAX_COMMITS: usize = 100;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveFile {
    #[serde(default = "live_version_one")]
    version: u32,
    #[serde(default)]
    services: BTreeMap<String, String>,
}
fn live_version_one() -> u32 {
    1
}
#[derive(Clone, Serialize)]
struct Baseline {
    key: String,
    reference: String,
}

fn live_file() -> Result<LiveFile> {
    let path = std::env::var_os("LIVE_VERSIONS_FILE")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|h| PathBuf::from(h).join(".live-versions.toml"))
        })
        .context("Canlı sürümler dosyası ayarlı değil")?;
    let mut bytes = Vec::new();
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LiveFile {
                version: 1,
                services: BTreeMap::new(),
            });
        }
        Err(err) => return Err(err).context("Canlı sürümler dosyası okunamadı"),
    };
    file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 1024 * 1024,
        "Canlı sürümler dosyası çok büyük"
    );
    let live: LiveFile =
        toml::from_str(utf8(&bytes)?).context("Canlı sürümler dosyası geçersiz")?;
    ensure!(
        live.version == 1,
        "Canlı sürümler dosyası sürümü desteklenmiyor"
    );
    Ok(live)
}

/// Extract only a project/repo identity from normal HTTPS/SSH Bitbucket URLs.
/// No URL with credentials is returned or logged.
fn repo_identity(url: &str) -> Option<(String, String)> {
    let s = url.trim().trim_end_matches('/');
    let rest = if let Some((scheme, rest)) = s.split_once("://") {
        if !matches!(scheme, "https" | "http" | "ssh") {
            return None;
        }
        rest.split_once('/')?.1
    } else {
        let (host, path) = s.split_once(':')?;
        if !host.contains('@') || host.contains('/') {
            return None;
        }
        path
    };
    if rest.contains(['?', '#', '\\']) {
        return None;
    }
    let mut parts = rest.rsplit('/');
    let repo = parts.next()?;
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let project = parts.next()?;
    if !service_name(project) || !service_name(repo) {
        return None;
    }
    Some((project.to_ascii_lowercase(), repo.to_ascii_lowercase()))
}

fn eligible(
    file: &LiveFile,
    cfg: &ReleasesConfig,
    project: &str,
    repo: &str,
    service: &str,
) -> Vec<Baseline> {
    let identity = format!("{project}/{repo}");
    file.services
        .iter()
        .filter(|(key, reference)| {
            if key.len() > 128 || reference.is_empty() || reference.len() > 512 {
                return false;
            }
            if let Some(mapped) = cfg.repos.get(*key) {
                return mapped.eq_ignore_ascii_case(&identity);
            }
            // Without an explicit mapping, authorize only the exact repository
            // slug, not a prefix (which could be another service).
            key.eq_ignore_ascii_case(repo)
                && service.eq_ignore_ascii_case(repo)
                && (cfg.default_project.is_empty()
                    || cfg.default_project.eq_ignore_ascii_case(project))
        })
        .map(|(key, reference)| Baseline {
            key: key.clone(),
            reference: reference.clone(),
        })
        .collect()
}
async fn verified_repository(tree: &Verified) -> Result<(String, String)> {
    let out = git(&tree.tree.path, &["remote", "get-url", "origin"], 16 * 1024)
        .await
        .context("Worktree origin repo kimliği okunamadı")?;
    repo_identity(utf8(&out)?).context("Worktree origin repo kimliği doğrulanamadı")
}
async fn baselines(tree: &Verified, cfg: &ReleasesConfig) -> Result<Vec<Baseline>> {
    let (project, repo) = verified_repository(tree).await?;
    let file = live_file()?;
    Ok(eligible(&file, cfg, &project, &repo, &tree.tree.service))
}

fn full_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn refs(reference: &str) -> Result<Vec<String>> {
    ensure!(
        !reference.is_empty()
            && !reference.starts_with('-')
            && reference.len() <= 512
            && reference
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_./".contains(&c))
            && !reference.contains(".."),
        "Canlı ref biçimi geçersiz"
    );
    if full_sha(reference) {
        return Ok(vec![reference.into()]);
    }
    if reference.starts_with("refs/") {
        ensure!(
            ["refs/heads/", "refs/remotes/", "refs/tags/"]
                .iter()
                .any(|p| reference.starts_with(p)),
            "Canlı ref türü geçersiz"
        );
        return Ok(vec![reference.into()]);
    }
    if reference.starts_with("origin/") {
        return Ok(vec![format!("refs/remotes/{reference}")]);
    }
    Ok(vec![
        format!("refs/heads/{reference}"),
        format!("refs/remotes/origin/{reference}"),
        format!("refs/tags/{reference}"),
    ])
}
async fn resolve(tree: &Verified, reference: &str) -> Result<String> {
    let mut commits = BTreeSet::new();
    for r in refs(reference)? {
        let peeled = format!("{r}^{{commit}}");
        if let Ok(out) = git(
            &tree.tree.path,
            &["rev-parse", "--verify", "--end-of-options", &peeled],
            128,
        )
        .await
        {
            let sha = utf8(&out)?.trim();
            if full_sha(sha) {
                commits.insert(sha.to_owned());
            }
        }
    }
    ensure!(
        commits.len() == 1,
        "Canlı ref yerel Git'te bulunamadı veya birden fazla commit'e karşılık geliyor; doğru kaydı/ref'i doğrulayın"
    );
    Ok(commits.into_iter().next().unwrap())
}
struct Snapshot {
    baseline: Baseline,
    base: String,
    head: String,
    repository: (String, String),
}
async fn snapshot(tree: &Verified, cfg: &ReleasesConfig, key: &str) -> Result<Snapshot> {
    let repository = verified_repository(tree).await?;
    let baseline=eligible(&live_file()?,cfg,&repository.0,&repository.1,&tree.tree.service).into_iter().find(|b| b.key==key)
        .context("Bu canlı sürüm kaydı seçili repo ile eşleştirilemedi; releases.repos eşlemesini kontrol edin")?;
    let base = resolve(tree, &baseline.reference).await?;
    Ok(Snapshot {
        baseline,
        base,
        head: tree.tree.head.clone(),
        repository,
    })
}
impl Snapshot {
    fn check(&self, base: &str, head: &str) -> Result<()> {
        ensure!(
            base == self.base && head == self.head,
            "Canlı ref veya branch HEAD değişti; karşılaştırmayı yenileyin"
        );
        Ok(())
    }
}
fn raw_changes(data: &[u8]) -> Vec<Change> {
    let mut fields = data.split(|b| *b == 0);
    let mut changes = Vec::new();
    while let Some(meta) = fields.next() {
        let Some(path) = fields.next() else { break };
        let Ok(meta) = utf8(meta) else { continue };
        let parts: Vec<_> = meta.split_ascii_whitespace().collect();
        if parts.len() != 5 || !parts[0].starts_with(':') {
            continue;
        }
        let regular = |mode: &str| matches!(mode, "100644" | "100755" | "000000");
        if !regular(&parts[0][1..]) || !regular(parts[1]) || !matches!(parts[4], "A" | "M" | "D") {
            continue;
        }
        if let Ok(path) = utf8(path)
            && safe_path(path)
        {
            changes.push(Change {
                path: path.into(),
                status: parts[4].into(),
                old_path: None,
            });
        }
    }
    changes
}
async fn list_changes(tree: &Verified, base: Option<&str>, head: &str) -> Result<Vec<Change>> {
    let args = if let Some(base) = base {
        vec![
            "diff",
            "--raw",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=all",
            base,
            head,
            "--",
        ]
    } else {
        vec![
            "diff-tree",
            "--root",
            "--no-commit-id",
            "-r",
            "--raw",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=all",
            head,
            "--",
        ]
    };
    let raw = git(&tree.tree.path, &args, MAX_LIST).await?;
    let result = raw_changes(&raw);
    ensure!(
        result.len() <= MAX_FILES,
        "Değişiklik listesi sınırı aşıldı"
    );
    Ok(result)
}
#[derive(Serialize)]
struct Commit {
    sha: String,
    author: String,
    date: String,
    subject: String,
}
async fn commits(tree: &Verified, s: &Snapshot) -> Result<(Vec<Commit>, bool)> {
    let range = format!("{}..{}", s.base, s.head);
    let cap = format!("--max-count={}", MAX_COMMITS + 1);
    let data = git(
        &tree.tree.path,
        &[
            "log",
            &cap,
            "--format=%H%x00%an%x00%aI%x00%s",
            "-z",
            &range,
            "--",
        ],
        MAX_LIST,
    )
    .await?;
    let mut result = Vec::new();
    let fields: Vec<_> = utf8(&data)?.split_terminator('\0').collect();
    let (rows, remainder) = fields.as_chunks::<4>();
    ensure!(remainder.is_empty(), "Git commit listesi geçersiz");
    for row in rows {
        ensure!(full_sha(row[0]), "Git commit SHA geçersiz");
        result.push(Commit {
            sha: row[0].into(),
            author: row[1].chars().take(200).collect(),
            date: row[2].chars().take(40).collect(),
            subject: row[3].chars().take(500).collect(),
        });
    }
    let truncated = result.len() > MAX_COMMITS;
    result.truncate(MAX_COMMITS);
    Ok((result, truncated))
}
async fn parent_for_commit(tree: &Verified, s: &Snapshot, commit: &str) -> Result<Option<String>> {
    ensure!(full_sha(commit), "Geçersiz commit SHA");
    // A commit must be an actual displayed branch-only commit, not an
    // arbitrary object ID from the common repository.
    let (commits, _) = commits(tree, s).await?;
    ensure!(
        commits.iter().any(|c| c.sha == commit),
        "Commit canlı sürüm → HEAD listesindeki ilk 100 kayıttan değil"
    );
    let data = git(
        &tree.tree.path,
        &["rev-list", "--parents", "-n", "1", commit, "--"],
        16 * 1024,
    )
    .await?;
    let mut fields = utf8(&data)?.split_whitespace();
    ensure!(fields.next() == Some(commit), "Git commit doğrulanamadı");
    let parent = fields.next().map(str::to_owned);
    ensure!(
        parent.as_deref().is_none_or(full_sha),
        "Commit parent doğrulanamadı"
    );
    Ok(parent)
}
/// A literal Git pathspec still includes descendants if the path became a
/// directory on either side. Refuse that case so a file diff cannot expose
/// sibling/secret content. Only ordinary blobs or absence are allowed.
async fn exact_regular_or_absent(
    tree: &Verified,
    commit: &str,
    path: &str,
) -> Result<Option<String>> {
    let out = git(
        &tree.tree.path,
        &["ls-tree", "-z", commit, "--", path],
        MAX_LIST,
    )
    .await?;
    if out.is_empty() {
        return Ok(None);
    }
    let mut records = utf8(&out)?.split_terminator('\0');
    let (meta, name) = records
        .next()
        .and_then(|record| record.split_once('\t'))
        .context("Git dosya kaydı geçersiz")?;
    let mut meta = meta.split_ascii_whitespace();
    ensure!(
        records.next().is_none()
            && name == path
            && matches!(meta.next(), Some("100644" | "100755"))
            && meta.next() == Some("blob"),
        "Diff yolu her iki commit'te de normal dosya olmalı; klasör/bağlantı diff'i engellendi"
    );
    let oid = meta.next().context("Git blob SHA yok")?;
    ensure!(
        full_sha(oid) && meta.next().is_none(),
        "Git blob SHA geçersiz"
    );
    Ok(Some(oid.to_owned()))
}

async fn diff(tree: &Verified, base: Option<&str>, head: &str, path: &str) -> Result<Value> {
    ensure!(safe_path(path), "Geçersiz veya hassas dosya yolu");
    let changes = list_changes(tree, base, head).await?;
    ensure!(
        changes.iter().any(|c| c.path == path),
        "Dosya doğrulanmış commit değişikliği arasında değil"
    );
    if let Some(base) = base {
        exact_regular_or_absent(tree, base, path).await?;
    }
    exact_regular_or_absent(tree, head, path).await?;
    let args = if let Some(base) = base {
        vec![
            "diff",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=all",
            base,
            head,
            "--",
            path,
        ]
    } else {
        vec![
            "diff-tree",
            "--root",
            "--no-commit-id",
            "-r",
            "-p",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=all",
            head,
            "--",
            path,
        ]
    };
    let out = git(&tree.tree.path, &args, MAX_DIFF).await?;
    Ok(json!({"path":path,"text":utf8(&out)?,"kind":"committed"}))
}
/// Only OIDs from exact validated ls-tree entries reach cat-file. No arbitrary
/// object, path argument, shell, filters, working file or Git metadata access.
enum StructuralBlob {
    Absent,
    Present(Vec<u8>),
    TooLarge,
}
async fn blob(tree: &Verified, id: Option<&str>) -> Result<StructuralBlob> {
    let Some(id) = id else {
        return Ok(StructuralBlob::Absent);
    };
    let size = git(&tree.tree.path, &["cat-file", "-s", id], 32).await?;
    let size: usize = utf8(&size)?
        .trim()
        .parse()
        .context("Git blob boyutu doğrulanamadı")?;
    if size > MAX_TEXT {
        return Ok(StructuralBlob::TooLarge);
    }
    let bytes = git(&tree.tree.path, &["cat-file", "blob", id], MAX_TEXT).await?;
    ensure!(bytes.len() == size, "Git blob boyutu değişti");
    Ok(StructuralBlob::Present(bytes))
}
impl StructuralBlob {
    fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Present(v) => Some(v),
            Self::Absent | Self::TooLarge => None,
        }
    }
}

fn ensure_structural_directory(tree: &Verified) -> Result<()> {
    let current = Dir::open_ambient_dir(&tree.tree.path, ambient_authority())?;
    ensure!(
        same_id(&current.dir_metadata()?, &tree.dir.dir_metadata()?),
        "Worktree dizini değişti"
    );
    Ok(())
}
async fn check_structural_snapshot(
    tree: &Verified,
    cfg: &ReleasesConfig,
    baseline: &str,
    expected_base: &str,
    expected_head: &str,
    repository: &(String, String),
) -> Result<()> {
    ensure_structural_directory(tree)?;
    let current_head = git(
        &tree.tree.path,
        &["rev-parse", "--verify", "HEAD^{commit}"],
        128,
    )
    .await?;
    ensure!(
        utf8(&current_head)?.trim() == expected_head,
        "Branch HEAD değişti; karşılaştırmayı yenileyin"
    );
    let current_branch = git(&tree.tree.path, &["symbolic-ref", "--quiet", "HEAD"], 4096).await?;
    ensure!(
        utf8(&current_branch)?.trim() == format!("refs/heads/{}", tree.tree.branch),
        "Worktree branch değişti; karşılaştırmayı yenileyin"
    );
    // Re-read the exact configured live baseline and repository mapping, not
    // an arbitrary ref provided by the caller.
    let current = snapshot(tree, cfg, baseline).await?;
    ensure!(
        &current.repository == repository,
        "Worktree origin repo kimliği değişti"
    );
    current.check(expected_base, expected_head)
}
struct CancelStructural(std::sync::Arc<std::sync::atomic::AtomicBool>);
impl Drop for CancelStructural {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

async fn structural_diff(
    tree: &Verified,
    cfg: &ReleasesConfig,
    s: &Snapshot,
    base: Option<&str>,
    head: &str,
    path: &str,
) -> Result<Value> {
    structural_diff_with(tree, cfg, s, base, head, path, None).await
}
/// `known_changes` is the already verified change list of a summary that
/// checks the snapshot itself at its start and end; the per-file list and
/// per-file final snapshot check are then skipped (blobs stay immutable OIDs).
async fn structural_diff_with(
    tree: &Verified,
    cfg: &ReleasesConfig,
    s: &Snapshot,
    base: Option<&str>,
    head: &str,
    path: &str,
    known_changes: Option<&[Change]>,
) -> Result<Value> {
    ensure!(safe_path(path), "Geçersiz veya hassas dosya yolu");
    // The caller just checked the initial exact base/head/repository. Check
    // directory identity before reading, and revalidate all evidence after.
    let repository = &s.repository;
    ensure_structural_directory(tree)?;
    let listed;
    let changes = match known_changes {
        Some(c) => c,
        None => {
            listed = list_changes(tree, base, head).await?;
            &listed
        }
    };
    ensure!(
        changes.iter().any(|c| c.path == path),
        "Dosya doğrulanmış commit değişikliği arasında değil"
    );
    let before_id = if let Some(base) = base {
        exact_regular_or_absent(tree, base, path).await?
    } else {
        None
    };
    let after_id = exact_regular_or_absent(tree, head, path).await?;
    // Unsupported language is explicit; don't even read its contents.
    static PARSE_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let mut result = if let Some(language) = super::structural::supported_language(path) {
        if let Ok(permit) = PARSE_SLOTS.try_acquire() {
            let (before, after) = tokio::try_join!(
                blob(tree, before_id.as_deref()),
                blob(tree, after_id.as_deref())
            )?;
            if matches!(before, StructuralBlob::TooLarge)
                || matches!(after, StructuralBlob::TooLarge)
            {
                json!({"status":"unknown","language":language,"reason":"source_limit","side":if matches!(before, StructuralBlob::TooLarge){"before"}else{"after"},"changes":[]})
            } else {
                let cancellation = CancelStructural(std::sync::Arc::new(
                    std::sync::atomic::AtomicBool::new(false),
                ));
                let cancel = cancellation.0.clone();
                let owned_path = path.to_owned();
                let result = tokio::task::spawn_blocking(move || {
                    // Hold the slot even on request cancellation until the
                    // bounded parse worker actually exits.
                    let _permit = permit;
                    super::structural::compare(&owned_path, before.bytes(), after.bytes(), &cancel)
                })
                .await
                .context("Yapısal fark işlemi başarısız")?;
                drop(cancellation);
                result
            }
        } else {
            json!({"status":"unknown","language":language,"reason":"parser_busy","changes":[]})
        }
    } else {
        json!({"status":"unsupported","language":null,"reason":"unsupported_language","changes":[]})
    };
    if known_changes.is_none() {
        check_structural_snapshot(tree, cfg, &s.baseline.key, &s.base, &s.head, repository).await?;
    }
    let evidence = result
        .as_object_mut()
        .context("Yapısal fark sonucu geçersiz")?;
    evidence.insert("tree".into(), json!(tree.tree.id));
    evidence.insert("path".into(), json!(path));
    evidence.insert("service".into(), json!(tree.tree.service));
    evidence.insert(
        "repository".into(),
        json!({"project":repository.0,"repo":repository.1}),
    );
    evidence.insert("branch".into(), json!(tree.tree.branch));

    evidence.insert("baseline".into(), json!(s.baseline.key));
    evidence.insert("base_sha".into(), json!(s.base));
    evidence.insert("head_sha".into(), json!(s.head));
    evidence.insert("from_sha".into(), json!(base));
    evidence.insert("to_sha".into(), json!(head));
    evidence.insert("before_blob".into(), json!(before_id));
    evidence.insert("after_blob".into(), json!(after_id));
    // Presence is Git object evidence, not a parser inference. It remains
    // factual for unsupported, busy, too-large and malformed sources.
    evidence.insert(
        "source_presence".into(),
        json!({"before":before_id.is_some(),"after":after_id.is_some()}),
    );
    evidence.insert("uncommitted_excluded".into(), json!(true));
    // Attach the exact immutable revision and path to every location as well
    // as the response envelope so agents cannot lose its evidence.
    evidence
        .entry("rename_candidates")
        .or_insert_with(|| json!([]));
    evidence
        .entry("rename_candidate_status")
        .or_insert_with(|| json!("unavailable"));
    for field in ["changes", "rename_candidates"] {
        if let Some(rows) = evidence.get_mut(field).and_then(Value::as_array_mut) {
            for row in rows {
                row["path"] = json!(path);
                row["base_sha"] = json!(s.base);
                row["head_sha"] = json!(s.head);
                row["from_sha"] = json!(base);
                row["to_sha"] = json!(head);
                for (side, sha) in [("before", base), ("after", Some(head))] {
                    if let Some(at) = row[side].as_object_mut() {
                        at.insert("path".into(), json!(path));
                        at.insert("revision".into(), json!(sha));
                    }
                }
            }
        }
    }
    Ok(result)
}

pub(super) async fn execute(
    tree: &Verified,
    cfg: &ReleasesConfig,
    action: Action,
) -> Result<Value> {
    match action {
        Action::Baselines { .. } => Ok(json!({"baselines":baselines(tree,cfg).await?})),
        Action::History { baseline, .. } => {
            let s = snapshot(tree, cfg, &baseline).await?;
            let (commits, truncated) = commits(tree, &s).await?;
            let changes = list_changes(tree, Some(&s.base), &s.head).await?;
            let ancestor = git(
                &tree.tree.path,
                &["merge-base", "--is-ancestor", &s.base, &s.head],
                128,
            )
            .await
            .is_ok();
            Ok(
                json!({"baseline":s.baseline,"base_sha":s.base,"head_sha":s.head,"commits":commits,"truncated":truncated,"changes":changes,"ancestor":ancestor}),
            )
        }
        Action::HistoryCommit {
            baseline,
            base_sha,
            head_sha,
            commit,
            ..
        } => {
            let s = snapshot(tree, cfg, &baseline).await?;
            s.check(&base_sha, &head_sha)?;
            let parent = parent_for_commit(tree, &s, &commit).await?;
            let changes = list_changes(tree, parent.as_deref(), &commit).await?;
            Ok(json!({"commit":commit,"parent":parent,"changes":changes}))
        }
        Action::HistoryDiff {
            baseline,
            base_sha,
            head_sha,
            path,
            ..
        } => {
            let s = snapshot(tree, cfg, &baseline).await?;
            s.check(&base_sha, &head_sha)?;
            diff(tree, Some(&s.base), &s.head, &path).await
        }
        Action::CommitDiff {
            baseline,
            base_sha,
            head_sha,
            commit,
            path,
            ..
        } => {
            let s = snapshot(tree, cfg, &baseline).await?;
            s.check(&base_sha, &head_sha)?;
            let parent = parent_for_commit(tree, &s, &commit).await?;
            diff(tree, parent.as_deref(), &commit, &path).await
        }
        Action::StructuralDiff {
            baseline,
            base_sha,
            head_sha,
            path,
            ..
        } => {
            let s = snapshot(tree, cfg, &baseline).await?;
            s.check(&base_sha, &head_sha)?;
            structural_diff(tree, cfg, &s, Some(&s.base), &s.head, &path).await
        }
        Action::StructuralCommitDiff {
            baseline,
            base_sha,
            head_sha,
            commit,
            path,
            ..
        } => {
            let s = snapshot(tree, cfg, &baseline).await?;
            s.check(&base_sha, &head_sha)?;
            let parent = parent_for_commit(tree, &s, &commit).await?;
            structural_diff(tree, cfg, &s, parent.as_deref(), &commit, &path).await
        }
        Action::ReviewSummary {
            baseline,
            base_sha,
            head_sha,
            ..
        } => tokio::time::timeout(review::HARD_LIMIT, async {
            let s = snapshot(tree, cfg, &baseline).await?;
            s.check(&base_sha, &head_sha)?;
            review::review_summary(tree, cfg, &s, Some(&s.base), &s.head, None).await
        })
        .await
        .context("İnceleme özeti süre sınırını aştı; kısmi sonuç verilmedi")?,
        Action::ReviewCommitSummary {
            baseline,
            base_sha,
            head_sha,
            commit,
            ..
        } => tokio::time::timeout(review::HARD_LIMIT, async {
            let s = snapshot(tree, cfg, &baseline).await?;
            s.check(&base_sha, &head_sha)?;
            let parent = parent_for_commit(tree, &s, &commit).await?;
            review::review_summary(tree, cfg, &s, parent.as_deref(), &commit, Some(&commit)).await
        })
        .await
        .context("İnceleme özeti süre sınırını aştı; kısmi sonuç verilmedi")?,
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_repository_mapping_and_refs() {
        let file = LiveFile {
            version: 1,
            services: BTreeMap::from([
                ("service".into(), "release/live".into()),
                ("service-dev".into(), "release/dev".into()),
                ("service-other".into(), "main".into()),
            ]),
        };
        let mut cfg = ReleasesConfig::default();
        cfg.repos
            .insert("service-dev".into(), "PROJ/service".into());
        cfg.repos
            .insert("service-other".into(), "PROJ/other".into());
        assert_eq!(
            eligible(&file, &cfg, "proj", "service", "service")
                .iter()
                .map(|b| b.key.as_str())
                .collect::<Vec<_>>(),
            vec!["service", "service-dev"]
        );
        assert_eq!(
            repo_identity("https://user:secret@host/scm/PROJ/service.git"),
            Some(("proj".into(), "service".into()))
        );
        assert_eq!(
            repo_identity("ssh://git@host:7999/proj/service.git"),
            Some(("proj".into(), "service".into()))
        );
        assert!(refs("main~1").is_err());
        assert!(refs("--all").is_err());
        assert!(refs("refs/notes/secret").is_err());
        assert_eq!(
            refs("origin/release/live").unwrap(),
            vec!["refs/remotes/origin/release/live"]
        );
    }
    #[test]
    fn raw_changes_filters_sensitive_and_nonregular_files() {
        let a=raw_changes(b":100644 100644 a b M\0src/code.java\0:100644 100644 a b M\0.env\0:120000 120000 a b M\0link\0:160000 160000 a b M\0module\0:100644 000000 a b D\0old.txt\0");
        assert_eq!(
            a.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(),
            vec!["src/code.java", "old.txt"]
        );
    }
    #[tokio::test]
    async fn real_git_history_diff_is_committed_only_and_rejects_unrelated_commits() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let repo = root.join("repo");
        let path = root.join(".worktrees/DEMO-1/service");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let run = |path: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(path)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        run(&repo, &["init", "-q"]);
        run(&repo, &["config", "user.name", "Fixture"]);
        run(&repo, &["config", "user.email", "fixture@example.invalid"]);
        run(&repo, &["config", "core.autocrlf", "false"]);
        run(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://example.invalid/scm/PROJ/service.git",
            ],
        );
        std::fs::write(repo.join("code.txt"), "live\n").unwrap();
        std::fs::write(repo.join("old.txt"), "old\n").unwrap();
        std::fs::write(repo.join(".env"), "sensitive-fixture\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-qm", "live"]);
        run(&repo, &["tag", "-a", "live-v1", "-m", "live"]);
        let base = run(&repo, &["rev-parse", "HEAD"]);
        run(
            &repo,
            &[
                "worktree",
                "add",
                "-qb",
                "feature/DEMO-1",
                path.to_str().unwrap(),
            ],
        );
        std::fs::write(path.join("code.txt"), "committed\n").unwrap();
        std::fs::remove_file(path.join("old.txt")).unwrap();
        std::fs::write(path.join(".env"), "changed-fixture-secret\n").unwrap();
        run(&path, &["add", "-A"]);
        run(&path, &["commit", "-qm", "first"]);
        let first = run(&path, &["rev-parse", "HEAD"]);
        std::fs::write(path.join("new.txt"), "second\n").unwrap();
        run(&path, &["add", "new.txt"]);
        run(&path, &["commit", "-qm", "second"]);
        let head = run(&path, &["rev-parse", "HEAD"]);
        std::fs::write(path.join("code.txt"), "uncommitted\n").unwrap();
        let profiles = Profiles {
            selected: "DEMO-1".into(),
            keys: BTreeSet::from(["DEMO-1".into()]),
        };
        let work = verify(
            candidates(&[root.to_owned()], &profiles)
                .unwrap()
                .pop()
                .unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(resolve(&work, "live-v1").await.unwrap(), base);
        assert!(resolve(&work, "missing").await.is_err());
        // A bare ref with differing local branch/tag commits must not be guessed.
        run(&repo, &["branch", "live-v1", &head]);
        assert!(resolve(&work, "live-v1").await.is_err());
        assert_eq!(resolve(&work, "refs/tags/live-v1").await.unwrap(), base);
        let s = Snapshot {
            baseline: Baseline {
                key: "service".into(),
                reference: "refs/tags/live-v1".into(),
            },
            base: base.clone(),
            head: head.clone(),
            repository: ("proj".into(), "service".into()),
        };
        let (history, truncated) = commits(&work, &s).await.unwrap();
        assert!(!truncated);
        assert_eq!(
            history.iter().map(|c| c.sha.as_str()).collect::<Vec<_>>(),
            vec![head.as_str(), first.as_str()]
        );
        let changed = list_changes(&work, Some(&base), &head).await.unwrap();
        assert_eq!(
            changed.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(),
            vec!["code.txt", "new.txt", "old.txt"]
        );
        let view = diff(&work, Some(&base), &head, "code.txt").await.unwrap();
        let text = view["text"].as_str().unwrap();
        assert!(text.contains("+committed"));
        assert!(!text.contains("uncommitted"));
        assert!(diff(&work, Some(&base), &head, ".env").await.is_err());
        assert!(parent_for_commit(&work, &s, &base).await.is_err());
        assert_eq!(
            parent_for_commit(&work, &s, &head).await.unwrap(),
            Some(first.clone())
        );
        let deleted = diff(&work, Some(&base), &first, "old.txt").await.unwrap();
        assert!(deleted["text"].as_str().unwrap().contains("-old"));
        assert!(s.check(&base, &first).is_err());
        assert_eq!(
            std::fs::read_to_string(path.join("code.txt")).unwrap(),
            "uncommitted\n"
        );
        std::fs::remove_file(path.join("code.txt")).unwrap();
        std::fs::create_dir(path.join("code.txt")).unwrap();
        std::fs::write(path.join("code.txt/.env"), "hidden-descendant").unwrap();
        run(&path, &["add", "-A"]);
        run(&path, &["commit", "-qm", "file changed to directory"]);
        let replaced = run(&path, &["rev-parse", "HEAD"]);
        assert!(
            diff(&work, Some(&base), &replaced, "code.txt")
                .await
                .is_err()
        );
    }
}
