//! Optional download-only cache; deliberately never enters the installed-target
//! staging/rename/execute path. A cached byte sequence is merely a download
//! optimization; every ordinary install must still pass the unchanged gate,
//! current approval/target facts, manifest checksum and candidate version probe.
use super::*;
use crate::update::ExpectedRelease;
use std::io::{Seek, SeekFrom};

const CACHE: &str = "update-prepared-v1.bin";
const PENDING: &str = "update-prepared-v1.pending";
/// Where a verified older package is moved while its replacement is prepared.
const SUPERSEDED: &str = "update-prepared-v1.superseded";
const MAGIC: &[u8; 8] = b"TEDPREP1";
const HEADER_CAP: u64 = 4096;
const MAX_CACHE: u64 = HEADER_CAP + 3 * MAX_ASSET as u64;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    tool: String,
    digest: String,
    bytes: u64,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    release: ExpectedRelease,
    assets: Vec<Asset>,
}

/// Advisory receipt from the bounded header, not proof of current bytes or
/// installability. The bytes are independently hashed before guarded use.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PreparedStatus {
    pub tag: String,
    pub tools: Vec<String>,
    pub bytes: u64,
}

/// A structurally valid cached package that is not the one reviewed now.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct StaleCache {
    pub tag: String,
    /// Same tag, different manifest/source/targets.
    pub same_tag: bool,
    /// Binds the replacement to exactly this cached file (header, size, time,
    /// file identity) as it was shown; a different file needs a new choice.
    pub receipt: String,
}

/// What a person is shown and approves: the well-formed header plus the
/// file's size, time and identity. Not a proof of who wrote it.
fn receipt_of(header: &Header, meta: &Metadata) -> Result<String> {
    let mut bytes = serde_json::to_vec(header).map_err(err)?;
    bytes.extend_from_slice(
        format!(
            "|{}|{:?}|{:?}",
            meta.len(),
            id(meta),
            meta.modified().map_err(err)?
        )
        .as_bytes(),
    );
    Ok(sha256_hex(&bytes))
}

/// SHA-256 of exactly `len` bytes from the start through an open handle; a
/// shorter or longer file is an error (the read is bounded, never to EOF).
fn whole_sha(file: &mut cap_std::fs::File, len: u64) -> Result<String> {
    file.seek(SeekFrom::Start(0)).map_err(err)?;
    let mut hash = Sha256::new();
    let n = std::io::copy(&mut (&mut *file).take(len), &mut hash).map_err(err)?;
    let mut extra = [0u8; 1];
    if n != len || file.read(&mut extra).map_err(err)? != 0 {
        return Err("Paket dosyasının boyutu değişti".into());
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// One read of a whole cached package through a single handle that denies
/// writers and deleters (Windows: read-only share) for as long as it is open:
/// header, every asset digest and the whole-file digest come from the same
/// bytes, with the exact length and the file's identity checked before and after.
struct Stable {
    meta: Metadata,
    header: Header,
    whole: String,
}

fn read_stable(root: &Root, name: &str) -> Result<Stable> {
    let before = root.dir.symlink_metadata(name).map_err(err)?;
    if !regular(&before) || !(HEADER_CAP..=MAX_CACHE).contains(&before.len()) {
        return Err("Paket indirme önbelleği geçersiz".into());
    }
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        opts.share_mode(FILE_SHARE_READ);
    }
    let mut file = root.dir.open_with(name, &opts).map_err(err)?;
    let meta = file.metadata().map_err(err)?;
    if !same(&before, &meta)? {
        return Err("Paket indirme önbelleği değişti".into());
    }
    let mut whole = Sha256::new();
    let mut head = vec![0u8; HEADER_CAP as usize];
    file.read_exact(&mut head).map_err(err)?;
    whole.update(&head);
    let len = u32::from_le_bytes(head[8..12].try_into().map_err(err)?) as usize;
    if &head[..8] != MAGIC || len == 0 || len > (HEADER_CAP as usize - 12) {
        return Err("Paket indirme önbelleği başlığı geçersiz".into());
    }
    let header: Header = serde_json::from_slice(&head[12..12 + len]).map_err(err)?;
    if !header.valid(meta.len()) {
        return Err("Paket indirme önbelleği içeriği eksik".into());
    }
    for asset in &header.assets {
        let mut digest = Sha256::new();
        let mut left = asset.bytes;
        let mut buffer = [0u8; 64 * 1024];
        while left > 0 {
            let want = buffer.len().min(left as usize);
            file.read_exact(&mut buffer[..want]).map_err(err)?;
            digest.update(&buffer[..want]);
            whole.update(&buffer[..want]);
            left -= want as u64;
        }
        if format!("{:x}", digest.finalize()) != asset.digest {
            return Err("Paket indirme önbelleği özeti değişti".into());
        }
    }
    let mut extra = [0u8; 1];
    if file.read(&mut extra).map_err(err)? != 0 {
        return Err("Paket indirme önbelleği beklenenden uzun".into());
    }
    let after = file.metadata().map_err(err)?;
    let named = root.dir.symlink_metadata(name).map_err(err)?;
    if !same(&meta, &after)? || !same(&meta, &named)? {
        return Err("Paket indirme önbelleği okunurken değişti".into());
    }
    Ok(Stable {
        meta,
        header,
        whole: format!("{:x}", whole.finalize()),
    })
}

/// SHA-256 of the leaf `name` whose identity, size and time are still `expected`
/// before and after reading it.
fn sha_of_leaf(root: &Root, name: &str, expected: &Metadata) -> Result<String> {
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    let mut file = root.dir.open_with(name, &opts).map_err(err)?;
    let meta = file.metadata().map_err(err)?;
    if !same(expected, &meta)? {
        return Err("Paket dosyasının kimliği değişti".into());
    }
    let sha = whole_sha(&mut file, expected.len())?;
    let after = file.metadata().map_err(err)?;
    let named = root.dir.symlink_metadata(name).map_err(err)?;
    if !same(expected, &after)? || !same(expected, &named)? {
        return Err("Paket dosyası okunurken değişti".into());
    }
    Ok(sha)
}

/// A well-formed package may only be replaced where the source of the move is
/// bound to its identity (Windows); elsewhere the move is name-based.
fn replace_supported() -> bool {
    cfg!(windows) || cfg!(test)
}

impl Header {
    fn valid(&self, len: u64) -> bool {
        let mut seen = BTreeSet::new();
        self.release.valid()
            && !self.assets.is_empty()
            && self.assets.len() <= 3
            && self.assets.iter().all(|a| {
                matches!(a.tool.as_str(), "ted" | "radar" | "pist")
                    && seen.insert(a.tool.as_str())
                    && crate::update::valid_digest(&a.digest)
                    && a.bytes > 0
                    && a.bytes <= MAX_ASSET as u64
            })
            && HEADER_CAP + self.assets.iter().map(|a| a.bytes).sum::<u64>() == len
    }

    fn matches_targets(&self, targets: &[Target]) -> bool {
        let changed: Vec<_> = targets.iter().filter(|t| !t.already_current()).collect();
        changed.len() == self.assets.len()
            && changed.iter().all(|t| {
                self.assets
                    .iter()
                    .any(|a| a.tool == t.tool && a.digest == t.expected)
            })
    }

    fn status(&self) -> PreparedStatus {
        PreparedStatus {
            tag: self.release.tag.clone(),
            tools: self.assets.iter().map(|a| a.tool.clone()).collect(),
            bytes: self.assets.iter().map(|a| a.bytes).sum(),
        }
    }
}

struct Root {
    path: PathBuf,
    canonical: PathBuf,
    dir: Dir,
    identity: Id,
}
impl Root {
    fn open(state: &Path) -> Result<Self> {
        let canonical = fs::canonicalize(state).map_err(err)?;
        let dir = Dir::open_ambient_dir(&canonical, ambient_authority()).map_err(err)?;
        let meta = dir.dir_metadata().map_err(err)?;
        if !plain(&meta) || !meta.is_dir() {
            return Err("Paket indirme önbellek dizini geçersiz".into());
        }
        Ok(Self {
            path: state.into(),
            canonical,
            dir,
            identity: id(&meta),
        })
    }
    fn verify(&self) -> Result<()> {
        let canonical = fs::canonicalize(&self.path).map_err(err)?;
        let named = Dir::open_ambient_dir(&canonical, ambient_authority()).map_err(err)?;
        let meta = named.dir_metadata().map_err(err)?;
        if canonical != self.canonical || !plain(&meta) || id(&meta) != self.identity {
            return Err("Paket indirme önbellek dizini değişti".into());
        }
        Ok(())
    }
}

struct Reader<'a> {
    root: &'a Root,
    name: &'static str,
    file: cap_std::fs::File,
    meta: Metadata,
    header: Header,
}
impl<'a> Reader<'a> {
    fn open(root: &'a Root, name: &'static str) -> Result<Self> {
        let before = root.dir.symlink_metadata(name).map_err(err)?;
        if !regular(&before) || !(HEADER_CAP..=MAX_CACHE).contains(&before.len()) {
            return Err("Paket indirme önbelleği geçersiz".into());
        }
        let mut opts = OpenOptions::new();
        opts.read(true).follow(FollowSymlinks::No);
        let mut file = root.dir.open_with(name, &opts).map_err(err)?;
        let meta = file.metadata().map_err(err)?;
        if !same(&before, &meta)? {
            return Err("Paket indirme önbelleği değişti".into());
        }
        let mut magic = [0; 8];
        let mut size = [0; 4];
        file.read_exact(&mut magic).map_err(err)?;
        file.read_exact(&mut size).map_err(err)?;
        let len = u32::from_le_bytes(size) as usize;
        if &magic != MAGIC || len == 0 || len > (HEADER_CAP as usize - 12) {
            return Err("Paket indirme önbelleği başlığı geçersiz".into());
        }
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes).map_err(err)?;
        let header: Header = serde_json::from_slice(&bytes).map_err(err)?;
        if !header.valid(meta.len()) {
            return Err("Paket indirme önbelleği içeriği eksik".into());
        }
        let reader = Self {
            root,
            name,
            file,
            meta,
            header,
        };
        reader.verify()?;
        Ok(reader)
    }

    fn verify(&self) -> Result<()> {
        self.root.verify()?;
        if !same(&self.meta, &self.file.metadata().map_err(err)?)?
            || !same(
                &self.meta,
                &self.root.dir.symlink_metadata(self.name).map_err(err)?,
            )?
        {
            return Err("Paket indirme önbelleği değişti".into());
        }
        Ok(())
    }

    fn verify_all(&mut self) -> Result<()> {
        self.file.seek(SeekFrom::Start(HEADER_CAP)).map_err(err)?;
        for asset in &self.header.assets {
            let mut hash = Sha256::new();
            let n =
                std::io::copy(&mut (&mut self.file).take(asset.bytes), &mut hash).map_err(err)?;
            if n != asset.bytes || format!("{:x}", hash.finalize()) != asset.digest {
                return Err("Paket indirme önbelleği özeti değişti".into());
            }
        }
        self.verify()
    }

    fn asset(&mut self, tool: &str, expected: &str) -> Result<Vec<u8>> {
        let mut start = HEADER_CAP;
        for asset in &self.header.assets {
            if asset.tool == tool && asset.digest == expected {
                self.file.seek(SeekFrom::Start(start)).map_err(err)?;
                let mut bytes = vec![0; asset.bytes as usize];
                self.file.read_exact(&mut bytes).map_err(err)?;
                self.verify()?;
                if sha256_hex(&bytes) == expected {
                    return Ok(bytes);
                }
                return Err("Paket indirme önbelleği özeti değişti".into());
            }
            start += asset.bytes;
        }
        Err("Paket indirme önbelleğinde araç yok".into())
    }
}

fn same(a: &Metadata, b: &Metadata) -> Result<bool> {
    Ok(regular(a)
        && regular(b)
        && id(a) == id(b)
        && a.len() == b.len()
        && a.modified().map_err(err)? == b.modified().map_err(err)?)
}

// No pathname-based deletion of pending/cache files: even a preceding exact
// identity check cannot make a later unlink conditional. A synchronous or
// interrupted prepare can leave the fixed pending slot; subsequent prepares
// refuse it for manual review. Ordinary installs ignore it.

/// Metadata only, while Settings is open. Never rereads large blobs for display.
pub(crate) fn status(state: &Path, expect: &ExpectedRelease) -> Option<PreparedStatus> {
    let root = Root::open(state).ok()?;
    let reader = Reader::open(&root, CACHE).ok()?;
    (reader.header.release == *expect).then(|| reader.header.status())
}

/// The replaced older package that was left in place (its identity could not
/// be proven at cleanup, or the platform has no handle-bound delete): its
/// path, so it can be copied and inspected by hand. Nothing is removed here.
pub(crate) fn leftover(state: &Path) -> Option<String> {
    let root = Root::open(state).ok()?;
    root.dir.symlink_metadata(SUPERSEDED).ok()?;
    Some(root.canonical.join(SUPERSEDED).display().to_string())
}

/// Header only. `Some` when the slot holds a well-formed package that does not
/// belong to the review shown now; `None` for a matching, absent or unreadable one.
pub(crate) fn stale(state: &Path, expect: &ExpectedRelease) -> Option<StaleCache> {
    let root = Root::open(state).ok()?;
    let reader = Reader::open(&root, CACHE).ok()?;
    if reader.header.release == *expect {
        return None;
    }
    Some(StaleCache {
        tag: reader.header.release.tag.clone(),
        same_tag: reader.header.release.tag == expect.tag,
        receipt: receipt_of(&reader.header, &reader.meta).ok()?,
    })
}

pub(super) fn read_asset(
    state: &Path,
    expect: &ExpectedRelease,
    tool: &str,
    digest: &str,
) -> Option<Vec<u8>> {
    let root = Root::open(state).ok()?;
    let mut reader = Reader::open(&root, CACHE).ok()?;
    if reader.header.release != *expect {
        return None;
    }
    reader.asset(tool, digest).ok()
}

/// Never acquires the desktop/terminal or installed target locks, never runs an
/// executable, never creates a bundle intent. The one bounded cache slot has
/// its own cooperative lock and a separate non-executable pending filename.
pub(crate) fn prepare(
    source: &Source,
    manifest: &Manifest,
    expect: &ExpectedRelease,
    entries: &[(&'static str, PathBuf)],
    state: &Path,
    recheck: &dyn Fn() -> Result<()>,
    replace_stale: Option<&str>,
) -> Result<PreparedStatus> {
    intent_clear(state)?;
    if !expect.valid() || expect.source_id != source_id(source) {
        return Err("Onaylanan paket kaynağı geçersiz".into());
    }
    manifest.verify_context(source, &expect.tag)?;
    manifest.verify_digest(&expect.manifest_sha256)?;
    let targets = pin_targets(entries, manifest)?;
    if digest_targets(&targets)? != expect.target_digest {
        return Err("Onaylanan paket hedef kimliği değişti".into());
    }
    recheck()?;
    let root = Root::open(state)?;
    // The cache may never alias a configured executable or its lock slot.
    if targets.iter().any(|t| {
        t.parent_id == root.identity
            && [
                CACHE,
                PENDING,
                SUPERSEDED,
                "update-prepared-v1.bin.update-lock",
            ]
            .iter()
            .any(|name| t.name.to_string_lossy().eq_ignore_ascii_case(name))
    }) {
        return Err("Paket indirme yolu kurulu hedef ile çakışıyor".into());
    }
    let lock = HeldLock::acquire(&root.dir, OsStr::new(CACHE))?;
    // Existing slot is reusable only after a full content check. There is no
    // portable identity-conditional replacement; refuse even a recognized
    // older generation rather than overwrite a newly substituted foreign file.
    match root.dir.symlink_metadata(CACHE) {
        Ok(_) => {
            let mut reader = Reader::open(&root, CACHE).map_err(|e| format!("Paket indirme önbelleği doğrulanamadı; üzerine yazılmadı. Elle inceleme gerekli; normal kurulum kullanılabilir: {e}"))?;
            if reader.header.release == *expect && reader.header.matches_targets(&targets) {
                reader.verify_all()?;
                recheck()?;
                intent_clear(state)?;
                if target_digest(entries, manifest)? != expect.target_digest {
                    return Err("Onaylanan paket hedef kimliği değişti".into());
                }
                reader.verify()?;
                lock.verify(&root.dir)?;
                return Ok(reader.header.status());
            }
            let found = reader.header.release.clone();
            let Some(shown) = replace_stale else {
                return Err(mismatch_message(&found, expect));
            };
            // Explicit, user-triggered replacement of exactly the package that
            // was shown: its header, size, time and identity must still be the
            // reviewed ones, every asset must hash to its header, and the whole
            // file is fingerprinted so that only these bytes are ever cleaned.
            if !replace_supported() {
                return Err("Eski paketin değiştirilmesi yalnız Windows'ta desteklenir (kaynağa kimlikle bağlı taşıma yok); üzerine yazılmadı".into());
            }
            // One stable, write-denying read of the whole package: header,
            // every asset and the whole-file digest from the same bytes.
            drop(reader);
            let stable = read_stable(&root, CACHE).map_err(|e| {
                format!("Eski paket doğrulanamadığı için değiştirilmedi ve dokunulmadı: {e}")
            })?;
            if stable.header.release != found || receipt_of(&stable.header, &stable.meta)? != shown
            {
                return Err("Önbellekteki paket gösterilenden farklı; dokunulmadı. Durumu yenileyip yeniden seçin".into());
            }
            absent(&root.dir, OsStr::new(PENDING)).map_err(|e| {
                format!("Yarım kalmış hazırlık dosyası var; eski pakete dokunulmadı ({e})")
            })?;
            absent(&root.dir, OsStr::new(SUPERSEDED)).map_err(|_| {
                format!(
                    "Daha önce değiştirilen bir paket dosyası duruyor; eski pakete dokunulmadı. Elle inceleyin: {}",
                    root.canonical.join(SUPERSEDED).display()
                )
            })?;
            let old_meta = stable.meta.clone();
            let old_id = id(&old_meta);
            let old_whole = stable.whole.clone();
            root.verify()?;
            lock.verify(&root.dir)?;
            native_move_no_replace(
                &root.dir,
                OsStr::new(CACHE),
                old_id,
                &root.dir,
                OsStr::new(SUPERSEDED),
            )?;
            // What now sits in the superseded slot must be, byte for byte, the
            // package that was verified; anything else is left untouched.
            let moved = sha_of_leaf(&root, SUPERSEDED, &old_meta);
            if moved.as_deref().ok() != Some(old_whole.as_str()) {
                return Err(format!(
                    "Taşınan dosya doğrulanan eski paket değil; dokunulmadı, elle inceleyin: {}",
                    root.canonical.join(SUPERSEDED).display()
                ));
            }
            return match publish_new(
                source, manifest, expect, entries, state, recheck, &targets, &root, &lock,
            ) {
                Ok(status) => {
                    // Only these exact, verified bytes are cleaned, through a
                    // handle that denies writers and deleters. If that cannot be
                    // proven the file stays, and `leftover` reports its path.
                    let _ = remove_superseded(&root, &lock, &old_meta, &old_whole);
                    Ok(status)
                }
                Err(failure) => Err(restore_superseded(
                    &root, &lock, old_id, &old_meta, &old_whole, failure,
                )),
            };
        }
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(err(e)),
    };
    publish_new(
        source, manifest, expect, entries, state, recheck, &targets, &root, &lock,
    )
}

fn mismatch_message(found: &ExpectedRelease, expect: &ExpectedRelease) -> String {
    let label = |r: &ExpectedRelease| format!("{}, manifest {}", r.tag, &r.manifest_sha256[..12]);
    let what = if found.tag != expect.tag {
        format!(
            "Önbellekte başka bir sürümün ({}) paketi var (istenen: {})",
            found.tag, expect.tag
        )
    } else {
        format!(
            "Önbellek mevcut ancak onaylanan sürüm/manifest/hedef setiyle eşleşmiyor (kayıt: {}; istenen: {})",
            label(found),
            label(expect)
        )
    };
    format!(
        "{what}; doğrulanmadı ve üzerine yazılmadı. Normal kurulum paketi kendisi indirir. Eski paketi doğrulayıp değiştirmek ayrı, açıkça onaylanan bir adımdır."
    )
}

/// A failed replacement puts the verified older package back, never over
/// anything: the slot must still be empty, and the superseded file must still
/// be the verified package byte for byte (with the root and lock unchanged).
/// Anything else stays where it is and its path is reported.
fn restore_superseded(
    root: &Root,
    lock: &HeldLock,
    old_id: Id,
    old_meta: &Metadata,
    old_whole: &str,
    failure: String,
) -> String {
    let kept = root.canonical.join(SUPERSEDED);
    let proven = root
        .verify()
        .and_then(|()| lock.verify(&root.dir))
        .and_then(|()| sha_of_leaf(root, SUPERSEDED, old_meta))
        .and_then(|sha| {
            if sha == old_whole {
                Ok(())
            } else {
                Err("içerik değişti".into())
            }
        });
    if let Err(e) = proven {
        return format!(
            "{failure}; eski paket doğrulanamadığı için geri konmadı ({e}), olduğu gibi duruyor: {}",
            kept.display()
        );
    }
    let back = native_move_no_replace(
        &root.dir,
        OsStr::new(SUPERSEDED),
        old_id,
        &root.dir,
        OsStr::new(CACHE),
    );
    if let Err(e) = back {
        return format!(
            "{failure}; eski paket geri konamadı ({e}), olduğu gibi duruyor: {}",
            kept.display()
        );
    }
    match sha_of_leaf(root, CACHE, old_meta) {
        Ok(sha) if sha == old_whole => format!("{failure}; eski paket doğrulanarak yerine konuldu"),
        _ => format!(
            "{failure}; eski paket yerine konuldu ancak doğrulanamadı, elle inceleyin: {}",
            root.canonical.join(CACHE).display()
        ),
    }
}

/// Deletes the superseded file through a handle opened with DELETE access that
/// denies writers and deleters (share: read only). Under that handle its size,
/// time and whole-file SHA-256 must still be the verified package's, and the
/// root and cache lock unchanged, before the disposition is set. No pathname
/// unlink, and nothing that cannot be proven is deleted.
#[cfg(windows)]
fn remove_superseded(root: &Root, lock: &HeldLock, expected: &Metadata, whole: &str) -> Result<()> {
    use cap_std::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_READ_DATA, FILE_SHARE_READ, FileDispositionInfo, SYNCHRONIZE,
        SetFileInformationByHandle,
    };
    root.verify()?;
    lock.verify(&root.dir)?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .access_mode(DELETE | FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ);
    let mut file = root.dir.open_with(SUPERSEDED, &options).map_err(err)?;
    let meta = file.metadata().map_err(err)?;
    if !same(expected, &meta)? {
        return Err("Değiştirilen paket dosyasının kimliği değişti; silinmedi".into());
    }
    // Writers are denied while this handle is open, so these are the bytes
    // that are deleted.
    if whole_sha(&mut file, expected.len())? != whole {
        return Err("Değiştirilen paket dosyasının içeriği değişti; silinmedi".into());
    }
    let after = file.metadata().map_err(err)?;
    if !same(expected, &after)? {
        return Err("Değiştirilen paket dosyası okunurken değişti; silinmedi".into());
    }
    root.verify()?;
    lock.verify(&root.dir)?;
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the verified file handle is live and was opened without write or
    // delete sharing, so the disposition applies to exactly the bytes checked.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    Ok(())
}

/// No handle-bound delete is verified here: the file is kept and reported.
#[cfg(not(windows))]
fn remove_superseded(_: &Root, _: &HeldLock, _: &Metadata, _: &str) -> Result<()> {
    Err("Bu platformda kimliğe bağlı silme doğrulanmadı".into())
}

#[allow(clippy::too_many_arguments)]
fn publish_new(
    source: &Source,
    manifest: &Manifest,
    expect: &ExpectedRelease,
    entries: &[(&'static str, PathBuf)],
    state: &Path,
    recheck: &dyn Fn() -> Result<()>,
    targets: &[Target],
    root: &Root,
    lock: &HeldLock,
) -> Result<PreparedStatus> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).follow(FollowSymlinks::No);
    let candidate = root
        .dir
        .open_with(PENDING, &opts)
        .map_err(|e| format!("Paket indirme hazırlığı açılamadı; mevcut hazırlık dosyasına dokunulmadı. Elle inceleme gerekli; normal kurulum kullanılabilir: {e}"))?;
    let meta = candidate.metadata().map_err(err)?;
    if !regular(&meta) {
        return Err("Paket indirme hazırlığı geçersiz".into());
    }
    let pending_identity = id(&meta);
    let mut file = candidate;
    // The blob never receives executable permissions or an executable extension.
    #[cfg(unix)]
    {
        use cap_std::fs::PermissionsExt;
        file.set_permissions(cap_std::fs::Permissions::from_mode(0o600))
            .map_err(err)?;
    }
    file.write_all(&[0; HEADER_CAP as usize]).map_err(err)?;
    let mut header = Header {
        release: expect.clone(),
        assets: vec![],
    };
    for t in targets.iter().filter(|t| !t.already_current()) {
        let (digest, bytes) = download_verified(source, t.tool, &expect.tag, manifest)?;
        file.write_all(&bytes).map_err(err)?;
        header.assets.push(Asset {
            tool: t.tool.into(),
            digest,
            bytes: bytes.len() as u64,
        });
    }
    if header.assets.is_empty() {
        return Err("İndirilecek yeni paket dosyası yok".into());
    }
    let bytes = serde_json::to_vec(&header).map_err(err)?;
    if bytes.len() > HEADER_CAP as usize - 12 {
        return Err("Paket indirme başlığı sınırı aşıyor".into());
    }
    file.seek(SeekFrom::Start(0)).map_err(err)?;
    file.write_all(MAGIC).map_err(err)?;
    file.write_all(&(bytes.len() as u32).to_le_bytes())
        .map_err(err)?;
    file.write_all(&bytes).map_err(err)?;
    file.sync_all().map_err(err)?;
    drop(file);
    let mut checked = Reader::open(root, PENDING)?;
    if id(&checked.meta) != pending_identity {
        return Err("Paket indirme hazırlığı değişti".into());
    }
    checked.verify_all()?;
    // Nothing is published if the checked release, source, target paths or
    // installed bytes changed while downloading, or recovery is outstanding.
    recheck()?;
    intent_clear(state)?;
    if target_digest(entries, manifest)? != expect.target_digest {
        return Err("Onaylanan paket hedef kimliği değişti".into());
    }
    root.verify()?;
    lock.verify(&root.dir)?;
    checked.verify()?;
    drop(checked);
    // The destination must still be absent at the actual OS rename, not
    // merely at the earlier preflight. Never replace or delete any slot.
    // Windows binds the source handle to its identity; Unix no-replace is
    // name-based, so a concurrent source substitution fails the postcheck
    // without overwriting or deleting the competing destination.
    native_move_no_replace(
        &root.dir,
        OsStr::new(PENDING),
        pending_identity,
        &root.dir,
        OsStr::new(CACHE),
    )?;
    let published = Reader::open(root, CACHE)?;
    if id(&published.meta) != pending_identity
        || published.header.release != *expect
        || !published.header.matches_targets(targets)
    {
        return Err("Paket indirme önbelleği yayından sonra değişti".into());
    }
    Ok(published.header.status())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ordinary preparation: never replaces a cached package.
    fn prepare(
        source: &Source,
        manifest: &Manifest,
        expect: &ExpectedRelease,
        entries: &[(&'static str, PathBuf)],
        state: &Path,
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<PreparedStatus> {
        super::prepare(source, manifest, expect, entries, state, recheck, None)
    }

    #[test]
    fn preparation_only_hashes_bytes_and_refuses_stale_or_unknown_files() {
        let f = tempfile::tempdir().unwrap();
        let state = f.path().join("state");
        fs::create_dir(&state).unwrap();
        let target = f.path().join("ted-installed");
        fs::write(&target, b"old-not an executable").unwrap();
        let release_dir = f.path().join("fixture/repo/releases/download/v2");
        fs::create_dir_all(&release_dir).unwrap();
        let bytes = b"new-not an executable";
        let digest = sha256_hex(bytes);
        let name = asset_names("ted").remove(0);
        fs::write(release_dir.join(&name), bytes).unwrap();
        let sums = format!("{digest}  {name}\n");
        // Source's release URLs use an already percent-encoded local file URI,
        // the same disposable test fixture shape as bundle_regression.
        let canonical = fs::canonicalize(f.path())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let path = canonical.strip_prefix("//?/").unwrap_or(&canonical);
        let mut uri = if path.starts_with('/') {
            "file://".to_owned()
        } else {
            "file:///".to_owned()
        };
        for b in path.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'/' | b':' | b'.' | b'-' | b'_' | b'~') {
                uri.push(b as char);
            } else {
                uri.push_str(&format!("%{b:02X}"));
            }
        }
        let source = Source::resolve(Some("fixture/repo"), Some(&uri), None).unwrap();
        let manifest = parse_manifest(&source, "v2", sums.as_bytes()).unwrap();
        let entries = [("ted", target.clone())];
        let expect = ExpectedRelease {
            tag: "v2".into(),
            manifest_sha256: manifest.digest.clone(),
            source_id: source_id(&source),
            target_digest: target_digest(&entries, &manifest).unwrap(),
        };
        // A late approval change publishes no cache and retains the pending
        // file for manual review, without a pathname-based unlink race.
        let calls = std::cell::Cell::new(0);
        assert!(
            prepare(&source, &manifest, &expect, &entries, &state, &|| {
                calls.set(calls.get() + 1);
                if calls.get() > 1 {
                    Err("review changed".into())
                } else {
                    Ok(())
                }
            })
            .is_err()
        );
        assert!(!state.join(CACHE).exists());
        let retained = fs::read(state.join(PENDING)).unwrap();
        assert!(prepare(&source, &manifest, &expect, &entries, &state, &|| Ok(())).is_err());
        assert_eq!(fs::read(state.join(PENDING)).unwrap(), retained);
        // This is disposable fixture setup, not product cleanup.
        fs::remove_file(state.join(PENDING)).unwrap();
        // Competing cache appears after the initial absence check, right at
        // the second approval check (post-download, before native publish).
        let calls = std::cell::Cell::new(0);
        let foreign = b"foreign cache must survive";
        assert!(
            prepare(&source, &manifest, &expect, &entries, &state, &|| {
                calls.set(calls.get() + 1);
                if calls.get() == 2 {
                    fs::write(state.join(CACHE), foreign).unwrap();
                }
                Ok(())
            })
            .is_err()
        );
        assert_eq!(fs::read(state.join(CACHE)).unwrap(), foreign);
        assert!(state.join(PENDING).is_file());
        assert_eq!(fs::read(&target).unwrap(), b"old-not an executable");
        // Disposable fixture only: clear the two separate synthetic files.
        fs::remove_file(state.join(CACHE)).unwrap();
        fs::remove_file(state.join(PENDING)).unwrap();
        let receipt = prepare(&source, &manifest, &expect, &entries, &state, &|| Ok(())).unwrap();
        assert_eq!(receipt.bytes, bytes.len() as u64);
        // Rechecking the same exact recorded release may reuse the full cache
        // without a second fetch. A newer release cannot overwrite the
        // known verified slot; no more generations accumulate on disk.
        fs::remove_file(release_dir.join(&name)).unwrap();
        assert_eq!(
            prepare(&source, &manifest, &expect, &entries, &state, &|| Ok(()))
                .unwrap()
                .bytes,
            receipt.bytes
        );
        fs::write(release_dir.join(&name), bytes).unwrap();
        let newer_dir = f.path().join("fixture/repo/releases/download/v3");
        fs::create_dir_all(&newer_dir).unwrap();
        fs::write(newer_dir.join(&name), bytes).unwrap();
        let newer_manifest = parse_manifest(&source, "v3", sums.as_bytes()).unwrap();
        let newer = ExpectedRelease {
            tag: "v3".into(),
            manifest_sha256: newer_manifest.digest.clone(),
            ..expect.clone()
        };
        let prior_cache = fs::read(state.join(CACHE)).unwrap();
        let rejected = prepare(&source, &newer_manifest, &newer, &entries, &state, &|| {
            Ok(())
        })
        .unwrap_err();
        assert!(rejected.contains("üzerine yazılmadı"));
        assert!(
            rejected.contains("(v2)") && rejected.contains("istenen: v3"),
            "names the cached release and the requested one: {rejected}"
        );
        assert_eq!(fs::read(state.join(CACHE)).unwrap(), prior_cache);
        assert!(status(&state, &newer).is_none());
        assert_eq!(status(&state, &expect).unwrap().tag, "v2");
        assert!(!state.join(PENDING).exists());
        assert_eq!(
            read_asset(&state, &expect, "ted", &digest).as_deref(),
            Some(bytes.as_slice())
        );
        let mut stale = expect.clone();
        stale.target_digest = "0".repeat(64);
        assert!(status(&state, &stale).is_none());
        assert!(read_asset(&state, &stale, "ted", &digest).is_none());
        assert!(prepare(&source, &manifest, &stale, &entries, &state, &|| Ok(())).is_err());
        // Reused cached data is hashed independently of its metadata record.
        let mut tamper = fs::OpenOptions::new()
            .write(true)
            .open(state.join(CACHE))
            .unwrap();
        tamper.seek(SeekFrom::Start(HEADER_CAP)).unwrap();
        tamper.write_all(b"X").unwrap();
        drop(tamper);
        assert!(read_asset(&state, &expect, "ted", &digest).is_none());
        assert!(prepare(&source, &manifest, &expect, &entries, &state, &|| Ok(())).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"old-not an executable");
        assert!(intent_clear(&state).is_ok());
        // A previously existing unowned pending/cache leaf is not deleted,
        // even though ordinary installer download remains available.
        fs::remove_file(state.join(CACHE)).unwrap();
        fs::write(state.join(PENDING), b"foreign").unwrap();
        assert!(prepare(&source, &manifest, &expect, &entries, &state, &|| Ok(())).is_err());
        assert_eq!(fs::read(state.join(PENDING)).unwrap(), b"foreign");
    }
    /// A disposable release source with one installed target and a state folder.
    struct Lab {
        dir: tempfile::TempDir,
        state: PathBuf,
        target: PathBuf,
        source: Source,
        entries: Vec<(&'static str, PathBuf)>,
    }

    impl Lab {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let state = dir.path().join("state");
            fs::create_dir(&state).unwrap();
            let target = dir.path().join("ted-installed");
            fs::write(&target, b"old-not an executable").unwrap();
            let canonical = fs::canonicalize(dir.path())
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let path = canonical.strip_prefix("//?/").unwrap_or(&canonical);
            let mut uri = if path.starts_with('/') {
                "file://".to_owned()
            } else {
                "file:///".to_owned()
            };
            for b in path.bytes() {
                if b.is_ascii_alphanumeric() || matches!(b, b'/' | b':' | b'.' | b'-' | b'_' | b'~')
                {
                    uri.push(b as char);
                } else {
                    uri.push_str(&format!("%{b:02X}"));
                }
            }
            let source = Source::resolve(Some("fixture/repo"), Some(&uri), None).unwrap();
            let entries = vec![("ted", target.clone())];
            Self {
                dir,
                state,
                target,
                source,
                entries,
            }
        }

        /// Publishes `bytes` as the ted asset of `tag` and reviews that release.
        fn release(&self, tag: &str, bytes: &[u8]) -> (Manifest, ExpectedRelease, String) {
            let release_dir = self
                .dir
                .path()
                .join(format!("fixture/repo/releases/download/{tag}"));
            fs::create_dir_all(&release_dir).unwrap();
            let digest = sha256_hex(bytes);
            let name = asset_names("ted").remove(0);
            fs::write(release_dir.join(&name), bytes).unwrap();
            let sums = format!("{digest}  {name}\n");
            let manifest = parse_manifest(&self.source, tag, sums.as_bytes()).unwrap();
            let expect = ExpectedRelease {
                tag: tag.into(),
                manifest_sha256: manifest.digest.clone(),
                source_id: source_id(&self.source),
                target_digest: target_digest(&self.entries, &manifest).unwrap(),
            };
            (manifest, expect, digest)
        }

        fn prepare(
            &self,
            manifest: &Manifest,
            expect: &ExpectedRelease,
            replace: bool,
        ) -> Result<PreparedStatus> {
            // The person's choice names the package that was shown.
            let receipt: Option<String> = replace.then(|| {
                stale(&self.state, expect)
                    .map(|s| s.receipt)
                    .unwrap_or_else(|| "no-package-shown".into())
            });
            super::prepare(
                &self.source,
                manifest,
                expect,
                &self.entries,
                &self.state,
                &|| Ok(()),
                receipt.as_deref(),
            )
        }
    }

    #[test]
    fn an_explicit_reprepare_replaces_a_verified_old_package_and_cleans_only_that_file() {
        let lab = Lab::new();
        let (m2, e2, _) = lab.release("v2", b"package-two");
        let (m3, e3, d3) = lab.release("v3", b"package-three");
        lab.prepare(&m2, &e2, false).unwrap();
        // Ordinary preparation never replaces it, and the person is told why.
        let refused = lab.prepare(&m3, &e3, false).unwrap_err();
        assert!(
            refused.contains("(v2)")
                && refused.contains("istenen: v3")
                && refused.contains("üzerine yazılmadı"),
            "{refused}"
        );
        let shown = stale(&lab.state, &e3).unwrap();
        assert_eq!((shown.tag.as_str(), shown.same_tag), ("v2", false));
        assert_eq!(shown.receipt.len(), 64);
        assert!(
            stale(&lab.state, &e2).is_none(),
            "the matching package is not stale"
        );
        // The explicit choice verifies, moves aside, prepares and cleans.
        let receipt = lab.prepare(&m3, &e3, true).unwrap();
        assert_eq!(receipt.tag, "v3");
        assert_eq!(
            read_asset(&lab.state, &e3, "ted", &d3).as_deref(),
            Some(b"package-three".as_slice())
        );
        assert!(status(&lab.state, &e2).is_none());
        assert!(!lab.state.join(PENDING).exists());
        #[cfg(windows)]
        assert!(
            !lab.state.join(SUPERSEDED).exists() && leftover(&lab.state).is_none(),
            "the verified superseded file is deleted by handle"
        );
        // Where no handle-bound delete is verified the file is kept and its path
        // is reported, never removed by name.
        #[cfg(not(windows))]
        {
            assert!(lab.state.join(SUPERSEDED).is_file());
            assert!(leftover(&lab.state).unwrap().ends_with(SUPERSEDED));
        }
        assert_eq!(fs::read(&lab.target).unwrap(), b"old-not an executable");
    }

    #[test]
    fn a_failed_reprepare_puts_the_verified_old_package_back() {
        let lab = Lab::new();
        let (m2, e2, d2) = lab.release("v2", b"package-two");
        let (m3, e3, _) = lab.release("v3", b"package-three");
        lab.prepare(&m2, &e2, false).unwrap();
        let prior = fs::read(lab.state.join(CACHE)).unwrap();
        let calls = std::cell::Cell::new(0);
        // The review changes after the old package was moved aside and the new
        // one was downloaded: nothing is published.
        let err = super::prepare(
            &lab.source,
            &m3,
            &e3,
            &lab.entries,
            &lab.state,
            &|| {
                calls.set(calls.get() + 1);
                if calls.get() > 1 {
                    Err("review changed".into())
                } else {
                    Ok(())
                }
            },
            Some(&stale(&lab.state, &e3).unwrap().receipt),
        )
        .unwrap_err();
        assert!(
            err.contains("eski paket doğrulanarak yerine konuldu"),
            "{err}"
        );
        assert_eq!(fs::read(lab.state.join(CACHE)).unwrap(), prior);
        assert!(!lab.state.join(SUPERSEDED).exists());
        assert_eq!(status(&lab.state, &e2).unwrap().tag, "v2");
        assert_eq!(
            read_asset(&lab.state, &e2, "ted", &d2).as_deref(),
            Some(b"package-two".as_slice())
        );
    }

    #[test]
    fn a_reprepare_touches_nothing_it_cannot_prove_is_its_own() {
        let lab = Lab::new();
        let (m2, e2, _) = lab.release("v2", b"package-two");
        let (m3, e3, _) = lab.release("v3", b"package-three");
        lab.prepare(&m2, &e2, false).unwrap();
        let cache = lab.state.join(CACHE);
        let good = fs::read(&cache).unwrap();
        // A package whose payload no longer hashes to its header is not "ours".
        let mut tampered = good.clone();
        tampered[HEADER_CAP as usize] ^= 1;
        fs::write(&cache, &tampered).unwrap();
        let err = lab.prepare(&m3, &e3, true).unwrap_err();
        assert!(err.contains("doğrulanamadığı"), "{err}");
        assert_eq!(fs::read(&cache).unwrap(), tampered);
        assert!(!lab.state.join(SUPERSEDED).exists());
        // A foreign file in the cache slot is not a package at all.
        fs::write(&cache, b"not a package").unwrap();
        assert!(lab.prepare(&m3, &e3, true).is_err());
        assert_eq!(fs::read(&cache).unwrap(), b"not a package");
        // An occupied superseded slot or a leftover pending file stops it first.
        fs::write(&cache, &good).unwrap();
        fs::write(lab.state.join(SUPERSEDED), b"someone else's").unwrap();
        let err = lab.prepare(&m3, &e3, true).unwrap_err();
        assert!(err.contains("Elle inceleyin"), "{err}");
        assert_eq!(
            fs::read(lab.state.join(SUPERSEDED)).unwrap(),
            b"someone else's"
        );
        assert_eq!(fs::read(&cache).unwrap(), good);
        fs::remove_file(lab.state.join(SUPERSEDED)).unwrap();
        fs::write(lab.state.join(PENDING), b"half a download").unwrap();
        assert!(lab.prepare(&m3, &e3, true).is_err());
        assert_eq!(
            fs::read(lab.state.join(PENDING)).unwrap(),
            b"half a download"
        );
        assert_eq!(fs::read(&cache).unwrap(), good);
    }

    #[test]
    fn a_same_tag_package_that_does_not_match_is_not_called_another_release() {
        let lab = Lab::new();
        let (m2, e2, _) = lab.release("v2", b"package-two");
        lab.prepare(&m2, &e2, false).unwrap();
        // The same tag republished with other bytes: another manifest and target identity.
        let (m2b, e2b, _) = lab.release("v2", b"package-two-republished");
        assert_ne!(e2.manifest_sha256, e2b.manifest_sha256);
        let refused = lab.prepare(&m2b, &e2b, false).unwrap_err();
        assert!(
            refused.contains("eşleşmiyor") && !refused.contains("başka bir sürümün"),
            "{refused}"
        );
        assert!(refused.contains("doğrulanmadı") && refused.contains("üzerine yazılmadı"));
        let shown = stale(&lab.state, &e2b).unwrap();
        assert_eq!((shown.tag.as_str(), shown.same_tag), ("v2", true));
    }
    #[test]
    fn a_reprepare_is_bound_to_the_exact_cache_that_was_shown() {
        let lab = Lab::new();
        let (m2, e2, _) = lab.release("v2", b"package-two");
        let (m3, e3, _) = lab.release("v3", b"package-three");
        lab.prepare(&m2, &e2, false).unwrap();
        let shown = stale(&lab.state, &e3).unwrap();
        let cache = lab.state.join(CACHE);
        let before = fs::read(&cache).unwrap();
        // The same bytes rewritten later are not the file that was shown.
        let file = fs::OpenOptions::new().write(true).open(&cache).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
            .unwrap();
        drop(file);
        let err = super::prepare(
            &lab.source,
            &m3,
            &e3,
            &lab.entries,
            &lab.state,
            &|| Ok(()),
            Some(&shown.receipt),
        )
        .unwrap_err();
        assert!(err.contains("gösterilenden farklı"), "{err}");
        assert_eq!(fs::read(&cache).unwrap(), before);
        assert!(!lab.state.join(SUPERSEDED).exists() && !lab.state.join(PENDING).exists());
        // A receipt the UI never showed is no choice either.
        assert!(
            super::prepare(
                &lab.source,
                &m3,
                &e3,
                &lab.entries,
                &lab.state,
                &|| Ok(()),
                Some(&"0".repeat(64)),
            )
            .is_err()
        );
        assert_eq!(fs::read(&cache).unwrap(), before);
    }

    #[test]
    fn a_superseded_file_that_changed_is_neither_deleted_nor_restored() {
        let lab = Lab::new();
        let (m2, e2, _) = lab.release("v2", b"package-two");
        let (m3, e3, _) = lab.release("v3", b"package-three");
        lab.prepare(&m2, &e2, false).unwrap();
        let receipt = stale(&lab.state, &e3).unwrap().receipt;
        let superseded = lab.state.join(SUPERSEDED);
        // The file is altered after it was verified and moved aside, while the
        // new package is being prepared; the preparation then succeeds.
        let calls = std::cell::Cell::new(0);
        let changed = b"someone wrote here".to_vec();
        let done = super::prepare(
            &lab.source,
            &m3,
            &e3,
            &lab.entries,
            &lab.state,
            &|| {
                calls.set(calls.get() + 1);
                if calls.get() == 2 {
                    fs::write(&superseded, &changed).unwrap();
                }
                Ok(())
            },
            Some(&receipt),
        );
        assert_eq!(done.unwrap().tag, "v3");
        // Not the verified bytes any more: kept, untouched, path reported.
        assert_eq!(fs::read(&superseded).unwrap(), changed);
        assert!(leftover(&lab.state).is_some());
        // And a failed preparation does not put such a file back over the cache.
        fs::remove_file(&superseded).unwrap();
        fs::remove_file(lab.state.join(CACHE)).unwrap();
        let (m4, e4, _) = lab.release("v4", b"package-four");
        lab.prepare(&m3, &e3, false).unwrap();
        let receipt = stale(&lab.state, &e4).unwrap().receipt;
        let calls = std::cell::Cell::new(0);
        let err = super::prepare(
            &lab.source,
            &m4,
            &e4,
            &lab.entries,
            &lab.state,
            &|| {
                calls.set(calls.get() + 1);
                if calls.get() == 2 {
                    fs::write(&superseded, &changed).unwrap();
                    return Err("review changed".into());
                }
                Ok(())
            },
            Some(&receipt),
        )
        .unwrap_err();
        assert!(
            err.contains("geri konmadı") && err.contains("olduğu gibi duruyor"),
            "{err}"
        );
        assert!(!err.contains("doğrulanarak yerine konuldu"));
        assert!(!lab.state.join(CACHE).exists());
        assert_eq!(fs::read(&superseded).unwrap(), changed);
    }

    #[test]
    fn the_superseded_slot_may_not_alias_an_installed_target() {
        let mut lab = Lab::new();
        let alias = lab.state.join(SUPERSEDED);
        fs::write(&alias, b"old-not an executable").unwrap();
        lab.entries = vec![("ted", alias.clone())];
        let (manifest, expect, _) = lab.release("v2", b"package-two");
        let err = lab.prepare(&manifest, &expect, false).unwrap_err();
        assert!(err.contains("çakışıyor"), "{err}");
        assert_eq!(fs::read(&alias).unwrap(), b"old-not an executable");
    }
}
