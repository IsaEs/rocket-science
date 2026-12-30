//! Windows'ta pist.exe'ye simgeyi gömer (Tauri sürümüyle aynı `pist/icons/icon.ico`).
fn main() {
    println!("cargo:rerun-if-changed=../icons/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("../icons/icon.ico");
    let icon = icon.canonicalize().expect("pist/icons/icon.ico bulunamadı");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("out dir")).join("app.rc");
    // rc.exe için ters eğik çizgiler kaçırılır; \\?\ öneki kaldırılır.
    let path = icon
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/");
    std::fs::write(&out, format!("1 ICON \"{path}\"\n")).expect("rc yazılamadı");
    embed_resource::compile(&out, embed_resource::NONE)
        .manifest_required()
        .expect("simge gömülemedi");
}
