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
