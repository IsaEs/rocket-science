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

/// Another holder owns the claim and nothing was done, so the same request may simply be
/// repeated. A type, not a message: callers recognise it with `downcast_ref`, also under
/// added context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy(pub &'static str);

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Busy {}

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

    // Callers must pass fresh, independently opened descriptors.
    // A duplicate of the owner's descriptor cannot become a second guard.
    pub(crate) fn try_from_file(file: fs::File) -> std::io::Result<Option<Self>> {
        match FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(Self(file))),
            Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The desktop and conservative updater share this exact state-local lock.
    /// Create/open it in one operation: a missing file is not proof that a
    /// first desktop launch cannot race the updater. Existing older builds
    /// lock the same ordinary `desktop.lock` file with fs2.
    pub fn try_acquire_desktop(state: &Path) -> Result<Option<Self>> {
        Self::try_acquire_state_leaf(state, "desktop.lock")
    }

    /// Held for the whole life of the in-app update helper, so that a leftover
    /// request can be told apart from one whose owner is still running.
    ///
    /// The lock must die with the helper, never be carried into the TED it reopens,
    /// so its handle is explicitly marked non-inheritable on Windows.
    pub fn try_acquire_update_helper(state: &Path) -> Result<Option<Self>> {
        let lock = Self::try_acquire_state_leaf(state, "update-helper.lock")?;
        #[cfg(windows)]
        if let Some(lock) = &lock {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
            // SAFETY: a valid handle owned by `lock`; only its inherit flag changes.
            let ok =
                unsafe { SetHandleInformation(lock.0.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) };
            anyhow::ensure!(ok != 0, "Yardımcı kilidi devralınamaz yapılamadı");
        }
        Ok(lock)
    }

    /// Serializes admission of an in-app update request (gate check, result and
    /// request creation, cancellation). Held briefly, never across a spawn.
    pub fn try_acquire_update_request(state: &Path) -> Result<Option<Self>> {
        Self::try_acquire_state_leaf(state, "update-request.lock")
    }

    /// Cooperating terminal starts and the bundle updater use a second lock.
    /// It must be independent of desktop.lock: the desktop holds that lease
    /// while requesting a spawn from another (host) process.
    pub(crate) fn try_acquire_terminal_admission(state: &Path) -> Result<Option<Self>> {
        Self::try_acquire_state_leaf(state, "terminal-admission.lock")
    }

    fn try_acquire_state_leaf(state: &Path, name: &'static str) -> Result<Option<Self>> {
        use cap_fs_ext::{FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
        use cap_std::{
            ambient_authority,
            fs::{Dir, Metadata, OpenOptions},
        };
        fn plain(meta: &Metadata) -> bool {
            if !meta.is_file() || meta.file_type().is_symlink() || meta.nlink() != 1 {
                return false;
            }
            #[cfg(windows)]
            if cap_std::fs::MetadataExt::file_attributes(meta) & 0x400 != 0 {
                return false;
            }
            true
        }
        // The configured state directory may intentionally use an alias; pin
        // its opened directory, and never follow a linked lock-file leaf.
        fs::create_dir_all(state).context("Cannot create TED state directory")?;
        let dir = Dir::open_ambient_dir(state, ambient_authority())?;
        match dir.symlink_metadata(name) {
            Ok(meta) if !plain(&meta) => anyhow::bail!("Invalid {name} file"),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut opts = OpenOptions::new();
        opts.read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .follow(FollowSymlinks::No);
        let file = dir.open_with(name, &opts)?;
        let initial = file.metadata()?;
        anyhow::ensure!(plain(&initial), "Invalid opened {name} file");
        let Some(lock) = Self::try_from_file(file.into_std())? else {
            return Ok(None);
        };
        let named = dir.symlink_metadata(name)?;
        anyhow::ensure!(
            plain(&named) && (initial.dev(), initial.ino()) == (named.dev(), named.ino()),
            "{name} identity changed"
        );
        let opened_dir = dir.dir_metadata()?;
        let current_dir = Dir::open_ambient_dir(state, ambient_authority())?.dir_metadata()?;
        anyhow::ensure!(
            (opened_dir.dev(), opened_dir.ino()) == (current_dir.dev(), current_dir.ino()),
            "TED state directory identity changed"
        );
        Ok(Some(lock))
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

    #[test]
    fn desktop_lock_first_creation_blocks_legacy_process_and_releases() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("not-created-yet");
        let lock = FileLock::try_acquire_desktop(&state).unwrap().unwrap();
        let path = state.join("desktop.lock");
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
                "legacy probe {expected} failed: {}",
                String::from_utf8_lossy(&child.stdout)
            );
        };
        probe("held");
        drop(lock);
        probe("free");
        assert!(FileLock::try_acquire_desktop(&state).unwrap().is_some());
    }

    #[test]
    fn desktop_lock_refuses_nonregular_or_linked_destination() {
        let state = tempfile::tempdir().unwrap();
        let path = state.path().join("desktop.lock");
        fs::create_dir(&path).unwrap();
        assert!(FileLock::try_acquire_desktop(state.path()).is_err());
        fs::remove_dir(&path).unwrap();
        let other = state.path().join("unrelated");
        fs::write(&other, b"preserve").unwrap();
        fs::hard_link(&other, &path).unwrap();
        assert!(FileLock::try_acquire_desktop(state.path()).is_err());
        fs::remove_file(&path).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, &path).unwrap();
            assert!(FileLock::try_acquire_desktop(state.path()).is_err());
        }
        assert_eq!(fs::read(&other).unwrap(), b"preserve");
    }

    #[test]
    fn terminal_admission_is_independent_and_refuses_linked_leaf() {
        let state = tempfile::tempdir().unwrap();
        let desktop = FileLock::try_acquire_desktop(state.path())
            .unwrap()
            .unwrap();
        let guard = FileLock::try_acquire_terminal_admission(state.path())
            .unwrap()
            .unwrap();
        assert!(
            FileLock::try_acquire_terminal_admission(state.path())
                .unwrap()
                .is_none()
        );
        drop(guard);
        drop(desktop);
        let path = state.path().join("terminal-admission.lock");
        fs::remove_file(&path).unwrap();
        let other = state.path().join("unrelated");
        fs::write(&other, b"preserve").unwrap();
        fs::hard_link(&other, &path).unwrap();
        assert!(FileLock::try_acquire_terminal_admission(state.path()).is_err());
        fs::remove_file(&path).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, &path).unwrap();
            assert!(FileLock::try_acquire_terminal_admission(state.path()).is_err());
        }
        assert_eq!(fs::read(other).unwrap(), b"preserve");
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
