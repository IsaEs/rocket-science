//! pist GPUI penceresi. Komut satırı ve MCP, Tauri sürümüyle aynı çekirdekten (`pist` kütüphanesi) gelir.
mod ui;

fn main() -> std::process::ExitCode {
    pist::cli_main(ui::run)
}
