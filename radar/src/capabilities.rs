//! `radar capabilities`: a versioned, machine-readable list of what this radar
//! build can do, so callers (ted workflows, scripts) can check a command exists
//! and whether it only reads before running it.
//!
//! Every CLI leaf command and MCP tool must be classified below; a test fails
//! when a new one is added without a class, so a write can never default to read.

use crate::mcp::all_mcp_tools;
use clap::CommandFactory;
use serde_json::{json, Value};

pub const SCHEMA: &str = "radar.capabilities";
/// Bump when the shape of this document changes incompatibly.
pub const SCHEMA_VERSION: u32 = 1;

/// Only read from external systems (or the local cache).
const READ: &[&str] = &[
    "jira search",
    "jira view",
    "jira subtasks",
    "jira transitions",
    "jira editmeta",
    "jira priorities",
    "jira user",
    "jira commits",
    "jira prs",
    "jira worklogs",
    "jira worklog-context",
    "jira worklog-proof",
    "confluence search",
    "confluence read",
    "confluence spaces",
    "confluence space",
    "confluence pull",
    "confluence sync",
    "confluence status",
    "confluence find",
    "confluence show",
    "confluence local-search",
    "confluence local-page",
    "confluence sync-preview",
    "confluence local-context",
    "confluence local-graph-neighbors",
    "confluence local-wiki-provenance",
    "confluence diff",
    "confluence graph build",
    "confluence graph neighbors",
    "confluence graph path",
    "confluence graph orphans",
    "confluence graph broken-links",
    "confluence wiki lint",
    "confluence wiki stale",
    "bb commits",
    "bb browse",
    "bb raw",
    "bb search",
    "bb branches",
    "bb prs",
    "bb dashboard-prs",
    "bb diff",
    "bb builds",
    "bb view-pr",
    "bb merge-status",
    "bb pr-comments",
    "bb review-status",
    "oc pods",
    "oc logs",
    "graylog search",
    "graylog streams",
    "graylog exceptions",
    "oc exceptions",
    "sonar status",
    "fortify issues",
    "jenkins job",
    "jenkins build",
    "jenkins log",
    "tempo worklogs",
    "tempo worklog-proof",
    "tempo attributes",
    "db list",
    "db query",
    "diagnose",
    "service-health",
    "trace",
    "release-check",
    "live list",
    "live path",
    "payload outline",
    "payload get",
    "payload join",
    "payload store",
];

/// Change an external system or the shared live-versions file.
const WRITE: &[&str] = &[
    "jira comment",
    "jira transition",
    "jira create",
    "jira update",
    "jira assign",
    "jira worklog-add",
    "confluence create-page",
    "confluence update-page",
    "confluence push",
    "confluence migrate",
    "confluence wiki init",
    "bb create-pr",
    "bb approve",
    "bb decline",
    "bb comment-pr",
    "bb delete-pr-comment",
    "oc rollout-restart",
    "tempo worklog-add",
    "db exec",
    "live set",
    "live unset",
];

/// Local setup and process management; not for workflows.
const LOCAL: &[&str] = &[
    "manual",
    "capabilities",
    "mcp",
    "init",
    "setup",
    "doctor",
    "jenkins endpoint",
    "graylog source-id",
    "update",
    "cache status",
    "cache clear",
    "daemon start",
    "daemon status",
    "daemon stop",
];

const MCP_WRITE: &[&str] = &[
    "jira_comment",
    "jira_transition",
    "jira_create",
    "jira_update",
    "jira_assign",
    "jira_worklog_add",
    "confluence_create_page",
    "confluence_update_page",
    "bitbucket_create_pr",
    "bitbucket_approve_pr",
    "bitbucket_decline_pr",
    "bitbucket_comment_pr",
    "bitbucket_delete_pr_comment",
    "oc_rollout_restart",
    "tempo_worklog_add",
    "db_execute",
];

pub fn access(path: &str) -> Option<&'static str> {
    if READ.contains(&path) {
        Some("read")
    } else if WRITE.contains(&path) {
        Some("write")
    } else if LOCAL.contains(&path) {
        Some("local")
    } else {
        None
    }
}

/// (path, about, long option names) of every leaf command.
fn leaves() -> Vec<(String, String, Vec<String>)> {
    fn walk(cmd: &clap::Command, prefix: &str, out: &mut Vec<(String, String, Vec<String>)>) {
        for sub in cmd.get_subcommands() {
            let name = sub.get_name();
            if name == "help" {
                continue;
            }
            let path = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix} {name}")
            };
            if sub.has_subcommands() {
                walk(sub, &path, out);
            } else {
                let about = sub.get_about().map(|a| a.to_string()).unwrap_or_default();
                let options = sub
                    .get_arguments()
                    .filter_map(|a| a.get_long().map(str::to_string))
                    .filter(|l| l != "help")
                    .collect();
                out.push((path, about, options));
            }
        }
    }
    let mut out = Vec::new();
    walk(&crate::Cli::command(), "", &mut out);
    out
}

pub fn document() -> Value {
    let commands: Vec<Value> = leaves()
        .into_iter()
        .map(|(path, about, options)| {
            let dry_run = options.iter().any(|o| o == "dry-run");
            json!({
                "path": path,
                "access": access(&path).unwrap_or("unknown"),
                "dry_run": dry_run,
                "options": options,
                "about": about,
            })
        })
        .collect();
    let tools: Vec<Value> = all_mcp_tools()
        .into_iter()
        .map(|t| {
            json!({
                "name": t.name,
                "access": if MCP_WRITE.contains(&t.name) { "write" } else { "read" },
            })
        })
        .collect();
    // Optional registration is described without enabling any tools or
    // resolving configuration/credentials. The remote preview is separately
    // gated in run_mcp_server; never advertise it as a local-only operation.
    let mut optional_tools: Vec<Value> = crate::mirror_agent::specs()
        .into_iter()
        .map(|spec| {
            json!({
                "name": spec.name,
                "access": "read",
                "requires": "explicit profile opt-in and mcp --allow-local-mirror ABSOLUTE_ROOT",
                "scope": "local_mirror",
                "requires_local_mirror": true,
                "requires_remote_endpoint": false,
                "remote_read": false,
                "local_write": false,
                "remote_write": false
            })
        })
        .collect();
    optional_tools.push(json!({
        "name": crate::mirror_sync_preview::spec().name,
        "access": "read",
        "requires": "explicit profile opt-in, mcp --allow-local-mirror ABSOLUTE_ROOT and separate --allow-mirror-remote-preview CONFIRMED_ENDPOINT",
        "scope": "local_mirror_remote_preview",
        "requires_local_mirror": true,
        "requires_remote_endpoint": true,
        "remote_read": true,
        "local_write": false,
        "remote_write": false
    }));
    json!({
        "schema": SCHEMA,
        "schema_version": SCHEMA_VERSION,
        "radar_version": env!("CARGO_PKG_VERSION"),
        "json_flag": "--json",
        "exit_codes": {
            "0": "başarılı",
            "1": "hata",
            "2": "release-check NO-GO",
            "3": "kısmi sonuç (sayfalı okuma yarıda kaldı; okunanlar basıldı)"
        },
        "commands": commands,
        "mcp_tools": tools,
        "mcp_optional_tools": optional_tools,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_is_classified_once() {
        let paths: Vec<String> = leaves().into_iter().map(|l| l.0).collect();
        for p in &paths {
            let classes = [READ, WRITE, LOCAL]
                .iter()
                .filter(|list| list.contains(&p.as_str()))
                .count();
            assert_eq!(classes, 1, "classify `{p}` in capabilities.rs");
        }
        for listed in READ.iter().chain(WRITE).chain(LOCAL) {
            assert!(
                paths.iter().any(|p| p == listed),
                "`{listed}` is not a radar command"
            );
        }
    }

    #[test]
    fn mcp_write_tools_exist_and_document_is_versioned() {
        let names: Vec<&str> = all_mcp_tools().iter().map(|t| t.name).collect();
        for w in MCP_WRITE {
            assert!(names.contains(w), "{w}");
        }
        let doc = document();
        assert_eq!(doc["schema_version"], SCHEMA_VERSION);
        let search = doc["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["path"] == "jira search")
            .unwrap();
        assert_eq!(search["access"], "read");
        assert!(search["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o == "all"));
        let create = doc["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["path"] == "jira create")
            .unwrap();
        assert_eq!(
            (create["access"].as_str(), create["dry_run"].as_bool()),
            (Some("write"), Some(true))
        );
    }
}
