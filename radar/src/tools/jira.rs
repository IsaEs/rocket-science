use crate::client::{normalize_api_base, RadarHttp};
use crate::config::ServiceEndpoint;
use crate::tools::bitbucket::jira_keys;
use crate::tools::worktime::{jira_started, parse_duration_seconds, validate_date};
use crate::tools::{
    opt_bool, opt_str, opt_string_array, opt_u32, path_segment, req_str, McpToolSpec, ServiceTool,
};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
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

    pub async fn search_jql_fields(
        &self,
        jql: &str,
        max_results: u32,
        fields: Option<&str>,
    ) -> Result<Value> {
        let endpoint = format!("{}/search", self.api_base);
        let fields = fields.unwrap_or("summary,status,assignee,priority,updated");
        let req = self.http.get(&endpoint).bearer_auth(&*self.token).query(&[
            ("jql", jql),
            ("maxResults", &max_results.min(100).to_string()),
            ("fields", fields),
        ]);
        self.http.send_json(req, "Jira").await
    }

    pub async fn search_jql(&self, jql: &str, max_results: u32) -> Result<Value> {
        self.search_jql_fields(jql, max_results, None).await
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
        let mut fields = json!({
            "project": { "key": issue.project },
            "summary": issue.summary,
            "description": issue.description,
            "issuetype": { "name": issue.issue_type },
            "labels": issue.labels,
        });
        if let Some(priority) = issue.priority {
            fields["priority"] = json!({ "name": priority });
        }
        if let Some(parent) = issue.parent {
            fields["parent"] = json!({ "key": parent });
        }
        if let Some(assignee) = issue.assignee {
            fields["assignee"] = json!({ "name": assignee });
        }
        let endpoint = format!("{}/issue", self.api_base);
        let req = self
            .http
            .post(&endpoint)
            .bearer_auth(&*self.token)
            .json(&json!({ "fields": fields }));
        self.http.send_json(req, "Jira").await
    }

    pub async fn update_issue(&self, key: &str, fields: Value) -> Result<Value> {
        let object = fields
            .as_object()
            .filter(|fields| !fields.is_empty())
            .ok_or_else(|| anyhow!("Güncellenecek en az bir Jira alanı belirtilmeli"))?;
        let endpoint = format!("{}/issue/{}", self.api_base, path_segment(key));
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
            ("dataType", "repository"),
        ]);
        let data = self.http.send_json(req, "Jira").await?;
        Ok(json!({ "issue": key, "commits": flatten_dev_commits(&data, from, to) }))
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
    pub async fn add_worklog(&self, worklog: &AddWorklogRequest<'_>) -> Result<Value> {
        let endpoint = format!(
            "{}/issue/{}/worklog?adjustEstimate=leave",
            self.api_base,
            path_segment(worklog.key)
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
                description: "Jira Data Center üzerinde JQL sorgusu ile issue arar.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "jql": { "type": "string", "description": "JQL sorgusu (varsayılan: açık atananlar)" },
                        "limit": { "type": "integer", "description": "Maksimum sonuç sayısı (varsayılan: 10)", "default": 10 },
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
                        "assignee": { "type": "string" }
                    },
                    "required": ["project", "summary"]
                }),
            },
            McpToolSpec {
                name: "jira_update",
                description: "Jira issue özetini, açıklamasını, önceliğini, etiketlerini veya atananını günceller.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string" },
                        "summary": { "type": "string" },
                        "description": { "type": "string" },
                        "priority": { "type": "string" },
                        "labels": { "type": "array", "items": { "type": "string" } },
                        "assignee": { "type": "string" }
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
                self.search_jql_fields(jql, limit, opt_str(args, "fields"))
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
                self.update_issue(req_str(args, "key")?, fields).await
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

#[cfg(test)]
mod tests {
    use super::flatten_dev_commits;
    use serde_json::json;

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
