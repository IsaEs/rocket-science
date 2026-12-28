//! Windowless starter for the TED desktop.
//!
//! `ted.exe` is a console program, so Windows creates a console window for it
//! on a double click before any of its code runs. This starter is built for
//! the Windows GUI subsystem, so it never gets one. It starts the `ted.exe`
//! next to it detached (no console is created for the child either) and exits.
//! The CLI is untouched; only the desktop entry point changes.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::{path::PathBuf, process::Command};

fn version_line() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match option_env!("RELEASE_TAG").filter(|tag| !tag.trim().is_empty()) {
        Some(tag) => format!("ted-desktop {version} ({tag})"),
        None => format!("ted-desktop {version}"),
    }
}

fn sibling() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().ok_or(std::io::ErrorKind::NotFound)?;
    let ted = dir.join(format!("ted{}", std::env::consts::EXE_SUFFIX));
    if ted.is_file() {
        Ok(ted)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{} was not found next to ted-desktop", ted.display()),
        ))
    }
}

#[cfg(windows)]
fn report(message: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            hwnd: *mut std::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            kind: u32,
        ) -> i32;
    }
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain(Some(0)).collect() };
    let (text, caption) = (wide(message), wide("TED"));
    // Valid NUL-terminated buffers; MB_OK | MB_ICONERROR.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), 0x10) };
}

#[cfg(not(windows))]
fn report(message: &str) {
    eprintln!("{message}");
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--version" {
        // The updater reads this through a pipe, so it works without a console.
        println!("{}", version_line());
        return;
    }
    let ted = match sibling() {
        Ok(ted) => ted,
        Err(error) => {
            report(&error.to_string());
            std::process::exit(1);
        }
    };
    let mut command = Command::new(ted);
    command.arg("desktop").args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP: no console for the child.
        command.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    if let Err(error) = command.spawn() {
        report(&format!("Cannot start TED: {error}"));
        std::process::exit(1);
    }
}
