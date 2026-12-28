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
//!   kullanır, `HTTPS_PROXY`'ye uyar). Yayında `SHA256SUMS` varsa özet doğrulanır.
//! - Değiştirme: çalışan dosya `<ad>.old` olarak yeniden adlandırılır (Windows buna izin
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
    let output = curl(source)
        .args([
            "-sSLI",
            "-o",
            NULL_DEVICE,
            "-w",
            "%{http_code} %{url_effective}",
        ])
        .arg(source.url("latest"))
        .output()
        .map_err(curl_missing)?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (code, url) = text.trim().split_once(' ').unwrap_or(("", ""));
    if !output.status.success() || code != "200" {
        return Err(format!(
            "{} okunamadı (HTTP {code}): {}",
            source.url("latest"),
            String::from_utf8_lossy(&output.stderr).trim()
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
pub fn install(source: &Source, tool: &str, tag: &str, target: &Path) -> Result<Outcome> {
    install_gated(source, tool, tag, target, &|_| Ok(()))
}

/// Like `install`, but `gate` sees the downloaded, checksum- and version-verified
/// file and can refuse the replacement (the staged file is then removed and the
/// installed one is untouched).
pub fn install_gated(
    source: &Source,
    tool: &str,
    tag: &str,
    target: &Path,
    gate: &dyn Fn(&Path) -> Result<()>,
) -> Result<Outcome> {
    if has_tag(target, tag) {
        return Ok(Outcome::AlreadyCurrent);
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
    let result = download_verified(source, tool, tag, &staged).and_then(|digest| {
        let text = version_output_settled(&staged)
            .ok_or_else(|| format!("indirilen {tool} çalıştırılamadı"))?;
        if !text.starts_with(&format!("{tool} ")) || !text.contains(&format!("({tag})")) {
            return Err(format!(
                "indirilen dosya beklenen sürüm değil: '{}'",
                text.trim()
            ));
        }
        gate(&staged)?;
        // The file that was run and gated must still be exactly the verified bytes.
        let on_disk = std::fs::read(&staged).map_err(|e| format!("{}: {e}", staged.display()))?;
        if sha256_hex(&on_disk) != digest {
            return Err("hazırlanan dosya doğrulandıktan sonra değişti; kurulmadı".into());
        }
        replace(target, &staged)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    result.map(|()| Outcome::Installed)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Downloads into memory, verifies the digest of exactly those bytes, then writes
/// them to `staged` (created exclusively). Returns the verified digest.
fn download_verified(source: &Source, tool: &str, tag: &str, staged: &Path) -> Result<String> {
    let mut last_error = String::new();
    for name in asset_names(tool) {
        let url = source.url(&format!("download/{tag}/{name}"));
        let output = curl(source)
            .args(["-fsSL", "--retry", "2"])
            .arg(&url)
            .output()
            .map_err(curl_missing)?;
        if !output.status.success() {
            last_error = format!("{url}: {}", String::from_utf8_lossy(&output.stderr).trim());
            continue;
        }
        let digest = verify_checksum(source, tag, &name, &output.stdout)?;
        write_new(staged, &output.stdout)?;
        copy_permissions(staged);
        return Ok(digest);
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
    let output = curl(source)
        .args(["-fsSL"])
        .arg(source.url(&format!("download/{tag}/SHA256SUMS")))
        .output()
        .map_err(curl_missing)?;
    // Fail closed: a release without its checksum list is not installed.
    if !output.status.success() {
        return Err(format!(
            "{tag} yayınında SHA256SUMS okunamadı; özet doğrulanamadığı için kurulmadı"
        ));
    }
    let sums = String::from_utf8_lossy(&output.stdout);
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

/// Çalışan dosyayı kenara alıp yenisini yerine koyar; hata olursa eskisini geri koyar.
fn replace(target: &Path, staged: &Path) -> Result<()> {
    let old = old_path(target);
    if target.exists() {
        std::fs::rename(target, &old)
            .map_err(|e| format!("{} kenara alınamadı: {e}", target.display()))?;
    }
    if let Err(error) = std::fs::rename(staged, target) {
        let _ = std::fs::rename(&old, target);
        return Err(format!("{} yerine konamadı: {error}", target.display()));
    }
    Ok(())
}

/// `<ad>.old`; o da hâlâ çalışan bir eski süreçte kilitliyse zaman damgalı bir ad.
fn old_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let old = target.with_file_name(format!("{name}.old"));
    if !old.exists() || std::fs::remove_file(&old).is_ok() {
        return old;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    target.with_file_name(format!("{name}.old-{stamp}"))
}

/// Önceki güncellemelerden kalan `<ad>.old*` ve yarım kalmış `<ad>.new*` hazırlık
/// dosyalarını siler (kilitli olanlar kalır).
pub fn cleanup(target: &Path) {
    let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else {
        return;
    };
    let base = name.to_string_lossy().into_owned();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if is_own_leftover(&base, &file) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Only names TED itself creates: `<ad>.old`, `<ad>.old-<damga>`, `<ad>.new`,
/// `<ad>.new-<16 hex>`. Anything else next to the executable is left alone.
fn is_own_leftover(base: &str, file: &str) -> bool {
    let Some(rest) = file.strip_prefix(base) else {
        return false;
    };
    match rest {
        ".old" | ".new" => true,
        _ => {
            if let Some(stamp) = rest.strip_prefix(".old-") {
                !stamp.is_empty() && stamp.bytes().all(|b| b.is_ascii_digit())
            } else if let Some(hex) = rest.strip_prefix(".new-") {
                hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit())
            } else {
                false
            }
        }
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

fn version_output(exe: &Path) -> Option<String> {
    let output = hidden(Command::new(exe))
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn curl(source: &Source) -> Command {
    let mut command = hidden(Command::new("curl"));
    command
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
    fn replace_swaps_and_cleanup_removes_old() {
        let dir = std::env::temp_dir().join(format!("selfupdate-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let target = dir.join("tool");
        let staged = dir.join("tool.new");
        std::fs::write(&target, "old").expect("write");
        std::fs::write(&staged, "new").expect("write");
        replace(&target, &staged).expect("replace");
        assert_eq!(std::fs::read_to_string(&target).expect("read"), "new");
        assert_eq!(
            std::fs::read_to_string(dir.join("tool.old")).expect("read"),
            "old"
        );
        assert!(!staged.exists());
        std::fs::write(dir.join("tool.new-0123456789abcdef"), "half").expect("write");
        cleanup(&target);
        assert!(!dir.join("tool.old").exists());
        assert!(!dir.join("tool.new-0123456789abcdef").exists());
        std::fs::write(dir.join("tool.new-notes.txt"), "keep").expect("write");
        std::fs::write(dir.join("tool.newer"), "keep").expect("write");
        cleanup(&dir.join("tool"));
        assert!(dir.join("tool.new-notes.txt").exists());
        assert!(dir.join("tool.newer").exists());
        assert!(target.exists());
        let _ = std::fs::remove_dir_all(&dir);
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
            let err = install_gated(&source, "ted", "v9", &target, &|_| Err("ertelendi".into()))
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
                install_gated(&source, "ted", "v9", &target, &|_| Ok(())),
                Ok(Outcome::Installed)
            );
            assert!(has_tag(&target, "v9"));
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
            let err = install_gated(&source, "ted", "v9", &target, &swap).unwrap_err();
            assert!(err.contains("değişti"), "{err}");
            assert!(has_tag(&target, "v8"), "installed binary untouched");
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
}
