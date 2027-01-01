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

/// `waiting` (helper started), `applying`, `done`, `failed`, `rolled_back`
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
    if pending(state_dir).is_some() {
        return Err("ertelendi: başka bir güncelleme bekliyor".into());
    }
    crate::terminal_host::gate_decision(&crate::terminal_host::status(state_dir))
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
                    "TED zamanında kapanmadı; güncelleme yapılmadı, mevcut sürüm çalışmaya devam eder"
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
        Ok(report
            .tools
            .iter()
            .find(|t| t.result.starts_with("failed"))
            .map(|t| format!("{}: {}", t.tool, t.result)))
    })();
    let _ = std::fs::remove_file(state_dir.join(PENDING));
    let (state, detail) = match outcome {
        Ok(None) => ("done", None),
        Ok(Some(failed)) => ("failed", Some(failed)),
        Err(e) => ("failed", Some(format!("{e:#}"))),
    };
    write_result(state_dir, state, &tag, detail);
    Ok(last_result(state_dir).expect("result just written"))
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

#[derive(Debug, Serialize, Deserialize)]
struct BackupEntry {
    tool: String,
    path: PathBuf,
    sha256: String,
    file: String,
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

/// Puts every backed-up file back. Each restore is verified by SHA-256; the
/// failed build is kept next to the target as `*.failed`. Returns the restored
/// tools, or every problem at once (including where the backup lives).
pub fn restore_backup(state_dir: &Path) -> std::result::Result<Vec<String>, String> {
    let dir = state_dir.join(BACKUP_DIR);
    let backup: Backup = std::fs::read(dir.join("backup.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| format!("yedek kaydı okunamadı ({})", dir.display()))?;
    let mut restored = Vec::new();
    let mut problems = Vec::new();
    for e in backup.entries.iter().rev() {
        let source = dir.join(&e.file);
        let step = || -> Result<bool> {
            if sha_file(&source)? != e.sha256 {
                bail!("yedek dosyası bozulmuş");
            }
            if e.path.is_file() && sha_file(&e.path)? == e.sha256 {
                return Ok(false); // nothing to undo for this tool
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
                "Yeni sürüm ({tag}) çalışmadı: {reason}. Geri alma BAŞARISIZ: {problem}. TED yeniden açılmadı; yedekten elle geri yükleyin."
            )),
        ),
    }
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
                requested_at: "now".into(),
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
