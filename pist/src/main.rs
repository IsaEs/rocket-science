mod app;

fn main() -> std::process::ExitCode {
    pist::cli_main(app::run)
}
