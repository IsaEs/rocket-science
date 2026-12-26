//! Bounded, read-only native status model. It contains display fields only:
//! never daemon URL/token, command args, Output details, Jira/PR data or errors.
use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct StatusSnapshot {
    pub connected: bool,
    /// OutputLog action names are static, secret-free labels, capped to 8.
    pub active: Vec<&'static str>,
    pub pending_approvals: Option<u64>,
    pub scheduler_error: bool,
    pub auto_send: bool,
    pub run_at: String,
    pub backend: &'static str,
    pub version: String,
}
