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
