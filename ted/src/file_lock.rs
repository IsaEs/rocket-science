//! Exclusive lock files shared by every ted process on the same `state_dir` (desktop
//! daemon, CLI, MCP). The operating system drops a lock when its process ends, so a
//! lock that can be taken again means its holder is gone.
//!
//! Explicitly unlock before closing: on Unix, a concurrently forked child can
//! temporarily inherit the open file description until exec, even with CLOEXEC.
//! Relying on closing the owner's File alone can leave flock contended after the
//! critical section ended, and falsely fail a subsequent independent action.

use anyhow::{Context, Result};
use fs2::FileExt;
use std::{fs, path::Path};

pub struct FileLock(fs::File);

fn open(path: &Path) -> Result<fs::File> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    open_in_existing_dir(path)
}

fn open_in_existing_dir(path: &Path) -> Result<fs::File> {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .with_context(|| format!("Cannot open lock file {}", path.display()))
}

impl FileLock {
    /// Takes the lock, or `None` when another holder (this process or another) has it.
    pub fn try_acquire(path: &Path) -> Result<Option<Self>> {
        Self::try_from_file(open(path)?).with_context(|| format!("Cannot lock {}", path.display()))
    }

    /// Same exclusive acquisition, without creating an absent directory.
    /// Review-session paths already passed their caller's checks; a missing
    /// directory must not be silently recreated. The desktop probe similarly
    /// must not create a state directory merely by checking it.
    pub fn try_acquire_in_existing_dir(path: &Path) -> Result<Option<Self>> {
        Self::try_from_file(open_in_existing_dir(path)?)
            .with_context(|| format!("Cannot lock {}", path.display()))
    }

    // Only fresh, independently opened descriptors enter this private helper.
    // A duplicate of the owner's descriptor cannot become a second guard.
    fn try_from_file(file: fs::File) -> std::io::Result<Option<Self>> {
        match FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(Self(file))),
            Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Waits for the lock. Only for short critical sections with no network calls.
    pub fn acquire(path: &Path) -> Result<Self> {
        let file = open(path)?;
        FileExt::lock_exclusive(&file)
            .with_context(|| format!("Cannot lock {}", path.display()))?;
        Ok(Self(file))
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A separate process tests the kernel-level ownership, not a mock or
    // same-process mutex. No global environment is changed by the parent.
    #[test]
    fn child_lock_probe() {
        let Some(path) = std::env::var_os("TED_TEST_FILE_LOCK_PROBE_PATH") else {
            return;
        };
        let expected = std::env::var("TED_TEST_FILE_LOCK_PROBE_EXPECTED").unwrap();
        assert_eq!(
            FileLock::try_acquire(Path::new(&path)).unwrap().is_some(),
            expected == "free"
        );
    }

    #[test]
    fn lock_owner_refuses_other_process_then_releases() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cross-process.lock");
        let probe = |expected: &str| {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "file_lock::tests::child_lock_probe",
                    "--nocapture",
                ])
                .env("TED_TEST_FILE_LOCK_PROBE_PATH", &path)
                .env("TED_TEST_FILE_LOCK_PROBE_EXPECTED", expected)
                .output()
                .unwrap();
            assert!(
                child.status.success(),
                "child lock probe {expected} failed: {} {}",
                String::from_utf8_lossy(&child.stdout),
                String::from_utf8_lossy(&child.stderr)
            );
            assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
        };
        let owner = FileLock::try_acquire(&path).unwrap().unwrap();
        probe("held");
        drop(owner);
        probe("free");
    }

    #[cfg(unix)]
    #[test]
    fn explicit_unlock_releases_even_when_a_fork_inherited_the_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inherited.lock");

        // dup is the same open file description a fork temporarily inherits.
        // Deterministically reproduce the raw File close bug, without forking
        // a multithreaded test process or relying on a timing race.
        let raw = open(&path).unwrap();
        FileExt::try_lock_exclusive(&raw).unwrap();
        let inherited = raw.try_clone().unwrap();
        drop(raw);
        assert!(FileLock::try_acquire(&path).unwrap().is_none());
        // Explicit cleanup even if another test happened to fork while the
        // raw descriptor was open; the demonstration itself must not flake.
        FileExt::unlock(&inherited).unwrap();
        drop(inherited);

        let owner = FileLock::try_acquire(&path).unwrap().unwrap();
        let inherited = owner.0.try_clone().unwrap();
        // Another acquisition cannot unlock the owner. Only the real guard
        // has Drop's explicit unlock, not an unsuccessful contender or clone.
        assert!(FileLock::try_acquire(&path).unwrap().is_none());
        drop(owner);
        let next = FileLock::try_acquire(&path).unwrap().unwrap();
        assert!(FileLock::try_acquire(&path).unwrap().is_none());
        drop(inherited);
        assert!(FileLock::try_acquire(&path).unwrap().is_none());
        drop(next);
        assert!(FileLock::try_acquire(&path).unwrap().is_some());
    }

    #[test]
    fn existing_directory_probe_does_not_create_a_missing_parent() {
        let dir = tempfile::tempdir().unwrap();
        let absent = dir.path().join("absent");
        let path = absent.join("lock");
        assert!(FileLock::try_acquire_in_existing_dir(&path).is_err());
        assert!(!absent.exists());
        let guard = FileLock::try_acquire(&path).unwrap().unwrap();
        assert!(
            FileLock::try_acquire_in_existing_dir(&path)
                .unwrap()
                .is_none()
        );
        drop(guard);
        assert!(
            FileLock::try_acquire_in_existing_dir(&path)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_held_lock_is_refused_until_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.lock");
        let first = FileLock::try_acquire(&path).unwrap().unwrap();
        assert!(FileLock::try_acquire(&path).unwrap().is_none());
        drop(first);
        assert!(FileLock::try_acquire(&path).unwrap().is_some());
    }
}
