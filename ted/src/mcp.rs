//! Local STDIO MCP adapter. UI and MCP call the exact same typed Confluence operations.
use crate::{config::TedConfig, confluence::ConfluenceRequest, radar_bridge::RadarBridge};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn tools() -> Vec<Value> {
    let string = || json!({"type":"string"});
    let limit = || json!({"type":"integer","minimum":1,"maximum":100});
    let depth = || json!({"type":"integer","minimum":1,"maximum":3});
    let flag = || json!({"type":"boolean"});
    let mut entries = Vec::new();
    let mut tool = |name: &str, desc: &str, props: Value, required: &[&str], read_only: bool| {
        entries.push(json!({
            "name":format!("ted_confluence_{name}"),"description":desc,
            "inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint":read_only,"destructiveHint":!read_only,"openWorldHint":true}
        }));
    };
    tool(
        "search",
        "Confluence CQL search.",
        json!({"cql":string(),"limit":limit()}),
        &["cql", "limit"],
        true,
    );
    tool(
        "spaces",
        "List Confluence spaces.",
        json!({"limit":limit()}),
        &["limit"],
        true,
    );
    tool(
        "space",
        "Get one space.",
        json!({"key":string()}),
        &["key"],
        true,
    );
    tool(
        "read",
        "Read page Markdown and storage by ID.",
        json!({"id":string()}),
        &["id"],
        true,
    );
    tool(
        "pull",
        "Copy page to configured local mirror; preserve dirty pages. Children only with explicit choice.",
        json!({"id":string(),"depth":{"type":"integer","minimum":0,"maximum":3},"children":flag()}),
        &["id", "depth", "children"],
        false,
    );
    tool(
        "status",
        "Mirror status. Remote=true requests remote versions for all mirrored pages; use sparingly.",
        json!({"remote":flag()}),
        &["remote"],
        true,
    );
    tool(
        "find",
        "Search local mirror Markdown.",
        json!({"term":string(),"limit":limit()}),
        &["term", "limit"],
        true,
    );
    tool(
        "graph_build",
        "Build local link graph; optional Jira project keys.",
        json!({"jira_projects":{"type":"array","items":{"type":"string"},"maxItems":25}}),
        &[],
        false,
    );
    tool(
        "graph_neighbors",
        "Graph neighbors of page ID or node ID.",
        json!({"id":string(),"depth":depth()}),
        &["id", "depth"],
        true,
    );
    tool(
        "graph_path",
        "Shortest path in local graph.",
        json!({"from":string(),"to":string()}),
        &["from", "to"],
        true,
    );
    tool("graph_orphans", "Orphan pages.", json!({}), &[], true);
    tool(
        "graph_broken_links",
        "Links absent from local mirror.",
        json!({}),
        &[],
        true,
    );
    tool(
        "wiki_init",
        "Initialize local wiki without replacing existing notes.",
        json!({}),
        &[],
        false,
    );
    tool(
        "wiki_lint",
        "Check source and link consistency.",
        json!({}),
        &[],
        true,
    );
    tool(
        "wiki_stale",
        "List stale wiki references.",
        json!({}),
        &[],
        true,
    );
    tool(
        "migrate_preview",
        "Preview legacy local mirror migration.",
        json!({}),
        &[],
        true,
    );
    tool(
        "migrate_apply",
        "Apply legacy local mirror migration after user approval; backup legacy pages.",
        json!({"confirmed":flag()}),
        &["confirmed"],
        false,
    );
    tool(
        "push_preview",
        "Preview exact version-bound mirror push. Does not write remotely.",
        json!({"id":string()}),
        &["id"],
        true,
    );
    tool(
        "push",
        "Write exact preview to Confluence only with allow_push=true and explicit user approval of the page and preview SHA. No force/removals.",
        json!({"id":string(),"preview_sha256":string(),"confirmed":flag()}),
        &["id", "preview_sha256", "confirmed"],
        false,
    );
    entries.extend(workspace_tools());
    entries
}
fn workspace_tools() -> Vec<Value> {
    let strg = || json!({"type":"string"});
    let flag = || json!({"type":"boolean"});
    let mut entries = Vec::new();
    let mut tool = |name: &str, desc: &str, props: Value, required: &[&str], read_only: bool| {
        entries.push(json!({
        "name":format!("ted_workspace_{name}"),"description":desc,
        "inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":read_only,"destructiveHint":false,"openWorldHint":matches!(name,"issues"|"work_context"|"morning"|"resume")}
    }))
    };
    tool(
        "overview",
        "Günüm: local focus (max three), recent Jira-linked sessions and cached deploy evidence.",
        json!({}),
        &[],
        true,
    );
    tool(
        "issues",
        "List Jira issues configured for TED, using Radar.",
        json!({}),
        &[],
        true,
    );
    tool(
        "morning",
        "Manually collect Jira/PR/Jenkins morning decisions; failures are explicit.",
        json!({}),
        &[],
        true,
    );
    tool(
        "focus_add",
        "Add one Jira key to focus; max 3, never silently replace.",
        json!({"key":strg()}),
        &["key"],
        false,
    );
    tool(
        "focus_remove",
        "Remove focus pin, not Jira work or sessions.",
        json!({"key":strg()}),
        &["key"],
        false,
    );
    tool(
        "work_get",
        "Read saved plan, packages, session IDs and timeline without Jira/network.",
        json!({"key":strg()}),
        &["key"],
        true,
    );
    tool(
        "work_context",
        "Read Jira and local work; optionally fetch linked PRs. Local records available even if Jira is offline.",
        json!({"key":strg(),"include_dev":flag()}),
        &["key"],
        true,
    );
    tool(
        "session_attach",
        "Link current Claude Code UUID (explicit ID preferred after /clear or --continue; otherwise env fallback) and exact local cwd to Jira key, idempotent. Does not read transcripts.",
        json!({"key":strg(),"external_id":strg(),"cwd":strg(),"package":strg(),"repo":strg(),"branch":strg()}),
        &["key", "cwd"],
        false,
    );
    tool(
        "session_checkpoint",
        "Store short progress and next action for linked Claude session. Never save full transcript or secrets.",
        json!({"key":strg(),"external_id":strg(),"summary":strg(),"next_action":strg()}),
        &["key", "summary", "next_action"],
        false,
    );
    tool(
        "session_end",
        "Mark TED bookkeeping ended, preserve session and transcript; does not stop Claude.",
        json!({"key":strg(),"id":strg()}),
        &["key", "id"],
        false,
    );
    tool(
        "resume_info",
        "Show exact Claude --resume UUID and original local working directory; no execution.",
        json!({"key":strg(),"id":strg()}),
        &["key", "id"],
        true,
    );
    tool(
        "resume",
        "Open existing Claude session in a visible local Windows terminal only after explicit user approval; never start a new session. Other platforms return instructions.",
        json!({"key":strg(),"id":strg(),"confirmed":flag()}),
        &["key", "id", "confirmed"],
        false,
    );
    tool(
        "note",
        "Append local note to Jira work timeline.",
        json!({"key":strg(),"text":strg()}),
        &["key", "text"],
        false,
    );
    tool(
        "package_add",
        "Add local work package, not Jira task.",
        json!({"key":strg(),"title":strg(),"repo":strg(),"branch":strg()}),
        &["key", "title"],
        false,
    );
    tool(
        "package_set",
        "Update local package status/note/PR URL only.",
        json!({"key":strg(),"id":strg(),"status":strg(),"note":strg(),"pr_url":strg()}),
        &["key", "id"],
        false,
    );
    entries
}
fn decode_workspace(name: &str, mut args: Value) -> Result<crate::workspace::Request> {
    if !workspace_tools().iter().any(|v| v["name"] == name) {
        bail!("Bilinmeyen TED workspace aracı");
    }
    let Some(a) = args.as_object_mut() else {
        bail!("arguments bir nesne olmalı");
    };
    if a.contains_key("action") {
        bail!("action araç adından belirlenir");
    }
    a.insert(
        "action".into(),
        json!(name.trim_start_matches("ted_workspace_")),
    );
    Ok(serde_json::from_value(args)?)
}
fn decode(name: &str, mut args: Value) -> Result<ConfluenceRequest> {
    if !name.starts_with("ted_confluence_") || !tools().iter().any(|v| v["name"] == name) {
        bail!("Bilinmeyen TED MCP aracı");
    }
    let Some(a) = args.as_object_mut() else {
        bail!("arguments bir nesne olmalı");
    };
    if a.contains_key("action") {
        bail!("action parametresi araç adından belirlenir");
    }
    a.insert(
        "action".into(),
        json!(name.trim_start_matches("ted_confluence_")),
    );
    Ok(serde_json::from_value(args)?)
}
async fn handle(line: &str, config: &TedConfig, cwd: &Path, state_dir: &Path) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => {
            return Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON"}}),
            );
        }
    };
    let id = req.get("id")?.clone();
    let result = match req["method"].as_str() {
        Some("initialize") => {
            json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"ted","version":env!("CARGO_PKG_VERSION")}})
        }
        Some("ping") => json!({}),
        Some("tools/list") => json!({"tools":tools()}),
        Some("tools/call") => {
            let name = req["params"]["name"].as_str().unwrap_or("");
            let args = req["params"]
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let result = async {
                if name.starts_with("ted_workspace_") {
                    return crate::workspace::execute(
                        decode_workspace(name, args)?,
                        config,
                        cwd,
                        state_dir,
                    )
                    .await;
                }
                let request = decode(name, args)?;
                let _lock = crate::confluence::operation_lock(state_dir)?;
                RadarBridge::new(&config.radar, cwd)
                    .confluence(&request, &config.confluence)
                    .await
            }
            .await;
            match result {
                Ok(v) => {
                    json!({"content":[{"type":"text","text":serde_json::to_string_pretty(&v).unwrap_or_default()}],"isError":false})
                }
                Err(e) => {
                    json!({"content":[{"type":"text","text":format!("{e:#}")}],"isError":true})
                }
            }
        }
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
            );
        }
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
pub async fn run(config: &TedConfig, cwd: &Path, state_dir: &Path) -> Result<()> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if let Some(response) = handle(&line, config, cwd, state_dir).await {
            let mut bytes = serde_json::to_vec(&response)?;
            bytes.push(b'\n');
            out.write_all(&bytes).await?;
            out.flush().await?;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tools_are_typed_and_not_overridable() {
        assert_eq!(tools().len(), 34);
        assert!(decode_workspace("ted_workspace_focus_add", json!({"key":"DEMO-1"})).is_ok());
        assert!(
            decode_workspace(
                "ted_workspace_focus_add",
                json!({"key":"DEMO-1","action":"resume"})
            )
            .is_err()
        );
        assert!(
            decode(
                "ted_confluence_search",
                json!({"cql":"type=page","limit":10})
            )
            .is_ok()
        );
        assert!(
            decode(
                "ted_confluence_pull",
                json!({"id":"1","children":false,"depth":0,"overwrite_dirty":true})
            )
            .is_err()
        );
        assert!(
            decode(
                "ted_confluence_search",
                json!({"action":"push","cql":"type=page","limit":10})
            )
            .is_err()
        );
        assert!(decode("ted_confluence_shell", json!({})).is_err());
    }
}
