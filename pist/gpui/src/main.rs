//! pist GPUI penceresi. Komut satırı ve MCP, Tauri sürümüyle aynı çekirdekten (`pist` kütüphanesi) gelir.
mod data;
mod dialogs;
mod settings;
mod text_area;
mod text_input;
mod theme;
mod ui;
mod vm;

fn main() -> std::process::ExitCode {
    pist::cli_main(ui::run)
}
