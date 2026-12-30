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

/// Beta: kendi ev klasörünü kullanır, böylece mevcut (Tauri) Pist'in ayar ve durum dosyalarına
/// ve komut sunucusuna karışmaz. `PIST_HOME` verilmişse ona dokunulmaz.
fn use_beta_home() {
    let explicit_home = std::env::var_os("PIST_HOME").map(std::path::PathBuf::from);
    if let Some(home) = &explicit_home {
        isolate_live_versions(home, None);
        return;
    }
    let Some(user) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(std::path::PathBuf::from)
    else {
        return;
    };
    let beta = user.join(".pist-gpui-beta");
    if std::fs::create_dir_all(&beta).is_ok() {
        // Yalnız ayar dosyası kopyalanır (durum, kilit ve komut dosyaları değil); hedef varsa dokunulmaz.
        let from = user.join(".pist").join("pist.toml");
        let to = beta.join("pist.toml");
        if from.is_file() && !to.exists() {
            let _ = std::fs::copy(from, to);
        }
        isolate_live_versions(&beta, Some(&user.join(".live-versions.toml")));
        // SAFETY: tek iş parçacıklı başlangıç; başka iş parçacığı henüz ortamı okumuyor.
        unsafe { std::env::set_var("PIST_HOME", beta) };
    }
}

/// Canlı sürüm dosyası TED, Radar ve Pist arasında ortaktır; beta onu değiştirmesin diye
/// `LIVE_VERSIONS_FILE` verilmemişse betanın kendi klasöründeki bir dosyayı kullanır (varsa ortak
/// dosyanın bir kopyasıyla başlar; ortak dosyaya yazılmaz).
fn isolate_live_versions(home: &std::path::Path, seed: Option<&std::path::Path>) {
    if std::env::var_os("LIVE_VERSIONS_FILE").is_some() {
        return;
    }
    let _ = std::fs::create_dir_all(home);
    let own = home.join(".live-versions.toml");
    if let Some(seed) = seed
        && seed.is_file()
        && !own.exists()
    {
        let _ = std::fs::copy(seed, &own);
    }
    // SAFETY: tek iş parçacıklı başlangıç.
    unsafe { std::env::set_var("LIVE_VERSIONS_FILE", own) };
}

fn main() -> std::process::ExitCode {
    std::hint::black_box(PIST_UI_BACKEND);
    use_beta_home();
    pist::cli_main(ui::run)
}
