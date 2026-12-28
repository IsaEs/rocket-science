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

    /// Reports required fields that `fields` lacks and field ids Jira does not
    /// offer for this project and issue type. Read-only.
    pub async fn create_check(&self, project: &str, issue_type: &str, fields: &Value) -> Value {
        match self.create_fields(project, issue_type).await {
            Ok(meta) => field_check(&meta, fields, true),
            Err(e) => json!({ "checked": false, "error": format!("{e:#}") }),
        }
    }

    async fn development_check(&self, project: &str, issue_type: &str, fields: &Value) -> Value {
        match self.exact_create_fields(project, issue_type).await {
            Ok((meta, subtask)) => {
                let mut result = field_check(&meta, fields, true);
                let missing = meta
                    .iter()
                    .filter(|(id, _, required)| *required && !development_present(&fields[id]))
                    .map(|(id, name, _)| json!({"id":id,"name":name}))
                    .collect::<Vec<_>>();
                result["missing_required"] = json!(missing);
                result["ok"] = json!(
                    missing.is_empty()
                        && result["unknown_fields"]
                            .as_array()
                            .is_some_and(Vec::is_empty)
                );
                result["metadata_complete"] = json!(true);
                result["subtask"] = json!(subtask);
                result["field_names"] = json!(meta
                    .iter()
                    .map(|(id, name, _)| (id, name))
                    .collect::<std::collections::BTreeMap<_, _>>());
                result
            }
            Err(e) => json!({ "checked": false, "error": format!("{e:#}") }),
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

    /// (field id, name, required without default) for a create screen.
    async fn create_fields(
        &self,
        project: &str,
        issue_type: &str,
    ) -> Result<Vec<(String, String, bool)>> {
        let types_url = format!(
            "{}/issue/createmeta/{}/issuetypes",
            self.api_base,
            path_segment(project)
        );
        let types = self
            .http
            .send_json(
                self.http
                    .get(&types_url)
                    .bearer_auth(&*self.token)
                    .query(&[("maxResults", "200")]),
                "Jira",
            )
            .await;
        let row = |id: &str, f: &Value| {
            (
                id.to_string(),
                f["name"].as_str().unwrap_or(id).to_string(),
                f["required"].as_bool().unwrap_or(false)
                    && !f["hasDefaultValue"].as_bool().unwrap_or(false),
            )
        };
        if let Ok(types) = types {
            let list = types["values"].as_array().cloned().unwrap_or_default();
            let found = list
                .iter()
                .find(|t| {
                    t["name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(issue_type))
                })
                .ok_or_else(|| anyhow!("{project} projesinde '{issue_type}' issue tipi yok"))?;
            let id = found["id"].as_str().unwrap_or_default();
            let url = format!("{types_url}/{}", path_segment(id));
            let data = self
                .http
                .send_json(
                    self.http
                        .get(&url)
                        .bearer_auth(&*self.token)
                        .query(&[("maxResults", "500")]),
                    "Jira",
                )
                .await?;
            return Ok(data["values"]
                .as_array()
                .map(|v| {
                    v.iter()
                        .map(|f| row(f["fieldId"].as_str().unwrap_or_default(), f))
                        .collect()
                })
                .unwrap_or_default());
        }
        // Older Jira: one call with expanded fields.
        let url = format!("{}/issue/createmeta", self.api_base);
        let data = self
            .http
            .send_json(
                self.http.get(&url).bearer_auth(&*self.token).query(&[
                    ("projectKeys", project),
                    ("issuetypeNames", issue_type),
                    ("expand", "projects.issuetypes.fields"),
                ]),
                "Jira",
            )
            .await?;
        let fields = data["projects"][0]["issuetypes"][0]["fields"]
            .as_object()
            .ok_or_else(|| anyhow!("{project} / {issue_type} için oluşturma alanları okunamadı"))?;
        Ok(fields.iter().map(|(id, f)| row(id, f)).collect())
    }

    /// (field id, name, required without default) plus explicit subtask type.
    /// Completeness is evidence: a paged create screen cannot prove absent
    /// mandatory fields. Never treat malformed/partial metadata as success.
    async fn exact_create_fields(
        &self,
        project: &str,
        issue_type: &str,
    ) -> Result<(Vec<(String, String, bool)>, Option<bool>)> {
        let types_url = format!(
            "{}/issue/createmeta/{}/issuetypes",
            self.api_base,
            path_segment(project)
        );
        let types = self
            .http
            .send_json(
                self.http
                    .get(&types_url)
                    .bearer_auth(&*self.token)
                    .query(&[("maxResults", "200")]),
                "Jira",
            )
            .await;
        fn row(id: &str, f: &Value) -> Result<(String, String, bool)> {
            ensure!(
                !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "Malformed Jira create field ID"
            );
            let name = f["name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .context("Missing Jira create field name")?;
            let required = f["required"]
                .as_bool()
                .context("Missing Jira required-field evidence")?;
            Ok((
                id.to_owned(),
                name.to_owned(),
                required && !f["hasDefaultValue"].as_bool().unwrap_or(false),
            ))
        }
        fn complete(v: &Value) -> Result<&Vec<Value>> {
            ensure!(
                v["_radar_cache"]["status"] != "stale",
                "Stale Jira create metadata"
            );
            let rows = v["values"]
                .as_array()
                .context("Missing create metadata values")?;
            ensure!(
                v["startAt"].as_u64() == Some(0)
                    && (v["total"].as_u64() == Some(rows.len() as u64)
                        || v["isLast"].as_bool() == Some(true)
                        || v["isLastPage"].as_bool() == Some(true))
                    && v["total"].as_u64().is_none_or(|n| n == rows.len() as u64)
                    && v["isLast"].as_bool() != Some(false)
                    && v["isLastPage"].as_bool() != Some(false),
                "Incomplete Jira create metadata page"
            );
            Ok(rows)
        }
        if let Err(ref error) = types {
            if !error
                .downcast_ref::<crate::client::HttpStatusError>()
                .is_some_and(|e| matches!(e.status, 404 | 405))
            {
                return Err(anyhow!("Exact Jira create metadata unavailable: {error}"));
            }
        }
        let (meta, subtask) = if let Ok(types) = types {
            let list = complete(&types)?;
            let matching = list
                .iter()
                .filter(|t| {
                    t["name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(issue_type))
                })
                .collect::<Vec<_>>();
            ensure!(
                matching.len() == 1,
                "Expected exactly one configured Jira issue type"
            );
            let found = matching[0];
            let id = found["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .context("Missing issue type ID")?;
            let url = format!("{types_url}/{}", path_segment(id));
            let data = self
                .http
                .send_json(
                    self.http
                        .get(&url)
                        .bearer_auth(&*self.token)
                        .query(&[("maxResults", "500")]),
                    "Jira",
                )
                .await?;
            let fields = complete(&data)?;
            (
                fields
                    .iter()
                    .map(|f| row(f["fieldId"].as_str().unwrap_or_default(), f))
                    .collect::<Result<Vec<_>>>()?,
                found["subtask"].as_bool(),
            )
        } else {
            // The older endpoint has an expanded, unpaged field object.
            let url = format!("{}/issue/createmeta", self.api_base);
            let data = self
                .http
                .send_json(
                    self.http.get(&url).bearer_auth(&*self.token).query(&[
                        ("projectKeys", project),
                        ("issuetypeNames", issue_type),
                        ("expand", "projects.issuetypes.fields"),
                    ]),
                    "Jira",
                )
                .await?;
            ensure!(
                data["_radar_cache"]["status"] != "stale",
                "Stale Jira create metadata"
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
                types.len() == 1
                    && types[0]["name"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case(issue_type)),
                "Ambiguous Jira create issue type"
            );
            let fields = types[0]["fields"]
                .as_object()
                .context("Missing Jira create fields")?;
            (
                fields
                    .iter()
                    .map(|(id, f)| row(id, f))
                    .collect::<Result<Vec<_>>>()?,
                types[0]["subtask"].as_bool(),
            )
        };
        let mut ids = std::collections::BTreeSet::new();
        ensure!(
            !meta.is_empty() && meta.iter().all(|(id, _, _)| ids.insert(id)),
            "Empty/duplicate Jira create field metadata"
        );
        Ok((meta, subtask))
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

    pub async fn development_preview(&self, issue: &CreateIssueRequest<'_>) -> Result<Value> {
        ensure!(
            issue.dry_run && issue.parent.is_some(),
            "Exact development preview requires dry-run and parent"
        );
        let live = self.http.exact_worklog_copy()?;
        let exact = JiraClient {
            http: &live,
            api_base: self.api_base.clone(),
            token: self.token.clone(),
        };
        let (endpoint, body) = exact.create_body(issue)?;
        let check = exact
            .development_check(issue.project, issue.issue_type, &body["fields"])
            .await;
        Ok(json!({"dry_run":true,"method":"POST","path":endpoint,"body":body,"check":check}))
    }

    /// Exact TED development create. Same authenticated client rechecks the
    /// actor, full parent-child inventory, metadata, and exact body immediately
    /// before its one POST; no redirect, stale cache or automatic write retry.
    /// This is not authorization to perform a real action by itself; the TED
    /// caller has an explicit preview approval and durable local attempt fence.
    pub async fn development_create(
        &self,
        issue: &CreateIssueRequest<'_>,
        raw: &Value,
    ) -> Result<Value> {
        use serde::Deserialize;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Guard {
            context: super::worklog_contract::ContextIdentity,
            inventory: Value,
            service_field: String,
            content_type_field: String,
            check: Value,
            body: Value,
        }
        fn field(s: &str) -> bool {
            !s.is_empty()
                && s.len() <= 80
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        }
        let guard: Guard =
            serde_json::from_value(raw.clone()).context("Invalid exact development guard")?;
        ensure!(
            !issue.dry_run
                && field(&guard.service_field)
                && field(&guard.content_type_field)
                && guard.service_field != guard.content_type_field
                && guard.content_type_field.starts_with("customfield_"),
            "Invalid development field guard"
        );
        let parent = issue.parent.context("Development parent is mandatory")?;
        ensure!(
            parent.starts_with(&format!("{}-", issue.project)),
            "Development parent must be in exact project"
        );
        let live = self.http.exact_worklog_copy()?;
        let exact = JiraClient {
            http: &live,
            api_base: self.api_base.clone(),
            token: self.token.clone(),
        };
        ensure!(
            exact.worklog_context().await? == guard.context,
            "Jira actor/site/profile changed"
        );
        let (endpoint, body) = exact.create_body(issue)?;
        ensure!(
            body == guard.body
                && development_present(&body["fields"][&guard.service_field])
                && development_present(&body["fields"][&guard.content_type_field]),
            "Development creation body changed or required value missing"
        );
        let actual = exact
            .exact_development_inventory(
                issue.project,
                parent,
                &guard.service_field,
                &guard.content_type_field,
            )
            .await?;
        ensure!(
            actual == guard.inventory,
            "Development child inventory changed after approval"
        );
        let selected_service = &body["fields"][&guard.service_field];
        for child in actual["children"]
            .as_array()
            .context("Missing exact children")?
        {
            if child["type"]
                .as_str()
                .is_some_and(|t| t.eq_ignore_ascii_case(issue.issue_type))
            {
                ensure!(development_present(&child["service"]) && !development_matches(selected_service, &child["service"]), "An existing development child has the selected or unknown service; no duplicate creation");
            }
        }
        let check = exact
            .development_check(issue.project, issue.issue_type, &body["fields"])
            .await;
        ensure!(
            check == guard.check
                && check["checked"] == true
                && check["ok"] == true
                && check["metadata_complete"] == true
                && check["subtask"] == true
                && check["field_names"][&guard.content_type_field]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("Content Type")),
            "Development create metadata changed or is incomplete"
        );
        // Recheck immediately after metadata. Another machine may have
        // created a child while this process was validating the screen.
        ensure!(
            exact.worklog_context().await? == guard.context,
            "Jira actor/site/profile changed before dispatch"
        );
        ensure!(
            exact
                .exact_development_inventory(
                    issue.project,
                    parent,
                    &guard.service_field,
                    &guard.content_type_field
                )
                .await?
                == actual,
            "Development child inventory changed immediately before dispatch"
        );
        // Same client, no redirects and no cache. The remote API has no
        // transaction spanning child inventory reads and creation.
        let req = live.post(&endpoint).bearer_auth(&*self.token).json(&body);
        live.send_json(req, "Jira").await
    }

    async fn exact_development_inventory(
        &self,
        project: &str,
        parent: &str,
        service_field: &str,
        content_type_field: &str,
    ) -> Result<Value> {
        let issue_fields = format!("issuetype,{},{}", service_field, content_type_field);
        let parent_data = self
            .view_issue_with_extra_fields(parent, Some("issuetype"))
            .await?;
        ensure!(
            parent_data["key"] == parent
                && development_id(&parent_data["id"])
                && parent_data["fields"]["issuetype"]["subtask"] == false
                && parent_data["fields"]["issuetype"]["name"].is_string(),
            "Parent task evidence changed"
        );
        let rows = parent_data["fields"]["subtasks"]
            .as_array()
            .context("Parent child inventory missing")?;
        ensure!(
            rows.len() <= 40,
            "Development child inventory limit exceeded"
        );
        let mut keys = std::collections::BTreeSet::new();
        for r in rows {
            let k = r["key"]
                .as_str()
                .filter(|s| {
                    s.len() <= 80
                        && s.starts_with(&format!("{}-", project))
                        && s.split_once('-').is_some_and(|(_, num)| {
                            !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit())
                        })
                })
                .context("Invalid child key")?;
            ensure!(
                k != parent && keys.insert(k),
                "Duplicate child or parent cycle"
            );
        }
        let mut children = vec![];
        for key in keys {
            let row = self
                .view_issue_with_extra_fields(key, Some(&issue_fields))
                .await?;
            let fields = &row["fields"];
            ensure!(
                row["key"] == key
                    && development_id(&row["id"])
                    && fields["parent"]["key"] == parent
                    && fields["issuetype"]["subtask"] == true
                    && fields["issuetype"]["name"].is_string(),
                "Development child identity changed"
            );
            children.push(
                json!({"key":key,"id":row["id"],"type":fields["issuetype"]["name"],
                "service":fields[service_field],"content_type":fields[content_type_field]}),
            );
        }
        let actual = json!({"parent_id":parent_data["id"],"parent_type":parent_data["fields"]["issuetype"]["name"],"children":children});
        Ok(actual)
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
        Ok(json!({ "issue": key, "commits": flatten_dev_commits(&data, from, to) }))
    }

    /// Jira'nın development panelindeki (Bitbucket) pull request'leri getirir; durumdan
    /// bağımsız (OPEN, MERGED, DECLINED) hepsi döner, en son güncellenen başta.
    pub async fn issue_prs(&self, key: &str) -> Result<Value> {
        let data = self.dev_status(key, "pullrequest").await?;
        Ok(json!({ "issue": key, "pull_requests": flatten_dev_prs(&data) }))
    }

    async fn dev_status(&self, key: &str, data_type: &str) -> Result<Value> {
        let endpoint = format!("{}/issue/{}", self.api_base, path_segment(key));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("fields", "summary")]);
        let issue = self.http.send_json(req, "Jira").await?;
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
        self.http.send_json(req, "Jira").await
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
                name: "jira_subtasks",
                description: "Jira issue alt görevlerini listeler.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "key": { "type": "string" } },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                name: "jira_transitions",
                description: "Jira issue için kullanılabilir statü geçişlerini listeler.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "key": { "type": "string" } },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                name: "jira_editmeta",
                description: "Jira issue için düzenlenebilir alan metaverisini getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "key": { "type": "string" }, "search": { "type": "string" } },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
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
                name: "jira_priorities",
                description: "Jira öncelik seçeneklerini listeler.",
                input_schema: json!({ "type": "object", "properties": {} }),
            },
            McpToolSpec {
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
                // Internal transport flags must not be interpreted as approval
                // or silently fall through to an ordinary unguarded create.
                ensure!(
                    [
                        "development_guard",
                        "development_preview",
                        "development-guard",
                        "development-preview"
                    ]
                    .iter()
                    .all(|key| args.get(*key).is_none()),
                    "Internal development transport is not a public MCP mutation"
                );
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
            "jira_priorities" => self.priorities().await,
            "jira_user" => self.user(req_str(args, "username")?).await,
            _ => Err(anyhow!("Bilinmeyen Jira aracı: {tool_name}")),
        }
    }
}

fn development_id(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| !s.is_empty() && s.len() <= 80 && s.bytes().all(|b| b.is_ascii_digit()))
}
fn development_matches(write: &Value, read: &Value) -> bool {
    match (write, read) {
        (Value::Object(w), Value::Object(r)) => {
            !w.is_empty()
                && w.iter()
                    .all(|(k, v)| r.get(k).is_some_and(|rv| development_matches(v, rv)))
        }
        (Value::Array(w), Value::Array(r)) => {
            w.len() == r.len() && w.iter().zip(r).all(|(w, r)| development_matches(w, r))
        }
        _ => write == read,
    }
}
fn development_present(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty() && !s.chars().any(char::is_control),
        Value::Array(v) => !v.is_empty() && v.iter().all(development_present),
        Value::Object(v) => !v.is_empty() && v.values().all(development_present),
        _ => true,
    }
}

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

/// Jira dev-status yanıtındaki depo/commit ağacını düz listeye çevirir.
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

#[cfg(test)]
mod tests {
    use super::{flatten_dev_commits, flatten_dev_prs, parse_pr_url};
    use serde_json::json;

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
