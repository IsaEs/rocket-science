//! State-file publication without opening a pre-existing temp or destination
//! for writing. Directory capabilities pin the rename to a particular opened
//! directory. Identity checks detect ordinary races; they are not a lease
//! against a malicious same-user process that can rename files at any instant.
use anyhow::{Context, Result, ensure};
use cap_fs_ext::{FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, Metadata, OpenOptions},
};
use std::{
    ffi::OsStr,
    io::{ErrorKind, Write},
    path::Path,
};

pub(crate) type Identity = (u64, u64);

pub(crate) fn identity(meta: &Metadata) -> Identity {
    (meta.dev(), meta.ino())
}

pub(crate) fn regular_identity(meta: &Metadata) -> Result<Identity> {
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink() && meta.nlink() == 1,
        "State file is not a single-link regular file"
    );
    #[cfg(windows)]
    ensure!(
        cap_std::fs::MetadataExt::file_attributes(meta) & 0x400 == 0,
        "State file is a reparse point"
    );
    Ok(identity(meta))
}

pub(crate) fn leaf_identity(dir: &Dir, name: &OsStr) -> Result<Option<Identity>> {
    match dir.symlink_metadata(name) {
        Ok(meta) => Ok(Some(regular_identity(&meta)?)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Never truncates a pre-existing name, even if it is a symlink/hardlink.
/// On a partial write, leave the exclusive archive for manual recovery;
/// for a random staging leaf only remove the exact identity we created.
fn create_exclusive(
    dir: &Dir,
    name: &OsStr,
    bytes: &[u8],
    cleanup_partial: bool,
) -> Result<Identity> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).follow(FollowSymlinks::No);
    let mut file = dir
        .open_with(name, &opts)
        .context("Cannot create exclusive state file")?;
    let initial = regular_identity(&file.metadata()?)?;
    let result = (|| -> Result<()> {
        ensure!(
            leaf_identity(dir, name)? == Some(initial),
            "New state file identity changed"
        );
        file.write_all(bytes)?;
        file.sync_all()?;
        let meta = file.metadata()?;
        ensure!(
            regular_identity(&meta)? == initial
                && meta.len() == bytes.len() as u64
                && leaf_identity(dir, name)? == Some(initial),
            "Written state file identity or length changed"
        );
        Ok(())
    })();
    drop(file);
    if let Err(e) = result {
        if cleanup_partial && leaf_identity(dir, name).ok() == Some(Some(initial)) {
            let _ = dir.remove_file(name);
        }
        return Err(e);
    }
    Ok(initial)
}

pub(crate) fn write_new(dir: &Dir, name: &OsStr, bytes: &[u8]) -> Result<Identity> {
    create_exclusive(dir, name, bytes, false)
}

pub(crate) struct Staged<'a> {
    dir: &'a Dir,
    name: String,
    identity: Identity,
    bytes: u64,
}

impl<'a> Staged<'a> {
    pub(crate) fn new(dir: &'a Dir, bytes: &[u8]) -> Result<Self> {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|e| anyhow::anyhow!("Random state temp name: {e}"))?;
        let name = format!(
            ".ted-state-{}.tmp",
            nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let identity = create_exclusive(dir, OsStr::new(&name), bytes, true)?;
        Ok(Self {
            dir,
            name,
            identity,
            bytes: bytes.len() as u64,
        })
    }

    /// A single-file replace; caller must still serialize writes and recheck
    /// its recorded state. No destination leaf is ever opened for writing.
    pub(crate) fn publish(self, name: &OsStr, expected: Option<Identity>) -> Result<Identity> {
        let meta = self.dir.symlink_metadata(&self.name)?;
        ensure!(
            regular_identity(&meta)? == self.identity && meta.len() == self.bytes,
            "Staged state file changed before replacement"
        );
        ensure!(
            leaf_identity(self.dir, name)? == expected,
            "State file identity changed before replacement"
        );
        self.dir
            .rename(&self.name, self.dir, name)
            .context("Cannot replace state file")?;
        let published = self.dir.symlink_metadata(name)?;
        ensure!(
            regular_identity(&published)? == self.identity && published.len() == self.bytes,
            "State file replacement could not be verified; inspect recovery files"
        );
        Ok(self.identity)
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        // Do not delete a name that no longer denotes our own staging file.
        if leaf_identity(self.dir, OsStr::new(&self.name)).ok() == Some(Some(self.identity)) {
            let _ = self.dir.remove_file(&self.name);
        }
    }
}

/// Generic existing work writer: retain configured parent alias support and
/// directory creation; never reuse the historical predictable .tmp name.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path.file_name().context("State file has no name")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let dir = Dir::open_ambient_dir(parent, ambient_authority())?;
    let dir_identity = identity(&dir.dir_metadata()?);
    let expected = leaf_identity(&dir, name)?;
    let staged = Staged::new(&dir, bytes)?;
    let named_dir = Dir::open_ambient_dir(parent, ambient_authority())?;
    ensure!(
        identity(&named_dir.dir_metadata()?) == dir_identity,
        "State directory changed before replacement"
    );
    staged.publish(name, expected)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_writer_keeps_old_temp_and_refuses_linked_destination() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let path = state.join("work.json");
        let outside = temp.path().join("sentinel");
        std::fs::write(&outside, b"untouched").unwrap();
        std::fs::hard_link(&outside, state.join("work.tmp")).unwrap();
        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(std::fs::read(&outside).unwrap(), b"untouched");
        assert_eq!(std::fs::read(state.join("work.tmp")).unwrap(), b"untouched");
        std::fs::remove_file(&path).unwrap();
        std::fs::hard_link(&outside, &path).unwrap();
        assert!(write_atomic(&path, b"must not truncate").is_err());
        assert_eq!(std::fs::read(&outside).unwrap(), b"untouched");
        assert_eq!(std::fs::read(&path).unwrap(), b"untouched");
        assert_eq!(std::fs::read_dir(&state).unwrap().count(), 2);
    }

    #[test]
    fn staged_identity_change_does_not_replace_destination_or_delete_unknown_leaf() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let dest = OsStr::new("work.json");
        let old = write_new(&dir, dest, b"old").unwrap();
        let stage = Staged::new(&dir, b"new").unwrap();
        let replaced_name = stage.name.clone();
        dir.rename(&replaced_name, &dir, "original-stage").unwrap();
        write_new(&dir, OsStr::new(&replaced_name), b"other").unwrap();
        assert!(stage.publish(dest, Some(old)).is_err());
        assert_eq!(dir.read(dest).unwrap(), b"old");
        assert_eq!(dir.read(&replaced_name).unwrap(), b"other");
        assert_eq!(dir.read("original-stage").unwrap(), b"new");
    }

    #[test]
    fn destination_identity_change_refuses_and_removes_only_owned_stage() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let dest = OsStr::new("work.json");
        let old = write_new(&dir, dest, b"old").unwrap();
        let stage = Staged::new(&dir, b"new").unwrap();
        let stage_name = stage.name.clone();
        dir.rename(dest, &dir, "old").unwrap();
        write_new(&dir, dest, b"other").unwrap();
        assert!(stage.publish(dest, Some(old)).is_err());
        assert_eq!(dir.read(dest).unwrap(), b"other");
        assert!(dir.symlink_metadata(&stage_name).is_err());
    }
}
