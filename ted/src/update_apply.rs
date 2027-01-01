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

/// `waiting` (helper started), `applying`, `done`, `failed`.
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
pub fn reopen(target_exe: &Path, config: &Path, cwd: &Path) -> Result<()> {
    detached(target_exe)
        .arg("desktop")
        .arg("--config")
        .arg(config)
        .arg("--cwd")
        .arg(cwd)
        .spawn()
        .with_context(|| format!("Cannot start {}", target_exe.display()))?;
    Ok(())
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
