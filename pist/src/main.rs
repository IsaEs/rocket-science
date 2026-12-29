mod app;

/// Bu exe'nin pencere arayüzünü kanıtlar: `findstr PIST_UI_BACKEND= pist.exe` (CLI çıktısı değişmez).
#[used]
static PIST_UI_BACKEND: &str = "PIST_UI_BACKEND=tauri";

fn main() -> std::process::ExitCode {
    std::hint::black_box(PIST_UI_BACKEND);
    pist::cli_main(app::run)
}
