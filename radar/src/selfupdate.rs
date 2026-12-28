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
//!   kullanır, `HTTPS_PROXY`'ye uyar). Yayının `SHA256SUMS` dosyası zorunludur; yapılandırılmış HTTPS kaynak/redirect zincirine güvenilir.
//! - Değiştirme: aynı hedefin OS kilidi altında benzersiz bir işlem dizini
//!   açılır; önceki dosya burada korunur. Windows'ta değiştirmeyen MoveFileExW,
//!   Unix'te üzerine yazmayan sabit bağlantı ve kaynak kaldırma kullanılır.
//!   Desteklenmiyorsa işlem güvenli biçimde durur. Windows
//!   çalışan EXE / NTFS davranışı yerel testle doğrulanmadan garanti edilmez.
//!   Önceki dosyalar otomatik silinmez: sahipliği yalnız adından bilemeyiz.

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
        if !base.starts_with("https://") && !(cfg!(test) && base.starts_with("file://")) {
            return Err(format!("geçersiz adres '{base}': https:// ile başlamalı"));
        }
        Ok(Source {
            base: base.trim_end_matches('/').to_string(),
            repo,
            proxy: non_empty(proxy),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}/releases/{path}", self.base, self.repo)
    }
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
    tag_from_url(url).ok_or_else(|| format!("{}: henüz yayın yok", source.repo))
}

fn tag_from_url(url: &str) -> Option<String> {
    let tag = url.split_once("/releases/tag/")?.1;
    let tag = tag.split(['?', '#']).next()?.trim_end_matches('/');
    let decoded = tag.replace("%2B", "+").replace("%2b", "+");
    let valid = !decoded.is_empty()
        && decoded
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c));
    valid.then_some(decoded)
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
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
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

/// Runs `command` with piped output read up to the given caps and killed at the
/// deadline. Exceeding a cap or the deadline is an error; nothing grows without
/// bound and nothing runs for ever.
fn run_limited(
    mut command: Command,
    out_cap: usize,
    limit: std::time::Duration,
) -> Result<(bool, Vec<u8>, Vec<u8>)> {
    use std::io::Read;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(curl_missing)?;
    let over = Arc::new(AtomicBool::new(false));
    let reader =
        |stream: Option<Box<dyn Read + Send>>, cap: usize, flag: Option<Arc<AtomicBool>>| {
            std::thread::spawn(move || {
                let mut data = Vec::new();
                if let Some(stream) = stream {
                    let _ = stream.take(cap as u64 + 1).read_to_end(&mut data);
                    if data.len() > cap {
                        data.truncate(cap);
                        if let Some(flag) = flag {
                            flag.store(true, Ordering::SeqCst);
                        }
                    }
                }
                data
            })
        };
    let out = reader(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        out_cap,
        Some(Arc::clone(&over)),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        MAX_ERR,
        None,
    );
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        if over.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("çıktı sınırı aşıldı".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("süre doldu".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    if over.load(Ordering::SeqCst) {
        return Err("çıktı sınırı aşıldı".into());
    }
    Ok((status.success(), out, err))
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
pub(crate) fn hidden(mut command: Command) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(DETACHED_PROCESS);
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
        assert_eq!(
            tag_from_url("https://github.com/o/r/releases/tag/v2026.12.16").as_deref(),
            Some("v2026.12.16")
        );
        assert_eq!(
            tag_from_url("https://github.com/o/r/releases/tag/v1.0.0%2Bwin/").as_deref(),
            Some("v1.0.0+win")
        );
        assert_eq!(tag_from_url("https://github.com/o/r/releases"), None);
        assert_eq!(tag_from_url("https://x/releases/tag/a b"), None);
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
