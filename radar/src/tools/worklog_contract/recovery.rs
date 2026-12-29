//! Fresh bounded positive evidence for an existing attempted worklog.
//! This module cannot access either service's creation method.
use super::*;

/// Immutable attempted TED payload, accepted as one JSON value to preserve the
/// wire ordering and distinguish the proof command from write entry points.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryPayload {
    backend: String,
    context: ContextIdentity,
    issue: String,
    date: String,
    start: String,
    utc_offset: String,
    minutes: u64,
    comment: String,
    attributes: Vec<(String, String)>,
    marker: String,
}
const MAX_PROOF_BODY: usize = 1024 * 1024;
const MAX_TEMPO_ROWS: usize = 500;

impl RecoveryPayload {
    fn validate(&self, token: &str, supplied_id: Option<&str>) -> Result<()> {
        ensure!(
            matches!(self.backend.as_str(), "jira" | "tempo")
                && self.issue.len() <= 128
                && crate::tools::bitbucket::jira_keys(&self.issue)
                    .iter()
                    .any(|k| k == &self.issue)
                && (1..=1440).contains(&self.minutes)
                && self.comment.len() <= 4000
                && self.attributes.len() <= 32
                && self
                    .attributes
                    .iter()
                    .all(|(k, v)| k.len() <= 256 && v.len() <= 1024)
                && crate::tools::worktime::validate_date(&self.date)? == self.date
                && crate::tools::worktime::validate_clock(&self.start)? == self.start,
            "Invalid canonical worklog recovery payload"
        );
        if self.backend == "tempo" {
            ensure!(
                supplied_id.is_none()
                    && self.utc_offset.is_empty()
                    && self.marker == format!("[ted:{}:{}]", self.date, self.issue),
                "Tempo recovery requires the exact original marker, not a manually selected ID"
            );
        } else {
            ensure!(
                self.attributes.is_empty()
                    && self.marker.is_empty()
                    && supplied_id.is_some_and(|id| id
                        .parse::<u64>()
                        .is_ok_and(|n| n > 0 && n.to_string() == id)),
                "Jira recovery requires an explicit positive canonical worklog ID"
            );
            crate::tools::worktime::jira_started(&self.date, &self.start, &self.utc_offset)?;
        }
        let binding = Binding::parse(Some(&serde_json::to_string(&self.context)?), Some(token))?
            .context("Missing worklog recovery binding")?;
        binding.verify(&Payload {
            backend: &self.backend,
            context: &self.context,
            issue: &self.issue,
            date: &self.date,
            start: &self.start,
            utc_offset: &self.utc_offset,
            minutes: self.minutes,
            comment: &self.comment,
            attributes: &self.attributes,
            marker: &self.marker,
        })
    }
    fn full_facts(&self, row: &Value, issue_id: &str) -> Result<()> {
        ensure!(row.is_object(), "Invalid worklog proof row");
        let field = if self.backend == "tempo" {
            "worker"
        } else {
            "author"
        };
        ensure!(
            strict_actor(&row[field]) == Some(self.context.actor.as_str()),
            "Missing or different worklog actor"
        );
        strict_actor_fact(row, "worker", &self.context.actor)?;
        strict_actor_fact(row, "author", &self.context.actor)?;
        issue_fact(row, &self.issue, issue_id)?;
        ensure!(
            row["timeSpentSeconds"].as_u64() == Some(self.minutes * 60),
            "Missing or different worklog duration"
        );
        let start = if self.backend == "tempo" {
            crate::tools::worktime::tempo_started(&self.date, &self.start)?
        } else {
            crate::tools::worktime::jira_started(&self.date, &self.start, &self.utc_offset)?
        };
        ensure!(row["started"].is_string(), "Missing worklog start");
        started_fact(row, &start, self.backend == "jira")?;
        let comment = if self.backend == "tempo" {
            if self.comment.is_empty() {
                self.marker.clone()
            } else {
                format!("{}\n\n{}", self.comment, self.marker)
            }
        } else {
            self.comment.clone()
        };
        ensure!(
            row["comment"].as_str() == Some(comment.as_str()),
            "Missing or different worklog comment"
        );
        if self.backend == "tempo" {
            ensure!(row["issue"]["key"] == self.issue, "Missing Tempo issue key");
            ensure!(
                row["attributes"]
                    .as_object()
                    .is_some_and(|a| a.len() == self.attributes.len())
                    && self
                        .attributes
                        .iter()
                        .all(|(k, v)| row["attributes"][k]["value"] == *v),
                "Missing or different worklog attributes"
            );
        }
        Ok(())
    }
}

fn strict_actor(value: &Value) -> Option<&str> {
    if let Some(s) = value.as_str() {
        return Some(s);
    }
    match value.get("key") {
        Some(key) => key.as_str(), // malformed key cannot be masked by name
        None => value.get("name").and_then(Value::as_str),
    }
}
fn strict_actor_fact(row: &Value, field: &str, expected: &str) -> Result<()> {
    if let Some(value) = row.get(field) {
        ensure!(
            strict_actor(value) == Some(expected),
            "Contradictory or malformed worklog proof actor"
        );
    }
    Ok(())
}

fn canonical_id(value: &Value) -> Option<String> {
    positive_id(value).filter(|s| s.parse::<u64>().is_ok_and(|n| n.to_string() == *s))
}

/// Read-only remote evidence. Never routes to either add_worklog function.
pub async fn recover_positive(
    http: &crate::client::RadarHttp,
    endpoint: &crate::config::ServiceEndpoint,
    backend: &str,
    raw_payload: &str,
    token: &str,
    supplied_id: Option<&str>,
) -> Result<Value> {
    ensure!(
        raw_payload.len() <= 32 * 1024,
        "Worklog proof payload too large"
    );
    let payload: RecoveryPayload = serde_json::from_str(raw_payload)
        .map_err(|_| anyhow::anyhow!("Malformed worklog recovery payload"))?;
    ensure!(payload.backend == backend, "Worklog backend mismatch");
    payload
        .validate(token, supplied_id)
        .map_err(|_| anyhow::anyhow!("Invalid exact worklog proof input"))?;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(25),
        fetch_positive(http, endpoint, &payload, supplied_id),
    )
    .await;
    // A missing, ambiguous, truncated, malformed, inaccessible or stale
    // observation is not proof that the original request did not dispatch.
    let receipt_id = match result {
        Ok(Ok(id)) => Some(id),
        Ok(Err(_)) | Err(_) => None,
    };
    use sha2::{Digest, Sha256};
    let context_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&payload.context)?)
    );
    Ok(json!({
        "worklog_proof":2,
        "context_digest":context_digest,
        "token":token,
        "backend":payload.backend,
        "issue":payload.issue,
        "outcome": if receipt_id.is_some() { "positive" } else { "unknown" },
        "receipt_id": receipt_id,
    }))
}

async fn tempo_search_positive(
    live: &crate::client::RadarHttp,
    site: &str,
    auth: &str,
    payload: &RecoveryPayload,
    issue_id: &str,
) -> Result<String> {
    // The Data Center v4 search endpoint returns an unpaged JSON array.
    // Reject pagination envelopes/partial results and any exhausted row
    // or body budget; never interpret a subset as unique evidence.
    let req = live
        .post(&format!("{site}/rest/tempo-timesheets/4/worklogs/search"))
        .bearer_auth(auth)
        .json(&json!({"from":payload.date,"to":payload.date,
                "worker":[payload.context.actor],"taskKey":[payload.issue]}));
    let data = live.send_worklog_proof_json(req, MAX_PROOF_BODY).await?;
    let rows = data.as_array().context("Incomplete Tempo search")?;
    ensure!(rows.len() < MAX_TEMPO_ROWS, "Tempo search row limit");
    let mut ids = std::collections::HashSet::new();
    let mut candidate = None;
    for row in rows {
        ensure!(
            row.is_object()
                && strict_actor(&row["worker"]) == Some(payload.context.actor.as_str())
                && row["issue"]["key"] == payload.issue
                && row["started"]
                    .as_str()
                    .and_then(tempo_started_value)
                    .is_some_and(|t| t.date().format("%Y-%m-%d").to_string() == payload.date)
                && row["timeSpentSeconds"].as_u64().is_some_and(|n| n > 0)
                && row["attributes"].is_object()
                && row["comment"].is_string(),
            "Malformed or out-of-scope Tempo row"
        );
        strict_actor_fact(row, "author", &payload.context.actor)?;
        issue_fact(row, &payload.issue, issue_id)?;
        let id = canonical_id(&row["tempoWorklogId"]).context("Missing Tempo worklog ID")?;
        ensure!(ids.insert(id.clone()), "Duplicate Tempo worklog ID");
        if row["comment"]
            .as_str()
            .is_some_and(|c| c.contains(&payload.marker))
        {
            ensure!(candidate.is_none(), "Duplicate Tempo marker");
            payload.full_facts(row, issue_id)?;
            candidate = Some(id);
        }
    }
    candidate.context("No unique positive Tempo evidence")
}

async fn fetch_positive(
    http: &crate::client::RadarHttp,
    endpoint: &crate::config::ServiceEndpoint,
    payload: &RecoveryPayload,
    supplied_id: Option<&str>,
) -> Result<String> {
    use crate::tools::path_segment;
    let api = crate::client::normalize_api_base(&endpoint.base_url("Jira")?, "/rest/api/2");
    let site = api
        .strip_suffix("/rest/api/2")
        .context("Invalid exact Jira API")?;
    let live = http.exact_worklog_proof_copy(&api)?;
    ensure!(
        identity(
            live.profile_name(),
            &api,
            &json!({"key":payload.context.actor})
        )? == payload.context,
        "Worklog destination changed"
    );
    let auth = endpoint.resolved_token()?;
    let get = |url: String| {
        let req = live.get(&url).bearer_auth(&*auth);
        live.send_worklog_proof_json(req, MAX_PROOF_BODY)
    };
    let identity_url = format!("{api}/myself");
    let user = get(identity_url.clone()).await?;
    ensure!(
        strict_actor(&user) == Some(payload.context.actor.as_str())
            && identity(live.profile_name(), &api, &user)? == payload.context,
        "Worklog authentication scope changed"
    );
    let issue_url = format!(
        "{api}/issue/{}?fields=summary",
        path_segment(&payload.issue)
    );
    let issue = get(issue_url.clone()).await?;
    ensure!(
        issue["key"] == payload.issue,
        "Worklog issue identity changed"
    );
    let issue_id = canonical_id(&issue["id"]).context("Missing stable issue identity")?;
    let id = if payload.backend == "jira" {
        let id = supplied_id.context("Jira worklog ID required")?;
        let row = get(format!("{api}/issue/{issue_id}/worklog/{id}")).await?;
        ensure!(
            canonical_id(&row["id"]).as_deref() == Some(id),
            "Wrong Jira worklog ID"
        );
        payload.full_facts(&row, &issue_id)?;
        let again = get(format!("{api}/issue/{issue_id}/worklog/{id}")).await?;
        ensure!(
            canonical_id(&again["id"]).as_deref() == Some(id),
            "Jira worklog identity changed"
        );
        payload.full_facts(&again, &issue_id)?;
        id.to_owned()
    } else {
        let id = tempo_search_positive(&live, site, &auth, payload, &issue_id).await?;
        // The candidate is re-read independently by stable ID and its
        // complete current facts must still match exactly.
        let detail = get(format!("{site}/rest/tempo-timesheets/4/worklogs/{id}")).await?;
        ensure!(
            canonical_id(&detail["tempoWorklogId"]).as_deref() == Some(&id),
            "Wrong Tempo worklog ID"
        );
        payload.full_facts(&detail, &issue_id)?;
        let repeated = tempo_search_positive(&live, site, &auth, payload, &issue_id).await?;
        ensure!(
            repeated == id,
            "Tempo marker identity changed during evidence read"
        );
        id
    };
    let current = get(issue_url).await?;
    ensure!(
        current["key"] == payload.issue
            && canonical_id(&current["id"]).as_deref() == Some(&issue_id),
        "Worklog issue identity changed during proof"
    );
    let user = get(identity_url).await?;
    ensure!(
        strict_actor(&user) == Some(payload.context.actor.as_str())
            && identity(live.profile_name(), &api, &user)? == payload.context,
        "Worklog authentication scope changed during proof"
    );
    Ok(id)
}
