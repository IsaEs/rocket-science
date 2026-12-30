//! Explicit, instantaneous observation of TED's own HTTP/daemon process.
//! This cannot select another PID, enumerate children, launch a workload, or
//! collect user content. The browser owns the short sampling run; there is
//! no server-side polling, retention, or benchmark job.
use crate::agent_live::{Probe, probe};
use crate::agent_resource::{Sample, sample};
use axum::Json;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use std::time::Instant;

static ORIGIN: OnceLock<Instant> = OnceLock::new();

#[derive(Debug, Serialize)]
pub(crate) struct OwnProcessSample {
    schema_version: u32,
    scope: &'static str,
    instance: Option<String>,
    elapsed_ms: Option<u64>,
    resources: Sample,
}

fn observe() -> OwnProcessSample {
    let origin = ORIGIN.get_or_init(Instant::now);
    let pid = std::process::id();
    let (instance, resources) = match probe(pid) {
        Probe::Present(token) => {
            let resources = sample(pid, token);
            // The client needs only equality across samples. Do not expose raw
            // PID/creation token; a new daemon process must not be compared.
            let instance = (resources.observed_at.is_some()).then(|| {
                let mut hash = Sha256::new();
                hash.update(pid.to_le_bytes());
                hash.update(token.to_le_bytes());
                format!("{:x}", hash.finalize())
            });
            (instance, resources)
        }
        _ => (None, Sample::unavailable("self_identity_unavailable")),
    };
    OwnProcessSample {
        schema_version: 1,
        scope: "ted_daemon_process_only",
        instance,
        elapsed_ms: u64::try_from(origin.elapsed().as_millis()).ok(),
        resources,
    }
}

pub(crate) async fn current_sample() -> Json<OwnProcessSample> {
    Json(observe())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observations_are_self_scoped_and_monotonic_without_pid_disclosure() {
        let first = observe();
        let second = observe();
        assert_eq!(first.schema_version, 1);
        assert_eq!(first.scope, "ted_daemon_process_only");
        assert!(second.elapsed_ms.unwrap() >= first.elapsed_ms.unwrap());
        if let (Some(a), Some(b)) = (&first.instance, &second.instance) {
            assert_eq!(a, b);
            assert_eq!(a.len(), 64);
        }
        let json = serde_json::to_value(second).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 5);
        assert!(json.get("pid").is_none());
        assert!(json.get("process_token").is_none());
        assert!(json.get("children").is_none());
        assert_eq!(json["resources"].as_object().unwrap().len(), 4);
    }
}
