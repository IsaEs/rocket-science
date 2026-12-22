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
    entries
}
fn decode(name: &str, mut args: Value) -> Result<ConfluenceRequest> {
    if !tools().iter().any(|v| v["name"] == name) {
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
        assert_eq!(tools().len(), 19);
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
