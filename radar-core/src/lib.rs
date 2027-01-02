//! Shared, transport-independent Radar domain logic.
//!
//! This crate owns Jira read descriptors and search pagination. Callers own credentials,
//! configuration, the HTTP client, caching, diagnostics, and cancellation.
//! No process-global environment or filesystem state is used by this crate.

pub mod budget;
pub mod jira;
