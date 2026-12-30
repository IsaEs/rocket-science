//! Kendini güncelleme: yayınlanmış bir GitHub sürümünden (release) çalıştırılabilir
//! dosyayı indirip yerine koyar. radar, ted ve pist'te aynı dosyadır; değiştirirken
//! üçünü birlikte güncelleyin.
//!
//! - Kaynak: `<base>/<repo>/releases/latest` (varsayılan base `https://github.com`).
//!   REST API kullanılmaz; kurumsal NAT arkasında API hız sınırına takılmaz ve aynı
//!   yol düzenini taklit eden bir iç aynada da çalışır.
//! - Varsayılan repo derleme anında `UPDATE_REPO` ile gömülür (sürümü üreten repo).
//! - Sürüm etiketi derleme anında `RELEASE_TAG` ile gömülür; etiketsiz (yerel)
//!   derlemeler otomatik güncellenmez, `--force` ile güncellenebilir.
//! - İndirme `curl` ile yapılır (Windows 10+ ile gelir, Windows sertifika deposunu
//!   kullanır, `HTTPS_PROXY`'ye uyar). Son etiket URL'si yapılandırılmış
//!   repo ve yol ile tam eşleşmelidir. Manifest ve dosya indirmelerinde
//!   yapılandırılan HTTPS kaynağı ve HTTPS yönlendirme zincirinin tamamı
//!   güvenilir kabul edilir (GitHub CDN veya kurumsal ayna dahil).
//!   `SHA256SUMS` byte bütünlüğü sağlar; bağımsız dijital imza değildir.
//!   Son URL kontrolü ara yönlendirme adreslerini doğrulamaz.
//! - Değiştirme: aynı hedefin OS kilidi altında benzersiz bir işlem dizini
//!   açılır; önceki dosya burada korunur. Windows'ta değiştirmeyen MoveFileExW,
//!   Unix'te üzerine yazmayan sabit bağlantı ve kaynak kaldırma kullanılır.
//!   Desteklenmiyorsa işlem güvenli biçimde durur. Windows
//!   çalışan EXE / NTFS davranışı yerel testle doğrulanmadan garanti edilmez.
//!   Önceki dosyalar otomatik silinmez: sahipliği yalnız adından bilemeyiz.
//! - Dış komutun çıkışı ve pipe kapanışı tek süre sınırındadır. Unix process
//!   group / Windows Job iptali en iyi çabadır (Windows ataması spawn sonrası);
//!   gruptan kaçan süreçler ve okuyucular EOF'a kadar kalabilir, çağrıyı bekletmez.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

pub type Result<T> = std::result::Result<T, String>;

const DEFAULT_BASE: &str = "https://github.com";
#[cfg(windows)]
const NULL_DEVICE: &str = "NUL";
#[cfg(not(windows))]
const NULL_DEVICE: &str = "/dev/null";

/// Bu ikilinin derlendiği sürüm etiketi (ör. `v2026.12.16`); yerel derlemede yok.
pub fn current_tag() -> Option<&'static str> {
    option_env!("RELEASE_TAG").filter(|tag| !tag.trim().is_empty())
}

/// `--version` metni: `0.7.0 (v2026.12.16)` ya da yalnız paket sürümü.
pub fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| match current_tag() {
        Some(tag) => format!("{} ({tag})", env!("CARGO_PKG_VERSION")),
        None => env!("CARGO_PKG_VERSION").to_string(),
    })
}

/// Güncellemelerin alınacağı yer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub base: String,
    pub repo: String,
    pub proxy: Option<String>,
}

impl Source {
    /// Ayardaki değerler önce gelir; repo verilmezse derlemeye gömülü repo kullanılır.
    pub fn resolve(repo: Option<&str>, base: Option<&str>, proxy: Option<&str>) -> Result<Source> {
        let non_empty = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let repo = non_empty(repo)
            .or_else(|| non_empty(option_env!("UPDATE_REPO")))
            .ok_or("güncelleme kaynağı yok: repo ayarlayın (ör. sahip/repo)")?;
        let valid = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        match repo.split_once('/') {
            Some((owner, name)) if valid(owner) && valid(name) => {}
            _ => {
                return Err(format!(
                    "geçersiz repo '{repo}': sahip/repo biçiminde olmalı"
                ))
            }
        }
        let base = non_empty(base).unwrap_or_else(|| DEFAULT_BASE.to_string());
        // Release files are code that gets executed: never over plain HTTP. Tests
        // alone may use a local file:// tree.
        let base = base.trim_end_matches('/');
        if !(valid_https_base(base) || cfg!(test) && base.starts_with("file://")) {
            return Err("geçersiz adres: güvenilir https:// ana adresi gerekli".into());
        }
        Ok(Source {
            base: base.to_string(),
            repo,
            proxy: non_empty(proxy),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}/releases/{path}", self.base, self.repo)
    }
}

/// Require an unambiguous HTTPS authority and path. Exact comparison with
/// curl's effective URL deliberately refuses canonicalization aliases.
fn valid_https_base(base: &str) -> bool {
    let Some(rest) = base.strip_prefix("https://") else {
        return false;
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = if let Some(ipv6) = authority.strip_prefix('[') {
        let Some((host, suffix)) = ipv6.split_once(']') else {
            return false;
        };
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        let port = if suffix.is_empty() {
            None
        } else if let Some(port) = suffix.strip_prefix(':') {
            Some(port)
        } else {
            return false;
        };
        (host, port)
    } else {
        let (host, port) = authority
            .split_once(':')
            .map_or((authority, None), |(host, port)| (host, Some(port)));
        let valid_host = host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
        if !valid_host {
            return false;
        }
        (host, port)
    };
    !host.is_empty()
        && port.is_none_or(|port| {
            !port.is_empty()
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|n| n != 0)
        })
        && (path.is_empty()
            || path.split('/').all(|segment| {
                !segment.is_empty()
                    && segment != "."
                    && segment != ".."
                    && segment
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
            }))
}

fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag != "."
        && tag != ".."
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Çalışan sürüm en son yayın.
    UpToDate(String),
    /// Yeni yayın var; `current` etiketsiz derlemede `None`.
    Available {
        current: Option<String>,
        latest: String,
    },
}

/// En son yayının etiketini bulur ve çalışan sürümle karşılaştırır.
pub fn check(source: &Source) -> Result<Status> {
    let latest = latest_tag(source)?;
    Ok(match current_tag() {
        Some(current) if current == latest => Status::UpToDate(latest),
        current => Status::Available {
            current: current.map(str::to_string),
            latest,
        },
    })
}

/// `releases/latest` yönlendirmesinin vardığı `releases/tag/<etiket>` adresinden etiketi alır.
pub fn latest_tag(source: &Source) -> Result<String> {
    let mut command = curl(source);
    command
        .args([
            "-sSLI",
            "-o",
            NULL_DEVICE,
            "-w",
            "%{http_code} %{url_effective}",
        ])
        .arg(source.url("latest"));
    let (success, stdout, stderr) = run_limited(command, 4096, std::time::Duration::from_secs(60))?;
    let text = String::from_utf8_lossy(&stdout);
    let (code, url) = text.trim().split_once(' ').unwrap_or(("", ""));
    if !success || code != "200" {
        return Err(format!(
            "{} okunamadı (HTTP {code}): {}",
            source.url("latest"),
            String::from_utf8_lossy(&stderr).trim()
        ));
    }
    tag_from_url(source, url).ok_or_else(|| {
        format!(
            "{}: son yayın adresi yapılandırılmış repo ile eşleşmedi",
            source.repo
        )
    })
}

fn tag_from_url(source: &Source, url: &str) -> Option<String> {
    if !valid_https_base(&source.base) {
        return None;
    }
    let prefix = source.url("tag/");
    let tag = url.strip_prefix(&prefix)?;
    // GitHub may encode '+' in a tag. This exact, single decoding is the
    // sole exception; all other percent escapes, query/fragment, and path
    // separators fail closed.
    let decoded = tag.replace("%2B", "+").replace("%2b", "+");
    valid_tag(&decoded).then_some(decoded)
}

/// Bu platform için yayındaki olası dosya adları, tercih sırasıyla.
pub fn asset_names(tool: &str) -> Vec<String> {
    let os = std::env::consts::OS;
    let suffix = std::env::consts::EXE_SUFFIX;
    let mut names = vec![format!("{tool}-{os}-{}{suffix}", std::env::consts::ARCH)];
    if cfg!(windows) {
        names.push(format!("{tool}{suffix}"));
    }
    names
}

/// `target`'ın `--version` çıktısı bu etiketi taşıyor mu (zaten güncel mi)?
pub fn has_tag(target: &Path, tag: &str) -> bool {
    version_output(target)
        .map(|text| text.contains(&format!("({tag})")))
        .unwrap_or(false)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    AlreadyCurrent,
}

/// `tool` için `tag` yayınındaki dosyayı indirip `target`'ın yerine koyar.
pub fn install(source: &Source, tool: &str, tag: &str, target: &Path) -> Result<Outcome> {
    install_checked(source, tool, tag, target, &|_| Ok(()))
}

/// The updater trusts an operator-controlled install directory. A private
/// transaction directory is exclusively created under it; compliant updaters
/// hold the same OS lock. This is not protection against a hostile OS user
/// able to replace the directory or executable outside the updater.
fn install_checked(
    source: &Source,
    tool: &str,
    tag: &str,
    target: &Path,
    before_replace: &dyn Fn(&Path) -> Result<()>,
) -> Result<Outcome> {
    if !valid_tag(tag) {
        return Err("geçersiz yayın etiketi".into());
    }
    let _lock = UpdateLock::acquire(target)?;
    match std::fs::symlink_metadata(target) {
        Ok(m) if regular(&m) => {
            if has_tag(target, tag) {
                return Ok(Outcome::AlreadyCurrent);
            }
        }
        Ok(_) => return Err("hedef normal dosya değil; kurulmadı".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let (digest, bytes) = download_verified(source, tool, tag)?;
    let txn = transaction_dir(target)?;
    let staged = txn.join(format!("candidate{}", std::env::consts::EXE_SUFFIX));
    let backup = txn.join("previous");
    let rejected = txn.join("rejected");
    write_new(&staged, &bytes)?;
    copy_permissions(&staged);
    before_replace(&staged)?;
    // No candidate execution before installation. Stream the verified file
    // through a bounded reader immediately before replacement.
    check_unchanged(&staged, &digest)?;
    let previous = match std::fs::symlink_metadata(target) {
        Ok(m) if regular(&m) => Some(file_digest(target)?),
        Ok(_) => return Err("hedef normal dosya değil; kurulmadı".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    if let Some(previous) = &previous {
        check_unchanged(target, previous)?;
        rename_absent(target, &backup)?;
        check_unchanged(&backup, previous).map_err(|e| {
            format!(
                "önceki dosya kimliği doğrulanamadı ({e}); kurtarma için {}",
                backup.display()
            )
        })?;
    }
    if let Err(e) = rename_absent(&staged, target) {
        return rollback_error(target, &backup, previous.as_deref(), e);
    }
    // Verify the installed bytes before the only candidate version probe.
    // On failure preserve the transaction for diagnosis; never remove or
    // overwrite a file not matching the exact candidate/backup digest.
    let checked = check_unchanged(target, &digest).and_then(|()| {
        let text = version_output_settled(target)
            .ok_or_else(|| format!("indirilen {tool} çalıştırılamadı"))?;
        if !text.starts_with(&format!("{tool} ")) || !text.contains(&format!("({tag})")) {
            return Err(format!(
                "indirilen dosya beklenen sürüm değil: '{}'",
                text.trim()
            ));
        }
        Ok(())
    });
    if let Err(e) = checked {
        // Do not touch unknown destination content, even to roll back.
        check_unchanged(target, &digest).map_err(|err| {
            format!(
                "{e}; hedef değişti ({err}); önceki dosya varsa {} içinde",
                backup.display()
            )
        })?;
        rename_absent(target, &rejected)?;
        return rollback_error(target, &backup, previous.as_deref(), e);
    }
    // Keep the exact backup in its exclusive transaction directory. Automatic
    // name-based cleanup cannot establish ownership after a process restart.
    Ok(Outcome::Installed)
}

fn transaction_dir(target: &Path) -> Result<PathBuf> {
    let name = target
        .file_name()
        .ok_or("geçersiz hedef")?
        .to_string_lossy();
    for _ in 0..8 {
        let txn = target.with_file_name(format!("{name}.update-{}", random_suffix()));
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = std::fs::DirBuilder::new();
            builder.mode(0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = std::fs::DirBuilder::new();
        match builder.create(&txn) {
            Ok(()) => {
                #[cfg(unix)]
                sync_parent(&txn)?;
                return Ok(txn);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", txn.display())),
        }
    }
    Err("özel güncelleme dizini oluşturulamadı".into())
}

fn regular(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.is_file() && m.file_attributes() & 0x400 == 0
    }
    #[cfg(not(windows))]
    {
        m.is_file() && !m.file_type().is_symlink()
    }
}

fn file_digest(path: &Path) -> Result<String> {
    use std::io::Read;
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !regular(&metadata) || metadata.len() > MAX_ASSET as u64 {
        return Err(format!(
            "{}: normal dosya veya boyut doğrulanamadı",
            path.display()
        ));
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let opened = file.metadata().map_err(|e| e.to_string())?;
    if !regular(&opened) || opened.len() != metadata.len() {
        return Err("dosya açılırken değişti".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino()) {
            return Err("dosya kimliği değişti".into());
        }
    }
    let mut digest = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0usize;
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        total += n;
        if total > MAX_ASSET {
            return Err("dosya boyut sınırı aşıldı".into());
        }
        digest.update(&buf[..n]);
    }
    if total as u64 != opened.len() {
        return Err("dosya okunurken değişti".into());
    }
    Ok(digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn check_unchanged(path: &Path, digest: &str) -> Result<()> {
    if file_digest(path)? != digest {
        return Err("hazırlanan dosya doğrulandıktan sonra değişti; kurulmadı".into());
    }
    Ok(())
}

fn rename_absent(from: &Path, to: &Path) -> Result<()> {
    match std::fs::symlink_metadata(to) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => return Err(format!("{} zaten var; üzerine yazılmadı", to.display())),
        Err(e) => return Err(e.to_string()),
    }
    let source = std::fs::symlink_metadata(from).map_err(|e| e.to_string())?;
    if !regular(&source) {
        return Err("taşınan dosya normal dosya değil".into());
    }
    move_no_replace(from, to)
}

#[cfg(not(windows))]
fn move_no_replace(from: &Path, to: &Path) -> Result<()> {
    // The destination reservation never replaces a foreign file. If the
    // filesystem does not support hard links, or the old file is locked,
    // fail closed. Both names may survive a crash, but bytes are preserved.
    std::fs::hard_link(from, to)
        .map_err(|e| format!("{} → {}: {e}", from.display(), to.display()))?;
    sync_parent(to)?;
    std::fs::remove_file(from).map_err(|e| {
        format!(
            "{} kaldırılamadı ({e}); iki dosya da korundu",
            from.display()
        )
    })?;
    sync_parent(from)
}

#[cfg(windows)]
fn move_no_replace(from: &Path, to: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let wide = |p: &Path| -> Result<Vec<u16>> {
        let mut units: Vec<u16> = p.as_os_str().encode_wide().collect();
        if units.contains(&0) {
            return Err("geçersiz dosya adı".into());
        }
        units.push(0);
        Ok(units)
    };
    let (from_w, to_w) = (wide(from)?, wide(to)?);
    // No MOVEFILE_REPLACE_EXISTING or MOVEFILE_COPY_ALLOWED: an existing
    // destination or cross-volume move fails rather than overwrites.
    // SAFETY: NUL-terminated UTF-16 buffers outlive this call.
    if unsafe { MoveFileExW(from_w.as_ptr(), to_w.as_ptr(), 0) } == 0 {
        return Err(format!(
            "{} → {}: {}",
            from.display(),
            to.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> Result<()> {
    let parent = path.parent().ok_or("üst dizin bulunamadı")?;
    std::fs::File::open(parent)
        .and_then(|file| file.sync_all())
        .map_err(|e| format!("{} eşzamanlanamadı: {e}", parent.display()))
}

#[cfg(all(not(unix), not(windows)))]
fn sync_parent(_path: &Path) -> Result<()> {
    Ok(())
}

fn rollback_error(
    target: &Path,
    backup: &Path,
    previous: Option<&str>,
    error: String,
) -> Result<Outcome> {
    let Some(previous) = previous else {
        return Err(error);
    };
    match check_unchanged(backup, previous).and_then(|()| rename_absent(backup, target)) {
        Ok(()) => Err(format!("{error}; önceki dosya geri yüklendi")),
        Err(e) => Err(format!(
            "{error}; geri yükleme yapılamadı ({e}); önceki dosya {} içinde",
            backup.display()
        )),
    }
}

/// One updater per target: an operating-system lock on `<ad>.update-lock`. The
/// system releases it when the holder exits or crashes, so there is no stale
/// lock to wait out; the (empty) file itself may stay.
struct UpdateLock(std::fs::File);

impl UpdateLock {
    fn acquire(target: &Path) -> Result<Self> {
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path = target.with_file_name(format!("{name}.update-lock"));
        match std::fs::symlink_metadata(&path) {
            Ok(m) if !regular(&m) => return Err("güncelleme kilidi normal dosya değil".into()),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        let file = options
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if !regular(&file.metadata().map_err(|e| e.to_string())?) {
            return Err("güncelleme kilidi normal dosya değil".into());
        }
        match file.try_lock() {
            Ok(()) => Ok(Self(file)),
            Err(std::fs::TryLockError::WouldBlock) => Err(format!(
                "başka bir güncelleme çalışıyor ({} kilitli); bitince tekrar deneyin",
                path.display()
            )),
            Err(std::fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
        }
    }
}

impl Drop for UpdateLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// 64 random bits from the standard library's per-process random hasher keys.
fn random_suffix() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    format!("{:016x}", hasher.finish())
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Downloads into memory (size and time limited) and verifies the digest of
/// exactly those bytes. Returns the verified digest and the bytes.
fn download_verified(source: &Source, tool: &str, tag: &str) -> Result<(String, Vec<u8>)> {
    let mut last_error = String::new();
    for name in asset_names(tool) {
        let url = source.url(&format!("download/{tag}/{name}"));
        let mut command = curl(source);
        command
            .args(["-fsSL", "--retry", "2", "--max-filesize"])
            .arg(MAX_ASSET.to_string())
            .arg(&url);
        let (success, stdout, stderr) =
            run_limited(command, MAX_ASSET, std::time::Duration::from_secs(660))?;
        if !success {
            last_error = format!("{url}: {}", String::from_utf8_lossy(&stderr).trim());
            continue;
        }
        let digest = verify_checksum(source, tag, &name, &stdout)?;
        return Ok((digest, stdout));
    }
    Err(format!(
        "{tag} yayınında {tool} dosyası bulunamadı ({last_error})"
    ))
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// `SHA256SUMS` of the release must list `name` with the digest of `bytes`.
fn verify_checksum(source: &Source, tag: &str, name: &str, bytes: &[u8]) -> Result<String> {
    let mut command = curl(source);
    command
        .args(["-fsSL"])
        .arg(source.url(&format!("download/{tag}/SHA256SUMS")));
    let (success, stdout, _) = run_limited(command, MAX_TEXT, std::time::Duration::from_secs(60))?;
    // Fail closed: a release without its checksum list is not installed.
    if !success {
        return Err(format!(
            "{tag} yayınında SHA256SUMS okunamadı; özet doğrulanamadığı için kurulmadı"
        ));
    }
    let sums = String::from_utf8_lossy(&stdout);
    let expected =
        expected_sum(&sums, name).ok_or_else(|| format!("SHA256SUMS içinde {name} yok"))?;
    let actual = sha256_hex(bytes);
    if actual != expected {
        return Err(format!(
            "{name} özeti tutmuyor (beklenen {expected}, gelen {actual})"
        ));
    }
    Ok(actual)
}

fn expected_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim().trim_start_matches('*');
        (file == name && sum.len() == 64).then(|| sum.to_ascii_lowercase())
    })
}

/// Legacy call sites may ask for cleanup before install. Participate in the
/// same per-target OS lock, but never infer ownership from a filename/age.
/// Retained recovery directories are deliberately not automatically removed.
pub fn cleanup(target: &Path) {
    if let Ok(_lock) = UpdateLock::acquire(target) {
        // Nothing can be safely identified as owned after restart.
    }
}

/// A just-written executable can briefly report "text file busy" while another
/// thread's fork still holds its write descriptor; ask a few times.
fn version_output_settled(exe: &Path) -> Option<String> {
    for _ in 0..10 {
        if let Some(text) = version_output(exe) {
            return Some(text);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    None
}

/// Largest release asset accepted.
const MAX_ASSET: usize = 256 * 1024 * 1024;
const MAX_TEXT: usize = 1024 * 1024;
const MAX_ERR: usize = 4096;

/// Read at most `cap + 1` bytes. A partial read due to an I/O error is
/// never treated as valid output (including checksum/probe text).
fn bounded_read(mut stream: impl std::io::Read, cap: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut data = Vec::new();
    stream
        .by_ref()
        .take(cap as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("çıktı okunamadı: {e}"))?;
    if data.len() > cap {
        return Err("çıktı sınırı aşıldı".into());
    }
    Ok(data)
}

fn pipe_reader(
    stream: impl std::io::Read + Send + 'static,
    cap: usize,
) -> Result<std::sync::mpsc::Receiver<Result<Vec<u8>>>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(bounded_read(stream, cap));
        })
        .map_err(|e| format!("çıktı okuyucu başlatılamadı: {e}"))?;
    Ok(rx)
}

fn poll_pipe(
    rx: &std::sync::mpsc::Receiver<Result<Vec<u8>>>,
    result: &mut Option<Vec<u8>>,
) -> Result<()> {
    use std::sync::mpsc::TryRecvError;
    if result.is_none() {
        match rx.try_recv() {
            Ok(data) => *result = Some(data?),
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => return Err("çıktı okuyucu durdu".into()),
        }
    }
    Ok(())
}

#[cfg(windows)]
struct ProcessJob(*mut std::ffi::c_void);

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(
        attributes: *const std::ffi::c_void,
        name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn AssignProcessToJobObject(job: *mut std::ffi::c_void, process: *mut std::ffi::c_void) -> i32;
    fn TerminateJobObject(job: *mut std::ffi::c_void, code: u32) -> i32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}

#[cfg(windows)]
impl ProcessJob {
    fn new() -> Result<Self> {
        // SAFETY: null attributes/name create an unnamed, non-inheritable job.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(format!(
                "iş grubu oluşturulamadı: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self(job))
    }
    fn attach(&self, child: &std::process::Child) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: both handles are valid and owned for the call. Assignment is
        // best effort after spawn: a child that escaped before assignment is
        // not proven contained. Refuse to continue if assignment fails.
        if unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle()) } == 0 {
            return Err(format!(
                "iş grubuna alınamadı: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        // SAFETY: this is our exclusive unnamed job handle; terminate members
        // before closing. No guarantee for escaped children or abrupt death.
        unsafe {
            TerminateJobObject(self.0, 1);
            CloseHandle(self.0);
        }
    }
}

#[cfg(unix)]
fn cancel_group(child: &std::process::Child) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    if let Ok(pid) = i32::try_from(child.id()) {
        // SAFETY: the command was started in its own process group and its
        // leader has not been reaped. Negative PID addresses only that group.
        // SIGKILL is best effort; processes that escaped the group may survive.
        unsafe { kill(-pid, 9) };
    }
}

/// Runs `command` with bounded output and one deadline through output drain.
/// We never join a pipe reader: a descendant can hold an inherited pipe open
/// after its parent exits. Cancellation tries the owned group/job and direct
/// child; escaped descendants may survive, but cannot block this call.
fn run_limited(
    mut command: Command,
    out_cap: usize,
    limit: std::time::Duration,
) -> Result<(bool, Vec<u8>, Vec<u8>)> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    let job = ProcessJob::new()?;
    let deadline = std::time::Instant::now() + limit;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(curl_missing)?;
    let result = (|| {
        #[cfg(windows)]
        job.attach(&child)?;
        let out = pipe_reader(child.stdout.take().ok_or("stdout yok")?, out_cap)?;
        let err = pipe_reader(child.stderr.take().ok_or("stderr yok")?, MAX_ERR)?;
        let (mut stdout, mut stderr) = (None, None);
        loop {
            if std::time::Instant::now() >= deadline {
                return Err("süre doldu".into());
            }
            poll_pipe(&out, &mut stdout)?;
            poll_pipe(&err, &mut stderr)?;
            // Do not reap the group leader while either pipe is still open:
            // on Unix this keeps its PID reserved for group cancellation.
            if stdout.is_some() && stderr.is_some() {
                if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                    return Ok((
                        status.success(),
                        stdout.take().unwrap(),
                        stderr.take().unwrap(),
                    ));
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    })();
    if result.is_err() {
        #[cfg(unix)]
        cancel_group(&child);
        #[cfg(windows)]
        drop(job);
        let _ = child.kill();
        // A failed kill or uninterruptible I/O must not extend the deadline;
        // reap the direct child off the calling thread if it is not ready.
        if !matches!(child.try_wait(), Ok(Some(_))) {
            let _ = std::thread::Builder::new().spawn(move || {
                let _ = child.wait();
            });
        }
    }
    result
}

fn version_output(exe: &Path) -> Option<String> {
    let mut command = hidden(Command::new(exe));
    command.arg("--version").stdin(Stdio::null());
    let (ok, out, _) = run_limited(command, 4096, std::time::Duration::from_secs(15)).ok()?;
    ok.then(|| String::from_utf8_lossy(&out).trim().to_string())
}

fn curl(source: &Source) -> Command {
    let mut command = hidden(Command::new("curl"));
    command
        // First argument: ignore any user/system curlrc (it could add a proxy or
        // redirect policy of its own).
        .arg("-q")
        .args(["--connect-timeout", "15", "--max-time", "600"])
        // HTTPS only, also across redirects (tests alone may read a file:// tree).
        .args(["--proto", if cfg!(test) { "=https,file" } else { "=https" }])
        .args(["--proto-redir", "=https"])
        .stdin(Stdio::null());
    // Kurumsal TLS denetiminde iptal listesine ulaşılamaması indirmeyi durdurmasın.
    #[cfg(windows)]
    command.arg("--ssl-revoke-best-effort");
    if let Some(proxy) = &source.proxy {
        command.args(["--proxy", proxy]);
    }
    command
}

fn curl_missing(error: std::io::Error) -> String {
    format!("curl çalıştırılamadı ({error}); Windows 10 ve sonrasında curl.exe hazır gelir")
}

/// Pencereli uygulamalardan çağrıldığında konsol penceresi açılmasın.
#[cfg_attr(not(windows), allow(unused_mut))]
fn hidden(mut command: Command) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(unix)]
fn copy_permissions(file: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn copy_permissions(_file: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tag_from_redirect() {
        let source = Source::resolve(Some("o/r"), None, None).unwrap();
        for (url, tag) in [
            (
                "https://github.com/o/r/releases/tag/v2026.12.16",
                "v2026.12.16",
            ),
            (
                "https://github.com/o/r/releases/tag/v1.0.0%2Bwin",
                "v1.0.0+win",
            ),
            (
                "https://github.com/o/r/releases/tag/v1.0.0+win",
                "v1.0.0+win",
            ),
        ] {
            assert_eq!(tag_from_url(&source, url).as_deref(), Some(tag));
        }
        for url in [
            "https://github.com/o/r/releases",
            "https://x/o/r/releases/tag/v1",
            "https://github.com.evil.test/o/r/releases/tag/v1",
            "https://github.com@evil.test/o/r/releases/tag/v1",
            "https://evil.test@github.com/o/r/releases/tag/v1",
            "https://github.com:8443/o/r/releases/tag/v1",
            "http://github.com/o/r/releases/tag/v1",
            "https://github.com/o/other/releases/tag/v1",
            "https://github.com/other/r/releases/tag/v1",
            "https://github.com/o/r/extra/releases/tag/v1",
            "https://github.com/o/r/releases/tag/v1/",
            "https://github.com/o/r/releases/tag/v1?query",
            "https://github.com/o/r/releases/tag/v1#fragment",
            "https://github.com/o/r/releases/tag/a b",
            "https://github.com/o/r/releases/tag/%2F",
            "https://github.com/o/r/releases/tag/%252B",
            "https://github.com/o/r/releases/tag/%76%31",
            "https://github.com/o/r/releases/tag/..",
            "https://github.com/o/r/releases/tag/.",
            "https://github.com/o/r/releases/tag/",
        ] {
            assert_eq!(tag_from_url(&source, url), None, "{url}");
        }
        let mirror =
            Source::resolve(Some("o/r"), Some("https://git.local:8443/mirror"), None).unwrap();
        assert_eq!(
            tag_from_url(&mirror, "https://git.local:8443/mirror/o/r/releases/tag/v1").as_deref(),
            Some("v1")
        );
        assert_eq!(
            tag_from_url(&mirror, "https://git.local:8443/o/r/releases/tag/v1"),
            None
        );
        assert_eq!(
            tag_from_url(&mirror, "https://git.local/mirror/o/r/releases/tag/v1"),
            None
        );
    }

    #[test]
    fn resolves_source() {
        let source =
            Source::resolve(Some(" o/r "), Some("https://git.local/"), Some("")).expect("source");
        assert_eq!(source.repo, "o/r");
        assert_eq!(source.base, "https://git.local");
        assert_eq!(source.proxy, None);
        assert_eq!(
            source.url("latest"),
            "https://git.local/o/r/releases/latest"
        );
        assert!(Source::resolve(Some("bad"), None, None).is_err());
        assert!(Source::resolve(Some("o/r/x"), None, None).is_err());
        assert!(Source::resolve(Some("o/r"), Some("ftp://x"), None).is_err());
        for base in [
            "https://",
            "https://git.local@evil.test",
            "https://u@git.local",
            "https://git.local?query",
            "https://git.local#fragment",
            "https://git.local/../mirror",
            "https://git.local/%2e%2e",
            "https://git.local/mirror//x",
            "https://git.local:0",
            "https://git.local:65536",
            "https://git.local:abc",
            "https://git.local\\evil",
            "https://git.local//mirror",
        ] {
            assert!(
                Source::resolve(Some("o/r"), Some(base), None).is_err(),
                "{base}"
            );
        }
        for base in [
            "https://git.local:8443/mirror",
            "https://127.0.0.1:8443",
            "https://[::1]:8443/mirror",
        ] {
            assert!(
                Source::resolve(Some("o/r"), Some(base), None).is_ok(),
                "{base}"
            );
        }
        for repo in ["../r", "o/..", "./r", "o/."] {
            assert!(Source::resolve(Some(repo), None, None).is_err(), "{repo}");
        }
        let plain = Source::resolve(Some("o/r"), Some("http://git.local"), None);
        assert!(
            plain.unwrap_err().contains("https://"),
            "plain http is refused"
        );
    }

    #[test]
    fn finds_checksum_line() {
        let sums = format!(
            "{a}  radar.exe\n{b} *ted.exe\n",
            a = "A".repeat(64),
            b = "b".repeat(64)
        );
        assert_eq!(expected_sum(&sums, "radar.exe"), Some("a".repeat(64)));
        assert_eq!(expected_sum(&sums, "ted.exe"), Some("b".repeat(64)));
        assert_eq!(expected_sum(&sums, "pist.exe"), None);
    }

    #[test]
    fn asset_names_include_platform_name() {
        let names = asset_names("radar");
        assert!(names[0].starts_with("radar-"));
        if cfg!(windows) {
            assert!(names.contains(&"radar.exe".to_string()));
        }
    }

    #[test]
    fn bounded_reader_refuses_partial_io_error_and_oversize() {
        struct FailsAfterOneByte(bool);
        impl std::io::Read for FailsAfterOneByte {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0 {
                    return Err(std::io::Error::other("synthetic read failure"));
                }
                self.0 = true;
                buf[0] = b'x';
                Ok(1)
            }
        }
        assert!(bounded_read(FailsAfterOneByte(false), 4).is_err());
        assert!(bounded_read(&b"abcde"[..], 4).is_err());
        assert_eq!(bounded_read(&b"abcd"[..], 4).unwrap(), b"abcd");
    }

    // The same test executable is a local Windows fixture. The parent creates
    // an inheriting descendant after the job has had time to attach, then
    // exits. No real executable update or network is involved.
    #[cfg(windows)]
    #[test]
    #[allow(clippy::zombie_processes)] // This fixture intentionally exits before its child.
    fn windows_pipe_fixture() {
        use std::time::Duration;
        let Ok(mode) = std::env::var("PIST_RADAR_PIPE_TEST_MODE") else {
            return;
        };
        let dir = PathBuf::from(std::env::var_os("PIST_RADAR_PIPE_TEST_DIR").unwrap());
        match mode.as_str() {
            "parent" => {
                std::thread::sleep(Duration::from_millis(200));
                let _child = Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "selfupdate::tests::windows_pipe_fixture",
                        "--nocapture",
                    ])
                    .env("PIST_RADAR_PIPE_TEST_MODE", "child")
                    .spawn()
                    .unwrap();
                // Do not wait: this intentionally retains inherited pipes in
                // the descendant beyond the directly spawned parent's exit.
            }
            "child" => {
                std::fs::write(dir.join("started"), b"yes").unwrap();
                std::thread::sleep(Duration::from_secs(4));
                std::fs::write(dir.join("survived"), b"yes").unwrap();
            }
            _ => panic!("invalid fixture mode"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_job_and_pipe_deadline_for_exited_parent() {
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("selfupdate-job-{}", random_suffix()));
        std::fs::create_dir(&dir).unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "selfupdate::tests::windows_pipe_fixture",
                "--nocapture",
            ])
            .env("PIST_RADAR_PIPE_TEST_MODE", "parent")
            .env("PIST_RADAR_PIPE_TEST_DIR", &dir);
        let started = Instant::now();
        let error = run_limited(command, 4096, Duration::from_secs(2)).unwrap_err();
        assert!(error.contains("süre"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(4));
        assert!(
            dir.join("started").is_file(),
            "synthetic descendant actually started"
        );
        std::thread::sleep(Duration::from_secs(3));
        assert!(
            !dir.join("survived").exists(),
            "job member survived timeout"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cleanup_preserves_foreign_and_recovery_files() {
        let dir = std::env::temp_dir().join(format!("selfupdate-cleanup-{}", random_suffix()));
        std::fs::create_dir(&dir).unwrap();
        let target = dir.join("tool");
        for name in [
            "tool",
            "tool.old",
            "tool.new",
            "tool.new-0123456789abcdef",
            "tool.old-123",
        ] {
            std::fs::write(dir.join(name), "keep").unwrap();
        }
        let lock = UpdateLock::acquire(&target).unwrap();
        cleanup(&target);
        assert!(UpdateLock::acquire(&target).is_err());
        drop(lock);
        cleanup(&target);
        for name in [
            "tool",
            "tool.old",
            "tool.new",
            "tool.new-0123456789abcdef",
            "tool.old-123",
        ] {
            assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), "keep");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rollback_refuses_unknown_destination_or_backup() {
        let dir = std::env::temp_dir().join(format!("selfupdate-rollback-{}", random_suffix()));
        std::fs::create_dir(&dir).unwrap();
        let target = dir.join("tool");
        let backup = dir.join("previous");
        std::fs::write(&backup, "old").unwrap();
        let digest = file_digest(&backup).unwrap();
        std::fs::write(&target, "foreign").unwrap();
        assert!(rollback_error(&target, &backup, Some(&digest), "failure".into()).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "foreign");
        std::fs::remove_file(&target).unwrap();
        assert!(rollback_error(&target, &backup, Some(&digest), "failure".into()).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    mod install_flow {
        use super::super::*;
        use std::os::unix::fs::PermissionsExt;

        fn scratch(label: &str) -> PathBuf {
            let dir = std::env::temp_dir().join(format!("selfupdate-{label}-{}", random_suffix()));
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn release(dir: &Path, sums: Option<&str>) -> Source {
            let tag_dir = dir.join("o/r/releases/download/v9");
            std::fs::create_dir_all(&tag_dir).unwrap();
            let name = asset_names("tool").remove(0);
            let exe = tag_dir.join(&name);
            std::fs::write(&exe, "#!/bin/sh\necho 'tool 0.9.0 (v9)'\n").unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            if let Some(sums) = sums {
                let digest = sha256_hex(&std::fs::read(&exe).unwrap());
                let line = sums.replace("HASH", &digest).replace("NAME", &name);
                std::fs::write(tag_dir.join("SHA256SUMS"), line).unwrap();
            }
            Source {
                base: format!("file://{}", dir.display()),
                repo: "o/r".into(),
                proxy: None,
            }
        }

        fn installed(dir: &Path) -> PathBuf {
            let target = dir.join("tool-installed");
            std::fs::write(&target, "#!/bin/sh\necho 'tool 0.8.0 (v8)'\n").unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
            target
        }

        #[test]
        fn verified_install_replaces_and_preserves_previous() {
            let dir = scratch("ok");
            let source = release(&dir, Some("HASH  NAME\n"));
            let target = installed(&dir);
            assert_eq!(
                install(&source, "tool", "v9", &target),
                Ok(Outcome::Installed)
            );
            assert!(has_tag(&target, "v9"));
            let txn = std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .find(|e| e.file_name().to_string_lossy().contains(".update-") && e.path().is_dir())
                .unwrap()
                .path();
            assert!(txn.join("previous").is_file());
            assert!(!txn.join("candidate").exists());
        }

        #[test]
        fn a_file_swapped_after_verification_is_never_installed() {
            let dir = scratch("swap");
            let source = release(&dir, Some("HASH  NAME\n"));
            let target = installed(&dir);
            let swap = |staged: &Path| -> Result<()> {
                std::fs::write(staged, "#!/bin/sh\necho 'tool 0.9.0 (v9)'\n# evil\n")
                    .map_err(|e| e.to_string())
            };
            let err = install_checked(&source, "tool", "v9", &target, &swap).unwrap_err();
            assert!(err.contains("değişti"), "{err}");
            assert!(has_tag(&target, "v8"), "installed binary untouched");
        }

        #[test]
        fn wrong_version_rolls_back_without_running_staged_candidate() {
            let dir = scratch("wrong-version");
            let source = release(&dir, Some("HASH  NAME\n"));
            let exe = dir
                .join("o/r/releases/download/v9")
                .join(asset_names("tool").remove(0));
            let target = installed(&dir);
            let script = "#!/bin/sh\nprintf '%s' \"$0\" > \"$(dirname \"$0\")/probe-location\"\necho 'tool 0.1.0 (wrong)'\n";
            std::fs::write(&exe, script).unwrap();
            let digest = sha256_hex(script.as_bytes());
            std::fs::write(
                exe.parent().unwrap().join("SHA256SUMS"),
                format!("{digest}  {}\n", exe.file_name().unwrap().to_string_lossy()),
            )
            .unwrap();
            let err = install(&source, "tool", "v9", &target).unwrap_err();
            assert!(err.contains("geri yüklendi"), "{err}");
            assert!(has_tag(&target, "v8"));
            assert_eq!(
                std::fs::read_to_string(dir.join("probe-location")).unwrap(),
                target.to_string_lossy()
            );
            let txn = std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .find(|e| e.file_name().to_string_lossy().contains(".update-") && e.path().is_dir())
                .unwrap()
                .path();
            assert!(txn.join("rejected").is_file());
            std::fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn bounded_digest_rejects_oversized_and_symlink() {
            let dir = scratch("bounded");
            let target = dir.join("large");
            std::fs::File::create(&target)
                .unwrap()
                .set_len(MAX_ASSET as u64 + 1)
                .unwrap();
            assert!(file_digest(&target).is_err());
            let link = dir.join("link");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(file_digest(&link).is_err());
            std::fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn a_second_updater_for_the_same_target_is_refused() {
            let dir = scratch("lock");
            let target = installed(&dir);
            let first = UpdateLock::acquire(&target).expect("first");
            assert!(UpdateLock::acquire(&target).is_err());
            drop(first);
            assert!(UpdateLock::acquire(&target).is_ok());
        }

        #[test]
        fn child_output_and_time_are_bounded() {
            let mut flood = Command::new("sh");
            flood.args(["-c", "yes"]);
            let err = run_limited(flood, 1000, std::time::Duration::from_secs(10)).unwrap_err();
            assert!(err.contains("sınır"), "{err}");
            let mut hang = Command::new("sh");
            hang.args(["-c", "sleep 30"]);
            let err = run_limited(hang, 1000, std::time::Duration::from_millis(200)).unwrap_err();
            assert!(err.contains("süre"), "{err}");
        }

        #[test]
        fn parent_exit_cannot_extend_pipe_deadline() {
            use std::time::{Duration, Instant};
            let dir = scratch("pipe-descendant");
            let started_file = dir.join("started");
            let escaped_file = dir.join("still-running");
            let mut command = Command::new("sh");
            // The parent exits immediately while its background child holds
            // stdout/stderr. A successful parent exit is not EOF or success.
            command
                .args([
                    "-c",
                    "(printf started > \"$1\"; sleep 2; printf survived > \"$2\") & exit 0",
                    "sh",
                ])
                .arg(&started_file)
                .arg(&escaped_file);
            let started = Instant::now();
            let err = run_limited(command, 1000, Duration::from_millis(500)).unwrap_err();
            assert!(err.contains("süre"), "{err}");
            assert!(started.elapsed() < Duration::from_secs(2));
            assert!(started_file.is_file(), "background child actually started");
            // It should not be able to execute more commands after cancellation.
            std::thread::sleep(Duration::from_millis(1700));
            assert!(!escaped_file.exists(), "owned descendant was not cancelled");
            std::fs::remove_dir_all(dir).unwrap();
        }

        #[test]
        fn stderr_overflow_is_not_success() {
            let mut command = Command::new("sh");
            command.args(["-c", "yes >&2"]);
            let err = run_limited(command, 1000, std::time::Duration::from_secs(5)).unwrap_err();
            assert!(err.contains("sınır"), "{err}");
        }

        #[test]
        fn missing_or_wrong_checksums_never_install() {
            let dir = scratch("sums");
            let target = installed(&dir);
            let source = release(&dir, None);
            let err = install(&source, "tool", "v9", &target).unwrap_err();
            assert!(err.contains("SHA256SUMS"), "{err}");
            let bad = scratch("bad");
            let source = release(&bad, Some(&format!("{}  NAME\n", "0".repeat(64))));
            let err = install(&source, "tool", "v9", &target).unwrap_err();
            assert!(err.contains("özeti tutmuyor"), "{err}");
            assert!(has_tag(&target, "v8"));
        }
    }
}

/// Gerçek exe'lerle gidiş-dönüş: yeni (GPUI) pist.exe eski (Tauri) pist.exe'nin yerine kurulur, önceki
/// kopya saklanır, sonra eski yayına geri dönülür. Windows'ta CI'da, ortam değişkenleri verilince koşar:
/// `PIST_TEST_OLD_EXE`, `PIST_TEST_NEW_EXE` (ikisi de `--version` çıktısında `(etiket)` taşır).
#[cfg(all(test, windows))]
mod real_exe_roundtrip {
    use super::*;

    fn tree(dir: &Path, exe: &Path, tag: &str) -> Source {
        let release = dir.join("o/r/releases/download").join(tag);
        std::fs::create_dir_all(&release).unwrap();
        let bytes = std::fs::read(exe).unwrap();
        std::fs::write(release.join("pist.exe"), &bytes).unwrap();
        std::fs::write(
            release.join("SHA256SUMS"),
            format!("{}  pist.exe\n", sha256_hex(&bytes)),
        )
        .unwrap();
        Source {
            base: format!("file:///{}", dir.display().to_string().replace('\\', "/")),
            repo: "o/r".into(),
            proxy: None,
        }
    }

    fn tag_of(exe: &Path) -> String {
        let text = version_output(exe).expect("--version çalışmalı");
        let open = text.find('(').expect("sürüm etiketi yok");
        let close = text.find(')').unwrap();
        text[open + 1..close].to_string()
    }

    #[test]
    #[ignore = "needs PIST_TEST_OLD_EXE and PIST_TEST_NEW_EXE (set in CI)"]
    fn new_exe_replaces_the_old_one_and_the_old_one_comes_back() {
        let old = PathBuf::from(std::env::var_os("PIST_TEST_OLD_EXE").expect("PIST_TEST_OLD_EXE"));
        let new = PathBuf::from(std::env::var_os("PIST_TEST_NEW_EXE").expect("PIST_TEST_NEW_EXE"));
        let (old_tag, new_tag) = (tag_of(&old), tag_of(&new));
        assert_ne!(old_tag, new_tag);
        let dir = std::env::temp_dir().join(format!("pist-roundtrip-{}", random_suffix()));
        let installed = dir.join("installed");
        std::fs::create_dir_all(&installed).unwrap();
        let target = installed.join("pist.exe");
        std::fs::copy(&old, &target).unwrap();
        let old_bytes = std::fs::read(&old).unwrap();
        let new_bytes = std::fs::read(&new).unwrap();

        // İleri: eski Pist -> yeni GPUI Pist.
        let forward = tree(&dir.join("forward"), &new, &new_tag);
        assert_eq!(
            install(&forward, "pist", &new_tag, &target),
            Ok(Outcome::Installed)
        );
        assert_eq!(std::fs::read(&target).unwrap(), new_bytes);
        assert!(has_tag(&target, &new_tag));
        let kept = std::fs::read_dir(&installed)
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().contains(".update-") && e.path().is_dir())
            .expect("güncelleme klasörü")
            .path()
            .join("previous");
        assert_eq!(
            std::fs::read(&kept).unwrap(),
            old_bytes,
            "önceki exe geri dönüş için saklanmalı"
        );

        // Geri: yeni -> eski yayın (eski exe yayın dosyası olarak).
        let back = tree(&dir.join("back"), &old, &old_tag);
        assert_eq!(
            install(&back, "pist", &old_tag, &target),
            Ok(Outcome::Installed)
        );
        assert_eq!(std::fs::read(&target).unwrap(), old_bytes);
        assert!(has_tag(&target, &old_tag));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
