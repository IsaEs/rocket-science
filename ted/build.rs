fn main() {
    // Tauri must run on the actual main thread. Reserve adequate stack
    // space for the Windows native entry point as well as the CLI workers.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bin=ted=/STACK:16777216");
    }
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "update_editor_exit_native",
            "terminal_snapshot",
            "terminal_start",
            "terminal_read",
            "terminal_history",
            "terminal_resume",
            "terminal_write",
            "terminal_resize",
            "terminal_close",
            "terminal_dock",
            "voice_status",
            "voice_install",
            "voice_install_cancel",
            "voice_remove",
            "voice_begin",
            "voice_push",
            "voice_stop",
            "voice_cancel",
            "voice_improve",
            "voice_commit",
            "analysis_approve_native",
            "prompt_review_native",
            "prompt_improve_native",
            "voice_ui_target_native",
            "voice_ui_interpret_native",
            "voice_ui_status",
            "voice_ui_begin",
            "voice_ui_push",
            "voice_ui_stop",
            "voice_ui_cancel",
            "worklog_record_evidence_native",
            "analysis_approve_content_native",
        ]),
    ))
    .expect("TED desktop build metadata");
}
