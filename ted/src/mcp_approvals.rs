//! Workflow approval queue. Every adapter uses approvals::Store rather than
//! opening approval files or calling lower-level remote comment tools directly.
use crate::{
    approvals::{Approve, DraftEdit, Edit, Store},
    config::TedConfig,
    radar_bridge::RadarBridge,
};
use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

pub fn tools() -> Vec<Value> {
    let id = json!({"type":"string"});
    let expected = json!({"type":"string","pattern":"^[0-9a-f]{64}$","description":"Exact expected token returned by ted_approvals_show; not the approval's stored legacy snapshot."});
    let confirmed = json!({"type":"boolean","description":"True only after the person reviews the exact preview and explicitly approves sending."});
    let tool = |name: &str,
                description: &str,
                properties: Value,
                required: &[&str],
                read_only: bool,
                external: bool| {
        json!({"name":name,"description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint":read_only,"destructiveHint":external,"openWorldHint":external}})
    };
    vec![
        tool(
            "ted_approvals_list",
            "List the local workflow approval queue. No remote writes.",
            json!({}),
            &[],
            true,
            false,
        ),
        tool(
            "ted_approvals_show",
            "Read the exact local approval preview, target PR head, drafts and expected token. If expected is null, sending and editing are blocked.",
            json!({"id":id}),
            &["id"],
            true,
            false,
        ),
        tool(
            "ted_approvals_edit",
            "With the person's reviewed expected token, edit a local Jira text or PR drafts by index. No remote writes. Reopens a held auto card as manual; review the new preview before sending.",
            json!({"id":id,"expected":expected,"text":{"type":"string"},"drafts":{"type":"array","items":{"type":"object","properties":{"index":{"type":"integer","minimum":0},"text":{"type":"string"},"delete":{"type":"boolean"}},"required":["index"],"additionalProperties":false}}}),
            &["id", "expected"],
            false,
            false,
        ),
        tool(
            "ted_approvals_reject",
            "Reject this specific local approval card, including a stale or uncertain one; never makes a remote write.",
            json!({"id":id}),
            &["id"],
            false,
            false,
        ),
        tool(
            "ted_approvals_approve",
            "Send exact reviewed workflow comments only after explicit user approval, using the current expected token from ted_approvals_show. A stale, changed, uncertain or already sent card is refused. Does not approve the PR itself or send a separate Jira reply draft.",
            json!({"id":id,"expected":expected,"confirmed":confirmed}),
            &["id", "expected", "confirmed"],
            false,
            true,
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditRequest {
    id: String,
    expected: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    drafts: Vec<DraftEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveRequest {
    id: String,
    expected: String,
    confirmed: bool,
}

pub async fn call(
    name: &str,
    args: Value,
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
) -> Result<Value> {
    let store = Store::new(state_dir);
    match name {
        "ted_approvals_list" => {
            if args.as_object().is_none_or(|obj| !obj.is_empty()) {
                bail!("Approval list takes no arguments");
            }
            store.summary()
        }
        "ted_approvals_show" => {
            let Id { id } = serde_json::from_value(args)?;
            Ok(serde_json::to_value(store.show(&id)?)?)
        }
        "ted_approvals_edit" => {
            let EditRequest {
                id,
                expected,
                text,
                drafts,
            } = serde_json::from_value(args)?;
            Ok(serde_json::to_value(store.edit(
                &id,
                &Edit {
                    expected,
                    text,
                    drafts,
                },
            )?)?)
        }
        "ted_approvals_reject" => {
            let Id { id } = serde_json::from_value(args)?;
            Ok(serde_json::to_value(store.reject(&id)?)?)
        }
        "ted_approvals_approve" => {
            let ApproveRequest {
                id,
                expected,
                confirmed,
            } = serde_json::from_value(args)?;
            let bridge = RadarBridge::new(&config.radar, cwd);
            Ok(serde_json::to_value(
                store
                    .approve(
                        &bridge,
                        &id,
                        &Approve {
                            expected,
                            confirmed,
                        },
                    )
                    .await?,
            )?)
        }
        _ => bail!("Unknown TED approval queue tool"),
    }
}
