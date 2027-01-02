//! In-app "safe update and reopen".
//!
//! A running desktop cannot replace its own executable, and it must not close
//! terminals to do so. The desktop therefore only (1) verifies that the gate is
//! open, (2) records the exact reviewed release as pending, (3) starts a hidden
//! helper that is a temporary copy of this same executable (no extra file is
//! shipped) and (4) asks the desktop to exit; the desktop itself vetoes that exit
//! when any terminal lives and fences new terminals once it agrees. The helper
//! waits for the desktop lock, then installs through the unchanged
//! `update::run_tag` path (ExpectedRelease, manifest/SHA pin, bundle,
//! UpdateGuard, rollback) and reopens the product. Nothing here bypasses a gate
//! or forces a session closed. An outcome that cannot be proven is never
//! reopened and never cleaned up: the request and the backup stay as they are.

use crate::config::TedConfig;
use crate::selfupdate;
use crate::update::{self, ExpectedRelease};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PENDING: &str = "update-pending.json";
const RESULT: &str = "update-apply.json";
const BACKUP_DIR: &str = "update-rollback";
const HELPER_STARTED: &str = "update-helper.started";
const READY: &str = "desktop.ready";
const UPDATE_QUIT: &str = "desktop.update-quit";
const EDITOR_APPROVED: &str = "desktop.update-editor-approved";
/// Set by the helper on the desktop it reopens, so that desktop can say "I am
/// the one you started" in its ready record.
pub const ATTEMPT_ENV: &str = "TED_UPDATE_ATTEMPT";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Pending {
    pub release: ExpectedRelease,
    pub requested_at: String,
}

/// `waiting` (helper started), `applying`, `done`, `failed` (nothing changed),
/// `partial` (the bundle recovery record must be inspected), `unverified`
/// (files may have changed and could not be proven; nothing is reopened),
/// `rolled_back` (the new build did not stay up; the previous files are back) and
/// `rollback_failed` (they could not be restored; `detail` says where they are).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApplyStatus {
    pub state: String,
    pub tag: String,
    pub detail: Option<String>,
    pub updated_at: String,
    /// The request this result belongs to (its `requested_at`).
    #[serde(default)]
    pub attempt: Option<String>,
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// The result that was meant to be recorded, and whether it reached the disk.
/// Callers act on the returned status, never on a re-read of an older file.
pub type Written = (ApplyStatus, bool);

pub fn write_result(state_dir: &Path, state: &str, tag: &str, detail: Option<String>) -> Written {
    write_result_for(
        state_dir,
        state,
        tag,
        detail,
        pending(state_dir).map(|p| p.requested_at),
    )
}

fn write_result_for(
    state_dir: &Path,
    state: &str,
    tag: &str,
    detail: Option<String>,
    attempt: Option<String>,
) -> Written {
    let status = ApplyStatus {
        state: state.into(),
        tag: tag.into(),
        detail,
        updated_at: now(),
        attempt,
    };
    let persisted = serde_json::to_vec_pretty(&status)
        .ok()
        .is_some_and(|bytes| crate::work::write_atomic(&state_dir.join(RESULT), &bytes).is_ok());
    (status, persisted)
}

pub fn last_result(state_dir: &Path) -> Option<ApplyStatus> {
    serde_json::from_slice(&std::fs::read(state_dir.join(RESULT)).ok()?).ok()
}

pub fn pending(state_dir: &Path) -> Option<Pending> {
    serde_json::from_slice(&std::fs::read(state_dir.join(PENDING)).ok()?).ok()
}

/// A request file that exists but cannot be read is an unknown state, never
/// "no request": something may have been in flight.
fn pending_unreadable(state_dir: &Path) -> bool {
    let path = state_dir.join(PENDING);
    (path.exists() || path.symlink_metadata().is_ok()) && pending(state_dir).is_none()
}

/// The conditions under which an in-app update may even be requested. The
/// installer re-checks the terminal gate itself; this is only an early, honest refusal.
pub fn gate(state_dir: &Path, busy: &[String]) -> Result<(), String> {
    if !busy.is_empty() {
        return Err(format!(
            "ertelendi: çalışan işlem var ({}). Bitince tekrar deneyin.",
            busy.join(", ")
        ));
    }
    // In-process terminals are invisible to the terminal host: their evidence is.
    match crate::agent_live::unresolved(state_dir) {
        Ok(live) if live.is_empty() => {}
        Ok(live) => {
            return Err(format!(
                "ertelendi: yerel terminal oturumu açık olabilir ({}). Kapatıp tekrar deneyin.",
                live.len()
            ));
        }
        Err(e) => return Err(format!("ertelendi: yerel oturumlar doğrulanamadı: {e}")),
    }
    if let Some(reason) = pending_blocks(state_dir) {
        return Err(reason);
    }
    crate::terminal_host::gate_decision(&crate::terminal_host::status(state_dir))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum PendingState {
    None,
    /// The helper holds its lease right now.
    Running,
    /// Requested moments ago; the helper has not taken its lease yet.
    Starting,
    /// No owner, but an install may have been in flight: result unknown.
    Unknown,
    /// The bundle left a recovery record; only a person may resolve it.
    Partial,
    /// No owner, and the record proves nothing was installed: safe to forget.
    Dead,
}

/// The request's state together with its owner lease, when it is free. The
/// caller keeps the lease for as long as it verifies or deletes anything, so no
/// helper can take over in between.
fn observe(state_dir: &Path) -> (PendingState, Option<crate::file_lock::FileLock>) {
    let Some(p) = pending(state_dir) else {
        if pending_unreadable(state_dir) {
            return match crate::file_lock::FileLock::try_acquire_update_helper(state_dir) {
                Ok(Some(lease)) => (PendingState::Unknown, Some(lease)),
                Ok(None) | Err(_) => (PendingState::Running, None),
            };
        }
        return (PendingState::None, None);
    };
    let lease = match crate::file_lock::FileLock::try_acquire_update_helper(state_dir) {
        Ok(Some(lease)) => lease,
        Ok(None) | Err(_) => return (PendingState::Running, None), // cannot tell: assume alive
    };
    let started = state_dir.join(HELPER_STARTED).exists();
    let age = chrono::DateTime::parse_from_rfc3339(&p.requested_at)
        .map(|t| chrono::Utc::now().signed_duration_since(t))
        .ok();
    if !started && age.is_none_or(|a| a < chrono::Duration::seconds(45)) {
        return (PendingState::Starting, Some(lease));
    }
    // Only a result that names exactly this request and release counts.
    let exact = last_result(state_dir).filter(|r| {
        r.attempt.as_deref() == Some(p.requested_at.as_str()) && r.tag == p.release.tag
    });
    // Only this request's own "waiting" proves that no file was touched (the
    // helper persists "applying" before its first change), whether or not its
    // start marker survived. Anything else is uncertain and is never discarded.
    let state = match exact.as_ref().map(|r| r.state.as_str()) {
        Some("waiting") => PendingState::Dead,
        Some("partial") => PendingState::Partial,
        // applying, done, unverified, rollback_failed, missing, foreign or corrupt
        _ => PendingState::Unknown,
    };
    (state, Some(lease))
}

/// A request left in `update-pending.json` is only dropped once its owner is
/// provably gone AND its own result proves no install was in flight. Anything
/// else keeps the request, and with it the backup, exactly as they are.
fn pending_blocks(state_dir: &Path) -> Option<String> {
    let (state, _lease) = observe(state_dir);
    match state {
        PendingState::None => None,
        PendingState::Running | PendingState::Starting => {
            Some("ertelendi: başka bir güncelleme bekliyor".into())
        }
        PendingState::Unknown => Some(format!(
            "ertelendi: önceki güncelleme tamamlanmadı ve sonucu doğrulanamıyor; yedek korundu ({}). Ayarlar > Güncellemeler'den kurulu sürümü doğrulayıp kaydı kapatabilirsiniz.",
            state_dir.join(BACKUP_DIR).display()
        )),
        PendingState::Partial => Some(format!(
            "ertelendi: önceki paket kurulumu yarım kaldı; kurtarma kaydı elle incelenmeli (yedek: {}). İncelemeden sonra {} dosyasını silin.",
            state_dir.join(BACKUP_DIR).display(),
            PENDING
        )),
        PendingState::Dead => {
            let _ = std::fs::remove_file(state_dir.join(PENDING)); // lease still held
            None
        }
    }
}

/// The last result and whether it belongs to the request pending now, from one
/// read of each file, so the two can never describe different moments.
pub fn result_snapshot(state_dir: &Path) -> (Option<ApplyStatus>, bool) {
    let request = pending(state_dir);
    let result = last_result(state_dir);
    let current = match (&request, &result) {
        (Some(p), Some(r)) => {
            r.attempt.as_deref() == Some(p.requested_at.as_str()) && r.tag == p.release.tag
        }
        _ => false,
    };
    (result, current)
}

/// The last result, only when it belongs to the request that is pending now.
pub fn result_of_pending(state_dir: &Path) -> Option<ApplyStatus> {
    match result_snapshot(state_dir) {
        (Some(result), true) => Some(result),
        _ => None,
    }
}

/// What a person must look at after an update that could not finish cleanly:
/// the request and its backup are kept, and nothing else will ever tell them.
/// Whether Hangar was reopened is not claimed here; the result's detail says.
/// `None` while nothing needs them (also while an update is merely running).
pub fn attention(state_dir: &Path) -> Option<String> {
    let request = pending(state_dir)?;
    // Only this request's own result counts (same attempt and release), like `observe`.
    let result = last_result(state_dir).filter(|r| {
        r.attempt.as_deref() == Some(request.requested_at.as_str()) && r.tag == request.release.tag
    })?;
    let what = match result.state.as_str() {
        "partial" => "paket kurulumu yarım kaldı",
        "unverified" => "kurulum doğrulanamadı",
        "rollback_failed" => "yeni sürüm çalışmadı ve geri alma başarısız oldu",
        _ => return None,
    };
    Some(format!(
        "Güncelleme ({}) tamamlanamadı: {what}; yedek ve istek korundu. Hangar'ın yeniden açılıp açılmadığı ve ayrıntı Ayarlar > Güncellemeler bölümünde yazar.",
        request.release.tag
    ))
}

/// True when an earlier update may have been interrupted mid-way (owner gone, result unknown).
pub fn stuck(state_dir: &Path) -> bool {
    observe(state_dir).0 == PendingState::Unknown
}

/// The user-approved way out of `stuck`: read-only comparison of every target
/// with the recorded identities, under the helper lease. Only a fully
/// consistent disk closes the record; it never writes a binary, never touches
/// the backup, and a mixed state stays blocked with the backup location.
pub fn resolve_stuck(state_dir: &Path) -> std::result::Result<String, String> {
    let (state, _lease) = observe(state_dir);
    match state {
        PendingState::Unknown => {}
        PendingState::Running => {
            return Err("Güncelleme yardımcısı hâlâ çalışıyor; bitmesini bekleyin".into());
        }
        PendingState::Starting => {
            return Err(
                "Güncelleme yardımcısı başlatılıyor; birkaç saniye sonra tekrar deneyin".into(),
            );
        }
        PendingState::Partial => {
            return Err("Paket kurtarma kaydı elle incelenmeli; buradan kapatılamaz".into());
        }
        PendingState::None | PendingState::Dead => {
            return Err("Doğrulanacak yarım kalmış güncelleme yok".into());
        }
    }
    let dir = state_dir.join(BACKUP_DIR);
    let backup: Backup = std::fs::read(dir.join("backup.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| {
            format!(
                "yedek kaydı okunamadı ({}); kayıt kapatılmadı",
                dir.display()
            )
        })?;
    let Some(request) = pending(state_dir) else {
        return Err(format!(
            "İstek dosyası okunamıyor; kayıt kapatılmadı. Yedek: {}",
            dir.display()
        ));
    };
    let tag = request.release.tag.clone();
    if !backup.complete()
        || backup.attempt.as_deref() != Some(request.requested_at.as_str())
        || backup.tag.as_deref() != Some(tag.as_str())
    {
        return Err(format!(
            "Yedek bu güncelleme isteğine ait değil veya eksik; kayıt kapatılmadı. Yedek: {}",
            dir.display()
        ));
    }
    // Same target locks as an install or a restore, so no cooperating updater
    // changes a file between the comparison and the decision.
    let paths: Vec<PathBuf> = backup.entries.iter().map(|e| e.path.clone()).collect();
    let _locks = selfupdate::bundle::lock_for_restore(&paths).map_err(|e| {
        format!(
            "hedef kilitleri alınamadı ({e}); kayıt kapatılmadı. Yedek: {}",
            dir.display()
        )
    })?;
    let (mut installed, mut original) = (true, true);
    for e in &backup.entries {
        let current = sha_file(&e.path).map_err(|err| format!("{}: {err}", e.tool))?;
        installed &= e.installed_sha256.as_deref() == Some(current.as_str());
        original &= current == e.sha256;
    }
    let (state, detail) = if installed {
        (
            "done",
            "Elle doğrulandı: diskteki dosyalar kurulan sürümle aynı.",
        )
    } else if original {
        (
            "failed",
            "Kurulum tamamlanmamış; diskteki dosyalar önceki sürümle aynı, değişiklik yapılmadı.",
        )
    } else {
        return Err(format!(
            "Diskteki dosyalar ne kurulan ne önceki sürümle eşleşiyor; kayıt kapatılmadı. Yedek: {}",
            dir.display()
        ));
    };
    // The decision must be durable before the request (and with it the only
    // pointer to the backup) is forgotten.
    if !write_result_for(state_dir, state, &tag, Some(detail.into()), None).1 {
        return Err("Sonuç kaydedilemedi; kayıt kapatılmadı".into());
    }
    let _ = std::fs::remove_file(state_dir.join(PENDING));
    Ok(detail.into())
}

fn admission(state_dir: &Path) -> std::result::Result<crate::file_lock::FileLock, String> {
    match crate::file_lock::FileLock::try_acquire_update_request(state_dir) {
        Ok(Some(lock)) => Ok(lock),
        Ok(None) => Err("ertelendi: başka bir güncelleme isteği işleniyor".into()),
        Err(e) => Err(format!("ertelendi: istek kilidi alınamadı: {e}")),
    }
}

/// Withdraws the request of exactly this attempt, and only while the record
/// proves nothing has happened (its own `waiting` result). Never touches a
/// request that belongs to another attempt. Returns whether it was withdrawn.
pub fn cancel_request(state_dir: &Path, attempt: &str, reason: &str) -> bool {
    let Ok(_admission) = admission(state_dir) else {
        return false;
    };
    let Some(p) = pending(state_dir) else {
        return false;
    };
    let waiting = last_result(state_dir).is_some_and(|r| {
        r.state == "waiting" && r.attempt.as_deref() == Some(attempt) && r.tag == p.release.tag
    });
    if p.requested_at != attempt || !waiting {
        return false;
    }
    let (_, saved) = write_result_for(
        state_dir,
        "failed",
        &p.release.tag,
        Some(reason.into()),
        None,
    );
    // The decision is recorded first; without it the request stays as it was.
    saved && std::fs::remove_file(state_dir.join(PENDING)).is_ok()
}

/// Validates the request against the stored review and records it as pending.
/// Returns the attempt id (`requested_at`) that now owns the request.
pub fn request(
    state_dir: &Path,
    expected: &ExpectedRelease,
    busy: &[String],
) -> Result<String, String> {
    if !expected.valid() || update::status(state_dir).expected_release().as_ref() != Some(expected)
    {
        return Err(
            "Onaylanan sürüm, manifest veya paket hedefi son denetimle eşleşmiyor; önce tekrar kontrol edin"
                .into(),
        );
    }
    // One request at a time from gate check to its pending record.
    let _admission = admission(state_dir)?;
    // A helper of an earlier (withdrawn or finished) attempt may still be on
    // its way out: admission stays closed until its owner lease is gone.
    if helper_active(state_dir) {
        return Err("ertelendi: önceki güncelleme yardımcısı hâlâ çalışıyor".into());
    }
    gate(state_dir, busy)?;
    let pending = Pending {
        release: expected.clone(),
        requested_at: now(),
    };
    let bytes = serde_json::to_vec_pretty(&pending).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(state_dir.join(HELPER_STARTED));
    // Result first: a crash between the two writes leaves a harmless result,
    // never a request without one.
    let (_, persisted) = write_result_for(
        state_dir,
        "waiting",
        &expected.tag,
        None,
        Some(pending.requested_at.clone()),
    );
    if !persisted {
        return Err("ertelendi: güncelleme durumu kaydedilemedi; hiçbir şey yapılmadı".into());
    }
    let _ = std::fs::remove_file(state_dir.join(UPDATE_QUIT));
    let _ = std::fs::remove_file(state_dir.join(EDITOR_APPROVED));
    crate::work::write_atomic(&state_dir.join(PENDING), &bytes).map_err(|e| e.to_string())?;
    Ok(pending.requested_at)
}

/// Copies this executable into the state directory and starts it as the hidden
/// helper. The copy lets the original `ted.exe` be replaced while it runs.
pub fn spawn_helper(state_dir: &Path, config: &Path, cwd: &Path, attempt: &str) -> Result<()> {
    let exe = std::env::current_exe()?;
    let dir = state_dir.join("update-helper");
    std::fs::create_dir_all(&dir)?;
    // Old copies of finished helpers; a running one stays locked and is skipped.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let copy = dir.join(format!(
        "ted-update-helper-{}{}",
        std::process::id(),
        std::env::consts::EXE_SUFFIX
    ));
    std::fs::copy(&exe, &copy).with_context(|| format!("Cannot copy {}", exe.display()))?;
    detached(&copy)
        .args(["update", "--apply-pending", "--config"])
        .arg(config)
        .arg("--apply-attempt")
        .arg(attempt)
        .arg("--cwd")
        .arg(cwd)
        .arg("--target-exe")
        .arg(&exe)
        .spawn()
        .with_context(|| format!("Cannot start {}", copy.display()))?;
    Ok(())
}

/// A child that outlives this process. All three standard handles are closed
/// explicitly: a desktop started without a console (shortcut, autostart) has no
/// valid handles to inherit, and Windows then refuses the spawn with
/// "os error 50" (ERROR_NOT_SUPPORTED) even for a detached child.
pub fn detached(program: &Path) -> std::process::Command {
    use std::process::Stdio;
    let mut command = crate::background_process::command(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum DesktopLock {
    Free,
    Held,
    /// The probe itself failed: never treated as either.
    Unknown,
}

fn desktop_lock(state_dir: &Path) -> DesktopLock {
    match crate::file_lock::FileLock::try_acquire_desktop(state_dir) {
        Ok(Some(_free)) => DesktopLock::Free,
        Ok(None) => DesktopLock::Held,
        Err(_) => DesktopLock::Unknown,
    }
}

/// True unless the desktop lock is provably free.
pub fn desktop_running(state_dir: &Path) -> bool {
    desktop_lock(state_dir) != DesktopLock::Free
}

/// Asks the running desktop to exit for an update. The desktop vetoes it when
/// any terminal lives (see `TerminalHost::fence_for_exit`).
pub fn request_desktop_exit_for(state_dir: &Path, attempt: &str) -> Result<()> {
    request_desktop_exit_within_for(state_dir, Duration::from_secs(10), attempt)
}
#[cfg(test)]
fn request_desktop_exit(state_dir: &Path) -> Result<()> {
    request_desktop_exit_within(state_dir, Duration::from_secs(10))
}

/// Takes the helper lease, trying again briefly. One failed try must not waste
/// the attempt: the probe of a request that is being admitted, or a scanner that
/// briefly holds the lock file, releases it within moments. A lease that stays
/// taken (another helper) or cannot be probed still ends in an error, and the
/// desktop then stays open because no start marker is ever written.
pub fn acquire_helper_lease(
    state_dir: &Path,
    wait: Duration,
) -> Result<crate::file_lock::FileLock> {
    let begun = Instant::now();
    loop {
        let last = match crate::file_lock::FileLock::try_acquire_update_helper(state_dir) {
            Ok(Some(lease)) => return Ok(lease),
            Ok(None) => anyhow!("Başka bir güncelleme yardımcısı çalışıyor"),
            Err(e) => e.context("Güncelleme yardımcısı kilidi alınamadı"),
        };
        if begun.elapsed() >= wait {
            return Err(last);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// True while a helper holds its lease (so somebody is really waiting).
fn helper_active(state_dir: &Path) -> bool {
    // A lock that cannot be probed counts as held: never assume nobody is there.
    !matches!(
        crate::file_lock::FileLock::try_acquire_update_helper(state_dir),
        Ok(Some(_))
    )
}

/// Waits until the helper really runs (lease held and start marker written)
/// before asking the desktop to close; a helper that never comes up leaves the
/// desktop open and the caller cancels the request.
#[cfg(test)]
fn request_desktop_exit_within(state_dir: &Path, wait: Duration) -> Result<()> {
    let p = pending(state_dir).ok_or_else(|| anyhow!("Bekleyen güncelleme yok"))?;
    request_desktop_exit_within_for(state_dir, wait, &p.requested_at)
}
fn request_desktop_exit_within_for(state_dir: &Path, wait: Duration, attempt: &str) -> Result<()> {
    let begun = Instant::now();
    while !(helper_active(state_dir) && helper_started_for(state_dir, attempt)) {
        if begun.elapsed() > wait {
            bail!("Güncelleme yardımcısı başlamadı; Hangar kapatılmadı");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    require_attempt(state_dir, attempt)?;
    crate::work::write_atomic(&state_dir.join(UPDATE_QUIT), attempt.as_bytes())?;
    Ok(())
}

/// Consumes the exit marker. `Some(true)` only when it names the request that
/// is pending right now and whose helper is still waiting for the desktop; a
/// marker left over from an earlier attempt is removed and ignored, so it can
/// never close a later desktop.
#[cfg(test)]
fn take_exit_request(state_dir: &Path) -> Option<bool> {
    take_exit_attempt(state_dir).map(|attempt| attempt.is_some())
}
pub fn take_exit_attempt(state_dir: &Path) -> Option<Option<String>> {
    let path = state_dir.join(UPDATE_QUIT);
    let named = std::fs::read_to_string(&path).ok();
    std::fs::remove_file(&path).ok()?;
    let (Some(named), Some(p)) = (named, pending(state_dir)) else {
        return Some(None);
    };
    // An interrupted request (no helper alive) must never close a later desktop.
    if !helper_active(state_dir) {
        return Some(None);
    }
    let waiting = last_result(state_dir).is_some_and(|r| {
        r.state == "waiting"
            && r.attempt.as_deref() == Some(p.requested_at.as_str())
            && r.tag == p.release.tag
    });
    Some(
        (named == p.requested_at && waiting && helper_started_for(state_dir, &named))
            .then_some(named),
    )
}

/// Native dashboard guard is valid only for the current waiting attempt.
pub fn approve_editor_exit(state_dir: &Path, attempt: &str) -> Result<()> {
    let _admission =
        admission_wait(state_dir, Duration::from_secs(2)).map_err(|e| anyhow!("{e}"))?;
    let p = require_attempt(state_dir, attempt)?;
    if !helper_active(state_dir)
        || !helper_started_for(state_dir, attempt)
        || !last_result(state_dir).is_some_and(|r| {
            r.state == "waiting" && r.attempt.as_deref() == Some(attempt) && r.tag == p.release.tag
        })
    {
        bail!("Güncelleme artık beklemiyor");
    }
    crate::work::write_atomic(&state_dir.join(EDITOR_APPROVED), attempt.as_bytes())?;
    Ok(())
}
/// The desktop found a live terminal after the request: cancel it. The helper
/// sees its request disappear and installs nothing.
pub fn veto_exit(state_dir: &Path, live: usize) {
    if let Some(p) = pending(state_dir) {
        cancel_request(
            state_dir,
            &p.requested_at,
            &format!(
                "ertelendi: {live} açık terminal var; güncelleme yapılmadı, Hangar açık kaldı."
            ),
        );
    }
}

/// Written by a desktop that was started by an update helper, once it is really
/// up (native event loop ready, lock held). Binds "healthy" to that process.
pub fn write_desktop_ready(state_dir: &Path) {
    let Ok(attempt) = std::env::var(ATTEMPT_ENV) else {
        return;
    };
    let pid = std::process::id();
    let crate::agent_live::Probe::Present(process_token) = crate::agent_live::probe(pid) else {
        return; // cannot prove who we are: never claim to be healthy
    };
    let ready = Ready {
        pid,
        process_token,
        attempt,
        tag: selfupdate::current_tag().unwrap_or_default().to_string(),
    };
    if let Ok(bytes) = serde_json::to_vec(&ready) {
        let _ = crate::work::write_atomic(&state_dir.join(READY), &bytes);
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Ready {
    pid: u32,
    /// OS identity of that process instance (see `agent_live::probe`).
    process_token: u64,
    attempt: String,
    tag: String,
}

/// What the helper concluded. Only `NoChange` is a proven "nothing happened".
#[derive(Debug)]
enum Attempt {
    Done,
    NoChange(String),
    Partial(String),
    Unverified(String),
}

/// The backup record, only when it is complete and was taken for exactly this
/// request and release. Every decision and receipt path goes through here.
fn bound_backup(state_dir: &Path, request: &Pending) -> Option<Backup> {
    let backup: Backup = serde_json::from_slice(
        &std::fs::read(state_dir.join(BACKUP_DIR).join("backup.json")).ok()?,
    )
    .ok()?;
    (backup.complete()
        && backup.attempt.as_deref() == Some(request.requested_at.as_str())
        && backup.tag.as_deref() == Some(request.release.tag.as_str()))
    .then_some(backup)
}

/// Compares the disk with the backup taken at the start of this attempt. With
/// the attempt's own target locks the hashes are measured under them (and the
/// pinned set is verified); without them they are ambient reads.
fn disk_is_original_under(
    state_dir: &Path,
    request: &Pending,
    locks: Option<&selfupdate::bundle::TargetLocks>,
) -> Option<bool> {
    // Without the attempt's own pinned locks nothing on disk can be judged:
    // an ambient read could be a different file than the one that was backed up.
    let locks = locks?;
    let backup = bound_backup(state_dir, request)?;
    let paths: Vec<PathBuf> = backup.entries.iter().map(|e| e.path.clone()).collect();
    locks.covers_exactly(&paths).ok()?;
    locks.verify().ok()?;
    let mut original = true;
    for e in &backup.entries {
        original &= matches!(
            locks.leaf_state(&e.path).ok()?,
            selfupdate::bundle::Leaf::Regular(sha) if sha == e.sha256
        );
    }
    Some(original)
}

#[cfg(test)]
fn disk_is_original(state_dir: &Path, request: &Pending) -> Option<bool> {
    let backup = bound_backup(state_dir, request)?;
    let paths: Vec<PathBuf> = backup.entries.iter().map(|e| e.path.clone()).collect();
    let locks = selfupdate::bundle::lock_for_restore(&paths).ok()?;
    disk_is_original_under(state_dir, request, Some(&locks))
}

#[cfg(test)]
fn after_failure(state_dir: &Path, text: String, request: &Pending) -> Attempt {
    let paths: Vec<PathBuf> = bound_backup(state_dir, request)
        .map(|b| b.entries.iter().map(|e| e.path.clone()).collect())
        .unwrap_or_default();
    let locks = selfupdate::bundle::lock_for_restore(&paths).ok();
    after_failure_under(state_dir, text, request, locks.as_ref())
}

fn after_failure_under(
    state_dir: &Path,
    text: String,
    request: &Pending,
    locks: Option<&selfupdate::bundle::TargetLocks>,
) -> Attempt {
    if text.contains("bundle_partial") {
        return Attempt::Partial(text);
    }
    match disk_is_original_under(state_dir, request, locks) {
        Some(true) => Attempt::NoChange(text),
        _ => Attempt::Unverified(format!(
            "{text} (diskteki dosyalar önceki sürümle eşleştirilemedi; yedek korundu)"
        )),
    }
}

/// Waits briefly for the request-admission lock. Helper and request creation
/// both hold it only for a moment.
fn admission_wait(
    state_dir: &Path,
    wait: Duration,
) -> std::result::Result<crate::file_lock::FileLock, String> {
    let begun = Instant::now();
    loop {
        match admission(state_dir) {
            Ok(lock) => return Ok(lock),
            Err(e) if begun.elapsed() > wait => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The one narrow fence shared by starting an agent run and the desktop's final
/// exit check. It is the request-admission lock: a run is registered (its record
/// saved) while the lock is held, and the exit check takes the same lock around
/// its inventory, so a run either is in the inventory or was refused.
///
/// While an update is about to close the desktop (its request pending, its own
/// `waiting`/`applying` result, its helper alive, or any of that unreadable)
/// `starting_run` refuses; an old stuck record or a finished one never blocks runs.
pub fn run_fence(
    state_dir: &Path,
    starting_run: bool,
) -> std::result::Result<crate::file_lock::FileLock, String> {
    let lock = admission_wait(state_dir, Duration::from_secs(5))?;
    if starting_run {
        if pending_unreadable(state_dir) {
            return Err("ertelendi: güncelleme isteği okunamadı; yeni çalışma başlatılmadı".into());
        }
        if let Some(request) = pending(state_dir) {
            let closing = last_result(state_dir).is_none_or(|r| {
                r.attempt.as_deref() != Some(request.requested_at.as_str())
                    || r.tag != request.release.tag
                    || matches!(r.state.as_str(), "waiting" | "applying")
            });
            if closing && helper_active(state_dir) {
                return Err("Güncelleme Hangar'ı kapatmak üzere; yeni çalışma başlatılmadı".into());
            }
        }
    }
    Ok(lock)
}

/// Under the admission lock: the request on disk is still exactly ours and its
/// own `waiting` result stands. Only then does the helper move to `applying`;
/// from then on a cancellation is refused.
fn begin_applying(state_dir: &Path, request: &Pending) -> std::result::Result<(), String> {
    let _admission = admission_wait(state_dir, Duration::from_secs(5))?;
    let ours = pending(state_dir).as_ref() == Some(request)
        && last_result(state_dir).is_some_and(|r| {
            r.state == "waiting"
                && r.attempt.as_deref() == Some(request.requested_at.as_str())
                && r.tag == request.release.tag
        });
    if !ours {
        return Err("Güncelleme iptal edildi; dosyalara dokunulmadı".into());
    }
    if !write_result_for(
        state_dir,
        "applying",
        &request.release.tag,
        None,
        Some(request.requested_at.clone()),
    )
    .1
    {
        return Err("Güncelleme durumu kaydedilemedi; hiçbir dosyaya dokunulmadı".into());
    }
    Ok(())
}

fn run_attempt(config: &TedConfig, state_dir: &Path, wait: Duration, request: &Pending) -> Attempt {
    let started = Instant::now();
    while desktop_lock(state_dir) != DesktopLock::Free {
        if pending(state_dir).as_ref() != Some(request) {
            return Attempt::NoChange("Güncelleme iptal edildi; Hangar açık kaldı".into());
        }
        if started.elapsed() > wait {
            return Attempt::NoChange(
                "Hangar zamanında kapanmadı; güncelleme yapılmadı, mevcut sürüm çalışmaya devam eder"
                    .into(),
            );
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    if pending(state_dir).as_ref() != Some(request) {
        return Attempt::NoChange("Güncelleme iptal edildi; Hangar açık kaldı".into());
    }
    if !std::fs::read_to_string(state_dir.join(EDITOR_APPROVED))
        .is_ok_and(|v| v == request.requested_at)
    {
        return Attempt::NoChange("Güncelleme ertelendi: masaüstünün düzenleyici onayı yok".into());
    }
    // An unresolved bundle must be inspected by a person; its backup is not ours to replace.
    if update::status(state_dir).state == "partial" {
        return Attempt::Partial("bundle_partial: önceki paket kurtarma kaydı çözülmemiş".into());
    }
    let targets = match update::targets(config) {
        Ok(t) => t,
        Err(e) => return Attempt::NoChange(format!("{e:#}")),
    };
    // Ownership, always in this order and for the whole attempt: the product
    // guard (desktop + terminal admission), then every target lock in canonical
    // order. Backup, swap and receipt all happen under the same hands; nothing
    // is taken again and the locks are released together at the end.
    let guard = match crate::terminal_host::UpdateGuard::acquire(state_dir) {
        Ok(guard) => guard,
        Err(text) => return Attempt::NoChange(text),
    };
    let paths: Vec<PathBuf> = targets.iter().map(|(_, p)| p.clone()).collect();
    let locks = match selfupdate::bundle::lock_for_restore(&paths) {
        Ok(locks) => locks,
        Err(e) => {
            return Attempt::NoChange(format!(
                "ertelendi: hedef kilitleri alınamadı, güncelleme yapılmadı: {e}"
            ));
        }
    };
    // The desktop is gone, so nothing can veto any more. Ownership is proven
    // and "applying" recorded in one step under the admission lock.
    if let Err(text) = begin_applying(state_dir, request) {
        return Attempt::NoChange(text);
    }
    // Exact copies of what is about to be replaced, so a build that cannot stay
    // up can be undone after the bundle transaction has committed.
    let originals = match backup_entries_under(
        state_dir,
        &targets,
        selfupdate::current_tag(),
        Some((&request.requested_at, &request.release.tag)),
        &locks,
    ) {
        Ok(originals) => originals,
        Err(e) => {
            return Attempt::NoChange(format!(
                "Önceki sürümün yedeği alınamadı; güncelleme yapılmadı: {e:#}"
            ));
        }
    };
    let mut owned = Some(update::UpdateOwnership {
        locks: Some(locks),
        originals,
        guard,
    });
    let report = update::run_tag_owned(
        config,
        state_dir,
        false,
        false,
        Some(&request.release),
        &mut owned,
    );
    let held = owned.as_ref().and_then(|o| o.locks.as_ref());
    let report = match report {
        Ok(report) => report,
        Err(e) => return after_failure_under(state_dir, format!("{e:#}"), request, held),
    };
    let failed = report
        .tools
        .iter()
        .find(|t| t.result.starts_with("failed"))
        .map(|t| format!("{}: {}", t.tool, t.result));
    match failed {
        Some(text) => after_failure_under(state_dir, text, request, held),
        // What is on disk now is exactly what a later restore may replace: it
        // is measured again, still under the locks, before it is recorded.
        None => {
            let Some(held) = held else {
                return Attempt::Unverified(
                    "Kurulum tamamlandı ama hedef kilitleri geri alınamadı; doğrulanmadı, yedek korundu"
                        .into(),
                );
            };
            match record_installed_verified(
                state_dir,
                request,
                &report
                    .tools
                    .iter()
                    .filter_map(|t| Some((t.tool.to_string(), t.installed_sha256.clone()?)))
                    .collect::<Vec<_>>(),
                &report
                    .tools
                    .iter()
                    .filter_map(|t| Some((t.tool.to_string(), t.original_sha256.clone()?)))
                    .collect::<Vec<_>>(),
                held,
            ) {
                Ok(()) => Attempt::Done,
                Err(e) => Attempt::Unverified(format!(
                    "Kurulum tamamlandı ama kurulan dosyaların kimliği doğrulanıp kaydedilemedi ({e:#}); doğrulanmadı, yedek korundu"
                )),
            }
        }
    }
}

/// Helper body: wait for the desktop to exit, install the pending release,
/// record the outcome. Never forces anything; a deferral is a reported result.
#[cfg(test)]
fn run_pending(config: &TedConfig, state_dir: &Path, wait: Duration) -> Result<ApplyStatus> {
    let p = pending(state_dir).ok_or_else(|| anyhow!("Bekleyen güncelleme yok"))?;
    // Other fixture tests exercise installation state after an approved desktop.
    crate::work::write_atomic(&state_dir.join(EDITOR_APPROVED), p.requested_at.as_bytes())?;
    run_pending_for(config, state_dir, wait, &p.requested_at)
}
pub fn run_pending_for(
    config: &TedConfig,
    state_dir: &Path,
    wait: Duration,
    attempt: &str,
) -> Result<ApplyStatus> {
    let request = require_attempt(state_dir, attempt)?;
    let outcome = run_attempt(config, state_dir, wait, &request);
    Ok(finish_attempt(state_dir, &request, outcome))
}

/// Records what the helper concluded, for exactly its own request. A helper
/// that finishes late (its request was withdrawn, possibly replaced) reports
/// in memory only and never touches another attempt's request or result.
fn finish_attempt(state_dir: &Path, request: &Pending, outcome: Attempt) -> ApplyStatus {
    let tag = request.release.tag.clone();
    let (state, detail, keep_request) = match outcome {
        // Stays pending until the new build proved itself (or was rolled back).
        Attempt::Done => ("done", None, true),
        Attempt::NoChange(text) => ("failed", Some(text), false),
        // Unproven outcomes keep request and backup for a person to resolve.
        Attempt::Partial(text) => ("partial", Some(text), true),
        Attempt::Unverified(text) => ("unverified", Some(text), true),
    };
    let unsaved = |state: &str, detail: Option<String>| ApplyStatus {
        state: state.into(),
        tag: tag.clone(),
        detail,
        updated_at: now(),
        attempt: keep_request.then(|| request.requested_at.clone()),
    };
    let Ok(_admission) = admission_wait(state_dir, Duration::from_secs(10)) else {
        return unsaved(
            if keep_request { "unverified" } else { state },
            Some(format!(
                "Sonuç kaydedilemedi ({state}); kayıt ve yedek olduğu gibi bırakıldı"
            )),
        );
    };
    if pending(state_dir).as_ref() != Some(request) {
        // Withdrawn or replaced meanwhile: this helper no longer owns anything.
        return unsaved(state, detail);
    }
    if !keep_request {
        let _ = std::fs::remove_file(state_dir.join(PENDING));
    }
    let (status, persisted) = write_result_for(
        state_dir,
        state,
        &tag,
        detail,
        keep_request.then(|| request.requested_at.clone()),
    );
    if !persisted && keep_request {
        // Outcome not on disk: only an unproven state may be reported, and the
        // request (with the backup) stays so nothing is forgotten or reopened.
        return ApplyStatus {
            state: "unverified".into(),
            detail: Some(format!(
                "Sonuç kaydedilemedi ({state}); yedek ve kayıt korundu, Hangar yeniden açılmadı"
            )),
            ..status
        };
    }
    status
}

/// Reopens the desktop from the (possibly new) executable on disk.
pub fn reopen(
    target_exe: &Path,
    config: &Path,
    cwd: &Path,
    attempt: Option<&str>,
) -> Result<std::process::Child> {
    let mut command = detached(target_exe);
    command
        .arg("desktop")
        .arg("--config")
        .arg(config)
        .arg("--cwd")
        .arg(cwd);
    if let Some(attempt) = attempt {
        command.env(ATTEMPT_ENV, attempt);
    }
    command
        .spawn()
        .with_context(|| format!("Cannot start {}", target_exe.display()))
}

pub fn helper_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("update-helper")
}

/// The helper calls this once it holds its lease: from now on a free lease
/// means it is gone, whatever the age of the request.
fn require_attempt(state_dir: &Path, attempt: &str) -> Result<Pending> {
    pending(state_dir)
        .filter(|p| p.requested_at == attempt)
        .ok_or_else(|| anyhow!("Güncelleme isteği bu yardımcıya ait değil"))
}
fn helper_started_for(state_dir: &Path, attempt: &str) -> bool {
    std::fs::read_to_string(state_dir.join(HELPER_STARTED)).is_ok_and(|s| s == attempt)
}
pub fn mark_helper_started_for(state_dir: &Path, attempt: &str) -> Result<()> {
    let _admission =
        admission_wait(state_dir, Duration::from_secs(10)).map_err(|e| anyhow!("{e}"))?;
    require_attempt(state_dir, attempt)?;
    write_helper_marker(state_dir, attempt)
}
#[cfg(test)]
fn mark_helper_started(state_dir: &Path) -> Result<()> {
    let attempt = pending(state_dir)
        .map(|p| p.requested_at)
        .unwrap_or_default();
    write_helper_marker(state_dir, &attempt)
}
fn write_helper_marker(state_dir: &Path, attempt: &str) -> Result<()> {
    crate::work::write_atomic(&state_dir.join(HELPER_STARTED), attempt.as_bytes())
        .context("Yardımcı başlangıç işareti yazılamadı")?;
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
struct BackupEntry {
    tool: String,
    path: PathBuf,
    sha256: String,
    file: String,
    /// What the install left on disk; a restore only replaces exactly this.
    #[serde(default)]
    installed_sha256: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Backup {
    from_tag: Option<String>,
    /// The request this backup was taken for (`requested_at`) and its release.
    #[serde(default)]
    attempt: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    /// Every tool this update replaces. A backup with fewer entries than this
    /// is incomplete and is never trusted to decide or restore anything.
    #[serde(default)]
    tools: Vec<String>,
    entries: Vec<BackupEntry>,
}

impl Backup {
    fn complete(&self) -> bool {
        !self.tools.is_empty()
            && self.entries.len() == self.tools.len()
            && self
                .tools
                .iter()
                .all(|t| self.entries.iter().filter(|e| &e.tool == t).count() == 1)
    }
}

fn sha_file(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Copies every existing target into the state directory with its SHA-256. Any
/// earlier backup is replaced; a failure here stops the update before it starts.
#[cfg(test)]
pub fn backup_entries(
    state_dir: &Path,
    entries: &[(&'static str, PathBuf)],
    from_tag: Option<&str>,
) -> Result<()> {
    backup_entries_for(state_dir, entries, from_tag, Some(("test-attempt", "v2")))
}

/// A backup bound to one request so a later person-approved
/// resolution can prove that the backup belongs to it. Tests take their own
/// locks; the update takes them once for the whole attempt.
#[cfg(test)]
pub fn backup_entries_for(
    state_dir: &Path,
    entries: &[(&'static str, PathBuf)],
    from_tag: Option<&str>,
    binding: Option<(&str, &str)>,
) -> Result<()> {
    let paths: Vec<PathBuf> = entries.iter().map(|(_, p)| p.clone()).collect();
    let locks = selfupdate::bundle::lock_for_restore(&paths)
        .map_err(|e| anyhow!("hedef kilitleri alınamadı: {e}"))?;
    backup_entries_under(state_dir, entries, from_tag, binding, &locks).map(|_| ())
}

/// The backup, taken while the caller holds exactly this target set's locks.
/// Every original is measured under them before it is copied and again after
/// the whole set was copied; the returned list (tool, SHA-256) is what the
/// bundle must find again before it changes anything.
pub(crate) fn backup_entries_under(
    state_dir: &Path,
    entries: &[(&'static str, PathBuf)],
    from_tag: Option<&str>,
    binding: Option<(&str, &str)>,
    locks: &selfupdate::bundle::TargetLocks,
) -> Result<Vec<(String, String)>> {
    // Every target must exist: a missing one cannot be backed up, so it could
    // never be proven unchanged or restored later.
    if let Some((tool, path)) = entries.iter().find(|(_, p)| !p.is_file()) {
        bail!("{tool}: hedef bulunamadı ({})", path.display());
    }
    let paths: Vec<PathBuf> = entries.iter().map(|(_, p)| p.clone()).collect();
    locks
        .covers_exactly(&paths)
        .map_err(|e| anyhow!("hedef kilitleri hedef listesiyle eşleşmiyor: {e}"))?;
    locks.verify().map_err(|e| anyhow!("{e}"))?;
    let dir = state_dir.join(BACKUP_DIR);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let mut saved = Vec::new();
    for (tool, path) in entries {
        let file = format!("{tool}.bak");
        let sha256 = locks.sha256_of(path).map_err(|e| anyhow!("{tool}: {e}"))?;
        std::fs::copy(path, dir.join(&file))
            .with_context(|| format!("{} kopyalanamadı", path.display()))?;
        if sha_file(&dir.join(&file))? != sha256 {
            bail!("{tool}: yedek özeti özgün dosyayla eşleşmiyor");
        }
        saved.push(BackupEntry {
            tool: (*tool).into(),
            path: path.clone(),
            sha256,
            file,
            installed_sha256: None,
        });
    }
    // Still the same bytes and the same pinned set after every copy was made.
    locks.verify().map_err(|e| anyhow!("{e}"))?;
    for e in &saved {
        if locks
            .sha256_of(&e.path)
            .map_err(|err| anyhow!("{}: {err}", e.tool))?
            != e.sha256
        {
            bail!("{}: hedef yedek alınırken değişti", e.tool);
        }
    }
    let originals = saved
        .iter()
        .map(|e| (e.tool.clone(), e.sha256.clone()))
        .collect();
    let backup = Backup {
        from_tag: from_tag.map(str::to_string),
        attempt: binding.map(|(a, _)| a.to_string()),
        tag: binding.map(|(_, t)| t.to_string()),
        tools: entries.iter().map(|(t, _)| (*t).to_string()).collect(),
        entries: saved,
    };
    crate::work::write_atomic(
        &dir.join("backup.json"),
        &serde_json::to_vec_pretty(&backup)?,
    )?;
    Ok(originals)
}

/// After a committed install: remember what every target must be, taken from
/// the bundle's own manifest-verified digests. The disk is never read back
/// here, so a file changed after the swap cannot become the proof for a restore.
/// The backup must be this request's complete one, and must equal the bytes the
/// bundle itself measured under its target locks before the swap.
pub fn record_installed(
    state_dir: &Path,
    request: &Pending,
    installed: &[(String, String)],
    originals: &[(String, String)],
) -> Result<()> {
    let path = state_dir.join(BACKUP_DIR).join("backup.json");
    let mut backup = bound_backup(state_dir, request)
        .ok_or_else(|| anyhow!("yedek kaydı bu isteğe ait değil veya eksik"))?;
    let pick = |list: &[(String, String)], tool: &str| -> Result<String> {
        let sha = list
            .iter()
            .find(|(t, _)| t == tool)
            .map(|(_, sha)| sha.clone())
            .ok_or_else(|| anyhow!("{tool}: rapor özeti eksik"))?;
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("{tool}: rapor özeti geçersiz");
        }
        Ok(sha)
    };
    for e in &mut backup.entries {
        if pick(originals, &e.tool)? != e.sha256 {
            bail!(
                "{}: yedek, kurulumdan hemen önceki dosyayla eşleşmiyor",
                e.tool
            );
        }
        e.installed_sha256 = Some(pick(installed, &e.tool)?);
    }
    crate::work::write_atomic(&path, &serde_json::to_vec_pretty(&backup)?)?;
    Ok(())
}

/// `record_installed`, with the receipt read from the disk itself: while the
/// attempt's own target locks are still held, every target must be exactly the
/// file the bundle reported installing. A mismatch is never recorded, so it
/// cannot become the proof for a later restore (the caller classifies it as
/// unverified and keeps the backup).
pub(crate) fn record_installed_verified(
    state_dir: &Path,
    request: &Pending,
    installed: &[(String, String)],
    originals: &[(String, String)],
    locks: &selfupdate::bundle::TargetLocks,
) -> Result<()> {
    let backup = bound_backup(state_dir, request)
        .ok_or_else(|| anyhow!("yedek kaydı bu isteğe ait değil veya eksik"))?;
    let paths: Vec<PathBuf> = backup.entries.iter().map(|e| e.path.clone()).collect();
    locks
        .covers_exactly(&paths)
        .map_err(|e| anyhow!("hedef kilitleri yedekteki hedeflerle eşleşmiyor: {e}"))?;
    locks.verify().map_err(|e| anyhow!("{e}"))?;
    for e in &backup.entries {
        let reported = installed
            .iter()
            .find(|(tool, _)| tool == &e.tool)
            .map(|(_, sha)| sha.as_str())
            .ok_or_else(|| anyhow!("{}: rapor özeti eksik", e.tool))?;
        let on_disk = locks
            .sha256_of(&e.path)
            .map_err(|err| anyhow!("{}: {err}", e.tool))?;
        if on_disk != reported {
            bail!("{}: diskteki dosya raporlanan kurulan dosya değil", e.tool);
        }
    }
    record_installed(state_dir, request, installed, originals)
}

/// `ted.exe` becomes `ted.exe.failed`: the suffix is appended to the whole file
/// name, so `a.exe` and `a.dll` (or a name with no extension at all) never share
/// one leftover name and nothing is replaced by a different tool's leftover.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    path.with_file_name(name)
}

/// Puts every backed-up file back. Each restore is verified by SHA-256; the
/// failed build is kept next to the target as `*.failed`. It takes the same
/// update lease as an install (desktop, terminal admission, open sessions), refuses
/// while a bundle recovery record exists, and holds the bundle's own target locks.
/// Returns the restored tools, or every problem at once (including where the
/// backup lives).
pub fn restore_backup(state_dir: &Path) -> std::result::Result<Vec<String>, String> {
    let dir = state_dir.join(BACKUP_DIR);
    let backup: Backup = std::fs::read(dir.join("backup.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| format!("yedek kaydı okunamadı ({})", dir.display()))?;
    if !backup.complete() {
        return Err(format!(
            "yedek kaydı eksik; dosyalara dokunulmadı ({})",
            dir.display()
        ));
    }
    let _guard = crate::terminal_host::UpdateGuard::acquire(state_dir)
        .map_err(|e| format!("geri alma ertelendi, dosyalara dokunulmadı: {e}"))?;
    selfupdate::bundle::intent_clear(state_dir).map_err(|e| {
        format!("geri alma ertelendi, çözülmemiş paket kaydı var, dosyalara dokunulmadı: {e}")
    })?;
    let paths: Vec<PathBuf> = backup.entries.iter().map(|e| e.path.clone()).collect();
    let _locks = selfupdate::bundle::lock_for_restore(&paths)
        .map_err(|e| format!("geri alma ertelendi, hedef kilitleri alınamadı: {e}"))?;
    // All-target preflight: nothing is renamed until every target has proven
    // that its backup is intact and that it holds exactly the installed build,
    // the original, or nothing. One mismatch and no target is touched.
    let mut refused = Vec::new();
    if let Err(e) = _locks.verify() {
        refused.push(format!("hedef kilitleri doğrulanamadı: {e}"));
    }
    for e in &backup.entries {
        let check = || -> Result<()> {
            if sha_file(&dir.join(&e.file))? != e.sha256 {
                bail!("yedek dosyası bozulmuş");
            }
            // Missing (proven NotFound), the original or the installed build;
            // a directory, link or unreadable leaf is unknown and blocks all.
            match _locks.leaf_state(&e.path).map_err(|x| anyhow!("{x}"))? {
                selfupdate::bundle::Leaf::Missing => {}
                selfupdate::bundle::Leaf::Regular(current) => {
                    if current != e.sha256 && Some(&current) != e.installed_sha256.as_ref() {
                        bail!("diskteki dosya kurulan sürüm değil; dokunulmadı");
                    }
                }
            }
            Ok(())
        };
        if let Err(error) = check() {
            refused.push(format!("{}: {error:#}", e.tool));
        }
    }
    if !refused.is_empty() {
        return Err(format!(
            "geri alma yapılmadı, hiçbir dosyaya dokunulmadı: {}; yedek klasörü: {}",
            refused.join("; "),
            dir.display()
        ));
    }
    let mut restored = Vec::new();
    let mut problems = Vec::new();
    for e in backup.entries.iter().rev() {
        let source = dir.join(&e.file);
        let step = || -> Result<bool> {
            let current = match _locks.leaf_state(&e.path).map_err(|x| anyhow!("{x}"))? {
                selfupdate::bundle::Leaf::Missing => None,
                selfupdate::bundle::Leaf::Regular(sha) => Some(sha),
            };
            if current.as_deref() == Some(e.sha256.as_str()) {
                return Ok(false); // nothing to undo for this tool
            }
            if current.is_some() && current != e.installed_sha256 {
                bail!("diskteki dosya kurulan sürüm değil; dokunulmadı");
            }
            if current.is_some() {
                let failed = sibling(&e.path, "failed");
                let _ = std::fs::remove_file(&failed);
                std::fs::rename(&e.path, &failed).context("başarısız sürüm kenara alınamadı")?;
            }
            let staged = sibling(&e.path, "restore");
            std::fs::copy(&source, &staged)?;
            std::fs::rename(&staged, &e.path)?;
            if sha_file(&e.path)? != e.sha256 {
                bail!("geri yüklenen dosya doğrulanamadı");
            }
            Ok(true)
        };
        match step() {
            Ok(true) => restored.push(e.tool.clone()),
            Ok(false) => {}
            Err(error) => problems.push(format!("{}: {error:#}", e.tool)),
        }
    }
    if problems.is_empty() {
        Ok(restored)
    } else {
        Err(format!(
            "{}; yedek klasörü: {}",
            problems.join("; "),
            dir.display()
        ))
    }
}

/// Which process the helper started and what it must prove about it.
#[derive(Debug, Clone)]
pub struct Expect {
    pub attempt: String,
    pub tag: String,
}

/// How long the new build is given to start and to prove it stays up.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub settle: Duration,
    pub give_up: Duration,
    pub grace: Duration,
}

/// The new desktop named this exact attempt and release in its ready record,
/// that process is alive, and the desktop lock is really held (a probe error
/// or somebody else's lock without a matching record proves nothing).
fn ready_ok(state_dir: &Path, expect: &Expect, child_pid: u32) -> bool {
    let Some(ready) = std::fs::read(state_dir.join(READY))
        .ok()
        .and_then(|b| serde_json::from_slice::<Ready>(&b).ok())
    else {
        return false;
    };
    ready.pid == child_pid
        && ready.attempt == expect.attempt
        && ready.tag == expect.tag
        && crate::agent_live::probe(ready.pid)
            == crate::agent_live::Probe::Present(ready.process_token)
        && desktop_lock(state_dir) == DesktopLock::Held
}

/// Healthy = the process this attempt started reported itself ready and stayed
/// so for `settle`. A slow machine is fine: while the new process is still
/// running we wait up to `give_up`. A process that is gone without reporting
/// (after a short `grace` for a self-restart), or one that stops being ready
/// again, is a crash.
pub fn wait_healthy(
    state_dir: &Path,
    child: &mut std::process::Child,
    expect: &Expect,
    timing: &Timing,
) -> std::result::Result<(), String> {
    let started = Instant::now();
    let mut exited_at: Option<Instant> = None;
    let pid = child.id();
    while !ready_ok(state_dir, expect, pid) {
        if started.elapsed() > timing.give_up {
            return Err(format!(
                "yeni sürüm {} sn içinde hazır olduğunu bildirmedi",
                timing.give_up.as_secs()
            ));
        }
        if exited_at.is_none() && matches!(child.try_wait(), Ok(Some(_))) {
            exited_at = Some(Instant::now());
        }
        if exited_at.is_some_and(|t| t.elapsed() > timing.grace) {
            return Err("yeni sürüm açılır açılmaz kapandı".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let up = Instant::now();
    while up.elapsed() < timing.settle {
        if !ready_ok(state_dir, expect, pid) {
            return Err("yeni sürüm açılır açılmaz kapandı".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

/// The bound backup of this attempt, exactly as the pending request names it.
fn installed_backup(state_dir: &Path, done: &ApplyStatus) -> std::result::Result<Backup, String> {
    let request = pending(state_dir).ok_or("bekleyen istek yok")?;
    if Some(request.requested_at.as_str()) != done.attempt.as_deref() {
        return Err("bekleyen istek bu denemeye ait değil".into());
    }
    bound_backup(state_dir, &request).ok_or_else(|| "yedek bu denemeye bağlı değil".into())
}

/// Every target is exactly the installed build the receipt recorded, measured
/// under the held locks.
fn check_installed(
    locks: &selfupdate::bundle::TargetLocks,
    backup: &Backup,
) -> std::result::Result<(), String> {
    let paths: Vec<PathBuf> = backup.entries.iter().map(|e| e.path.clone()).collect();
    locks.covers_exactly(&paths).map_err(|e| e.to_string())?;
    locks.verify().map_err(|e| e.to_string())?;
    for e in &backup.entries {
        let want = e
            .installed_sha256
            .as_ref()
            .ok_or_else(|| format!("{}: kurulan sürüm kaydı yok", e.tool))?;
        match locks.leaf_state(&e.path) {
            Ok(selfupdate::bundle::Leaf::Regular(sha)) if &sha == want => {}
            _ => {
                return Err(format!(
                    "{}: diskteki dosya kaydedilen kurulum değil",
                    e.tool
                ));
            }
        }
    }
    Ok(())
}

/// Takes the target locks and proves the installed set; the caller keeps them
/// until its final decision.
fn hold_installed_set(
    state_dir: &Path,
    done: &ApplyStatus,
) -> std::result::Result<selfupdate::bundle::TargetLocks, String> {
    let backup = installed_backup(state_dir, done)?;
    let paths: Vec<PathBuf> = backup.entries.iter().map(|e| e.path.clone()).collect();
    let locks = selfupdate::bundle::lock_for_restore(&paths)
        .map_err(|e| format!("hedef kilitleri alınamadı: {e}"))?;
    check_installed(&locks, &backup)?;
    Ok(locks)
}

/// Nothing is restored, reopened or finalized: request and backup stay for a
/// person. `started` says whether the new build was already opened (and left
/// running); no lifecycle continuity across the lock release is claimed.
fn hold_unproven(state_dir: &Path, done: &ApplyStatus, why: &str, started: bool) -> ApplyStatus {
    let tail = if started {
        "yeni sürüm açıldı ve çalışıyor olabilir, kapatılmadı; doğrulanmadı, istek ve yedek korundu, geri alma yapılmadı"
    } else {
        "doğrulanmadı, yedek korundu, geri alma ve yeniden açma yapılmadı"
    };
    write_result_for(
        state_dir,
        "unverified",
        &done.tag,
        Some(format!(
            "Kurulan dosyalar kayıtla eşleşmiyor ({why}); {tail}"
        )),
        done.attempt.clone(),
    )
    .0
}

/// After a successful install (`done` is exactly what `run_pending` returned):
/// open the new build and make sure it is the process this attempt started and
/// that it stays up. Otherwise restore the previous files once and open those.
/// Never loops: a failed restore is reported with the request kept, and TED is
/// not reopened again. Nothing is reopened, and nothing is cleared, unless the
/// request on disk is still exactly the attempt this result belongs to.
///
/// The target locks are re-taken before the new build starts and held through
/// the health check up to the final decision (the pending request is cleared
/// while they are still held). They are taken without the product guard and
/// nothing asks for the guard while they are held; before a restore they are
/// released, so the restore takes guard first and targets second as always.
pub fn reopen_verified(
    state_dir: &Path,
    target_exe: &Path,
    config: &Path,
    cwd: &Path,
    done: &ApplyStatus,
    timing: Timing,
) -> ApplyStatus {
    let tag = done.tag.as_str();
    let exact = done.state == "done"
        && done.attempt.is_some()
        && pending(state_dir).is_some_and(|p| {
            Some(p.requested_at.as_str()) == done.attempt.as_deref() && p.release.tag == done.tag
        });
    if !exact {
        return write_result_for(
            state_dir,
            "unverified",
            tag,
            Some(
                "Kurulum sonucu bekleyen istekle eşleşmiyor; yedek korundu, Hangar yeniden açılmadı"
                    .into(),
            ),
            done.attempt.clone(),
        )
        .0;
    }
    // The install was fenced, but `done` is written after the locks were let
    // go. Before the new build starts, the disk must still be the exact
    // installed set the receipt recorded.
    let held = match hold_installed_set(state_dir, done) {
        Ok(held) => held,
        Err(problem) => {
            return hold_unproven(
                state_dir,
                done,
                &format!("başlatmadan önce: {problem}"),
                false,
            );
        }
    };
    let expect = Expect {
        attempt: done.attempt.clone().unwrap_or_default(),
        tag: tag.to_string(),
    };
    let health = reopen(target_exe, config, cwd, Some(&expect.attempt))
        .map_err(|e| format!("yeni sürüm başlatılamadı: {e:#}"))
        .and_then(|mut child| {
            let health = wait_healthy(state_dir, &mut child, &expect, &timing);
            if health.is_err() {
                // Never leave the failed build running beside the restored one.
                let _ = child.kill();
                let _ = child.wait();
            }
            health
        });
    let Err(reason) = health else {
        // Final fenced decision, still under the same locks: the set must be
        // the recorded install and the request must go away, or `done` is not
        // final. The running desktop is never killed here.
        let proven =
            installed_backup(state_dir, done).and_then(|backup| check_installed(&held, &backup));
        if let Err(problem) = proven {
            return hold_unproven(
                state_dir,
                done,
                &format!("yeni sürüm açıldıktan sonra: {problem}"),
                true,
            );
        }
        match std::fs::remove_file(state_dir.join(PENDING)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return write_result_for(
                    state_dir,
                    "unverified",
                    tag,
                    Some(format!(
                        "Yeni sürüm açıldı ve sağlıklı ama bekleyen istek silinemedi ({e}); istek ve yedek korundu, kurulum tamamlandı sayılmadı"
                    )),
                    done.attempt.clone(),
                )
                .0;
            }
        }
        return done.clone();
    };
    // A failed health check leads to a restore, which takes the product guard
    // first and the targets second: let these go before it starts.
    drop(held);
    match restore_backup(state_dir) {
        Ok(restored) => {
            // The recorded review describes the build that was just undone.
            let _ = std::fs::remove_file(state_dir.join(update::STATUS_FILE));
            let reopened = reopen(target_exe, config, cwd, None).map(|_| ());
            let mut detail = format!(
                "Yeni sürüm ({tag}) çalışmadı: {reason}. Önceki dosyalar geri yüklendi ({}).",
                restored.join(", ")
            );
            if let Err(e) = reopened {
                detail.push_str(&format!(" Önceki sürüm de açılamadı: {e:#}"));
            }
            let (status, persisted) =
                write_result_for(state_dir, "rolled_back", tag, Some(detail), None);
            if persisted {
                let _ = std::fs::remove_file(state_dir.join(PENDING));
            }
            status
        }
        // The request and the backup stay: a person decides what happens next.
        Err(problem) => {
            write_result_for(
                state_dir,
                "rollback_failed",
                tag,
                Some(format!(
                    "Yeni sürüm ({tag}) çalışmadı: {reason}. Geri alma BAŞARISIZ: {problem}. Hangar yeniden açılmadı; yedekten elle geri yükleyin."
                )),
                done.attempt.clone(),
            )
            .0
        }
    }
}

/// Opens the state folder that holds the prepared download in the file manager.
pub fn open_state_folder(state_dir: &Path) -> Result<()> {
    if !state_dir.is_dir() {
        bail!("Klasör bulunamadı");
    }
    #[cfg(windows)]
    let result = crate::background_process::command("explorer")
        .arg(state_dir)
        .spawn();
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("/usr/bin/open")
        .arg(state_dir)
        .spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = std::process::Command::new("xdg-open")
        .arg(state_dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    result.map(|_| ()).context("Klasör açılamadı")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> ExpectedRelease {
        ExpectedRelease {
            tag: "v2".into(),
            manifest_sha256: "a".repeat(64),
            source_id: "b".repeat(64),
            target_digest: "c".repeat(64),
        }
    }

    /// What the bundle would report for a committed install (tests read the disk).
    fn record_from_disk(state: &Path, entries: &[(&'static str, PathBuf)]) -> Result<()> {
        let digests = entries
            .iter()
            .map(|(tool, path)| Ok(((*tool).to_string(), sha_file(path)?)))
            .collect::<Result<Vec<_>>>()?;
        record_installed(state, &test_request(), &digests, &originals_of(state))
    }

    /// The request `backup_entries` binds its backups to in tests.
    fn test_request() -> Pending {
        Pending {
            release: release(),
            requested_at: "test-attempt".into(),
        }
    }

    /// What the bundle would report as the pre-swap digests: the backup's own.
    fn originals_of(state: &Path) -> Vec<(String, String)> {
        let backup: Backup = serde_json::from_slice(
            &std::fs::read(state.join(BACKUP_DIR).join("backup.json")).unwrap(),
        )
        .unwrap();
        backup
            .entries
            .into_iter()
            .map(|e| (e.tool, e.sha256))
            .collect()
    }

    /// A `done` result for the request on disk, as the helper would return it.
    fn done_for(state: &Path, tag: &str) -> ApplyStatus {
        write_result(state, "done", tag, None).0
    }

    fn checked_state() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let r = release();
        std::fs::write(
            dir.path().join(update::STATUS_FILE),
            serde_json::json!({
                "installed_version":"v1","installed_tag":"v1","latest":r.tag,
                "manifest_sha256":r.manifest_sha256,"source_id":r.source_id,
                "target_digest":r.target_digest,"state":"available","detail":null,
                "notes_url":null,"checked_at":null,"tools":[]
            })
            .to_string(),
        )
        .unwrap();
        dir
    }

    #[test]
    fn a_release_that_was_not_the_checked_one_is_refused() {
        let dir = checked_state();
        let mut other = release();
        other.tag = "v3".into();
        assert!(request(dir.path(), &other, &[]).is_err());
        assert!(pending(dir.path()).is_none());
    }

    #[test]
    fn running_work_defers_the_request_without_recording_anything() {
        let dir = checked_state();
        let err = request(dir.path(), &release(), &["analysis".to_string()]).unwrap_err();
        assert!(err.starts_with("ertelendi"), "{err}");
        assert!(pending(dir.path()).is_none());
        assert!(last_result(dir.path()).is_none());
    }

    #[test]
    fn a_second_request_waits_for_the_first() {
        let dir = checked_state();
        crate::work::write_atomic(
            &dir.path().join(PENDING),
            &serde_json::to_vec(&Pending {
                release: release(),
                requested_at: now(),
            })
            .unwrap(),
        )
        .unwrap();
        assert!(gate(dir.path(), &[]).is_err());
    }

    #[test]
    fn helper_reports_a_desktop_that_never_closes_and_installs_nothing() {
        let dir = checked_state();
        let config = crate::config::TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        write_pending(dir.path(), &now());
        let _desktop = crate::file_lock::FileLock::try_acquire_desktop(dir.path())
            .unwrap()
            .unwrap();
        let status = run_pending(&config, dir.path(), Duration::from_millis(600)).unwrap();
        assert_eq!(status.state, "failed");
        assert!(status.detail.unwrap().contains("kapanmadı"));
        assert!(
            pending(dir.path()).is_none(),
            "a stale request must not linger"
        );
        assert_eq!(last_result(dir.path()).unwrap().state, "failed");
    }

    #[test]
    fn delayed_helper_cannot_claim_replacement_request_or_write_marker() {
        let dir = checked_state();
        let config = crate::config::TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        write_pending(dir.path(), "attempt-b");
        write_result(dir.path(), "waiting", "v2", None);
        let before = std::fs::read(dir.path().join(PENDING)).unwrap();
        let result = std::fs::read(dir.path().join(RESULT)).unwrap();
        assert!(mark_helper_started_for(dir.path(), "attempt-a").is_err());
        assert!(run_pending_for(&config, dir.path(), Duration::ZERO, "attempt-a").is_err());
        assert!(!dir.path().join(HELPER_STARTED).exists());
        assert_eq!(std::fs::read(dir.path().join(PENDING)).unwrap(), before);
        assert_eq!(std::fs::read(dir.path().join(RESULT)).unwrap(), result);
        assert!(!dir.path().join(BACKUP_DIR).exists());
    }

    #[test]
    fn native_editor_proof_is_required_and_must_match_attempt() {
        for foreign in [None, Some("attempt-a")] {
            let dir = checked_state();
            let config =
                crate::config::TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
            write_pending(dir.path(), "attempt-b");
            write_result(dir.path(), "waiting", "v2", None);
            if let Some(foreign) = foreign {
                std::fs::write(dir.path().join(EDITOR_APPROVED), foreign).unwrap();
            }
            let result = run_pending_for(&config, dir.path(), Duration::ZERO, "attempt-b").unwrap();
            assert_eq!(result.state, "failed");
            assert!(result.detail.unwrap().contains("düzenleyici onayı yok"));
            assert!(!dir.path().join(BACKUP_DIR).exists());
        }
    }

    #[test]
    fn helper_without_a_request_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let config = crate::config::TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        assert!(run_pending(&config, dir.path(), Duration::from_millis(10)).is_err());
    }

    fn two_tools(dir: &Path) -> Vec<(&'static str, PathBuf)> {
        let ted = dir.join("ted.exe");
        let radar = dir.join("radar.exe");
        std::fs::write(&ted, b"ted-v1").unwrap();
        std::fs::write(&radar, b"radar-v1").unwrap();
        vec![("ted", ted), ("radar", radar)]
    }

    #[test]
    fn a_backed_up_release_is_restored_byte_for_byte() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        std::fs::write(&tools[0].1, b"ted-v2-broken").unwrap();
        std::fs::write(&tools[1].1, b"radar-v2").unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        let restored = restore_backup(state.path()).unwrap();
        assert_eq!(restored.len(), 2);
        assert_eq!(std::fs::read(&tools[0].1).unwrap(), b"ted-v1");
        assert_eq!(std::fs::read(&tools[1].1).unwrap(), b"radar-v1");
        assert_eq!(
            std::fs::read(bin.path().join("ted.exe.failed")).unwrap(),
            b"ted-v2-broken",
            "the failed build is kept for inspection"
        );
    }

    #[test]
    fn a_corrupt_backup_is_never_restored_and_says_where_it_is() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, None).unwrap();
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        std::fs::write(state.path().join(BACKUP_DIR).join("ted.bak"), b"tampered").unwrap();
        let error = restore_backup(state.path()).unwrap_err();
        assert!(
            error.contains("bozulmuş") && error.contains(BACKUP_DIR),
            "{error}"
        );
        assert_eq!(
            std::fs::read(&tools[0].1).unwrap(),
            b"ted-v2",
            "nothing half-restored"
        );
        assert!(restore_backup(tempfile::tempdir().unwrap().path()).is_err());
    }

    fn write_pending(state: &Path, requested_at: &str) {
        crate::work::write_atomic(
            &state.join(PENDING),
            &serde_json::to_vec(&Pending {
                release: release(),
                requested_at: requested_at.into(),
            })
            .unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn an_unresolved_bundle_is_partial_not_failed_and_keeps_its_record() {
        let dir = checked_state();
        std::fs::write(
            dir.path().join(update::STATUS_FILE),
            serde_json::json!({
                "installed_version":"v1","installed_tag":"v1","latest":"v2",
                "state":"partial","detail":"bundle_partial: kurtarma kaydı var","tools":[]
            })
            .to_string(),
        )
        .unwrap();
        let before = std::fs::read(dir.path().join(update::STATUS_FILE)).unwrap();
        write_pending(dir.path(), &now());
        let config = crate::config::TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        let status = run_pending(&config, dir.path(), Duration::from_millis(200)).unwrap();
        assert_eq!(status.state, "partial", "{status:?}");
        assert_eq!(
            std::fs::read(dir.path().join(update::STATUS_FILE)).unwrap(),
            before
        );
    }

    #[test]
    fn the_request_stays_pending_until_the_health_check_is_over() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        write_pending(state.path(), "test-attempt");
        write_result(state.path(), "done", "v2", None);
        assert!(pending(state.path()).is_some());
        let _ = reopen_verified(
            state.path(),
            &tools[0].1,
            Path::new("ted.toml"),
            Path::new("."),
            &done_for(state.path(), "v2"),
            Timing {
                settle: Duration::from_millis(100),
                give_up: Duration::from_millis(300),
                grace: Duration::from_millis(100),
            },
        );
        assert!(
            pending(state.path()).is_none(),
            "cleared only after the outcome"
        );
    }

    const LONG_AGO: &str = "2020-01-01T00:00:00+00:00";

    #[test]
    fn a_request_is_not_dropped_by_age_alone() {
        let dir = checked_state();
        write_pending(dir.path(), LONG_AGO);
        write_result(dir.path(), "waiting", "v2", None);
        // Old, but a live helper still owns it.
        let owner = crate::file_lock::FileLock::try_acquire_update_helper(dir.path())
            .unwrap()
            .unwrap();
        assert!(gate(dir.path(), &[]).is_err());
        assert!(pending(dir.path()).is_some());
        drop(owner);
        // A brand-new request has not had time to start its helper yet.
        write_pending(dir.path(), &now());
        assert!(gate(dir.path(), &[]).is_err());
        assert!(pending(dir.path()).is_some());
    }

    #[test]
    fn a_dead_helper_that_never_started_installing_is_cleared() {
        let dir = checked_state();
        write_pending(dir.path(), LONG_AGO);
        write_result(dir.path(), "waiting", "v2", None);
        assert!(gate(dir.path(), &[]).is_ok());
        assert!(pending(dir.path()).is_none());
    }

    #[test]
    fn a_dead_helper_mid_install_keeps_the_request_and_the_backup_untouched() {
        let dir = checked_state();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(dir.path(), &tools, Some("v1")).unwrap();
        let backup_before = std::fs::read(dir.path().join(BACKUP_DIR).join("backup.json")).unwrap();
        mark_helper_started(dir.path()).unwrap();
        for state in ["applying", "done", "unverified", "rollback_failed"] {
            write_pending(dir.path(), LONG_AGO);
            write_result(dir.path(), state, "v2", None);
            let reason = gate(dir.path(), &[]).unwrap_err();
            assert!(
                reason.contains("doğrulanamıyor") && reason.contains(BACKUP_DIR),
                "{reason}"
            );
            assert!(pending(dir.path()).is_some(), "{state}: request kept");
        }
        assert_eq!(
            std::fs::read(dir.path().join(BACKUP_DIR).join("backup.json")).unwrap(),
            backup_before,
            "the recovery data is never touched by the check"
        );
    }

    #[test]
    fn the_user_can_close_a_stuck_record_only_on_a_fully_consistent_disk() {
        let dir = checked_state();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries_for(dir.path(), &tools, Some("v1"), Some((LONG_AGO, "v2"))).unwrap();
        mark_helper_started(dir.path()).unwrap();
        write_pending(dir.path(), LONG_AGO);
        write_result(dir.path(), "applying", "v2", None);
        assert!(stuck(dir.path()));
        // Disk equals the previous release: nothing was installed.
        let backup = std::fs::read(dir.path().join(BACKUP_DIR).join("backup.json")).unwrap();
        assert!(
            resolve_stuck(dir.path())
                .unwrap()
                .contains("önceki sürümle aynı")
        );
        assert!(pending(dir.path()).is_none());
        assert_eq!(last_result(dir.path()).unwrap().state, "failed");
        // Mixed disk: one tool installed, one not. Stays blocked, nothing written.
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        let mut b: Backup = serde_json::from_slice(&backup).unwrap();
        b.entries[0].installed_sha256 = Some(sha_file(&tools[0].1).unwrap());
        b.entries[1].installed_sha256 = Some("f".repeat(64));
        crate::work::write_atomic(
            &dir.path().join(BACKUP_DIR).join("backup.json"),
            &serde_json::to_vec(&b).unwrap(),
        )
        .unwrap();
        write_pending(dir.path(), LONG_AGO);
        write_result(dir.path(), "done", "v2", None);
        let err = resolve_stuck(dir.path()).unwrap_err();
        assert!(
            err.contains("kayıt kapatılmadı") && err.contains(BACKUP_DIR),
            "{err}"
        );
        assert!(pending(dir.path()).is_some());
        // Everything equals what the install left: accepted as done.
        b.entries[1].installed_sha256 = Some(sha_file(&tools[1].1).unwrap());
        b.entries[1].sha256 = "e".repeat(64);
        crate::work::write_atomic(
            &dir.path().join(BACKUP_DIR).join("backup.json"),
            &serde_json::to_vec(&b).unwrap(),
        )
        .unwrap();
        assert!(
            resolve_stuck(dir.path())
                .unwrap()
                .contains("kurulan sürümle aynı")
        );
        assert_eq!(last_result(dir.path()).unwrap().state, "done");
        assert!(!stuck(dir.path()), "nothing left to resolve");
        assert!(resolve_stuck(dir.path()).is_err());
    }

    #[test]
    fn a_live_helper_is_never_resolved_from_under_it() {
        let dir = checked_state();
        mark_helper_started(dir.path()).unwrap();
        write_pending(dir.path(), LONG_AGO);
        write_result(dir.path(), "applying", "v2", None);
        let _owner = crate::file_lock::FileLock::try_acquire_update_helper(dir.path())
            .unwrap()
            .unwrap();
        assert!(!stuck(dir.path()));
        assert!(resolve_stuck(dir.path()).is_err());
        assert!(pending(dir.path()).is_some());
    }

    #[test]
    fn a_helper_that_started_and_died_is_seen_as_gone_even_for_a_fresh_request() {
        let dir = checked_state();
        write_pending(dir.path(), &now());
        write_result(dir.path(), "applying", "v2", None);
        // Just requested and never started: still given time to launch.
        assert!(!stuck(dir.path()));
        // It took its lease (marker) and then died: unknown outcome right away.
        mark_helper_started(dir.path()).unwrap();
        assert!(stuck(dir.path()));
        // A new request forgets the old marker.
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(dir.path(), &tools, None).unwrap();
        std::fs::remove_file(dir.path().join(PENDING)).unwrap();
        assert!(request(dir.path(), &release(), &[]).is_ok());
        assert!(!dir.path().join(HELPER_STARTED).exists());
    }

    #[test]
    fn resolving_says_why_it_refuses() {
        let dir = checked_state();
        write_pending(dir.path(), &now());
        write_result(dir.path(), "applying", "v2", None);
        assert!(
            resolve_stuck(dir.path())
                .unwrap_err()
                .contains("başlatılıyor")
        );
        let _owner = crate::file_lock::FileLock::try_acquire_update_helper(dir.path())
            .unwrap()
            .unwrap();
        assert!(
            resolve_stuck(dir.path())
                .unwrap_err()
                .contains("hâlâ çalışıyor")
        );
    }

    #[test]
    fn restore_keeps_the_install_lease_and_the_exact_target_identity() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        // A desktop (or another updater) holds the lease: nothing is touched.
        let lease = crate::file_lock::FileLock::try_acquire_desktop(state.path())
            .unwrap()
            .unwrap();
        let refused = restore_backup(state.path()).unwrap_err();
        assert!(refused.contains("dokunulmadı"), "{refused}");
        assert_eq!(std::fs::read(&tools[0].1).unwrap(), b"ted-v2");
        drop(lease);
        // A file that is neither the backup nor what the install left is never overwritten.
        std::fs::write(&tools[0].1, b"someone-elses-ted").unwrap();
        let foreign = restore_backup(state.path()).unwrap_err();
        assert!(foreign.contains("kurulan sürüm değil"), "{foreign}");
        assert_eq!(std::fs::read(&tools[0].1).unwrap(), b"someone-elses-ted");
    }

    fn exp() -> Expect {
        Expect {
            attempt: "attempt-1".into(),
            tag: "v2".into(),
        }
    }

    #[cfg(unix)]
    fn timing(settle: u64, give_up: u64, grace: u64) -> Timing {
        Timing {
            settle: Duration::from_millis(settle),
            give_up: Duration::from_millis(give_up),
            grace: Duration::from_millis(grace),
        }
    }

    /// What a really started new desktop writes once its window is up.
    fn write_ready(state: &Path, pid: u32, attempt: &str, tag: &str) {
        let crate::agent_live::Probe::Present(process_token) = crate::agent_live::probe(pid) else {
            // A process that is gone: a record with a token nobody can match.
            return write_ready_token(state, pid, 0, attempt, tag);
        };
        write_ready_token(state, pid, process_token, attempt, tag);
    }

    fn write_ready_token(state: &Path, pid: u32, process_token: u64, attempt: &str, tag: &str) {
        std::fs::write(
            state.join(READY),
            serde_json::to_vec(&Ready {
                pid,
                process_token,
                attempt: attempt.into(),
                tag: tag.into(),
            })
            .unwrap(),
        )
        .unwrap();
    }

    #[cfg(unix)]
    fn sleeper() -> std::process::Child {
        std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_process_that_exits_without_a_lock_is_rolled_back_without_waiting_for_the_limit() {
        let state = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let started = Instant::now();
        let result = wait_healthy(state.path(), &mut child, &exp(), &timing(300, 60_000, 400));
        assert!(result.unwrap_err().contains("açılır açılmaz kapandı"));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "must not wait for give_up"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_but_running_start_is_healthy_and_a_stuck_one_times_out() {
        let state = tempfile::tempdir().unwrap();
        let path = state.path().to_path_buf();
        let mut slow = sleeper();
        let slow_pid = slow.id();
        let opener = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            let lock = crate::file_lock::FileLock::try_acquire_desktop(&path)
                .unwrap()
                .unwrap();
            write_ready(&path, slow_pid, "attempt-1", "v2");
            std::thread::sleep(Duration::from_secs(3));
            drop(lock);
        });
        let result = wait_healthy(state.path(), &mut slow, &exp(), &timing(500, 10_000, 300));
        assert!(result.is_ok(), "{result:?}");
        let _ = slow.kill();
        opener.join().unwrap();
        let mut stuck = sleeper();
        let timeout = wait_healthy(state.path(), &mut stuck, &exp(), &timing(300, 700, 300));
        assert!(timeout.unwrap_err().contains("bildirmedi"));
        let _ = stuck.kill();
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_that_drops_again_is_a_crash() {
        let state = tempfile::tempdir().unwrap();
        let mut child = sleeper();
        let lock = crate::file_lock::FileLock::try_acquire_desktop(state.path())
            .unwrap()
            .unwrap();
        write_ready(state.path(), child.id(), "attempt-1", "v2");
        let dropper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            drop(lock);
        });
        let result = wait_healthy(state.path(), &mut child, &exp(), &timing(3000, 1000, 300));
        dropper.join().unwrap();
        let _ = child.kill();
        assert!(result.unwrap_err().contains("kapandı"));
    }

    #[cfg(unix)]
    #[test]
    fn a_stuck_new_process_is_killed_before_the_old_build_opens() {
        use std::os::unix::fs::PermissionsExt;
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let ted = bin.path().join("ted");
        let pidfile = bin.path().join("pid");
        let script = |body: &str| {
            std::fs::write(&ted, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&ted, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        script("exit 0"); // the previous build
        backup_entries(state.path(), &[("ted", ted.clone())], Some("v1")).unwrap();
        script(&format!("echo $$ > {}; exec sleep 30", pidfile.display())); // new build: runs, never takes the lock
        record_from_disk(state.path(), &[("ted", ted.clone())]).unwrap();
        write_pending(state.path(), "test-attempt");
        write_result(state.path(), "applying", "v2", None);
        let status = reopen_verified(
            state.path(),
            &ted,
            Path::new("ted.toml"),
            Path::new("."),
            &done_for(state.path(), "v2"),
            Timing {
                settle: Duration::from_millis(200),
                give_up: Duration::from_millis(1500),
                grace: Duration::from_millis(300),
            },
        );
        assert_eq!(status.state, "rolled_back", "{status:?}");
        assert!(status.detail.unwrap().contains("bildirmedi"));
        let pid = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .to_string();
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid])
            .status()
            .unwrap()
            .success();
        assert!(!alive, "the stuck new process must be gone");
        assert!(std::fs::read_to_string(&ted).unwrap().contains("exit 0"));
    }

    #[test]
    fn an_unstartable_new_build_is_rolled_back_once_and_the_reason_is_recorded() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        std::fs::write(&tools[0].1, b"ted-v2-does-not-start").unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        write_result(state.path(), "applying", "v2", None);
        write_pending(state.path(), "test-attempt");
        // The "new build" cannot be executed at all, so it never takes the lock.
        let status = reopen_verified(
            state.path(),
            &tools[0].1,
            Path::new("ted.toml"),
            Path::new("."),
            &done_for(state.path(), "v2"),
            Timing {
                settle: Duration::from_millis(200),
                give_up: Duration::from_millis(500),
                grace: Duration::from_millis(200),
            },
        );
        assert_eq!(status.state, "rolled_back", "{status:?}");
        assert!(status.detail.unwrap().contains("geri yüklendi"));
        assert_eq!(std::fs::read(&tools[0].1).unwrap(), b"ted-v1");
    }

    #[test]
    fn a_failed_restore_is_reported_and_does_not_reopen() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        std::fs::remove_file(state.path().join(BACKUP_DIR).join("ted.bak")).unwrap();
        write_pending(state.path(), "test-attempt");
        write_result(state.path(), "applying", "v2", None);
        let status = reopen_verified(
            state.path(),
            &tools[0].1,
            Path::new("ted.toml"),
            Path::new("."),
            &done_for(state.path(), "v2"),
            Timing {
                settle: Duration::from_millis(200),
                give_up: Duration::from_millis(400),
                grace: Duration::from_millis(200),
            },
        );
        assert_eq!(status.state, "rollback_failed");
        assert!(status.detail.unwrap().contains("elle geri yükleyin"));
        assert!(
            pending(state.path()).is_some(),
            "the request and the backup stay for a person"
        );
        assert_eq!(
            std::fs::read(&tools[0].1).unwrap(),
            b"ted-v2",
            "nothing half-restored"
        );
    }

    #[test]
    fn a_restore_waits_for_a_target_lock_held_by_another_updater() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        let held = selfupdate::bundle::lock_for_restore(&[tools[0].1.clone()]).unwrap();
        let refused = restore_backup(state.path()).unwrap_err();
        assert!(
            refused.contains("dokunulmadı") || refused.contains("kilit"),
            "{refused}"
        );
        assert_eq!(std::fs::read(&tools[0].1).unwrap(), b"ted-v2");
        drop(held);
        assert!(restore_backup(state.path()).is_ok());
    }

    #[test]
    fn a_failure_is_only_no_change_when_the_disk_proves_it() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        // No backup at all: cannot prove anything.
        assert!(matches!(
            after_failure(state.path(), "x".into(), &test_request()),
            Attempt::Unverified(_)
        ));
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        assert!(matches!(
            after_failure(state.path(), "x".into(), &test_request()),
            Attempt::NoChange(_)
        ));
        std::fs::write(&tools[1].1, b"radar-v2").unwrap();
        assert!(matches!(
            after_failure(state.path(), "x".into(), &test_request()),
            Attempt::Unverified(_)
        ));
        assert!(matches!(
            after_failure(
                state.path(),
                "bundle_partial: kayıt".into(),
                &test_request()
            ),
            Attempt::Partial(_)
        ));
    }

    #[test]
    fn an_unrecorded_install_keeps_the_request_and_the_backup() {
        let dir = checked_state();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(dir.path(), &tools, Some("v1")).unwrap();
        std::fs::remove_file(&tools[1].1).unwrap();
        assert!(record_from_disk(dir.path(), &tools).is_err());
        // An unverified outcome is recorded as such and is never cleared.
        write_pending(dir.path(), &now());
        write_result(dir.path(), "unverified", "v2", Some("x".into()));
        mark_helper_started(dir.path()).unwrap();
        assert!(gate(dir.path(), &[]).is_err());
        assert!(pending(dir.path()).is_some());
        assert!(dir.path().join(BACKUP_DIR).join("backup.json").exists());
    }

    #[test]
    fn a_missing_foreign_or_corrupt_result_is_unknown_never_dead() {
        let dir = checked_state();
        mark_helper_started(dir.path()).unwrap();
        write_pending(dir.path(), LONG_AGO);
        // Missing.
        assert!(stuck(dir.path()));
        // Corrupt.
        std::fs::write(dir.path().join(RESULT), b"{not json").unwrap();
        assert!(stuck(dir.path()));
        // A result for another request, even the same release.
        write_result_for(dir.path(), "waiting", "v2", None, Some("other".into()));
        assert!(stuck(dir.path()));
        assert!(gate(dir.path(), &[]).is_err());
        assert!(pending(dir.path()).is_some());
        // The exact request's own "waiting" proves nothing was installed.
        write_result(dir.path(), "waiting", "v2", None);
        assert!(gate(dir.path(), &[]).is_ok());
    }

    #[test]
    fn a_vetoed_exit_cancels_the_request_and_the_helper_touches_nothing() {
        let dir = checked_state();
        write_pending(dir.path(), &now());
        write_result(dir.path(), "waiting", "v2", None);
        veto_exit(dir.path(), 2);
        assert!(pending(dir.path()).is_none());
        let result = last_result(dir.path()).unwrap();
        assert_eq!(result.state, "failed");
        assert!(result.detail.unwrap().contains("2 açık terminal"));
        // A helper that was already waiting for the desktop gives up on its own.
        write_pending(dir.path(), &now());
        write_result(dir.path(), "waiting", "v2", None);
        let _desktop = crate::file_lock::FileLock::try_acquire_desktop(dir.path())
            .unwrap()
            .unwrap();
        let path = dir.path().to_path_buf();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            veto_exit(&path, 1);
        });
        let config = crate::config::TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        let status = run_pending(&config, dir.path(), Duration::from_secs(20)).unwrap();
        canceller.join().unwrap();
        assert_eq!(status.state, "failed");
        assert!(
            !dir.path().join(BACKUP_DIR).exists(),
            "nothing was backed up or installed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn only_the_new_process_that_named_this_attempt_is_healthy() {
        let state = tempfile::tempdir().unwrap();
        // Someone else's desktop holds the lock; our child never reports.
        let _other = crate::file_lock::FileLock::try_acquire_desktop(state.path())
            .unwrap()
            .unwrap();
        let mut child = sleeper();
        let r = wait_healthy(state.path(), &mut child, &exp(), &timing(200, 800, 300));
        assert!(r.unwrap_err().contains("bildirmedi"));
        // A live process that is NOT the one we launched (here: this test
        // process) cannot vouch for it, whatever attempt it names.
        write_ready(state.path(), std::process::id(), "attempt-1", "v2");
        assert!(wait_healthy(state.path(), &mut child, &exp(), &timing(200, 800, 300)).is_err());
        // Another attempt or release from the right process does not count.
        write_ready(state.path(), child.id(), "other-attempt", "v2");
        assert!(wait_healthy(state.path(), &mut child, &exp(), &timing(200, 800, 300)).is_err());
        write_ready(state.path(), child.id(), "attempt-1", "v9");
        assert!(wait_healthy(state.path(), &mut child, &exp(), &timing(200, 800, 300)).is_err());
        // A forged or recycled process identity does not count either.
        write_ready_token(state.path(), child.id(), 1, "attempt-1", "v2");
        assert!(wait_healthy(state.path(), &mut child, &exp(), &timing(200, 800, 300)).is_err());
        // The right record from the launched process, lock held: healthy.
        write_ready(state.path(), child.id(), "attempt-1", "v2");
        assert!(wait_healthy(state.path(), &mut child, &exp(), &timing(200, 2000, 300)).is_ok());
        let _ = child.kill();
    }

    /// Runs on every platform, so the Windows process probe is covered too.
    #[test]
    fn the_ready_record_binds_pid_and_process_identity() {
        let state = tempfile::tempdir().unwrap();
        let me = std::process::id();
        let _lock = crate::file_lock::FileLock::try_acquire_desktop(state.path())
            .unwrap()
            .unwrap();
        assert!(!ready_ok(state.path(), &exp(), me), "no record yet");
        write_ready(state.path(), me, "attempt-1", "v2");
        assert!(ready_ok(state.path(), &exp(), me));
        assert!(
            !ready_ok(state.path(), &exp(), me.wrapping_add(1)),
            "other pid"
        );
        write_ready_token(state.path(), me, 1, "attempt-1", "v2");
        assert!(!ready_ok(state.path(), &exp(), me), "wrong identity");
        write_ready(state.path(), me, "attempt-2", "v2");
        assert!(!ready_ok(state.path(), &exp(), me), "other attempt");
    }

    #[test]
    fn a_desktop_only_reports_ready_when_an_update_started_it() {
        let state = tempfile::tempdir().unwrap();
        write_desktop_ready(state.path());
        assert!(!state.path().join(READY).exists());
    }

    #[test]
    fn an_exit_marker_only_closes_the_desktop_for_the_attempt_it_names() {
        let dir = checked_state();
        assert_eq!(take_exit_request(dir.path()), None);
        // A leftover from an earlier attempt, and one with no request at all.
        std::fs::write(dir.path().join(UPDATE_QUIT), b"old-attempt").unwrap();
        assert_eq!(take_exit_request(dir.path()), Some(false));
        assert!(
            !dir.path().join(UPDATE_QUIT).exists(),
            "stale marker is removed"
        );
        write_pending(dir.path(), &now());
        write_result(dir.path(), "waiting", "v2", None);
        // No helper alive: the exit is never requested, and a marker is ignored.
        assert!(request_desktop_exit_within(dir.path(), Duration::from_millis(200)).is_err());
        std::fs::write(
            dir.path().join(UPDATE_QUIT),
            dir.path().join("x").to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(take_exit_request(dir.path()), Some(false));
        let attempt = pending(dir.path()).unwrap().requested_at;
        std::fs::write(dir.path().join(UPDATE_QUIT), &attempt).unwrap();
        assert_eq!(
            take_exit_request(dir.path()),
            Some(false),
            "an interrupted request cannot close a later desktop"
        );
        // A live helper that wrote its start marker.
        let _helper = crate::file_lock::FileLock::try_acquire_update_helper(dir.path())
            .unwrap()
            .unwrap();
        mark_helper_started(dir.path()).unwrap();
        std::fs::write(dir.path().join(UPDATE_QUIT), b"old-attempt").unwrap();
        assert_eq!(take_exit_request(dir.path()), Some(false));
        // The current request's marker is honoured once.
        request_desktop_exit(dir.path()).unwrap();
        assert_eq!(take_exit_request(dir.path()), Some(true));
        assert_eq!(take_exit_request(dir.path()), None);
        // After the helper started installing, the same marker no longer closes anything.
        request_desktop_exit(dir.path()).unwrap();
        write_result(dir.path(), "applying", "v2", None);
        assert_eq!(take_exit_request(dir.path()), Some(false));
        // A new request drops whatever marker was left behind.
        drop(_helper);
        std::fs::write(dir.path().join(UPDATE_QUIT), b"x").unwrap();
        std::fs::remove_file(dir.path().join(PENDING)).unwrap();
        assert!(request(dir.path(), &release(), &[]).is_ok());
        assert!(!dir.path().join(UPDATE_QUIT).exists());
    }

    #[test]
    fn an_unreadable_request_file_is_unknown_and_blocks_everything() {
        let dir = checked_state();
        std::fs::write(dir.path().join(PENDING), b"{broken").unwrap();
        assert!(pending(dir.path()).is_none());
        assert!(stuck(dir.path()));
        let reason = gate(dir.path(), &[]).unwrap_err();
        assert!(reason.contains("doğrulanamıyor"), "{reason}");
        assert!(request(dir.path(), &release(), &[]).is_err());
        assert!(
            dir.path().join(PENDING).exists(),
            "never deleted by a check"
        );
    }

    #[test]
    fn a_result_that_cannot_be_saved_stops_before_any_file_is_touched() {
        let dir = checked_state();
        // The result path is unwritable (a directory stands in its place).
        std::fs::create_dir(dir.path().join(RESULT)).unwrap();
        assert!(request(dir.path(), &release(), &[]).is_err());
        assert!(
            pending(dir.path()).is_none(),
            "no request without its result"
        );
        write_pending(dir.path(), &now());
        let config = crate::config::TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        let status = run_pending(&config, dir.path(), Duration::from_secs(1)).unwrap();
        assert_eq!(status.state, "failed");
        assert!(status.detail.unwrap().contains("dokunulmadı"));
        assert!(
            !dir.path().join(BACKUP_DIR).exists(),
            "no backup, no install"
        );
    }

    #[test]
    fn the_desktop_is_not_reopened_from_a_result_that_is_not_this_request() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        let stale = ApplyStatus {
            state: "done".into(),
            tag: "v2".into(),
            detail: None,
            updated_at: now(),
            attempt: Some("an-older-attempt".into()),
        };
        // No request at all, then a request for a different attempt.
        for _ in 0..2 {
            let status = reopen_verified(
                state.path(),
                &tools[0].1,
                Path::new("ted.toml"),
                Path::new("."),
                &stale,
                Timing {
                    settle: Duration::from_millis(100),
                    give_up: Duration::from_millis(200),
                    grace: Duration::from_millis(100),
                },
            );
            assert_eq!(status.state, "unverified", "{status:?}");
            write_pending(state.path(), &now());
        }
        assert!(
            pending(state.path()).is_some(),
            "request and backup are kept"
        );
        assert_eq!(
            std::fs::read(&tools[0].1).unwrap(),
            b"ted-v1",
            "nothing restored or run"
        );
    }

    #[test]
    fn the_installed_identity_comes_from_the_report_not_from_the_disk() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        let good = "a".repeat(64);
        let digests = |ted: &str| {
            vec![
                ("ted".to_string(), ted.to_string()),
                ("radar".to_string(), good.clone()),
            ]
        };
        assert!(
            record_installed(
                state.path(),
                &test_request(),
                &digests("short"),
                &originals_of(state.path())
            )
            .is_err()
        );
        assert!(
            record_installed(
                state.path(),
                &test_request(),
                &digests(&good)[..1],
                &originals_of(state.path())
            )
            .is_err()
        );
        assert!(
            record_installed(
                state.path(),
                &test_request(),
                &digests(&good),
                &originals_of(state.path())
            )
            .is_ok()
        );
        // Whatever a later process writes to the target is not what the
        // install produced, so a restore leaves it alone.
        std::fs::write(&tools[0].1, b"changed-after-the-swap").unwrap();
        let err = restore_backup(state.path()).unwrap_err();
        assert!(err.contains("kurulan sürüm değil"), "{err}");
        assert_eq!(
            std::fs::read(&tools[0].1).unwrap(),
            b"changed-after-the-swap"
        );
    }

    #[test]
    fn a_start_marker_that_cannot_be_written_is_an_error_not_a_silent_skip() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(HELPER_STARTED)).unwrap();
        assert!(mark_helper_started(dir.path()).is_err());
    }

    #[test]
    fn a_missing_marker_never_makes_an_uncertain_outcome_dead() {
        let dir = checked_state();
        for state in ["applying", "done", "unverified", "rollback_failed"] {
            write_pending(dir.path(), LONG_AGO);
            write_result(dir.path(), state, "v2", None);
            assert!(!dir.path().join(HELPER_STARTED).exists());
            assert!(gate(dir.path(), &[]).is_err(), "{state}");
            assert!(pending(dir.path()).is_some(), "{state}: request kept");
        }
        write_pending(dir.path(), LONG_AGO);
        write_result(dir.path(), "partial", "v2", None);
        assert!(gate(dir.path(), &[]).is_err());
        assert!(pending(dir.path()).is_some());
    }

    #[test]
    fn a_record_is_only_closed_for_the_backup_of_this_exact_request() {
        let dir = checked_state();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        let unsafe_to_close = |why: &str| {
            write_pending(dir.path(), LONG_AGO);
            write_result(dir.path(), "applying", "v2", None);
            let err = resolve_stuck(dir.path()).unwrap_err();
            assert!(err.contains("kayıt kapatılmadı"), "{why}: {err}");
            assert!(pending(dir.path()).is_some(), "{why}: request kept");
        };
        // A backup of no request, of another attempt, of another release.
        backup_entries(dir.path(), &tools, Some("v1")).unwrap();
        unsafe_to_close("unbound");
        backup_entries_for(dir.path(), &tools, Some("v1"), Some(("other", "v2"))).unwrap();
        unsafe_to_close("other attempt");
        backup_entries_for(dir.path(), &tools, Some("v1"), Some((LONG_AGO, "v9"))).unwrap();
        unsafe_to_close("other release");
        // An empty target set proves nothing.
        backup_entries_for(dir.path(), &[], Some("v1"), Some((LONG_AGO, "v2"))).unwrap();
        unsafe_to_close("empty");
        // The matching backup closes it, but only once the decision is durable.
        backup_entries_for(dir.path(), &tools, Some("v1"), Some((LONG_AGO, "v2"))).unwrap();
        write_pending(dir.path(), LONG_AGO);
        write_result(dir.path(), "applying", "v2", None);
        std::fs::remove_file(dir.path().join(RESULT)).unwrap();
        std::fs::create_dir(dir.path().join(RESULT)).unwrap();
        assert!(resolve_stuck(dir.path()).is_err());
        assert!(
            pending(dir.path()).is_some(),
            "not forgotten without a saved decision"
        );
        std::fs::remove_dir(dir.path().join(RESULT)).unwrap();
        write_result(dir.path(), "applying", "v2", None);
        assert!(resolve_stuck(dir.path()).is_ok());
        assert!(pending(dir.path()).is_none());
    }

    #[test]
    fn a_request_cancelled_before_the_desktop_went_is_fenced_at_admission() {
        let dir = checked_state();
        let config = crate::config::TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        write_pending(dir.path(), &now());
        let request = pending(dir.path()).unwrap();
        // The desktop lock is free, but the request was cancelled meanwhile.
        std::fs::remove_file(dir.path().join(PENDING)).unwrap();
        match run_attempt(&config, dir.path(), Duration::from_secs(1), &request) {
            Attempt::NoChange(text) => assert!(text.contains("iptal"), "{text}"),
            _ => panic!("must not proceed"),
        }
        assert!(!dir.path().join(BACKUP_DIR).exists());
        assert!(
            last_result(dir.path()).is_none(),
            "nothing was written either"
        );
    }

    #[test]
    fn recovery_needs_the_complete_target_set_under_the_target_locks() {
        let dir = checked_state();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        // A missing target cannot be backed up at all: nothing starts.
        std::fs::remove_file(&tools[1].1).unwrap();
        let err =
            backup_entries_for(dir.path(), &tools, Some("v1"), Some((LONG_AGO, "v2"))).unwrap_err();
        assert!(format!("{err:#}").contains("hedef bulunamadı"));
        std::fs::write(&tools[1].1, b"radar-v1").unwrap();
        backup_entries_for(dir.path(), &tools, Some("v1"), Some((LONG_AGO, "v2"))).unwrap();
        let path = dir.path().join(BACKUP_DIR).join("backup.json");
        let full = std::fs::read(&path).unwrap();
        // A receipt that lists fewer entries than tools is a subset: never trusted.
        let mut subset: Backup = serde_json::from_slice(&full).unwrap();
        subset.entries.pop();
        std::fs::write(&path, serde_json::to_vec(&subset).unwrap()).unwrap();
        write_pending(dir.path(), LONG_AGO);
        write_result(dir.path(), "applying", "v2", None);
        mark_helper_started(dir.path()).unwrap();
        assert!(resolve_stuck(dir.path()).unwrap_err().contains("eksik"));
        assert!(restore_backup(dir.path()).unwrap_err().contains("eksik"));
        assert!(pending(dir.path()).is_some());
        std::fs::write(&path, &full).unwrap();
        // A target that vanished is neither original nor installed: kept.
        std::fs::remove_file(&tools[1].1).unwrap();
        assert!(resolve_stuck(dir.path()).is_err());
        assert!(pending(dir.path()).is_some());
        std::fs::write(&tools[1].1, b"radar-v1").unwrap();
        // Another updater holds a target lock: no decision is taken.
        let held = selfupdate::bundle::lock_for_restore(&[tools[0].1.clone()]).unwrap();
        let err = resolve_stuck(dir.path()).unwrap_err();
        assert!(
            err.contains("kilitleri") && err.contains("kapatılmadı"),
            "{err}"
        );
        assert!(pending(dir.path()).is_some());
        drop(held);
        assert!(resolve_stuck(dir.path()).is_ok());
    }

    #[test]
    fn concurrent_requests_are_serialized_and_cancellation_is_per_attempt() {
        let dir = checked_state();
        // Two requests at the same instant: exactly one owns the request.
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let runs: Vec<_> = (0..2)
            .map(|_| {
                let (path, barrier) = (dir.path().to_path_buf(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    request(&path, &release(), &[])
                })
            })
            .collect();
        let results: Vec<_> = runs.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(
            results.iter().filter(|r| r.is_ok()).count(),
            1,
            "{results:?}"
        );
        let owner = results.into_iter().find_map(|r| r.ok()).unwrap();
        assert_eq!(pending(dir.path()).unwrap().requested_at, owner);
        assert_eq!(
            last_result(dir.path()).unwrap().attempt.as_deref(),
            Some(owner.as_str())
        );
        // Another attempt's cancellation never removes the owner's request.
        assert!(!cancel_request(dir.path(), "someone-else", "x"));
        assert!(pending(dir.path()).is_some());
        // While admission is busy nothing is written or removed.
        let busy = crate::file_lock::FileLock::try_acquire_update_request(dir.path())
            .unwrap()
            .unwrap();
        assert!(
            request(dir.path(), &release(), &[])
                .unwrap_err()
                .contains("işleniyor")
        );
        assert!(!cancel_request(dir.path(), &owner, "x"));
        assert!(pending(dir.path()).is_some());
        drop(busy);
        // Once the helper has begun changing things, the request can no longer be withdrawn.
        write_result(dir.path(), "applying", "v2", None);
        assert!(!cancel_request(dir.path(), &owner, "x"));
        assert!(pending(dir.path()).is_some());
        // While it is still only waiting, exactly this attempt is withdrawn and a new one may follow.
        write_result(dir.path(), "waiting", "v2", None);
        assert!(cancel_request(dir.path(), &owner, "başlatılamadı"));
        assert!(pending(dir.path()).is_none());
        assert_eq!(last_result(dir.path()).unwrap().state, "failed");
        assert!(request(dir.path(), &release(), &[]).is_ok());
    }

    #[test]
    fn an_old_helper_finishing_late_never_touches_a_later_request() {
        let dir = checked_state();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        let old_attempt = request(dir.path(), &release(), &[]).unwrap();
        let old = pending(dir.path()).unwrap();
        // Its helper is alive (owner lease) but has not started changing anything.
        let old_helper = crate::file_lock::FileLock::try_acquire_update_helper(dir.path())
            .unwrap()
            .unwrap();
        assert!(cancel_request(dir.path(), &old_attempt, "başlatılamadı"));
        // Admission stays closed until the owner of the withdrawn request is gone.
        let refused = request(dir.path(), &release(), &[]).unwrap_err();
        assert!(refused.contains("hâlâ çalışıyor"), "{refused}");
        assert!(pending(dir.path()).is_none());
        drop(old_helper);
        std::thread::sleep(Duration::from_millis(5)); // a distinct requested_at
        let new_attempt = request(dir.path(), &release(), &[]).unwrap();
        assert_ne!(new_attempt, old_attempt);
        let new_pending = std::fs::read(dir.path().join(PENDING)).unwrap();
        let new_result = std::fs::read(dir.path().join(RESULT)).unwrap();
        // The old helper now reports every kind of outcome: none of them may
        // delete the new request or overwrite its result.
        for outcome in [
            Attempt::NoChange("eski".into()),
            Attempt::Unverified("eski".into()),
            Attempt::Partial("eski".into()),
            Attempt::Done,
        ] {
            let status = finish_attempt(dir.path(), &old, outcome);
            assert_ne!(status.state, "", "{status:?}");
            assert_eq!(
                std::fs::read(dir.path().join(PENDING)).unwrap(),
                new_pending
            );
            assert_eq!(std::fs::read(dir.path().join(RESULT)).unwrap(), new_result);
        }
        // An old helper also cannot begin applying for a request that is gone.
        assert!(begin_applying(dir.path(), &old).is_err());
        assert_eq!(std::fs::read(dir.path().join(RESULT)).unwrap(), new_result);
        // The current owner still finishes normally.
        let current = pending(dir.path()).unwrap();
        assert!(begin_applying(dir.path(), &current).is_ok());
        let done = finish_attempt(dir.path(), &current, Attempt::NoChange("x".into()));
        assert_eq!(done.state, "failed");
        assert!(pending(dir.path()).is_none());
        let _ = tools;
    }

    #[test]
    fn every_receipt_path_needs_the_complete_backup_of_exactly_this_request() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        let good = "a".repeat(64);
        let digests = vec![
            ("ted".to_string(), good.clone()),
            ("radar".to_string(), good.clone()),
        ];
        // No backup at all, then one taken for another attempt.
        assert!(disk_is_original(state.path(), &test_request()).is_none());
        backup_entries_for(state.path(), &tools, Some("v1"), Some(("other", "v2"))).unwrap();
        assert!(disk_is_original(state.path(), &test_request()).is_none());
        assert!(
            record_installed(
                state.path(),
                &test_request(),
                &digests,
                &originals_of(state.path())
            )
            .is_err()
        );
        assert!(matches!(
            after_failure(state.path(), "x".into(), &test_request()),
            Attempt::Unverified(_)
        ));
        // The right, complete backup: but only if it equals what the bundle measured just before the swap.
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        assert_eq!(disk_is_original(state.path(), &test_request()), Some(true));
        let mut swapped = originals_of(state.path());
        swapped[0].1 = "b".repeat(64);
        let err = record_installed(state.path(), &test_request(), &digests, &swapped).unwrap_err();
        assert!(format!("{err:#}").contains("hemen önceki"), "{err:#}");
        assert!(
            record_installed(
                state.path(),
                &test_request(),
                &digests,
                &originals_of(state.path())
            )
            .is_ok()
        );
        // A subset of the tools is not a complete backup.
        let path = state.path().join(BACKUP_DIR).join("backup.json");
        let mut b: Backup = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        b.entries.pop();
        std::fs::write(&path, serde_json::to_vec(&b).unwrap()).unwrap();
        assert!(disk_is_original(state.path(), &test_request()).is_none());
        assert!(
            record_installed(
                state.path(),
                &test_request(),
                &digests,
                &originals_of(state.path())
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_detached_child_never_inherits_our_standard_handles() {
        // stdin is /dev/null (read hits EOF at once) and output goes nowhere,
        // so this passes even when the test runner's own handles are a pipe or closed.
        let mut command = detached(Path::new("/bin/sh"));
        command.args([
            "-c",
            "if read -r line; then exit 1; fi; echo out; echo err >&2; exit 0",
        ]);
        assert!(command.status().unwrap().success());
    }

    #[test]
    fn automatic_steps_are_opt_in() {
        let config = crate::config::TedConfig::parse(include_str!("../ted.example.toml")).unwrap();
        assert!(config.update.enabled);
        assert!(!config.update.auto_prepare && !config.update.auto_install);
    }
    #[test]
    fn leftover_names_keep_the_whole_file_name() {
        assert_eq!(
            sibling(Path::new("/b/ted.exe"), "failed"),
            PathBuf::from("/b/ted.exe.failed")
        );
        assert_eq!(
            sibling(Path::new("/b/ted"), "restore"),
            PathBuf::from("/b/ted.restore")
        );
        assert_ne!(
            sibling(Path::new("/b/a.exe"), "failed"),
            sibling(Path::new("/b/a.dll"), "failed"),
            "two tools never share one leftover"
        );
    }

    #[test]
    fn the_helper_lease_is_retried_briefly_but_never_taken_from_a_live_helper() {
        let state = tempfile::tempdir().unwrap();
        let held = crate::file_lock::FileLock::try_acquire_update_helper(state.path())
            .unwrap()
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        let lease = acquire_helper_lease(state.path(), Duration::from_secs(10))
            .expect("a lease that is freed within the wait is taken");
        release.join().unwrap();
        // A helper that really lives keeps it: the retry ends in an error.
        let started = Instant::now();
        let Err(err) = acquire_helper_lease(state.path(), Duration::from_millis(300)) else {
            panic!("a live helper keeps its lease");
        };
        assert!(format!("{err:#}").contains("Başka bir güncelleme yardımcısı"));
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(lease);
    }
    #[test]
    fn a_half_finished_update_asks_for_attention_until_it_is_closed() {
        let dir = checked_state();
        assert_eq!(attention(dir.path()), None, "nothing pending");
        write_pending(dir.path(), LONG_AGO);
        let own = |state: &str| {
            write_result_for(dir.path(), state, "v2", None, Some(LONG_AGO.into()));
        };
        for quiet in ["waiting", "applying", "done"] {
            own(quiet);
            assert_eq!(attention(dir.path()), None, "{quiet} needs nobody");
        }
        for (state, words) in [
            ("partial", "yarım kaldı"),
            ("unverified", "doğrulanamadı"),
            ("rollback_failed", "geri alma başarısız"),
        ] {
            own(state);
            let text = attention(dir.path()).unwrap_or_else(|| panic!("{state}"));
            assert!(
                text.contains(words) && text.contains("v2") && text.contains("Ayarlar"),
                "{text}"
            );
            assert!(
                !text.contains("Hangar yeniden açılmadı"),
                "a healthy start followed by a warning must not read as not reopened: {text}"
            );
        }
        // Another request's (or release's) result is never this request's problem.
        write_result_for(dir.path(), "unverified", "v2", None, Some("other".into()));
        assert_eq!(attention(dir.path()), None, "foreign attempt");
        write_result_for(dir.path(), "unverified", "v9", None, Some(LONG_AGO.into()));
        assert_eq!(attention(dir.path()), None, "foreign release");
        write_result_for(dir.path(), "unverified", "v2", None, None);
        assert_eq!(attention(dir.path()), None, "result of no request");
        // Closed (request removed): the warning goes away by itself.
        own("unverified");
        std::fs::remove_file(dir.path().join(PENDING)).unwrap();
        assert_eq!(attention(dir.path()), None);
    }
    #[test]
    fn a_run_may_not_start_while_an_update_is_closing_the_desktop() {
        let dir = checked_state();
        let own = |state: &str| {
            write_result_for(dir.path(), state, "v2", None, Some(LONG_AGO.into()));
        };
        assert!(run_fence(dir.path(), true).is_ok(), "no request");
        write_pending(dir.path(), LONG_AGO);
        own("waiting");
        assert!(
            run_fence(dir.path(), true).is_ok(),
            "no helper alive: nobody is closing anything"
        );
        let lease = acquire_helper_lease(dir.path(), Duration::from_secs(1)).unwrap();
        for state in ["waiting", "applying"] {
            own(state);
            let Err(text) = run_fence(dir.path(), true) else {
                panic!("{state} with a live helper must refuse");
            };
            assert!(text.contains("kapatmak üzere"), "{text}");
        }
        // The exit check takes the fence without being refused, and only after any run being registered.
        assert!(run_fence(dir.path(), false).is_ok());
        // A result of some other request says nothing, so it is treated as closing (unknown).
        write_result_for(dir.path(), "failed", "v2", None, Some("other".into()));
        assert!(run_fence(dir.path(), true).is_err());
        // An old finished or stuck record with a live helper is not "closing".
        own("unverified");
        assert!(run_fence(dir.path(), true).is_ok());
        drop(lease);
        // An unreadable request is unknown, never "no request".
        std::fs::write(dir.path().join(PENDING), b"{broken").unwrap();
        assert!(run_fence(dir.path(), true).is_err());
    }

    #[test]
    fn the_stuck_reason_only_comes_from_the_pending_attempt() {
        let dir = checked_state();
        assert!(result_of_pending(dir.path()).is_none());
        write_pending(dir.path(), LONG_AGO);
        write_result_for(dir.path(), "unverified", "v2", None, Some("older".into()));
        assert!(
            result_of_pending(dir.path()).is_none(),
            "an earlier attempt"
        );
        write_result_for(dir.path(), "unverified", "v2", None, Some(LONG_AGO.into()));
        assert_eq!(result_of_pending(dir.path()).unwrap().state, "unverified");
        assert!(update::status(dir.path()).apply_is_current);
        write_result_for(dir.path(), "unverified", "v2", None, Some("older".into()));
        assert!(!update::status(dir.path()).apply_is_current);
    }

    #[test]
    fn the_result_and_its_currency_come_from_one_snapshot() {
        let dir = checked_state();
        assert_eq!(result_snapshot(dir.path()), (None, false));
        write_result_for(dir.path(), "unverified", "v2", None, Some(LONG_AGO.into()));
        let (result, current) = result_snapshot(dir.path());
        assert!(
            result.is_some() && !current,
            "no pending request: a past result"
        );
        write_pending(dir.path(), LONG_AGO);
        assert!(result_snapshot(dir.path()).1);
    }
    #[test]
    fn the_backup_is_taken_under_the_callers_locks_and_names_the_exact_originals() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        let paths: Vec<PathBuf> = tools.iter().map(|(_, p)| p.clone()).collect();
        // A lock set that is not exactly the target set never backs anything up.
        let partial = selfupdate::bundle::lock_for_restore(&paths[..1]).unwrap();
        assert!(backup_entries_under(state.path(), &tools, Some("v1"), None, &partial).is_err());
        drop(partial);
        let locks = selfupdate::bundle::lock_for_restore(&paths).unwrap();
        let originals = backup_entries_under(
            state.path(),
            &tools,
            Some("v1"),
            Some(("test-attempt", "v2")),
            &locks,
        )
        .unwrap();
        assert_eq!(originals, originals_of(state.path()));
        assert_eq!(originals.len(), 2);
        // The locks are still held afterwards: an independent restore cannot start.
        assert!(selfupdate::bundle::lock_for_restore(&paths[..1]).is_err());
        assert_eq!(locks.sha256_of(&tools[0].1).unwrap(), originals[0].1);
    }

    #[test]
    fn the_receipt_is_read_from_the_disk_under_the_locks_and_a_mismatch_is_never_recorded() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        let paths: Vec<PathBuf> = tools.iter().map(|(_, p)| p.clone()).collect();
        let locks = selfupdate::bundle::lock_for_restore(&paths).unwrap();
        let originals = backup_entries_under(
            state.path(),
            &tools,
            Some("v1"),
            Some(("test-attempt", "v2")),
            &locks,
        )
        .unwrap();
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        std::fs::write(&tools[1].1, b"radar-v2").unwrap();
        let reported: Vec<(String, String)> = tools
            .iter()
            .map(|(t, p)| ((*t).to_string(), sha_file(p).unwrap()))
            .collect();
        // The bundle says one thing, the disk holds another: nothing is recorded.
        let mut lying = reported.clone();
        lying[1].1 = "0".repeat(64);
        let err =
            record_installed_verified(state.path(), &test_request(), &lying, &originals, &locks)
                .unwrap_err();
        assert!(
            format!("{err:#}").contains("raporlanan kurulan dosya değil"),
            "{err:#}"
        );
        let backup: Backup = serde_json::from_slice(
            &std::fs::read(state.path().join(BACKUP_DIR).join("backup.json")).unwrap(),
        )
        .unwrap();
        assert!(backup.entries.iter().all(|e| e.installed_sha256.is_none()));
        // A target that changed after the swap is not the receipt either.
        std::fs::write(&tools[0].1, b"changed-after-the-swap").unwrap();
        assert!(
            record_installed_verified(state.path(), &test_request(), &reported, &originals, &locks)
                .is_err()
        );
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        record_installed_verified(state.path(), &test_request(), &reported, &originals, &locks)
            .unwrap();
        let backup: Backup = serde_json::from_slice(
            &std::fs::read(state.path().join(BACKUP_DIR).join("backup.json")).unwrap(),
        )
        .unwrap();
        assert!(backup.entries.iter().all(|e| e.installed_sha256.is_some()));
    }

    #[test]
    fn a_restore_changes_no_target_unless_every_target_passes_the_preflight() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        std::fs::write(&tools[1].1, b"radar-v2").unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        // One target is neither the install nor the backup: the other one must
        // not be restored either (it used to be, leaving a mixed set).
        std::fs::write(&tools[1].1, b"someone-elses-radar").unwrap();
        let err = restore_backup(state.path()).unwrap_err();
        assert!(
            err.contains("hiçbir dosyaya dokunulmadı") && err.contains("kurulan sürüm değil"),
            "{err}"
        );
        assert_eq!(std::fs::read(&tools[0].1).unwrap(), b"ted-v2");
        assert_eq!(std::fs::read(&tools[1].1).unwrap(), b"someone-elses-radar");
        // A corrupt backup file for one tool stops the whole restore too.
        std::fs::write(&tools[1].1, b"radar-v2").unwrap();
        std::fs::write(state.path().join(BACKUP_DIR).join("radar.bak"), b"tampered").unwrap();
        let err = restore_backup(state.path()).unwrap_err();
        assert!(err.contains("bozulmuş"), "{err}");
        assert_eq!(std::fs::read(&tools[0].1).unwrap(), b"ted-v2");
    }
    #[test]
    fn a_restore_refuses_a_target_that_is_not_a_regular_file_and_touches_nothing() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        std::fs::write(&tools[1].1, b"radar-v2").unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        // A directory where a target should be is unknown, never "absent".
        std::fs::remove_file(&tools[1].1).unwrap();
        std::fs::create_dir(&tools[1].1).unwrap();
        std::fs::write(tools[1].1.join("keep.txt"), b"not ours").unwrap();
        let err = restore_backup(state.path()).unwrap_err();
        assert!(err.contains("hiçbir dosyaya dokunulmadı"), "{err}");
        assert_eq!(std::fs::read(&tools[0].1).unwrap(), b"ted-v2");
        assert!(
            tools[1].1.join("keep.txt").is_file(),
            "the directory is untouched"
        );
        // A proven-missing target is still restored.
        std::fs::remove_file(tools[1].1.join("keep.txt")).unwrap();
        std::fs::remove_dir(&tools[1].1).unwrap();
        let restored = restore_backup(state.path()).unwrap();
        assert_eq!(restored.len(), 2);
        assert_eq!(std::fs::read(&tools[0].1).unwrap(), b"ted-v1");
        assert_eq!(std::fs::read(&tools[1].1).unwrap(), b"radar-v1");
    }

    #[test]
    fn a_failure_is_judged_only_under_the_attempts_own_locks() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        let request = test_request();
        // The disk is the original, but without the owner nothing is proven.
        let attempt = after_failure_under(state.path(), "x".into(), &request, None);
        assert!(matches!(attempt, Attempt::Unverified(_)), "{attempt:?}");
        let paths: Vec<PathBuf> = tools.iter().map(|(_, p)| p.clone()).collect();
        let held = selfupdate::bundle::lock_for_restore(&paths).unwrap();
        let attempt = after_failure_under(state.path(), "x".into(), &request, Some(&held));
        assert!(matches!(attempt, Attempt::NoChange(_)), "{attempt:?}");
        // A lock set that is not the backup's set proves nothing either.
        drop(held);
        let partial = selfupdate::bundle::lock_for_restore(&paths[..1]).unwrap();
        let attempt = after_failure_under(state.path(), "x".into(), &request, Some(&partial));
        assert!(matches!(attempt, Attempt::Unverified(_)), "{attempt:?}");
    }

    #[test]
    fn a_target_changed_after_the_receipt_is_held_not_finalized_or_restored() {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        write_pending(state.path(), "test-attempt");
        write_result(state.path(), "applying", "v2", None);
        let done = done_for(state.path(), "v2");
        // A standalone update replaced a target between the receipt and the reopen.
        std::fs::write(&tools[0].1, b"standalone-update").unwrap();
        let status = reopen_verified(
            state.path(),
            &tools[0].1,
            Path::new("ted.toml"),
            Path::new("."),
            &done,
            Timing {
                settle: Duration::from_millis(100),
                give_up: Duration::from_millis(200),
                grace: Duration::from_millis(100),
            },
        );
        assert_eq!(status.state, "unverified", "{status:?}");
        assert!(status.detail.unwrap().contains("eşleşmiyor"));
        assert!(pending(state.path()).is_some(), "request and backup stay");
        assert_eq!(
            std::fs::read(&tools[0].1).unwrap(),
            b"standalone-update",
            "not restored over someone else's update"
        );
    }
    #[test]
    fn the_installed_set_is_held_to_the_final_decision_and_a_late_change_is_a_warning_not_a_reopen_claim()
     {
        let state = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let tools = two_tools(bin.path());
        backup_entries(state.path(), &tools, Some("v1")).unwrap();
        std::fs::write(&tools[0].1, b"ted-v2").unwrap();
        record_from_disk(state.path(), &tools).unwrap();
        write_pending(state.path(), "test-attempt");
        write_result(state.path(), "applying", "v2", None);
        let done = done_for(state.path(), "v2");
        let paths: Vec<PathBuf> = tools.iter().map(|(_, p)| p.clone()).collect();
        let held = hold_installed_set(state.path(), &done).unwrap();
        // While it is held no independent updater or restore can take a target.
        assert!(selfupdate::bundle::lock_for_restore(&paths).is_err());
        let backup = installed_backup(state.path(), &done).unwrap();
        check_installed(&held, &backup).unwrap();
        // A change under the held locks is seen at the final boundary.
        std::fs::write(&tools[0].1, b"changed-late").unwrap();
        assert!(check_installed(&held, &backup).is_err());
        // The warning after a healthy start does not say the desktop was not
        // reopened and leaves request and backup in place.
        let status = hold_unproven(state.path(), &done, "yeni sürüm açıldıktan sonra", true);
        assert_eq!(status.state, "unverified");
        let detail = status.detail.unwrap();
        assert!(detail.contains("kapatılmadı") && !detail.contains("yeniden açma yapılmadı"));
        assert!(pending(state.path()).is_some());
        let before = hold_unproven(state.path(), &done, "başlatmadan önce", false);
        assert!(before.detail.unwrap().contains("yeniden açma yapılmadı"));
        // Released, the next updater (or the restore) can take them again.
        drop(held);
        assert!(selfupdate::bundle::lock_for_restore(&paths).is_ok());
    }
}
