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
//!   kullanır, `HTTPS_PROXY`'ye uyar). Yayının `SHA256SUMS` dosyası zorunludur; onaylı manifest kullanılır.
//! - Değiştirme: çalışan dosya `<ad>.old-<rastgele>` olarak yeniden adlandırılır (Windows buna izin
//!   verir), yenisi yerine taşınır. Çalışan süreç eski sürümle devam eder; bir sonraki
//!   başlatmada yeni sürüm açılır.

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
                ));
            }
        }
        let base = non_empty(base).unwrap_or_else(|| DEFAULT_BASE.to_string());
        // Release files are code that gets executed: never over plain HTTP. Tests
        // alone may use a local file:// tree.
        if !(base.starts_with("https://") || cfg!(test) && base.starts_with("file://")) {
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

/// Release notes page of `tag`.
pub fn release_url(source: &Source, tag: &str) -> String {
    source.url(&format!("tag/{tag}"))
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
#[cfg(test)]
pub fn install(source: &Source, tool: &str, tag: &str, target: &Path) -> Result<Outcome> {
    let manifest = fetch_manifest(source, tag)?;
    install_gated(source, tool, tag, &manifest, target, &|_| Ok(()))
}

/// Like `install`, but `gate` sees the downloaded, checksum- and version-verified
/// file and can refuse the replacement (the staged file is then removed and the
/// installed one is untouched).
pub fn install_gated(
    source: &Source,
    tool: &str,
    tag: &str,
    manifest: &Manifest,
    target: &Path,
    gate: &dyn Fn(&Path) -> Result<()>,
) -> Result<Outcome> {
    // The version decision, staging, replacement, rollback and removal of
    // this operation's staging file all share the same target lock.
    let _lock = UpdateLock::acquire(target)?;
    manifest.verify_context(source, tag)?;
    let (_, expected) = manifest.selected(tool)?;
    if installed_checksum_matches(target, expected) {
        return if version_output(target).is_some_and(|text| {
            text.starts_with(&format!("{tool} ")) && text.ends_with(&format!("({tag})"))
        }) {
            Ok(Outcome::AlreadyCurrent)
        } else {
            Err("Diskteki dosya manifestle eşleşiyor, ancak beklenen sürümü bildirmiyor".into())
        };
    }
    let file_name = target
        .file_name()
        .ok_or_else(|| format!("geçersiz hedef: {}", target.display()))?
        .to_string_lossy()
        .to_string();
    // Unpredictable, exclusively created name: nobody can pre-place or guess it.
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(|e| format!("rastgele ad üretilemedi: {e}"))?;
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let staged = target.with_file_name(format!("{file_name}.new-{suffix}"));
    let mut created = false;
    let result = download_verified(source, tool, tag, manifest).and_then(|(digest, bytes)| {
        write_new(&staged, &bytes, &mut created)?;
        copy_permissions(&staged);
        // Nothing runs before the written file is proven to be the verified bytes.
        check_unchanged(&staged, &digest)?;
        let text = version_output_settled(&staged)
            .ok_or_else(|| format!("indirilen {tool} çalıştırılamadı"))?;
        if !text.starts_with(&format!("{tool} ")) || !text.ends_with(&format!("({tag})")) {
            return Err(format!(
                "indirilen dosya beklenen sürüm değil: '{}'",
                text.trim()
            ));
        }
        gate(&staged)?;
        // And again right before the rename.
        check_unchanged(&staged, &digest)?;
        replace(target, &staged)
    });
    if result.is_err() && created {
        let _ = std::fs::remove_file(&staged);
    }
    result.map(|()| Outcome::Installed)
}

fn check_unchanged(staged: &Path, digest: &str) -> Result<()> {
    let on_disk = std::fs::read(staged).map_err(|e| format!("{}: {e}", staged.display()))?;
    if sha256_hex(&on_disk) != digest {
        return Err("hazırlanan dosya doğrulandıktan sonra değişti; kurulmadı".into());
    }
    Ok(())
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
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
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

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A checked immutable manifest, selected once per release operation. The
/// manifest is unsigned: the configured HTTPS source/redirect chain is trusted.
#[derive(Clone, Debug)]
pub struct Manifest {
    pub digest: String,
    source_id: String,
    tag: String,
    entries: std::collections::BTreeMap<String, String>,
}

pub fn source_id(source: &Source) -> String {
    // Bind the effective release URL; do not include proxy credentials.
    // Proxy choice cannot authorize changed bytes: the exact manifest still must match.
    sha256_hex(&serde_json::to_vec(&(&source.base, &source.repo)).expect("serializable strings"))
}

fn parse_manifest(source: &Source, tag: &str, bytes: &[u8]) -> Result<Manifest> {
    let text = std::str::from_utf8(bytes).map_err(|_| "SHA256SUMS UTF-8 değil")?;
    let mut entries = std::collections::BTreeMap::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let (hash, name) = line
            .trim()
            .split_once(char::is_whitespace)
            .ok_or("SHA256SUMS satırı geçersiz")?;
        let name = name.trim().strip_prefix('*').unwrap_or(name.trim());
        if hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || name.is_empty()
            || name == "."
            || name == ".."
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            || entries
                .insert(name.into(), hash.to_ascii_lowercase())
                .is_some()
        {
            return Err("SHA256SUMS geçersiz veya yinelenen dosya adı içeriyor".into());
        }
    }
    if entries.is_empty() {
        return Err("SHA256SUMS boş".into());
    }
    Ok(Manifest {
        digest: sha256_hex(bytes),
        tag: tag.into(),
        source_id: source_id(source),
        entries,
    })
}

pub fn fetch_manifest(source: &Source, tag: &str) -> Result<Manifest> {
    if !crate::update::valid_tag(tag) {
        return Err("geçersiz sürüm etiketi".into());
    }
    let mut command = curl(source);
    command
        .args(["-fsSL"])
        .arg(source.url(&format!("download/{tag}/SHA256SUMS")));
    let (success, stdout, _) = run_limited(command, MAX_TEXT, std::time::Duration::from_secs(60))?;
    if !success {
        return Err(format!("{tag} yayınında SHA256SUMS okunamadı; kurulmadı"));
    }
    parse_manifest(source, tag, &stdout)
}

impl Manifest {
    pub fn verify_context(&self, source: &Source, tag: &str) -> Result<()> {
        if self.source_id != source_id(source) || self.tag != tag {
            return Err("Manifest kaynağı veya sürümü değişti; yeniden kontrol edin".into());
        }
        Ok(())
    }

    pub fn verify_digest(&self, expected: &str) -> Result<()> {
        if self.digest != expected {
            return Err("SHA256SUMS değişti; yeniden kontrol edip onaylayın".into());
        }
        Ok(())
    }

    pub fn selected(&self, tool: &str) -> Result<(String, &str)> {
        for name in asset_names(tool) {
            if let Some(sum) = self.entries.get(&name) {
                return Ok((name, sum));
            }
        }
        Err(format!(
            "SHA256SUMS içinde {tool} için bu platformun dosyası yok"
        ))
    }
}

pub fn installed_checksum_matches(path: &Path, expected: &str) -> bool {
    use std::io::Read;
    let result = (|| -> std::io::Result<String> {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_ASSET as u64 {
            return Err(std::io::Error::other("invalid installed file"));
        }
        let mut file = std::fs::File::open(path)?.take(MAX_ASSET as u64 + 1);
        let mut digest = Sha256::new();
        let n = std::io::copy(&mut file, &mut digest)?;
        if n != meta.len() || n > MAX_ASSET as u64 {
            return Err(std::io::Error::other("installed file changed"));
        }
        Ok(digest
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    })();
    result.is_ok_and(|sum| sum == expected)
}

/// One exact manifest-selected artifact; no fallback after a failed download.
fn download_verified(
    source: &Source,
    tool: &str,
    tag: &str,
    manifest: &Manifest,
) -> Result<(String, Vec<u8>)> {
    manifest.verify_context(source, tag)?;
    let (name, expected) = manifest.selected(tool)?;
    let url = source.url(&format!("download/{tag}/{name}"));
    let mut command = curl(source);
    command
        .args(["-fsSL", "--retry", "2", "--max-filesize"])
        .arg(MAX_ASSET.to_string())
        .arg(&url);
    let (success, stdout, stderr) =
        run_limited(command, MAX_ASSET, std::time::Duration::from_secs(660))?;
    if !success {
        return Err(format!(
            "{url}: {}",
            String::from_utf8_lossy(&stderr).trim()
        ));
    }
    let actual = sha256_hex(&stdout);
    if actual != expected {
        return Err(format!(
            "{name} özeti tutmuyor (beklenen {expected}, gelen {actual})"
        ));
    }
    Ok((actual, stdout))
}

fn write_new(path: &Path, bytes: &[u8], created: &mut bool) -> Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // Mark ownership immediately, even if a later write or sync fails.
    *created = true;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Move the installed binary aside, then install the verified staging file.
/// This function is called under the target update lock. Never overwrite or
/// delete an existing backup: it may be the only recovery file after an older
/// failed replacement.
fn replace(target: &Path, staged: &Path) -> Result<()> {
    let old = old_path(target)?;
    let backed_up = match std::fs::symlink_metadata(target) {
        Ok(_) => {
            std::fs::rename(target, &old)
                .map_err(|e| format!("{} kenara alınamadı: {e}", target.display()))?;
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(format!("{}: {e}", target.display())),
    };
    if let Err(error) = std::fs::rename(staged, target) {
        if !backed_up {
            return Err(format!("{} yerine konamadı: {error}", target.display()));
        }
        // Put the previous file back; when even that fails, say so loudly.
        return match std::fs::rename(&old, target) {
            Ok(()) => Err(format!("{} yerine konamadı: {error}", target.display())),
            Err(back) => Err(format!(
                "{} yerine konamadı ({error}) ve eski dosya geri konamadı ({back}); eski sürüm {} içinde duruyor",
                target.display(),
                old.display()
            )),
        };
    }
    Ok(())
}

fn old_path(target: &Path) -> Result<PathBuf> {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    // A unique backup path, not a predictable timestamp that could collide
    // with an older rollback. No pre-existing path is deleted.
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| format!("rastgele yedek adı üretilemedi: {e}"))?;
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let old = target.with_file_name(format!("{name}.old-{suffix}"));
    match std::fs::symlink_metadata(&old) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(old),
        Ok(_) => Err(format!("yedek adı zaten var: {}", old.display())),
        Err(e) => Err(format!("{}: {e}", old.display())),
    }
}

// There is no provenance journal for previous update files. Keep pre-existing
// .old and .new files, even if their names look like ours. The only staging
// cleanup is the file exclusively created by install_gated, under its lock.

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
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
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

pub(crate) fn version_output(exe: &Path) -> Option<String> {
    let mut command = hidden(Command::new(exe));
    command.arg("--version").stdin(Stdio::null());
    let (ok, out, _) = run_limited(command, 4096, std::time::Duration::from_secs(15)).ok()?;
    ok.then(|| String::from_utf8_lossy(&out).trim().to_string())
}

fn curl(source: &Source) -> Command {
    let mut command = hidden(Command::new(curl_program()));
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

/// Windows searches the calling executable's own folder first, so the same
/// `curl` would resolve differently for TED and for the update helper (which
/// runs from a temporary copy). Use the Windows-supplied curl explicitly when it
/// exists; it is also the one that uses the Windows certificate store.
fn curl_program() -> std::path::PathBuf {
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let system = std::path::Path::new(&root)
            .join("System32")
            .join("curl.exe");
        if system.is_file() {
            return system;
        }
    }
    std::path::PathBuf::from("curl")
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
        assert!(Source::resolve(Some("o/r"), Some("http://127.0.0.1:8080"), None).is_err());
    }

    #[test]
    fn finds_checksum_line() {
        let sums = format!(
            "{a}  radar.exe\n{b} *ted.exe\n",
            a = "A".repeat(64),
            b = "b".repeat(64)
        );
        let source = Source::resolve(Some("o/r"), None, None).unwrap();
        let manifest = parse_manifest(&source, "v1", sums.as_bytes()).unwrap();
        assert_eq!(manifest.entries.get("radar.exe"), Some(&"a".repeat(64)));
        assert_eq!(manifest.entries.get("ted.exe"), Some(&"b".repeat(64)));
        assert_eq!(manifest.entries.get("pist.exe"), None);
        assert!(parse_manifest(&source, "v1", format!("{sums}{sums}").as_bytes()).is_err());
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
    fn replace_swaps_without_deleting_existing_backups_or_staging() {
        let fixture = tempfile::tempdir().unwrap();
        let dir = fixture.path();
        let target = dir.join("tool");
        let staged = dir.join("tool.new");
        let previous = dir.join("tool.old");
        let unknown = dir.join("tool.new-0123456789abcdef");
        std::fs::write(&target, "old").unwrap();
        std::fs::write(&previous, "prior backup").unwrap();
        std::fs::write(&unknown, "unknown staging").unwrap();
        std::fs::write(&staged, "new").unwrap();
        let _lock = UpdateLock::acquire(&target).unwrap();
        replace(&target, &staged).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert!(!staged.exists());
        assert_eq!(std::fs::read_to_string(&previous).unwrap(), "prior backup");
        assert_eq!(
            std::fs::read_to_string(&unknown).unwrap(),
            "unknown staging"
        );
        // A failed replacement restores the current version without consuming
        // any earlier recovery file.
        assert!(replace(&target, &staged).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert!(
            std::fs::read_dir(dir).unwrap().flatten().any(|e| e
                .file_name()
                .to_string_lossy()
                .starts_with("tool.old-")
                && std::fs::read_to_string(e.path()).unwrap() == "old")
        );
    }

    #[cfg(unix)]
    mod install_flow {
        use super::super::*;
        use std::os::unix::fs::PermissionsExt;

        fn release(dir: &Path, sums: Option<&str>) -> Source {
            let tag_dir = dir.join("o/r/releases/download/v9");
            std::fs::create_dir_all(&tag_dir).unwrap();
            let name = asset_names("ted").remove(0);
            let exe = tag_dir.join(&name);
            std::fs::write(&exe, "#!/bin/sh\necho 'ted 0.9.0 (v9)'\n").unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            let digest: String = Sha256::digest(std::fs::read(&exe).unwrap())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if let Some(sums) = sums {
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
            let target = dir.join("ted-installed");
            std::fs::write(&target, "#!/bin/sh\necho 'ted 0.8.0 (v8)'\n").unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
            target
        }

        #[test]
        fn verified_install_replaces_and_a_refusing_gate_leaves_the_old_binary() {
            let dir = tempfile::tempdir().unwrap();
            let source = release(dir.path(), Some("HASH  NAME\n"));
            let target = installed(dir.path());
            let err = install_gated(
                &source,
                "ted",
                "v9",
                &fetch_manifest(&source, "v9").unwrap(),
                &target,
                &|_| Err("ertelendi".into()),
            )
            .unwrap_err();
            assert_eq!(err, "ertelendi");
            assert!(has_tag(&target, "v8"), "old binary untouched");
            let leftovers = std::fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().contains(".new-"))
                .count();
            assert_eq!(leftovers, 0, "no staged file is left behind");
            assert_eq!(
                install_gated(
                    &source,
                    "ted",
                    "v9",
                    &fetch_manifest(&source, "v9").unwrap(),
                    &target,
                    &|_| Ok(())
                ),
                Ok(Outcome::Installed)
            );
            assert!(has_tag(&target, "v9"));
        }

        #[test]
        fn closed_desktop_lease_remains_held_through_a_synthetic_swap_and_refusal() {
            let dir = tempfile::tempdir().unwrap();
            let source = release(dir.path(), Some("HASH  NAME\n"));
            let target = installed(dir.path());
            let state = dir.path().join("state");
            let lock_path = state.join("desktop.lock");
            let guard = crate::terminal_host::UpdateGuard::acquire(&state).unwrap();
            let manifest = fetch_manifest(&source, "v9").unwrap();
            let gate = |_: &Path| -> Result<()> {
                assert!(
                    crate::file_lock::FileLock::try_acquire(&lock_path)
                        .unwrap()
                        .is_none()
                );
                guard.check()
            };
            assert_eq!(
                install_gated(&source, "ted", "v9", &manifest, &target, &gate),
                Ok(Outcome::Installed)
            );
            assert!(has_tag(&target, "v9"));
            assert!(
                crate::file_lock::FileLock::try_acquire(&lock_path)
                    .unwrap()
                    .is_none(),
                "desktop fence still held after replacement"
            );
            let second = installed(dir.path());
            let refuse = |_: &Path| -> Result<()> {
                assert!(
                    crate::file_lock::FileLock::try_acquire(&lock_path)
                        .unwrap()
                        .is_none()
                );
                Err("fixture refusal".into())
            };
            assert_eq!(
                install_gated(&source, "ted", "v9", &manifest, &second, &refuse).unwrap_err(),
                "fixture refusal"
            );
            assert!(
                has_tag(&second, "v8"),
                "refusing leaves old executable untouched"
            );
            assert!(
                crate::file_lock::FileLock::try_acquire(&lock_path)
                    .unwrap()
                    .is_none(),
                "desktop fence still held after refusal"
            );
            // Exact replace helper's rollback branch: staging disappeared
            // after verification. Run only on the synthetic executable under
            // both target and desktop locks, and require restoration.
            let target_lock = UpdateLock::acquire(&second).unwrap();
            let original = std::fs::read(&second).unwrap();
            let missing = dir.path().join("missing-stage");
            assert!(replace(&second, &missing).is_err());
            assert_eq!(std::fs::read(&second).unwrap(), original);
            assert!(
                crate::file_lock::FileLock::try_acquire(&lock_path)
                    .unwrap()
                    .is_none(),
                "desktop fence still held after rollback"
            );
            drop(target_lock);
            drop(guard);
            assert!(
                crate::file_lock::FileLock::try_acquire(&lock_path)
                    .unwrap()
                    .is_some()
            );
        }

        #[test]
        fn changed_manifest_and_artifact_cannot_replace_checked_release() {
            let dir = tempfile::tempdir().unwrap();
            let source = release(dir.path(), Some("HASH  NAME\n"));
            let checked = fetch_manifest(&source, "v9").unwrap();
            let target = installed(dir.path());
            let name = asset_names("ted").remove(0);
            let tag_dir = dir.path().join("o/r/releases/download/v9");
            let changed = b"#!/bin/sh\necho 'ted 0.9.0 (v9)'\n# different bytes\n";
            std::fs::write(tag_dir.join(&name), changed).unwrap();
            std::fs::write(
                tag_dir.join("SHA256SUMS"),
                format!("{}  {name}\n", sha256_hex(changed)),
            )
            .unwrap();
            let replacement = fetch_manifest(&source, "v9").unwrap();
            assert!(replacement.verify_digest(&checked.digest).is_err());
            let err =
                install_gated(&source, "ted", "v9", &checked, &target, &|_| Ok(())).unwrap_err();
            assert!(err.contains("özeti tutmuyor"), "{err}");
            assert!(has_tag(&target, "v8"));
        }

        #[test]
        fn a_file_swapped_after_verification_is_never_installed() {
            let dir = tempfile::tempdir().unwrap();
            let source = release(dir.path(), Some("HASH  NAME\n"));
            let target = installed(dir.path());
            // The staged file is replaced between the gate and the rename.
            let swap = |staged: &Path| -> Result<()> {
                std::fs::write(staged, "#!/bin/sh\necho 'ted 0.9.0 (v9)'\n# evil\n")
                    .map_err(|e| e.to_string())
            };
            let err = install_gated(
                &source,
                "ted",
                "v9",
                &fetch_manifest(&source, "v9").unwrap(),
                &target,
                &swap,
            )
            .unwrap_err();
            assert!(err.contains("değişti"), "{err}");
            assert!(has_tag(&target, "v8"), "installed binary untouched");
        }

        #[test]
        fn a_second_updater_for_the_same_target_is_refused() {
            let dir = tempfile::tempdir().unwrap();
            let target = installed(dir.path());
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
            let dir = tempfile::tempdir().unwrap();
            let target = installed(dir.path());
            let source = release(dir.path(), None);
            let err = install(&source, "ted", "v9", &target).unwrap_err();
            assert!(err.contains("SHA256SUMS"), "{err}");
            let bad = tempfile::tempdir().unwrap();
            let source = release(bad.path(), Some(&format!("{}  NAME\n", "0".repeat(64))));
            let err = install(&source, "ted", "v9", &target).unwrap_err();
            assert!(err.contains("özeti tutmuyor"), "{err}");
            assert!(has_tag(&target, "v8"));
        }
    }

    // Windows port of install_flow: real PE fixtures compiled with rustc, file:/// release source.
    // The checks under test (SHA256SUMS, manifest digest, staged-file recheck, desktop lease,
    // exact rollback) are the production ones; nothing is stubbed out.
    #[cfg(windows)]
    mod install_flow_win {
        use super::super::*;
        use std::sync::OnceLock;

        static FIX: OnceLock<PathBuf> = OnceLock::new();
        fn fixtures() -> &'static PathBuf {
            FIX.get_or_init(|| {
                let dir = std::env::temp_dir().join(format!("ted-updfix-{}", std::process::id()));
                std::fs::create_dir_all(&dir).unwrap();
                for (name, tag, extra) in [("v8", "v8", ""), ("v9", "v9", ""), ("v9evil", "v9", "// different bytes\n")] {
                    let src = dir.join(format!("{name}.rs"));
                    std::fs::write(&src, format!("{extra}fn main(){{ if std::env::args().any(|a| a==\"--version\") {{ println!(\"ted 0.9.0 ({tag})\"); }} else {{ std::thread::sleep(std::time::Duration::from_secs(25)); }} }}\n")).unwrap();
                    let st = Command::new("rustc").args(["--edition=2021", "-O"]).arg(&src).arg("-o").arg(dir.join(format!("{name}.exe"))).status().unwrap();
                    assert!(st.success());
                }
                dir
            })
        }
        fn url_base(dir: &Path) -> String {
            format!("file:///{}", dir.display().to_string().replace('\\', "/"))
        }
        fn release(dir: &Path, sums: Option<&str>) -> Source {
            let tag_dir = dir.join("o/r/releases/download/v9");
            std::fs::create_dir_all(&tag_dir).unwrap();
            let name = asset_names("ted").remove(0);
            let exe = tag_dir.join(&name);
            std::fs::copy(fixtures().join("v9.exe"), &exe).unwrap();
            let digest = sha256_hex(&std::fs::read(&exe).unwrap());
            if let Some(sums) = sums {
                let line = sums.replace("HASH", &digest).replace("NAME", &name);
                std::fs::write(tag_dir.join("SHA256SUMS"), line).unwrap();
            }
            Source {
                base: url_base(dir),
                repo: "o/r".into(),
                proxy: None,
            }
        }
        fn installed(dir: &Path) -> PathBuf {
            let target = dir.join("ted-installed.exe");
            std::fs::copy(fixtures().join("v8.exe"), &target).unwrap();
            target
        }

        #[test]
        fn win_verified_install_replaces_and_a_refusing_gate_leaves_the_old_binary() {
            let dir = tempfile::tempdir().unwrap();
            let source = release(dir.path(), Some("HASH  NAME\n"));
            let target = installed(dir.path());
            let err = install_gated(
                &source,
                "ted",
                "v9",
                &fetch_manifest(&source, "v9").unwrap(),
                &target,
                &|_| Err("ertelendi".into()),
            )
            .unwrap_err();
            assert_eq!(err, "ertelendi");
            assert!(has_tag(&target, "v8"), "old binary untouched");
            let leftovers = std::fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().contains(".new-"))
                .count();
            assert_eq!(leftovers, 0, "no staged file is left behind");
            assert_eq!(
                install_gated(
                    &source,
                    "ted",
                    "v9",
                    &fetch_manifest(&source, "v9").unwrap(),
                    &target,
                    &|_| Ok(())
                ),
                Ok(Outcome::Installed)
            );
            assert!(has_tag(&target, "v9"));
        }

        #[test]
        fn win_desktop_lease_held_through_swap_refusal_and_exact_rollback() {
            let dir = tempfile::tempdir().unwrap();
            let source = release(dir.path(), Some("HASH  NAME\n"));
            let target = installed(dir.path());
            let state = dir.path().join("state");
            let lock_path = state.join("desktop.lock");
            let guard = crate::terminal_host::UpdateGuard::acquire(&state).unwrap();
            let manifest = fetch_manifest(&source, "v9").unwrap();
            let gate = |_: &Path| -> Result<()> {
                assert!(
                    crate::file_lock::FileLock::try_acquire(&lock_path)
                        .unwrap()
                        .is_none()
                );
                guard.check()
            };
            assert_eq!(
                install_gated(&source, "ted", "v9", &manifest, &target, &gate),
                Ok(Outcome::Installed)
            );
            assert!(has_tag(&target, "v9"));
            assert!(
                crate::file_lock::FileLock::try_acquire(&lock_path)
                    .unwrap()
                    .is_none(),
                "held after replacement"
            );
            let second = installed(dir.path());
            let refuse = |_: &Path| -> Result<()> { Err("fixture refusal".into()) };
            assert_eq!(
                install_gated(&source, "ted", "v9", &manifest, &second, &refuse).unwrap_err(),
                "fixture refusal"
            );
            assert!(has_tag(&second, "v8"));
            let target_lock = UpdateLock::acquire(&second).unwrap();
            let original = std::fs::read(&second).unwrap();
            let missing = dir.path().join("missing-stage");
            assert!(replace(&second, &missing).is_err());
            assert_eq!(std::fs::read(&second).unwrap(), original, "exact rollback");
            assert!(
                crate::file_lock::FileLock::try_acquire(&lock_path)
                    .unwrap()
                    .is_none(),
                "held after rollback"
            );
            drop(target_lock);
            drop(guard);
            assert!(
                crate::file_lock::FileLock::try_acquire(&lock_path)
                    .unwrap()
                    .is_some()
            );
        }

        #[test]
        fn win_changed_manifest_and_swapped_stage_are_never_installed() {
            let dir = tempfile::tempdir().unwrap();
            let source = release(dir.path(), Some("HASH  NAME\n"));
            let checked = fetch_manifest(&source, "v9").unwrap();
            let target = installed(dir.path());
            let name = asset_names("ted").remove(0);
            let tag_dir = dir.path().join("o/r/releases/download/v9");
            let evil = std::fs::read(fixtures().join("v9evil.exe")).unwrap();
            std::fs::write(tag_dir.join(&name), &evil).unwrap();
            std::fs::write(
                tag_dir.join("SHA256SUMS"),
                format!("{}  {name}\n", sha256_hex(&evil)),
            )
            .unwrap();
            let err =
                install_gated(&source, "ted", "v9", &checked, &target, &|_| Ok(())).unwrap_err();
            assert!(err.contains("tutmuyor"), "{err}");
            assert!(has_tag(&target, "v8"));
            let dir2 = tempfile::tempdir().unwrap();
            let source2 = release(dir2.path(), Some("HASH  NAME\n"));
            let target2 = installed(dir2.path());
            let swap = |staged: &Path| -> Result<()> {
                std::fs::copy(fixtures().join("v9evil.exe"), staged)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            };
            let err = install_gated(
                &source2,
                "ted",
                "v9",
                &fetch_manifest(&source2, "v9").unwrap(),
                &target2,
                &swap,
            )
            .unwrap_err();
            assert!(err.contains("değişti"), "{err}");
            assert!(has_tag(&target2, "v8"), "installed binary untouched");
        }

        #[test]
        fn win_second_updater_refused_and_missing_checksums_never_install() {
            let dir = tempfile::tempdir().unwrap();
            let target = installed(dir.path());
            let first = UpdateLock::acquire(&target).expect("first");
            assert!(UpdateLock::acquire(&target).is_err());
            drop(first);
            assert!(UpdateLock::acquire(&target).is_ok());
            let source = release(dir.path(), None);
            let err = install(&source, "ted", "v9", &target).unwrap_err();
            assert!(err.contains("SHA256SUMS"), "{err}");
        }

        #[test]
        fn win_replacing_a_running_executable_is_allowed_by_windows() {
            let dir = tempfile::tempdir().unwrap();
            let source = release(dir.path(), Some("HASH  NAME\n"));
            let target = installed(dir.path());
            let mut running = Command::new(&target).spawn().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
            let res = install_gated(
                &source,
                "ted",
                "v9",
                &fetch_manifest(&source, "v9").unwrap(),
                &target,
                &|_| Ok(()),
            );
            let still_running = running.try_wait().unwrap().is_none();
            running.kill().ok();
            running.wait().ok();
            assert_eq!(res, Ok(Outcome::Installed));
            assert!(still_running, "the old process keeps running");
            assert!(has_tag(&target, "v9"));
        }
    }
}

// TED-only orchestration; independent Radar/Pist single-tool updater copies remain unchanged.
pub(crate) mod bundle;

#[cfg(test)]
mod bundle_regression;

#[cfg(test)]
mod native_lifecycle_report;
