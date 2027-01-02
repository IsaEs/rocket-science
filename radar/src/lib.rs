//! Opt-in, private-workspace configured Jira reader. No CLI/MCP command
//! dispatch or generic transport/credential API is exported.
#![cfg(feature = "configured-read")]

// These exact shared-source modules retain CLI-only operations for the
// binary target. Do not export them merely to suppress library dead-code
// warnings; the binary still lints the same source without this allowance.
#[allow(dead_code, reason = "shared source also used by Radar executable")]
mod cache;
#[allow(dead_code, reason = "shared source also used by Radar executable")]
mod client;
#[allow(dead_code, reason = "shared source also used by Radar executable")]
mod config;
mod configured_read;
#[allow(dead_code, reason = "legacy read methods are used by Radar executable")]
#[path = "tools/jira/read.rs"]
mod jira_read;
mod path_segment;
mod read_control;

pub use configured_read::{
    prepare_jira_read, ConfiguredReadError, ConfiguredReadSession, JiraReadOperation,
    PreparedJiraRead, ReadFailure, ReadLimits, MAX_READ_BYTES,
};

pub use read_control::ReadControl;
