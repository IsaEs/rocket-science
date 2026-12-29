//! Conservative external-dispatch observations. A marker is created and
//! synced *before* an external provider spawn, and never automatically
//! cleared. It is not a process identity, exit proof, or authenticated actor.
//! It only fences cooperating E2 admissions in this configured state root.
use crate::{
    atomic_file,
    file_lock::FileLock,
    handoff_snapshot::{OrdinaryCheckout, ordinary_checkout},
    radar_bridge::valid_issue_key,
};
use anyhow::{Context, Result, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, Metadata, OpenOptions},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

const LOCK: &str = "handoff-external-admission.lock";
const DIR: &str = "handoff-external-attempts";
const MAX_MARKERS: usize = 128;
const MAX_BYTES: usize = 32 * 1024;

fn no_link_dir(meta: &Metadata) -> bool {
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    if cap_std::fs::MetadataExt::file_attributes(meta) & 0x400 != 0 {
        return false;
    }
    true
}

fn child_dir(parent: &Dir, name: &OsStr) -> Result<Dir> {
    let before = parent.symlink_metadata(name)?;
    ensure!(
        no_link_dir(&before),
        "External admission directory is linked or invalid"
    );
    let dir = parent.open_dir_nofollow(name)?;
    let opened = dir.dir_metadata()?;
    ensure!(
        no_link_dir(&opened) && atomic_file::identity(&before) == atomic_file::identity(&opened),
        "External admission directory identity changed"
    );
    Ok(dir)
}

// Same trusted configured ancestor boundary as handoff_recovery.
fn open_root(root: &Path) -> Result<Dir> {
    let name = root.file_name().context("State root missing name")?;
    let parent = root
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = Dir::open_ambient_dir(std::fs::canonicalize(parent)?, ambient_authority())?;
    child_dir(&parent, name)
}

pub(crate) struct Admission {
    root: PathBuf,
    dir: Dir,
    lock_id: atomic_file::Identity,
    _lock: FileLock,
}

impl Admission {
    /// Lock order: external admission -> checkout -> Claude UUID -> issue.
    /// All cooperating E2 creation/claim/rollback paths take this root-local
    /// OS lock before their checkout lock. No provider wait or network call.
    pub(crate) fn acquire(root: &Path) -> Result<Self> {
        let dir = open_root(root)?;
        let name = OsStr::new(LOCK);
        // Check existing linked leaves before opening; no truncation.
        atomic_file::leaf_identity(&dir, name)?;
        let mut opts = OpenOptions::new();
        opts.read(true)
            .write(true)
            .create(true)
            .follow(FollowSymlinks::No);
        let file = dir.open_with(name, &opts)?;
        let lock_id = atomic_file::regular_identity(&file.metadata()?)?;
        let lock = FileLock::acquire_from_file(file.into_std())?;
        let admission = Self {
            root: root.into(),
            dir,
            lock_id,
            _lock: lock,
        };
        admission.recheck()?;
        Ok(admission)
    }

    fn recheck(&self) -> Result<()> {
        let named = open_root(&self.root)?;
        ensure!(
            atomic_file::identity(&named.dir_metadata()?)
                == atomic_file::identity(&self.dir.dir_metadata()?)
                && atomic_file::leaf_identity(&self.dir, OsStr::new(LOCK))? == Some(self.lock_id),
            "External admission root or lock changed"
        );
        Ok(())
    }

    fn marker_dir(&self, create: bool) -> Result<Option<Dir>> {
        self.recheck()?;
        let name = OsStr::new(DIR);
        match self.dir.symlink_metadata(name) {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound && create => {
                match self.dir.create_dir(name) {
                    Ok(()) => {}
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        child_dir(&self.dir, name).map(Some)
    }

    fn check_marker_dir(&self, dir: &Dir) -> Result<()> {
        self.recheck()?;
        let named = child_dir(&self.dir, OsStr::new(DIR))?;
        ensure!(
            atomic_file::identity(&named.dir_metadata()?)
                == atomic_file::identity(&dir.dir_metadata()?),
            "External admission marker directory changed"
        );
        Ok(())
    }

    /// Must be called before dispatch, while ordinary checkout admission is
    /// still held. Exact repeat is idempotent. Never deletes or overwrites
    /// an attempt, including a failed or interrupted spawn.
    pub(crate) fn record(
        &self,
        key: &str,
        id: &str,
        uuid: &str,
        provider: &str,
        identity: &OrdinaryCheckout,
    ) -> Result<()> {
        let marker = Marker {
            version: 1,
            key: key.into(),
            record_id: id.into(),
            provider: provider.into(),
            uuid: uuid.into(),
            scope: Scope::from(identity),
        };
        marker.validate()?;
        let bytes = serde_json::to_vec(&marker)?;
        ensure!(
            bytes.len() <= MAX_BYTES,
            "External attempt record exceeds bound"
        );
        let name = marker.name()?;
        let dir = self
            .marker_dir(true)?
            .context("External attempt store missing")?;
        let records = read_all(&dir)?;
        self.check_marker_dir(&dir)?;
        if let Some(old) = records.iter().find(|r| r.name == name) {
            ensure!(old.marker == marker, "External attempt identity collision");
            return Ok(());
        }
        ensure!(
            records.len() < MAX_MARKERS,
            "External attempt store full; manual recovery required"
        );
        // File sync occurs in write_new. A process crash after this persists
        // conservative unknown evidence; an incomplete file fails closed.
        // No claim about power-loss directory durability is made.
        let written = atomic_file::write_new(&dir, OsStr::new(&name), &bytes)
            .context("External attempt reservation could not be persisted; dispatch refused")?;
        let actual = read_marker(&dir, &name)?;
        ensure!(
            actual.identity == written && actual.marker == marker && actual.bytes == bytes,
            "External attempt reservation verification failed; dispatch refused"
        );
        self.check_marker_dir(&dir)?;
        Ok(())
    }

    /// This is an admission refusal, not positive exclusivity or proof that a
    /// disjoint external process cannot visit another arbitrary path.
    pub(crate) fn deny_overlap(&self, top: &Path) -> Result<()> {
        let target = ordinary_checkout(Some(top))?;
        let OrdinaryCheckout::Git {
            top: target_path,
            top_id: target_id,
            ..
        } = target
        else {
            anyhow::bail!("Handoff target checkout unresolved")
        };
        ensure!(
            target_path == top,
            "Handoff checkout changed during external admission"
        );
        let Some(dir) = self.marker_dir(false)? else {
            return Ok(());
        };
        for row in read_all(&dir)? {
            let actual = ordinary_checkout(Some(row.marker.scope.path()))
                .context("Unresolved external attempt scope; handoff held for manual recovery")?;
            let scope = Scope::from(&actual);
            ensure!(
                scope == row.marker.scope,
                "External attempt scope changed; handoff held for manual recovery"
            );
            if scope.id() == target_id || overlap(scope.path(), &target_path) {
                anyhow::bail!(
                    "External ordinary launch attempt {}/{} may still own checkout; handoff held for manual recovery",
                    row.marker.key,
                    row.marker.record_id
                );
            }
        }
        self.check_marker_dir(&dir)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Scope {
    Git { path: PathBuf, id: (u64, u64) },
    NonGit { path: PathBuf, id: (u64, u64) },
}

impl From<&OrdinaryCheckout> for Scope {
    fn from(value: &OrdinaryCheckout) -> Self {
        match value {
            OrdinaryCheckout::Git { top, top_id, .. } => Self::Git {
                path: top.clone(),
                id: *top_id,
            },
            OrdinaryCheckout::NonGit { cwd, cwd_id, .. } => Self::NonGit {
                path: cwd.clone(),
                id: *cwd_id,
            },
        }
    }
}

impl Scope {
    fn path(&self) -> &Path {
        match self {
            Self::Git { path, .. } | Self::NonGit { path, .. } => path,
        }
    }
    fn id(&self) -> (u64, u64) {
        match self {
            Self::Git { id, .. } | Self::NonGit { id, .. } => *id,
        }
    }
}

pub(crate) fn overlap(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        // Canonical paths normally preserve spelling; also compare folded
        // components conservatively on case-insensitive VDI filesystems.
        let folded = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        let (a, b) = (folded(a), folded(b));
        a.starts_with(&b) || b.starts_with(&a)
    }
    #[cfg(not(windows))]
    {
        a.starts_with(b) || b.starts_with(a)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    version: u8,
    key: String,
    record_id: String,
    provider: String,
    uuid: String,
    scope: Scope,
}
impl Marker {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && self.key.len() <= 80
                && valid_issue_key(&self.key)
                && self
                    .record_id
                    .strip_prefix('s')
                    .is_some_and(|s| !s.is_empty()
                        && s.len() <= 10
                        && s.bytes().all(|b| b.is_ascii_digit()))
                && matches!(self.provider.as_str(), "claude" | "copilot")
                && !self.uuid.is_empty()
                && self.uuid.len() <= 256
                && !self.uuid.chars().any(char::is_control)
                && self.scope.path().is_absolute(),
            "Invalid external attempt record"
        );
        Ok(())
    }
    fn name(&self) -> Result<String> {
        let digest = Sha256::digest(serde_json::to_vec(self)?);
        Ok(format!("{digest:x}.json"))
    }
}

struct Row {
    name: String,
    identity: atomic_file::Identity,
    bytes: Vec<u8>,
    marker: Marker,
}
fn read_marker(dir: &Dir, name: &str) -> Result<Row> {
    ensure!(
        name.strip_suffix(".json")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
        "Unexpected external attempt store entry"
    );
    let before = dir.symlink_metadata(name)?;
    let identity = atomic_file::regular_identity(&before)?;
    ensure!(
        before.len() <= MAX_BYTES as u64,
        "External attempt record too large"
    );
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    let file = dir.open_with(name, &opts)?;
    ensure!(
        atomic_file::regular_identity(&file.metadata()?)? == identity,
        "External attempt record identity changed"
    );
    let mut bytes = vec![];
    (&file)
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    ensure!(
        bytes.len() <= MAX_BYTES
            && after.len() == bytes.len() as u64
            && atomic_file::regular_identity(&after)? == identity
            && atomic_file::leaf_identity(dir, OsStr::new(name))? == Some(identity)
            && after.modified()? == before.modified()?,
        "External attempt record changed while reading"
    );
    let marker: Marker = serde_json::from_slice(&bytes).map_err(|_| {
        anyhow::anyhow!("Corrupt external attempt record; manual recovery required")
    })?;
    marker.validate()?;
    ensure!(
        marker.name()? == name,
        "External attempt record key mismatch"
    );
    Ok(Row {
        name: name.into(),
        identity,
        bytes,
        marker,
    })
}
fn read_all(dir: &Dir) -> Result<Vec<Row>> {
    let mut rows = vec![];
    for entry in dir.entries()? {
        ensure!(
            rows.len() < MAX_MARKERS,
            "External attempt store exceeds bound; manual recovery required"
        );
        let name = entry?
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid external attempt store entry"))?;
        rows.push(read_marker(dir, &name)?);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_store_never_discards_existing_attempt_and_exact_repeat_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("state");
        let cwd = temp.path().join("cwd");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&cwd).unwrap();
        let identity = ordinary_checkout(Some(&cwd)).unwrap();
        let admission = Admission::acquire(&root).unwrap();
        let dir = admission.marker_dir(true).unwrap().unwrap();
        // Populate the exact bound directly with valid exclusive records.
        for index in 0..MAX_MARKERS {
            let marker = Marker {
                version: 1,
                key: "DEMO-1".into(),
                record_id: "s1".into(),
                provider: "copilot".into(),
                uuid: format!("fixture-{index}"),
                scope: Scope::from(&identity),
            };
            atomic_file::write_new(
                &dir,
                OsStr::new(&marker.name().unwrap()),
                &serde_json::to_vec(&marker).unwrap(),
            )
            .unwrap();
        }
        let before = read_all(&dir).unwrap();
        admission
            .record("DEMO-1", "s1", "fixture-0", "copilot", &identity)
            .unwrap();
        assert!(
            admission
                .record("DEMO-1", "s1", "excess", "copilot", &identity)
                .is_err()
        );
        let after = read_all(&dir).unwrap();
        assert_eq!(before.len(), MAX_MARKERS);
        assert_eq!(after.len(), MAX_MARKERS);
        for row in before {
            assert!(
                after.iter().any(|a| a.name == row.name
                    && a.identity == row.identity
                    && a.bytes == row.bytes)
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn linked_attempt_directory_and_lock_refuse_without_external_write() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("state");
        let outside = temp.path().join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let sentinel = outside.join("sentinel");
        std::fs::write(&sentinel, b"untouched").unwrap();
        std::os::unix::fs::symlink(&sentinel, root.join(LOCK)).unwrap();
        assert!(Admission::acquire(&root).is_err());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"untouched");
        std::fs::remove_file(root.join(LOCK)).unwrap();
        let admission = Admission::acquire(&root).unwrap();
        std::os::unix::fs::symlink(&outside, root.join(DIR)).unwrap();
        let identity = ordinary_checkout(Some(&outside)).unwrap();
        assert!(
            admission
                .record("DEMO-1", "s1", "fixture", "copilot", &identity)
                .is_err()
        );
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"untouched");
    }
}
