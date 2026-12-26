//! Exclusive lock files shared by every ted process on the same `state_dir` (desktop
//! daemon, CLI, MCP). The operating system drops a lock when its process ends, so a
//! lock that can be taken again means its holder is gone.

use anyhow::{Context, Result};
use fs2::FileExt;
use std::{fs, path::Path};

pub struct FileLock(fs::File);

fn open(path: &Path) -> Result<fs::File> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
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
        let file = open(path)?;
        match FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(Self(file))),
            Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(None),
            Err(e) => Err(e).with_context(|| format!("Cannot lock {}", path.display())),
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
