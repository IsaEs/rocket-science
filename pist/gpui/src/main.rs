//! pist GPUI penceresi. Komut satÄ±rÄ± ve MCP, Tauri sÃ¼rÃ¼mÃ¼yle aynÄ± Ã§ekirdekten (`pist` kÃ¼tÃ¼phanesi) gelir.
mod data;
mod dialogs;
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
