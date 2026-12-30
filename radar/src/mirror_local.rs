//! Bounded, explicit local-only mirror reads. This module does not use the
//! remote client or writer paths, and never follows links within the mirror.
//! The selected root is trusted; concurrent hostile filesystem replacement is
//! not a security sandbox. Recheck paths at open/read time and fail closed.

use super::{
    line_diff, render_page, sha_hex, Marker, PageMeta, MARKER, MARKER_SCHEMA, STALE_DIR, STALE_NOTE,
};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

const META_LIMIT: usize = 64 * 1024;
const MARKER_LIMIT: usize = 256 * 1024;
const PAGE_LIMIT: usize = 1024 * 1024;
const READ_LIMIT: usize = 32 * 1024 * 1024;
const ENTRY_LIMIT: usize = 20_000;
const PAGE_COUNT_LIMIT: usize = 2_000;
const DEPTH_LIMIT: usize = 64;
const ISSUE_LIMIT: usize = 64;
const STATUS_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const CHILD_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const PATH_LIMIT: usize = 4096;
const HIT_LIMIT: usize = 1_000;
const HIT_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const LINE_LIMIT: usize = 4 * 1024;
const DIFF_LINE_COUNT: usize = 50_000;
const DIFF_OUTPUT_LINES: usize = 2_000;
const DIFF_OUTPUT_BYTES: usize = 1024 * 1024;

fn link_like(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    // Directory junctions and other Windows reparse points are never traversed,
    // even when Rust doesn't classify them as symlinks.
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn relative_name(path: &Path) -> String {
    if path.as_os_str().is_empty() {
        ".".into()
    } else {
        path.to_string_lossy().replace('\\', "/")
    }
}

fn assert_relative(path: &Path) -> Result<()> {
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        bail!("Ayna içi normal göreli yol gerekli (.. veya mutlak yol bileşeni kullanılamaz)");
    }
    if path.as_os_str().len() > PATH_LIMIT {
        bail!("Yerel ayna yol uzunluğu sınırı aşıldı");
    }
    if path.components().count() > DEPTH_LIMIT + 2 {
        bail!("Yerel ayna yol derinliği sınırı aşıldı");
    }
    Ok(())
}

fn public_page_path(path: &Path) -> Result<()> {
    assert_relative(path)?;
    if path.as_os_str().is_empty()
        || path.components().any(|c| {
            let n = c.as_os_str().to_str();
            n.is_none_or(|n| n.starts_with('_') || n.starts_with('.'))
        })
    {
        bail!("Sayfa yolu ayna içindeki normal sayfa klasörü olmalı (_stale/_wiki dahil değil)");
    }
    Ok(())
}

fn open_regular(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    // Do not follow a final-component link introduced between stat and open.
    // Nonblocking Unix opens also avoid hanging on a FIFO replacement.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    options.open(path)
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    let same_metadata = a.len() == b.len() && a.modified().ok() == b.modified().ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        same_metadata && a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(not(unix))]
    {
        // Windows checks full file identity separately on opened handles.
        same_metadata
    }
}

/// Positive single-link identity from the opened file, not a pathname. Windows
/// needs the stable handle API because std's by-handle MetadataExt methods are
/// not stable. Unsupported filesystems fail closed instead of reading an
/// unproven file.
#[cfg(unix)]
fn single_link_identity(file: &File) -> Result<(u64, u128)> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if !meta.is_file() || link_like(&meta) || meta.nlink() != 1 {
        bail!("Hardlink veya normal olmayan dosya reddedildi");
    }
    Ok((meta.dev(), u128::from(meta.ino())))
}

#[cfg(windows)]
fn single_link_identity(file: &File) -> Result<(u64, u128)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileStandardInfo, GetFileInformationByHandleEx, FILE_STANDARD_INFO,
    };
    let mut standard = FILE_STANDARD_INFO::default();
    // SAFETY: file owns a live handle, and standard is a writable buffer
    // of the stated length. Fields are used only on success.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            (&mut standard as *mut FILE_STANDARD_INFO).cast(),
            std::mem::size_of::<FILE_STANDARD_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error()).context("Dosya link sayısı doğrulanamadı");
    }
    let meta = file.metadata()?;
    if !meta.is_file()
        || link_like(&meta)
        || standard.Directory
        || standard.DeletePending
        || standard.NumberOfLinks != 1
    {
        bail!("Hardlink veya normal olmayan dosya reddedildi");
    }
    windows_file_identity(file)
}

#[cfg(windows)]
fn windows_file_identity(file: &File) -> Result<(u64, u128)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandleEx, FILE_ID_INFO,
    };
    let mut id = FILE_ID_INFO::default();
    // SAFETY: file owns a live handle and id is a valid writable structure;
    // its fields are inspected only if the call succeeds.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error()).context("Dosya kimliği doğrulanamadı");
    }
    // FILE_ID_INFO also supports 128-bit file IDs (e.g. ReFS).
    let index = u128::from_le_bytes(id.FileId.Identifier);
    if index == 0 {
        bail!("Dosya kimliği doğrulanamadı");
    }
    Ok((id.VolumeSerialNumber, index))
}

#[cfg(not(any(unix, windows)))]
fn single_link_identity(_file: &File) -> Result<(u64, u128)> {
    bail!("Bu platformda dosya kimliği/link sayısı doğrulanamıyor")
}

/// Hold the startup directory handle so file IDs cannot be reused while the
/// agent scope is alive, and verify its identity against the path on reads.
#[derive(Debug)]
pub(crate) struct AgentRoot {
    path: PathBuf,
    identity: (u64, u128),
    _handle: File,
}

fn directory_handle(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0220_0000); // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || link_like(&meta) {
        bail!("Ajan ayna kökü normal, bağlantısız klasör değil");
    }
    Ok(file)
}

#[cfg(unix)]
fn directory_file_identity(file: &File) -> Result<(u64, u128)> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if !meta.is_dir() || link_like(&meta) {
        bail!("Ajan ayna kökü doğrulanamadı");
    }
    Ok((meta.dev(), u128::from(meta.ino())))
}

#[cfg(windows)]
fn directory_file_identity(file: &File) -> Result<(u64, u128)> {
    windows_file_identity(file)
}

#[cfg(not(any(unix, windows)))]
fn directory_file_identity(_file: &File) -> Result<(u64, u128)> {
    bail!("Bu platformda ayna kökü kimliği doğrulanamıyor")
}

fn verify_directory_identity(path: &Path, meta: &Metadata, expected: (u64, u128)) -> Result<()> {
    #[cfg(unix)]
    let actual = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), u128::from(meta.ino()))
    };
    #[cfg(not(unix))]
    let actual = {
        let _ = meta;
        directory_file_identity(&directory_handle(path)?)?
    };
    let _ = path;
    if actual != expected {
        bail!("Ajan oturumunda sabitlenmiş ayna kökü kimliği değişti");
    }
    Ok(())
}

struct LocatedPage {
    path: PathBuf,
    meta: PageMeta,
    pages: Option<Vec<(PathBuf, PageMeta)>>,
}

struct Reader {
    selected: PathBuf,
    root: PathBuf,
    pinned_identity: Option<(u64, u128)>,
    bytes: usize,
    entries: usize,
    issue_count: usize,
    issues: Vec<Value>,
}

impl Reader {
    fn new(dir: &Path) -> Result<Self> {
        Self::new_internal(dir, None)
    }

    fn new_pinned(root: &AgentRoot) -> Result<Self> {
        Self::new_internal(&root.path, Some(root.identity))
    }

    fn new_internal(dir: &Path, pinned_identity: Option<(u64, u128)>) -> Result<Self> {
        let selected: PathBuf = dir.components().collect();
        let meta = fs::symlink_metadata(&selected).context("Ayna klasörü okunamadı")?;
        if link_like(&meta) || !meta.is_dir() {
            bail!("Ayna kökü normal bir klasör olmalı (symlink/junction değil)");
        }
        let root = selected.canonicalize().context("Ayna kökü çözümlenemedi")?;
        if let Some(expected) = pinned_identity {
            if root != selected {
                bail!("Ajan oturumunda sabitlenmiş ayna kökü değişti");
            }
            verify_directory_identity(&root, &meta, expected)?;
        }
        let mut reader = Self {
            selected,
            root,
            pinned_identity,
            bytes: 0,
            entries: 0,
            issue_count: 0,
            issues: Vec::new(),
        };
        let marker = reader
            .read_text(Path::new(MARKER), MARKER_LIMIT)
            .context("Geçerli yerel .radar-mirror gerekli; taşıma/yenileme otomatik yapılmaz")?;
        let marker: Marker = serde_json::from_str(&marker).context("Ayna işaretçisi geçersiz")?;
        if marker.schema != MARKER_SCHEMA {
            bail!("Desteklenmeyen yerel ayna şeması: {}", marker.schema);
        }
        Ok(reader)
    }

    /// Check every descendant component without following a symlink/reparse point.
    /// Missing paths are distinct from unsafe/unreadable ones.
    fn checked(&self, rel: &Path) -> Result<Option<Metadata>> {
        assert_relative(rel)?;
        let root_meta = fs::symlink_metadata(&self.root).context("Ayna kökü artık okunamıyor")?;
        if link_like(&root_meta) || !root_meta.is_dir() || self.root.canonicalize()? != self.root {
            bail!("Ayna kökü değişti");
        }
        if let Some(expected) = self.pinned_identity {
            verify_directory_identity(&self.root, &root_meta, expected)?;
        }
        if rel.as_os_str().is_empty() {
            return Ok(Some(root_meta));
        }
        let mut full = self.root.clone();
        let mut components = rel.components().peekable();
        while let Some(part) = components.next() {
            full.push(part.as_os_str());
            let meta = match fs::symlink_metadata(&full) {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            if link_like(&meta) {
                bail!("Symlink/junction/reparse noktası reddedildi");
            }
            if components.peek().is_some() {
                if !meta.is_dir() {
                    bail!("Ara yol klasör değil");
                }
            } else {
                if !full.canonicalize()?.starts_with(&self.root) {
                    bail!("Yol ayna kökü dışına çözülüyor");
                }
                return Ok(Some(meta));
            }
        }
        Ok(None)
    }

    fn read_text(&mut self, rel: &Path, cap: usize) -> Result<String> {
        let before = self.checked(rel)?.ok_or_else(|| anyhow!("Dosya yok"))?;
        if !before.is_file() {
            bail!("Normal dosya gerekli");
        }
        if self.bytes >= READ_LIMIT {
            bail!("Toplam yerel okuma sınırı aşıldı");
        }
        let limit = cap.min(READ_LIMIT.saturating_sub(self.bytes));
        if before.len() > limit as u64 {
            bail!("Dosya/toplam okuma bayt sınırı aşıldı ({limit})");
        }
        let mut file = open_regular(&self.root.join(rel))?;
        let opened = file.metadata()?;
        if !opened.is_file() || link_like(&opened) || !same_file(&before, &opened) {
            bail!("Dosya açılış sırasında değişti veya normal dosya değil");
        }
        let identity = single_link_identity(&file)?;
        let mut buf = Vec::new();
        let read = (&mut file).take(limit as u64 + 1).read_to_end(&mut buf);
        self.bytes = self.bytes.saturating_add(buf.len());
        read?;
        if buf.len() > limit {
            bail!("Dosya/toplam okuma bayt sınırı aşıldı ({limit})");
        }
        let after = self
            .checked(rel)?
            .ok_or_else(|| anyhow!("Dosya okuma sırasında kayboldu"))?;
        if !same_file(&opened, &file.metadata()?)
            || !same_file(&opened, &after)
            || single_link_identity(&file)? != identity
        {
            bail!("Dosya okuma sırasında değişti");
        }
        // Verify that the checked path still opens the *same* regular file,
        // including on Windows where stable std Metadata lacks a file index.
        #[cfg(windows)]
        {
            let reopened = open_regular(&self.root.join(rel))?;
            if single_link_identity(&reopened)? != identity
                || !same_file(&opened, &reopened.metadata()?)
            {
                bail!("Yerel dosya yolu okuma sırasında değişti");
            }
        }
        String::from_utf8(buf).context("Yerel dosya UTF-8 değil")
    }

    fn meta(&mut self, path: &Path) -> Result<PageMeta> {
        self.meta_mode(path, false)
    }

    fn meta_mode(&mut self, path: &Path, strict_object: bool) -> Result<PageMeta> {
        let text = self.read_text(&path.join("meta.json"), META_LIMIT)?;
        let meta: PageMeta = serde_json::from_str(&text).context("meta.json geçersiz")?;
        if strict_object && !legacy_meta_object(&text)? {
            bail!("Invalid legacy metadata object");
        }
        if meta.id.is_empty() || meta.id.len() > 64 || !meta.id.bytes().all(|b| b.is_ascii_digit())
        {
            bail!("meta.json sayfa kimliği geçersiz");
        }
        Ok(meta)
    }

    fn issue(&mut self, rel: &Path, error: impl std::fmt::Display) {
        self.issue_count += 1;
        if self.issues.len() < ISSUE_LIMIT {
            self.issues.push(json!({
                "path": relative_name(rel),
                "error": error.to_string()
            }));
        }
    }

    fn complete(&self) -> bool {
        self.issue_count == 0
    }

    fn evidence(&self, value: &mut Value) {
        value["source"] = json!("local_mirror");
        value["complete"] = json!(self.complete());
        value["issue_count"] = json!(self.issue_count);
        value["issues"] = json!(self.issues);
        value["bytes_read"] = json!(self.bytes);
        value["entries_scanned"] = json!(self.entries);
    }

    ///  Iterative bounded walk; stable order for entries actually inspected.
    ///  Never follow links even if they resolve within the mirror.
    fn dirs(&mut self, start: &Path, reserved: bool) -> Vec<PathBuf> {
        let mut stack = vec![(start.to_path_buf(), 0usize)];
        let mut found = Vec::new();
        while let Some((rel, depth)) = stack.pop() {
            if self.entries >= ENTRY_LIMIT {
                self.issue(&rel, "Ayna tarama kayıt sınırı aşıldı");
                break;
            }
            let rd = match self.checked(&rel) {
                Ok(Some(meta)) if meta.is_dir() => fs::read_dir(self.root.join(&rel)),
                Ok(None) => continue,
                Ok(Some(_)) => {
                    self.issue(&rel, "Klasör değil");
                    continue;
                }
                Err(e) => {
                    self.issue(&rel, e);
                    continue;
                }
            };
            let rd = match rd {
                Ok(rd) => rd,
                Err(e) => {
                    self.issue(&rel, e);
                    continue;
                }
            };
            if !rel.as_os_str().is_empty() && rel != start {
                found.push(rel.clone());
            }
            let mut next = Vec::new();
            for entry in rd {
                if self.entries >= ENTRY_LIMIT {
                    self.issue(&rel, "Ayna tarama kayıt sınırı aşıldı");
                    break;
                }
                self.entries += 1;
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(e) => {
                        self.issue(&rel, e);
                        continue;
                    }
                };
                let name = entry.file_name();
                let Some(name_str) = name.to_str() else {
                    self.issue(&rel, "UTF-8 olmayan klasör/dosya adı atlandı");
                    continue;
                };
                if !reserved && (name_str.starts_with('_') || name_str.starts_with('.')) {
                    continue;
                }
                let child = rel.join(name);
                // DirEntry::metadata does not follow links; explicit reads and
                // directory descent still re-check each component.
                match entry.metadata() {
                    Ok(meta) if link_like(&meta) => {
                        self.issue(&child, "Symlink/junction/reparse noktası reddedildi")
                    }
                    Ok(meta) if meta.is_dir() => {
                        if depth >= DEPTH_LIMIT {
                            self.issue(&child, "Ayna tarama derinlik sınırı aşıldı");
                        } else {
                            next.push((child, depth + 1));
                        }
                    }
                    Ok(_) => {} // ordinary files are read only via explicit names
                    Err(e) => self.issue(&child, e),
                }
            }
            next.sort_by(|a, b| b.0.cmp(&a.0));
            stack.extend(next);
        }
        found
    }

    fn pages(&mut self) -> Vec<(PathBuf, PageMeta)> {
        self.pages_mode(false)
    }

    fn pages_mode(&mut self, full_bundle: bool) -> Vec<(PathBuf, PageMeta)> {
        let mut pages = Vec::new();
        let mut seen = BTreeSet::new();
        for dir in self.dirs(Path::new(""), false) {
            if pages.len() >= PAGE_COUNT_LIMIT {
                self.issue(&dir, "Sayfa tarama sınırı aşıldı");
                break;
            }
            if full_bundle {
                // Retirement markers belong only to retired page directories.
                // A note in the active catalog contradicts active membership,
                // even when all other page bytes happen to match the baseline.
                match self.checked(&dir.join(STALE_NOTE)) {
                    Ok(None) => {}
                    Ok(Some(_)) => self.issue(&dir, "Retirement marker in active catalog"),
                    Err(e) => self.issue(&dir, e),
                }
            }
            match self.checked(&dir.join("meta.json")) {
                Ok(None) => {
                    match self.checked(&dir.join("page.md")) {
                        Ok(Some(_)) => self.issue(&dir, "page.md var fakat meta.json yok"),
                        Ok(None) => {}
                        Err(e) => self.issue(&dir, e),
                    }
                    if full_bundle {
                        // A partial page write may have left only raw or
                        // derived files. Its missing ID prevents catalog proof.
                        match any_derived_or_raw(self, &dir) {
                            Ok(false) => {}
                            Ok(true) => {
                                self.issue(&dir, "Partial legacy bundle with missing metadata")
                            }
                            Err(e) => self.issue(&dir, e),
                        }
                    }
                    continue;
                }
                Err(e) => {
                    self.issue(&dir, e);
                    continue;
                }
                Ok(Some(_)) => {}
            }
            match self.meta_mode(&dir, full_bundle) {
                Ok(meta) => {
                    if !seen.insert(meta.id.clone()) {
                        self.issue(&dir, "Yinelenen yerel sayfa kimliği");
                    }
                    pages.push((dir, meta));
                }
                Err(e) => self.issue(&dir, e),
            }
        }
        pages
    }

    fn stale_count(&mut self) -> usize {
        let mut count = 0;
        for dir in self.dirs(Path::new(STALE_DIR), true) {
            match self.checked(&dir.join(STALE_NOTE)) {
                Ok(Some(meta)) if meta.is_file() => count += 1,
                Ok(Some(_)) => self.issue(&dir, "stale.json normal dosya değil"),
                Ok(None) => {}
                Err(e) => self.issue(&dir, e),
            }
        }
        count
    }

    fn relative_candidate(&self, full: &Path) -> Option<PathBuf> {
        full.strip_prefix(&self.selected)
            .or_else(|_| full.strip_prefix(&self.root))
            .ok()
            .map(Path::to_path_buf)
    }

    /// A direct path is resolved only lexically under the selected root before
    /// any filesystem read. Numeric ID lookup requires a complete scan.
    fn locate(&mut self, cwd: &Path, target: &str) -> Result<LocatedPage> {
        if target.is_empty() {
            bail!("Sayfa kimliği veya klasörü gerekli");
        }
        if target.chars().all(|c| c.is_ascii_digit()) {
            let pages = self.pages();
            if !self.complete() {
                bail!("Ayna taraması eksik/belirsiz; kimlik doğrulanamadı. Kesin ayna içi sayfa yolunu kullanın veya status ile sorunları inceleyin");
            }
            let (path, meta) = pages
                .iter()
                .find(|(_, m)| m.id == target)
                .ok_or_else(|| anyhow!("Aynada {target} kimlikli sayfa yok"))?;
            return Ok(LocatedPage {
                path: path.clone(),
                meta: meta.clone(),
                pages: Some(pages),
            });
        }
        let mut target: PathBuf = Path::new(target)
            .components()
            .filter(|c| *c != Component::CurDir)
            .collect();
        if target.file_name().is_some_and(|n| n == "page.md") {
            target.pop();
        }
        if target.components().any(|c| c == Component::ParentDir) {
            bail!("Sayfa yolunda .. kullanılamaz");
        }
        let mut candidates = Vec::new();
        if target.is_absolute() {
            candidates.push(
                self.relative_candidate(&target)
                    .ok_or_else(|| anyhow!("Sayfa yolu ayna kökü dışında"))?,
            );
        } else {
            // Preserve cwd-relative lookup only if it is lexically inside this
            // root. Never inspect any cwd-relative path outside the mirror.
            if let Some(rel) = self.relative_candidate(&cwd.join(&target)) {
                candidates.push(rel);
            }
            candidates.push(target);
        }
        for rel in candidates {
            public_page_path(&rel)?;
            if self.checked(&rel.join("meta.json"))?.is_some() {
                let meta = self.meta(&rel)?;
                return Ok(LocatedPage {
                    path: rel,
                    meta,
                    pages: None,
                });
            }
        }
        bail!("Ayna içinde sayfa klasörü bulunamadı (meta.json yok)")
    }
}

pub(super) fn status(dir: &Path) -> Result<Value> {
    let mut reader = Reader::new(dir)?;
    let pages = reader.pages();
    let scanned = pages.len();
    let mut rows = Vec::new();
    let mut output_bytes = 0usize;
    for (rel, meta) in pages {
        let (dirty, reason) = match reader.read_text(&rel.join("page.md"), PAGE_LIMIT) {
            Ok(md) => (Some(sha_hex(&md) != meta.content_hash), None),
            Err(e) => {
                let why = e.to_string();
                reader.issue(&rel.join("page.md"), &why);
                (None, Some(why))
            }
        };
        let row = json!({
            "id": meta.id, "title": meta.title, "path": relative_name(&rel),
            "version": meta.version, "dirty": dirty, "dirty_error": reason,
            "space": meta.space, "parent_id": meta.parent_id, "ancestors": meta.ancestors
        });
        let encoded = serde_json::to_string(&row)?.len();
        if output_bytes.saturating_add(encoded) > STATUS_OUTPUT_BYTES {
            reader.issue(&rel, "Durum çıktı bayt sınırı aşıldı");
            break;
        }
        output_bytes += encoded;
        rows.push(row);
    }
    let dirty = rows.iter().filter(|r| r["dirty"] == true).count();
    let unknown = rows.iter().filter(|r| r["dirty"].is_null()).count();
    let before_stale = reader.issue_count;
    let stale = reader.stale_count();
    let mut value = json!({
        "total": rows.len(), "pages_scanned": scanned, "dirty": dirty, "dirty_unknown": unknown,
        "remote_ahead": 0, "remote_checked": false, "stale": stale, "stale_complete": reader.issue_count == before_stale, "pages": rows
    });
    reader.evidence(&mut value);
    Ok(value)
}

fn clipped(s: &str, cap: usize) -> (&str, bool) {
    if s.len() <= cap {
        return (s, false);
    }
    let mut end = cap;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (&s[..end], true)
}

pub(super) fn find(dir: &Path, term: &str, limit: usize) -> Result<Value> {
    if term.trim().is_empty() || term.len() > LINE_LIMIT || !(1..=HIT_LIMIT).contains(&limit) {
        bail!("Arama için boş olmayan terim (en çok {LINE_LIMIT} bayt) ve 1..={HIT_LIMIT} limit gerekli");
    }
    let mut reader = Reader::new(dir)?;
    let pages = reader.pages();
    let needle = term.to_lowercase();
    let mut hits = Vec::new();
    let mut limit_reached = false;
    let mut output_limited = false;
    let mut output_bytes = 0usize;
    'outer: for (rel, meta) in pages {
        let md = match reader.read_text(&rel.join("page.md"), PAGE_LIMIT) {
            Ok(md) => md,
            Err(e) => {
                reader.issue(&rel.join("page.md"), e);
                continue;
            }
        };
        for (n, line) in md.lines().enumerate() {
            if line.to_lowercase().contains(&needle) {
                let (text, text_truncated) = clipped(line.trim(), LINE_LIMIT);
                let (title, title_truncated) = clipped(&meta.title, LINE_LIMIT);
                let hit = json!({
                    "id": meta.id, "title": title, "title_truncated": title_truncated,
                    "file": relative_name(&rel.join("page.md")), "line": n + 1,
                    "text": text, "text_truncated": text_truncated
                });
                let encoded = serde_json::to_string(&hit)?.len();
                if output_bytes.saturating_add(encoded) > HIT_OUTPUT_BYTES {
                    output_limited = true;
                    break 'outer;
                }
                output_bytes += encoded;
                hits.push(hit);
                if hits.len() == limit {
                    limit_reached = true;
                    break 'outer;
                }
            }
        }
    }
    let mut value = json!({
        "term": term, "count": hits.len(), "hits": hits, "limit_reached": limit_reached,
        "output_limited": output_limited
    });
    reader.evidence(&mut value);
    if limit_reached || output_limited {
        value["complete"] = json!(false);
    }
    Ok(value)
}

pub(super) fn show(dir: &Path, cwd: &Path, target: &str) -> Result<Value> {
    let mut reader = Reader::new(dir)?;
    let LocatedPage {
        path: rel,
        meta,
        pages,
    } = reader.locate(cwd, target)?;
    let markdown = reader.read_text(&rel.join("page.md"), PAGE_LIMIT)?;
    let dirty = sha_hex(&markdown) != meta.content_hash;
    let mut children = Vec::new();
    let mut output_bytes = 0usize;
    for (child_path, child) in pages
        .unwrap_or_else(|| reader.pages())
        .into_iter()
        .filter(|(_, m)| m.parent_id.as_deref() == Some(meta.id.as_str()))
    {
        let item = json!({"id": child.id, "title": child.title});
        let encoded = serde_json::to_string(&item)?.len();
        if output_bytes.saturating_add(encoded) > CHILD_OUTPUT_BYTES {
            reader.issue(&child_path, "Alt sayfa çıktı bayt sınırı aşıldı");
            break;
        }
        output_bytes += encoded;
        children.push(item);
    }
    let mut value = json!({
        "id": meta.id, "title": meta.title, "space": meta.space, "version": meta.version,
        "parent_id": meta.parent_id, "ancestors": meta.ancestors, "pulled_at": meta.pulled_at,
        "dirty": dirty, "raw_blocks": meta.raw_blocks, "children": children, "markdown": markdown
    });
    reader.evidence(&mut value);
    Ok(value)
}

pub(super) fn diff(dir: &Path, cwd: &Path, target: &str) -> Result<Value> {
    let mut reader = Reader::new(dir)?;
    let LocatedPage {
        path: rel, meta, ..
    } = reader.locate(cwd, target)?;
    let raw = reader.read_text(&rel.join("raw.xhtml"), PAGE_LIMIT)?;
    let current = reader.read_text(&rel.join("page.md"), PAGE_LIMIT)?;
    if sha_hex(&raw) != meta.baseline_hash {
        bail!("raw.xhtml son çekilen baseline hash ile eşleşmiyor; fark güvenilir değil");
    }
    if !crate::mirror_md::bounded_local_render_input(&raw) {
        bail!("Yerel XHTML ayrıştırma/derinlik sınırı aşıldı; fark hesaplanmadı");
    }
    let (baseline, _) = render_page(&json!({
        "id": meta.id, "title": meta.title, "space": {"key": meta.space},
        "version": {"number": meta.version}, "body": {"storage": {"value": raw}}
    }))?;
    let mut value = json!({
        "id": meta.id, "title": meta.title, "version": meta.version,
        "changed": baseline != current, "added": null, "removed": null, "lines": []
    });
    let too_big = baseline.len() > PAGE_LIMIT
        || baseline
            .lines()
            .count()
            .saturating_add(current.lines().count())
            > DIFF_LINE_COUNT;
    let full = if too_big {
        None
    } else {
        let (old, new): (Vec<_>, Vec<_>) = (baseline.lines().collect(), current.lines().collect());
        line_diff(&old, &new)
    };
    reader.evidence(&mut value);
    let Some(full) = full else {
        value["too_large"] = json!(true);
        value["complete"] = json!(false);
        return Ok(value);
    };
    let added = full.iter().filter(|(k, _)| *k == '+').count();
    let removed = full.iter().filter(|(k, _)| *k == '-').count();
    let mut lines = Vec::new();
    let mut bytes = 0usize;
    let mut truncated = false;
    for (i, (k, l)) in full.iter().enumerate() {
        let lo = i.saturating_sub(2);
        let hi = (i + 3).min(full.len());
        if !full[lo..hi].iter().any(|(op, _)| *op != '=') {
            continue;
        }
        if lines.len() >= DIFF_OUTPUT_LINES || bytes.saturating_add(l.len()) > DIFF_OUTPUT_BYTES {
            truncated = true;
            break;
        }
        bytes += l.len();
        lines.push(json!({"op": k.to_string(), "text": l}));
    }
    value["added"] = json!(added);
    value["removed"] = json!(removed);
    value["lines"] = json!(lines);
    value["truncated"] = json!(truncated);
    if truncated {
        value["complete"] = json!(false);
    }
    Ok(value)
}

const AGENT_EXCERPT_BYTES: usize = 1024;
const AGENT_OUTPUT_BYTES: usize = 64 * 1024;

pub(super) fn pin_agent_root(dir: &Path) -> Result<AgentRoot> {
    let path = Reader::new(dir)?.root;
    let handle = directory_handle(&path)?;
    let identity = directory_file_identity(&handle)?;
    let scope = AgentRoot {
        path,
        identity,
        _handle: handle,
    };
    // Validate marker again under the held directory identity.
    Reader::new_pinned(&scope)?;
    Ok(scope)
}

/// Same Stage A bounded reader, but an intentionally narrower result contract:
/// no arbitrary path, no raw XHTML, no unrestricted page body, citations by
/// exact ID/version/current content SHA and line.
pub(super) fn agent_search(root: &AgentRoot, term: &str, limit: usize) -> Result<Value> {
    let mut reader = Reader::new_pinned(root)?;
    let pages = reader.pages();
    let needle = term.to_lowercase();
    let mut hits = Vec::new();
    let mut bytes = 0usize;
    let mut limit_reached = false;
    let mut output_limited = false;
    let mut excerpt_truncated = false;
    'outer: for (path, meta) in pages {
        let content = match reader.read_text(&path.join("page.md"), PAGE_LIMIT) {
            Ok(content) => content,
            Err(e) => {
                reader.issue(&path.join("page.md"), e);
                continue;
            }
        };
        let mut hash = None;
        for (idx, line) in content.lines().enumerate() {
            if !line.to_lowercase().contains(&needle) {
                continue;
            }
            let hash = hash.get_or_insert_with(|| sha_hex(&content));
            let (excerpt, truncated) = clipped(line, AGENT_EXCERPT_BYTES);
            excerpt_truncated |= truncated;
            let (title, title_truncated) = clipped(&meta.title, AGENT_EXCERPT_BYTES);
            let hit = json!({
                "page_id": meta.id, "title": title, "title_truncated": title_truncated,
                "version": meta.version, "content_sha256": hash, "dirty": *hash != meta.content_hash,
                "line": idx + 1, "excerpt": excerpt, "excerpt_truncated": truncated
            });
            let len = serde_json::to_string(&hit)?.len();
            if bytes.saturating_add(len) > AGENT_OUTPUT_BYTES {
                output_limited = true;
                break 'outer;
            }
            bytes += len;
            hits.push(hit);
            if hits.len() == limit {
                limit_reached = true;
                break 'outer;
            }
        }
    }
    let mut response = json!({"count":hits.len(),"hits":hits,"limit_reached":limit_reached,
        "output_limited":output_limited,"excerpt_truncated":excerpt_truncated});
    reader
        .checked(Path::new(""))?
        .ok_or_else(|| anyhow!("Ajan ayna kökü kayboldu"))?;
    reader.evidence(&mut response);
    response["remote_checked"] = json!(false);
    if limit_reached || output_limited || excerpt_truncated {
        response["complete"] = json!(false);
    }
    Ok(response)
}

pub(super) fn agent_page(
    root: &AgentRoot,
    page_id: &str,
    start_line: usize,
    count: usize,
) -> Result<Value> {
    let mut reader = Reader::new_pinned(root)?;
    // Exact numeric IDs only, validated by Scope; no path from caller.
    let LocatedPage { path, meta, .. } = reader.locate(&root.path, page_id)?;
    let content = reader.read_text(&path.join("page.md"), PAGE_LIMIT)?;
    let content_hash = sha_hex(&content);
    let total = content.lines().count();
    if start_line > total.max(1) {
        bail!("İstenen başlangıç satırı yerel sayfanın dışında");
    }
    let mut lines = Vec::new();
    let mut bytes = 0usize;
    let mut output_limited = false;
    let mut excerpt_truncated = false;
    for (idx, line) in content.lines().enumerate().skip(start_line - 1).take(count) {
        let (excerpt, truncated) = clipped(line, AGENT_EXCERPT_BYTES);
        excerpt_truncated |= truncated;
        let row = json!({"line":idx+1,"excerpt":excerpt,"excerpt_truncated":truncated});
        let len = serde_json::to_string(&row)?.len();
        if bytes.saturating_add(len) > AGENT_OUTPUT_BYTES {
            output_limited = true;
            break;
        }
        bytes += len;
        lines.push(row);
    }
    let next = start_line.saturating_add(lines.len());
    let (title, title_truncated) = clipped(&meta.title, AGENT_EXCERPT_BYTES);
    let mut response = json!({"page_id":meta.id,"title":title,"title_truncated":title_truncated,
        "version":meta.version,"dirty":content_hash != meta.content_hash,"content_sha256":content_hash,
        "start_line":start_line,"lines":lines,"total_lines":total,
        "next_line": (next <= total).then_some(next), "output_limited":output_limited,
        "excerpt_truncated":excerpt_truncated});
    reader
        .checked(Path::new(""))?
        .ok_or_else(|| anyhow!("Ajan ayna kökü kayboldu"))?;
    reader.evidence(&mut response);
    response["remote_checked"] = json!(false);
    if output_limited || excerpt_truncated {
        response["complete"] = json!(false);
    }
    Ok(response)
}

/// Internal one-page sync comparison evidence. Never directly serialized:
/// title, relative path, space and ancestry are used only for comparison.
#[derive(Debug)]
pub(crate) struct SyncLocalSnapshot {
    pub meta: PageMeta,
    pub content_sha256: String,
    pub revision: String,
}

pub(crate) enum SyncLocalEvidence {
    Active(Box<SyncLocalSnapshot>),
    Missing,
    Stale,
    Ambiguous,
    Incomplete,
    BundleBlocked(&'static str),
}

fn sync_page_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes()[0] != b'0'
        && id.bytes().all(|b| b.is_ascii_digit())
}

fn valid_sync_meta(meta: &PageMeta) -> bool {
    let mut ancestors = BTreeSet::new();
    let hash = |s: &str| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let text = |s: &str, max: usize| {
        !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
    };
    sync_page_id(&meta.id)
        && meta.version > 0
        && meta.render_version == super::RENDER_VERSION
        && hash(&meta.content_hash)
        && hash(&meta.baseline_hash)
        && text(&meta.title, 2048)
        && text(&meta.space, 256)
        && meta.ancestors.len() <= DEPTH_LIMIT
        && meta.ancestors.iter().all(|a| {
            sync_page_id(&a.id)
                && a.id != meta.id
                && text(&a.title, 2048)
                && ancestors.insert(&a.id)
        })
        && meta.parent_id.as_deref() == meta.ancestors.last().map(|a| a.id.as_str())
}

/// Use the same bounded and link-checked Reader as local agent browsing. A
/// complete active AND retired catalog is required before comparing a page;
/// a retired copy is never treated as an eligible active source. The existing
/// reader boundary is a trusted root, not a hostile concurrent-FS sandbox.
pub(super) fn sync_local_snapshot(root: &AgentRoot, page_id: &str) -> Result<SyncLocalEvidence> {
    sync_local_snapshot_mode(root, page_id, false)
}

fn legacy_meta_object(text: &str) -> Result<bool> {
    let shape: Value = serde_json::from_str(text)?;
    Ok(shape.is_object()
        && shape["ancestors"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(Value::is_object)))
}

fn any_derived_or_raw(reader: &Reader, dir: &Path) -> Result<bool> {
    for name in ["raw.xhtml", "raw-blocks.json", "outline.md"] {
        if reader.checked(&dir.join(name))?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn sync_local_snapshot_mode(
    root: &AgentRoot,
    page_id: &str,
    full_bundle: bool,
) -> Result<SyncLocalEvidence> {
    ensure_sync_page_id(page_id)?;
    let mut reader = Reader::new_pinned(root)?;
    let active = reader.pages_mode(full_bundle);
    let mut ids: BTreeSet<_> = if full_bundle {
        active.iter().map(|(_, meta)| meta.id.clone()).collect()
    } else {
        BTreeSet::new()
    };
    // The root and reserved _stale container are not themselves page dirs.
    for rel in ["meta.json", "page.md", "_stale/meta.json", "_stale/page.md"] {
        if reader.checked(Path::new(rel))?.is_some() {
            return Ok(SyncLocalEvidence::Incomplete);
        }
    }
    if full_bundle
        && (any_derived_or_raw(&reader, Path::new(""))?
            || any_derived_or_raw(&reader, Path::new(STALE_DIR))?
            || reader.checked(Path::new(STALE_NOTE))?.is_some()
            || reader
                .checked(&Path::new(STALE_DIR).join(STALE_NOTE))?
                .is_some())
    {
        return Ok(SyncLocalEvidence::Incomplete);
    }
    let mut stale_matches = 0usize;
    let mut scanned = active.len();
    for path in reader.dirs(Path::new(STALE_DIR), true) {
        match reader.checked(&path.join("meta.json")) {
            Ok(Some(_)) => {
                if scanned >= PAGE_COUNT_LIMIT {
                    return Ok(SyncLocalEvidence::Incomplete);
                }
                scanned += 1;
                let meta = reader.meta_mode(&path, full_bundle)?;
                if !sync_page_id(&meta.id) {
                    return Ok(SyncLocalEvidence::Incomplete);
                }
                if full_bundle && !ids.insert(meta.id.clone()) && meta.id != page_id {
                    return Ok(SyncLocalEvidence::Incomplete);
                }
                if meta.id == page_id {
                    stale_matches += 1;
                }
            }
            Ok(None) => {
                if reader.checked(&path.join("page.md"))?.is_some()
                    || reader.checked(&path.join(STALE_NOTE))?.is_some()
                    || (full_bundle && any_derived_or_raw(&reader, &path)?)
                {
                    return Ok(SyncLocalEvidence::Incomplete);
                }
            }
            Err(_) => return Ok(SyncLocalEvidence::Incomplete),
        }
    }
    if active.iter().any(|(_, meta)| !sync_page_id(&meta.id)) {
        return Ok(SyncLocalEvidence::Incomplete);
    }
    let active_matches = active.iter().filter(|(_, meta)| meta.id == page_id).count();
    if active_matches + stale_matches > 1 {
        return Ok(SyncLocalEvidence::Ambiguous);
    }
    if !reader.complete() {
        return Ok(SyncLocalEvidence::Incomplete);
    }
    if stale_matches == 1 {
        return Ok(SyncLocalEvidence::Stale);
    }
    let Some((path, meta)) = active.iter().find(|(_, m)| m.id == page_id).cloned() else {
        return Ok(SyncLocalEvidence::Missing);
    };
    if !valid_sync_meta(&meta) {
        return Ok(SyncLocalEvidence::Incomplete);
    }

    let marker = reader.read_text(Path::new(MARKER), MARKER_LIMIT)?;
    let marker_view: Marker = serde_json::from_str(&marker)?;
    if marker_view.schema != MARKER_SCHEMA {
        return Ok(SyncLocalEvidence::Incomplete);
    }
    let meta_text = reader.read_text(&path.join("meta.json"), META_LIMIT)?;
    let current_meta: PageMeta = serde_json::from_str(&meta_text)?;
    if serde_json::to_vec(&meta)? != serde_json::to_vec(&current_meta)? {
        return Ok(SyncLocalEvidence::Incomplete);
    }
    let raw = reader.read_text(&path.join("raw.xhtml"), PAGE_LIMIT)?;
    let markdown = reader.read_text(&path.join("page.md"), PAGE_LIMIT)?;
    // Reconstruct the known baseline rather than trusting a changed stored
    // markdown digest or a corrupted raw.xhtml. No writes, even on divergence.
    if sha_hex(&raw) != meta.baseline_hash || !crate::mirror_md::bounded_local_render_input(&raw) {
        return Ok(SyncLocalEvidence::Incomplete);
    }
    let (rendered, raws) = render_page(&json!({
      "id":meta.id,"title":meta.title,"space":{"key":meta.space},"version":{"number":meta.version},
      "body":{"storage":{"value":raw}}
    }))?;
    if rendered.len() > PAGE_LIMIT || sha_hex(&rendered) != meta.content_hash {
        return Ok(SyncLocalEvidence::Incomplete);
    }
    reader
        .checked(Path::new(""))?
        .context("Pinned mirror root unavailable")?;
    let content_sha256 = sha_hex(&markdown);
    let revision = if full_bundle {
        // Metadata-only validation of the legacy source declaration. This is
        // not an origin attestation or permission to adopt a managed object.
        let marker_shape: Value = serde_json::from_str(&marker)?;
        if !marker_shape.is_object()
            || !marker_shape["sources"]
                .as_array()
                .is_some_and(|sources| sources.iter().all(Value::is_object))
        {
            return Ok(SyncLocalEvidence::BundleBlocked(
                "source_membership_unverified",
            ));
        }
        let Some(lineage) =
            observed_source_lineage(&mut reader, &marker_view, &active, &path, &meta, &meta_text)?
        else {
            return Ok(SyncLocalEvidence::BundleBlocked(
                "source_membership_unverified",
            ));
        };
        let (raw_blocks, outline) = match (
            reader.read_text(&path.join("raw-blocks.json"), PAGE_LIMIT),
            reader.read_text(&path.join("outline.md"), PAGE_LIMIT),
        ) {
            (Ok(raw_blocks), Ok(outline)) => (raw_blocks, outline),
            _ => {
                return Ok(SyncLocalEvidence::BundleBlocked(
                    "derived_files_unavailable",
                ))
            }
        };
        // The legacy writer emits these exact bytes. Do not accept a
        // differently serialized/duplicated JSON map as validated evidence.
        let expected_blocks = serde_json::to_string_pretty(&raws)? + "\n";
        let expected_outline = super::outline_of(&rendered);
        if expected_blocks.len() > PAGE_LIMIT || expected_outline.len() > PAGE_LIMIT {
            return Ok(SyncLocalEvidence::BundleBlocked(
                "derived_files_over_budget",
            ));
        }
        if raws.len() != meta.raw_blocks
            || raw_blocks != expected_blocks
            || outline != expected_outline
        {
            return Ok(SyncLocalEvidence::BundleBlocked("derived_files_mismatch"));
        }
        reader
            .checked(Path::new(""))?
            .context("Pinned mirror root unavailable")?;
        // All five byte identities, legacy source facts and pinned root identity
        // are bound; no path, file content or individual hash leaves this API.
        sha_hex(&serde_json::to_string(&(
            "legacy-mirror-bundle-observation-v1",
            root.identity.0,
            root.identity.1.to_string(),
            sha_hex(&marker),
            relative_name(&path),
            lineage,
            sha_hex(&meta_text),
            &content_sha256,
            &meta.baseline_hash,
            sha_hex(&raw_blocks),
            sha_hex(&outline),
        ))?)
    } else {
        // Keep the existing one-page remote preview contract unchanged.
        sha_hex(&serde_json::to_string(&(
            "mirror-sync-preview-local-v1",
            sha_hex(&marker),
            relative_name(&path),
            sha_hex(&meta_text),
            &content_sha256,
            &meta.baseline_hash,
        ))?)
    };
    Ok(SyncLocalEvidence::Active(Box::new(SyncLocalSnapshot {
        meta,
        content_sha256,
        revision,
    })))
}

/// Source membership is observed only when the selected legacy path is
/// consistent with one explicitly declared source and each local ancestor
/// from that source. Never use marker strings to construct a filesystem path.
fn observed_source_lineage(
    reader: &mut Reader,
    marker: &Marker,
    active: &[(PathBuf, PageMeta)],
    path: &Path,
    meta: &PageMeta,
    selected_meta_bytes: &str,
) -> Result<Option<Vec<String>>> {
    let mut ids = BTreeSet::new();
    let mut dirs = BTreeSet::new();
    if marker.sources.is_empty()
        || marker.sources.len() > PAGE_COUNT_LIMIT
        || !marker.sources.iter().all(|s| {
            sync_page_id(&s.root_page_id)
                && !s.root_title.trim().is_empty()
                && s.root_title.len() <= 2048
                && !s.root_title.chars().any(char::is_control)
                && !s.dir_name.is_empty()
                && s.dir_name.len() <= 128
                && s.dir_name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && ids.insert(&s.root_page_id)
                && dirs.insert(&s.dir_name)
        })
    {
        return Ok(None);
    }
    let mut lineage: Vec<&str> = meta.ancestors.iter().map(|a| a.id.as_str()).collect();
    lineage.push(&meta.id);
    let candidates: Vec<_> = marker
        .sources
        .iter()
        .filter_map(|source| {
            lineage
                .iter()
                .position(|id| *id == source.root_page_id.as_str())
                .map(|at| (source, at))
        })
        .collect();
    let [(source, at)] = candidates.as_slice() else {
        return Ok(None);
    };
    let parts: Vec<_> = path.components().map(|part| part.as_os_str()).collect();
    if parts.len() != lineage.len() - at
        || parts.first().and_then(|p| p.to_str()) != Some(&source.dir_name)
    {
        return Ok(None);
    }
    let mut facts = Vec::new();
    for (depth, id) in lineage[*at..].iter().enumerate() {
        // Join only already-checked components of the selected active path.
        let ancestor_path: PathBuf = parts[..=depth].iter().collect();
        let Some((_, ancestor)) = active.iter().find(|(p, _)| p == &ancestor_path) else {
            return Ok(None);
        };
        let lineage_index = at + depth;
        if ancestor.id != *id
            || !valid_sync_meta(ancestor)
            || ancestor.space != meta.space
            || ancestor.ancestors.len() != lineage_index
            || ancestor
                .ancestors
                .iter()
                .zip(&meta.ancestors)
                .any(|(a, b)| a.id != b.id || a.title != b.title)
            || (depth == 0 && ancestor.title != source.root_title)
            || (lineage_index < meta.ancestors.len()
                && ancestor.title != meta.ancestors[lineage_index].title)
        {
            return Ok(None);
        }
        // Re-read the exact metadata; derive accepts array-form structs, so
        // also require the legacy object shape. No file bytes leave this API.
        let text = reader.read_text(&ancestor_path.join("meta.json"), META_LIMIT)?;
        let fresh: PageMeta = serde_json::from_str(&text)?;
        if !legacy_meta_object(&text)?
            || serde_json::to_vec(&fresh)? != serde_json::to_vec(ancestor)?
            || (ancestor_path == path && text != selected_meta_bytes)
        {
            return Ok(None);
        }
        facts.push(sha_hex(&serde_json::to_string(&(
            relative_name(&ancestor_path),
            sha_hex(&text),
        ))?));
    }
    Ok(Some(facts))
}

fn bundle_outcome(
    evidence: Result<SyncLocalEvidence>,
) -> std::result::Result<Box<SyncLocalSnapshot>, &'static str> {
    match evidence {
        Ok(SyncLocalEvidence::Active(snapshot)) => Ok(snapshot),
        Ok(SyncLocalEvidence::Missing) => Err("local_missing"),
        Ok(SyncLocalEvidence::Stale) => Err("local_stale"),
        Ok(SyncLocalEvidence::Ambiguous) => Err("local_ambiguous"),
        Ok(SyncLocalEvidence::BundleBlocked(reason)) => Err(reason),
        _ => Err("local_incomplete"),
    }
}

/// Two bounded independent observations detect observed changes, not a
/// transactional snapshot. A prior digest is a comparison only, not authority.
fn bundle_readiness_observe(
    page_id: &str,
    expected_revision: Option<&str>,
    mut observe: impl FnMut() -> Result<SyncLocalEvidence>,
) -> Value {
    let mut data = json!({
        "schema":1,"source":"legacy_mirror_bundle_readiness","page_id":page_id,
        "complete":false,"issue_count":1,"outcome":"local_incomplete","local":null,
        "remote_checked":false,"origin_verified":false,"managed_generation_verified":false,
        "checkout_state":"unknown","apply_available":false,"write_allowed":false,
        "consistency":"two_bounded_observations_not_atomic"
    });
    let first = match bundle_outcome(observe()) {
        Ok(snapshot) => snapshot,
        Err(reason) => {
            data["outcome"] = json!(reason);
            return data;
        }
    };
    if !matches!(bundle_outcome(observe()), Ok(second) if first.revision == second.revision) {
        data["outcome"] = json!("local_changed_during_check");
        return data;
    }
    if expected_revision.is_some_and(|expected| expected != first.revision) {
        data["outcome"] = json!("revision_mismatch");
        return data;
    }
    let dirty = first.content_sha256 != first.meta.content_hash;
    data["complete"] = json!(true);
    data["issue_count"] = json!(0);
    data["outcome"] = json!(if dirty {
        "local_dirty"
    } else {
        "clean_bundle_observed"
    });
    data["local"] = json!({
        "version":first.meta.version,"dirty":dirty,"source_membership_observed":true,
        "all_five_files_observed":true,"derived_files_match_baseline":true,
        "revision":first.revision
    });
    data
}

pub(super) fn local_bundle_readiness(
    root: &AgentRoot,
    page_id: &str,
    expected_revision: Option<&str>,
) -> Result<Value> {
    ensure_sync_page_id(page_id)?;
    if expected_revision.is_some_and(|s| !crate::mirror_agent::valid_hash(s)) {
        bail!("Canonical lowercase SHA-256 revision required");
    }
    Ok(bundle_readiness_observe(page_id, expected_revision, || {
        sync_local_snapshot_mode(root, page_id, true)
    }))
}

fn ensure_sync_page_id(page_id: &str) -> Result<()> {
    if !sync_page_id(page_id) {
        bail!("Canonical positive numeric page ID required");
    }
    Ok(())
}

// Context differs from individual agent reads: every range is explicitly bound
// to the selected local version/hash, and a stale or restricted section never
// returns body bytes. No paths, titles, parse errors, raw graph or wiki data are
// included in the response. It is a per-page observation, not a global atomic
// snapshot or signed remote evidence.
struct ContextObservation {
    meta: PageMeta,
    content: String,
    hash: String,
    restricted: bool,
}

/// Preview conservatively withholds the entire document if credential-shaped
/// content is present. This avoids emitting continuations of a multiline secret
/// even if the requested range skips its label. It is intentionally heuristic:
/// a selected mirror can contain arbitrary unlabeled sensitive business data.
fn restricted_context(content: &str) -> bool {
    let lower = content.to_ascii_lowercase();
    const INDICATORS: &[&str] = &[
        "password",
        "passwd",
        "pwd",
        "passphrase",
        "secret",
        "token",
        "private key",
        "private_key",
        "private-key",
        "authorization",
        "cookie",
        "bearer ",
        "basic ",
        "api_key",
        "api-key",
        "apikey",
        "access_key",
        "accesskey",
        "credential",
        "-----begin",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "client_secret",
        "client-secret",
    ];
    INDICATORS.iter().any(|i| lower.contains(i))
        || crate::errlog::mask(content) != content
        || content
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        || content
            .split(|c: char| {
                !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '+' | '/' | '=')
            })
            .any(|part| {
                // Match known opaque credential prefixes at token boundaries,
                // not inside ordinary words such as "task-123".
                ["sk-", "akia", "eyj"].iter().any(|prefix| {
                    part.len() > prefix.len() + 4
                        && part.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix))
                })
                // Long opaque mixed-case/numeric strings and long digit sequences
                // are withheld rather than guessing whether they are credentials.
                || (part.len() >= 40
                    && part.bytes().any(|b| b.is_ascii_digit())
                    && part.bytes().any(|b| b.is_ascii_uppercase())
                    && part.bytes().any(|b| b.is_ascii_lowercase()))
                    || (part.len() >= 13 && part.bytes().all(|b| b.is_ascii_digit()))
            })
}

fn observe_context(
    reader: &mut Reader,
    path: &Path,
    meta: &PageMeta,
    section: &crate::mirror_agent::ContextSection,
) -> std::result::Result<ContextObservation, &'static str> {
    if meta.version == 0 || !crate::mirror_agent::valid_hash(&meta.content_hash) {
        return Err("invalid_metadata");
    }
    if meta.version != section.expected_version {
        return Err("stale_version");
    }
    let content = reader
        .read_text(&path.join("page.md"), PAGE_LIMIT)
        .map_err(|_| "unreadable_content")?;
    let hash = sha_hex(&content);
    if hash != section.expected_content_sha256 {
        return Err("stale_content");
    }
    // Metadata and content are separately bounded reads: compare the metadata
    // again after the content read (including its local relation claims).
    let current = reader.meta(path).map_err(|_| "metadata_unreadable")?;
    let previous = serde_json::to_vec(meta).map_err(|_| "invalid_metadata")?;
    let now = serde_json::to_vec(&current).map_err(|_| "invalid_metadata")?;
    if previous != now {
        return Err("metadata_changed");
    }
    let restricted = restricted_context(&content);
    Ok(ContextObservation {
        meta: current,
        content,
        hash,
        restricted,
    })
}

fn context_status(section: &crate::mirror_agent::ContextSection, status: &str) -> Value {
    json!({
        "page_id":section.page_id,"expected_version":section.expected_version,
        "expected_content_sha256":section.expected_content_sha256,
        "start_line":section.start_line,"line_count":section.line_count,
        "status":status,"citation":null,"lines":[]
    })
}

fn jira_mention(word: &str) -> bool {
    word.split_once('-').is_some_and(|(prefix, num)| {
        !prefix.is_empty()
            && prefix.len() <= 20
            && prefix.as_bytes()[0].is_ascii_uppercase()
            && prefix
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && !num.is_empty()
            && num.len() <= 12
            && num.bytes().all(|b| b.is_ascii_digit())
    })
}

fn context_section(
    section: &crate::mirror_agent::ContextSection,
    obs: &ContextObservation,
) -> Value {
    let last = section.start_line.saturating_add(section.line_count - 1);
    let total = obs.content.lines().count();
    // An exact requested range is never silently clipped at EOF.
    if last > total {
        return context_status(section, "range_outside_page");
    }
    // A local citation identifies the observed Markdown bytes, not the current
    // remote page version. It remains useful even when body text is withheld.
    let citation = format!(
        "confluence-local:{}@v{}:sha256:{}#L{}-L{}",
        section.page_id, obs.meta.version, obs.hash, section.start_line, last
    );
    let mut result = context_status(
        section,
        if obs.restricted {
            "restricted_content"
        } else {
            "ok"
        },
    );
    result["citation"] = json!(citation);
    result["provenance"] = json!({
        "source_kind":"local_mirror_markdown","page_id":obs.meta.id,
        "mirrored_version":obs.meta.version,"content_sha256":obs.hash,
        "dirty":obs.hash != obs.meta.content_hash,"remote_checked":false,
        "authoritative_remote":false,"derived_wiki":false
    });
    if obs.restricted {
        return result;
    }
    let parent = obs
        .meta
        .parent_id
        .as_deref()
        .filter(|id| crate::mirror_agent::valid_page_id(id));
    let ancestors: Vec<_> = obs
        .meta
        .ancestors
        .iter()
        .filter_map(|a| crate::mirror_agent::valid_page_id(&a.id).then_some(a.id.as_str()))
        .take(16)
        .collect();
    let relation_complete = ancestors.len() == obs.meta.ancestors.len()
        && (obs.meta.parent_id.is_none() || parent.is_some());
    let mut jira = BTreeSet::new();
    let mut jira_limited = false;
    let mut truncated = false;
    let mut lines = Vec::new();
    for (i, line) in obs
        .content
        .lines()
        .enumerate()
        .skip(section.start_line - 1)
        .take(section.line_count)
    {
        let (excerpt, clipped) = clipped(line, AGENT_EXCERPT_BYTES);
        truncated |= clipped;
        // A truncated line may end inside a Jira ID. Never report a
        // potentially shortened identifier as a genuine mention.
        if clipped {
            jira_limited = true;
        } else {
            for word in excerpt.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
                if !jira_mention(word) {
                    continue;
                }
                if jira.len() == 20 && !jira.contains(word) {
                    jira_limited = true;
                    continue;
                }
                jira.insert(word);
            }
        }
        lines.push(json!({"line":i+1,"excerpt":excerpt,"excerpt_truncated":clipped}));
    }
    result["lines"] = json!(lines);
    result["relation_claims"] = json!({
        "provenance":"local_meta_and_excerpt_mentions","verified_graph":false,
        "parent_page_id":parent,"ancestor_page_ids":ancestors,
        "metadata_relations_complete":relation_complete,
        "jira_mentions":jira,"jira_mentions_limited":jira_limited
    });
    if truncated {
        result["status"] = json!("excerpt_truncated");
    }
    result
}

pub(super) fn agent_context(
    root: &AgentRoot,
    sections: &[crate::mirror_agent::ContextSection],
) -> Result<Value> {
    let mut reader =
        Reader::new_pinned(root).map_err(|_| anyhow!("Yerel bağlam kökü doğrulanamadı"))?;
    let pages = reader.pages();
    let catalog_complete = reader.complete();
    // Do not publish even a matching ID if the active catalog cannot prove
    // uniqueness. Reserved _wiki/_stale trees are excluded by pages().
    let mut observations = BTreeMap::new();
    let mut results = Vec::with_capacity(sections.len());
    let mut bytes = 0usize;
    for section in sections {
        let mut row = if !catalog_complete {
            context_status(section, "catalog_incomplete")
        } else {
            let observed = observations
                .entry(section.page_id.as_str())
                .or_insert_with(|| {
                    let (path, meta) = pages
                        .iter()
                        .find(|(_, m)| m.id == section.page_id)
                        .ok_or("not_found_active_catalog")?;
                    observe_context(&mut reader, path, meta, section)
                });
            match observed {
                Ok(obs) => context_section(section, obs),
                Err(status) => context_status(section, status),
            }
        };
        // Reserve room for the bounded envelope and metadata-only outcomes.
        let size = serde_json::to_string_pretty(&row)?.len();
        if bytes.saturating_add(size) > AGENT_OUTPUT_BYTES - 8 * 1024 {
            row = context_status(section, "output_limit");
        }
        bytes = bytes.saturating_add(serde_json::to_string_pretty(&row)?.len());
        results.push(row);
    }
    reader
        .checked(Path::new(""))
        .map_err(|_| anyhow!("Yerel bağlam kökü değişti"))?
        .ok_or_else(|| anyhow!("Yerel bağlam kökü kayboldu"))?;
    let mut response = json!({
        "source":"local_mirror","remote_checked":false,"consistency":"per_page_local_observation",
        "catalog_complete":catalog_complete,"catalog_issue_count":reader.issue_count,
        "untrusted_text":true,"credential_filter":"conservative_page_withholding_heuristic",
        "sections":results,"entries_scanned":reader.entries,"bytes_read":reader.bytes
    });
    let set_status = |result: &mut Value| {
        let failures = result["sections"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["status"] != "ok")
            .count();
        let count = reader.issue_count.saturating_add(failures);
        result["issue_count"] = json!(count);
        result["complete"] = json!(count == 0);
    };
    set_status(&mut response);
    // Bound the actual pretty-encoded payload consumed by both CLI and MCP.
    if serde_json::to_string_pretty(&response)?.len() > AGENT_OUTPUT_BYTES - 1024 {
        response["sections"] = json!(sections
            .iter()
            .map(|s| context_status(s, "output_limit"))
            .collect::<Vec<_>>());
        set_status(&mut response);
    }
    Ok(response)
}

// Wiki is derived evidence, not a mirror page. Keep all names/body/hash
// strings private inside this operation and never perform a writer action.
const WIKI_NOTE_LIMIT: usize = 128;
const WIKI_SOURCE_PER_NOTE: usize = 16;
const WIKI_SOURCE_TOTAL: usize = 256;
const WIKI_NOTE_BYTES: usize = 128 * 1024;

#[derive(Debug, PartialEq, Eq)]
struct WikiSource {
    id: String,
    version: u64,
    hash: Option<String>,
}

fn wiki_source(text: &str) -> Option<WikiSource> {
    // Legacy page:ID@VERSION stays valid syntax, but cannot prove content
    // freshness. New records may voluntarily include an exact local SHA-256.
    let (id, rest) = text.trim().strip_prefix("page:")?.split_once('@')?;
    let (ver, hash) = match rest.split_once('#') {
        Some((ver, hash)) if crate::mirror_agent::valid_hash(hash) => (ver, Some(hash.to_owned())),
        Some(_) => return None,
        None => (rest, None),
    };
    if !crate::mirror_agent::valid_page_id(id)
        || ver.is_empty()
        || !ver.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let version = ver.parse().ok()?;
    if version == 0 {
        return None;
    }
    Some(WikiSource {
        id: id.to_owned(),
        version,
        hash,
    })
}

fn wiki_sources(text: &str) -> std::result::Result<Vec<WikiSource>, &'static str> {
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return Err("missing_frontmatter");
    }
    let mut found = false;
    let mut block = false;
    let mut closed = false;
    let mut refs = Vec::new();
    let mut fields = BTreeSet::new();
    for line in lines {
        if line == "---" {
            closed = true;
            break;
        }
        let line_trim = line.trim();
        if line_trim.is_empty() || line_trim.starts_with('#') {
            continue;
        }
        if let Some(item) = line_trim.strip_prefix("- ") {
            if !block {
                return Err("invalid_source_list");
            }
            refs.push(wiki_source(item).ok_or("invalid_source_reference")?);
        } else if let Some((k, v)) = line.split_once(':') {
            // This is a deliberately small plain-frontmatter grammar, not a
            // general YAML processor. Refuse quoted/complex/merge keys and
            // duplicate fields instead of missing an equivalent sources key.
            if k.is_empty()
                || !k
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return Err("unsupported_frontmatter");
            }
            if !fields.insert(k) {
                return Err(if k == "sources" {
                    "ambiguous_sources_field"
                } else {
                    "ambiguous_frontmatter"
                });
            }
            if k == "sources" {
                found = true;
                let v = v.trim();
                block = v.is_empty();
                if !block {
                    let inline = v
                        .strip_prefix('[')
                        .and_then(|v| v.strip_suffix(']'))
                        .ok_or("invalid_source_list")?;
                    if !inline.trim().is_empty() {
                        for item in inline.split(',') {
                            refs.push(wiki_source(item).ok_or("invalid_source_reference")?);
                            if refs.len() > WIKI_SOURCE_PER_NOTE {
                                return Err("source_limit");
                            }
                        }
                    }
                }
            } else {
                block = false;
            }
        } else {
            return Err("unsupported_frontmatter");
        }
        if refs.len() > WIKI_SOURCE_PER_NOTE {
            return Err("source_limit");
        }
    }
    if !closed {
        return Err("unterminated_frontmatter");
    }
    if !found || refs.is_empty() {
        return Err("missing_sources");
    }
    let mut ids = BTreeSet::new();
    if refs.iter().any(|r| !ids.insert(&r.id)) {
        return Err("duplicate_source");
    }
    Ok(refs)
}

fn wiki_paths(reader: &mut Reader) -> std::result::Result<Vec<PathBuf>, &'static str> {
    let root = Path::new("_wiki");
    match reader.checked(root) {
        Ok(Some(m)) if m.is_dir() => {}
        Ok(None) => return Err("wiki_missing"),
        _ => return Err("wiki_unsafe"),
    }
    let before_issues = reader.issue_count;
    let dirs = reader.dirs(root, true);
    if reader.issue_count != before_issues {
        return Err("wiki_scan_incomplete");
    }
    let mut files = Vec::new();
    for dir in std::iter::once(root.to_path_buf()).chain(dirs) {
        if !reader
            .checked(&dir)
            .ok()
            .flatten()
            .is_some_and(|m| m.is_dir())
        {
            return Err("wiki_scan_incomplete");
        }
        let entries = fs::read_dir(reader.root.join(&dir)).map_err(|_| "wiki_scan_incomplete")?;
        for entry in entries {
            if reader.entries >= ENTRY_LIMIT {
                return Err("wiki_entry_limit");
            }
            reader.entries += 1;
            let entry = entry.map_err(|_| "wiki_scan_incomplete")?;
            let name = entry.file_name();
            let name = name.to_str().ok_or("wiki_scan_incomplete")?;
            let path = dir.join(name);
            let meta = entry.metadata().map_err(|_| "wiki_scan_incomplete")?;
            if link_like(&meta) {
                return Err("wiki_unsafe");
            }
            if !meta.is_file() || path.extension().and_then(|v| v.to_str()) != Some("md") {
                continue;
            }
            if dir == root && matches!(name, "SCHEMA.md" | "index.md" | "log.md") {
                continue;
            }
            if files.len() >= WIKI_NOTE_LIMIT {
                return Err("wiki_note_limit");
            }
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn wiki_note_ref(path: &Path) -> Option<String> {
    let rel = path.strip_prefix("_wiki").ok()?;
    // Hash only the normalized relative path, not title, note bytes or
    // credentials. Reject aliases from backslash names on Unix and invalid
    // paths before serialization; nothing caller-controlled is opened.
    if rel
        .components()
        .any(|p| p.as_os_str().to_str().is_none_or(|s| s.contains('\\')))
    {
        return None;
    }
    Some(sha_hex(&relative_name(rel)))
}

fn wiki_page_observation(
    reader: &mut Reader,
    path: &Path,
    meta: &PageMeta,
) -> std::result::Result<(String, bool), &'static str> {
    if meta.version == 0 || !crate::mirror_agent::valid_hash(&meta.content_hash) {
        return Err("invalid_page_metadata");
    }
    let text = reader
        .read_text(&path.join("page.md"), PAGE_LIMIT)
        .map_err(|_| "source_unreadable")?;
    let hash = sha_hex(&text);
    let current = reader
        .meta(path)
        .map_err(|_| "source_metadata_unreadable")?;
    let previous = serde_json::to_vec(meta).map_err(|_| "invalid_page_metadata")?;
    let current_bytes = serde_json::to_vec(&current).map_err(|_| "invalid_page_metadata")?;
    if current_bytes != previous {
        return Err("source_metadata_changed");
    }
    let dirty = hash != current.content_hash;
    Ok((hash, dirty))
}

fn wiki_unknown(reason: &'static str, catalog_complete: bool, wiki_scan_complete: bool) -> Value {
    json!({"source":"derived_local_wiki","authoritative":false,"remote_checked":false,
        "consistency":"bounded_local_observations","source_generation_verified":false,
        "catalog_complete":catalog_complete,"wiki_scan_complete":wiki_scan_complete,
        "all_recorded_sources_match_local_observation":false,"complete":false,"issue_count":1,
        "status":reason,"notes":[]})
}

/// The only agent-facing wiki read. A successful source comparison means
/// only that a note's recorded version/hash match observed local Markdown;
/// it says nothing about the correctness of derived claims or remote state.
/// Never expose note names/body, raw references, hashes, or error strings.
pub(super) fn agent_wiki_provenance(root: &AgentRoot) -> Result<Value> {
    let mut reader =
        Reader::new_pinned(root).map_err(|_| anyhow!("Yerel wiki kökü doğrulanamadı"))?;
    let pages = reader.pages();
    if !reader.complete() {
        return Ok(wiki_unknown("catalog_incomplete", false, false));
    }
    let catalog: BTreeMap<_, _> = pages
        .iter()
        .map(|(path, meta)| (meta.id.as_str(), (path, meta)))
        .collect();
    let paths = match wiki_paths(&mut reader) {
        Ok(paths) => paths,
        Err(reason) => return Ok(wiki_unknown(reason, true, false)),
    };
    if paths.is_empty() {
        return Ok(wiki_unknown("no_notes", true, true));
    }
    let mut note_ids = BTreeSet::new();
    let mut source_count = 0usize;
    let mut observations = BTreeMap::new();
    let mut results = Vec::new();
    let mut issues = 0usize;
    for path in paths {
        let Some(note_ref) = wiki_note_ref(&path) else {
            return Ok(wiki_unknown("ambiguous_note_identity", true, false));
        };
        if !note_ids.insert(note_ref.clone()) {
            return Ok(wiki_unknown("ambiguous_note_identity", true, false));
        }
        let text = match reader.read_text(&path, WIKI_NOTE_BYTES) {
            Ok(text) => text,
            Err(_) => {
                issues += 1;
                results.push(json!({"note_ref":note_ref,"status":"unknown","reason":"note_unreadable","sources":[]}));
                continue;
            }
        };
        let refs = match wiki_sources(&text) {
            Ok(refs) => refs,
            Err(reason) => {
                issues += 1;
                results.push(
                    json!({"note_ref":note_ref,"status":"unknown","reason":reason,"sources":[]}),
                );
                continue;
            }
        };
        source_count += refs.len();
        if source_count > WIKI_SOURCE_TOTAL {
            return Ok(wiki_unknown("total_source_limit", true, false));
        }
        let mut rows = Vec::new();
        for (index, source) in refs.iter().enumerate() {
            let (page_id, status, dirty) = match catalog.get(source.id.as_str()) {
                None => (None, "source_missing", None),
                Some((_, meta)) if meta.version == 0 => {
                    (Some(meta.id.as_str()), "invalid_page_metadata", None)
                }
                Some((_, meta)) if meta.version > source.version => {
                    (Some(meta.id.as_str()), "stale_version", None)
                }
                Some((_, meta)) if meta.version < source.version => {
                    (Some(meta.id.as_str()), "source_version_ahead", None)
                }
                Some((_, meta)) if source.hash.is_none() => {
                    (Some(meta.id.as_str()), "source_hash_missing", None)
                }
                Some((page, meta)) => {
                    let observation = observations
                        .entry(source.id.clone())
                        .or_insert_with(|| wiki_page_observation(&mut reader, page, meta));
                    match observation {
                        Ok((hash, dirty)) if Some(hash.as_str()) == source.hash.as_deref() => (
                            Some(meta.id.as_str()),
                            "matches_local_observation",
                            Some(*dirty),
                        ),
                        Ok((_, dirty)) => (Some(meta.id.as_str()), "stale_content", Some(*dirty)),
                        Err(status) => (Some(meta.id.as_str()), *status, None),
                    }
                }
            };
            rows.push(json!({"source_index":index+1,"page_id":page_id,"status":status,"local_dirty":dirty}));
        }
        // Do not label a changed note's old front-matter as its current
        // observation. Per-page and per-note rechecks are not a global
        // transaction; this operation still deliberately says so.
        if reader.read_text(&path, WIKI_NOTE_BYTES).ok().as_deref() != Some(text.as_str()) {
            issues += 1;
            results.push(json!({"note_ref":note_ref,"status":"unknown","reason":"note_changed_or_unreadable","sources":[]}));
            continue;
        }
        let stale = rows.iter().any(|r| {
            matches!(
                r["status"].as_str(),
                Some("stale_version" | "stale_content")
            )
        });
        let unknown = rows.iter().any(|r| {
            !matches!(
                r["status"].as_str(),
                Some("matches_local_observation" | "stale_version" | "stale_content")
            )
        });
        let status = match (stale, unknown) {
            (false, false) => "matches_local_observation",
            (true, false) => "stale",
            (false, true) => "unknown",
            (true, true) => "stale_and_unknown",
        };
        issues += usize::from(status != "matches_local_observation");
        results.push(json!({"note_ref":note_ref,"status":status,"sources":rows}));
    }
    reader
        .checked(Path::new(""))
        .map_err(|_| anyhow!("Yerel wiki kökü değişti"))?
        .ok_or_else(|| anyhow!("Yerel wiki kökü kayboldu"))?;
    let response = json!({"source":"derived_local_wiki","authoritative":false,"remote_checked":false,
        "consistency":"bounded_local_observations","source_generation_verified":false,
        "catalog_complete":true,"wiki_scan_complete":true,"complete":issues==0,
        "all_recorded_sources_match_local_observation":issues==0,
        "issue_count":issues,"status":if issues==0{"local_observations_match"}else{"stale_or_unknown"},
        "notes":results});
    if serde_json::to_string_pretty(&response)?.len() > AGENT_OUTPUT_BYTES - 1024 {
        return Ok(wiki_unknown("output_limit", true, true));
    }
    Ok(response)
}

/// Derived graph files are fixed names, never caller-controlled paths. No
/// build, sync, migration or wiki write in this read route. Reuse the Stage A
/// bounded, no-link/single-link reader and Stage B optional pinned root.
pub(super) fn derived_graph_files(
    dir: &Path,
    pinned: Option<&AgentRoot>,
) -> Result<(String, String)> {
    let mut reader = match pinned {
        Some(root) => Reader::new_pinned(root)?,
        None => Reader::new(dir)?,
    };
    const GRAPH_FILE_MAX: usize = 8 * 1024 * 1024;
    let nodes = reader.read_text(Path::new("_graph/nodes.jsonl"), GRAPH_FILE_MAX)?;
    let edges = reader.read_text(Path::new("_graph/edges.jsonl"), GRAPH_FILE_MAX)?;
    Ok((nodes, edges))
}

pub(super) fn derived_broken_links(dir: &Path) -> Result<String> {
    Reader::new(dir)?.read_text(Path::new("_graph/broken-links.json"), 2 * 1024 * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_observation_refuses_change_between_two_real_reads() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(MARKER), json!({"schema":2,"sources":[{"root_page_id":"1","root_title":"Fixture","dir_name":"page"}]}).to_string()).unwrap();
        let page = tmp.path().join("page");
        super::super::write_page_dir(
            &page,
            &json!({
                "id":"1","title":"Fixture","space":{"key":"DEMO"},"version":{"number":3},
                "body":{"storage":{"value":"<p>baseline</p>"}},"ancestors":[]
            }),
        )
        .unwrap();
        let root = pin_agent_root(tmp.path()).unwrap();
        let mut count = 0;
        let data = bundle_readiness_observe("1", None, || {
            count += 1;
            if count == 2 {
                fs::write(page.join("page.md"), "edited between observations").unwrap();
            }
            sync_local_snapshot_mode(&root, "1", true)
        });
        assert_eq!(count, 2);
        assert_eq!(data["outcome"], "local_changed_during_check");
        assert_eq!(data["complete"], false);
        assert!(data["local"].is_null());
        assert_eq!(
            fs::read_to_string(page.join("page.md")).unwrap(),
            "edited between observations"
        );
    }

    #[test]
    fn context_withholds_credential_shaped_documents_before_line_selection() {
        for body in [
            "password:\ncontinuation",
            "https://user:fixture-value@example.invalid",
            "-----BEGIN PRIVATE KEY-----\nfixture-value",
            "Authorization: Bearer fixture-value",
            "4111111111111111",
            "xoxb-example",
            "sk-fixture-value",
            "AKIA0000000000000000",
        ] {
            assert!(restricted_context(body));
        }
        assert!(!restricted_context(
            "# Runbook\nSee DEMO-42 for the process."
        ));
    }

    #[test]
    fn read_and_walk_budgets_stop_without_touching_files_after_limit() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(MARKER), r#"{"schema":2,"sources":[]}"#).unwrap();
        fs::create_dir(tmp.path().join("page")).unwrap();
        fs::write(tmp.path().join("page/page.md"), "bounded").unwrap();
        let mut reader = Reader::new(tmp.path()).unwrap();
        reader.bytes = READ_LIMIT - 3;
        assert!(reader
            .read_text(Path::new("page/page.md"), PAGE_LIMIT)
            .is_err());
        assert_eq!(reader.bytes, READ_LIMIT - 3);

        reader.entries = ENTRY_LIMIT;
        assert!(reader.pages().is_empty());
        assert!(!reader.complete());
        assert_eq!(reader.entries, ENTRY_LIMIT);
    }

    #[test]
    fn scan_depth_reports_partial_instead_of_recursive_walk() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(MARKER), r#"{"schema":2,"sources":[]}"#).unwrap();
        let mut path = tmp.path().to_path_buf();
        for _ in 0..=DEPTH_LIMIT {
            path.push("d");
            fs::create_dir(&path).unwrap();
        }
        let mut reader = Reader::new(tmp.path()).unwrap();
        assert!(reader.pages().is_empty());
        assert!(!reader.complete());
        assert!(reader
            .issues
            .iter()
            .any(|i| i["error"].as_str().unwrap().contains("derinlik")));
    }

    #[test]
    fn bounded_utf8_clipping_preserves_character_boundaries() {
        assert_eq!(clipped("abç", 3), ("ab", true));
        assert_eq!(clipped("abç", 4), ("abç", false));
    }
}
