//! Updates ted and the radar / pist executables next to it from one release.

use crate::config::TedConfig;
use crate::selfupdate::{self, Outcome, Source};
use anyhow::{Result, anyhow};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub current: Option<String>,
    pub latest: String,
    pub manifest_sha256: String,
    pub source_id: String,
    pub target_digest: Option<String>,
    pub tools: Vec<ToolReport>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolReport {
    pub tool: &'static str,
    pub path: PathBuf,
    /// `installed`, `restart_needed` (TED on disk is new, this process is old),
    /// `current`, `available` (check only) or `failed: ...`.
    pub result: String,
    pub installed_version: Option<String>,
    pub installed_tag: Option<String>,
    /// Only TED's current process is measurable; companion process versions are unknown.
    pub running_tag: Option<String>,
    /// Manifest-verified digest the bundle installed (or found current) for
    /// this target; `None` unless the bundle committed.
    #[serde(skip)]
    pub installed_sha256: Option<String>,
    /// The digest the bundle measured under its target locks before the swap.
    #[serde(skip)]
    pub original_sha256: Option<String>,
}

impl Report {
    /// ted itself was replaced; the running process should restart.
    pub fn ted_installed(&self) -> bool {
        self.tools
            .iter()
            .any(|t| t.tool == "ted" && matches!(t.result.as_str(), "installed" | "restart_needed"))
    }

    pub fn installed(&self) -> Vec<&'static str> {
        self.tools
            .iter()
            .filter(|t| t.result == "installed")
            .map(|t| t.tool)
            .collect()
    }
}

pub fn source(config: &TedConfig) -> Result<Source> {
    Source::resolve(
        config.update.repo.as_deref(),
        config.update.base.as_deref(),
        config.update.proxy.as_deref(),
    )
    .map_err(|e| anyhow!(e))
}

static TED_TARGET: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Only the hidden in-app update helper runs from a temporary copy of TED; it
/// names the real executable it must replace.
pub fn set_ted_target(path: PathBuf) {
    let _ = TED_TARGET.set(path);
}

/// TED, explicitly configured absolute Radar (even if absent), and adjacent Pist.
pub fn targets(config: &TedConfig) -> Result<Vec<(&'static str, PathBuf)>> {
    let ted = match TED_TARGET.get() {
        Some(path) => path.clone(),
        None => std::env::current_exe()?,
    };
    Ok(targets_for(config, ted))
}

/// The target set for a TED executable at `ted`, wherever the running process
/// lives: the same answer in the desktop and in the update helper's copy.
fn targets_for(config: &TedConfig, ted: PathBuf) -> Vec<(&'static str, PathBuf)> {
    let mut targets = vec![("ted", ted.clone())];
    // Next to the TED that is replaced, not next to the running copy: the update
    // helper runs from a temporary copy of TED, where a bare `radar` would not
    // resolve and the helper's target set would differ from the one reviewed.
    let radar = config.radar.resolved_executable_in(ted.parent());
    if radar.is_absolute() {
        targets.push(("radar", radar));
    }
    if let Some(dir) = ted.parent() {
        let pist = [
            format!("pist{}", std::env::consts::EXE_SUFFIX),
            "pist-windows-x86_64.exe".to_string(),
        ]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file());
        if let Some(pist) = pist {
            targets.push(("pist", pist));
        }
    }
    targets
}

/// Blocking: checks the latest release and, unless `check_only`, installs it for every
/// target that does not already report that tag. A local (untagged) ted only installs
/// with `force`.
pub fn run(config: &TedConfig, state_dir: &Path, check_only: bool, force: bool) -> Result<Report> {
    run_with_target_digest(config, state_dir, check_only, force, None)
}

/// CLI can either explicitly approve the target digest it saw, or
/// deliberately install the current valid stored review. Both use run_tag.
pub fn run_with_target_digest(
    config: &TedConfig,
    state_dir: &Path,
    check_only: bool,
    force: bool,
    target_digest: Option<&str>,
) -> Result<Report> {
    if check_only && target_digest.is_some() {
        return Err(anyhow!("Hedef özeti yalnız kurulum onayında kullanılır"));
    }
    let expected = if check_only {
        None
    } else {
        Some(status(state_dir).expected_release().ok_or_else(|| {
            anyhow!("Önce ted update --check ile sürüm ve SHA256SUMS manifestini doğrulayın")
        })?)
    };
    if let Some(digest) = target_digest
        && (!valid_digest(digest)
            || expected.as_ref().map(|e| e.target_digest.as_str()) != Some(digest))
    {
        return Err(anyhow!("Onaylanan hedef özeti son denetimle eşleşmiyor"));
    }
    run_tag(config, state_dir, check_only, force, expected.as_ref())
}

/// A release tag is a plain name; nothing else is ever put into a URL.
pub fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag != "."
        && tag != ".."
        && tag.len() <= 64
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

pub fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[derive(Debug, Clone, serde::Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExpectedRelease {
    pub tag: String,
    pub manifest_sha256: String,
    pub source_id: String,
    #[serde(default)]
    pub target_digest: String,
}

impl ExpectedRelease {
    pub fn valid(&self) -> bool {
        valid_tag(&self.tag)
            && valid_digest(&self.manifest_sha256)
            && valid_digest(&self.source_id)
            && valid_digest(&self.target_digest)
    }
}

/// `None` when the reviewed target list is exactly the current one; otherwise
/// what differs, so a person can tell a moved tool from a missing one. Nothing
/// has been changed when this is reported.
fn target_difference(
    recorded: &[(String, PathBuf)],
    actual: &[(String, PathBuf)],
) -> Option<String> {
    if recorded == actual {
        return None;
    }
    let show = |list: &[(String, PathBuf)]| {
        if list.is_empty() {
            "(yok)".to_string()
        } else {
            list.iter()
                .map(|(tool, path)| format!("{tool}={}", path.display()))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    Some(format!(
        "Paket hedefleri değişti; önce tekrar kontrol edin. Hiçbir dosya değiştirilmedi. Denetlenen: {}. Şimdi: {}",
        show(recorded),
        show(actual)
    ))
}

/// Explicitly download/checksum the last reviewed release, without touching
/// installed tools, running terminals, approval status, or restarting TED.
/// An install still requires its own current exact review and UpdateGuard.
pub fn prepare(
    config: &TedConfig,
    state_dir: &Path,
    expect: &ExpectedRelease,
) -> Result<selfupdate::bundle::PreparedStatus> {
    prepare_with(config, state_dir, expect, None)
}

/// The same, after the person explicitly chose to replace a well-formed older
/// package in the cache: it is verified, moved aside, and only an exactly
/// identified superseded file is cleaned. Never used by the automatic path.
pub fn reprepare(
    config: &TedConfig,
    state_dir: &Path,
    expect: &ExpectedRelease,
    stale_receipt: &str,
) -> Result<selfupdate::bundle::PreparedStatus> {
    prepare_with(config, state_dir, expect, Some(stale_receipt))
}

fn prepare_with(
    config: &TedConfig,
    state_dir: &Path,
    expect: &ExpectedRelease,
    replace_stale: Option<&str>,
) -> Result<selfupdate::bundle::PreparedStatus> {
    let source = source(config)?;
    let recheck = || -> std::result::Result<(), String> {
        selfupdate::bundle::intent_clear(state_dir)?;
        if !expect.valid()
            || selfupdate::source_id(&source) != expect.source_id
            || recorded_status(state_dir).expected_release().as_ref() != Some(expect)
        {
            return Err("Onaylanan paket son denetimle eşleşmiyor".into());
        }
        Ok(())
    };
    recheck().map_err(|e| anyhow!(e))?;
    let manifest = selfupdate::fetch_manifest(&source, &expect.tag).map_err(|e| anyhow!(e))?;
    let entries = targets(config)?;
    let actual: Vec<_> = entries
        .iter()
        .map(|(tool, path)| ((*tool).to_string(), path.clone()))
        .collect();
    if let Some(difference) = target_difference(&recorded_status(state_dir).target_paths, &actual) {
        return Err(anyhow!(difference));
    }
    selfupdate::bundle::prepare_downloads(
        &source,
        &manifest,
        expect,
        &entries,
        state_dir,
        &recheck,
        replace_stale,
    )
    .map_err(|e| anyhow!(e))
}

/// Check the latest release, or install only the previously checked exact
/// tag, source and manifest bytes. All tools use this one immutable manifest.
pub fn run_tag(
    config: &TedConfig,
    state_dir: &Path,
    check_only: bool,
    force: bool,
    expect: Option<&ExpectedRelease>,
) -> Result<Report> {
    run_tag_owned(config, state_dir, check_only, force, expect, &mut None)
}

/// Everything an in-app update holds for the whole of backup, swap and receipt:
/// the product guard first (desktop + terminal admission), then the target
/// locks in canonical order, and the SHA-256 of each original it backed up.
/// It is lent to `run_tag_owned` and stays with the caller on every outcome.
pub struct UpdateOwnership {
    pub(crate) guard: crate::terminal_host::UpdateGuard,
    pub(crate) locks: Option<selfupdate::bundle::TargetLocks>,
    pub(crate) originals: Vec<(String, String)>,
}

/// `run_tag`, optionally under ownership the caller already holds: the guard
/// and the target locks are used as they are (never taken again, never
/// released here) and the bundle's exact one-to-one checks run against them.
pub fn run_tag_owned(
    config: &TedConfig,
    state_dir: &Path,
    check_only: bool,
    force: bool,
    expect: Option<&ExpectedRelease>,
    owned: &mut Option<UpdateOwnership>,
) -> Result<Report> {
    selfupdate::bundle::intent_clear(state_dir).map_err(|e| anyhow!(e))?;
    let previous = recorded_status(state_dir);
    if previous.state == "partial"
        && previous
            .detail
            .as_deref()
            .is_some_and(|d| d.starts_with("bundle_partial:"))
    {
        return Err(anyhow!(
            "bundle_partial: Önce paket kurtarma kaydı elle incelenmeli"
        ));
    }
    let source = source(config)?;
    let source_id = selfupdate::source_id(&source);
    let latest = if check_only {
        selfupdate::latest_tag(&source).map_err(|e| anyhow!(e))?
    } else {
        let exact = expect
            .filter(|e| e.valid() && e.source_id == source_id)
            .ok_or_else(|| {
                anyhow!("Onaylanan sürüm/kaynak/manifest geçersiz; önce tekrar kontrol edin")
            })?;
        // Do not accept a caller-supplied digest that was never checked.
        if status(state_dir).expected_release().as_ref() != Some(exact) {
            return Err(anyhow!("Onaylanan sürüm/manifest son denetimle eşleşmiyor"));
        }
        exact.tag.clone()
    };
    if !valid_tag(&latest) {
        return Err(anyhow!("geçersiz sürüm etiketi"));
    }
    let manifest = selfupdate::fetch_manifest(&source, &latest).map_err(|e| anyhow!(e))?;
    if let Some(exact) = expect {
        manifest
            .verify_digest(&exact.manifest_sha256)
            .map_err(|e| anyhow!(e))?;
    }
    let current = selfupdate::current_tag().map(str::to_string);
    let install = !check_only && (current.is_some() || force);
    // Hold the same desktop lock for the complete bundle operation; acquiring
    // it in a gate callback that returns () would release before the swap.
    // Check-only still creates no desktop lock and never stops a process.
    let acquired =
        (install && owned.is_none()).then(|| crate::terminal_host::UpdateGuard::acquire(state_dir));
    let mut no_locks = None;
    let (update_guard, lent): (
        Option<std::result::Result<&crate::terminal_host::UpdateGuard, &String>>,
        _,
    ) = match (install, owned.as_mut()) {
        (true, Some(o)) => (
            Some(Ok(&o.guard)),
            selfupdate::bundle::Owned {
                locks: &mut o.locks,
                originals: &o.originals,
            },
        ),
        _ => (
            acquired.as_ref().map(|g| g.as_ref()),
            selfupdate::bundle::Owned {
                locks: &mut no_locks,
                originals: &[],
            },
        ),
    };
    let target_entries = targets(config)?;
    if !check_only {
        let checked = recorded_status(state_dir);
        let actual: Vec<_> = target_entries
            .iter()
            .map(|(tool, path)| ((*tool).to_string(), path.clone()))
            .collect();
        if let Some(difference) = target_difference(&checked.target_paths, &actual) {
            return Err(anyhow!(difference));
        }
    }
    let observed_target_digest = selfupdate::bundle::target_digest(&target_entries, &manifest);
    if let Some(exact) = expect {
        if observed_target_digest.as_ref().ok() != Some(&exact.target_digest) {
            return Err(anyhow!(
                "Onaylanan paket hedef kimliği değişti; önce tekrar kontrol edin"
            ));
        }
        if recorded_status(state_dir).expected_release().as_ref() != Some(exact) {
            return Err(anyhow!("Onaylanan paket hedefi son denetimle eşleşmiyor"));
        }
    }
    // Only the unchanged product guard can admit a bundle installation. The
    // bundle owns every existing target lock and verifies every candidate before
    // the first rename; check-only and deferral never enter that path.
    let bundle = match update_guard {
        Some(Ok(guard)) => Some(selfupdate::bundle::install_owned(
            &source,
            &latest,
            &manifest,
            &target_entries,
            state_dir,
            &|| guard.check(),
            (
                &expect
                    .expect("install requires reviewed release")
                    .target_digest,
                &|| {
                    if recorded_status(state_dir).expected_release().as_ref() != expect {
                        return Err("Onaylanan paket hedefi son denetimle eşleşmiyor".into());
                    }
                    Ok(())
                },
            ),
            lent,
        )),
        _ => None,
    };
    let mut tools = Vec::new();
    for (index, (tool, path)) in target_entries.into_iter().enumerate() {
        let running = tool != "ted" || current.as_deref() == Some(latest.as_str());
        let (mut result, installed_version) = match &bundle {
            Some(Ok(installed)) => {
                let observed = &installed[index];
                let result = match observed.outcome {
                    Outcome::Installed => "installed",
                    Outcome::AlreadyCurrent if !running => "restart_needed",
                    Outcome::AlreadyCurrent => "current",
                };
                (result.to_string(), Some(observed.version.clone()))
            }
            Some(Err(failure)) => {
                use selfupdate::bundle::FailureKind;
                let kind = match failure.kind {
                    FailureKind::Refused => "bundle_refused",
                    FailureKind::RolledBack => "bundle_rolled_back",
                    FailureKind::Partial => "bundle_partial",
                };
                // A failed or partially recovered bundle may contain an
                // unverified target. Do not execute it for another version
                // probe or claim that a tag on disk is known.
                (format!("failed: {kind}: {}", failure.detail), None)
            }
            None => {
                let selected = manifest.selected(tool);
                let on_disk = selected.as_ref().is_ok_and(|(_, expected)| {
                    selfupdate::installed_checksum_matches(&path, expected)
                });
                let result = if !path.is_file() {
                    "failed: Yapılandırılan paket hedefi bulunamadı".into()
                } else if let Err(error) = selected {
                    format!("failed: {error}")
                } else if on_disk && running {
                    "current".to_string()
                } else if on_disk {
                    "restart_needed".to_string()
                } else if !install {
                    "available".to_string()
                } else {
                    let error = update_guard
                        .and_then(|g| g.err())
                        .expect("installation deferred by product guard");
                    format!("failed: {error}")
                };
                (result, selfupdate::version_output(&path))
            }
        };
        let installed_tag = installed_version.as_deref().and_then(observed_tag);
        if matches!(result.as_str(), "current" | "installed" | "restart_needed")
            && installed_tag.as_deref() != Some(latest.as_str())
        {
            result = "failed: Diskteki dosya beklenen sürümü bildirmiyor".into();
        }
        tools.push(ToolReport {
            tool,
            path,
            result,
            installed_version,
            installed_tag,
            running_tag: if tool == "ted" { current.clone() } else { None },
            installed_sha256: match &bundle {
                Some(Ok(installed)) => Some(installed[index].sha256.clone()),
                _ => None,
            },
            original_sha256: match &bundle {
                Some(Ok(installed)) => Some(installed[index].original_sha256.clone()),
                _ => None,
            },
        });
    }
    // A refused operation is not a fresh review. In particular, a newer
    // check could have replaced its approval while staging. Never republish
    // an old digest from a failed apply as a valid approval.
    let target_digest = if matches!(&bundle, Some(Err(_))) {
        None
    } else {
        observed_target_digest.ok()
    };
    // No mutation happened on the deferred/untagged path, so discard a
    // result whose reviewed status changed rather than rewriting that review.
    if !check_only
        && bundle.is_none()
        && recorded_status(state_dir).expected_release().as_ref() != expect
    {
        return Err(anyhow!("Onaylanan paket hedefi son denetimle eşleşmiyor"));
    }
    let report = Report {
        current,
        latest,
        manifest_sha256: manifest.digest,
        source_id,
        target_digest,
        tools,
    };
    record(config, state_dir, &report)?;
    Ok(report)
}

fn observed_tag(version: &str) -> Option<String> {
    let (_, tail) = version.rsplit_once(" (")?;
    let tag = tail.strip_suffix(')')?;
    valid_tag(tag).then(|| tag.to_owned())
}

pub(crate) const STATUS_FILE: &str = "update-status.json";

/// What Settings / `ted update --status` show: kept on disk by every check.
#[derive(Debug, Clone, Serialize, serde::Deserialize, Default)]
pub struct Status {
    /// Last observed on-disk TED version; unknown until an executable was probed.
    pub installed_version: String,
    pub installed_tag: Option<String>,
    #[serde(default)]
    pub running_version: String,
    #[serde(default)]
    pub running_tag: Option<String>,
    pub latest: Option<String>,
    #[serde(default)]
    pub manifest_sha256: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub target_digest: Option<String>,
    /// `up_to_date`, `available`, `deferred`, `installed_restart_needed`, `partial`,
    /// `failed` or `unknown`.
    pub state: String,
    pub detail: Option<String>,
    pub notes_url: Option<String>,
    pub checked_at: Option<String>,
    pub tools: Vec<ToolStatus>,
    #[serde(default)]
    pub target_paths: Vec<(String, PathBuf)>,
    /// Live state, never stored.
    #[serde(skip_deserializing)]
    pub terminal_host: Option<crate::terminal_host::HostStatus>,
    /// Advisory receipt of a download-only preparation; never install authority.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub prepared_cache: Option<selfupdate::bundle::PreparedStatus>,
    /// A well-formed cached package that is not the reviewed one: the person
    /// may choose to have it verified and replaced.
    #[serde(skip_deserializing)]
    pub prepared_stale: Option<selfupdate::bundle::StaleCache>,
    /// A replaced older package that was left in place: its path, to copy.
    #[serde(skip_deserializing)]
    pub prepared_leftover: Option<String>,
    /// Live: an in-app update request waiting for the desktop to exit.
    #[serde(skip_deserializing)]
    pub apply_pending: bool,
    /// Live: an interrupted update whose outcome cannot be proven (see `resolve`).
    #[serde(skip_deserializing)]
    pub apply_stuck: bool,
    /// Live from the loaded configuration (`[update]`), never stored.
    #[serde(skip_deserializing)]
    pub auto_prepare: bool,
    #[serde(skip_deserializing)]
    pub auto_install: bool,
    /// Live: outcome of the last in-app update helper run.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub apply: Option<crate::update_apply::ApplyStatus>,
    /// Whether `apply` belongs to the request that is pending now (otherwise it
    /// is an earlier attempt's result).
    #[serde(skip_deserializing)]
    pub apply_is_current: bool,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ToolStatus {
    pub tool: String,
    pub result: String,
    #[serde(default)]
    pub installed_version: Option<String>,
    #[serde(default)]
    pub installed_tag: Option<String>,
    #[serde(default)]
    pub running_tag: Option<String>,
}

impl Status {
    pub fn expected_release(&self) -> Option<ExpectedRelease> {
        // An incomplete recovery must not reuse its previous install review.
        if self.state == "partial"
            && self
                .detail
                .as_deref()
                .is_some_and(|d| d.starts_with("bundle_partial:"))
        {
            return None;
        }
        let expected = ExpectedRelease {
            tag: self.latest.clone()?,
            manifest_sha256: self.manifest_sha256.clone()?,
            source_id: self.source_id.clone()?,
            target_digest: self.target_digest.clone()?,
        };
        expected.valid().then_some(expected)
    }
}

fn classify(report: &Report) -> (&'static str, Option<String>) {
    if let Some(partial) = report
        .tools
        .iter()
        .find(|t| t.result.starts_with("failed: bundle_partial:"))
    {
        return (
            "partial",
            Some(partial.result.trim_start_matches("failed: ").to_string()),
        );
    }
    if !report.tools.iter().any(|t| {
        t.result == "installed"
            || (t.result.starts_with("failed") && !t.result.starts_with("failed: ertelendi"))
    }) && let Some(deferred) = report
        .tools
        .iter()
        .find(|t| t.result.starts_with("failed: ertelendi"))
    {
        return (
            "deferred",
            Some(deferred.result.trim_start_matches("failed: ").to_string()),
        );
    }
    let ted = report.tools.iter().find(|t| t.tool == "ted");
    // radar / pist that failed or are still behind while TED itself is fine.
    let others: Vec<String> = report
        .tools
        .iter()
        .filter(|t| t.tool != "ted" && t.result.starts_with("failed"))
        .map(|t| format!("{}: {}", t.tool, t.result.trim_start_matches("failed: ")))
        .collect();
    let partial = |state: &'static str| {
        if others.is_empty() {
            (state, None)
        } else {
            ("partial", Some(others.join("; ")))
        }
    };
    match ted.map(|t| t.result.as_str()) {
        Some("installed" | "restart_needed") => partial("installed_restart_needed"),
        Some("current") if report.tools.iter().any(|t| t.result == "available") => {
            partial("available")
        }
        Some("current") => partial("up_to_date"),
        Some("available") => ("available", None),
        Some(other) if other.starts_with("failed: ertelendi") => (
            "deferred",
            Some(other.trim_start_matches("failed: ").to_string()),
        ),
        Some(other) => ("failed", Some(other.to_string())),
        None => ("unknown", None),
    }
}

/// Stores the outcome of a check/install; never fails the caller's work.
pub fn record(config: &TedConfig, state_dir: &Path, report: &Report) -> Result<()> {
    let (state, detail) = classify(report);
    // Never replace evidence of an unresolved bundle with a fresh "available"
    // check, including a check that began before intent was published.
    if !detail
        .as_deref()
        .is_some_and(|d| state == "partial" && d.starts_with("bundle_partial:"))
    {
        selfupdate::bundle::intent_clear(state_dir).map_err(|e| anyhow!(e))?;
        let previous = recorded_status(state_dir);
        if previous.state == "partial"
            && previous
                .detail
                .as_deref()
                .is_some_and(|d| d.starts_with("bundle_partial:"))
        {
            return Err(anyhow!(
                "bundle_partial: Önce paket kurtarma kaydı elle incelenmeli"
            ));
        }
    }
    let status = Status {
        installed_version: report
            .tools
            .iter()
            .find(|t| t.tool == "ted")
            .and_then(|t| t.installed_version.clone())
            .unwrap_or_else(|| "Bilinmiyor".into()),
        installed_tag: report
            .tools
            .iter()
            .find(|t| t.tool == "ted")
            .and_then(|t| t.installed_tag.clone()),
        running_version: selfupdate::version().to_string(),
        running_tag: selfupdate::current_tag().map(str::to_string),
        latest: Some(report.latest.clone()),
        manifest_sha256: Some(report.manifest_sha256.clone()),
        source_id: Some(report.source_id.clone()),
        target_digest: report.target_digest.clone(),
        state: state.into(),
        detail,
        notes_url: source(config)
            .ok()
            .map(|s| selfupdate::release_url(&s, &report.latest)),
        checked_at: Some(chrono::Utc::now().to_rfc3339()),
        tools: report
            .tools
            .iter()
            .map(|t| ToolStatus {
                tool: t.tool.into(),
                result: t.result.clone(),
                installed_version: t.installed_version.clone(),
                installed_tag: t.installed_tag.clone(),
                running_tag: t.running_tag.clone(),
            })
            .collect(),
        target_paths: report
            .tools
            .iter()
            .map(|t| (t.tool.into(), t.path.clone()))
            .collect(),
        terminal_host: None,
        prepared_cache: None,
        prepared_stale: None,
        prepared_leftover: None,
        apply_pending: false,
        apply_stuck: false,
        auto_prepare: false,
        auto_install: false,
        apply: None,
        apply_is_current: false,
    };
    std::fs::create_dir_all(state_dir)?;
    let path = state_dir.join(STATUS_FILE);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&status)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

fn recorded_status(state_dir: &Path) -> Status {
    let mut status: Status = std::fs::read(state_dir.join(STATUS_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| Status {
            state: "unknown".into(),
            ..Status::default()
        });
    if let Err(detail) = selfupdate::bundle::intent_clear(state_dir) {
        status.state = "partial".into();
        status.detail = Some(detail);
        status.latest = None;
        status.manifest_sha256 = None;
        status.source_id = None;
        status.target_digest = None;
        for tool in &mut status.tools {
            tool.installed_version = None;
            tool.installed_tag = None;
            tool.result = "failed: bundle_partial: kurtarma gerekli".into();
        }
    }
    status
}

/// Last recorded check plus the live terminal host state. Reads only; no network.
pub fn status(state_dir: &Path) -> Status {
    let mut status = recorded_status(state_dir);
    refresh_running(
        &mut status,
        selfupdate::version(),
        selfupdate::current_tag(),
    );
    status.terminal_host = Some(crate::terminal_host::status(state_dir));
    status.prepared_cache = status
        .expected_release()
        .as_ref()
        .and_then(|expect| selfupdate::bundle::prepared_status(state_dir, expect));
    status.prepared_stale = match (&status.prepared_cache, status.expected_release()) {
        (None, Some(expect)) => selfupdate::bundle::prepared_stale(state_dir, &expect),
        _ => None,
    };
    status.prepared_leftover = selfupdate::bundle::prepared_leftover(state_dir);
    status.apply_pending = crate::update_apply::pending(state_dir).is_some();
    status.apply_stuck = crate::update_apply::stuck(state_dir);
    (status.apply, status.apply_is_current) = crate::update_apply::result_snapshot(state_dir);
    status
}

/// The installed fields describe the last verified observation, not a new
/// disk probe. Refresh only the running-process evidence on this read path.
fn refresh_running(status: &mut Status, version: &str, tag: Option<&str>) {
    status.running_version = version.to_string();
    status.running_tag = tag.map(str::to_string);
    let checked = status.expected_release().is_some();
    if !checked {
        status.installed_version = "Bilinmiyor".into();
        status.installed_tag = None;
    }
    let observed_latest = checked
        && tag.is_some()
        && status.latest.as_deref() == tag
        && status.installed_tag.as_deref() == tag;
    let mut restarted = false;
    for tool in &mut status.tools {
        if tool.tool != "ted" {
            continue;
        }
        tool.running_tag = status.running_tag.clone();
        if !checked {
            tool.installed_version = None;
            tool.installed_tag = None;
        }
        if observed_latest
            && tool.installed_tag.as_deref() == tag
            && tool.installed_version.is_some()
            && matches!(tool.result.as_str(), "installed" | "restart_needed")
        {
            tool.result = "current".into();
            restarted = true;
        }
    }
    if restarted && status.state == "installed_restart_needed" {
        status.state = "up_to_date".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(result: &str) -> Report {
        Report {
            current: None,
            latest: "v1".into(),
            manifest_sha256: "a".repeat(64),
            source_id: "b".repeat(64),
            target_digest: Some("c".repeat(64)),
            tools: vec![ToolReport {
                tool: "ted",
                path: PathBuf::from("ted"),
                result: result.into(),
                installed_version: None,
                installed_tag: None,
                running_tag: None,
                installed_sha256: None,
                original_sha256: None,
            }],
        }
    }

    #[test]
    fn classifies_the_ted_result_for_the_settings_screen() {
        assert_eq!(classify(&report("available")).0, "available");
        assert_eq!(classify(&report("current")).0, "up_to_date");
        assert_eq!(classify(&report("installed")).0, "installed_restart_needed");
        let (state, detail) = classify(&report("failed: ertelendi: 2 açık terminal"));
        assert_eq!(state, "deferred");
        assert_eq!(detail.as_deref(), Some("ertelendi: 2 açık terminal"));
        assert_eq!(classify(&report("failed: özet tutmuyor")).0, "failed");
        assert_eq!(
            classify(&report("failed: bundle_partial: recovery needed")).0,
            "partial"
        );
        let status = Status {
            state: "partial".into(),
            detail: Some("bundle_partial: recovery needed".into()),
            latest: Some("v1".into()),
            manifest_sha256: Some("a".repeat(64)),
            source_id: Some("b".repeat(64)),
            target_digest: Some("c".repeat(64)),
            ..Status::default()
        };
        assert!(status.expected_release().is_none());
        assert_eq!(
            classify(&report("restart_needed")).0,
            "installed_restart_needed"
        );
    }

    #[test]
    fn a_failed_radar_or_pist_is_not_hidden_behind_a_good_ted() {
        let mut r = report("current");
        r.tools.push(ToolReport {
            tool: "radar",
            path: PathBuf::from("radar"),
            result: "failed: özet tutmuyor".into(),
            installed_version: None,
            installed_tag: None,
            running_tag: None,
            installed_sha256: None,
            original_sha256: None,
        });
        let (state, detail) = classify(&r);
        assert_eq!(state, "partial");
        assert!(detail.unwrap().contains("radar: özet tutmuyor"));
    }

    #[test]
    fn a_closed_desktop_requirement_is_visible_even_if_only_a_companion_needs_update() {
        let mut r = report("current");
        r.tools.push(ToolReport {
            tool: "radar",
            path: PathBuf::from("radar"),
            result: "failed: ertelendi: TED masaüstü açık".into(),
            installed_version: None,
            installed_tag: None,
            running_tag: None,
            installed_sha256: None,
            original_sha256: None,
        });
        assert_eq!(
            classify(&r),
            ("deferred", Some("ertelendi: TED masaüstü açık".into()))
        );
    }

    #[test]
    fn release_tags_are_plain_names() {
        assert!(valid_tag("v2026.12.28.1"));
        assert!(!valid_tag(""));
        assert!(!valid_tag("v1/../../x"));
        assert!(!valid_tag("v1?x=1"));
        assert!(!valid_tag(&"a".repeat(65)));
    }

    #[test]
    fn legacy_status_and_incomplete_manifest_are_not_installable() {
        let old: Status = serde_json::from_value(serde_json::json!({
            "installed_version":"old", "installed_tag":"v1", "latest":"v2",
            "state":"available", "detail":null, "notes_url":null, "checked_at":null, "tools":[]
        }))
        .unwrap();
        assert!(old.expected_release().is_none());
        let mut checked = old;
        checked.manifest_sha256 = Some("a".repeat(64));
        checked.source_id = Some("b".repeat(64));
        assert!(checked.expected_release().is_none());
        checked.target_digest = Some("c".repeat(64));
        assert_eq!(checked.expected_release().unwrap().tag, "v2");
        checked.manifest_sha256 = Some("z".repeat(64));
        assert!(checked.expected_release().is_none());
        let mut r = report("current");
        r.tools.push(ToolReport {
            tool: "radar",
            path: PathBuf::from("radar"),
            result: "available".into(),
            installed_version: None,
            installed_tag: None,
            running_tag: None,
            installed_sha256: None,
            original_sha256: None,
        });
        assert_eq!(classify(&r).0, "available");
    }

    #[test]
    fn restart_refreshes_ted_row_only_with_recorded_installed_evidence() {
        let make = || Status {
            installed_version: "ted 1 (v1)".into(),
            installed_tag: Some("v1".into()),
            latest: Some("v1".into()),
            manifest_sha256: Some("a".repeat(64)),
            source_id: Some("b".repeat(64)),
            target_digest: Some("c".repeat(64)),
            state: "installed_restart_needed".into(),
            tools: vec![
                ToolStatus {
                    tool: "ted".into(),
                    result: "restart_needed".into(),
                    installed_version: Some("ted 1 (v1)".into()),
                    installed_tag: Some("v1".into()),
                    running_tag: Some("v0".into()),
                },
                ToolStatus {
                    tool: "radar".into(),
                    result: "failed: fixture".into(),
                    installed_version: None,
                    installed_tag: None,
                    running_tag: None,
                },
            ],
            ..Status::default()
        };
        let mut success = make();
        success.tools[1].result = "current".into();
        refresh_running(&mut success, "1 (v1)", Some("v1"));
        assert_eq!(success.state, "up_to_date");
        assert_eq!(success.tools[0].result, "current");
        assert_eq!(success.tools[0].running_tag.as_deref(), Some("v1"));
        assert_eq!(success.tools[1].result, "current");
        assert!(success.tools[1].running_tag.is_none());
        let mut partial = make();
        partial.state = "partial".into();
        refresh_running(&mut partial, "1 (v1)", Some("v1"));
        assert_eq!(partial.state, "partial");
        assert_eq!(partial.tools[0].result, "current");
        assert_eq!(partial.tools[1].result, "failed: fixture");
        let mut unknown = make();
        unknown.tools[0].installed_tag = None;
        refresh_running(&mut unknown, "1 (v1)", Some("v1"));
        assert_eq!(unknown.state, "installed_restart_needed");
        assert_eq!(unknown.tools[0].result, "restart_needed");
        let mut legacy = make();
        legacy.manifest_sha256 = None;
        refresh_running(&mut legacy, "1 (v1)", Some("v1"));
        assert_eq!(legacy.state, "installed_restart_needed");
        assert!(legacy.installed_tag.is_none());
        assert!(legacy.tools[0].installed_tag.is_none());
    }

    #[test]
    fn status_without_a_check_is_unknown_and_reads_no_network() {
        let dir = tempfile::tempdir().unwrap();
        let status = status(dir.path());
        assert_eq!(status.state, "unknown");
        assert_eq!(status.terminal_host.unwrap().state, "none");
        assert!(!dir.path().join(STATUS_FILE).exists());
        let json = serde_json::to_value(super::status(dir.path())).unwrap();
        assert_eq!(json["terminal_host"]["state"], "none");
    }
    #[test]
    fn the_target_set_is_the_same_wherever_the_running_copy_lives() {
        // The desktop runs from the install folder; the update helper runs from
        // a copy elsewhere and is only told which TED it replaces.
        let install = tempfile::tempdir().unwrap();
        let helper = tempfile::tempdir().unwrap();
        let ted = install
            .path()
            .join(format!("ted{}", std::env::consts::EXE_SUFFIX));
        let radar = install
            .path()
            .join(format!("radar{}", std::env::consts::EXE_SUFFIX));
        let pist = install
            .path()
            .join(format!("pist{}", std::env::consts::EXE_SUFFIX));
        for p in [&ted, &radar, &pist] {
            std::fs::write(p, b"x").unwrap();
        }
        let mut config = TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        config.radar.executable = PathBuf::from("radar");
        let from_desktop = targets_for(&config, ted.clone());
        assert_eq!(
            from_desktop.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
            ["ted", "radar", "pist"]
        );
        // Nothing of the running copy's folder matters: only the replaced TED's.
        assert!(!helper.path().join("radar").exists());
        assert_eq!(targets_for(&config, ted), from_desktop);
        // A bare name that is not next to the replaced TED stays out of the set
        // (it is a PATH lookup, not a target), as before.
        let alone = tempfile::tempdir().unwrap();
        let lone = alone
            .path()
            .join(format!("ted{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&lone, b"x").unwrap();
        assert_eq!(
            targets_for(&config, lone)
                .iter()
                .map(|(t, _)| *t)
                .collect::<Vec<_>>(),
            ["ted"]
        );
    }

    #[test]
    fn a_target_difference_names_what_changed_and_says_nothing_was_touched() {
        let a = vec![
            ("ted".to_string(), PathBuf::from("/x/ted")),
            ("radar".to_string(), PathBuf::from("/x/radar")),
        ];
        assert_eq!(target_difference(&a, &a), None);
        let moved = vec![a[0].clone()];
        let text = target_difference(&a, &moved).unwrap();
        assert!(
            text.contains("radar=/x/radar") && text.contains("Şimdi: ted=/x/ted"),
            "{text}"
        );
        assert!(text.contains("Hiçbir dosya değiştirilmedi"));
        assert!(target_difference(&[], &moved).unwrap().contains("(yok)"));
    }
}
