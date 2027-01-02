//! Optional download-only cache; deliberately never enters the installed-target
//! staging/rename/execute path. A cached byte sequence is merely a download
//! optimization; every ordinary install must still pass the unchanged gate,
//! current approval/target facts, manifest checksum and candidate version probe.
use super::*;
use crate::update::ExpectedRelease;
use std::io::{Seek, SeekFrom};

const CACHE: &str = "update-prepared-v1.bin";
const PENDING: &str = "update-prepared-v1.pending";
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
            && [CACHE, PENDING, "update-prepared-v1.bin.update-lock"]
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
            // A structurally valid package of ours for another release (its
            // header parsed and matched its length): say which one it is.
            return Err(format!(
                "Önbellekte başka bir sürümün ({}) hazır paketi var; üzerine yazılmadı. Normal kurulum ({}) paketi kendisi indirir. Eski paketin doğrulanıp değiştirilmesi ayrı bir onay adımıdır.",
                reader.header.release.tag, expect.tag
            ));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(err(e)),
    };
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
    let mut checked = Reader::open(&root, PENDING)?;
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
    let published = Reader::open(&root, CACHE)?;
    if id(&published.meta) != pending_identity
        || published.header.release != *expect
        || !published.header.matches_targets(&targets)
    {
        return Err("Paket indirme önbelleği yayından sonra değişti".into());
    }
    Ok(published.header.status())
}

#[cfg(test)]
mod tests {
    use super::*;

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
            rejected.contains("(v2)") && rejected.contains("(v3)"),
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
}
