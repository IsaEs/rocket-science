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

fn main() -> std::process::ExitCode {
    std::hint::black_box(PIST_UI_BACKEND);
    pist::cli_main(ui::run)
}
