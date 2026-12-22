fn main() {
    // Tauri must run on the actual main thread. Reserve adequate stack
    // space for the Windows native entry point as well as the CLI workers.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bin=ted=/STACK:16777216");
    }
    tauri_build::build()
}
