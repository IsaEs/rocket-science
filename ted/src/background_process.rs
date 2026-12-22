//! Constructors for noninteractive child processes.
//!
//! With a Windows desktop parent that has detached its own console, launching
//! a console executable normally allocates a new visible console for the
//! child. Redirecting stdout/stderr alone does not prevent that.
//!
//! CREATE_NO_WINDOW preserves pipes, exit status and CLI output while avoiding
//! a console allocation; it is ignored by GUI executables. Explicit interactive
//! agent launches must use the normal Command constructor instead.

use std::ffi::OsStr;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub fn async_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    tokio::process::Command::from(command(program))
}
