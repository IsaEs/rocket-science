//! A bounded, non-executable projection of untrusted, explicitly supplied
//! JSON. There is no model, tool, workspace, file, process or network dispatch.
//! Only a human-reviewed desktop presentation adapter may use a single action.
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Read};

pub const MAX_PROPOSAL_BYTES: usize = 4096;
pub const MAX_ACTIONS: usize = 3;

/// Fixed presentation verbs. Only the exact agent-issue search has a bounded
/// typed identifier; no generic view, URL, selector, command or tool name.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Presentation {
    OpenOutput,
    CloseOutput,
    OpenAgentManager,
    OpenToday,
    OpenPerformance,
    OpenLiveAgents,
    SearchAgentIssue,
    OpenOutputErrors,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    action: Presentation,
    // Distinguish absent from an explicitly supplied null. Only a string is
    // accepted when the field is present, and only the search admits it.
    #[serde(default, deserialize_with = "deserialize_issue")]
    issue: Option<String>,
}

pub(crate) fn deserialize_issue<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

pub(crate) fn valid_search_issue(value: &str) -> bool {
    value.len() <= 100 && crate::radar_bridge::valid_issue_key(value)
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
    #[serde(skip_serializing_if = "Option::is_none")]
    issue: Option<String>,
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
    fn step(self, issue: Option<String>) -> Step {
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
            Self::OpenToday => (
                "Günüm ekranını aç",
                "Yalnız kayıtlı odak, oturum ve önbellek görünümü. Review, build veya deploy sorgusu başlatma.",
            ),
            Self::OpenPerformance => (
                "Performans ekranını aç",
                "Yalnız yerel rapor ekranını aç. Ölçüm, dosya seçimi ya da benchmark başlatma.",
            ),
            Self::OpenLiveAgents => (
                "Canlı ajan kayıtlarını göster",
                "Agent Manager yerel envanterinde yalnız doğrulanmış canlı süreç filtresi. Ajan işlemi yok.",
            ),
            Self::SearchAgentIssue => (
                "Jira anahtarına göre ajan kayıtlarını ara",
                "Agent Manager yalnız bu tam anahtarla bağlı yerel oturum ve çalıştırıcı kayıtlarını okur. Jira veya dış arama yok.",
            ),
            Self::OpenOutputErrors => (
                "Output hata kayıtlarını göster",
                "Yalnız Output açılır ve sonuç filtresi hatalar olur. Kanal, periyodik ve diğer panel seçimlerine dokunulmaz.",
            ),
        };
        Step {
            action: self,
            title,
            description,
            issue,
        }
    }
}

/// One strict bounded JSON document; serde's typed structs reject duplicate
/// and unknown fields before any step is returned. Only a validated, bounded
/// Jira key is reflected for the exact local inventory search; no raw errors.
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
        let allowed = match (item.action, item.issue.as_deref()) {
            (Presentation::SearchAgentIssue, Some(key)) => valid_search_issue(key),
            (Presentation::SearchAgentIssue, None) => false,
            (_, None) => true,
            (_, Some(_)) => false,
        };
        if !allowed {
            bail!("AI UI proposal has a missing or invalid exact search key");
        }
        steps.push(item.action.step(item.issue));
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
        "description":"Validate one explicitly supplied raw JSON proposal of 1–3 distinct local presentation actions: open_output, close_output, open_agent_manager, open_today, open_performance, open_live_agents, open_output_errors are parameter-free; search_agent_issue alone requires issue (exact Jira key <=100 bytes). Format schema_version:1, actions:[{action:...}]. Returns a non-executable preview and exact revision only. No model request, tool call, action execution, file, URL, command, terminal, approval or remote data.",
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
    fn fixed_routes_and_only_one_bounded_exact_search_key() {
        for action in [
            "open_today",
            "open_performance",
            "open_live_agents",
            "open_output_errors",
        ] {
            let raw = format!(r#"{{"schema_version":1,"actions":[{{"action":"{action}"}}]}}"#);
            let p = serde_json::to_value(preview(raw.as_bytes()).unwrap()).unwrap();
            assert_eq!(p["steps"][0]["action"], action);
            assert!(p["steps"][0].get("issue").is_none());
        }
        let p = serde_json::to_value(preview(br#"{"schema_version":1,"actions":[{"action":"search_agent_issue","issue":"DEMO-42"}]}"#).unwrap()).unwrap();
        assert_eq!(p["steps"][0]["issue"], "DEMO-42");
        for bad in [
            r#"{"schema_version":1,"actions":[{"action":"search_agent_issue"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"search_agent_issue","issue":null}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"search_agent_issue","issue":"DEMO-0"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"search_agent_issue","issue":"demo-42"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"search_agent_issue","issue":"DEMO-1&state=live"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"search_agent_issue","issue":"DEMO-1","issue":"DEMO-2"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"search_agent_issue","issue":"DEMO-1","query":"private-secret-data"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_today","issue":null}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"open_today","issue":"DEMO-1"}]}"#,
            r#"{"schema_version":1,"actions":[{"action":"search_agent_issue","issue":"DEMO-1"},{"action":"search_agent_issue","issue":"DEMO-2"}]}"#,
        ] {
            assert!(preview(bad.as_bytes()).is_err(), "{bad}");
        }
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
