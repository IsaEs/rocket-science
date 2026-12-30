//! A bounded, non-executable projection of untrusted, explicitly supplied
//! JSON. There is no model, tool, workspace, file, process or network dispatch.
//! Only a human-reviewed desktop presentation adapter may use a single action.
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Read};

pub const MAX_PROPOSAL_BYTES: usize = 4096;
pub const MAX_ACTIONS: usize = 3;

/// Deliberately no parameters: not a generic view, URL, command or tool name.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Presentation {
    OpenOutput,
    CloseOutput,
    OpenAgentManager,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    action: Presentation,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    schema_version: u8,
    actions: Vec<Action>,
}

/// The raw JSON string preserves duplicate fields for the strict inner schema
/// even when HTTP or MCP has already decoded the enclosing transport object.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    pub proposal: String,
}

#[derive(Debug, Serialize)]
pub struct Step {
    action: Presentation,
    title: &'static str,
    description: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Preview {
    schema_version: u8,
    revision: String,
    steps: Vec<Step>,
    effect: &'static str,
    preview_only: bool,
    human_review_required: bool,
    automatic_execution: bool,
}

impl Presentation {
    fn step(self) -> Step {
        let (title, description) = match self {
            Self::OpenOutput => (
                "Output panelini aç",
                "Yalnız yerel işlem geçmişini göster. Terminal, Trace veya Pod logları açıksa değişiklik yapma.",
            ),
            Self::CloseOutput => (
                "Output panelini kapat",
                "Yalnız Output panelini kapat. Başka bir paneli veya terminali kapatma.",
            ),
            Self::OpenAgentManager => (
                "Agent Manager ekranını aç",
                "Yalnız yerel kayıtlı oturum ve süreç kanıtı görünümünü aç. Ajan başlatma, durdurma, devam ettirme veya çıktı paylaşma yok.",
            ),
        };
        Step {
            action: self,
            title,
            description,
        }
    }
}

/// One strict bounded JSON document; serde's typed structs reject duplicate
/// and unknown fields before any step is returned. No raw diagnostics or
/// user-supplied strings are reflected, including malicious unknown actions.
pub fn preview(input: &[u8]) -> Result<Preview> {
    if input.is_empty() || input.len() > MAX_PROPOSAL_BYTES {
        bail!("AI UI proposal must be 1–4096 UTF-8 bytes");
    }
    let proposal: Proposal = serde_json::from_slice(input)
        .map_err(|_| anyhow::anyhow!("AI UI proposal does not match the exact action schema"))?;
    if proposal.schema_version != 1
        || proposal.actions.is_empty()
        || proposal.actions.len() > MAX_ACTIONS
    {
        bail!("AI UI proposal requires schema_version 1 and 1–3 actions");
    }
    let mut seen = BTreeSet::new();
    let mut steps = Vec::with_capacity(proposal.actions.len());
    for item in proposal.actions {
        if !seen.insert(item.action) {
            bail!("AI UI proposal contains a duplicate action");
        }
        steps.push(item.action.step());
    }
    let mut digest = Sha256::new();
    digest.update(b"ted-ui-action-proposal-v1\0");
    digest.update(input);
    Ok(Preview {
        schema_version: 1,
        revision: format!("{:x}", digest.finalize()),
        steps,
        effect: "local_presentation",
        preview_only: true,
        human_review_required: true,
        automatic_execution: false,
    })
}

/// The CLI consumes only the exact user-supplied stdin, not argv or files.
pub fn read_preview(input: impl Read) -> Result<Preview> {
    let mut bytes = Vec::new();
    input
        .take((MAX_PROPOSAL_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("AI UI proposal input could not be read"))?;
    preview(&bytes)
}

pub fn tool() -> serde_json::Value {
    serde_json::json!({
        "name":"ted_ai_ui_preview",
        "description":"Validate one explicitly supplied raw JSON proposal of 1–3 unique parameter-free local presentation actions: {schema_version:1,actions:[{action:open_output|close_output|open_agent_manager}]}. Returns a non-executable preview and exact revision only. No model request, tool call, action execution, file, URL, command, terminal, approval or remote data.",
        "inputSchema":{"type":"object","properties":{"proposal":{"type":"string","minLength":1,"maxLength":MAX_PROPOSAL_BYTES}},"required":["proposal"],"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_valid_preview_is_stable_and_never_executes() {
        let raw = br#"{"schema_version":1,"actions":[{"action":"open_output"},{"action":"open_agent_manager"},{"action":"close_output"}]}"#;
        let result = serde_json::to_value(preview(raw).unwrap()).unwrap();
        assert_eq!(result["steps"][0]["action"], "open_output");
        assert_eq!(result["steps"][1]["action"], "open_agent_manager");
        assert_eq!(result["steps"][2]["action"], "close_output");
        assert_eq!(result["preview_only"], true);
        assert_eq!(result["human_review_required"], true);
        assert_eq!(result["automatic_execution"], false);
        assert_eq!(
            result,
            serde_json::to_value(read_preview(&raw[..]).unwrap()).unwrap()
        );
        let mut changed = raw.to_vec();
        changed.push(b' ');
        assert_ne!(
            preview(raw).unwrap().revision,
            preview(&changed).unwrap().revision
        );
    }

    #[test]
    fn rejects_unknown_duplicate_malformed_and_overlong_before_returning_any_step() {
        let invalid = [
            r#"{"schema_version":1,"schema_version":1,"actions":[{"action":"open_output"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_output","action":"close_output"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_output"}],"actions":[{"action":"close_output"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_output","confirmed":true}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_output","url":"https://private.invalid"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_agent_manager"},{"action":"shell","command":"private-secret-data"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"approve_pr"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_terminal"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_output"},{"action":"open_output"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_output"},{"action":"close_output"},{"action":"open_agent_manager"},{"action":"open_output"}]}"#,
            r#"{"schema_version":2,"actions":[{"action":"open_output"}]}"#,
            r#"{"schema_version":1,"actions":[]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_output"}]}{}"#,
            r#"{"schema_version":1,"actions":[{"action":"OPEN_OUTPUT"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_output","path":"C:\\private"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_output","reason":"private-secret-data"}]}"#,
        ];
        for raw in invalid {
            let err = preview(raw.as_bytes()).unwrap_err().to_string();
            assert!(!err.contains("private-secret-data") && !err.contains("private.invalid"));
        }
        assert!(preview(&[0xff]).is_err());
        let huge = vec![b' '; MAX_PROPOSAL_BYTES + 1];
        assert!(read_preview(&huge[..]).is_err());
    }
}
