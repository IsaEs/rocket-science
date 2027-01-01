//! In-app "safe update and reopen".
//!
//! A running desktop cannot replace its own executable, and it must not close
//! terminals to do so. The desktop therefore only (1) verifies that the gate is
//! open, (2) records the exact reviewed release as pending, (3) starts a hidden
//! helper that is a temporary copy of this same executable (no extra file is
//! shipped) and (4) asks the desktop to exit. The helper waits for the desktop
//! lock, then installs through the unchanged `update::run_tag` path (ExpectedRelease,
//! manifest/SHA pin, bundle, UpdateGuard, rollback) and reopens TED whatever the
//! outcome. Nothing here bypasses a gate or forces a session closed.

use crate::config::TedConfig;
use crate::selfupdate;
use crate::update::{self, ExpectedRelease};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PENDING: &str = "update-pending.json";
const RESULT: &str = "update-apply.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Pending {
    pub release: ExpectedRelease,
    pub requested_at: String,
}

/// `waiting` (helper started), `applying`, `done`, `failed`, `partial` (the bundle
/// recovery record must be inspected; nothing is reopened), `rolled_back`
/// (the new build did not stay up; the previous files are back) and
/// `rollback_failed` (they could not be restored; `detail` says where they are).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApplyStatus {
    pub state: String,
    pub tag: String,
    pub detail: Option<String>,
    pub updated_at: String,
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

pub fn write_result(state_dir: &Path, state: &str, tag: &str, detail: Option<String>) {
    let status = ApplyStatus {
        state: state.into(),
        tag: tag.into(),
        detail,
        updated_at: now(),
    };
    if let Ok(bytes) = serde_json::to_vec_pretty(&status) {
        let _ = crate::work::write_atomic(&state_dir.join(RESULT), &bytes);
    }
}

pub fn last_result(state_dir: &Path) -> Option<ApplyStatus> {
    serde_json::from_slice(&std::fs::read(state_dir.join(RESULT)).ok()?).ok()
}

pub fn pending(state_dir: &Path) -> Option<Pending> {
    serde_json::from_slice(&std::fs::read(state_dir.join(PENDING)).ok()?).ok()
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
    if let Some(reason) = pending_blocks(state_dir) {
        return Err(reason);
    }
    crate::terminal_host::gate_decision(&crate::terminal_host::status(state_dir))
}

#[derive(Debug, PartialEq, Eq)]
enum PendingState {
    None,
    /// The helper holds its lease right now.
    Running,
    /// Requested moments ago; the helper has not taken its lease yet.
    Starting,
    /// No owner, but an install may have been in flight: result unknown.
    Unknown,
    /// No owner and nothing was installed: safe to forget.
    Dead,
}

fn pending_state(state_dir: &Path) -> PendingState {
    let Some(p) = pending(state_dir) else {
        return PendingState::None;
    };
    match crate::file_lock::FileLock::try_acquire_update_helper(state_dir) {
        Ok(Some(_free)) => {}
        Ok(None) | Err(_) => return PendingState::Running, // cannot tell: assume alive
    }
    // Lease free. A helper that ever took it (marker) is gone for good; only one
    // that never started gets a short grace for its own launch.
    let age = chrono::DateTime::parse_from_rfc3339(&p.requested_at)
        .map(|t| chrono::Utc::now().signed_duration_since(t))
        .ok();
    let never_started = !state_dir.join(HELPER_STARTED).exists();
    if never_started && age.is_none_or(|a| a < chrono::Duration::seconds(45)) {
        return PendingState::Starting;
    }
    match last_result(state_dir).map(|r| r.state) {
        Some(state) if matches!(state.as_str(), "applying" | "done") => PendingState::Unknown,
        _ => PendingState::Dead,
    }
}

/// A request left in `update-pending.json` is only dropped once its owner is
/// provably gone (the helper's lease is free and it had time to start) AND the
/// recorded state shows no install was in flight. An unknown state keeps the
/// request, and with it the backup, exactly as they are.
fn pending_blocks(state_dir: &Path) -> Option<String> {
    match pending_state(state_dir) {
        PendingState::None => None,
        PendingState::Running | PendingState::Starting => {
            Some("ertelendi: başka bir güncelleme bekliyor".into())
        }
        PendingState::Unknown => Some(format!(
            "ertelendi: önceki güncelleme tamamlanmadı ve sonucu doğrulanamıyor; yedek korundu ({}). Ayarlar > Güncellemeler'den kurulu sürümü doğrulayıp kaydı kapatabilirsiniz.",
            state_dir.join(BACKUP_DIR).display()
        )),
        PendingState::Dead => {
            let _ = std::fs::remove_file(state_dir.join(PENDING));
            None
        }
    }
}

/// True when an earlier update may have been interrupted mid-way (owner gone, result unknown).
pub fn stuck(state_dir: &Path) -> bool {
    pending_state(state_dir) == PendingState::Unknown
}

/// The user-approved way out of `stuck`: read-only comparison of every target
/// with the recorded identities. Only a fully consistent disk closes the
/// record; it never writes a binary, never touches the backup, and a mixed
/// state stays blocked with the backup location.
pub fn resolve_stuck(state_dir: &Path) -> std::result::Result<String, String> {
    match pending_state(state_dir) {
        PendingState::Unknown => {}
        PendingState::Running => {
            return Err("Güncelleme yardımcısı hâlâ çalışıyor; bitmesini bekleyin".into());
        }
        PendingState::Starting => {
            return Err(
                "Güncelleme yardımcısı başlatılıyor; birkaç saniye sonra tekrar deneyin".into(),
            );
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
    let tag = pending(state_dir)
        .map(|p| p.release.tag)
        .unwrap_or_default();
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
    let _ = std::fs::remove_file(state_dir.join(PENDING));
    write_result(state_dir, state, &tag, Some(detail.into()));
    Ok(detail.into())
}

/// Validates the request against the stored review and records it as pending.
pub fn request(
    state_dir: &Path,
    expected: &ExpectedRelease,
    busy: &[String],
) -> Result<(), String> {
    if !expected.valid() || update::status(state_dir).expected_release().as_ref() != Some(expected)
    {
        return Err(
            "Onaylanan sürüm, manifest veya paket hedefi son denetimle eşleşmiyor; önce tekrar kontrol edin"
                .into(),
        );
    }
    gate(state_dir, busy)?;
    let pending = Pending {
        release: expected.clone(),
        requested_at: now(),
    };
    let bytes = serde_json::to_vec_pretty(&pending).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(state_dir.join(HELPER_STARTED));
    crate::work::write_atomic(&state_dir.join(PENDING), &bytes).map_err(|e| e.to_string())?;
    write_result(state_dir, "waiting", &expected.tag, None);
    Ok(())
}

/// Copies this executable into the state directory and starts it as the hidden
/// helper. The copy lets the original `ted.exe` be replaced while it runs.
pub fn spawn_helper(state_dir: &Path, config: &Path, cwd: &Path) -> Result<()> {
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

/// True while a desktop of this state directory holds its lock.
pub fn desktop_running(state_dir: &Path) -> bool {
    !matches!(
        crate::file_lock::FileLock::try_acquire_desktop(state_dir),
        Ok(Some(_))
    )
}

/// Asks the running desktop to exit (the same request `ted desktop --quit` writes).
pub fn request_desktop_exit(state_dir: &Path) -> Result<()> {
    std::fs::write(state_dir.join("desktop.quit"), b"update")?;
    Ok(())
}

/// Helper body: wait for the desktop to exit, install the pending release,
/// record the outcome. Never forces anything; a deferral is a reported result.
pub fn run_pending(config: &TedConfig, state_dir: &Path, wait: Duration) -> Result<ApplyStatus> {
    let pending = pending(state_dir).ok_or_else(|| anyhow!("Bekleyen güncelleme yok"))?;
    let tag = pending.release.tag.clone();
    let outcome = (|| -> Result<Option<String>> {
        let started = Instant::now();
        while desktop_running(state_dir) {
            if started.elapsed() > wait {
                bail!(
                    "Hangar zamanında kapanmadı; güncelleme yapılmadı, mevcut sürüm çalışmaya devam eder"
                );
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        write_result(state_dir, "applying", &tag, None);
        // Exact copies of what is about to be replaced, so a build that cannot
        // stay up can be undone after the bundle transaction has committed.
        backup_entries(
            state_dir,
            &update::targets(config)?,
            selfupdate::current_tag(),
        )
        .context("Önceki sürümün yedeği alınamadı; güncelleme yapılmadı")?;
        let report = update::run_tag(config, state_dir, false, false, Some(&pending.release))?;
        let failed = report
            .tools
            .iter()
            .find(|t| t.result.starts_with("failed"))
            .map(|t| format!("{}: {}", t.tool, t.result));
        if failed.is_none() {
            // What is on disk now is exactly what a later restore may replace.
            record_installed(state_dir, &update::targets(config)?)?;
        }
        Ok(failed)
    })();
    let (state, detail) = match outcome {
        Ok(None) => ("done", None),
        Ok(Some(failed)) => (failure_state(&failed), Some(failed)),
        Err(e) => {
            let text = format!("{e:#}");
            (failure_state(&text), Some(text))
        }
    };
    // A finished install stays pending until the new build proved itself (or was
    // rolled back); every other outcome ends the request here.
    if state != "done" {
        let _ = std::fs::remove_file(state_dir.join(PENDING));
    }
    write_result(state_dir, state, &tag, detail);
    Ok(last_result(state_dir).expect("result just written"))
}

/// An unresolved bundle (`bundle_partial`) keeps its recovery record and is never
/// treated as an ordinary failure.
fn failure_state(detail: &str) -> &'static str {
    if detail.contains("bundle_partial") {
        "partial"
    } else {
        "failed"
    }
}

/// Reopens the desktop from the (possibly new) executable on disk.
pub fn reopen(target_exe: &Path, config: &Path, cwd: &Path) -> Result<std::process::Child> {
    detached(target_exe)
        .arg("desktop")
        .arg("--config")
        .arg(config)
        .arg("--cwd")
        .arg(cwd)
        .spawn()
        .with_context(|| format!("Cannot start {}", target_exe.display()))
}

pub fn helper_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("update-helper")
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

const BACKUP_DIR: &str = "update-rollback";
const HELPER_STARTED: &str = "update-helper.started";

/// The helper calls this once it holds its lease: from now on a free lease
/// means it is gone, whatever the age of the request.
pub fn mark_helper_started(state_dir: &Path) {
    let _ = std::fs::write(
        state_dir.join(HELPER_STARTED),
        std::process::id().to_string(),
    );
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
    entries: Vec<BackupEntry>,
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
pub fn backup_entries(
    state_dir: &Path,
    entries: &[(&'static str, PathBuf)],
    from_tag: Option<&str>,
) -> Result<()> {
    let dir = state_dir.join(BACKUP_DIR);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let mut saved = Vec::new();
    for (tool, path) in entries {
        if !path.is_file() {
            continue;
        }
        let file = format!("{tool}.bak");
        std::fs::copy(path, dir.join(&file))
            .with_context(|| format!("{} kopyalanamadı", path.display()))?;
        let sha256 = sha_file(path)?;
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
    let backup = Backup {
        from_tag: from_tag.map(str::to_string),
        entries: saved,
    };
    crate::work::write_atomic(
        &dir.join("backup.json"),
        &serde_json::to_vec_pretty(&backup)?,
    )?;
    Ok(())
}

/// After a successful install: remember the identity of every installed target.
pub fn record_installed(state_dir: &Path, entries: &[(&'static str, PathBuf)]) -> Result<()> {
    let path = state_dir.join(BACKUP_DIR).join("backup.json");
    let mut backup: Backup = serde_json::from_slice(&std::fs::read(&path)?)?;
    for e in &mut backup.entries {
        let target = entries
            .iter()
            .find(|(tool, _)| *tool == e.tool)
            .map(|(_, p)| p)
            .ok_or_else(|| anyhow!("{}: hedef bulunamadı", e.tool))?;
        e.installed_sha256 = Some(sha_file(target)?);
    }
    crate::work::write_atomic(&path, &serde_json::to_vec_pretty(&backup)?)?;
    Ok(())
}

/// Puts every backed-up file back. Each restore is verified by SHA-256; the
/// failed build is kept next to the target as `*.failed`. Returns the restored
/// tools, or every problem at once (including where the backup lives).
pub fn restore_backup(state_dir: &Path) -> std::result::Result<Vec<String>, String> {
    let dir = state_dir.join(BACKUP_DIR);
    let backup: Backup = std::fs::read(dir.join("backup.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| format!("yedek kaydı okunamadı ({})", dir.display()))?;
    // The same lease as an install: no desktop, no live terminals, no terminal
    // start in flight. Held until every file is back; never forced.
    let _guard = crate::terminal_host::UpdateGuard::acquire(state_dir)
        .map_err(|e| format!("geri alma ertelendi, dosyalara dokunulmadı: {e}"))?;
    let mut restored = Vec::new();
    let mut problems = Vec::new();
    for e in backup.entries.iter().rev() {
        let source = dir.join(&e.file);
        let step = || -> Result<bool> {
            if sha_file(&source)? != e.sha256 {
                bail!("yedek dosyası bozulmuş");
            }
            let current = if e.path.is_file() {
                Some(sha_file(&e.path)?)
            } else {
                None
            };
            if current.as_deref() == Some(e.sha256.as_str()) {
                return Ok(false); // nothing to undo for this tool
            }
            if current.is_some() && current != e.installed_sha256 {
                bail!("diskteki dosya kurulan sürüm değil; dokunulmadı");
            }
            if e.path.exists() {
                let failed = e.path.with_extension("failed");
                let _ = std::fs::remove_file(&failed);
                std::fs::rename(&e.path, &failed).context("başarısız sürüm kenara alınamadı")?;
            }
            let staged = e.path.with_extension("restore");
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

/// Healthy = the new desktop took its lock and kept it for `settle`.
/// A slow machine is fine: while the new process is still running we wait up
/// to `give_up`. A process that is gone without a lock (after a short `grace`
/// for a self-restart) or a lock that drops again is a crash.
pub fn wait_healthy(
    state_dir: &Path,
    child: &mut std::process::Child,
    settle: Duration,
    give_up: Duration,
    grace: Duration,
) -> std::result::Result<(), String> {
    let started = Instant::now();
    let mut exited_at: Option<Instant> = None;
    while !desktop_running(state_dir) {
        if started.elapsed() > give_up {
            return Err(format!(
                "yeni sürüm {} sn içinde açılmadı (süreç hâlâ çalışıyordu)",
                give_up.as_secs()
            ));
        }
        if exited_at.is_none() && matches!(child.try_wait(), Ok(Some(_))) {
            exited_at = Some(Instant::now());
        }
        if exited_at.is_some_and(|t| t.elapsed() > grace) {
            return Err("yeni sürüm açılır açılmaz kapandı".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let up = Instant::now();
    while up.elapsed() < settle {
        if !desktop_running(state_dir) {
            return Err("yeni sürüm açılır açılmaz kapandı".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

/// How long the new build is given to start and to prove it stays up.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub settle: Duration,
    pub give_up: Duration,
    pub grace: Duration,
}

/// After a successful install: open the new build and make sure it stays up.
/// Otherwise restore the previous files once and open those. Never loops: a
/// failed restore is reported and TED is not reopened again.
pub fn reopen_verified(
    state_dir: &Path,
    target_exe: &Path,
    config: &Path,
    cwd: &Path,
    tag: &str,
    timing: Timing,
) -> ApplyStatus {
    let Timing {
        settle,
        give_up,
        grace,
    } = timing;
    let health = reopen(target_exe, config, cwd)
        .map_err(|e| format!("yeni sürüm başlatılamadı: {e:#}"))
        .and_then(|mut child| {
            let health = wait_healthy(state_dir, &mut child, settle, give_up, grace);
            if health.is_err() {
                // Never leave the failed build running beside the restored one.
                let _ = child.kill();
                let _ = child.wait();
            }
            health
        });
    let Err(reason) = health else {
        let _ = std::fs::remove_file(state_dir.join(PENDING));
        return last_result(state_dir).expect("result written by run_pending");
    };
    match restore_backup(state_dir) {
        Ok(restored) => {
            // The recorded review describes the build that was just undone.
            let _ = std::fs::remove_file(state_dir.join(update::STATUS_FILE));
            let reopened = reopen(target_exe, config, cwd).map(|_| ());
            let mut detail = format!(
                "Yeni sürüm ({tag}) çalışmadı: {reason}. Önceki dosyalar geri yüklendi ({}).",
                restored.join(", ")
            );
            if let Err(e) = reopened {
                detail.push_str(&format!(" Önceki sürüm de açılamadı: {e:#}"));
            }
            write_result(state_dir, "rolled_back", tag, Some(detail));
        }
        Err(problem) => write_result(
            state_dir,
            "rollback_failed",
            tag,
            Some(format!(
                "Yeni sürüm ({tag}) çalışmadı: {reason}. Geri alma BAŞARISIZ: {problem}. Hangar yeniden açılmadı; yedekten elle geri yükleyin."
            )),
        ),
    }
    let _ = std::fs::remove_file(state_dir.join(PENDING));
    last_result(state_dir).expect("just written")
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
        crate::work::write_atomic(
            &dir.path().join(PENDING),
            &serde_json::to_vec(&Pending {
                release: release(),
                requested_at: "now".into(),
            })
            .unwrap(),
        )
        .unwrap();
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
        record_installed(state.path(), &tools).unwrap();
        let restored = restore_backup(state.path()).unwrap();
        assert_eq!(restored.len(), 2);
        assert_eq!(std::fs::read(&tools[0].1).unwrap(), b"ted-v1");
        assert_eq!(std::fs::read(&tools[1].1).unwrap(), b"radar-v1");
        assert_eq!(
            std::fs::read(bin.path().join("ted.failed")).unwrap(),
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
        record_installed(state.path(), &tools).unwrap();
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
        record_installed(state.path(), &tools).unwrap();
        write_pending(state.path(), &now());
        write_result(state.path(), "done", "v2", None);
        assert!(pending(state.path()).is_some());
        let _ = reopen_verified(
            state.path(),
            &tools[0].1,
            Path::new("ted.toml"),
            Path::new("."),
            "v2",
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
        for state in ["applying", "done"] {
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
        backup_entries(dir.path(), &tools, Some("v1")).unwrap();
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
        mark_helper_started(dir.path());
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
        record_installed(state.path(), &tools).unwrap();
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
        let result = wait_healthy(
            state.path(),
            &mut child,
            Duration::from_millis(300),
            Duration::from_secs(60),
            Duration::from_millis(400),
        );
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
        let opener = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            let lock = crate::file_lock::FileLock::try_acquire_desktop(&path)
                .unwrap()
                .unwrap();
            std::thread::sleep(Duration::from_secs(3));
            drop(lock);
        });
        let result = wait_healthy(
            state.path(),
            &mut slow,
            Duration::from_millis(500),
            Duration::from_secs(10),
            Duration::from_millis(300),
        );
        assert!(result.is_ok(), "{result:?}");
        let _ = slow.kill();
        opener.join().unwrap();
        let mut stuck = sleeper();
        let timeout = wait_healthy(
            state.path(),
            &mut stuck,
            Duration::from_millis(300),
            Duration::from_millis(700),
            Duration::from_millis(300),
        );
        assert!(timeout.unwrap_err().contains("hâlâ çalışıyordu"));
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
        let dropper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            drop(lock);
        });
        let result = wait_healthy(
            state.path(),
            &mut child,
            Duration::from_secs(3),
            Duration::from_secs(1),
            Duration::from_millis(300),
        );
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
        record_installed(state.path(), &[("ted", ted.clone())]).unwrap();
        write_result(state.path(), "applying", "v2", None);
        let status = reopen_verified(
            state.path(),
            &ted,
            Path::new("ted.toml"),
            Path::new("."),
            "v2",
            Timing {
                settle: Duration::from_millis(200),
                give_up: Duration::from_millis(1500),
                grace: Duration::from_millis(300),
            },
        );
        assert_eq!(status.state, "rolled_back", "{status:?}");
        assert!(status.detail.unwrap().contains("hâlâ çalışıyordu"));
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
        record_installed(state.path(), &tools).unwrap();
        write_result(state.path(), "applying", "v2", None);
        // The "new build" cannot be executed at all, so it never takes the lock.
        let status = reopen_verified(
            state.path(),
            &tools[0].1,
            Path::new("ted.toml"),
            Path::new("."),
            "v2",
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
        record_installed(state.path(), &tools).unwrap();
        std::fs::remove_file(state.path().join(BACKUP_DIR).join("ted.bak")).unwrap();
        write_result(state.path(), "applying", "v2", None);
        let status = reopen_verified(
            state.path(),
            &tools[0].1,
            Path::new("ted.toml"),
            Path::new("."),
            "v2",
            Timing {
                settle: Duration::from_millis(200),
                give_up: Duration::from_millis(400),
                grace: Duration::from_millis(200),
            },
        );
        assert_eq!(status.state, "rollback_failed");
        assert!(status.detail.unwrap().contains("elle geri yükleyin"));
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
}
