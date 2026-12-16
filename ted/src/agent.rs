use anyhow::{Context, Result, bail};
use std::{path::Path, process::Command};

#[derive(Clone, Copy, Debug)]
pub enum Provider {
    Copilot,
    Claude,
}

impl Provider {
    pub fn executable(self) -> &'static str {
        match self {
            Self::Copilot => "copilot",
            Self::Claude => "claude",
        }
    }
}

/// Hand control to the provider's own interactive terminal session.
pub fn start(
    provider: Provider,
    executable: &Path,
    cwd: &Path,
    model: Option<&str>,
    agent: Option<&str>,
) -> Result<()> {
    if executable.as_os_str().is_empty() {
        bail!("Agent executable must not be empty");
    }
    for (name, value) in [("model", model), ("agent", agent)] {
        if value.is_some_and(|s| s.is_empty() || s.starts_with('-') || s.contains('\0')) {
            bail!("Invalid {name}");
        }
    }
    let mut command = Command::new(executable);
    command.current_dir(cwd);
    match provider {
        Provider::Copilot => {
            command.env_remove("COPILOT_ALLOW_ALL");
        }
        Provider::Claude => {
            command.args(["--permission-mode", "manual"]);
        }
    }
    if let Some(model) = model {
        command.args(["--model", model]);
    }
    if let Some(agent) = agent {
        command.args(["--agent", agent]);
    }
    let status = command
        .status()
        .with_context(|| format!("Cannot start agent executable {}", executable.display()))?;
    if !status.success() {
        bail!("Agent exited with {status}");
    }
    Ok(())
}
