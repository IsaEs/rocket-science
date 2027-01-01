use crate::client::{normalize_api_base, RadarHttp};
use crate::config::ServiceEndpoint;
use crate::tools::bitbucket::jira_keys;
use crate::tools::worktime::{jira_started, parse_duration_seconds, validate_date};
use crate::tools::{
    opt_bool, opt_object, opt_str, opt_string_array, opt_u32, path_segment, req_str, McpToolSpec,
    ServiceTool,
};
use anyhow::{anyhow, ensure, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use zeroize::Zeroizing;

pub struct CreateIssueRequest<'a> {
    pub project: &'a str,
    pub summary: &'a str,
    pub description: &'a str,
    pub issue_type: &'a str,
    pub priority: Option<&'a str>,
    pub labels: &'a [String],
    pub parent: Option<&'a str>,
    pub assignee: Option<&'a str>,
    /// Extra Jira `fields` (e.g. `customfield_10010`), merged into the body.
    pub extra_fields: Option<&'a Map<String, Value>>,
    pub dry_run: bool,
}

/// Jira sayfa boyutu üst sınırı (sunucular genelde 100'e kırpar).
pub const SEARCH_PAGE_SIZE: u32 = 100;
/// `--all` için güvenlik sınırı.
pub const SEARCH_ALL_CAP: u32 = 5000;

/// Merges `extra` into `fields`; a field given twice is an error.
pub fn merge_extra_fields(fields: &mut Value, extra: Option<&Map<String, Value>>) -> Result<()> {
    let Some(extra) = extra else {
        return Ok(());
    };
    let target = fields
        .as_object_mut()
        .ok_or_else(|| anyhow!("Jira fields bir JSON nesnesi olmalı"))?;
    for (id, value) in extra {
        if id.trim().is_empty() {
            anyhow::bail!("Boş Jira alan adı");
        }
        if target.contains_key(id) {
            anyhow::bail!("Jira alanı iki kez verildi: {id} (hem seçenek hem --fields)");
        }
        target.insert(id.clone(), value.clone());
    }
    Ok(())
}

/// Parses a `--fields` JSON object.
pub fn parse_fields_object(text: &str) -> Result<Map<String, Value>> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => {
            anyhow::bail!("--fields bir JSON nesnesi olmalı (örn. {{\"customfield_10010\": 5}})")
        }
        Err(e) => anyhow::bail!("Geçersiz --fields JSON: {e}"),
    }
}

pub struct AddWorklogRequest<'a> {
    pub key: &'a str,
    /// Jira biçimi: `YYYY-MM-DDTHH:MM:SS.sss+HHMM`
    pub started: &'a str,
    pub time_spent_seconds: u64,
    pub comment: Option<&'a str>,
    pub dry_run: bool,
}

pub struct UpdateWorklogRequest<'a> {
    pub key: &'a str,
    pub id: &'a str,
    pub started: Option<&'a str>,
    pub time_spent_seconds: Option<u64>,
    pub comment: Option<&'a str>,
    pub dry_run: bool,
}

pub struct JiraClient<'a> {
    http: &'a RadarHttp,
    api_base: String,
    token: Zeroizing<String>,
}

impl<'a> JiraClient<'a> {
    pub fn new(http: &'a RadarHttp, cfg: &ServiceEndpoint) -> Result<Self> {
        let base_url = cfg.base_url("Jira")?;
        let api_base = normalize_api_base(&base_url, "/rest/api/2");
        let token = cfg.resolved_token()?;
        Ok(Self {
            http,
            api_base,
            token,
        })
    }

    /// JQL search over several pages. `limit` results from `start` (or up to
    /// [`SEARCH_ALL_CAP`] with `all`). The result keeps Jira's shape (`startAt`,
    /// `total`, `issues`) and says whether it is complete: `complete` is true
    /// only when nothing after the returned issues remains and no page failed.
    /// A failure after the first page returns what was read with `error` set.
    pub async fn search_paged(
        &self,
        jql: &str,
        fields: Option<&str>,
        start: u32,
        limit: u32,
        all: bool,
    ) -> Result<Value> {
        let fields = fields.unwrap_or("summary,status,assignee,priority,updated");
        let wanted = if all {
            SEARCH_ALL_CAP
        } else {
            limit.clamp(1, SEARCH_ALL_CAP)
        };
        let endpoint = format!("{}/search", self.api_base);
        let mut issues: Vec<Value> = Vec::new();
        let mut total: Option<u64> = None;
        let mut pages = 0u32;
        let mut error = None;
        let mut cursor = u64::from(start);
        while (issues.len() as u32) < wanted {
            let size = (wanted - issues.len() as u32).min(SEARCH_PAGE_SIZE);
            let req = self.http.get(&endpoint).bearer_auth(&*self.token).query(&[
                ("jql", jql),
                ("startAt", &cursor.to_string()),
                ("maxResults", &size.to_string()),
                ("fields", fields),
            ]);
            let page = match self.http.send_json(req, "Jira").await {
                Ok(page) => page,
                Err(e) if pages == 0 => return Err(e),
                Err(e) => {
                    error = Some(format!("{e:#}"));
                    break;
                }
            };
            pages += 1;
            total = page["total"].as_u64().or(total);
            let batch = page["issues"].as_array().cloned().unwrap_or_default();
            if batch.is_empty() {
                break;
            }
            let short = (batch.len() as u32) < size;
            cursor += batch.len() as u64;
            issues.extend(batch);
            // Without `total`, a short page is the last one.
            if total.map_or(short, |t| cursor >= t) {
                break;
            }
        }
        issues.truncate(wanted as usize);
        let end = u64::from(start) + issues.len() as u64;
        let remaining = total.map(|t| t.saturating_sub(end));
        let complete = error.is_none() && remaining == Some(0);
        Ok(json!({
            "startAt": start,
            "maxResults": wanted,
            "total": total,
            "issues": issues,
            "returned": issues.len(),
            "pages": pages,
            "complete": complete,
            "next_start": if complete { Value::Null } else { json!(end) },
            "error": error,
        }))
    }

    /// Read-only evidence of field names and presence against one complete, fresh
    /// create screen. This is not schema/allowed-value validation or authorization.
    pub async fn create_check(&self, project: &str, issue_type: &str, fields: &Value) -> Value {
        let result = async {
            // Do not use a stale cache or follow redirects to an unintended site.
            // The same configured TLS, proxy and timeout policy is preserved.
            let live = self.http.exact_worklog_copy()?;
            let exact = JiraClient {
                http: &live,
                api_base: self.api_base.clone(),
                token: self.token.clone(),
            };
            exact.create_fields(project, issue_type).await
        }
        .await;
        match result {
            Ok(meta) => meta.check(fields),
            Err(e) => {
                json!({"checked":false,"ok":false,"metadata_complete":false,"error":format!("{e:#}")})
            }
        }
    }

    /// Like [`Self::create_check`] for an update, against the issue's editmeta.
    pub async fn update_check(&self, key: &str, fields: &Value) -> Value {
        match self.edit_metadata(key).await {
            Ok(meta) => {
                let meta: Vec<(String, String, bool)> = meta["fields"]
                    .as_object()
                    .map(|m| {
                        m.iter()
                            .map(|(id, f)| {
                                (
                                    id.clone(),
                                    f["name"].as_str().unwrap_or(id).to_string(),
                                    false,
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                field_check(&meta, fields, false)
            }
            Err(e) => json!({ "checked": false, "error": format!("{e:#}") }),
        }
    }

    /// Never read partial or ambiguous create metadata as proof of field absence.
    /// Only a definite 404/405 on the new type-list endpoint permits the old,
    /// expanded metadata endpoint. The client passed here has no redirects/cache.
    async fn create_fields(&self, project: &str, issue_type: &str) -> Result<CreateMetadata> {
        let types_url = format!(
            "{}/issue/createmeta/{}/issuetypes",
            self.api_base,
            path_segment(project)
        );
        let types = self
            .metadata_get(
                self.http
                    .get(&types_url)
                    .bearer_auth(&*self.token)
                    .query(&[("maxResults", "200")]),
            )
            .await;
        match types {
            Ok(data) => {
                let list = complete_meta_page(&data, 200)?;
                let mut ids = std::collections::BTreeSet::new();
                for row in list {
                    ensure!(
                        ids.insert(meta_issue_id(row)?),
                        "Duplicate Jira issue type ID"
                    );
                    meta_name(row)?;
                }
                let matching: Vec<_> = list
                    .iter()
                    .filter(|t| {
                        t["name"]
                            .as_str()
                            .is_some_and(|n| n.eq_ignore_ascii_case(issue_type))
                    })
                    .collect();
                ensure!(
                    matching.len() == 1,
                    "Expected exactly one Jira create issue type"
                );
                let selected = matching[0];
                let id = meta_issue_id(selected)?;
                let fields_url = format!("{types_url}/{}", path_segment(id));
                let data = self
                    .metadata_get(
                        self.http
                            .get(&fields_url)
                            .bearer_auth(&*self.token)
                            .query(&[("maxResults", "500")]),
                    )
                    .await?;
                let rows = complete_meta_page(&data, 500)?;
                CreateMetadata::new(
                    selected,
                    rows.iter()
                        .map(|f| CreateField::new(f["fieldId"].as_str().unwrap_or_default(), f))
                        .collect::<Result<Vec<_>>>()?,
                )
            }
            Err(e)
                if e.downcast_ref::<crate::client::HttpStatusError>()
                    .is_some_and(|error| matches!(error.status, 404 | 405)) =>
            {
                let legacy_url = format!("{}/issue/createmeta", self.api_base);
                let data =
                    self.metadata_get(self.http.get(&legacy_url).bearer_auth(&*self.token).query(
                        &[
                            ("projectKeys", project),
                            ("issuetypeNames", issue_type),
                            ("expand", "projects.issuetypes.fields"),
                        ],
                    ))
                    .await?;
                ensure!(
                    data["_radar_cache"]["status"] != "stale",
                    "Stale Jira create metadata"
                );
                ensure!(
                    [
                        "startAt",
                        "maxResults",
                        "total",
                        "isLast",
                        "isLastPage",
                        "nextPage",
                        "nextPageStart"
                    ]
                    .iter()
                    .all(|name| data.get(name).is_none()),
                    "Unexpected paging markers on expanded Jira create metadata"
                );
                let projects = data["projects"]
                    .as_array()
                    .context("Missing Jira create projects")?;
                ensure!(
                    projects.len() == 1 && projects[0]["key"] == project,
                    "Ambiguous Jira create project"
                );
                let types = projects[0]["issuetypes"]
                    .as_array()
                    .context("Missing Jira create issue types")?;
                ensure!(
                    types.len() == 1 && meta_name(&types[0])?.eq_ignore_ascii_case(issue_type),
                    "Ambiguous Jira create issue type"
                );
                let fields = types[0]["fields"]
                    .as_object()
                    .context("Missing Jira create fields")?;
                ensure!(fields.len() <= 500, "Oversized Jira create field metadata");
                CreateMetadata::new(
                    &types[0],
                    fields
                        .iter()
                        .map(|(id, v)| CreateField::new(id, v))
                        .collect::<Result<Vec<_>>>()?,
                )
            }
            Err(e) => Err(e).context("Exact Jira create metadata unavailable"),
        }
    }

    async fn metadata_get(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        // Allowed-value arrays can be large. Bound decoded bytes, not just the
        // requested metadata row count, and don't emit the raw response.
        let body = self
            .http
            .send_bounded_text(request, "Jira", 8 * 1024 * 1024)
            .await?;
        strict_meta_json(&body)
    }

    pub async fn view_issue(&self, key: &str) -> Result<Value> {
        self.view_issue_with_extra_fields(key, None).await
    }

    pub async fn view_issue_with_extra_fields(
        &self,
        key: &str,
        extra_fields: Option<&str>,
    ) -> Result<Value> {
        let mut fields = "summary,status,assignee,reporter,priority,description,comment,subtasks,issuelinks,created,updated,labels,parent".to_string();
        if let Some(extra) = extra_fields {
            if extra.split(',').any(|field| {
                field.is_empty()
                    || !field
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            }) {
                anyhow::bail!("Jira extra fields must be comma-separated field IDs");
            }
            fields.push(',');
            fields.push_str(extra);
        }
        let endpoint = format!("{}/issue/{}", self.api_base, path_segment(key));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("fields", fields)]);
        self.http.send_json(req, "Jira").await
    }

    pub async fn add_comment(&self, key: &str, text: &str) -> Result<Value> {
        let endpoint = format!("{}/issue/{}/comment", self.api_base, path_segment(key));
        let req = self
            .http
            .post(&endpoint)
            .bearer_auth(&*self.token)
            .json(&json!({ "body": text }));
        self.http.send_json(req, "Jira").await
    }

    pub async fn create_issue(&self, issue: &CreateIssueRequest<'_>) -> Result<Value> {
        let (endpoint, body) = self.create_body(issue)?;
        if issue.dry_run {
            let check = self
                .create_check(issue.project, issue.issue_type, &body["fields"])
                .await;
            return Ok(json!({
                "dry_run": true, "method": "POST", "path": endpoint, "body": body, "check": check
            }));
        }
        let req = self
            .http
            .post(&endpoint)
            .bearer_auth(&*self.token)
            .json(&body);
        self.http.send_json(req, "Jira").await
    }

    fn create_body(&self, issue: &CreateIssueRequest<'_>) -> Result<(String, Value)> {
        let mut fields = json!({
            "project": { "key": issue.project },
            "summary": issue.summary,
            "issuetype": { "name": issue.issue_type },
        });
        // Empty values are left out: Jira rejects fields missing from the screen.
        if !issue.description.is_empty() {
            fields["description"] = json!(issue.description);
        }
        if !issue.labels.is_empty() {
            fields["labels"] = json!(issue.labels);
        }
        if let Some(priority) = issue.priority {
            fields["priority"] = json!({ "name": priority });
        }
        if let Some(parent) = issue.parent {
            fields["parent"] = json!({ "key": parent });
        }
        if let Some(assignee) = issue.assignee {
            fields["assignee"] = json!({ "name": assignee });
        }
        merge_extra_fields(&mut fields, issue.extra_fields)?;
        let endpoint = format!("{}/issue", self.api_base);
        Ok((endpoint, json!({ "fields": fields })))
    }

    /// `dry_run` returns the request and a field check instead of writing.
    pub async fn update_issue_with(
        &self,
        key: &str,
        fields: Value,
        dry_run: bool,
    ) -> Result<Value> {
        let object = fields
            .as_object()
            .filter(|fields| !fields.is_empty())
            .ok_or_else(|| anyhow!("Güncellenecek en az bir Jira alanı belirtilmeli"))?;
        let endpoint = format!("{}/issue/{}", self.api_base, path_segment(key));
        if dry_run {
            let check = self.update_check(key, &fields).await;
            return Ok(json!({
                "dry_run": true, "method": "PUT", "path": endpoint,
                "body": { "fields": object }, "check": check
            }));
        }
        let req = self
            .http
            .put(&endpoint)
            .bearer_auth(&*self.token)
            .json(&json!({ "fields": object }));
        self.http.send_json(req, "Jira").await?;
        Ok(json!({ "issue": key, "updated_fields": object.keys().collect::<Vec<_>>() }))
    }

    pub async fn assign_issue(&self, key: &str, username: &str) -> Result<Value> {
        let endpoint = format!("{}/issue/{}/assignee", self.api_base, path_segment(key));
        let req = self
            .http
            .put(&endpoint)
            .bearer_auth(&*self.token)
            .json(&json!({ "name": username }));
        self.http.send_json(req, "Jira").await?;
        Ok(json!({ "issue": key, "assignee": username }))
    }

    pub async fn subtasks(&self, key: &str) -> Result<Value> {
        let endpoint = format!("{}/issue/{}", self.api_base, path_segment(key));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("fields", "subtasks")]);
        let data = self.http.send_json(req, "Jira").await?;
        Ok(json!({
            "issue": key,
            "subtasks": data["fields"]["subtasks"].as_array().cloned().unwrap_or_default()
        }))
    }

    pub async fn transitions(&self, key: &str) -> Result<Value> {
        let endpoint = format!("{}/issue/{}/transitions", self.api_base, path_segment(key));
        self.http
            .send_json(self.http.get(&endpoint).bearer_auth(&*self.token), "Jira")
            .await
    }

    /// Status changes of an issue. `last_id` is the newest entry of any kind: Jira's entry ids
    /// only grow, so a later change is recognised without comparing clocks. `complete` is false
    /// when Jira left entries out; then a missing change proves nothing.
    pub async fn status_history(&self, key: &str) -> Result<Value> {
        let endpoint = format!("{}/issue/{}", self.api_base, path_segment(key));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("fields", "status"), ("expand", "changelog")]);
        status_changes(&self.http.send_json(req, "Jira").await?)
            .with_context(|| format!("Jira statü geçmişi okunamadı ({key})"))
    }

    pub async fn edit_metadata(&self, key: &str) -> Result<Value> {
        let endpoint = format!("{}/issue/{}/editmeta", self.api_base, path_segment(key));
        self.http
            .send_json(self.http.get(&endpoint).bearer_auth(&*self.token), "Jira")
            .await
    }

    pub async fn edit_metadata_filtered(&self, key: &str, search: &str) -> Result<Value> {
        let mut data = self.edit_metadata(key).await?;
        let fields = data["fields"]
            .as_object_mut()
            .ok_or_else(|| anyhow!("Jira editmeta alanları okunamadı ({key})"))?;
        let search = search.to_lowercase();
        fields.retain(|id, field| {
            id.to_lowercase().contains(&search)
                || field["name"]
                    .as_str()
                    .is_some_and(|name| name.to_lowercase().contains(&search))
        });
        Ok(data)
    }

    /// Jira'nın development panelindeki (Bitbucket) commit'leri düz bir liste olarak getirir.
    /// `from`/`to` verilirse commit'ler `authorTimestamp` gününe göre süzülür.
    pub async fn issue_commits(
        &self,
        key: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<Value> {
        let from = from.map(validate_date).transpose()?;
        let to = to.map(validate_date).transpose()?;
        let data = self.dev_status(key, "repository").await?;
        Ok(carry_stale_marker(
            json!({ "issue": key, "commits": flatten_dev_commits(&data, from, to) }),
            &data,
        ))
    }

    /// Jira'nın development panelindeki (Bitbucket) pull request'leri getirir; durumdan
    /// bağımsız (OPEN, MERGED, DECLINED) hepsi döner, en son güncellenen başta.
    pub async fn issue_prs(&self, key: &str) -> Result<Value> {
        let data = self.dev_status(key, "pullrequest").await?;
        Ok(carry_stale_marker(
            json!({ "issue": key, "pull_requests": flatten_dev_prs(&data) }),
            &data,
        ))
    }

    async fn dev_status(&self, key: &str, data_type: &str) -> Result<Value> {
        let endpoint = format!("{}/issue/{}", self.api_base, path_segment(key));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("fields", "summary")]);
        let issue = self.http.send_json(req, "Jira").await?;
        let issue_stale = issue["_radar_cache"]["status"] == "stale";
        let id = issue["id"]
            .as_str()
            .ok_or_else(|| anyhow!("Jira issue id okunamadı ({key})"))?;
        let root = self.api_base.trim_end_matches("/rest/api/2");
        let endpoint = format!("{root}/rest/dev-status/1.0/issue/detail");
        let req = self.http.get(&endpoint).bearer_auth(&*self.token).query(&[
            ("issueId", id),
            ("applicationType", "stash"),
            ("dataType", data_type),
        ]);
        let mut data = self.http.send_json(req, "Jira").await?;
        // A stale id lookup taints the whole answer, like a stale panel does.
        if issue_stale {
            if let Value::Object(object) = &mut data {
                object.insert("_radar_cache".to_string(), json!({ "status": "stale" }));
            }
        }
        Ok(data)
    }

    /// Issue worklog kayıtlarını getirir; tarih aralığı verilirse `started` gününe göre süzer.
    pub async fn worklogs(&self, key: &str, from: Option<&str>, to: Option<&str>) -> Result<Value> {
        let from = from.map(validate_date).transpose()?;
        let to = to.map(validate_date).transpose()?;
        let endpoint = format!("{}/issue/{}/worklog", self.api_base, path_segment(key));
        let data = self
            .http
            .send_json(self.http.get(&endpoint).bearer_auth(&*self.token), "Jira")
            .await?;
        let worklogs: Vec<Value> = data["worklogs"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|log| {
                let day = log["started"].as_str().and_then(|s| s.get(0..10));
                match day {
                    Some(day) => {
                        from.is_none_or(|from| day >= from) && to.is_none_or(|to| day <= to)
                    }
                    None => from.is_none() && to.is_none(),
                }
            })
            .collect();
        let total_seconds: u64 = worklogs
            .iter()
            .filter_map(|log| log["timeSpentSeconds"].as_u64())
            .sum();
        Ok(json!({
            "issue": key,
            "total_seconds": total_seconds,
            "count": worklogs.len(),
            "worklogs": worklogs
        }))
    }

    /// Jira'ya yerel worklog ekler. Kalan tahmin değiştirilmez (`adjustEstimate=leave`).
    pub async fn worklog_context(&self) -> Result<super::worklog_contract::ContextIdentity> {
        let live = self.http.exact_worklog_copy()?;
        let user = live
            .send_json(
                live.get(&format!("{}/myself", self.api_base))
                    .bearer_auth(&*self.token),
                "Jira",
            )
            .await
            .map_err(super::worklog_contract::exact_read_error)?;
        super::worklog_contract::identity(live.profile_name(), &self.api_base, &user)
    }

    pub async fn exact_add_worklog(
        &self,
        worklog: &AddWorklogRequest<'_>,
        binding: &super::worklog_contract::Binding,
    ) -> Result<Value> {
        use super::worklog_contract::{
            actor_fact, fact, issue_fact, positive_id, started_fact, Binding, Payload,
        };
        anyhow::ensure!(
            !worklog.dry_run && worklog.time_spent_seconds.is_multiple_of(60),
            "Use the TED exact preview"
        );
        let started = worklog.started;
        let date = started.get(..10).context("Exact Jira date")?;
        let start = started.get(11..16).context("Exact Jira start")?;
        let offset = format!(
            "{}:{}",
            started.get(23..26).context("Exact Jira offset")?,
            started.get(26..28).context("Exact Jira offset")?
        );
        anyhow::ensure!(
            super::worktime::jira_started(date, start, &offset)? == started,
            "Invalid exact Jira start"
        );
        binding.verify(&Payload {
            backend: "jira",
            context: &binding.context,
            issue: worklog.key,
            date,
            start,
            utc_offset: &offset,
            minutes: worklog.time_spent_seconds / 60,
            comment: worklog.comment.unwrap_or(""),
            attributes: &[],
            marker: "",
        })?;
        let live = match self.http.exact_worklog_copy() {
            Ok(live) => live,
            Err(_) => {
                return Ok(binding.no_dispatch(
                    "jira",
                    worklog.key,
                    "Exact Jira transport unavailable before dispatch",
                ))
            }
        };
        let exact = JiraClient {
            http: &live,
            api_base: self.api_base.clone(),
            token: self.token.clone(),
        };
        if let Some(out) = binding.check_context(exact.worklog_context().await, "jira", worklog.key)
        {
            return Ok(out);
        }
        let issue = live
            .send_json(
                live.get(&format!(
                    "{}/issue/{}?fields=summary",
                    self.api_base,
                    path_segment(worklog.key)
                ))
                .bearer_auth(&*self.token),
                "Jira",
            )
            .await;
        if let Err(err) = &issue {
            return Ok(binding.no_dispatch("jira", worklog.key, &Binding::preflight_message(err)));
        }
        let issue_id = match issue {
            Ok(data) if data["key"] == worklog.key => positive_id(&data["id"])
                .filter(|id| id.parse::<u64>().is_ok_and(|n| n.to_string() == *id)),
            _ => None,
        };
        let Some(issue_id) = issue_id else {
            return Ok(binding.no_dispatch(
                "jira",
                worklog.key,
                "Exact Jira issue identity unavailable",
            ));
        };
        // The reviewed key is a mutable alias. Dispatch to the exact numeric
        // issue ID from the fresh identity check, while the confirmation and
        // returned receipt still refer to the reviewed key.
        match exact.add_worklog_to(&issue_id, worklog).await {
            Ok(data) => {
                actor_fact(&data, "author", &binding.context.actor)?;
                actor_fact(&data, "worker", &binding.context.actor)?;
                issue_fact(&data, worklog.key, &issue_id)?;
                fact(
                    &data,
                    "timeSpentSeconds",
                    &json!(worklog.time_spent_seconds),
                )?;
                started_fact(&data, worklog.started, true)?;
                fact(&data, "comment", &json!(worklog.comment.unwrap_or("")))?;

                let id = super::worklog_contract::positive_id(&data["id"])
                    .context("Jira worklog response lacks a positive receipt ID; reconcile")?;
                let mut out = binding.report("jira", worklog.key, "confirmed");
                out["receipt_id"] = json!(id);
                Ok(out)
            }
            Err(err) => binding.rate_limit("jira", worklog.key, err),
        }
    }

    pub async fn add_worklog(&self, worklog: &AddWorklogRequest<'_>) -> Result<Value> {
        self.add_worklog_to(worklog.key, worklog).await
    }

    fn worklog_item_endpoint(&self, key: &str, id: &str) -> Result<String> {
        anyhow::ensure!(
            !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()),
            "Worklog id sayısal olmalı: {id}"
        );
        Ok(format!(
            "{}/issue/{}/worklog/{id}?adjustEstimate=leave",
            self.api_base,
            path_segment(key)
        ))
    }

    /// Mevcut worklog kaydını günceller; yalnız verilen alanlar gönderilir.
    pub async fn update_worklog(&self, req: &UpdateWorklogRequest<'_>) -> Result<Value> {
        let endpoint = self.worklog_item_endpoint(req.key, req.id)?;
        let mut body = serde_json::Map::new();
        if let Some(started) = req.started {
            body.insert("started".into(), json!(started));
        }
        if let Some(seconds) = req.time_spent_seconds {
            body.insert("timeSpentSeconds".into(), json!(seconds));
        }
        if let Some(comment) = req.comment {
            body.insert("comment".into(), json!(comment));
        }
        anyhow::ensure!(
            !body.is_empty(),
            "Güncellenecek alan yok: --date/--start, --time veya --comment verin"
        );
        let body = Value::Object(body);
        if req.dry_run {
            return Ok(json!({ "dry_run": true, "method": "PUT", "path": endpoint, "body": body }));
        }
        self.http
            .send_json(
                self.http
                    .put(&endpoint)
                    .bearer_auth(&*self.token)
                    .json(&body),
                "Jira",
            )
            .await
    }

    /// Worklog kaydını siler (kalan tahmin değişmez).
    pub async fn delete_worklog(&self, key: &str, id: &str, dry_run: bool) -> Result<Value> {
        let endpoint = self.worklog_item_endpoint(key, id)?;
        if dry_run {
            return Ok(json!({ "dry_run": true, "method": "DELETE", "path": endpoint }));
        }
        self.http
            .send_json(
                self.http.delete(&endpoint).bearer_auth(&*self.token),
                "Jira",
            )
            .await?;
        Ok(json!({ "deleted": true, "key": key, "id": id }))
    }

    async fn add_worklog_to(
        &self,
        issue_identity: &str,
        worklog: &AddWorklogRequest<'_>,
    ) -> Result<Value> {
        let endpoint = format!(
            "{}/issue/{}/worklog?adjustEstimate=leave",
            self.api_base,
            path_segment(issue_identity)
        );
        let mut body = json!({
            "started": worklog.started,
            "timeSpentSeconds": worklog.time_spent_seconds,
        });
        if let Some(comment) = worklog.comment.filter(|c| !c.trim().is_empty()) {
            body["comment"] = json!(comment);
        }
        if worklog.dry_run {
            return Ok(
                json!({ "dry_run": true, "method": "POST", "path": endpoint, "body": body }),
            );
        }
        self.http
            .send_json(
                self.http
                    .post(&endpoint)
                    .bearer_auth(&*self.token)
                    .json(&body),
                "Jira",
            )
            .await
    }

    pub async fn priorities(&self) -> Result<Value> {
        let endpoint = format!("{}/priority", self.api_base);
        self.http
            .send_json(self.http.get(&endpoint).bearer_auth(&*self.token), "Jira")
            .await
    }

    pub async fn user(&self, username: &str) -> Result<Value> {
        let endpoint = format!("{}/user", self.api_base);
        self.http
            .send_json(
                self.http
                    .get(&endpoint)
                    .bearer_auth(&*self.token)
                    .query(&[("username", username)]),
                "Jira",
            )
            .await
    }

    pub async fn transition_issue(&self, key: &str, target_status: &str) -> Result<Value> {
        self.transition_issue_with_options(key, Some(target_status), None, None, None)
            .await
    }

    pub async fn transition_issue_with_options(
        &self,
        key: &str,
        target_status: Option<&str>,
        explicit_id: Option<&str>,
        fields: Option<&Value>,
        update: Option<&Value>,
    ) -> Result<Value> {
        if target_status.is_some() == explicit_id.is_some() {
            anyhow::bail!("Jira geçişi için to veya transition_id alanlarından biri gerekli");
        }
        for (name, value) in [("fields", fields), ("update", update)] {
            if value.is_some_and(|v| !v.is_object()) {
                anyhow::bail!("{name} JSON nesnesi olmalı");
            }
        }
        let endpoint = format!("{}/issue/{}/transitions", self.api_base, path_segment(key));
        if let Some(id) = explicit_id {
            if id.trim().is_empty() {
                anyhow::bail!("transition_id boş olamaz");
            }
            let mut body = json!({ "transition": { "id": id } });
            if let Some(fields) = fields {
                body["fields"] = fields.clone();
            }
            if let Some(update) = update {
                body["update"] = update.clone();
            }
            self.http
                .send_json(
                    self.http
                        .post(&endpoint)
                        .bearer_auth(&*self.token)
                        .json(&body),
                    "Jira",
                )
                .await?;
            return Ok(json!({ "issue": key, "transition_id": id }));
        }
        let target_status = target_status.ok_or_else(|| anyhow!("Geçiş hedefi gerekli"))?;
        let list_req = self.http.get(&endpoint).bearer_auth(&*self.token);
        let available = self.http.send_json(list_req, "Jira").await?;

        let transitions = available["transitions"]
            .as_array()
            .ok_or_else(|| anyhow!("Jira geçiş listesi okunamadı ({key})"))?;

        let wanted = target_status.trim().to_lowercase();
        let matched = transitions.iter().find(|t| {
            let name_match = t["name"]
                .as_str()
                .map(|s| s.trim().to_lowercase() == wanted)
                .unwrap_or(false);
            let to_match = t["to"]["name"]
                .as_str()
                .map(|s| s.trim().to_lowercase() == wanted)
                .unwrap_or(false);
            name_match || to_match
        });

        let Some(transition) = matched else {
            let names: Vec<&str> = transitions
                .iter()
                .filter_map(|t| t["to"]["name"].as_str().or_else(|| t["name"].as_str()))
                .collect();
            return Err(anyhow!(
                "'{target_status}' geçişi bulunamadı ({key}). Mevcut geçişler: {}",
                names.join(", ")
            ));
        };

        let transition_id = transition["id"]
            .as_str()
            .ok_or_else(|| anyhow!("Jira geçiş ID bulunamadı ({key})"))?;

        let mut body = json!({ "transition": { "id": transition_id } });
        if let Some(fields) = fields {
            body["fields"] = fields.clone();
        }
        if let Some(update) = update {
            body["update"] = update.clone();
        }
        let post_req = self
            .http
            .post(&endpoint)
            .bearer_auth(&*self.token)
            .json(&body);
        let _ = self.http.send_json(post_req, "Jira").await?;

        Ok(json!({
            "issue": key,
            "transition_id": transition_id,
            "transition_name": transition["name"],
            "to_status": transition["to"]["name"]
        }))
    }
}

#[async_trait]
impl<'a> ServiceTool for JiraClient<'a> {
    fn tool_specs() -> Vec<McpToolSpec> {
        vec![
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jira_search",
                description: "Jira Data Center üzerinde JQL sorgusu ile issue arar. Sonuç `complete`, `total`, `next_start` ve kısmi hata için `error` içerir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "jql": { "type": "string", "description": "JQL sorgusu (varsayılan: açık atananlar)" },
                        "limit": { "type": "integer", "description": "Maksimum sonuç sayısı (varsayılan: 10, sayfalar halinde en fazla 5000)", "default": 10 },
                        "start": { "type": "integer", "description": "Başlangıç sırası (startAt, varsayılan 0)", "default": 0 },
                        "all": { "type": "boolean", "description": "Tüm sonuçları sayfalayarak getirir (en fazla 5000)" },
                        "fields": { "type": "string", "description": "Dönen alanlar, virgülle ayrılmış" }
                    }
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jira_view",
                description: "Belirtilen Jira issue anahtarının (örn. PROJ-123) detaylarını, yorumlarını ve alt görevlerini getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string", "description": "Jira issue anahtarı (örn. PROJ-123)" }
                    },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "jira_comment",
                description: "Bir Jira issue kaydına yorum ekler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string", "description": "Jira issue anahtarı" },
                        "text": { "type": "string", "description": "Eklenecek yorum metni (Wiki Markup veya düz metin)" }
                    },
                    "required": ["key", "text"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "jira_transition",
                description: "Bir Jira issue kaydının statüsünü hedef duruma geçirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string", "description": "Jira issue anahtarı" },
                        "to": { "type": "string", "description": "Hedef statü veya geçiş adı (örn. In Progress)" },
                        "transition_id": { "type": "string" },
                        "fields": { "type": "object" },
                        "update": { "type": "object" }
                    },
                    "required": ["key"],
                    "oneOf": [{ "required": ["to"] }, { "required": ["transition_id"] }]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "jira_create",
                description: "Jira Data Center issue oluşturur.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" },
                        "summary": { "type": "string" },
                        "description": { "type": "string" },
                        "issue_type": { "type": "string", "default": "Task" },
                        "priority": { "type": "string" },
                        "labels": { "type": "array", "items": { "type": "string" } },
                        "parent": { "type": "string" },
                        "assignee": { "type": "string" },
                        "fields": { "type": "object", "description": "Ek Jira alanları (örn. {\"customfield_10010\": 5}); diğer parametrelerle çakışamaz" },
                        "dry_run": { "type": "boolean", "description": "true ise oluşturmadan gövdeyi ve eksik zorunlu/bilinmeyen alanları gösterir" }
                    },
                    "required": ["project", "summary"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "jira_update",
                description: "Jira issue özetini, açıklamasını, önceliğini, etiketlerini, atananını veya özel alanlarını (fields) günceller.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string" },
                        "summary": { "type": "string" },
                        "description": { "type": "string" },
                        "priority": { "type": "string" },
                        "labels": { "type": "array", "items": { "type": "string" } },
                        "assignee": { "type": "string" },
                        "fields": { "type": "object", "description": "Ek Jira alanları (örn. {\"customfield_10010\": 5}); diğer parametrelerle çakışamaz" },
                        "dry_run": { "type": "boolean", "description": "true ise yazmadan gövdeyi ve editmeta'da olmayan alanları gösterir" }
                    },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "jira_assign",
                description: "Jira issue'yu Data Center kullanıcı adına atar.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string" },
                        "username": { "type": "string" }
                    },
                    "required": ["key", "username"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jira_subtasks",
                description: "Jira issue alt görevlerini listeler.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "key": { "type": "string" } },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jira_transitions",
                description: "Jira issue için kullanılabilir statü geçişlerini listeler.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "key": { "type": "string" } },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jira_status_history",
                description: "Jira issue'nun statü değişikliği geçmişini getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "key": { "type": "string" } },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jira_editmeta",
                description: "Jira issue için düzenlenebilir alan metaverisini getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "key": { "type": "string" }, "search": { "type": "string" } },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jira_worklogs",
                description: "Jira issue worklog kayıtlarını listeler; isteğe bağlı tarih aralığıyla süzer.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string", "description": "Jira issue anahtarı" },
                        "from": { "type": "string", "description": "Başlangıç günü (YYYY-MM-DD, dahil)" },
                        "to": { "type": "string", "description": "Bitiş günü (YYYY-MM-DD, dahil)" }
                    },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jira_issue_commits",
                description: "Jira issue'ya bağlı Bitbucket commit'lerini (development paneli) listeler; isteğe bağlı gün aralığıyla süzer.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string", "description": "Jira issue anahtarı" },
                        "from": { "type": "string", "description": "Başlangıç günü (YYYY-MM-DD, dahil)" },
                        "to": { "type": "string", "description": "Bitiş günü (YYYY-MM-DD, dahil)" }
                    },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "jira_worklog_add",
                description: "Jira issue'ya worklog ekler (kalan tahmin değişmez). Tempo özniteliği gerekiyorsa tempo_worklog_add kullanın.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string", "description": "Jira issue anahtarı" },
                        "date": { "type": "string", "description": "Gün (YYYY-MM-DD)" },
                        "start": { "type": "string", "description": "Başlangıç saati (HH:MM, varsayılan 09:00)" },
                        "utc_offset": { "type": "string", "description": "UTC farkı (örn. +03:00, varsayılan +00:00)" },
                        "time": { "type": "string", "description": "Süre (örn. 90m, 1h30m)" },
                        "comment": { "type": "string" },
                        "dry_run": { "type": "boolean", "description": "true ise Jira'ya yazmadan payload önizler" }
                    },
                    "required": ["key", "date", "time"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "jira_worklog_update",
                description: "Jira'daki mevcut worklog kaydını günceller (id: jira_worklogs çıktısından); yalnız verilen alanlar değişir. dry_run ile önizler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string", "description": "Jira issue anahtarı" },
                        "id": { "type": "string", "description": "Worklog id" },
                        "date": { "type": "string", "description": "Yeni gün (YYYY-MM-DD); verilirse start de kullanılır" },
                        "start": { "type": "string", "description": "Yeni başlangıç saati (HH:MM, varsayılan 09:00; date ile birlikte)" },
                        "utc_offset": { "type": "string", "description": "UTC farkı (örn. +03:00, varsayılan +00:00)" },
                        "time": { "type": "string", "description": "Yeni süre (örn. 90m, 1h30m)" },
                        "comment": { "type": "string" },
                        "dry_run": { "type": "boolean" }
                    },
                    "required": ["key", "id"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "jira_worklog_delete",
                description: "Jira'daki worklog kaydını siler (kalan tahmin değişmez). dry_run ile önizler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string", "description": "Jira issue anahtarı" },
                        "id": { "type": "string", "description": "Worklog id" },
                        "dry_run": { "type": "boolean" }
                    },
                    "required": ["key", "id"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jira_priorities",
                description: "Jira öncelik seçeneklerini listeler.",
                input_schema: json!({ "type": "object", "properties": {} }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jira_user",
                description: "Jira Data Center kullanıcı adını arar.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "username": { "type": "string" } },
                    "required": ["username"]
                }),
            },
        ]
    }

    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value> {
        match tool_name {
            "jira_search" => {
                let jql = opt_str(args, "jql")
                    .unwrap_or("assignee = currentUser() AND resolution = Unresolved");
                let limit = opt_u32(args, "limit", 10);
                self.search_paged(
                    jql,
                    opt_str(args, "fields"),
                    opt_u32(args, "start", 0),
                    limit,
                    opt_bool(args, "all"),
                )
                .await
            }
            "jira_view" => self.view_issue(req_str(args, "key")?).await,
            "jira_comment" => {
                self.add_comment(req_str(args, "key")?, req_str(args, "text")?)
                    .await
            }
            "jira_transition" => {
                self.transition_issue_with_options(
                    req_str(args, "key")?,
                    opt_str(args, "to"),
                    opt_str(args, "transition_id"),
                    args.get("fields"),
                    args.get("update"),
                )
                .await
            }
            "jira_create" => {
                let labels = opt_string_array(args, "labels")?;
                self.create_issue(&CreateIssueRequest {
                    project: req_str(args, "project")?,
                    summary: req_str(args, "summary")?,
                    description: opt_str(args, "description").unwrap_or(""),
                    issue_type: opt_str(args, "issue_type").unwrap_or("Task"),
                    priority: opt_str(args, "priority"),
                    labels: &labels,
                    parent: opt_str(args, "parent"),
                    assignee: opt_str(args, "assignee"),
                    extra_fields: opt_object(args, "fields")?,
                    dry_run: opt_bool(args, "dry_run"),
                })
                .await
            }
            "jira_update" => {
                let mut fields = json!({});
                if let Some(summary) = opt_str(args, "summary") {
                    fields["summary"] = json!(summary);
                }
                if let Some(description) = opt_str(args, "description") {
                    fields["description"] = json!(description);
                }
                if let Some(priority) = opt_str(args, "priority") {
                    fields["priority"] = json!({ "name": priority });
                }
                if args.get("labels").is_some() {
                    fields["labels"] = json!(opt_string_array(args, "labels")?);
                }
                if let Some(assignee) = opt_str(args, "assignee") {
                    fields["assignee"] = json!({ "name": assignee });
                }
                merge_extra_fields(&mut fields, opt_object(args, "fields")?)?;
                self.update_issue_with(req_str(args, "key")?, fields, opt_bool(args, "dry_run"))
                    .await
            }
            "jira_assign" => {
                self.assign_issue(req_str(args, "key")?, req_str(args, "username")?)
                    .await
            }
            "jira_subtasks" => self.subtasks(req_str(args, "key")?).await,
            "jira_transitions" => self.transitions(req_str(args, "key")?).await,
            "jira_status_history" => self.status_history(req_str(args, "key")?).await,
            "jira_editmeta" => match opt_str(args, "search") {
                Some(search) => {
                    self.edit_metadata_filtered(req_str(args, "key")?, search)
                        .await
                }
                None => self.edit_metadata(req_str(args, "key")?).await,
            },
            "jira_worklogs" => {
                self.worklogs(
                    req_str(args, "key")?,
                    opt_str(args, "from"),
                    opt_str(args, "to"),
                )
                .await
            }
            "jira_issue_commits" => {
                self.issue_commits(
                    req_str(args, "key")?,
                    opt_str(args, "from"),
                    opt_str(args, "to"),
                )
                .await
            }
            "jira_worklog_add" => {
                let started = jira_started(
                    req_str(args, "date")?,
                    opt_str(args, "start").unwrap_or("09:00"),
                    opt_str(args, "utc_offset").unwrap_or("+00:00"),
                )?;
                self.add_worklog(&AddWorklogRequest {
                    key: req_str(args, "key")?,
                    started: &started,
                    time_spent_seconds: parse_duration_seconds(req_str(args, "time")?)?,
                    comment: opt_str(args, "comment"),
                    dry_run: opt_bool(args, "dry_run"),
                })
                .await
            }
            "jira_worklog_update" => {
                let started = match opt_str(args, "date") {
                    Some(date) => Some(jira_started(
                        date,
                        opt_str(args, "start").unwrap_or("09:00"),
                        opt_str(args, "utc_offset").unwrap_or("+00:00"),
                    )?),
                    None => None,
                };
                let seconds = match opt_str(args, "time") {
                    Some(t) => Some(parse_duration_seconds(t)?),
                    None => None,
                };
                self.update_worklog(&UpdateWorklogRequest {
                    key: req_str(args, "key")?,
                    id: req_str(args, "id")?,
                    started: started.as_deref(),
                    time_spent_seconds: seconds,
                    comment: opt_str(args, "comment"),
                    dry_run: opt_bool(args, "dry_run"),
                })
                .await
            }
            "jira_worklog_delete" => {
                self.delete_worklog(
                    req_str(args, "key")?,
                    req_str(args, "id")?,
                    opt_bool(args, "dry_run"),
                )
                .await
            }
            "jira_priorities" => self.priorities().await,
            "jira_user" => self.user(req_str(args, "username")?).await,
            _ => Err(anyhow!("Bilinmeyen Jira aracı: {tool_name}")),
        }
    }
}

// Metadata is evidence only when all rows, identity and required flags are explicit.
struct CreateField {
    id: String,
    name: String,
    required: bool,
    has_default: bool,
    schema: Value,
    allowed_values: Option<Value>,
}

impl CreateField {
    fn new(id: &str, value: &Value) -> Result<Self> {
        ensure!(
            !id.is_empty()
                && id.len() <= 80
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "Malformed Jira create field ID"
        );
        let name = meta_name(value)?.to_owned();
        let required = value["required"]
            .as_bool()
            .context("Missing Jira required-field evidence")?;
        let has_default = match value.get("hasDefaultValue") {
            None => false,
            Some(default) => default
                .as_bool()
                .context("Malformed Jira field default flag")?,
        };
        Ok(Self {
            id: id.to_owned(),
            name,
            required,
            has_default,
            schema: value["schema"].clone(),
            allowed_values: value.get("allowedValues").cloned(),
        })
    }

    // Additional conservative evidence for consumers that require declared value
    // kinds, without exposing any raw create-screen option contents. This does
    // not change the existing presence-only check or certify arbitrary Jira fields.
    fn value_check(&self, value: &Value) -> Value {
        let kind = self.schema["type"].as_str().unwrap_or("");
        let item = self.schema["items"].as_str().unwrap_or("");
        let status = match (kind, item) {
            ("option", _) => self.option_check(std::slice::from_ref(value)),
            ("array", "option") => match value.as_array() {
                Some(v) if !v.is_empty() => self.option_check(v),
                _ => "invalid",
            },
            // A string field with enumerated allowed values is not free text.
            ("string", _) if self.allowed_values.is_none() => {
                if value.as_str().is_some_and(|v| !v.trim().is_empty()) {
                    "verified"
                } else {
                    "invalid"
                }
            }
            ("number", _) if self.allowed_values.is_none() => {
                if value.is_number() {
                    "verified"
                } else {
                    "invalid"
                }
            }
            ("integer", _) if self.allowed_values.is_none() => {
                if value.is_i64() || value.is_u64() {
                    "verified"
                } else {
                    "invalid"
                }
            }
            ("boolean", _) if self.allowed_values.is_none() => {
                if value.is_boolean() {
                    "verified"
                } else {
                    "invalid"
                }
            }
            _ => "unverified",
        };
        let kind = match (kind, item) {
            ("option", _) => "option",
            ("array", "option") => "option_array",
            ("string", _) => "string",
            ("number", _) => "number",
            ("integer", _) => "integer",
            ("boolean", _) => "boolean",
            _ => "unverified",
        };
        json!({"kind":kind,"status":status})
    }

    fn option_check(&self, values: &[Value]) -> &'static str {
        // Jira options are identified by their stable numeric string ID, never
        // a display name. An incomplete/duplicate/malformed option inventory
        // cannot establish membership. Only an explicit disabled flag of true
        // denies that option; malformed flags deny the entire inventory.
        let Some(allowed) = self.allowed_values.as_ref().and_then(Value::as_array) else {
            return "unverified";
        };
        if allowed.is_empty() || allowed.len() > 1000 {
            return "unverified";
        }
        let mut options = std::collections::BTreeMap::new();
        for option in allowed {
            let Ok(id) = meta_issue_id(option) else {
                return "unverified";
            };
            let enabled = match option.get("disabled") {
                None => true,
                Some(Value::Bool(disabled)) => !disabled,
                _ => return "unverified",
            };
            if options.insert(id, enabled).is_some() {
                return "unverified";
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        if values.len() > 1000 {
            return "invalid";
        }
        for value in values {
            if value.as_object().is_none_or(|obj| obj.len() != 1) {
                return "invalid";
            }
            let Ok(id) = meta_issue_id(value) else {
                return "invalid";
            };
            if !seen.insert(id) || options.get(id) != Some(&true) {
                return "invalid";
            }
        }
        "verified"
    }
}

struct CreateMetadata {
    issue_type_id: String,
    issue_type_name: String,
    subtask: bool,
    fields: Vec<CreateField>,
}

impl CreateMetadata {
    fn new(issue_type: &Value, mut fields: Vec<CreateField>) -> Result<Self> {
        ensure!(!fields.is_empty(), "Empty Jira create field metadata");
        fields.sort_by(|a, b| a.id.cmp(&b.id));
        ensure!(
            !fields.windows(2).any(|w| w[0].id == w[1].id),
            "Duplicate Jira create field ID"
        );
        Ok(Self {
            issue_type_id: meta_issue_id(issue_type)?.to_owned(),
            issue_type_name: meta_name(issue_type)?.to_owned(),
            subtask: issue_type["subtask"]
                .as_bool()
                .context("Missing Jira subtask type evidence")?,
            fields,
        })
    }
    fn check(&self, fields: &Value) -> Value {
        let metadata: Vec<_> = self
            .fields
            .iter()
            .map(|f| (f.id.clone(), f.name.clone(), f.required && !f.has_default))
            .collect();
        let mut result = field_check(&metadata, fields, true);
        let missing: Vec<_> = self
            .fields
            .iter()
            .filter(|f| {
                f.required
                    && match fields.get(&f.id) {
                        None => !f.has_default,
                        Some(v) => !metadata_field_present(v),
                    }
            })
            .map(|f| json!({"id":f.id,"name":f.name}))
            .collect();
        result["ok"] = json!(
            fields.is_object()
                && missing.is_empty()
                && result["unknown_fields"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
        );
        result["missing_required"] = json!(missing);
        result["metadata_complete"] = json!(true);
        result["issue_type_id"] = json!(self.issue_type_id);
        result["issue_type_name"] = json!(self.issue_type_name);
        result["subtask"] = json!(self.subtask);
        result["field_names"] = json!(self
            .fields
            .iter()
            .map(|f| (&f.id, &f.name))
            .collect::<std::collections::BTreeMap<_, _>>());
        result["required_fields"] = json!(self
            .fields
            .iter()
            .filter(|f| f.required)
            .map(|f| json!({"id":f.id,"name":f.name,"has_default":f.has_default}))
            .collect::<Vec<_>>());
        result["scope"] = json!("field_presence_only");
        result["value_check_version"] = json!(1);
        result["value_checks"] = json!(self
            .fields
            .iter()
            .filter_map(|f| fields.get(&f.id).map(|v| (&f.id, f.value_check(v))))
            .collect::<std::collections::BTreeMap<_, _>>());
        result
    }
}

/// Only field presence, not custom-field schemas/allowed values. False and zero
/// are present, as are descriptions containing legitimate newlines.
fn metadata_field_present(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty() && a.iter().all(metadata_field_present),
        Value::Object(o) => !o.is_empty() && o.values().all(metadata_field_present),
        _ => true,
    }
}

fn meta_issue_id(value: &Value) -> Result<&str> {
    value["id"]
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 80
                && !s.starts_with('0')
                && s.bytes().all(|b| b.is_ascii_digit())
        })
        .context("Invalid Jira issue type ID")
}
fn meta_name(value: &Value) -> Result<&str> {
    value["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
        .context("Missing or invalid Jira metadata name")
}
fn complete_meta_page(value: &Value, limit: usize) -> Result<&Vec<Value>> {
    ensure!(
        value["_radar_cache"]["status"] != "stale",
        "Stale Jira create metadata"
    );
    let rows = value["values"]
        .as_array()
        .context("Missing Jira create metadata values")?;
    ensure!(
        rows.len() <= limit && value["startAt"].as_u64() == Some(0),
        "Incomplete or oversized Jira create metadata page"
    );
    let total = value
        .get("total")
        .map(|v| v.as_u64().context("Malformed Jira metadata total"))
        .transpose()?;
    let max = value
        .get("maxResults")
        .map(|v| v.as_u64().context("Malformed Jira metadata maxResults"))
        .transpose()?;
    ensure!(
        total.is_none_or(|t| t == rows.len() as u64) && max.is_none_or(|m| m >= rows.len() as u64),
        "Inconsistent Jira create metadata page"
    );
    let mut last = false;
    for field in ["isLast", "isLastPage"] {
        if let Some(v) = value.get(field) {
            ensure!(
                v.as_bool() == Some(true),
                "Incomplete or malformed Jira create metadata page"
            );
            last = true;
        }
    }
    ensure!(
        (total.is_some() || last)
            && value.get("nextPage").is_none_or(Value::is_null)
            && value.get("nextPageStart").is_none_or(Value::is_null),
        "Incomplete Jira create metadata page"
    );
    Ok(rows)
}

/// Respect JSON object uniqueness in metadata (serde_json::Value alone silently
/// keeps the last duplicate key, which could hide a required legacy field).
fn strict_meta_json(input: &str) -> Result<Value> {
    use serde::de::{self, MapAccess, SeqAccess, Visitor};
    use serde::{Deserialize, Deserializer};
    use std::fmt;
    struct Unique(Value);
    struct UniqueVisitor;
    impl<'de> Visitor<'de> for UniqueVisitor {
        type Value = Unique;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("unique-key JSON metadata")
        }
        fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Unique, E> {
            Ok(Unique(json!(v)))
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Unique, E> {
            Ok(Unique(json!(v)))
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Unique, E> {
            Ok(Unique(json!(v)))
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Unique, E> {
            Ok(Unique(json!(v)))
        }
        fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Unique, E> {
            Ok(Unique(json!(v)))
        }
        fn visit_unit<E: de::Error>(self) -> std::result::Result<Unique, E> {
            Ok(Unique(Value::Null))
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Unique, A::Error> {
            let mut values = Vec::new();
            while let Some(Unique(v)) = a.next_element()? {
                values.push(v);
            }
            Ok(Unique(Value::Array(values)))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Unique, A::Error> {
            let mut values = Map::new();
            while let Some((key, Unique(value))) = a.next_entry::<String, Unique>()? {
                if values.insert(key, value).is_some() {
                    return Err(de::Error::custom("Duplicate Jira metadata JSON key"));
                }
            }
            Ok(Unique(Value::Object(values)))
        }
    }
    impl<'de> Deserialize<'de> for Unique {
        fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            d.deserialize_any(UniqueVisitor)
        }
    }
    serde_json::from_str::<Unique>(input)
        .map(|v| v.0)
        .context("Malformed Jira create metadata JSON")
}

/// Jira dev-status yanıtındaki depo/commit ağacını düz listeye çevirir.
/// `meta`: (field id, name, required without default).
fn field_check(meta: &[(String, String, bool)], fields: &Value, create: bool) -> Value {
    let given = fields.as_object();
    let has = |id: &str| given.is_some_and(|g| g.contains_key(id));
    let missing: Vec<Value> = if create {
        meta.iter()
            .filter(|(id, _, required)| {
                *required && !has(id) && id != "project" && id != "issuetype"
            })
            .map(|(id, name, _)| json!({ "id": id, "name": name }))
            .collect()
    } else {
        Vec::new()
    };
    let unknown: Vec<&String> = given
        .map(|g| {
            g.keys()
                .filter(|k| {
                    !(meta.iter().any(|(id, _, _)| id == *k)
                        || create && matches!(k.as_str(), "project" | "issuetype"))
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "checked": true,
        "ok": missing.is_empty() && unknown.is_empty(),
        "missing_required": missing,
        "unknown_fields": unknown,
    })
}

pub fn flatten_dev_commits(data: &Value, from: Option<&str>, to: Option<&str>) -> Vec<Value> {
    let mut commits = Vec::new();
    for detail in data["detail"].as_array().into_iter().flatten() {
        for repo in detail["repositories"].as_array().into_iter().flatten() {
            for commit in repo["commits"].as_array().into_iter().flatten() {
                let day = commit["authorTimestamp"]
                    .as_str()
                    .and_then(|s| s.get(0..10));
                let in_range = match day {
                    Some(day) => {
                        from.is_none_or(|from| day >= from) && to.is_none_or(|to| day <= to)
                    }
                    None => from.is_none() && to.is_none(),
                };
                if in_range {
                    commits.push(json!({
                        "repository": repo["name"],
                        "id": commit["id"],
                        "display_id": commit["displayId"],
                        "author": commit["author"]["name"],
                        "author_email": commit["author"]["email"],
                        "timestamp": commit["authorTimestamp"],
                        "message": commit["message"],
                        "url": commit["url"],
                        "jira_keys": jira_keys(commit["message"].as_str().unwrap_or("")),
                    }));
                }
            }
        }
    }
    commits
}

/// Bitbucket PR adresinden (`.../projects/P/repos/R/pull-requests/N` veya `/users/U/repos/...`)
/// proje, repo ve PR numarasını çıkarır.
fn parse_pr_url(url: &str) -> Option<(String, String, u64)> {
    let parts: Vec<&str> = url.split(['?', '#']).next()?.split('/').collect();
    let at = parts.iter().position(|p| *p == "repos")?;
    if parts.get(at + 2) != Some(&"pull-requests") || at == 0 {
        return None;
    }
    let project = parts[at - 1];
    let project = if parts.get(at.wrapping_sub(2)) == Some(&"users") {
        format!("~{}", project.to_ascii_uppercase())
    } else {
        project.to_string()
    };
    let repo = parts.get(at + 1)?;
    let id = parts.get(at + 3)?.parse().ok()?;
    Some((project, (*repo).to_string(), id))
}

/// The flattened development-panel answer must not hide that the source was served from
/// the stale cache: callers that need current facts check `_radar_cache`.
fn carry_stale_marker(mut result: Value, source: &Value) -> Value {
    if source["_radar_cache"]["status"] == "stale" {
        if let Value::Object(object) = &mut result {
            object.insert("_radar_cache".to_string(), json!({ "status": "stale" }));
        }
    }
    result
}

/// Jira dev-status `pullrequest` yanıtını düz listeye çevirir; Bitbucket adresi
/// çözülemeyen kayıtlar `project`/`repo`/`id` olmadan döner.
pub fn flatten_dev_prs(data: &Value) -> Vec<Value> {
    let mut prs = Vec::new();
    for detail in data["detail"].as_array().into_iter().flatten() {
        for pr in detail["pullRequests"].as_array().into_iter().flatten() {
            let url = pr["url"].as_str().unwrap_or("");
            let parsed = parse_pr_url(url);
            let id = parsed.as_ref().map(|p| p.2).or_else(|| {
                pr["id"]
                    .as_str()
                    .and_then(|id| id.trim_start_matches('#').parse().ok())
            });
            prs.push(json!({
                "id": id,
                "project": parsed.as_ref().map(|p| p.0.clone()),
                "repo": parsed.as_ref().map(|p| p.1.clone()),
                "title": pr["name"],
                "status": pr["status"],
                "author": pr["author"]["name"],
                "from": pr["source"]["branch"],
                "to": pr["destination"]["branch"],
                "updated": pr["lastUpdate"],
                "url": url,
            }));
        }
    }
    prs.sort_by(|a, b| {
        b["updated"]
            .as_str()
            .unwrap_or("")
            .cmp(a["updated"].as_str().unwrap_or(""))
    });
    prs
}

fn status_changes(issue: &Value) -> Result<Value> {
    let log = &issue["changelog"];
    let histories = log["histories"]
        .as_array()
        .context("Yanıtta changelog yok")?;
    let mut last_id = 0;
    let mut changes = Vec::new();
    for entry in histories {
        let id = entry["id"]
            .as_str()
            .and_then(|id| id.parse::<u64>().ok())
            .context("Geçmiş kaydının numarası yok")?;
        last_id = last_id.max(id);
        for item in entry["items"].as_array().into_iter().flatten() {
            if item["field"] == "status" && item["fieldtype"] == "jira" {
                changes.push(json!({
                    "id": id,
                    "created": entry["created"],
                    "from": item["from"],
                    "to": item["to"],
                    "to_name": item["toString"],
                }));
            }
        }
    }
    Ok(json!({
        "key": issue["key"],
        "status": { "id": issue["fields"]["status"]["id"], "name": issue["fields"]["status"]["name"] },
        "last_id": last_id,
        "complete": log["total"].as_u64() == Some(histories.len() as u64),
        "changes": changes,
    }))
}

#[cfg(test)]
mod status_history_tests {
    use super::*;

    #[test]
    fn only_status_changes_are_listed_and_a_cut_list_is_not_complete() {
        let mut issue = json!({
            "key": "DEMO-1",
            "fields": { "status": { "id": "3", "name": "Deploying" } },
            "changelog": { "startAt": 0, "maxResults": 2, "total": 2, "histories": [
                { "id": "100", "created": "2026-12-01T10:00:00.000+0000", "items": [
                    { "field": "status", "fieldtype": "jira", "from": "1", "fromString": "Open", "to": "3", "toString": "Deploying" },
                    { "field": "resolution", "fieldtype": "jira", "from": null, "to": "3" }
                ]},
                { "id": "99", "items": [{ "field": "status", "fieldtype": "custom", "to": "3" }] }
            ]}
        });
        let data = status_changes(&issue).unwrap();
        assert_eq!(data["last_id"], 100);
        assert_eq!(data["complete"], true);
        assert_eq!(data["status"]["id"], "3");
        assert_eq!(data["changes"].as_array().unwrap().len(), 1);
        assert_eq!(data["changes"][0]["to"], "3");
        issue["changelog"]["total"] = json!(3);
        assert_eq!(status_changes(&issue).unwrap()["complete"], false);
        issue["changelog"]["histories"][0]["id"] = json!("x");
        assert!(status_changes(&issue).is_err());
        issue["changelog"] = Value::Null;
        assert!(status_changes(&issue).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::{flatten_dev_commits, flatten_dev_prs, parse_pr_url};
    use serde_json::json;

    #[test]
    fn stale_marker_survives_flattening() {
        use super::carry_stale_marker;
        let stale = json!({"detail": [], "_radar_cache": {"status": "stale"}});
        let out = carry_stale_marker(json!({"issue": "A-1", "pull_requests": []}), &stale);
        assert_eq!(out["_radar_cache"]["status"], "stale");
        let fresh = carry_stale_marker(json!({"issue": "A-1"}), &json!({"detail": []}));
        assert!(fresh.get("_radar_cache").is_none());
    }

    #[test]
    fn dev_prs_are_flattened_newest_first_with_repo_from_url() {
        let data = json!({"detail": [{"pullRequests": [
            {"id": "#7", "name": "DEMO-2 fix", "status": "MERGED",
             "url": "https://git.example.test/projects/CORE/repos/pay/pull-requests/7",
             "author": {"name": "ada"}, "lastUpdate": "2026-12-15T10:00:00.000+0300",
             "source": {"branch": "feature/DEMO-2"}, "destination": {"branch": "main"}},
            {"id": "#9", "name": "other", "status": "OPEN", "url": "weird",
             "lastUpdate": "2026-12-16T10:00:00.000+0300"}
        ]}]});
        let prs = flatten_dev_prs(&data);
        assert_eq!(prs.len(), 2);
        assert_eq!(prs[0]["id"], 9);
        assert!(prs[0]["project"].is_null());
        assert_eq!(prs[1]["project"], "CORE");
        assert_eq!(prs[1]["repo"], "pay");
        assert_eq!(prs[1]["id"], 7);
        assert_eq!(prs[1]["from"], "feature/DEMO-2");
    }

    #[test]
    fn pr_urls_with_personal_repos_use_the_tilde_project() {
        assert_eq!(
            parse_pr_url("https://h/users/ada/repos/tools/pull-requests/3/overview"),
            Some(("~ADA".into(), "tools".into(), 3))
        );
        assert_eq!(parse_pr_url("https://h/nothing"), None);
    }

    #[test]
    fn dev_commits_are_flattened_and_filtered_by_day() {
        let data = json!({"detail": [{"repositories": [{
            "name": "sample",
            "commits": [
                {"id": "a1", "displayId": "a1", "authorTimestamp": "2026-12-15T10:00:00.000+0300",
                 "author": {"name": "Dev"}, "message": "DEMO-2 fix", "url": "u"},
                {"id": "b2", "displayId": "b2", "authorTimestamp": "2026-12-14T10:00:00.000+0300",
                 "author": {"name": "Dev"}, "message": "older", "url": "u"}
            ]
        }]}]});
        let commits = flatten_dev_commits(&data, Some("2026-12-15"), Some("2026-12-15"));
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0]["repository"], "sample");
        assert_eq!(commits[0]["author"], "Dev");
        assert_eq!(commits[0]["jira_keys"], json!(["DEMO-2"]));
        assert_eq!(flatten_dev_commits(&data, None, None).len(), 2);
    }
}
