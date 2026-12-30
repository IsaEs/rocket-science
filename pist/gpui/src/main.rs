//! pist GPUI penceresi. Komut satırı ve MCP, Tauri sürümüyle aynı çekirdekten (`pist` kütüphanesi) gelir.
mod data;
mod dialogs;
mod instance;
mod settings;
mod text_area;
mod text_input;
mod theme;
mod ui;
mod vm;

/// Bu exe'nin pencere arayüzünü kanıtlar: `findstr PIST_UI_BACKEND= pist.exe` (CLI çıktısı değişmez).
#[used]
static PIST_UI_BACKEND: &str = "PIST_UI_BACKEND=gpui";

/// Derleme kanalı işareti: `findstr PIST_CHANNEL= pist.exe`.
#[used]
#[cfg(feature = "beta")]
static PIST_CHANNEL: &str = "PIST_CHANNEL=beta";
#[used]
#[cfg(not(feature = "beta"))]
static PIST_CHANNEL: &str = "PIST_CHANNEL=release";

/// Beta: kendi ev klasörünü kullanır, böylece mevcut (Tauri) Pist'in ayar ve durum dosyalarına
/// ve komut sunucusuna karışmaz. Önce hedefler çözülüp normal Pist yollarıyla karşılaştırılır;
/// doğrulanamazsa ya da aynıysa hiçbir şey oluşturulmadan, kopyalanmadan ya da yazılmadan durur.
#[cfg(feature = "beta")]
fn use_beta_home() -> Result<(), String> {
    use std::path::PathBuf;
    let user = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .ok_or("ev klasörü bulunamadı; beta çalışacağı klasörü doğrulayamıyor")?;
    let explicit_home = std::env::var_os("PIST_HOME").map(PathBuf::from);
    let home = explicit_home
        .clone()
        .unwrap_or_else(|| user.join(".pist-gpui-beta"));
    let explicit_live = std::env::var_os("LIVE_VERSIONS_FILE").map(PathBuf::from);
    let live = explicit_live
        .clone()
        .unwrap_or_else(|| home.join(".live-versions.toml"));

    // 1) Doğrula (yazmadan).
    let real_home = resolve(&user.join(".pist"))?;
    let real_live = resolve(&user.join(".live-versions.toml"))?;
    if resolve(&home)? == real_home {
        return Err(
            "beta normal Pist klasörünü (.pist) kullanamaz; başka bir PIST_HOME verin".into(),
        );
    }
    if resolve(&live)? == real_live {
        return Err("beta ortak canlı sürüm dosyasını (.live-versions.toml) kullanamaz; başka bir LIVE_VERSIONS_FILE verin".into());
    }

    // 2) Doğrulandı: şimdi oluştur ve kopyala.
    std::fs::create_dir_all(&home).map_err(|e| {
        format!("beta klasörü oluşturulamadı ({e}); normal Pist klasörüne dönülmedi")
    })?;
    if explicit_home.is_none() {
        // Yalnız ayar dosyası ve ortak canlı sürüm dosyası kopyalanır (okunur, onlara yazılmaz).
        copy_if_absent(
            &user.join(".pist").join("pist.toml"),
            &home.join("pist.toml"),
        );
        if explicit_live.is_none() {
            copy_if_absent(&user.join(".live-versions.toml"), &live);
        }
    }
    // SAFETY: tek iş parçacıklı başlangıç; başka iş parçacığı henüz ortamı okumuyor.
    unsafe {
        if explicit_home.is_none() {
            std::env::set_var("PIST_HOME", &home);
        }
        if explicit_live.is_none() {
            std::env::set_var("LIVE_VERSIONS_FILE", &live);
        }
    }
    Ok(())
}

#[cfg(feature = "beta")]
fn copy_if_absent(from: &std::path::Path, to: &std::path::Path) {
    if from.is_file() && !to.exists() {
        let _ = std::fs::copy(from, to);
    }
}

/// Yolu çözülmüş (birleşme noktası ve sembolik bağlar dahil) hâliyle verir; yol yoksa var olan en
/// derin üst klasörü çözüp kalanı ekler. Var olan bir yol çözülemezse hata döner.
#[cfg(feature = "beta")]
fn resolve(path: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        match at.canonicalize() {
            Ok(real) => {
                return Ok(rest.iter().rev().fold(real, |acc, part| acc.join(part)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let (Some(parent), Some(name)) = (at.parent(), at.file_name()) else {
                    return Err(format!("{} çözülemedi", path.display()));
                };
                rest.push(name.to_owned());
                at = parent;
            }
            Err(e) => return Err(format!("{} çözülemedi: {e}", path.display())),
        }
    }
}

fn main() -> std::process::ExitCode {
    std::hint::black_box(PIST_UI_BACKEND);
    std::hint::black_box(PIST_CHANNEL);
    // Sürüm derlemesi normal Pist ile aynı ev klasörünü, ayar dosyasını ve canlı sürüm dosyasını
    // kullanır (eski Pist'e dönüşte aynı dosyalar okunur) ve `pist update` çalışır. Yalnız beta ayrılır.
    #[cfg(feature = "beta")]
    {
        if let Err(e) = use_beta_home() {
            eprintln!("pist: {e}");
            return std::process::ExitCode::FAILURE;
        }
        pist::block_update(
            "bu beta sürümde `pist update` kapalı: normal sürümle değiştirmez. Betadan çıkmak için normal pist.exe'yi kullanın.",
        );
    }
    pist::cli_main(ui::run)
}
