//! Constructors for noninteractive child processes.
//!
//! With a Windows desktop parent that has detached its own console, launching
//! a console executable normally allocates a new visible console for the
//! child. Redirecting stdout/stderr alone does not prevent that.
//!
//! DETACHED_PROCESS prevents console association on Windows while preserving
//! explicitly redirected stdio pipes and exit status. CREATE_NO_WINDOW alone
//! can leave a hidden console associated with the process on some hosts.
//! Explicit interactive agent launches must use the normal Command constructor.

use std::ffi::OsStr;

#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(DETACHED_PROCESS);
    }
    command
}

pub fn async_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    tokio::process::Command::from(command(program))
}

/// For tools that start console children of their own, such as the Git for
/// Windows launcher that runs the real git. A detached parent has no console,
/// so those grandchildren would each get a visible one. A hidden console that
/// the children inherit keeps them invisible. Use `command` for leaf tools.
pub fn tool_command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub fn async_tool_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    tokio::process::Command::from(tool_command(program))
}

/// Opens a folder in the system file manager without waiting for it.
///
/// Every standard handle is closed explicitly: a desktop started without a
/// console (shortcut, autostart) has no valid handles to inherit, and Windows
/// then refuses the spawn with "os error 50" (ERROR_NOT_SUPPORTED). On Windows
/// the system Explorer is named by its full path so a `PATH` lookup cannot pick
/// another program. Explorer reports exit code 1 even when it worked, so only a
/// failure to start is an error.
pub fn open_in_file_manager(folder: &std::path::Path) -> std::io::Result<()> {
    use std::process::Stdio;
    #[cfg(windows)]
    let mut command = {
        let system = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        command(system.join("explorer.exe"))
    };
    #[cfg(target_os = "macos")]
    let mut command = command("/usr/bin/open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = command("xdg-open");
    command
        .arg(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}
