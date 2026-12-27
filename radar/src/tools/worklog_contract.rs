//! Typed exact worklog transport contract for TED. Ordinary Radar callers keep
//! their existing CLI/MCP behavior. No opaque failure is classified as safe.
use crate::client::HttpStatusError;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ContextIdentity {
    pub profile: String,
    pub site: String,
    pub actor: String,
}
pub fn identity(profile: &str, api: &str, user: &Value) -> Result<ContextIdentity> {
    let url = reqwest::Url::parse(api).context("Invalid Jira API URL")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Unsafe Jira API URL"
    );
    let actor = user["key"]
        .as_str()
        .or_else(|| user["name"].as_str())
        .filter(|s| !s.trim().is_empty())
        .context("Jira authenticated actor missing")?;
    ensure!(
        !profile.is_empty()
            && !profile.chars().any(char::is_control)
            && !actor.chars().any(char::is_control),
        "Invalid worklog identity"
    );
    Ok(ContextIdentity {
        profile: profile.into(),
        site: url.as_str().trim_end_matches('/').into(),
        actor: actor.into(),
    })
}
// Field order is part of the versioned TED/Radar wire-token contract.
#[derive(Serialize)]
pub(crate) struct Payload<'a> {
    pub backend: &'a str,
    pub context: &'a ContextIdentity,
    pub issue: &'a str,
    pub date: &'a str,
    pub start: &'a str,
    pub utc_offset: &'a str,
    pub minutes: u64,
    pub comment: &'a str,
    pub attributes: &'a [(String, String)],
    pub marker: &'a str,
}
pub(crate) fn canonical_attributes(pairs: &[(String, String)]) -> Result<()> {
    let mut keys = std::collections::HashSet::new();
    for (key, value) in pairs {
        ensure!(
            !key.is_empty()
                && !value.is_empty()
                && key.trim() == key
                && value.trim() == value
                && !key.contains('=')
                && !key.chars().any(char::is_control)
                && !value.chars().any(char::is_control)
                && keys.insert(key),
            "Ambiguous/noncanonical worklog attributes"
        );
    }
    Ok(())
}
pub(crate) fn actor(value: &Value) -> Option<&str> {
    value
        .as_str()
        .or_else(|| value["key"].as_str())
        .or_else(|| value["name"].as_str())
}
pub(crate) fn fact(row: &Value, field: &str, expected: &Value) -> Result<()> {
    if let Some(found) = row.get(field) {
        ensure!(
            found == expected,
            "Contradictory worklog receipt field: {field}"
        );
    }
    Ok(())
}
pub(crate) fn actor_fact(row: &Value, field: &str, expected: &str) -> Result<()> {
    if let Some(found) = row.get(field) {
        ensure!(
            actor(found) == Some(expected),
            "Contradictory worklog receipt actor"
        );
    }
    Ok(())
}
pub(crate) fn issue_fact(row: &Value, expected: &str, id: &str) -> Result<()> {
    if let Some(found) = row.get("issue") {
        let key = found.as_str().or_else(|| found["key"].as_str());
        ensure!(key == Some(expected), "Contradictory worklog receipt issue");
        if let Some(value) = found.get("id") {
            ensure!(
                positive_id(value).as_deref() == Some(id),
                "Contradictory worklog receipt issue id"
            );
        }
    }
    fact(row, "issueKey", &json!(expected))?;
    for field in ["issueId", "originTaskId"] {
        if let Some(value) = row.get(field) {
            ensure!(
                positive_id(value).as_deref() == Some(id),
                "Contradictory worklog receipt issue id"
            );
        }
    }
    Ok(())
}

pub struct Binding {
    pub context: ContextIdentity,
    pub token: String,
}
impl Binding {
    pub fn parse(context: Option<&str>, token: Option<&str>) -> Result<Option<Self>> {
        match (context, token) {
            (None, None) => Ok(None),
            (Some(context), Some(token)) => {
                ensure!(
                    token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Exact worklog payload token required"
                );
                Ok(Some(Self {
                    context: serde_json::from_str(context)?,
                    token: token.into(),
                }))
            }
            _ => anyhow::bail!("Exact worklog context and token both required"),
        }
    }
    pub(crate) fn verify(&self, payload: &Payload<'_>) -> Result<()> {
        use sha2::{Digest, Sha256};
        ensure!(
            payload.context == &self.context && payload.comment.trim() == payload.comment,
            "Exact worklog payload not canonical"
        );
        canonical_attributes(payload.attributes)?;
        let actual = format!("{:x}", Sha256::digest(serde_json::to_vec(payload)?));
        ensure!(
            actual == self.token,
            "Exact worklog payload token mismatch; no dispatch"
        );
        Ok(())
    }
    pub(crate) fn no_dispatch(&self, backend: &str, issue: &str, message: &str) -> Value {
        let mut out = self.report(backend, issue, "not_dispatched");
        out["message"] = json!(message);
        out
    }
    pub fn report(&self, backend: &str, issue: &str, outcome: &str) -> Value {
        json!({"exact_worklog":1,"context":self.context,"token":self.token,"backend":backend,"issue":issue,"outcome":outcome})
    }
    pub fn check_context(
        &self,
        found: Result<ContextIdentity>,
        backend: &str,
        issue: &str,
    ) -> Option<Value> {
        let message = match found {
            Ok(found) if found == self.context => return None,
            Ok(_) => {
                "Radar server/profile/authenticated actor changed; no worklog dispatched".into()
            }
            Err(err) => format!("Worklog identity read failed before dispatch: {err:#}"),
        };
        let mut out = self.report(backend, issue, "not_dispatched");
        out["message"] = json!(message);
        Some(out)
    }
    /// Only typed transport 429 is safe to retry. Error text, timeouts,
    /// malformed success and other status codes remain opaque/uncertain.
    pub fn rate_limit(&self, backend: &str, issue: &str, err: anyhow::Error) -> Result<Value> {
        if let Some(http) = err
            .downcast_ref::<HttpStatusError>()
            .filter(|e| e.status == 429)
        {
            let mut out = self.report(backend, issue, "rate_limited");
            out["retry_after"] = json!(http.retry_after);
            out["message"] = json!("HTTP 429: worklog operation rejected/rate limited");
            return Ok(out);
        }
        Err(err)
    }
}
pub fn positive_id(value: &Value) -> Option<String> {
    if let Some(n) = value.as_u64().filter(|n| *n > 0) {
        return Some(n.to_string());
    }
    value
        .as_str()
        .filter(|s| s.parse::<u64>().is_ok_and(|n| n > 0))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_wire_payload_golden_vectors_match_ted_contract() {
        for (backend, token) in [
            (
                "jira",
                "b170c69ddf7ae7d6bc6a7f0bef9452c300bb31e0a37edbb60d24f34bf16c567f",
            ),
            (
                "tempo",
                "99a84bd08f9c8a5e43ebd53e3a6b9c90005dd932ab54df56bc9a9e2be6d44917",
            ),
        ] {
            let binding = Binding {
                context: ContextIdentity {
                    profile: "fixture".into(),
                    site: "https://jira.example/rest/api/2".into(),
                    actor: "me".into(),
                },
                token: token.into(),
            };
            let attributes = if backend == "tempo" {
                vec![("_Account_".into(), "a".into())]
            } else {
                vec![]
            };
            let payload = Payload {
                backend,
                context: &binding.context,
                issue: "DEMO-1",
                date: "2026-12-15",
                start: "09:00",
                utc_offset: if backend == "jira" { "+00:00" } else { "" },
                minutes: 60,
                comment: "fixture",
                attributes: &attributes,
                marker: if backend == "tempo" {
                    "[ted:2026-12-15:DEMO-1]"
                } else {
                    ""
                },
            };
            binding.verify(&payload).unwrap();
        }
    }
}
