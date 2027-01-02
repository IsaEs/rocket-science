//! TED-only cooperative bundle update. All existing targets are identified,
//! locked and staged before the first replacement. Synchronous errors restore
//! only exact owned artifacts; a crash/power loss or an unverified rollback
//! remains a manual partial recovery condition, never a claim of atomicity.
//! The caller must hold the existing closed-desktop/terminal UpdateGuard.
use super::*;
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, Metadata, OpenOptions},
};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs,
    io::{ErrorKind, Read, Write},
};

mod prepared;
pub(crate) use prepared::{
    PreparedStatus, StaleCache, leftover as prepared_leftover, prepare as prepare_downloads,
    stale as prepared_stale, status as prepared_status,
};

type Id = (u64, u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureKind {
    Refused,
    RolledBack,
    Partial,
}

#[derive(Debug)]
pub(crate) struct Failure {
    pub kind: FailureKind,
    pub detail: String,
}

impl Failure {
    fn refused(detail: String) -> Self {
        Self {
            kind: FailureKind::Refused,
            detail,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Installed {
    pub outcome: Outcome,
    pub version: String,
    /// The manifest-pinned digest this target must have once the bundle is done
    /// (the verified candidate, or the already-current original). Never read
    /// back from the disk after the swap.
    pub sha256: String,
    /// What the bundle itself measured at this target under its locks before
    /// the swap; a backup taken earlier must match it byte for byte.
    pub original_sha256: String,
}

fn id(meta: &Metadata) -> Id {
    (meta.dev(), meta.ino())
}

fn plain(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    if cap_std::fs::MetadataExt::file_attributes(meta) & 0x400 != 0 {
        return false;
    }
    true
}

fn regular(meta: &Metadata) -> bool {
    plain(meta) && meta.is_file() && meta.nlink() == 1
}

fn leaf_name_valid(name: &OsStr) -> bool {
    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<_> = name.encode_wide().collect();
        if wide.iter().any(|u| matches!(*u, 0 | 0x2f | 0x5c | 0x3a))
            || wide.last().is_some_and(|u| matches!(*u, 0x20 | 0x2e))
        {
            return false;
        }
    }
    true
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
struct Fact {
    identity: Id,
    sha256: String,
}

fn fact(dir: &Dir, name: &OsStr) -> Result<Fact> {
    bounded_fact(dir, name, MAX_ASSET as u64)
}

fn bounded_fact(dir: &Dir, name: &OsStr, limit: u64) -> Result<Fact> {
    let before = dir.symlink_metadata(name).map_err(err)?;
    if !regular(&before) || before.len() > limit {
        return Err("Güncelleme hedefi bağlantılı, geçersiz veya sınırı aşıyor".into());
    }
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    let file = dir.open_with(name, &opts).map_err(err)?;
    let opened = file.metadata().map_err(err)?;
    if !regular(&opened) || id(&opened) != id(&before) || opened.len() != before.len() {
        return Err("Güncelleme dosya kimliği değişti".into());
    }
    let mut hash = Sha256::new();
    let mut bounded = (&file).take(limit + 1);
    let count = std::io::copy(&mut bounded, &mut hash).map_err(err)?;
    let after = file.metadata().map_err(err)?;
    let named = dir.symlink_metadata(name).map_err(err)?;
    if count != opened.len()
        || !regular(&after)
        || !regular(&named)
        || id(&after) != id(&opened)
        || id(&named) != id(&opened)
        || after.len() != opened.len()
        || named.len() != opened.len()
        || after.modified().map_err(err)? != opened.modified().map_err(err)?
        || named.modified().map_err(err)? != after.modified().map_err(err)?
    {
        return Err("Güncelleme dosyası doğrulanırken değişti".into());
    }
    Ok(Fact {
        identity: id(&opened),
        sha256: format!("{:x}", hash.finalize()),
    })
}

fn absent(dir: &Dir, name: &OsStr) -> Result<()> {
    match dir.symlink_metadata(name) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Ok(_) => Err("Güncelleme kurtarma yolu zaten dolu; üzerine yazılmadı".into()),
        Err(e) => Err(err(e)),
    }
}

/// Never replace an existing destination. Both directories are already
/// pinned. Windows renames the exact opened source handle relative to the
/// destination directory handle via NT API; Unix uses no-replace dirfd operations.
/// Same-user mutation of a source name between Unix identity checks remains
/// outside the cooperative lease; subsequent exact fact checks fail closed.
fn move_owned_no_replace(
    from: &Dir,
    from_name: &OsStr,
    expected: &Fact,
    to: &Dir,
    to_name: &OsStr,
) -> Result<()> {
    if !leaf_name_valid(from_name) || !leaf_name_valid(to_name) {
        return Err("Geçersiz paket dosya adı".into());
    }
    if &fact(from, from_name)? != expected {
        return Err("Taşınan paket dosyasının kimliği veya özeti değişti".into());
    }
    absent(to, to_name)?;
    native_move_no_replace(from, from_name, expected.identity, to, to_name)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn native_move_no_replace(
    from: &Dir,
    from_name: &OsStr,
    _: Id,
    to: &Dir,
    to_name: &OsStr,
) -> Result<()> {
    use std::os::unix::{ffi::OsStrExt, io::AsRawFd};
    let from_name = std::ffi::CString::new(from_name.as_bytes()).map_err(err)?;
    let to_name = std::ffi::CString::new(to_name.as_bytes()).map_err(err)?;
    // SAFETY: both handles and NUL-terminated relative leaf names remain
    // valid through the syscall; the exclusive flag denies destination overwrite.
    #[cfg(target_os = "macos")]
    let code = unsafe {
        libc::renameatx_np(
            from.as_raw_fd(),
            from_name.as_ptr(),
            to.as_raw_fd(),
            to_name.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(target_os = "linux")]
    let code = unsafe {
        libc::renameat2(
            from.as_raw_fd(),
            from_name.as_ptr(),
            to.as_raw_fd(),
            to_name.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if code == 0 {
        Ok(())
    } else {
        Err(format!(
            "Paket dosyası üzerine yazmadan taşınamadı: {}",
            std::io::Error::last_os_error()
        ))
    }
}

#[cfg(windows)]
fn native_move_no_replace(
    from: &Dir,
    from_name: &OsStr,
    expected: Id,
    to: &Dir,
    to_name: &OsStr,
) -> Result<()> {
    use cap_std::fs::OpenOptionsExt;
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_RENAME_INFORMATION, FileRenameInformation, NtSetInformationFile,
    };
    use windows_sys::Win32::{
        Foundation::RtlNtStatusToDosError,
        Storage::FileSystem::{
            DELETE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            SYNCHRONIZE,
        },
        System::IO::IO_STATUS_BLOCK,
    };
    // NT FileRenameInformation accepts a counted leaf relative to an
    // existing root directory handle. The Win32 FileRenameInfo wrapper
    // rejects this form with ERROR_INVALID_PARAMETER on actual Windows CI.
    // No absolute-name or replace-existing fallback is permitted.
    let wide: Vec<u16> = to_name.encode_wide().collect();
    if wide.is_empty() || wide.iter().any(|u| matches!(*u, 0 | 0x2f | 0x5c | 0x3a)) {
        return Err("Geçersiz paket dosya adı".into());
    }
    let bytes = wide
        .len()
        .checked_mul(2)
        .ok_or("Paket dosya adı çok uzun")?;
    let mut options = OpenOptions::new();
    // No overlapped flag: cap-primitives opens with synchronous nonalert I/O.
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .access_mode(DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
    let file = from.open_with(from_name, &options).map_err(err)?;
    let meta = file.metadata().map_err(err)?;
    if !regular(&meta) || id(&meta) != expected {
        return Err("Taşınacak paket dosyası kimliği değişti".into());
    }
    // Allocate aligned, fully initialized bytes including struct padding.
    let offset = std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName);
    let total = offset
        .checked_add(bytes)
        .ok_or("Paket dosya adı çok uzun")?
        .max(std::mem::size_of::<FILE_RENAME_INFORMATION>());
    let len = total.try_into().map_err(err)?;
    let mut storage = vec![0u64; total.div_ceil(std::mem::size_of::<u64>())];
    let mut io = IO_STATUS_BLOCK::default();
    // SAFETY: existing synchronous source handle and directory capability
    // stay live; aligned allocation contains the initialized variable-length
    // native structure. Native FileRenameInformation uses ReplaceIfExists=false,
    // a real directory handle and the exact counted relative UTF-16 leaf.
    let status = unsafe {
        let info = &mut *storage.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
        info.Anonymous.ReplaceIfExists = false;
        info.RootDirectory = to.as_raw_handle();
        info.FileNameLength = bytes.try_into().map_err(err)?;
        std::ptr::copy_nonoverlapping(
            wide.as_ptr(),
            (storage.as_mut_ptr() as *mut u8).add(offset).cast::<u16>(),
            wide.len(),
        );
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut io,
            storage.as_ptr().cast(),
            len,
            FileRenameInformation,
        )
    };
    // Synchronous source handle: successful return must be terminal success,
    // never a pending or warning status. The actual destination fact is then
    // revalidated by the caller before proceeding.
    if status == 0 && unsafe { io.Anonymous.Status } == 0 {
        Ok(())
    } else {
        let status = if status == 0 {
            unsafe { io.Anonymous.Status }
        } else {
            status
        };
        // SAFETY: converts a returned NTSTATUS, not a pointer or handle.
        let code = unsafe { RtlNtStatusToDosError(status) };
        Err(format!(
            "Paket dosyası üzerine yazmadan taşınamadı: {} (NTSTATUS {status:#010x})",
            std::io::Error::from_raw_os_error(code as i32)
        ))
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn native_move_no_replace(_: &Dir, _: &OsStr, _: Id, _: &Dir, _: &OsStr) -> Result<()> {
    Err("Bu platformda güvenli paket taşıma doğrulanmadı".into())
}

fn optional_leaf_id(dir: &Dir, name: &OsStr) -> Result<Option<Id>> {
    match dir.symlink_metadata(name) {
        Ok(m) if regular(&m) => Ok(Some(id(&m))),
        Ok(_) => Err("Güncelleme kilidi bağlantılı veya geçersiz".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
    }
}

struct HeldLock {
    file: fs::File,
    name: OsString,
    identity: Id,
}

impl HeldLock {
    fn acquire(dir: &Dir, target: &OsStr) -> Result<Self> {
        let mut name = target.to_os_string();
        name.push(".update-lock");
        let before = optional_leaf_id(dir, &name)?;
        let mut opts = OpenOptions::new();
        opts.read(true)
            .write(true)
            .create(true)
            .follow(FollowSymlinks::No);
        let file = dir.open_with(&name, &opts).map_err(err)?;
        let meta = file.metadata().map_err(err)?;
        let identity = id(&meta);
        if !regular(&meta) || before.is_some_and(|old| old != identity) {
            return Err("Güncelleme kilidi değişti".into());
        }
        let file = file.into_std();
        // Identical OS lock and leaf naming to standalone selfupdate::UpdateLock.
        file.try_lock()
            .map_err(|e| format!("başka bir güncelleme çalışıyor veya kilit alınamadı: {e}"))?;
        let lock = Self {
            file,
            name,
            identity,
        };
        lock.verify(dir)?;
        Ok(lock)
    }

    fn verify(&self, dir: &Dir) -> Result<()> {
        if optional_leaf_id(dir, &self.name)? != Some(self.identity) {
            return Err("Güncelleme kilidi kimliği değişti".into());
        }
        Ok(())
    }
}
impl Drop for HeldLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

struct Target {
    tool: &'static str,
    configured: PathBuf,
    canonical_parent: PathBuf,
    parent: Dir,
    parent_id: Id,
    name: OsString,
    original: Fact,
    original_version: Option<String>,
    expected: String,
    lock: Option<HeldLock>,
    stage: Option<Stage>,
    backed_up: bool,
    installed: bool,
}

impl Target {
    fn pin(tool: &'static str, configured: &Path, manifest: &Manifest) -> Result<Self> {
        if !configured.is_absolute() {
            return Err(format!("{tool}: güncelleme hedefi mutlak olmalı"));
        }
        let name = configured
            .file_name()
            .ok_or("Güncelleme hedef adı eksik")?
            .to_os_string();
        if !leaf_name_valid(&name) {
            return Err("Geçersiz paket hedef dosya adı".into());
        }
        let original_parent = configured.parent().ok_or("Güncelleme hedef dizini eksik")?;
        let canonical_parent = fs::canonicalize(original_parent).map_err(err)?;
        let parent = Dir::open_ambient_dir(&canonical_parent, ambient_authority()).map_err(err)?;
        let meta = parent.dir_metadata().map_err(err)?;
        if !meta.is_dir() || !plain(&meta) {
            return Err("Güncelleme hedef dizini geçersiz".into());
        }
        let original = fact(&parent, &name)?;
        let (_, expected) = manifest.selected(tool)?;
        Ok(Self {
            tool,
            configured: configured.into(),
            canonical_parent,
            parent,
            parent_id: id(&meta),
            name,
            original,
            original_version: None,
            expected: expected.into(),
            lock: None,
            stage: None,
            backed_up: false,
            installed: false,
        })
    }

    fn path(&self) -> PathBuf {
        self.canonical_parent.join(&self.name)
    }

    fn scope(&self) -> Result<()> {
        let current_parent =
            fs::canonicalize(self.configured.parent().ok_or("Hedef dizini eksik")?).map_err(err)?;
        if current_parent != self.canonical_parent {
            return Err(format!("{}: güncelleme hedef dizini değişti", self.tool));
        }
        let named = Dir::open_ambient_dir(&current_parent, ambient_authority()).map_err(err)?;
        let meta = named.dir_metadata().map_err(err)?;
        if !plain(&meta) || !meta.is_dir() || id(&meta) != self.parent_id {
            return Err("Güncelleme hedef dizini kimliği değişti".into());
        }
        self.lock
            .as_ref()
            .ok_or("Paket hedef kilidi eksik")?
            .verify(&self.parent)
    }

    fn verify_original(&self) -> Result<()> {
        self.scope()?;
        if fact(&self.parent, &self.name)? != self.original {
            return Err(format!(
                "{}: kurulu dosya doğrulamadan sonra değişti",
                self.tool
            ));
        }
        Ok(())
    }

    fn already_current(&self) -> bool {
        self.original.sha256 == self.expected
    }
    fn verify_version(&mut self, tag: &str) -> Result<()> {
        self.verify_original()?;
        let version = version_output(&self.path())
            .ok_or_else(|| format!("{}: kurulu hedef sürümü doğrulanamadı", self.tool))?;
        self.verify_original()?;
        if !version.starts_with(&format!("{} ", self.tool))
            || (self.already_current() && !version.ends_with(&format!("({tag})")))
        {
            return Err(format!(
                "{}: kurulu hedef beklenen aracı/sürümü bildirmiyor",
                self.tool
            ));
        }
        self.original_version = Some(version);
        Ok(())
    }
}

#[derive(Debug)]
struct Stage {
    parent: Dir,
    name: OsString,
    dir: Dir,
    dir_id: Id,
    candidate_name: OsString,
    previous_name: OsString,
    failed_name: OsString,
    owned_candidate: Option<Id>,
    candidate: Option<Fact>,
    version: Option<String>,
    preserve: bool,
}

impl Stage {
    fn new(target: &Target, bytes: &[u8], digest: &str, tag: &str) -> Result<Self> {
        target.scope()?;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(err)?;
        let mut name = target.name.clone();
        name.push(format!(
            ".bundle-{}",
            nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ));
        // Exclusive directory; no existing backup or stage is reused.
        target.parent.create_dir(&name).map_err(err)?;
        let before = target.parent.symlink_metadata(&name).map_err(err)?;
        let dir = target.parent.open_dir_nofollow(&name).map_err(err)?;
        let opened = dir.dir_metadata().map_err(err)?;
        if !plain(&before) || !before.is_dir() || !plain(&opened) || id(&before) != id(&opened) {
            return Err("Paket hazırlama dizini kimliği değişti".into());
        }
        let mut stage = Self {
            parent: target.parent.try_clone().map_err(err)?,
            name,
            dir,
            dir_id: id(&opened),
            candidate_name: format!("candidate{}", std::env::consts::EXE_SUFFIX).into(),
            previous_name: format!("previous{}", std::env::consts::EXE_SUFFIX).into(),
            failed_name: format!("failed-new{}", std::env::consts::EXE_SUFFIX).into(),
            owned_candidate: None,
            candidate: None,
            version: None,
            preserve: false,
        };
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true).follow(FollowSymlinks::No);
        let mut file = stage
            .dir
            .open_with(&stage.candidate_name, &opts)
            .map_err(err)?;
        let meta = file.metadata().map_err(err)?;
        if !regular(&meta) {
            return Err("Paket hazırlama dosyası geçersiz".into());
        }
        stage.owned_candidate = Some(id(&meta));
        file.write_all(bytes).map_err(err)?;
        #[cfg(unix)]
        {
            use cap_std::fs::PermissionsExt;
            file.set_permissions(cap_std::fs::Permissions::from_mode(0o755))
                .map_err(err)?;
        }
        file.sync_all().map_err(err)?;
        drop(file);
        let checked = fact(&stage.dir, &stage.candidate_name)?;
        if Some(checked.identity) != stage.owned_candidate || checked.sha256 != digest {
            return Err("Paket hazırlama özeti/kimliği değişti".into());
        }
        stage.candidate = Some(checked);
        target.scope()?;
        stage.verify()?;
        let path = target
            .canonical_parent
            .join(&stage.name)
            .join(&stage.candidate_name);
        let version =
            version_output_settled(&path).ok_or("Hazırlanan araç sürümü doğrulanamadı")?;
        if !version.starts_with(&format!("{} ", target.tool))
            || !version.ends_with(&format!("({tag})"))
        {
            return Err(format!(
                "{}: hazırlanan dosya beklenen sürümü bildirmiyor",
                target.tool
            ));
        }
        stage.version = Some(version);
        target.scope()?;
        stage.verify()?;
        Ok(stage)
    }

    fn scope(&self) -> Result<()> {
        let named = self.parent.symlink_metadata(&self.name).map_err(err)?;
        if !plain(&named) || !named.is_dir() || id(&named) != self.dir_id {
            return Err("Paket hazırlama/kurtarma dizini değişti".into());
        }
        Ok(())
    }

    fn candidate_fact(&self) -> Result<&Fact> {
        self.candidate
            .as_ref()
            .ok_or_else(|| "Paket hazırlama kanıtı yok".into())
    }

    fn verify(&self) -> Result<()> {
        self.scope()?;
        if &fact(&self.dir, &self.candidate_name)? != self.candidate_fact()? {
            return Err("Paket hazırlama dosyası değişti".into());
        }
        Ok(())
    }
}

// cap-primitives directory handles on Windows deny FILE_SHARE_DELETE. Close
// the owned stage handle first, then reopen its leaf relative to the pinned
// parent with DELETE access and verify exact identity before deleting by
// handle. The OS refuses nonempty directories; no recursive/path fallback.
#[cfg(windows)]
fn remove_owned_empty_stage(parent: &Dir, name: &OsStr, expected: Id) -> Result<()> {
    use cap_std::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, SYNCHRONIZE,
        SetFileInformationByHandle,
    };
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .access_mode(DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    let directory = parent.open_with(name, &options).map_err(err)?;
    let meta = directory.metadata().map_err(err)?;
    if !plain(&meta) || !meta.is_dir() || id(&meta) != expected {
        return Err("Paket temizleme dizini kimliği değişti".into());
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the verified directory handle is live and excludes other
    // delete handles; Windows rejects disposition for nonempty directories.
    let ok = unsafe {
        SetFileInformationByHandle(
            directory.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    drop(directory);
    Ok(())
}

impl Drop for Stage {
    fn drop(&mut self) {
        if self.preserve || self.scope().is_err() {
            return;
        }
        // Clean only a leaf whose identity is still the exact exclusive file
        // created by this stage. Partial/foreign files are left for inspection.
        if self.owned_candidate.is_some()
            && optional_leaf_id(&self.dir, &self.candidate_name).ok() == Some(self.owned_candidate)
        {
            let _ = self.dir.remove_file(&self.candidate_name);
        }
        // Empty-directory removal never deletes unknown child files.
        if self.scope().is_ok() {
            #[cfg(not(windows))]
            let _ = self.parent.remove_dir(&self.name);
            #[cfg(windows)]
            if let Ok(replacement) = self.parent.try_clone() {
                // The original stage handle denies delete sharing; close it.
                // Reopening verifies the exact physical directory again.
                drop(std::mem::replace(&mut self.dir, replacement));
                let _ = remove_owned_empty_stage(&self.parent, &self.name, self.dir_id);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    BeforeFirstRename,
    AfterBackup,
    BeforeRollback,
}

type Hook<'a> = dyn FnMut(Phase, &'static str, &Path) -> Result<()> + 'a;

fn commit_target(
    target: &mut Target,
    gate: &dyn Fn() -> Result<()>,
    hook: &mut Hook<'_>,
) -> Result<()> {
    gate()?;
    target.verify_original()?;
    let target_path = target.path();
    let stage = target.stage.as_mut().ok_or("Hazırlanan paket yok")?;
    stage.verify()?;
    absent(&stage.dir, &stage.previous_name)?;
    // Preserve the owned recovery directory once replacement begins. All
    // operations are local to pinned same-volume directory capabilities.
    stage.preserve = true;
    let stage = target.stage.as_ref().ok_or("Hazırlanan paket yok")?;
    target.scope()?;
    move_owned_no_replace(
        &target.parent,
        &target.name,
        &target.original,
        &stage.dir,
        &stage.previous_name,
    )?;
    target.backed_up = true;
    if fact(&stage.dir, &stage.previous_name)? != target.original {
        return Err("Önceki paket yedeği doğrulanamadı".into());
    }
    hook(Phase::AfterBackup, target.tool, &target_path)?;
    target.scope()?;
    stage.verify()?;
    gate()?;
    move_owned_no_replace(
        &stage.dir,
        &stage.candidate_name,
        stage.candidate_fact()?,
        &target.parent,
        &target.name,
    )?;
    target.installed = true;
    if &fact(&target.parent, &target.name)? != stage.candidate_fact()? {
        return Err("Paket değiştirme kimliği/özeti doğrulanamadı".into());
    }
    Ok(())
}

fn rollback_target(
    target: &mut Target,
    gate: &dyn Fn() -> Result<()>,
    hook: &mut Hook<'_>,
) -> Result<()> {
    gate()?;
    target.scope()?;
    let target_path = target.path();
    hook(Phase::BeforeRollback, target.tool, &target_path)?;
    target.scope()?;
    let stage = target.stage.as_ref().ok_or("Kurtarma dizini yok")?;
    stage.scope()?;
    if fact(&stage.dir, &stage.previous_name)? != target.original {
        return Err("Kurtarma yedeği özgün paketle eşleşmiyor".into());
    }
    if target.installed {
        if &fact(&target.parent, &target.name)? != stage.candidate_fact()? {
            return Err("Kurulu yeni dosya artık bu işlemle eşleşmiyor; üzerine yazılmadı".into());
        }
        move_owned_no_replace(
            &target.parent,
            &target.name,
            stage.candidate_fact()?,
            &stage.dir,
            &stage.failed_name,
        )?;
        if &fact(&stage.dir, &stage.failed_name)? != stage.candidate_fact()? {
            return Err("Kurtarma için kenara alınan yeni dosya değişti".into());
        }
        target.installed = false;
    }
    target.scope()?;
    stage.scope()?;
    gate()?;
    move_owned_no_replace(
        &stage.dir,
        &stage.previous_name,
        &target.original,
        &target.parent,
        &target.name,
    )?;
    target.backed_up = false;
    if fact(&target.parent, &target.name)? != target.original {
        return Err("Geri yüklenen dosya doğrulanamadı".into());
    }
    Ok(())
}

fn pin_targets(entries: &[(&'static str, PathBuf)], manifest: &Manifest) -> Result<Vec<Target>> {
    if entries.is_empty() || entries.len() > 3 || !entries.iter().any(|(tool, _)| *tool == "ted") {
        return Err("Paket hedef listesi geçersiz".into());
    }
    let mut tools = BTreeSet::new();
    let mut identities = BTreeSet::new();
    let mut targets = vec![];
    for (tool, path) in entries {
        if !matches!(*tool, "ted" | "radar" | "pist") || !tools.insert(*tool) {
            return Err("Paket hedef aracı belirsiz veya yinelenmiş".into());
        }
        let target = Target::pin(tool, path, manifest)?;
        if !identities.insert(target.original.identity) {
            return Err("Paket hedefleri aynı dosyaya işaret ediyor".into());
        }
        targets.push(target);
    }
    Ok(targets)
}

// The reviewed target set includes exact canonical identity and old bytes.
// No target paths/identities can be substituted by a fresh manifest check.
fn digest_targets(targets: &[Target]) -> Result<String> {
    let mut ordered: Vec<_> = targets.iter().collect();
    ordered.sort_by_key(|t| t.tool);
    let entries = ordered
        .iter()
        .map(|t| -> Result<_> {
            Ok(serde_json::json!({
                "tool": t.tool,
                "canonical_path": t.path().to_str().ok_or("Paket yolu geçersiz")?,
                "configured_path": t.configured.to_str().ok_or("Paket yolu geçersiz")?,
                "parent_id": t.parent_id,
                "file": t.original,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    let bytes =
        serde_json::to_vec(&serde_json::json!({"schema":1,"targets":entries})).map_err(err)?;
    if bytes.len() > MAX_INTENT {
        return Err("Paket hedef kanıtı sınırı aşıyor".into());
    }
    Ok(sha256_hex(&bytes))
}

pub(crate) fn target_digest(
    entries: &[(&'static str, PathBuf)],
    manifest: &Manifest,
) -> Result<String> {
    digest_targets(&pin_targets(entries, manifest)?)
}

/// One pinned target whose `.update-lock` is held: the canonical parent, the
/// leaf name and the parent directory's identity it was pinned with.
struct LockedTarget {
    canonical_parent: PathBuf,
    name: OsString,
    parent_id: Id,
    lock: HeldLock,
}

impl LockedTarget {
    fn path(&self) -> PathBuf {
        self.canonical_parent.join(&self.name)
    }

    /// Opens the parent again and proves it is still the pinned directory and
    /// that the held lock is still the leaf it was taken on.
    fn open(&self) -> Result<Dir> {
        let dir =
            Dir::open_ambient_dir(&self.canonical_parent, ambient_authority()).map_err(err)?;
        let meta = dir.dir_metadata().map_err(err)?;
        if !meta.is_dir() || !plain(&meta) || id(&meta) != self.parent_id {
            return Err("Güncelleme hedef dizini kimliği değişti".into());
        }
        if fs::canonicalize(&self.canonical_parent).map_err(err)? != self.canonical_parent {
            return Err("Güncelleme hedef dizini değişti".into());
        }
        self.lock.verify(&dir)?;
        Ok(dir)
    }
}

/// Target locks held by an update or a restore (same `<target>.update-lock`
/// files, same canonical order as an install), so an independent updater or a
/// second bundle cannot replace a file while it is being backed up, replaced or
/// put back. They may be handed to the bundle and returned by it (see `Owned`).
pub(crate) struct TargetLocks {
    /// Canonical order: lower-cased path, then path.
    held: Vec<LockedTarget>,
}

pub(crate) fn lock_for_restore(paths: &[PathBuf]) -> Result<TargetLocks> {
    let mut opened = Vec::new();
    for path in paths {
        if !path.is_absolute() {
            return Err("geri alma hedefi mutlak olmalı".into());
        }
        let name = path
            .file_name()
            .ok_or("geri alma hedef adı eksik")?
            .to_os_string();
        if !leaf_name_valid(&name) {
            return Err("geçersiz geri alma hedef dosya adı".into());
        }
        let parent = path.parent().ok_or("geri alma hedef dizini eksik")?;
        let canonical = fs::canonicalize(parent).map_err(err)?;
        let dir = Dir::open_ambient_dir(&canonical, ambient_authority()).map_err(err)?;
        let meta = dir.dir_metadata().map_err(err)?;
        if !meta.is_dir() || !plain(&meta) {
            return Err("geri alma hedef dizini geçersiz".into());
        }
        opened.push((canonical.join(&name), dir, name, canonical, id(&meta)));
    }
    opened.sort_by_key(|(path, ..)| (path.to_string_lossy().to_lowercase(), path.clone()));
    // The same file twice would deadlock on its own lock and is never a valid set.
    if opened.windows(2).any(|w| w[0].0 == w[1].0) {
        return Err("geri alma hedefleri yinelenmiş".into());
    }
    let mut held = Vec::new();
    for (_, dir, name, canonical_parent, parent_id) in opened {
        let lock = HeldLock::acquire(&dir, &name)?;
        held.push(LockedTarget {
            canonical_parent,
            name,
            parent_id,
            lock,
        });
    }
    Ok(TargetLocks { held })
}

impl TargetLocks {
    /// Every lock, directory and leaf is still exactly what was pinned.
    pub(crate) fn verify(&self) -> Result<()> {
        for t in &self.held {
            t.open()?;
        }
        Ok(())
    }

    fn index_of(&self, path: &Path) -> Result<usize> {
        let name = path.file_name().ok_or("Hedef adı eksik")?;
        let parent = fs::canonicalize(path.parent().ok_or("Hedef dizini eksik")?).map_err(err)?;
        let mut found = self
            .held
            .iter()
            .enumerate()
            .filter(|(_, t)| t.canonical_parent == parent && t.name == name);
        match (found.next(), found.next()) {
            (Some((i, _)), None) => Ok(i),
            _ => Err("Hedef kilit kümesinde değil".into()),
        }
    }

    fn entry(&self, path: &Path) -> Result<&LockedTarget> {
        Ok(&self.held[self.index_of(path)?])
    }

    /// What the pinned leaf is right now, measured while the lock is held.
    /// Only a proven NotFound is `Missing`; a directory, link, device or any
    /// error is unknown and the caller must not mutate it.
    pub(crate) fn leaf_state(&self, path: &Path) -> Result<Leaf> {
        let t = self.entry(path)?;
        let dir = t.open()?;
        match dir.symlink_metadata(&t.name) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Leaf::Missing),
            Err(e) => Err(err(e)),
            Ok(meta) if regular(&meta) => Ok(Leaf::Regular(fact(&dir, &t.name)?.sha256)),
            Ok(_) => Err("Hedef normal bir dosya değil; dokunulmadı".into()),
        }
    }

    /// SHA-256 of the file as it is on disk now, measured while this lock is
    /// held. Refuses for a path that is not exactly one pinned target.
    pub(crate) fn sha256_of(&self, path: &Path) -> Result<String> {
        let t = self.entry(path)?;
        let dir = t.open()?;
        Ok(fact(&dir, &t.name)?.sha256)
    }

    /// The pinned set is exactly this list of paths: one to one, no extra, no
    /// missing, no duplicate.
    pub(crate) fn covers_exactly(&self, paths: &[PathBuf]) -> Result<()> {
        if self.held.len() != paths.len() {
            return Err("Hedef kilit kümesi hedef listesiyle eşleşmiyor".into());
        }
        // Every path resolves to one held lock by canonical identity, and no
        // two paths (aliases) may resolve to the same one.
        let mut used = BTreeSet::new();
        for path in paths {
            if !used.insert(self.index_of(path)?) {
                return Err("Hedef listesinde aynı kilide çözülen yinelenen yol var".into());
            }
        }
        if used.len() != self.held.len() {
            return Err("Hedef kilit kümesinde kullanılmayan kilit var".into());
        }
        Ok(())
    }
}

/// A pinned target leaf as it is on disk now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Leaf {
    Missing,
    Regular(String),
}

/// What an update hands to the bundle: locks already held by the caller, and
/// the SHA-256 the caller measured (under those locks) and backed up for each
/// tool. The bundle adopts them instead of locking again, and hands the locks
/// back on every outcome, so backup, swap and receipt share one lock lifetime.
pub(crate) struct Owned<'a> {
    pub(crate) locks: &'a mut Option<TargetLocks>,
    pub(crate) originals: &'a [(String, String)],
}

/// Puts adopted locks back into the caller's hands however `run` is left.
struct TargetSet<'a> {
    targets: Vec<Target>,
    back: Option<&'a mut Option<TargetLocks>>,
}

impl Drop for TargetSet<'_> {
    fn drop(&mut self) {
        let Some(back) = self.back.take() else {
            return;
        };
        let mut held = Vec::new();
        for t in &mut self.targets {
            if let Some(lock) = t.lock.take() {
                held.push(LockedTarget {
                    canonical_parent: t.canonical_parent.clone(),
                    name: t.name.clone(),
                    parent_id: t.parent_id,
                    lock,
                });
            }
        }
        held.sort_by_key(|t| {
            let path = t.path();
            (path.to_string_lossy().to_lowercase(), path)
        });
        *back = Some(TargetLocks { held });
    }
}

fn build_targets<'a>(
    entries: &[(&'static str, PathBuf)],
    manifest: &Manifest,
    owned: &'a mut Owned<'_>,
) -> Result<TargetSet<'a>> {
    let mut targets = pin_targets(entries, manifest)?;
    let mut order: Vec<_> = (0..targets.len()).collect();
    order.sort_by_key(|i| {
        let path = targets[*i].path();
        (path.to_string_lossy().to_lowercase(), path)
    });
    let mut adopted = false;
    match owned.locks.as_ref() {
        // Independent standalone updaters take one of these same locks. A
        // cooperating bundle holds all in canonical deterministic order.
        None => {
            for i in order {
                let t = &mut targets[i];
                t.lock = Some(HeldLock::acquire(&t.parent, &t.name)?);
            }
        }
        // The caller already holds every lock (and the guard above them): the
        // set must be exactly this target set, and the bytes the caller backed
        // up must be exactly the bytes found now. Nothing is taken from the
        // caller until everything matched, so a refusal leaves it the owner.
        Some(locks) => {
            let paths: Vec<PathBuf> = targets.iter().map(Target::path).collect();
            locks.covers_exactly(&paths)?;
            locks.verify()?;
            if owned.originals.len() != targets.len() {
                return Err("Yedeklenen özgün dosya listesi hedef listesiyle eşleşmiyor".into());
            }
            for t in &targets {
                let mut listed = owned.originals.iter().filter(|(tool, _)| tool == t.tool);
                match (listed.next(), listed.next()) {
                    (Some((_, sha)), None) if *sha == t.original.sha256 => {}
                    _ => {
                        return Err(format!(
                            "{}: yedeklenen dosya paketin gördüğü özgün dosyayla eşleşmiyor",
                            t.tool
                        ));
                    }
                }
            }
            let mut locks = owned.locks.take().expect("checked above");
            for i in order {
                let t = &mut targets[i];
                let at = locks
                    .held
                    .iter()
                    .position(|h| h.canonical_parent == t.canonical_parent && h.name == t.name)
                    .expect("covers_exactly matched every target");
                t.lock = Some(locks.held.remove(at).lock);
            }
            adopted = true;
        }
    }
    // From here the locks go back to the caller on every exit, errors included.
    let set = TargetSet {
        targets,
        back: adopted.then_some(&mut *owned.locks),
    };
    for t in &set.targets {
        t.verify_original()?;
    }
    Ok(set)
}

// An unresolved marker is a denial, not a recovery recipe. Even malformed or
// truncated contents must never be interpreted as absence or auto-deleted.
const INTENT: &str = "update-bundle-intent.json";
const MAX_INTENT: usize = 64 * 1024;

pub(crate) fn intent_clear(state_dir: &Path) -> Result<()> {
    match fs::symlink_metadata(state_dir.join(INTENT)) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        _ => Err(
            "bundle_partial: Paket kurtarma kaydı var veya doğrulanamadı; elle inceleme gerekli"
                .into(),
        ),
    }
}

struct Intent {
    state: PathBuf,
    canonical: PathBuf,
    dir: Dir,
    root_id: Id,
    identity: Id,
    digest: String,
}

impl Intent {
    fn create(
        state: &Path,
        source: &Source,
        tag: &str,
        manifest: &Manifest,
        targets: &[Target],
    ) -> Result<Self> {
        intent_clear(state)?;
        let canonical = fs::canonicalize(state).map_err(err)?;
        let dir = Dir::open_ambient_dir(&canonical, ambient_authority()).map_err(err)?;
        let root = dir.dir_metadata().map_err(err)?;
        if !plain(&root) || !root.is_dir() {
            return Err("Paket kayıt dizini geçersiz".into());
        }
        let entries =
            targets
                .iter()
                .map(|t| -> Result<_> {
                    let stage = t.stage.as_ref().map(|s| -> Result<_> {
                Ok(serde_json::json!({
                    "directory": s.name.to_str().ok_or("Kurtarma adı geçersiz")?,
                    "directory_id": s.dir_id,
                    "candidate": s.candidate_fact()?,
                    "candidate_name": s.candidate_name.to_str().ok_or("Aday adı geçersiz")?,
                    "previous_name": s.previous_name.to_str().ok_or("Yedek adı geçersiz")?,
                    "failed_name": s.failed_name.to_str().ok_or("Kenar adı geçersiz")?,
                }))
            }).transpose()?;
                    Ok(serde_json::json!({
                        "tool": t.tool,
                        "configured": t.configured.to_str().ok_or("Hedef yolu geçersiz")?,
                        "canonical_target": t.path().to_str().ok_or("Hedef yolu geçersiz")?,
                        "parent_id": t.parent_id,
                        "original": t.original,
                        "expected_sha256": t.expected,
                        "stage": stage,
                    }))
                })
                .collect::<Result<Vec<_>>>()?;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(err)?;
        let operation_id: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
        let bytes = serde_json::to_vec_pretty(&serde_json::json!({
            "schema": 1,
            "operation_id": operation_id,
            "state_root": canonical.to_str().ok_or("Paket kayıt yolu geçersiz")?,
            "state_root_id": id(&root),
            "source_id": source_id(source),
            "tag": tag,
            "manifest_sha256": manifest.digest,
            "target_digest": digest_targets(targets)?,
            "targets": entries,
        }))
        .map_err(err)?;
        if bytes.len() > MAX_INTENT {
            return Err("Paket kurtarma kaydı sınırı aşıyor".into());
        }
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        let mut file = dir.open_with(INTENT, &options).map_err(err)?;
        let meta = file.metadata().map_err(err)?;
        if !regular(&meta) {
            return Err("Paket kurtarma kaydı geçersiz".into());
        }
        file.write_all(&bytes).map_err(err)?;
        file.sync_all().map_err(err)?;
        drop(file);
        let intent = Self {
            state: state.into(),
            canonical,
            dir,
            root_id: id(&root),
            identity: id(&meta),
            digest: sha256_hex(&bytes),
        };
        intent.verify()?;
        Ok(intent)
    }

    fn verify(&self) -> Result<()> {
        let canonical = fs::canonicalize(&self.state).map_err(err)?;
        let named = Dir::open_ambient_dir(&canonical, ambient_authority()).map_err(err)?;
        if canonical != self.canonical || id(&named.dir_metadata().map_err(err)?) != self.root_id {
            return Err("Paket kayıt dizini değişti".into());
        }
        let name = OsStr::new(INTENT);
        let meta = self.dir.symlink_metadata(name).map_err(err)?;
        if meta.len() > MAX_INTENT as u64
            || bounded_fact(&self.dir, name, MAX_INTENT as u64)?
                != (Fact {
                    identity: self.identity,
                    sha256: self.digest.clone(),
                })
        {
            return Err("Paket kurtarma kaydı değişti".into());
        }
        Ok(())
    }

    fn finish(self) -> Result<()> {
        self.verify()?;
        self.dir.remove_file(INTENT).map_err(err)
    }
}

#[cfg(test)]
pub(crate) fn install_gated(
    source: &Source,
    tag: &str,
    manifest: &Manifest,
    entries: &[(&'static str, PathBuf)],
    state_dir: &Path,
    gate: &dyn Fn() -> Result<()>,
    approval: (&str, &dyn Fn() -> Result<()>),
) -> std::result::Result<Vec<Installed>, Failure> {
    install_owned(
        source,
        tag,
        manifest,
        entries,
        state_dir,
        gate,
        approval,
        Owned {
            locks: &mut None,
            originals: &[],
        },
    )
}

/// Like `install_gated`, for a caller that already holds the target locks
/// (`Owned`): they are adopted after an exact one-to-one check and returned to
/// the caller on every outcome, a refusal before any change included.
#[allow(clippy::too_many_arguments)] // the gated install plus the caller's ownership
pub(crate) fn install_owned(
    source: &Source,
    tag: &str,
    manifest: &Manifest,
    entries: &[(&'static str, PathBuf)],
    state_dir: &Path,
    gate: &dyn Fn() -> Result<()>,
    approval: (&str, &dyn Fn() -> Result<()>),
    mut owned: Owned<'_>,
) -> std::result::Result<Vec<Installed>, Failure> {
    run(
        source,
        tag,
        manifest,
        entries,
        state_dir,
        gate,
        approval,
        &mut owned,
        &mut |_, _, _| Ok(()),
    )
}

#[cfg(test)]
pub(super) fn install_with_hook(
    source: &Source,
    tag: &str,
    manifest: &Manifest,
    entries: &[(&'static str, PathBuf)],
    state_dir: &Path,
    gate: &dyn Fn() -> Result<()>,
    hook: &mut Hook<'_>,
) -> std::result::Result<Vec<Installed>, Failure> {
    let digest = target_digest(entries, manifest).map_err(Failure::refused)?;
    run(
        source,
        tag,
        manifest,
        entries,
        state_dir,
        gate,
        (&digest, &|| Ok(())),
        &mut Owned {
            locks: &mut None,
            originals: &[],
        },
        hook,
    )
}

/// Test entry point with the caller's ownership and a hook.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn install_with_hook_owned(
    source: &Source,
    tag: &str,
    manifest: &Manifest,
    entries: &[(&'static str, PathBuf)],
    state_dir: &Path,
    gate: &dyn Fn() -> Result<()>,
    owned: &mut Owned<'_>,
    hook: &mut Hook<'_>,
) -> std::result::Result<Vec<Installed>, Failure> {
    let digest = target_digest(entries, manifest).map_err(Failure::refused)?;
    run(
        source,
        tag,
        manifest,
        entries,
        state_dir,
        gate,
        (&digest, &|| Ok(())),
        owned,
        hook,
    )
}

#[allow(clippy::too_many_arguments)] // single internal operation; gate, approval and hook stay distinct
fn run(
    source: &Source,
    tag: &str,
    manifest: &Manifest,
    entries: &[(&'static str, PathBuf)],
    state_dir: &Path,
    gate: &dyn Fn() -> Result<()>,
    approval: (&str, &dyn Fn() -> Result<()>),
    owned: &mut Owned<'_>,
    hook: &mut Hook<'_>,
) -> std::result::Result<Vec<Installed>, Failure> {
    gate().map_err(Failure::refused)?;
    intent_clear(state_dir).map_err(Failure::refused)?;
    manifest
        .verify_context(source, tag)
        .map_err(Failure::refused)?;
    let mut set = build_targets(entries, manifest, owned).map_err(Failure::refused)?;
    let targets = &mut set.targets;
    if digest_targets(targets).map_err(Failure::refused)? != approval.0 {
        return Err(Failure::refused(
            "Onaylanan paket hedef kimliği değişti".into(),
        ));
    }
    (approval.1)().map_err(Failure::refused)?;
    let prepared_release = crate::update::ExpectedRelease {
        tag: tag.into(),
        manifest_sha256: manifest.digest.clone(),
        source_id: source_id(source),
        target_digest: approval.0.into(),
    };
    // Establish every original tool version and exact candidate before any
    // rename. Download/verify sequentially, retaining only one bounded asset
    // buffer in memory while all target locks stay held.
    for t in targets.iter_mut() {
        gate().map_err(Failure::refused)?;
        t.verify_version(tag).map_err(Failure::refused)?;
        if !t.already_current() {
            let (digest, bytes) =
                match prepared::read_asset(state_dir, &prepared_release, t.tool, &t.expected) {
                    Some(bytes) => (t.expected.clone(), bytes),
                    None => download_verified(source, t.tool, tag, manifest)
                        .map_err(Failure::refused)?,
                };
            t.stage = Some(Stage::new(t, &bytes, &digest, tag).map_err(Failure::refused)?);
        }
    }
    for t in targets.iter() {
        t.verify_original().map_err(Failure::refused)?;
        if let Some(stage) = &t.stage {
            stage.verify().map_err(Failure::refused)?;
        }
    }
    let observed = targets
        .iter()
        .map(|t| match &t.stage {
            Some(stage) => Ok(Installed {
                outcome: Outcome::Installed,
                version: stage
                    .version
                    .clone()
                    .ok_or("Hazırlanan araç sürümü kanıtı yok")?,
                sha256: t.expected.clone(),
                original_sha256: t.original.sha256.clone(),
            }),
            None => Ok(Installed {
                outcome: Outcome::AlreadyCurrent,
                version: t
                    .original_version
                    .clone()
                    .ok_or("Kurulu araç sürümü kanıtı yok")?,
                sha256: t.expected.clone(),
                original_sha256: t.original.sha256.clone(),
            }),
        })
        .collect::<Result<Vec<_>>>()
        .map_err(Failure::refused)?;
    gate().map_err(Failure::refused)?;
    (approval.1)().map_err(Failure::refused)?;
    if targets.iter().all(|t| t.stage.is_none()) {
        return Ok(observed);
    }
    // Publish durable exact intent before the first backup. Keep all recovery
    // artifacts after publication until an exact synchronous outcome is known.
    let intent =
        Intent::create(state_dir, source, tag, manifest, targets).map_err(|detail| Failure {
            kind: FailureKind::Partial,
            detail,
        })?;
    for t in targets.iter_mut() {
        if let Some(stage) = &mut t.stage {
            stage.preserve = true;
        }
    }
    let intent_gate = || {
        gate()?;
        intent.verify()
    };
    let applied = (|| -> Result<()> {
        intent_gate()?;
        hook(Phase::BeforeFirstRename, "ted", &targets[0].path())?;
        for t in targets.iter_mut() {
            if t.stage.is_some() {
                intent.verify()?;
                commit_target(t, &intent_gate, hook)?;
            }
        }
        for t in targets.iter() {
            t.scope()?;
            let expected = if let Some(stage) = &t.stage {
                stage.candidate_fact()?
            } else {
                &t.original
            };
            if &fact(&t.parent, &t.name)? != expected {
                return Err("Son paket doğrulaması başarısız".into());
            }
        }
        gate()?;
        intent.verify()?;
        Ok(())
    })();
    if let Err(reason) = applied {
        let changed = targets.iter().any(|t| t.backed_up);
        let mut restore_errors = vec![];
        for t in targets.iter_mut().rev().filter(|t| t.backed_up) {
            if let Err(error) = rollback_target(t, &intent_gate, hook) {
                let recovery = t
                    .stage
                    .as_ref()
                    .map(|s| t.canonical_parent.join(&s.name).display().to_string())
                    .unwrap_or_default();
                restore_errors.push(format!("{}: {error}; kurtarma: {recovery}", t.tool));
            }
        }
        // Even untouched/returned records must still be the original facts
        // before we claim rollback succeeded.
        for t in targets.iter() {
            if t.verify_original().is_err() {
                restore_errors.push(format!("{}: özgün paket kimliği doğrulanamadı", t.tool));
            }
        }
        if !restore_errors.is_empty() {
            return Err(Failure {
                kind: FailureKind::Partial,
                detail: format!("{reason}; {}", restore_errors.join("; ")),
            });
        }
        intent.finish().map_err(|detail| Failure {
            kind: FailureKind::Partial,
            detail,
        })?;
        return Err(Failure {
            kind: if changed {
                FailureKind::RolledBack
            } else {
                FailureKind::Refused
            },
            detail: reason,
        });
    }
    intent.finish().map_err(|detail| Failure {
        kind: FailureKind::Partial,
        detail,
    })?;
    Ok(observed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_no_replace_respects_existing_destination_and_preserves_identity() {
        let temp = tempfile::tempdir().unwrap();
        let from_path = temp.path().join("from");
        let to_path = temp.path().join("to");
        fs::create_dir(&from_path).unwrap();
        fs::create_dir(&to_path).unwrap();
        fs::write(from_path.join("source"), b"owned").unwrap();
        fs::write(to_path.join("dest"), b"foreign").unwrap();
        let from = Dir::open_ambient_dir(&from_path, ambient_authority()).unwrap();
        let to = Dir::open_ambient_dir(&to_path, ambient_authority()).unwrap();
        let src = OsStr::new("source");
        let dst = OsStr::new("dest");
        let expected = fact(&from, src).unwrap();
        // Call the OS primitive directly, so a preflight absence check isn't
        // the only tested no-clobber protection.
        let collision =
            native_move_no_replace(&from, src, expected.identity, &to, dst).unwrap_err();
        #[cfg(windows)]
        assert!(
            collision.contains("0xc0000035"),
            "expected native name collision, got {collision}"
        );
        #[cfg(not(windows))]
        assert!(!collision.is_empty());
        assert_eq!(fs::read(to_path.join("dest")).unwrap(), b"foreign");
        assert_eq!(fact(&from, src).unwrap(), expected);
        fs::remove_file(to_path.join("dest")).unwrap();
        move_owned_no_replace(&from, src, &expected, &to, dst).unwrap();
        assert_eq!(fact(&to, dst).unwrap(), expected);
        assert!(!from_path.join("source").exists());
    }
    #[cfg(windows)]
    #[test]
    fn native_stage_cleanup_only_removes_exact_empty_directory() {
        let temp = tempfile::tempdir().unwrap();
        let parent = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let name = OsStr::new("owned-stage");
        parent.create_dir(name).unwrap();
        let expected = id(&parent.symlink_metadata(name).unwrap());
        fs::write(temp.path().join(name).join("unknown"), b"must survive").unwrap();
        assert!(remove_owned_empty_stage(&parent, name, expected).is_err());
        assert_eq!(
            fs::read(temp.path().join(name).join("unknown")).unwrap(),
            b"must survive"
        );
        fs::remove_file(temp.path().join(name).join("unknown")).unwrap();
        fs::rename(temp.path().join(name), temp.path().join("original-stage")).unwrap();
        parent.create_dir(name).unwrap();
        let different = id(&parent.symlink_metadata(name).unwrap());
        assert_ne!(expected, different);
        assert!(remove_owned_empty_stage(&parent, name, expected).is_err());
        assert!(temp.path().join(name).is_dir());
        remove_owned_empty_stage(&parent, name, different).unwrap();
        assert!(!temp.path().join(name).exists());
        assert!(temp.path().join("original-stage").is_dir());
    }
}
