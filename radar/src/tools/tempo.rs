//! Tempo Timesheets (Jira Data Center eklentisi) istemcisi.
//!
//! Tempo, Jira ile aynı adreste ve aynı kişisel erişim token'ıyla çalışır; bu
//! yüzden ayrı bir ayar gerekmez, profildeki `jira` bağlantısı kullanılır.
//! Kullanılan uçlar: `POST /rest/tempo-timesheets/4/worklogs`,
//! `POST /rest/tempo-timesheets/4/worklogs/search`,
//! `GET /rest/tempo-core/1/work-attribute`.

use crate::client::RadarHttp;
use crate::config::ServiceEndpoint;
use crate::tools::worktime::{parse_duration_seconds, tempo_started, validate_date};
use crate::tools::{
    opt_bool, opt_str, opt_string_array, path_segment, req_str, McpToolSpec, ServiceTool,
};
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use zeroize::Zeroizing;

pub struct TempoClient<'a> {
    http: &'a RadarHttp,
    site: String,
    token: Zeroizing<String>,
}

/// Tempo worklog arama ölçütleri. `workers` boşsa token sahibi kullanılır.
#[derive(Default)]
pub struct WorklogSearch<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub workers: Vec<String>,
    pub issues: Vec<String>,
    pub projects: Vec<String>,
}

pub struct UpdateTempoWorklog<'a> {
    pub id: &'a str,
    pub date: Option<&'a str>,
    pub start: &'a str,
    pub time_spent_seconds: Option<u64>,
    pub comment: Option<&'a str>,
    pub attributes: Vec<(String, String)>,
    pub dry_run: bool,
}

pub struct AddTempoWorklog<'a> {
    pub issue: &'a str,
    pub date: &'a str,
    pub start: &'a str,
    pub time_spent_seconds: u64,
    pub comment: Option<&'a str>,
    /// `anahtar=değer` çiftleri; anahtar Tempo iş özniteliği anahtarıdır (örn. `_Account_`).
    pub attributes: Vec<(String, String)>,
    pub worker: Option<&'a str>,
    /// Verilirse yoruma eklenir; aynı gün ve issue'da bu işareti taşıyan kayıt varsa yeniden yazılmaz.
    pub idempotency_key: Option<&'a str>,
    pub dry_run: bool,
}

// Everything before Ready is read-only validation. Dispatch is a distinct
// boundary so exact callers can distinguish a verified preflight failure.
enum PreparedWorklog {
    Complete(Value),
    Ready { issue_id: String, body: Value },
}

impl<'a> TempoClient<'a> {
    pub fn new(http: &'a RadarHttp, jira: &ServiceEndpoint) -> Result<Self> {
        let base = jira.base_url("Jira")?;
        let site = base
            .strip_suffix("/rest/api/2")
            .unwrap_or(&base)
            .trim_end_matches('/')
            .to_string();
        Ok(Self {
            http,
            site,
            token: jira.resolved_token()?,
        })
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let url = format!("{}{path}", self.site);
        self.http
            .send_json(self.http.get(&url).bearer_auth(&*self.token), "Tempo")
            .await
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let url = format!("{}{path}", self.site);
        self.http
            .send_json(
                self.http.post(&url).bearer_auth(&*self.token).json(body),
                "Tempo",
            )
            .await
    }

    /// Tempo worklog kaydını siler (`tempoWorklogId`, `tempo_worklogs` çıktısından).
    pub async fn delete_worklog(&self, id: &str, dry_run: bool) -> Result<Value> {
        anyhow::ensure!(
            !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()),
            "Tempo worklog id sayısal olmalı: {id}"
        );
        let path = format!("/rest/tempo-timesheets/4/worklogs/{id}");
        if dry_run {
            return Ok(json!({ "dry_run": true, "method": "DELETE", "path": path }));
        }
        let url = format!("{}{path}", self.site);
        self.http
            .send_json(self.http.delete(&url).bearer_auth(&*self.token), "Tempo")
            .await?;
        Ok(json!({ "deleted": true, "id": id }))
    }

    /// Mevcut Tempo worklog kaydını günceller: kayıt okunur, yalnız verilen alanlar
    /// (gün/saat, süre, yorum, öznitelik) değiştirilir, geri kalanı korunur.
    pub async fn update_worklog(&self, req: &UpdateTempoWorklog<'_>) -> Result<Value> {
        anyhow::ensure!(
            !req.id.is_empty() && req.id.bytes().all(|b| b.is_ascii_digit()),
            "Tempo worklog id sayısal olmalı: {}",
            req.id
        );
        anyhow::ensure!(
            req.date.is_some()
                || req.time_spent_seconds.is_some()
                || req.comment.is_some()
                || !req.attributes.is_empty(),
            "Güncellenecek alan yok: --date/--start, --time, --comment veya --attr verin"
        );
        let path = format!("/rest/tempo-timesheets/4/worklogs/{}", req.id);
        let existing = self.get(&path).await?;
        let worker = existing["worker"]
            .as_str()
            .or_else(|| existing["worker"]["key"].as_str())
            .or_else(|| existing["worker"]["name"].as_str())
            .ok_or_else(|| anyhow!("Kayıtta worker okunamadı (id {})", req.id))?;
        let issue_id = existing["issue"]["id"]
            .as_u64()
            .map(|n| n.to_string())
            .or_else(|| existing["issue"]["id"].as_str().map(str::to_string))
            .or_else(|| existing["originTaskId"].as_u64().map(|n| n.to_string()))
            .ok_or_else(|| anyhow!("Kayıtta issue kimliği okunamadı (id {})", req.id))?;
        let started = match req.date {
            Some(date) => tempo_started(date, req.start)?,
            None => existing["started"]
                .as_str()
                .ok_or_else(|| anyhow!("Kayıtta started okunamadı (id {})", req.id))?
                .replacen(' ', "T", 1),
        };
        let seconds = match req.time_spent_seconds {
            Some(s) => s,
            None => existing["timeSpentSeconds"]
                .as_u64()
                .ok_or_else(|| anyhow!("Kayıtta timeSpentSeconds okunamadı (id {})", req.id))?,
        };
        let comment = match req.comment {
            Some(c) => c.trim().to_string(),
            None => existing["comment"].as_str().unwrap_or("").to_string(),
        };
        let mut attributes = existing["attributes"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        if !req.attributes.is_empty() {
            if let Value::Object(changed) = self.resolve_attributes(&req.attributes, false).await? {
                attributes.extend(changed);
            }
        }
        let body = json!({
            "worker": worker,
            "originTaskId": issue_id,
            "started": started,
            "timeSpentSeconds": seconds,
            "comment": comment,
            "includeNonWorkingDays": false,
            "attributes": attributes,
        });
        if req.dry_run {
            return Ok(json!({
                "dry_run": true,
                "method": "PUT",
                "path": format!("{}{path}", self.site),
                "before": {
                    "started": existing["started"],
                    "timeSpentSeconds": existing["timeSpentSeconds"],
                    "comment": existing["comment"],
                },
                "body": body
            }));
        }
        let url = format!("{}{path}", self.site);
        self.http
            .send_json(
                self.http.put(&url).bearer_auth(&*self.token).json(&body),
                "Tempo",
            )
            .await
    }

    /// Token sahibinin Jira kullanıcı anahtarı (Tempo `worker` alanı).
    pub async fn current_worker(&self) -> Result<String> {
        let me = self.get("/rest/api/2/myself").await?;
        me["key"]
            .as_str()
            .or_else(|| me["name"].as_str())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Jira kullanıcı anahtarı okunamadı (/rest/api/2/myself)"))
    }

    pub async fn attributes(&self) -> Result<Value> {
        self.get("/rest/tempo-core/1/work-attribute").await
    }

    pub async fn search(&self, query: &WorklogSearch<'_>) -> Result<Value> {
        let from = validate_date(query.from)?;
        let to = validate_date(query.to)?;
        if from > to {
            bail!("Başlangıç günü bitiş gününden sonra olamaz: {from} > {to}");
        }
        let workers = if query.workers.is_empty() {
            vec![self.current_worker().await?]
        } else {
            query.workers.clone()
        };
        let mut body = json!({ "from": from, "to": to, "worker": workers });
        if !query.issues.is_empty() {
            body["taskKey"] = json!(query.issues);
        }
        if !query.projects.is_empty() {
            body["projectKey"] = json!(query.projects);
        }
        let data = self
            .post("/rest/tempo-timesheets/4/worklogs/search", &body)
            .await?;
        let worklogs = data
            .as_array()
            .cloned()
            .ok_or_else(|| anyhow!("Tempo worklog araması geçerli bir liste döndürmedi"))?;
        let total_seconds: u64 = worklogs
            .iter()
            .filter_map(|log| log["timeSpentSeconds"].as_u64())
            .sum();
        Ok(json!({
            "from": from,
            "to": to,
            "worker": body["worker"],
            "total_seconds": total_seconds,
            "count": worklogs.len(),
            "worklogs": worklogs
        }))
    }

    /// İsteğe bağlı öznitelikleri Tempo'nun beklediği nesneye çevirir; bilinmeyen anahtarı reddeder.
    async fn resolve_attributes(&self, pairs: &[(String, String)], exact: bool) -> Result<Value> {
        if pairs.is_empty() {
            return Ok(json!({}));
        }
        let catalog = self.attributes().await?;
        let catalog = catalog.as_array().cloned().unwrap_or_default();
        let mut out = Map::new();
        for (key, value) in pairs {
            if exact && catalog.iter().filter(|a| a["key"] == *key).count() != 1 {
                bail!("Ambiguous/missing exact Tempo attribute catalog key");
            }
            let found = catalog
                .iter()
                .find(|attr| attr["key"].as_str() == Some(key.as_str()))
                .ok_or_else(|| {
                    let known: Vec<_> = catalog.iter().filter_map(|a| a["key"].as_str()).collect();
                    anyhow!(
                        "Tempo özniteliği bulunamadı: {key}. Mevcut anahtarlar: {}",
                        known.join(", ")
                    )
                })?;
            let mut attr = json!({ "key": key, "value": value });
            if let Some(id) = found.get("id").filter(|id| !id.is_null()) {
                attr["workAttributeId"] = id.clone();
            }
            if let Some(name) = found["name"].as_str() {
                attr["name"] = json!(name);
            }
            out.insert(key.clone(), attr);
        }
        Ok(Value::Object(out))
    }

    pub async fn worklog_context(&self) -> Result<super::worklog_contract::ContextIdentity> {
        let live = self.http.exact_worklog_copy()?;
        let api = format!("{}/rest/api/2", self.site);
        let user = live
            .send_json(
                live.get(&format!("{api}/myself")).bearer_auth(&*self.token),
                "Tempo",
            )
            .await
            .map_err(super::worklog_contract::exact_read_error)?;
        super::worklog_contract::identity(live.profile_name(), &api, &user)
    }

    pub async fn exact_add_worklog(
        &self,
        req: &AddTempoWorklog<'_>,
        binding: &super::worklog_contract::Binding,
        observe_only: bool,
    ) -> Result<Value> {
        anyhow::ensure!(
            !req.dry_run && req.worker.is_none(),
            "Exact worklog requires authenticated worker and TED preview"
        );
        use super::worklog_contract::{
            actor_fact, fact, issue_fact, started_fact, tempo_started_value, Binding, Payload,
        };
        let marker = req.idempotency_key.context("Exact Tempo marker required")?;
        anyhow::ensure!(
            req.time_spent_seconds.is_multiple_of(60)
                && super::worktime::validate_date(req.date)? == req.date
                && super::worktime::validate_clock(req.start)? == req.start
                && marker == format!("[ted:{}:{}]", req.date, req.issue),
            "Invalid exact Tempo payload"
        );
        let mut attributes = req.attributes.clone();
        attributes.sort();
        binding.verify(&Payload {
            backend: "tempo",
            context: &binding.context,
            issue: req.issue,
            date: req.date,
            start: req.start,
            utc_offset: "",
            minutes: req.time_spent_seconds / 60,
            comment: req.comment.unwrap_or(""),
            attributes: &attributes,
            marker,
        })?;
        let live = match self.http.exact_worklog_copy() {
            Ok(live) => live,
            Err(_) => {
                return Ok(binding.no_dispatch(
                    "tempo",
                    req.issue,
                    "Exact Tempo transport unavailable before dispatch",
                ))
            }
        };
        let client = TempoClient {
            http: &live,
            site: self.site.clone(),
            token: self.token.clone(),
        };
        if let Some(out) = binding.check_context(client.worklog_context().await, "tempo", req.issue)
        {
            return Ok(out);
        }
        let exact = AddTempoWorklog {
            issue: req.issue,
            date: req.date,
            start: req.start,
            time_spent_seconds: req.time_spent_seconds,
            comment: req.comment,
            worker: Some(&binding.context.actor),
            attributes: req.attributes.clone(),
            idempotency_key: req.idempotency_key,
            dry_run: false,
        };
        let prepared = match client.prepare_worklog(&exact, true).await {
            Ok(prepared) => prepared,
            Err(err) => {
                // A typed 429 during read-only preflight is equally safe to retry.
                // No other transport/process error is classified from its text.
                if err
                    .downcast_ref::<crate::client::HttpStatusError>()
                    .is_some_and(|e| e.status == 429)
                {
                    return binding.rate_limit("tempo", req.issue, err);
                }
                return Ok(binding.no_dispatch(
                    "tempo",
                    req.issue,
                    &Binding::preflight_message(&err),
                ));
            }
        };
        if observe_only && matches!(&prepared, PreparedWorklog::Ready { .. }) {
            let mut out = binding.report("tempo", req.issue, "blocked");
            out["blocked_reason"] = json!("existing_marker_conflict");
            out["message"]=json!("Previously conflicting marker not present; absence cannot authorize a new creation POST");
            return Ok(out);
        }
        match client.dispatch_worklog(&exact, prepared, true).await {
            Ok(data) if data["blocked"] == true => {
                let mut out = binding.report("tempo", req.issue, "blocked");
                out["blocked_reason"] =
                    json!(if data["blocked_reason"] == "existing_marker_conflict" {
                        "existing_marker_conflict"
                    } else {
                        "ambiguous_search"
                    });
                out["message"] = json!("Tempo search row comment/scope/start is missing, null or invalid; no creation POST sent. Recheck exact payload after verifying remote evidence");
                Ok(out)
            }
            Ok(data) if data["skipped"] == true => {
                // Search is scoped to exact current worker/issue/date. Mere
                // marker occurrence is not proof of identical submitted facts.
                let existing = &data["existing"];
                let comment = if req.comment.unwrap_or("").trim().is_empty() {
                    marker.to_owned()
                } else {
                    format!("{}\n\n{marker}", req.comment.unwrap().trim())
                };
                let started = tempo_started(req.date, req.start)?;
                let worker = existing["worker"]
                    .as_str()
                    .or_else(|| existing["worker"]["key"].as_str())
                    .or_else(|| existing["worker"]["name"].as_str());
                let attrs = existing["attributes"].as_object();
                let attributes_match = if req.attributes.is_empty() {
                    attrs.is_some_and(|a| a.is_empty())
                } else {
                    attrs.is_some_and(|a| a.len() == req.attributes.len())
                        && req
                            .attributes
                            .iter()
                            .all(|(k, v)| existing["attributes"][k]["value"] == *v)
                };
                let equal = worker == Some(binding.context.actor.as_str())
                    && attributes_match
                    && existing["issue"]["key"] == req.issue
                    && existing["timeSpentSeconds"] == req.time_spent_seconds
                    && tempo_started_value(&started).is_some_and(|t| {
                        existing["started"].as_str().and_then(tempo_started_value) == Some(t)
                    })
                    && existing["comment"] == comment
                    && data["duplicate_count"] == 1;
                if let Some(id) = super::worklog_contract::positive_id(&existing["tempoWorklogId"])
                    .filter(|_| equal)
                {
                    // The Jira key is mutable. Before treating an existing
                    // Tempo row as positive evidence, resolve the current
                    // exact issue ID and verify any IDs supplied by the row.
                    // No creation POST occurs on this path, even if lookup fails.
                    let stable_id = client.exact_issue_id(req.issue).await;
                    match stable_id {
                        Ok(stable_id) if issue_fact(existing, req.issue, &stable_id).is_ok() => {
                            let mut out = binding.report("tempo", req.issue, "observed");
                            out["receipt_id"] = json!(id);
                            return Ok(out);
                        }
                        other => {
                            let mut out = binding.report("tempo", req.issue, "blocked");
                            out["blocked_reason"] = json!("existing_marker_conflict");
                            out["message"]=json!(match other {
                                Err(err)=>format!("Existing marker issue identity could not be verified; no creation POST: {}",Binding::preflight_message(&err)),
                                Ok(_)=>"Existing marker has contradictory or malformed issue ID; no creation POST".into(),
                            });
                            return Ok(out);
                        }
                    }
                }
                let mut out = binding.report("tempo", req.issue, "blocked");
                out["blocked_reason"] = json!("existing_marker_conflict");
                out["message"]=json!("Existing Tempo marker is ambiguous or payload differs; no post, reconcile existing record");
                Ok(out)
            }
            Ok(data) => {
                let rows = data["created"]
                    .as_array()
                    .filter(|rows| rows.len() == 1)
                    .context("Tempo response not one created record; reconcile")?;
                let row = &rows[0];
                actor_fact(row, "worker", &binding.context.actor)?;
                actor_fact(row, "author", &binding.context.actor)?;
                issue_fact(
                    row,
                    req.issue,
                    data["issue_id"]
                        .as_str()
                        .context("Missing exact issue ID")?,
                )?;
                fact(row, "timeSpentSeconds", &json!(req.time_spent_seconds))?;
                started_fact(row, &tempo_started(req.date, req.start)?, false)?;
                let comment = if req.comment.unwrap_or("").is_empty() {
                    marker.to_owned()
                } else {
                    format!("{}\n\n{marker}", req.comment.unwrap())
                };
                fact(row, "comment", &json!(comment))?;
                if let Some(attrs) = row.get("attributes") {
                    anyhow::ensure!(
                        attrs
                            .as_object()
                            .is_some_and(|a| a.len() == req.attributes.len())
                            && req.attributes.iter().all(|(k, v)| attrs[k]["value"] == *v),
                        "Contradictory Tempo attributes"
                    );
                }
                let id = super::worklog_contract::positive_id(&row["tempoWorklogId"])
                    .context("Tempo response lacks positive receipt ID; reconcile")?;
                let mut out = binding.report("tempo", req.issue, "confirmed");
                out["receipt_id"] = json!(id);
                Ok(out)
            }
            Err(err) => binding.rate_limit("tempo", req.issue, err),
        }
    }

    async fn exact_issue_id(&self, key: &str) -> Result<String> {
        let issue = self
            .get(&format!(
                "/rest/api/2/issue/{}?fields=summary",
                path_segment(key)
            ))
            .await
            .context("Exact Jira issue lookup failed before dispatch")?;
        anyhow::ensure!(
            issue["key"] == key,
            "Jira returned a different or missing issue key"
        );
        super::worklog_contract::positive_id(&issue["id"])
            .filter(|id| id.parse::<u64>().is_ok_and(|n| n.to_string() == *id))
            .context("Invalid exact Jira issue ID")
    }

    pub async fn add_worklog(&self, req: &AddTempoWorklog<'_>) -> Result<Value> {
        let prepared = self.prepare_worklog(req, false).await?;
        self.dispatch_worklog(req, prepared, false).await
    }
    async fn prepare_worklog(
        &self,
        req: &AddTempoWorklog<'_>,
        exact: bool,
    ) -> Result<PreparedWorklog> {
        let started = tempo_started(req.date, req.start)?;
        let worker = match req.worker {
            Some(worker) => worker.to_string(),
            None => self.current_worker().await?,
        };
        let mut disambiguated_issue_id = None;
        let marker = req
            .idempotency_key
            .map(str::trim)
            .filter(|key| !key.is_empty());
        if let Some(marker) = marker {
            let existing = self
                .search(&WorklogSearch {
                    from: req.date,
                    to: req.date,
                    workers: vec![worker.clone()],
                    issues: vec![req.issue.to_string()],
                    projects: Vec::new(),
                })
                .await;
            let mut existing = if exact {
                existing.context("Tempo worklog search failed before dispatch")
            } else {
                existing
            }?;
            if exact {
                let rows = existing["worklogs"]
                    .as_array_mut()
                    .context("Unreadable exact Tempo search")?;
                let scoped = |log: &Value| {
                    super::worklog_contract::actor(&log["worker"]) == Some(worker.as_str())
                        && log["issue"]["key"] == req.issue
                        && log["started"]
                            .as_str()
                            .and_then(super::worklog_contract::tempo_started_value)
                            .is_some_and(|t| t.date().format("%Y-%m-%d").to_string() == req.date)
                };
                let has_marker =
                    |row: &Value| row["comment"].as_str().is_some_and(|c| c.contains(marker));
                let blocked = |seen: bool| {
                    PreparedWorklog::Complete(
                        json!({"blocked":true,"blocked_reason":if seen{"existing_marker_conflict"}else{"ambiguous_search"}}),
                    )
                };
                let mut marker_seen = rows.iter().any(has_marker);
                // Search itself has to prove scope. A missing/null comment is
                // NOT an empty comment; an explicit detail read may supply it.
                // Any other malformed field remains blocked.
                if !rows.iter().all(|log| {
                    scoped(log) && (log["comment"].is_string() || log["comment"].is_null())
                }) {
                    return Ok(blocked(marker_seen));
                }
                let missing: Vec<usize> = rows
                    .iter()
                    .enumerate()
                    .filter(|(_, log)| !log["comment"].is_string())
                    .map(|(i, _)| i)
                    .collect();
                const MAX_COMMENT_DETAILS: usize = 3;
                if missing.len() > MAX_COMMENT_DETAILS {
                    return Ok(blocked(marker_seen));
                }
                if !missing.is_empty() {
                    // DC v4 documents GET /worklogs/{worklogId} but does not
                    // describe nullable/missing response comments. Only use
                    // a positively identity-checked explicit detail comment.
                    let stable_id = match self.exact_issue_id(req.issue).await {
                        Ok(id) => id,
                        Err(_) => return Ok(blocked(marker_seen)),
                    };
                    // Keep a pin across the entire disambiguated search.
                    // Optional IDs on other visible rows cannot contradict it.
                    if rows.iter().any(|row| {
                        super::worklog_contract::issue_fact(row, req.issue, &stable_id).is_err()
                    }) {
                        return Ok(blocked(marker_seen));
                    }
                    for index in missing {
                        use super::worklog_contract::{
                            issue_fact, positive_id, tempo_started_value,
                        };
                        let row = &rows[index];
                        let Some(id) = positive_id(&row["tempoWorklogId"])
                            .filter(|id| id.parse::<u64>().is_ok_and(|n| n.to_string() == *id))
                        else {
                            return Ok(blocked(marker_seen));
                        };
                        if issue_fact(row, req.issue, &stable_id).is_err() {
                            return Ok(blocked(marker_seen));
                        }
                        let detail = match self
                            .get(&format!(
                                "/rest/tempo-timesheets/4/worklogs/{}",
                                path_segment(&id)
                            ))
                            .await
                        {
                            Ok(detail) => detail,
                            Err(_) => return Ok(blocked(marker_seen)),
                        };
                        marker_seen |= has_marker(&detail);
                        let same_start = tempo_started_value(row["started"].as_str().unwrap_or(""))
                            .is_some_and(|t| {
                                detail["started"].as_str().and_then(tempo_started_value) == Some(t)
                            });
                        if !scoped(&detail)
                            || !same_start
                            || positive_id(&detail["tempoWorklogId"]).as_deref()
                                != Some(id.as_str())
                            || issue_fact(&detail, req.issue, &stable_id).is_err()
                            || detail["timeSpentSeconds"].as_u64().is_none_or(|n| n == 0)
                            || row
                                .get("timeSpentSeconds")
                                .is_some_and(|v| v != &detail["timeSpentSeconds"])
                            || row
                                .get("attributes")
                                .is_some_and(|v| v != &detail["attributes"])
                            || !detail["comment"].is_string()
                        {
                            return Ok(blocked(marker_seen));
                        }
                        // Copy only verified explicit text, preserving search
                        // facts/IDs for the normal exact marker comparison.
                        rows[index]["comment"] = detail["comment"].clone();
                    }
                    // The fresh issue GET for any observed candidate must
                    // still agree with this pin, even if a search row omitted ID.
                    for row in rows.iter_mut() {
                        row["issue"]["id"] = json!(stable_id);
                    }
                    disambiguated_issue_id = Some(stable_id);
                }
            }
            let duplicates: Vec<&Value> = existing["worklogs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|log| log["comment"].as_str().is_some_and(|c| c.contains(marker)))
                .collect();
            if let Some(duplicate) = duplicates.first() {
                let mut report = json!({"skipped":true,"reason":"Aynı işaretli kayıt zaten var","idempotency_key":marker,"existing":duplicate});
                if exact {
                    report["duplicate_count"] = json!(duplicates.len());
                }
                return Ok(PreparedWorklog::Complete(report));
            }
        }
        let issue_id = if exact {
            let current = self.exact_issue_id(req.issue).await?;
            anyhow::ensure!(
                disambiguated_issue_id
                    .as_ref()
                    .is_none_or(|id| id == &current),
                "Jira issue identity changed during Tempo detail preflight; no creation POST"
            );
            current
        } else {
            let issue = self
                .get(&format!(
                    "/rest/api/2/issue/{}?fields=summary",
                    path_segment(req.issue)
                ))
                .await?;
            issue["id"]
                .as_str()
                .map(str::to_string)
                .or_else(|| issue["id"].as_u64().map(|id| id.to_string()))
                .ok_or_else(|| anyhow!("Jira issue kimliği okunamadı: {}", req.issue))?
        };
        let mut comment = req.comment.unwrap_or("").trim().to_string();
        if let Some(marker) = marker {
            if !comment.is_empty() {
                comment.push_str("\n\n");
            }
            comment.push_str(marker);
        }
        let attributes = self.resolve_attributes(&req.attributes, exact).await;
        let attributes = if exact {
            attributes.context("Tempo attribute lookup failed before dispatch")
        } else {
            attributes
        }?;
        let body = json!({
            "worker": worker,
            "originTaskId": issue_id,
            "started": started,
            "timeSpentSeconds": req.time_spent_seconds,
            "comment": comment,
            "includeNonWorkingDays": false,
            "attributes": attributes,
        });
        let path = "/rest/tempo-timesheets/4/worklogs";
        if req.dry_run {
            return Ok(PreparedWorklog::Complete(json!({
                "dry_run": true,
                "method": "POST",
                "path": format!("{}{path}", self.site),
                "issue": req.issue,
                "body": body
            })));
        }
        Ok(PreparedWorklog::Ready { issue_id, body })
    }
    async fn dispatch_worklog(
        &self,
        req: &AddTempoWorklog<'_>,
        prepared: PreparedWorklog,
        exact: bool,
    ) -> Result<Value> {
        let (issue_id, body) = match prepared {
            PreparedWorklog::Complete(result) => return Ok(result),
            PreparedWorklog::Ready { issue_id, body } => (issue_id, body),
        };
        let path = "/rest/tempo-timesheets/4/worklogs";
        let created = self.post(path, &body).await?;
        let mut result = json!({"issue":req.issue,"created":created});
        if exact {
            result["issue_id"] = json!(issue_id);
        }
        Ok(result)
    }
}

/// `anahtar=değer` biçimindeki öznitelik argümanlarını ayrıştırır.
pub fn parse_attribute_pairs(values: &[String]) -> Result<Vec<(String, String)>> {
    values
        .iter()
        .map(|pair| {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| anyhow!("Öznitelik anahtar=değer biçiminde olmalı: {pair}"))?;
            let (key, value) = (key.trim(), value.trim());
            if key.is_empty() || value.is_empty() {
                bail!("Öznitelik anahtarı ve değeri boş olamaz: {pair}");
            }
            Ok((key.to_string(), value.to_string()))
        })
        .collect()
}

fn attribute_pairs_from_object(args: &Value) -> Result<Vec<(String, String)>> {
    let Some(value) = args.get("attributes") else {
        return Ok(Vec::new());
    };
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("Parametre 'attributes' nesne olmalı"))?;
    object
        .iter()
        .map(|(key, value)| {
            let value = match value {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => bail!("Öznitelik değeri string veya sayı olmalı: {key}"),
            };
            Ok((key.clone(), value))
        })
        .collect()
}

#[async_trait]
impl<'a> ServiceTool for TempoClient<'a> {
    fn tool_specs() -> Vec<McpToolSpec> {
        vec![
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "tempo_worklogs",
                description: "Tempo Timesheets worklog kayıtlarını tarih aralığına göre arar (varsayılan: token sahibi).",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "from": { "type": "string", "description": "Başlangıç günü (YYYY-MM-DD)" },
                        "to": { "type": "string", "description": "Bitiş günü (YYYY-MM-DD)" },
                        "workers": { "type": "array", "items": { "type": "string" }, "description": "Jira kullanıcı anahtarları" },
                        "issues": { "type": "array", "items": { "type": "string" }, "description": "Issue anahtarları" },
                        "projects": { "type": "array", "items": { "type": "string" }, "description": "Proje anahtarları" }
                    },
                    "required": ["from", "to"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "tempo_worklog_add",
                description: "Tempo Timesheets'e worklog yazar; iş öznitelikleri ve tekrar yazımı önleyen idempotency_key destekler. dry_run ile önizler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "issue": { "type": "string", "description": "Jira issue anahtarı" },
                        "date": { "type": "string", "description": "Gün (YYYY-MM-DD)" },
                        "start": { "type": "string", "description": "Başlangıç saati (HH:MM, varsayılan 09:00)" },
                        "time": { "type": "string", "description": "Süre (örn. 90m, 1h30m)" },
                        "comment": { "type": "string" },
                        "attributes": { "type": "object", "description": "Tempo iş öznitelikleri: { \"_Account_\": \"ACC-1\" }" },
                        "worker": { "type": "string", "description": "Jira kullanıcı anahtarı (varsayılan: token sahibi)" },
                        "idempotency_key": { "type": "string", "description": "Yoruma eklenen benzersiz işaret; aynı gün ve issue'da varsa yazılmaz" },
                        "dry_run": { "type": "boolean", "default": false }
                    },
                    "required": ["issue", "date", "time"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "tempo_worklog_update",
                description: "Tempo Timesheets'teki mevcut worklog kaydını günceller (id: tempo_worklogs çıktısındaki tempoWorklogId). Kayıt okunur, yalnız verilen alanlar değişir; öznitelikler korunur. dry_run ile önizler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "tempoWorklogId" },
                        "date": { "type": "string", "description": "Yeni gün (YYYY-MM-DD)" },
                        "start": { "type": "string", "description": "Yeni başlangıç saati (HH:MM, date ile; varsayılan 09:00)" },
                        "time": { "type": "string", "description": "Yeni süre (örn. 90m, 1h30m)" },
                        "comment": { "type": "string" },
                        "attributes": { "type": "object", "description": "Değişecek iş öznitelikleri (anahtar: değer)" },
                        "dry_run": { "type": "boolean" }
                    },
                    "required": ["id"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "tempo_worklog_delete",
                description: "Tempo Timesheets worklog kaydını siler (id: tempo_worklogs çıktısındaki tempoWorklogId). dry_run ile önizler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "tempoWorklogId" },
                        "dry_run": { "type": "boolean" }
                    },
                    "required": ["id"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "tempo_attributes",
                description: "Tempo iş özniteliklerini (anahtar, ad, tip, zorunluluk) listeler.",
                input_schema: json!({ "type": "object", "properties": {} }),
            },
        ]
    }

    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value> {
        match tool_name {
            "tempo_worklogs" => {
                self.search(&WorklogSearch {
                    from: req_str(args, "from")?,
                    to: req_str(args, "to")?,
                    workers: opt_string_array(args, "workers")?,
                    issues: opt_string_array(args, "issues")?,
                    projects: opt_string_array(args, "projects")?,
                })
                .await
            }
            "tempo_worklog_add" => {
                self.add_worklog(&AddTempoWorklog {
                    issue: req_str(args, "issue")?,
                    date: req_str(args, "date")?,
                    start: opt_str(args, "start").unwrap_or("09:00"),
                    time_spent_seconds: parse_duration_seconds(req_str(args, "time")?)?,
                    comment: opt_str(args, "comment"),
                    attributes: attribute_pairs_from_object(args)?,
                    worker: opt_str(args, "worker"),
                    idempotency_key: opt_str(args, "idempotency_key"),
                    dry_run: opt_bool(args, "dry_run"),
                })
                .await
            }
            "tempo_worklog_update" => {
                let seconds = match opt_str(args, "time") {
                    Some(t) => Some(parse_duration_seconds(t)?),
                    None => None,
                };
                self.update_worklog(&UpdateTempoWorklog {
                    id: req_str(args, "id")?,
                    date: opt_str(args, "date"),
                    start: opt_str(args, "start").unwrap_or("09:00"),
                    time_spent_seconds: seconds,
                    comment: opt_str(args, "comment"),
                    attributes: attribute_pairs_from_object(args)?,
                    dry_run: opt_bool(args, "dry_run"),
                })
                .await
            }
            "tempo_worklog_delete" => {
                self.delete_worklog(req_str(args, "id")?, opt_bool(args, "dry_run"))
                    .await
            }
            "tempo_attributes" => self.attributes().await,
            _ => Err(anyhow!("Bilinmeyen Tempo aracı: {tool_name}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_pairs_require_key_and_value() {
        let pairs =
            parse_attribute_pairs(&["_Account_=ACC-1".into(), " _Team_ = 6 ".into()]).unwrap();
        assert_eq!(pairs[0], ("_Account_".into(), "ACC-1".into()));
        assert_eq!(pairs[1], ("_Team_".into(), "6".into()));
        assert!(parse_attribute_pairs(&["novalue".into()]).is_err());
        assert!(parse_attribute_pairs(&["=x".into()]).is_err());
        let from_object =
            attribute_pairs_from_object(&json!({"attributes": {"_Team_": 6}})).unwrap();
        assert_eq!(from_object, vec![("_Team_".to_string(), "6".to_string())]);
        assert!(attribute_pairs_from_object(&json!({"attributes": {"_Team_": true}})).is_err());
    }
}
