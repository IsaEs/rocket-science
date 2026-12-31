//! Explicit local observation only: the selected TED package bindings vs the
//! running-source snapshot from an already open Pist window. No start/stop,
//! remote Git, Jira, cached status, or deployment/approval evidence.
use super::*;
use serde::{
    Deserializer,
    de::{MapAccess, Visitor},
};
use sha2::{Digest, Sha256};
use std::net::{Ipv4Addr, SocketAddr};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const MAX_PACKAGES: usize = 16;
const MAX_STATUS_ROWS: usize = 128;
const MAX_REPLY: usize = 256 * 1024;
const MAX_LAUNCH_AGE_MS: u64 = 60 * 60 * 1000;
const MAX_SNAPSHOT_TIME: Duration = Duration::from_secs(20);

#[derive(Deserialize)]
struct Control {
    port: u16,
    token: String,
    pid: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Identity {
    kind: String,
    branch: Option<String>,
    commit: Option<String>,
    dirty: Option<bool>,
    observed_unix_ms: Option<u64>,
    checkout_path_sha256: Option<String>,
    git_common_path_sha256: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Running {
    profile: String,
    source: String,
    state: String,
    // Older Pist versions report only mutable branch/version data. That is
    // explicitly not a running source identity.
    identity: Option<Identity>,
}

// Reject duplicate map keys rather than silently substituting a different row.
fn unique_rows<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, Running>, D::Error> {
    struct Rows;
    impl<'de> Visitor<'de> for Rows {
        type Value = BTreeMap<String, Running>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("bounded Pist status map")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut a: M) -> Result<Self::Value, M::Error> {
            let mut out = BTreeMap::new();
            while let Some((key, row)) = a.next_entry::<String, Running>()? {
                if !local_name(&key)
                    || out.len() >= MAX_STATUS_ROWS
                    || out.insert(key, row).is_some()
                {
                    return Err(serde::de::Error::custom("invalid status rows"));
                }
            }
            Ok(out)
        }
    }
    d.deserialize_map(Rows)
}

#[derive(Deserialize)]
struct Reply {
    pist: bool,
    #[serde(deserialize_with = "unique_rows")]
    result: BTreeMap<String, Running>,
}

// Same existing local control protocol as `pist status --json`. Fixed op and
// IPv4 loopback only. The token is read locally, never returned or logged.
// A changed control record or a malformed/oversized reply is unknown. The
// token authenticates the client to the listener, not the listener's OS
// process identity. This is a local protocol observation, not a server or
// process attestation; the control file is the configured trust boundary.
async fn running_status(control_path: &Path, bytes: &[u8]) -> Result<BTreeMap<String, Running>> {
    ensure!(bytes.len() <= 4096, "Pist kontrol kaydı geçersiz");
    let c: Control = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!("Pist kontrol kaydı geçersiz"))?;
    ensure!(
        c.port != 0
            && c.pid != 0
            && c.token.len() == 64
            && c.token.bytes().all(|b| b.is_ascii_hexdigit()),
        "Pist kontrol kaydı geçersiz"
    );
    let mut reply = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut stream =
            tokio::net::TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, c.port))).await?;
        let request = json!({"op":"status","token":c.token});
        stream.write_all(format!("{request}\n").as_bytes()).await?;
        BufReader::new(stream.take((MAX_REPLY + 1) as u64))
            .read_until(b'\n', &mut reply)
            .await?;
        Ok::<_, std::io::Error>(())
    })
    .await
    .context("Pist yanıtı zaman aşımı")??;
    ensure!(
        reply.ends_with(b"\n") && reply.len() <= MAX_REPLY,
        "Pist yanıtı geçersiz"
    );
    let reply: Reply =
        serde_json::from_slice(&reply).map_err(|_| anyhow::anyhow!("Pist yanıtı geçersiz"))?;
    ensure!(
        reply.pist && read_file(control_path)? == bytes,
        "Pist kontrol kaydı değişti"
    );
    Ok(reply.result)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Checkout {
    branch: String,
    commit: String,
    dirty: bool,
    path_hash: String,
    common_hash: String,
}

fn path_hash(domain: &[u8], path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    h.update(domain);
    h.update(
        path.to_str()
            .context("Yerel yol kimliği desteklenmiyor")?
            .as_bytes(),
    );
    Ok(format!("{:x}", h.finalize()))
}

fn regular_dir(path: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "Worktree dizini bağlı veya geçersiz"
    );
    #[cfg(windows)]
    ensure!(
        std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 == 0,
        "Worktree dizini reparse point"
    );
    Ok(())
}

/// Exact current conventional parent worktree and configured main clone.
/// Legacy/sibling alias paths are not guessed; missing/ambiguous is unknown.
async fn current_checkout(
    config: &TedConfig,
    pist: &PistIdentity,
    key: &str,
    p: &crate::work::Package,
) -> Result<Checkout> {
    let agent = config
        .agent
        .repos
        .get(&p.repo)
        .context("TED servis bağı eksik")?;
    let origin = agent
        .origin_url
        .as_deref()
        .filter(|s| valid_origin(s))
        .context("TED origin bağı eksik")?;
    let agent_path = agent
        .path
        .as_ref()
        .filter(|p| p.is_absolute())
        .context("TED klon bağı eksik")?;
    let (clone_path, kind) = pist.clone_of(&p.repo)?;
    ensure!(kind == "service", "Kütüphane servis değildir");
    ensure!(
        clone_path.canonicalize()? == agent_path.canonicalize()?,
        "TED/Pist klon bağı farklı"
    );
    for profile in [key, p.subtask.as_str()] {
        ensure!(
            !pist
                .worktree
                .legacy
                .get(profile)
                .is_some_and(|services| services.contains_key(&p.repo)),
            "Legacy worktree gözlemi desteklenmiyor"
        );
    }
    let base = pist.workspace.join(".worktrees");
    let parent = base.join(key);
    let tree = parent.join(&p.repo);
    for path in [&pist.workspace, &base, &parent, &tree] {
        regular_dir(path)?;
    }
    let old = base.join(&p.subtask).join(&p.repo);
    // If a child-key alias exists, do not infer which is the expected source.
    match std::fs::symlink_metadata(old) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => bail!("Alternatif alt görev worktree kaydı var"),
    }
    let marker = std::fs::symlink_metadata(tree.join(".git"))?;
    ensure!(
        marker.is_file() && !marker.file_type().is_symlink(),
        "Bağlı worktree gerekli"
    );
    #[cfg(windows)]
    ensure!(
        std::os::windows::fs::MetadataExt::file_attributes(&marker) & 0x400 == 0,
        "Worktree marker reparse point"
    );
    let canonical = tree.canonicalize()?;
    let common = clone_path.join(".git").canonicalize()?;
    let scratch = Scratch::new()?;
    checkout(&clone_path, origin, &scratch).await?;
    let info = git(
        &tree,
        &scratch,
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
    let observed: Vec<PathBuf> = info
        .lines()
        .map(|s| PathBuf::from(s).canonicalize())
        .collect::<std::io::Result<_>>()?;
    ensure!(
        observed.len() == 3
            && observed[0] == canonical
            && observed[2] == common
            && observed[1].starts_with(common.join("worktrees")),
        "Worktree ana klon bağı doğrulanamadı"
    );
    let branch = git(
        &tree,
        &scratch,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        false,
    )
    .await?
    .trim()
    .to_owned();
    let commit = git(&tree, &scratch, &["rev-parse", "--verify", "HEAD"], false)
        .await?
        .trim()
        .to_owned();
    ensure!(
        valid_refname(&branch) && !branch.starts_with("refs/") && full_sha(&commit),
        "Worktree branch/HEAD doğrulanamadı"
    );
    // Verify Git's own worktree registry contains this very path, branch, and
    // HEAD, exactly once. A fabricated .git marker is not enough.
    let list = git(
        &clone_path,
        &scratch,
        &["worktree", "list", "--porcelain", "-z"],
        false,
    )
    .await?;
    let expected_branch = format!("branch refs/heads/{branch}");
    let expected_head = format!("HEAD {commit}");
    let mut matching = 0;
    for record in list.split("\0\0") {
        let fields: Vec<_> = record.split('\0').collect();
        if let Some(path) = fields.first().and_then(|f| f.strip_prefix("worktree "))
            && Path::new(path).canonicalize().ok().as_ref() == Some(&canonical)
        {
            ensure!(
                fields.contains(&expected_branch.as_str())
                    && fields.contains(&expected_head.as_str())
                    && !fields.iter().any(|f| f.starts_with("prunable")),
                "Worktree kaydı farklı"
            );
            matching += 1;
        }
    }
    ensure!(matching == 1, "Tekil worktree kaydı yok");
    let dirty = !git(
        &tree,
        &scratch,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
        false,
    )
    .await?
    .is_empty();
    // Re-read branch/HEAD after status; a moving checkout is unknown.
    ensure!(
        git(
            &tree,
            &scratch,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            false
        )
        .await?
        .trim()
            == branch
            && git(&tree, &scratch, &["rev-parse", "--verify", "HEAD"], false)
                .await?
                .trim()
                == commit
            && tree.canonicalize()? == canonical
            && clone_path.join(".git").canonicalize()? == common
            && clone_path.canonicalize()? == agent_path.canonicalize()?,
        "Worktree gözlem sırasında değişti"
    );
    Ok(Checkout {
        branch,
        commit,
        dirty,
        path_hash: path_hash(b"pist.checkout.path.v1\0", &canonical)?,
        common_hash: path_hash(b"pist.checkout.common.v1\0", &common)?,
    })
}

fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn valid_branch(s: &str) -> bool {
    valid_refname(s) && !s.starts_with("refs/")
}

fn row(
    p: &crate::work::Package,
    key: &str,
    local: Option<&Checkout>,
    running: Option<&Running>,
    local_error: &'static str,
    now: u64,
) -> Value {
    let identity = running.and_then(|r| r.identity.as_ref());
    let observed_branch = identity
        .and_then(|i| i.branch.as_deref())
        .filter(|s| valid_branch(s));
    let observed_commit = identity
        .and_then(|i| i.commit.as_deref())
        .filter(|s| full_sha(s));
    // Report only fixed fields, not Pist detail, port, profile, path, hashes,
    // tokens, config, or other service status rows.
    let result = match (local, running, identity) {
        (None, _, _) => ("unknown", local_error),
        (Some(l), _, _) if l.branch != p.branch => ("mismatch", "worktree_branch_mismatch"),
        (_, None, _) => ("unknown", "running_record_missing"),
        (_, Some(r), _) if r.state != "running" => ("unknown", "not_running"),
        (_, Some(r), _) if r.profile != key || r.source != "feature" => {
            ("mismatch", "running_scope_mismatch")
        }
        (_, _, None) => ("unknown", "launch_identity_missing"),
        (_, _, Some(i)) if i.kind != "feature" => ("unknown", "launch_source_unknown"),
        (_, _, Some(i))
            if i.observed_unix_ms
                .is_none_or(|t| t == 0 || t > now || now - t > MAX_LAUNCH_AGE_MS) =>
        {
            ("unknown", "launch_identity_stale")
        }
        (_, _, Some(_)) if observed_branch.is_none() || observed_commit.is_none() => {
            ("unknown", "launch_identity_missing")
        }
        (_, _, Some(_)) if observed_branch != Some(p.branch.as_str()) => {
            ("mismatch", "running_branch_mismatch")
        }
        (Some(l), _, Some(_)) if observed_commit != Some(l.commit.as_str()) => {
            ("mismatch", "running_commit_mismatch")
        }
        (Some(l), _, Some(i)) if l.dirty || i.dirty != Some(false) => {
            ("unknown", "dirty_or_unverified_source")
        }
        (_, _, Some(i))
            if i.checkout_path_sha256.is_none() || i.git_common_path_sha256.is_none() =>
        {
            ("unknown", "launch_binding_missing")
        }
        (Some(l), _, Some(i))
            if i.checkout_path_sha256.as_deref() != Some(l.path_hash.as_str())
                || i.git_common_path_sha256.as_deref() != Some(l.common_hash.as_str()) =>
        {
            ("mismatch", "running_checkout_mismatch")
        }
        _ => ("matched", "exact_local_launch_observation"),
    };
    json!({"package":local_name(&p.id).then_some(p.id.as_str()),"service":local_name(&p.repo).then_some(p.repo.as_str()),
        "subtask":(p.subtask.len() <= 80 && crate::radar_bridge::valid_issue_key(&p.subtask)).then_some(p.subtask.as_str()),
        "expected_branch":valid_branch(&p.branch).then_some(p.branch.as_str()),"worktree_branch":local.map(|l|&l.branch),"worktree_commit":local.map(|l|&l.commit),
        "running_branch":observed_branch,"running_commit":observed_commit,"running_source":running.map(|r|match r.source.as_str(){"feature"=>"feature","live"=>"live",_=>"unknown"}),
        "status":result.0,"reason":result.1})
}

fn report(key: &str, binding_digest: &str, rows: Vec<Value>, now: u64) -> Value {
    json!({"schema":1,"key":key,"package_binding_digest":binding_digest,"checked_unix_ms":now,
        "max_launch_age_ms":MAX_LAUNCH_AGE_MS,"rows":rows,"authority":"observation_only","deploy_proven":false,"write_authorized":false})
}

pub(crate) async fn compare(
    config: &TedConfig,
    state: &Path,
    key: &str,
    expected_binding: &str,
) -> Result<Value> {
    ensure!(
        key.len() <= 80
            && crate::radar_bridge::valid_issue_key(key)
            && expected_binding.len() == 64
            && expected_binding.bytes().all(|b| b.is_ascii_hexdigit()),
        "İş/bağ kimliği geçersiz"
    );
    let state = state.canonicalize()?;
    let work_dir = crate::work::Store::new(&state).dir(key)?;
    ensure!(
        work_dir.canonicalize()? == work_dir,
        "Bağlantılı iş dizini kullanılamaz"
    );
    let work_path = work_dir.join("work.json");
    let bytes = read_file(&work_path)?;
    let work: Work =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("İş kaydı geçersiz"))?;
    ensure!(
        work.key == key
            && work.package_binding_digest() == expected_binding
            && work.packages.len() <= MAX_PACKAGES,
        "Paket bağı değişti veya kapsam sınırı aşıldı; işi yenileyin"
    );
    let unknown = |reason| {
        report(
            key,
            expected_binding,
            work.packages
                .iter()
                .map(|p| row(p, key, None, None, reason, 0))
                .collect(),
            now_ms(),
        )
    };
    // This observation is unrelated to the live-version inventory; do not
    // consult LIVE_VERSIONS_FILE or depend on its configuration.
    let pist_path = match std::env::var_os("PIST_HOME") {
        Some(v) => PathBuf::from(v),
        None => match home() {
            Ok(h) => h.join(".pist"),
            Err(_) => return Ok(unknown("pist_config_unavailable")),
        },
    }
    .join("pist.toml");
    if !pist_path.is_absolute() {
        return Ok(unknown("pist_config_unavailable"));
    }
    let Ok(pist_bytes) = read_file(&pist_path) else {
        return Ok(unknown("pist_config_unavailable"));
    };
    let Ok(pist): Result<PistIdentity, _> =
        toml::from_str(std::str::from_utf8(&pist_bytes).unwrap_or_default())
    else {
        return Ok(unknown("pist_config_unavailable"));
    };
    let control = pist_path.with_file_name("control.json");
    let Ok(control_bytes) = read_file(&control) else {
        return Ok(unknown("pist_status_unavailable"));
    };
    let run = tokio::time::timeout(MAX_SNAPSHOT_TIME, async {
        let before = running_status(&control, &control_bytes).await?;
        let mut locals = Vec::new();
        for p in &work.packages {
            if !work.package_target_ready(&p.id)
                || !local_name(&p.id)
                || !local_name(&p.repo)
                || !valid_branch(&p.branch)
                || p.subtask.len() > 80
            {
                locals.push((None, "package_binding_unverified"));
                continue;
            }
            if pist.workspace.is_absolute()
                && pist.services.contains_key(&p.repo)
                && std::fs::symlink_metadata(
                    pist.workspace.join(".worktrees").join(key).join(&p.repo),
                )
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                locals.push((None, "worktree_missing"));
                continue;
            }
            locals.push(match current_checkout(config, &pist, key, p).await {
                Ok(l) => (Some(l), ""),
                Err(_) => (None, "worktree_unverified"),
            });
        }
        let after = running_status(&control, &control_bytes).await?;
        ensure!(
            read_file(&work_path)? == bytes && read_file(&pist_path)? == pist_bytes,
            "Paket veya Pist ayarı gözlem sırasında değişti"
        );
        let now = now_ms();
        let rows = work
            .packages
            .iter()
            .zip(locals.iter())
            .map(|(p, (local, reason))| {
                let b = before.get(&p.repo);
                let a = after.get(&p.repo);
                if a != b {
                    return row(p, key, None, None, "running_record_changed", now);
                }
                row(p, key, local.as_ref(), a, reason, now)
            })
            .collect();
        Ok::<_, anyhow::Error>(report(key, expected_binding, rows, now))
    })
    .await;
    Ok(match run {
        Ok(Ok(v)) => v,
        _ => unknown("snapshot_unavailable"),
    })
}
