//! Typed command-line adapter for the existing workspace cockpit contract.
//! No raw HTTP dispatch, arbitrary shell, native process launch, or new domain
//! permissions. New request variants remain denied until deliberately audited.
use anyhow::{Context, Result, bail, ensure};
use std::{io::Read, path::Path};
use ted::workspace::Request;

const MAX_REQUEST_BYTES: u64 = 64 * 1024;

pub fn request(path: &Path, yes: bool) -> Result<Request> {
    let mut bytes = Vec::new();
    if path == Path::new("-") {
        std::io::stdin()
            .lock()
            .take(MAX_REQUEST_BYTES + 1)
            .read_to_end(&mut bytes)?;
    } else {
        ensure!(
            std::fs::symlink_metadata(path)?.file_type().is_file(),
            "Workspace request must be a regular UTF-8 JSON file"
        );
        std::fs::File::open(path)
            .with_context(|| format!("Cannot open {}", path.display()))?
            .take(MAX_REQUEST_BYTES + 1)
            .read_to_end(&mut bytes)?;
    }
    ensure!(
        bytes.len() as u64 <= MAX_REQUEST_BYTES,
        "Workspace request exceeds 64 KiB"
    );
    let req: Request = serde_json::from_slice(&bytes).context("Invalid workspace request")?;

    // Local edits use --yes in addition to any field-level confirmation required
    // by the shared domain. The CLI never synthesizes confirmed=true.
    let write = match &req {
        Request::Overview
        | Request::LiveVersions
        | Request::Issues
        | Request::Morning
        | Request::WorkGet { .. }
        | Request::ProjectMemory { .. }
        | Request::WorkContext { .. }
        | Request::HandoffPreview { .. }
        | Request::ResumeInfo { .. } => false,
        Request::FocusAdd { .. }
        | Request::FocusRemove { .. }
        | Request::SessionAttach { .. }
        | Request::SessionPrepare { .. }
        | Request::SessionRetry { .. }
        | Request::CopilotAttach { .. }
        | Request::HandoffCreate { .. }
        | Request::HandoffRetry { .. }
        | Request::SessionCheckpoint { .. }
        | Request::SessionEnd { .. }
        | Request::Note { .. }
        | Request::PackageAdd { .. }
        | Request::PackageSet { .. } => true,
        _ => bail!(
            "This workspace CLI does not launch native sessions or change analysis; use the dedicated approved workflow"
        ),
    };
    if write && !yes {
        bail!("Review the exact local change and provide --yes");
    }
    Ok(req)
}
