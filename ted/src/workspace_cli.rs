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

    // Local nondestructive preparation uses --yes in addition to any field-level confirmation required
    // by the shared domain. The CLI never synthesizes confirmed=true.
    let write = match &req {
        Request::Overview
        | Request::LiveVersions
        | Request::PackageLiveProof { .. }
        | Request::WorkflowReadiness { .. }
        | Request::Issues { .. }
        | Request::Morning
        | Request::WorkGet { .. }
        | Request::PistContext { .. }
        | Request::ReadModel { .. }
        | Request::AgentAuditTimeline { .. }
        | Request::TodayQueue { .. }
        | Request::AgentOverlap { .. }
        | Request::ProjectMemory { .. }
        | Request::WorkContext { .. }
        | Request::HandoffPreview { .. }
        | Request::ResumeInfo { .. } => false,
        Request::SessionPrepare { .. } => true,
        _ => bail!(
            "This workspace CLI permits reads and local session preparation only; other mutations require the dedicated approved workflow"
        ),
    };
    if write && !yes {
        bail!("Review the exact local change and provide --yes");
    }
    Ok(req)
}
