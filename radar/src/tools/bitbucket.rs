use crate::client::{normalize_api_base, RadarHttp};
use crate::config::ServiceEndpoint;
use crate::tools::{
    opt_str, opt_string_array, opt_u32, path_segment, req_str, McpToolSpec, ServiceTool,
};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use zeroize::Zeroizing;

pub struct PullRequestComment<'a> {
    pub project: &'a str,
    pub repo: &'a str,
    pub pr_id: u64,
    pub text: &'a str,
    pub path: Option<&'a str>,
    pub line: Option<u32>,
    pub line_type: Option<&'a str>,
    pub file_type: Option<&'a str>,
    pub diff_type: Option<&'a str>,
    pub source_path: Option<&'a str>,
    pub severity: Option<&'a str>,
    pub parent_id: Option<u64>,
    pub from_hash: Option<&'a str>,
    pub to_hash: Option<&'a str>,
    pub dry_run: bool,
}

pub struct CreatePullRequest<'a> {
    pub project: &'a str,
    pub repo: &'a str,
    pub from_ref: &'a str,
    pub to_ref: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub reviewers: &'a [String],
    pub draft: bool,
    pub dry_run: bool,
}

/// Exact TED approval contract. Ordinary Radar callers may omit it.
pub struct ExactApproval<'a> {
    pub source: &'a str,
    pub target: &'a str,
    pub from: &'a str,
    pub to: &'a str,
    pub manual: bool,
}

pub struct ApprovePullRequest<'a> {
    pub project: &'a str,
    pub repo: &'a str,
    pub pr_id: u64,
    /// Boşsa token sahibinin kullanıcı adı kullanılır.
    pub user_slug: Option<&'a str>,
    pub force: bool,
    pub dry_run: bool,
    pub exact: Option<ExactApproval<'a>>,
}

pub struct DeclinePullRequest<'a> {
    pub project: &'a str,
    pub repo: &'a str,
    pub pr_id: u64,
    pub version: Option<u64>,
    pub comment: Option<&'a str>,
    pub dry_run: bool,
}

pub struct BitbucketClient<'a> {
    http: &'a RadarHttp,
    root_url: String,
    api_base: String,
    token: Zeroizing<String>,
}

fn supports_draft_pr(version: &str) -> Result<bool> {
    let mut parts = version.split('.');
    let major = parts.next().and_then(|part| part.parse::<u32>().ok());
    let minor = parts.next().and_then(|part| part.parse::<u32>().ok());
    match (major, minor) {
        (Some(major), Some(minor)) => Ok((major, minor) >= (8, 18)),
        _ => anyhow::bail!("Bitbucket sürümü anlaşılamadı: {version}; draft PR oluşturulmadı"),
    }
}

impl<'a> BitbucketClient<'a> {
    pub fn new(http: &'a RadarHttp, cfg: &ServiceEndpoint) -> Result<Self> {
        let raw_url = cfg.base_url("Bitbucket")?;
        let root_url = raw_url
            .trim_end_matches("/rest/api/1.0")
            .trim_end_matches('/')
            .to_string();
        let api_base = normalize_api_base(&root_url, "/rest/api/1.0");
        let token = cfg.resolved_token()?;
        Ok(Self {
            http,
            root_url,
            api_base,
            token,
        })
    }

    pub async fn list_prs(
        &self,
        project: &str,
        repo: &str,
        state: &str,
        limit: u32,
    ) -> Result<Value> {
        let endpoint = format!(
            "{}/projects/{}/repos/{}/pull-requests",
            self.api_base,
            path_segment(project),
            path_segment(repo)
        );
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("state", state), ("limit", &limit.to_string())]);
        self.http.send_json(req, "Bitbucket").await
    }

    /// PRs of the token's user across all repositories (Bitbucket dashboard).
    pub async fn dashboard_prs(
        &self,
        role: Option<&str>,
        state: &str,
        limit: u32,
    ) -> Result<Value> {
        let role = role.map(str::to_ascii_uppercase);
        if role
            .as_deref()
            .is_some_and(|r| !matches!(r, "AUTHOR" | "REVIEWER" | "PARTICIPANT"))
        {
            return Err(anyhow!("role AUTHOR, REVIEWER veya PARTICIPANT olmalıdır"));
        }
        let endpoint = format!("{}/dashboard/pull-requests", self.api_base);
        let mut query = vec![
            ("state", state.to_ascii_uppercase()),
            ("limit", limit.clamp(1, 100).to_string()),
            ("order", "NEWEST".to_string()),
        ];
        if let Some(r) = role {
            query.push(("role", r));
        }
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&query);
        self.http.send_json(req, "Bitbucket").await
    }

    pub async fn list_repository_items(
        &self,
        project: &str,
        repo: &str,
        kind: &str,
        filter: Option<&str>,
        start: u32,
        limit: u32,
    ) -> Result<Value> {
        self.list_repository_items_ordered(project, repo, kind, filter, None, start, limit)
            .await
    }

    /// Like `list_repository_items`; `order_by` (branches only) is `modification`
    /// (most recently changed first) or `alphabetical`.
    #[allow(clippy::too_many_arguments)]
    pub async fn list_repository_items_ordered(
        &self,
        project: &str,
        repo: &str,
        kind: &str,
        filter: Option<&str>,
        order_by: Option<&str>,
        start: u32,
        limit: u32,
    ) -> Result<Value> {
        let order = match (kind, order_by) {
            (_, None) => None,
            ("branches", Some(o)) if o.eq_ignore_ascii_case("modification") => Some("MODIFICATION"),
            ("branches", Some(o)) if o.eq_ignore_ascii_case("alphabetical") => Some("ALPHABETICAL"),
            _ => anyhow::bail!(
                "order_by must be \"modification\" or \"alphabetical\" (branches only)"
            ),
        };
        let endpoint = format!(
            "{}/projects/{}/repos/{}/{}",
            self.api_base,
            path_segment(project),
            path_segment(repo),
            kind
        );
        let mut req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("start", start), ("limit", limit.clamp(1, 100))]);
        if let Some(filter) = filter {
            req = req.query(&[(
                if kind == "commits" {
                    "until"
                } else {
                    "filterText"
                },
                filter,
            )]);
        }
        if let Some(order) = order {
            req = req.query(&[("orderBy", order)]);
        }
        let mut page = match self.http.send_json(req, "Bitbucket").await {
            Ok(page) => page,
            Err(error) => {
                // Some Data Center servers reject a fully-qualified tag as a commits
                // `until` even when it exists. The single-tag resource can also be
                // unavailable; use the repository's paginated tag list instead.
                // Never guess from a branch, version suffix or tag object hash.
                let Some(name) = filter.and_then(|r| r.strip_prefix("refs/tags/")) else {
                    return Err(error);
                };
                if kind != "commits"
                    || name.is_empty()
                    || !error.to_string().starts_with("Bitbucket HTTP 404")
                {
                    return Err(error);
                }
                // Resolve from live data even for a non-fresh CLI caller: a cached
                // tag may have moved. TED also passes --fresh for all deploy reads.
                let live = self.http.fresh_copy();
                let sha = self
                    .resolve_exact_tag_from_list(&live, project, repo, name)
                    .await?;
                let page = live
                    .send_json(
                        live.get(&endpoint)
                            .bearer_auth(&*self.token)
                            .query(&[("start", start), ("limit", limit.clamp(1, 100))])
                            .query(&[("until", sha.as_str())]),
                        "Bitbucket",
                    )
                    .await
                    .map_err(|err| anyhow!("Bitbucket tag commit history failed: {err:#}"))?;
                if page["_radar_cache"]["status"] == "stale"
                    || page["values"].as_array().is_none()
                    || (start == 0
                        && !page["values"][0]["id"]
                            .as_str()
                            .is_some_and(|id| id.eq_ignore_ascii_case(&sha)))
                {
                    anyhow::bail!("Bitbucket tag commit history does not start at verified SHA");
                }
                page
            }
        };
        if let Some(values) = page["values"].as_array_mut() {
            for value in values {
                let text = if kind == "commits" {
                    value["message"].as_str()
                } else {
                    value["displayId"].as_str()
                };
                let keys = jira_keys(text.unwrap_or(""));
                if let Some(object) = value.as_object_mut() {
                    object.insert("jira_keys".into(), json!(keys));
                }
            }
        }
        Ok(page)
    }

    /// Search only this repository's tag namespace. `filterText` is a substring
    /// filter, not proof of identity, so compare the fully-qualified ref exactly
    /// and honor the server's pagination cursor. Bound work if a server ignores
    /// the filter or has broken pagination; never fall back to a nearby tag.
    async fn resolve_exact_tag_from_list(
        &self,
        live: &RadarHttp,
        project: &str,
        repo: &str,
        name: &str,
    ) -> Result<String> {
        const MAX_PAGES: usize = 20;
        let reference = format!("refs/tags/{name}");
        let endpoint = format!(
            "{}/projects/{}/repos/{}/tags",
            self.api_base,
            path_segment(project),
            path_segment(repo)
        );
        let mut start = 0_u64;
        for _ in 0..MAX_PAGES {
            let page = live
                .send_json(
                    live.get(&endpoint)
                        .bearer_auth(&*self.token)
                        .query(&[("filterText", name)])
                        .query(&[("start", start), ("limit", 100)]),
                    "Bitbucket",
                )
                .await
                .map_err(|err| anyhow!("Bitbucket exact tag list lookup failed: {err:#}"))?;
            if page["_radar_cache"]["status"] == "stale" {
                anyhow::bail!("Bitbucket tag list is stale; exact tag cannot be verified");
            }
            let values = page["values"]
                .as_array()
                .context("Bitbucket tag list has no values array")?;
            let mut matching = values
                .iter()
                .filter(|tag| tag["id"].as_str() == Some(&reference));
            if let Some(tag) = matching.next() {
                if matching.next().is_some() {
                    anyhow::bail!("Bitbucket tag list contains duplicate exact tag refs");
                }
                // hash can be an annotated tag object; only latestCommit is acceptable.
                let sha = tag["latestCommit"]
                    .as_str()
                    .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .context("Exact Bitbucket tag has no full commit SHA")?;
                return Ok(sha.to_ascii_lowercase());
            }
            match page["isLastPage"].as_bool() {
                Some(true) => {
                    anyhow::bail!("Exact Bitbucket tag not found in repository: {reference}")
                }
                Some(false) => {
                    start = page["nextPageStart"]
                        .as_u64()
                        .filter(|next| *next > start)
                        .context("Bitbucket tag list pagination cursor did not advance")?;
                }
                None => anyhow::bail!("Bitbucket tag list pagination metadata missing"),
            }
        }
        anyhow::bail!(
            "Bitbucket tag list page limit reached before exact tag was found: {reference}"
        )
    }

    pub async fn pr_diff(&self, project: &str, repo: &str, pr_id: u64) -> Result<Value> {
        self.pr_diff_with_options(project, repo, pr_id, None, 10, None)
            .await
    }

    pub async fn pr_diff_with_options(
        &self,
        project: &str,
        repo: &str,
        pr_id: u64,
        path: Option<&str>,
        context_lines: u32,
        whitespace: Option<&str>,
    ) -> Result<Value> {
        let endpoint = format!(
            "{}/projects/{}/repos/{}/pull-requests/{pr_id}/diff{}",
            self.api_base,
            path_segment(project),
            path_segment(repo),
            path.map(|path| {
                format!(
                    "/{}",
                    path.split('/')
                        .map(path_segment)
                        .collect::<Vec<_>>()
                        .join("/")
                )
            })
            .unwrap_or_default()
        );
        let mut req = self.http.get(&endpoint).bearer_auth(&*self.token).query(&[
            ("withComments", "false".to_string()),
            ("contextLines", context_lines.min(100).to_string()),
        ]);
        if let Some(whitespace) = whitespace {
            req = req.query(&[("whitespace", whitespace)]);
        }
        self.http.send_json(req, "Bitbucket").await
    }

    pub async fn create_pr(&self, input: &CreatePullRequest<'_>) -> Result<Value> {
        if input.project.trim().is_empty()
            || input.repo.trim().is_empty()
            || input.from_ref.trim().is_empty()
            || input.to_ref.trim().is_empty()
            || input.title.trim().is_empty()
        {
            anyhow::bail!("PR oluşturmak için project, repo, ref'ler ve title boş olamaz");
        }
        for reviewer in input.reviewers {
            if !valid_reviewer(reviewer) {
                anyhow::bail!("Geçersiz reviewer kullanıcı adı: {reviewer}");
            }
        }
        if input.reviewers.is_empty() {
            anyhow::bail!(
                "PR reviewer listesi gerekli; settings.json içinde bitbucket_default_reviewers tanımlayın veya --reviewers kullanın"
            );
        }
        let ref_id = |reference: &str| {
            if reference.starts_with("refs/") {
                reference.to_string()
            } else {
                format!("refs/heads/{reference}")
            }
        };
        let mut body = json!({
            "title": input.title,
            "description": input.description,
            "fromRef": {
                "id": ref_id(input.from_ref),
                "repository": { "slug": input.repo, "project": { "key": input.project } }
            },
            "toRef": {
                "id": ref_id(input.to_ref),
                "repository": { "slug": input.repo, "project": { "key": input.project } }
            },
            "reviewers": input.reviewers.iter().map(|name| json!({"user": {"name": name}})).collect::<Vec<_>>()
        });
        if input.draft {
            body["draft"] = json!(true);
        }
        let endpoint = format!(
            "{}/projects/{}/repos/{}/pull-requests",
            self.api_base,
            path_segment(input.project),
            path_segment(input.repo)
        );
        if input.dry_run {
            return Ok(
                json!({ "dry_run": true, "method": "POST", "path": endpoint, "body": body }),
            );
        }
        if input.draft {
            let properties = self
                .http
                .send_json(
                    self.http
                        .get(&format!("{}/application-properties", self.api_base))
                        .bearer_auth(&*self.token),
                    "Bitbucket",
                )
                .await
                .context("Draft PR için Bitbucket sürümü doğrulanamadı; PR oluşturulmadı")?;
            let version = properties["version"]
                .as_str()
                .context("Bitbucket sürümü eksik; draft PR oluşturulmadı")?;
            if !supports_draft_pr(version)? {
                anyhow::bail!("Draft PR için Bitbucket Data Center 8.18 veya üzeri gerekli (sunucu: {version}); PR oluşturulmadı");
            }
        }
        let result = self
            .http
            .send_json(
                self.http
                    .post(&endpoint)
                    .bearer_auth(&*self.token)
                    .json(&body),
                "Bitbucket",
            )
            .await?;
        if input.draft && result["draft"].as_bool() != Some(true) {
            anyhow::bail!(
                "Bitbucket PR oluşturdu ancak draft durumunu doğrulamadı. Tekrar denemeden önce PR'ı kontrol edin: {result}"
            );
        }
        Ok(result)
    }

    pub async fn view_pr(&self, project: &str, repo: &str, pr_id: u64) -> Result<Value> {
        let base = self.pr_base(project, repo, pr_id);
        let pull_request = self
            .http
            .send_json(self.http.get(&base).bearer_auth(&*self.token), "Bitbucket")
            .await?;
        let changes = self
            .paged_values(&format!("{base}/changes"), "Bitbucket")
            .await?;
        Ok(json!({ "pull_request": pull_request, "changes": changes }))
    }

    pub async fn pull_request(&self, project: &str, repo: &str, pr_id: u64) -> Result<Value> {
        let base = self.pr_base(project, repo, pr_id);
        self.http
            .send_json(self.http.get(&base).bearer_auth(&*self.token), "Bitbucket")
            .await
    }

    /// Bitbucket'ın merge ön kontrolü: `canMerge`, `conflicted` ve `vetoes` döner.
    pub async fn merge_status(&self, project: &str, repo: &str, pr_id: u64) -> Result<Value> {
        let endpoint = format!("{}/merge", self.pr_base(project, repo, pr_id));
        self.http
            .send_json(
                self.http.get(&endpoint).bearer_auth(&*self.token),
                "Bitbucket Merge",
            )
            .await
    }

    pub async fn pr_comments(&self, project: &str, repo: &str, pr_id: u64) -> Result<Value> {
        let base = self.pr_base(project, repo, pr_id);
        let activities = self
            .paged_values(&format!("{base}/activities"), "Bitbucket")
            .await?;
        Ok(json!({ "activities": activities }))
    }

    pub async fn add_pr_comment(&self, comment: &PullRequestComment<'_>) -> Result<Value> {
        if comment.text.trim().is_empty() {
            anyhow::bail!("PR yorumu boş olamaz");
        }
        let mut body = json!({ "text": comment.text });
        if let Some(severity) = comment.severity {
            let severity = severity.to_ascii_uppercase();
            if !matches!(severity.as_str(), "NORMAL" | "BLOCKER") {
                anyhow::bail!("Yorum severity NORMAL veya BLOCKER olmalı");
            }
            body["severity"] = json!(severity);
        }
        if let Some(parent_id) = comment.parent_id {
            if comment.path.is_some() {
                anyhow::bail!("Yanıt yorumu --path ile birlikte kullanılamaz");
            }
            if parent_id == 0 {
                anyhow::bail!("parent_id pozitif olmalı");
            }
            body["parent"] = json!({ "id": parent_id });
        }
        if let Some(path) = comment.path {
            let diff_type = comment
                .diff_type
                .unwrap_or("EFFECTIVE")
                .to_ascii_uppercase();
            if !matches!(diff_type.as_str(), "EFFECTIVE" | "RANGE" | "COMMIT") {
                anyhow::bail!("diff_type EFFECTIVE, RANGE veya COMMIT olmalı");
            }
            let mut anchor = json!({
                "path": path.trim_start_matches('/'),
                "diffType": diff_type
            });
            if let Some(line) = comment.line {
                if line == 0 {
                    anyhow::bail!("line pozitif olmalı");
                }
                let line_type = comment.line_type.unwrap_or("ADDED").to_ascii_uppercase();
                if !matches!(line_type.as_str(), "ADDED" | "REMOVED" | "CONTEXT") {
                    anyhow::bail!("line_type ADDED, REMOVED veya CONTEXT olmalı");
                }
                let file_type = comment
                    .file_type
                    .map(str::to_ascii_uppercase)
                    .unwrap_or_else(|| {
                        if line_type == "REMOVED" { "FROM" } else { "TO" }.to_string()
                    });
                if !matches!(file_type.as_str(), "FROM" | "TO")
                    || (line_type == "REMOVED" && file_type != "FROM")
                    || (line_type == "ADDED" && file_type != "TO")
                {
                    anyhow::bail!("file_type line_type ile uyumlu FROM veya TO olmalı");
                }
                anchor["fileType"] = json!(file_type);
                anchor["lineType"] = json!(line_type);
                anchor["line"] = json!(line);
            } else if comment.line_type.is_some() || comment.file_type.is_some() {
                anyhow::bail!("line_type veya file_type kullanıldığında line da belirtilmeli");
            }
            if let Some(source_path) = comment.source_path {
                anchor["srcPath"] = json!(source_path.trim_start_matches('/'));
            }
            if let Some(hash) = comment.from_hash {
                anchor["fromHash"] = json!(hash);
            }
            if let Some(hash) = comment.to_hash {
                anchor["toHash"] = json!(hash);
            }
            body["anchor"] = anchor;
        } else if comment.line.is_some()
            || comment.line_type.is_some()
            || comment.file_type.is_some()
            || comment.diff_type.is_some()
            || comment.source_path.is_some()
            || comment.from_hash.is_some()
            || comment.to_hash.is_some()
        {
            anyhow::bail!(
                "line, line_type, source_path ve commit hash alanları için path zorunludur"
            );
        }

        let endpoint = format!(
            "{}/comments",
            self.pr_base(comment.project, comment.repo, comment.pr_id)
        );
        if comment.dry_run {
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
                "Bitbucket",
            )
            .await
    }

    pub async fn delete_pr_comment(
        &self,
        project: &str,
        repo: &str,
        pr_id: u64,
        comment_id: u64,
        version: Option<u64>,
        dry_run: bool,
    ) -> Result<Value> {
        let base = format!(
            "{}/comments/{comment_id}",
            self.pr_base(project, repo, pr_id)
        );
        let version = if let Some(version) = version {
            version
        } else {
            let current = self
                .http
                .send_json(self.http.get(&base).bearer_auth(&*self.token), "Bitbucket")
                .await?;
            current["version"]
                .as_u64()
                .ok_or_else(|| anyhow!("Bitbucket yorum versiyonu okunamadı"))?
        };
        let endpoint = format!("{base}?version={version}");
        if dry_run {
            return Ok(json!({ "dry_run": true, "method": "DELETE", "path": endpoint }));
        }
        self.http
            .send_json(
                self.http.delete(&endpoint).bearer_auth(&*self.token),
                "Bitbucket",
            )
            .await?;
        Ok(json!({ "deleted_comment_id": comment_id, "version": version }))
    }

    pub async fn set_pr_status(
        &self,
        project: &str,
        repo: &str,
        pr_id: u64,
        user_slug: &str,
        status: &str,
        dry_run: bool,
    ) -> Result<Value> {
        if project.trim().is_empty() || repo.trim().is_empty() || user_slug.trim().is_empty() {
            anyhow::bail!("project, repo ve user_slug boş olamaz");
        }
        let status = status.to_ascii_uppercase();
        if !matches!(status.as_str(), "APPROVED" | "NEEDS_WORK" | "UNAPPROVED") {
            anyhow::bail!("Review status APPROVED, NEEDS_WORK veya UNAPPROVED olmalı");
        }
        let endpoint = format!(
            "{}/participants/{}",
            self.pr_base(project, repo, pr_id),
            path_segment(user_slug)
        );
        let body = json!({ "status": status });
        if dry_run {
            return Ok(json!({ "dry_run": true, "method": "PUT", "path": endpoint, "body": body }));
        }
        self.http
            .send_json(
                self.http
                    .put(&endpoint)
                    .bearer_auth(&*self.token)
                    .json(&body),
                "Bitbucket",
            )
            .await
    }

    /// Token sahibinin Bitbucket kullanıcı adını (slug) döner.
    pub async fn current_user_slug(&self) -> Result<String> {
        let endpoint = format!("{}/plugins/servlet/applinks/whoami", self.root_url);
        let name = self
            .http
            .fresh_copy()
            .send_text(
                self.http.get(&endpoint).bearer_auth(&*self.token),
                "Bitbucket",
            )
            .await?;
        let name = name.trim();
        if name.is_empty() {
            anyhow::bail!("Bitbucket kullanıcısı belirlenemedi; --user-slug verin");
        }
        Ok(name.to_string())
    }

    /// New exact gate paths require complete fresh evidence; legacy list
    /// callers retain their existing capped/partial behavior.
    async fn exact_pages(
        &self,
        live: &RadarHttp,
        endpoint: &str,
        service: &str,
        identity: impl Fn(&Value) -> Result<String>,
    ) -> Result<Vec<Value>> {
        const MAX_PAGES: usize = 20;
        const PAGE_SIZE: u64 = 100;
        const MAX_ITEMS: usize = 2_000;
        let mut values = Vec::new();
        let mut keys = std::collections::HashSet::new();
        let mut start = 0_u64;
        for _ in 0..MAX_PAGES {
            let page = live
                .send_json(
                    live.get(endpoint)
                        .bearer_auth(&*self.token)
                        .query(&[("start", start), ("limit", PAGE_SIZE)]),
                    service,
                )
                .await?;
            anyhow::ensure!(
                page["_radar_cache"]["status"] != "stale",
                "{service} page is stale"
            );
            let rows = page["values"]
                .as_array()
                .context("Exact page missing values")?;
            let limit = page["limit"]
                .as_u64()
                .filter(|n| *n > 0 && *n <= PAGE_SIZE)
                .context("Exact page limit missing or invalid")?;
            anyhow::ensure!(
                page["start"].as_u64() == Some(start)
                    && page["size"].as_u64() == Some(rows.len() as u64)
                    && rows.len() as u64 <= limit,
                "{service} page metadata mismatched"
            );
            anyhow::ensure!(
                values.len() + rows.len() <= MAX_ITEMS,
                "{service} item limit exceeded"
            );
            for row in rows {
                anyhow::ensure!(
                    keys.insert(identity(row)?),
                    "Duplicate {service} row across pages"
                );
                values.push(row.clone());
            }
            match page["isLastPage"].as_bool() {
                Some(true) => return Ok(values),
                Some(false) => {
                    anyhow::ensure!(!rows.is_empty(), "Empty non-final {service} page");
                    start = page["nextPageStart"]
                        .as_u64()
                        .filter(|n| *n > start)
                        .context("Exact pagination cursor did not advance")?;
                }
                None => anyhow::bail!("{service} pagination metadata missing"),
            }
        }
        anyhow::bail!("{service} page limit reached without complete evidence")
    }

    async fn exact_approval_builds(&self, live: &RadarHttp, endpoint: &str) -> Result<Value> {
        let mut values = self
            .exact_pages(live, endpoint, "Bitbucket Build Status", |row| {
                let key = row["key"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .context("Build status key missing")?;
                anyhow::ensure!(
                    matches!(
                        row["state"].as_str(),
                        Some("SUCCESSFUL" | "FAILED" | "INPROGRESS")
                    ),
                    "Unknown build status; complete approval evidence unavailable"
                );
                Ok(key.to_owned())
            })
            .await?;
        values.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        Ok(json!({"values":values,"exact_complete":true}))
    }

    pub async fn complete_pr_comments(
        &self,
        project: &str,
        repo: &str,
        pr_id: u64,
    ) -> Result<Value> {
        let live = self.http.fresh_copy();
        let endpoint = format!("{}/activities", self.pr_base(project, repo, pr_id));
        let values = self
            .exact_pages(&live, &endpoint, "Bitbucket PR Activities", |row| {
                let id = row["id"].as_u64().context("Activity ID missing")?;
                Ok(id.to_string())
            })
            .await?;
        Ok(json!({"activities":values,"exact_complete":true}))
    }

    /// PR'ı onaylamadan önce durum, yazar, conflict ve build kontrollerini yapar.
    /// Kontrol başarısızsa onay gönderilmez (`force` ile atlanabilir).
    pub async fn approve_pr(&self, input: &ApprovePullRequest<'_>) -> Result<Value> {
        if input.project.trim().is_empty() || input.repo.trim().is_empty() {
            anyhow::bail!("project ve repo boş olamaz");
        }
        if input.exact.is_some() {
            anyhow::ensure!(!input.force, "Exact approval cannot use --force");
        }
        let user_slug = match input.user_slug.map(str::trim) {
            Some(slug) if !slug.is_empty() => slug.to_string(),
            _ if input.exact.is_some() => {
                anyhow::bail!("Exact approval requires configured reviewer")
            }
            _ => self.current_user_slug().await?,
        };
        let live = self.http.fresh_copy();
        let base = self.pr_base(input.project, input.repo, input.pr_id);
        if let Some(exact) = &input.exact {
            match self.current_user_slug().await {
                Ok(actor) if actor.eq_ignore_ascii_case(&user_slug) => {}
                Ok(_) => {
                    return Ok(exact_read_denied(
                        input,
                        exact,
                        &user_slug,
                        "reviewer",
                        "Ayarlar'daki Bitbucket kullanıcı adı token sahibiyle eşleşmiyor; Radar profilini ve kullanıcı adını kontrol edin.".into(),
                    ))
                }
                Err(err) => {
                    return Ok(exact_read_denied(
                        input,
                        exact,
                        &user_slug,
                        "reviewer",
                        format!("Bitbucket token sahibi doğrulanamadı; Radar bağlantısını kontrol edin: {err:#}"),
                    ))
                }
            }
        }
        let pr = match live
            .send_json(self.http.get(&base).bearer_auth(&*self.token), "Bitbucket")
            .await
        {
            Ok(pr) => pr,
            Err(err) => {
                if let Some(exact) = &input.exact {
                    return Ok(exact_read_denied(
                        input,
                        exact,
                        &user_slug,
                        "pr",
                        format!("PR read failed: {err:#}"),
                    ));
                } else {
                    return Err(err);
                }
            }
        };
        let merge = if pr["state"] == "OPEN" {
            live.send_json(
                self.http
                    .get(&format!("{base}/merge"))
                    .bearer_auth(&*self.token),
                "Bitbucket Merge",
            )
            .await
            .unwrap_or_else(|err| json!({ "_error": err.to_string() }))
        } else {
            Value::Null
        };
        let builds = match pr["fromRef"]["latestCommit"].as_str() {
            Some(commit) if !commit.trim().is_empty() => {
                let endpoint = format!(
                    "{}/rest/build-status/1.0/commits/{}",
                    self.root_url,
                    path_segment(commit.trim())
                );
                let result = if input.exact.is_some() {
                    self.exact_approval_builds(&live, &endpoint).await
                } else {
                    live.send_json(
                        self.http.get(&endpoint).bearer_auth(&*self.token),
                        "Bitbucket Build Status",
                    )
                    .await
                };
                result.unwrap_or_else(|err| json!({ "_error": err.to_string() }))
            }
            _ => Value::Null,
        };
        let validation = evaluate_approval(&pr, &merge, &builds, &user_slug);
        if let Some(exact) = &input.exact {
            let identity = |v: &Value| exact_approval_identity(v, input, exact, &user_slug);
            let identity_error = identity(&pr).err();
            let identity_ok = identity_error.is_none();
            let mut validation = if exact.manual {
                validation
            } else {
                exact_auto_validation(&pr, &merge, &builds, &user_slug)
            };
            let eligible = identity_ok
                && (exact.manual || automatic_approval_checks(&validation, &merge, &builds));
            let already = identity_ok && review_is_approved(&pr, &user_slug, exact.manual);
            // A login/slug alias conflict between the broad UI status and
            // canonical reviewer record is ambiguous; never turn an existing
            // approval observation into a second participant write.
            if identity_ok && validation["already_approved"] != json!(already) {
                return Ok(exact_read_denied(
                    input,
                    exact,
                    &user_slug,
                    "reviewer_status",
                    "Reviewer kimliği veya onay durumu çelişkili; Bitbucket'ta kontrol edin."
                        .into(),
                ));
            }
            validation["already_approved"] = json!(already);
            let mut report = exact_report(input, exact, &user_slug, validation);
            report["eligible"] = json!(eligible);
            report["approved"] = json!(already);
            report["revision_verified"] =
                json!(already && reviewed_commit(&pr, &user_slug) == Some(exact.source));
            report["message"] = json!(if already {
                "Already approved; observation only"
            } else if eligible {
                "Exact approval preflight passed"
            } else {
                "Exact PR identity/reviewer or approval checks failed; no approval sent"
            });
            if let Some((check, detail)) = identity_error {
                return Ok(reject_before_dispatch(report, check, detail.into()));
            }
            if !eligible || already || input.dry_run {
                return Ok(report);
            }
            // Automatic approval's build/merge conditions are mutable even
            // with unchanged refs. Re-read complete fresh facts immediately
            // before the final PR GET. Any changed or unknown fact is no-write.
            if !exact.manual {
                let final_merge = match live
                    .send_json(
                        self.http
                            .get(&format!("{base}/merge"))
                            .bearer_auth(&*self.token),
                        "Bitbucket Merge",
                    )
                    .await
                {
                    Ok(v) => v,
                    Err(err) => {
                        return Ok(reject_before_dispatch(
                            report,
                            "merge_recheck",
                            format!("Final merge read failed: {err:#}"),
                        ))
                    }
                };
                let endpoint = format!(
                    "{}/rest/build-status/1.0/commits/{}",
                    self.root_url,
                    path_segment(exact.source)
                );
                let final_builds = match self.exact_approval_builds(&live, &endpoint).await {
                    Ok(v) => v,
                    Err(err) => {
                        return Ok(reject_before_dispatch(
                            report,
                            "builds_recheck",
                            format!("Final build evidence unavailable: {err:#}"),
                        ))
                    }
                };
                let final_validation =
                    exact_auto_validation(&pr, &final_merge, &final_builds, &user_slug);
                if !automatic_approval_checks(&final_validation, &final_merge, &final_builds)
                    || final_merge != merge
                    || final_builds != builds
                {
                    report["validation"] = final_validation;
                    return Ok(reject_before_dispatch(
                        report,
                        "automatic_recheck",
                        "Build or merge facts changed or failed".into(),
                    ));
                }
            }
            // The last fresh GET revalidates exact refs/actor/state immediately
            // before the non-conditional participant PUT. No fallback to raw status.
            let current = match live
                .send_json(self.http.get(&base).bearer_auth(&*self.token), "Bitbucket")
                .await
            {
                Ok(v) => v,
                Err(err) => {
                    return Ok(reject_before_dispatch(
                        report,
                        "pr_recheck",
                        format!("Final PR read failed: {err:#}"),
                    ))
                }
            };
            if let Err((check, detail)) = identity(&current) {
                return Ok(reject_before_dispatch(
                    report,
                    check,
                    format!("Son kontrolde: {detail}"),
                ));
            }
            if review_is_approved(&current, &user_slug, exact.manual) {
                report["approved"] = json!(true);
                report["revision_verified"] =
                    json!(reviewed_commit(&current, &user_slug) == Some(exact.source));
                report["validation"]["already_approved"] = json!(true);
                report["message"] = json!("Already approved; observation only");
                return Ok(report);
            }
            let result = self
                .set_pr_status(
                    input.project,
                    input.repo,
                    input.pr_id,
                    &user_slug,
                    "APPROVED",
                    false,
                )
                .await?;
            // Do not infer a definite send from a malformed/ambiguous success body.
            anyhow::ensure!(
                reviewer_matches(&result["user"], &user_slug)
                    && exact_reviewer_approved(&result, false) == Some(true),
                "Approval response does not prove the expected participant/status; reconcile remotely"
            );
            anyhow::ensure!(
                match result.get("lastReviewedCommit") {
                    None | Some(Value::Null) => true,
                    Some(Value::String(s)) => s == exact.source,
                    _ => false,
                },
                "Approval response has invalid or different source commit evidence; reconcile remotely"
            );
            report["approved"] = json!(true);
            report["dispatched"] = json!(true);
            report["revision_verified"] =
                json!(result["lastReviewedCommit"].as_str() == Some(exact.source));
            report["result"] = result;
            report["message"] = json!("Exact approval sent");
            return Ok(report);
        }
        let passed = validation["ok"].as_bool() == Some(true);
        let already = validation["already_approved"].as_bool() == Some(true);
        let mut report = json!({
            "project": input.project,
            "repo": input.repo,
            "pr": input.pr_id,
            "user_slug": user_slug,
            "source_commit": pr["fromRef"]["latestCommit"],
            "validation": validation,
            "forced": input.force && !passed,
            "approved": false,
        });
        if already {
            report["approved"] = json!(true);
            report["message"] = json!("PR bu kullanıcı tarafından zaten onaylanmış");
            return Ok(report);
        }
        if !passed && !input.force {
            report["message"] =
                json!("Ön kontroller başarısız; onay gönderilmedi (--force ile zorlanabilir)");
            return Ok(report);
        }
        let result = self
            .set_pr_status(
                input.project,
                input.repo,
                input.pr_id,
                &user_slug,
                "APPROVED",
                input.dry_run,
            )
            .await?;
        if input.dry_run {
            report["dry_run"] = json!(true);
            report["request"] = result;
        } else {
            report["approved"] = json!(true);
            report["result"] = result;
        }
        Ok(report)
    }

    /// Açık bir PR'ı reddeder (decline). İstenirse önce gerekçe yorumu ekler.
    pub async fn decline_pr(&self, input: &DeclinePullRequest<'_>) -> Result<Value> {
        if input.project.trim().is_empty() || input.repo.trim().is_empty() {
            anyhow::bail!("project ve repo boş olamaz");
        }
        let comment = input.comment.map(str::trim).filter(|c| !c.is_empty());
        let base = self.pr_base(input.project, input.repo, input.pr_id);
        let pr = self
            .http
            .fresh_copy()
            .send_json(self.http.get(&base).bearer_auth(&*self.token), "Bitbucket")
            .await?;
        let state = pr["state"].as_str().unwrap_or("UNKNOWN");
        if state != "OPEN" {
            anyhow::bail!("PR #{} OPEN değil ({state}); decline edilemez", input.pr_id);
        }
        let version = match input.version {
            Some(version) => version,
            None => pr["version"]
                .as_u64()
                .ok_or_else(|| anyhow!("Bitbucket PR versiyonu okunamadı"))?,
        };
        let endpoint = format!("{base}/decline?version={version}");
        let body = json!({ "version": version });
        if input.dry_run {
            return Ok(json!({
                "dry_run": true,
                "method": "POST",
                "path": endpoint,
                "body": body,
                "comment": comment,
                "title": pr["title"],
            }));
        }
        let comment_result = match comment {
            Some(text) => Some(
                self.http
                    .send_json(
                        self.http
                            .post(&format!("{base}/comments"))
                            .bearer_auth(&*self.token)
                            .json(&json!({ "text": text })),
                        "Bitbucket",
                    )
                    .await?,
            ),
            None => None,
        };
        let result = self
            .http
            .send_json(
                self.http
                    .post(&endpoint)
                    .bearer_auth(&*self.token)
                    .json(&body),
                "Bitbucket",
            )
            .await?;
        Ok(json!({
            "declined": true,
            "pr": input.pr_id,
            "state": result["state"],
            "comment_id": comment_result.as_ref().map(|c| c["id"].clone()),
            "result": result,
        }))
    }

    fn pr_base(&self, project: &str, repo: &str, pr_id: u64) -> String {
        format!(
            "{}/projects/{}/repos/{}/pull-requests/{pr_id}",
            self.api_base,
            path_segment(project),
            path_segment(repo)
        )
    }

    async fn paged_values(&self, endpoint: &str, service: &str) -> Result<Vec<Value>> {
        const PAGE_SIZE: u32 = 100;
        const MAX_ITEMS: usize = 2_000;
        let mut values = Vec::new();
        let mut start = 0_u64;
        loop {
            let page: Value = self
                .http
                .send_json(
                    self.http
                        .get(endpoint)
                        .bearer_auth(&*self.token)
                        .query(&[("start", start), ("limit", u64::from(PAGE_SIZE))]),
                    service,
                )
                .await?;
            if let Some(page_values) = page["values"].as_array() {
                values.extend(page_values.iter().take(MAX_ITEMS - values.len()).cloned());
            }
            if values.len() >= MAX_ITEMS || page["isLastPage"].as_bool() != Some(false) {
                break;
            }
            let Some(next) = page["nextPageStart"].as_u64() else {
                break;
            };
            if next <= start {
                anyhow::bail!("Bitbucket sayfalama imleci ilerlemiyor");
            }
            start = next;
        }
        Ok(values)
    }

    fn file_endpoint(&self, project: &str, repo: &str, kind: &str, path: &str) -> String {
        let encoded = path
            .split('/')
            .filter(|p| !p.is_empty())
            .map(path_segment)
            .collect::<Vec<_>>()
            .join("/");
        format!(
            "{}/projects/{}/repos/{}/{kind}/{encoded}",
            self.api_base,
            path_segment(project),
            path_segment(repo),
        )
    }

    /// Klasör içeriği (alt öğeler) veya dosya satırları; `at` branch/tag/commit.
    pub async fn browse(
        &self,
        project: &str,
        repo: &str,
        path: &str,
        at: Option<&str>,
        start: u32,
        limit: u32,
    ) -> Result<Value> {
        let mut req = self
            .http
            .get(&self.file_endpoint(project, repo, "browse", path))
            .bearer_auth(&*self.token)
            .query(&[("start", start), ("limit", limit.clamp(1, 1000))]);
        if let Some(at) = at {
            req = req.query(&[("at", at)]);
        }
        self.http.send_json(req, "Bitbucket").await
    }

    /// Dosyanın ham içeriği.
    pub async fn raw(
        &self,
        project: &str,
        repo: &str,
        path: &str,
        at: Option<&str>,
    ) -> Result<String> {
        if path.trim_matches('/').is_empty() {
            anyhow::bail!("raw için dosya yolu gerekli");
        }
        let mut req = self
            .http
            .get(&self.file_endpoint(project, repo, "raw", path))
            .bearer_auth(&*self.token);
        if let Some(at) = at {
            req = req.query(&[("at", at)]);
        }
        self.http.send_text(req, "Bitbucket Raw").await
    }

    /// Bitbucket Data Center kod araması (7.x+ arama servisi gerekir).
    pub async fn search_code(
        &self,
        query: &str,
        project: Option<&str>,
        repo: Option<&str>,
        limit: u32,
    ) -> Result<Value> {
        if query.trim().is_empty() {
            anyhow::bail!("Arama sorgusu boş");
        }
        let mut body = json!({
            "query": query,
            "entities": { "code": {} },
            "limits": { "primary": limit.clamp(1, 100) },
        });
        if let Some(project) = project {
            body["filters"] = json!({ "projectkey": [project] });
            if let Some(repo) = repo {
                body["filters"]["repository"] = json!([repo]);
            }
        } else if repo.is_some() {
            anyhow::bail!("--repo için --project de verilmeli");
        }
        let req = self
            .http
            .post(&format!("{}/rest/search/latest/search", self.root_url))
            .bearer_auth(&*self.token)
            .json(&body);
        self.http.send_json(req, "Bitbucket Search").await
    }

    /// Every build status of a commit, paged to the end. One complete list
    /// (`start` 0, `size`, `isLastPage` true) or an error; never a truncated list.
    pub async fn build_status_all(&self, commit_hash: &str) -> Result<Value> {
        let commit_hash = commit_hash.trim();
        // A bounded full read must target one commit, not an arbitrary path. Keep
        // the legacy single-page reader unchanged; SHA-1 and SHA-256 abbreviations
        // are accepted here just as normal Git commit hashes are.
        anyhow::ensure!(
            !commit_hash.is_empty()
                && commit_hash.len() <= 64
                && commit_hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "Bitbucket Build Status: commit hash must be non-empty hexadecimal (max 64 characters)"
        );
        let endpoint = format!(
            "{}/rest/build-status/1.0/commits/{}",
            self.root_url, commit_hash
        );
        let values = self
            .all_pages(&endpoint, &[], "Bitbucket Build Status")
            .await?;
        Ok(json!({ "values": values, "size": values.len(), "start": 0, "isLastPage": true }))
    }

    /// The branch whose `displayId` is exactly `name`, found by paging through
    /// every filter match. `values` holds that one branch (or none).
    pub async fn exact_branch(&self, project: &str, repo: &str, name: &str) -> Result<Value> {
        let endpoint = format!(
            "{}/projects/{}/repos/{}/branches",
            self.api_base,
            path_segment(project),
            path_segment(repo)
        );
        let all = self
            .all_pages(&endpoint, &[("filterText", name)], "Bitbucket Branches")
            .await?;
        let values: Vec<Value> = all
            .into_iter()
            .filter(|b| b["displayId"].as_str() == Some(name))
            .collect();
        Ok(json!({ "values": values, "size": values.len(), "start": 0, "isLastPage": true }))
    }

    /// Pages of 100 until `isLastPage`; fails instead of truncating above the cap.
    async fn all_pages(
        &self,
        endpoint: &str,
        extra: &[(&str, &str)],
        service: &str,
    ) -> Result<Vec<Value>> {
        const PAGE_SIZE: u64 = 100;
        const MAX_PAGES: usize = 50;
        let mut values = Vec::new();
        let mut start = 0_u64;
        for _ in 0..MAX_PAGES {
            let page: Value = self
                .http
                .send_json(
                    self.http
                        .get(endpoint)
                        .bearer_auth(&*self.token)
                        .query(&[("start", start), ("limit", PAGE_SIZE)])
                        .query(extra),
                    service,
                )
                .await?;
            // Validate each upstream page before aggregating. In particular,
            // never discard a stale-cache marker or manufacture complete
            // evidence from a mismatched cursor/size.
            if page["_radar_cache"]["status"] == "stale" || page.get("_error").is_some() {
                anyhow::bail!("{service}: stale or erroneous page");
            }
            let Some(items) = page["values"].as_array() else {
                anyhow::bail!("{service}: sayfa 'values' içermiyor");
            };
            if page["start"].as_u64() != Some(start) {
                anyhow::bail!("{service}: upstream page start does not match requested cursor");
            }
            if page["size"].as_u64() != Some(items.len() as u64) || items.len() as u64 > PAGE_SIZE {
                anyhow::bail!(
                    "{service}: upstream page size is missing, mismatched or exceeds bound"
                );
            }
            values.extend(items.iter().cloned());
            match page["isLastPage"].as_bool() {
                Some(true) => return Ok(values),
                Some(false) => {}
                None => anyhow::bail!("{service}: isLastPage bilgisi yok"),
            }
            let next = page["nextPageStart"].as_u64().unwrap_or(0);
            if items.is_empty() || next <= start || next < start.saturating_add(items.len() as u64)
            {
                anyhow::bail!("{service}: sayfalama imleci ilerlemiyor veya sayfa boş/çakışıyor");
            }
            start = next;
        }
        anyhow::bail!("{service}: {MAX_PAGES} sayfadan fazla sonuç, liste tam okunamadı")
    }

    pub async fn build_status(&self, commit_hash: &str) -> Result<Value> {
        let endpoint = format!(
            "{}/rest/build-status/1.0/commits/{}",
            self.root_url,
            commit_hash.trim()
        );
        let req = self.http.get(&endpoint).bearer_auth(&*self.token);
        self.http.send_json(req, "Bitbucket Build Status").await
    }
}

#[async_trait]
impl<'a> ServiceTool for BitbucketClient<'a> {
    fn tool_specs() -> Vec<McpToolSpec> {
        vec![
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "bitbucket_commits",
                description: "Bitbucket repository commit listesini sayfalı getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" }, "repo": { "type": "string" },
                        "ref": { "type": "string" }, "start": { "type": "integer", "minimum": 0 },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 }
                    }, "required": ["project", "repo"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "bitbucket_branches",
                description: "Bitbucket repository branch listesini sayfalı getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" }, "repo": { "type": "string" },
                        "filter": { "type": "string" }, "start": { "type": "integer", "minimum": 0 },
                        "order_by": { "type": "string", "enum": ["modification", "alphabetical"], "description": "modification: en son değişen branch önce" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 }
                    }, "required": ["project", "repo"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "bitbucket_prs",
                description: "Bitbucket Data Center üzerinde proje ve repo bazlı Pull Request listesini getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string", "description": "Bitbucket proje anahtarı (örn. CORE)" },
                        "repo": { "type": "string", "description": "Repository slug adı (örn. payment-service)" },
                        "state": { "type": "string", "description": "PR durumu: OPEN, MERGED, DECLINED, ALL", "default": "OPEN" },
                        "limit": { "type": "integer", "description": "Maksimum PR sayısı", "default": 25 }
                    },
                    "required": ["project", "repo"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "bitbucket_dashboard_prs",
                description: "Token sahibinin tüm repolardaki PR'larını getirir (yazar, reviewer veya katılımcı olarak).",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "role": { "type": "string", "enum": ["AUTHOR", "REVIEWER", "PARTICIPANT"] },
                        "state": { "type": "string", "description": "OPEN, MERGED, DECLINED, ALL", "default": "OPEN" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 }
                    }
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "bitbucket_diff",
                description: "Belirli bir Pull Request'in kod diff içeriğini getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string", "description": "Bitbucket proje anahtarı" },
                        "repo": { "type": "string", "description": "Repository slug adı" },
                        "pr": { "type": "integer", "description": "Pull Request ID" },
                        "path": { "type": "string", "description": "İsteğe bağlı dosya yolu" },
                        "context_lines": { "type": "integer", "default": 10 },
                        "whitespace": { "type": "string" },
                        "format": { "type": "string", "enum": ["compact", "text", "json"], "default": "json" }
                    },
                    "required": ["project", "repo", "pr"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "bitbucket_builds",
                description: "Verilen commit hash için Bitbucket Data Center CI/CD build statülerini getirir. all=true tüm sayfaları sınırlı olarak okur; eksik liste yerine hata döndürür, onay vermez.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "commit": { "type": "string", "description": "Git commit hash değeri" },
                        "all": { "type": "boolean", "default": false, "description": "Tam liste; en fazla 50 sayfa, sayfa başına 100 kayıt" }
                    },
                    "required": ["commit"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "bitbucket_create_pr",
                description: "Bitbucket Data Center pull request oluşturur; reviewer listesi settings.json'dan veya reviewers girdisinden alınır. Yapılandırılmadıysa reviewers gönderin.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" },
                        "repo": { "type": "string" },
                        "from_ref": { "type": "string" },
                        "to_ref": { "type": "string" },
                        "title": { "type": "string" },
                        "description": { "type": "string" },
                        "reviewers": { "type": "array", "items": { "type": "string" } },
                        "draft": { "type": "boolean", "default": false, "description": "Draft PR oluşturur (Bitbucket Data Center 8.18+)" },
                        "dry_run": { "type": "boolean", "default": false }
                    },
                    "required": ["project", "repo", "from_ref", "to_ref", "title"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "bitbucket_view_pr",
                description: "Pull request ayrıntılarını ve değişen dosyaları getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" },
                        "repo": { "type": "string" },
                        "pr": { "type": "integer" }
                    },
                    "required": ["project", "repo", "pr"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "bitbucket_merge_status",
                description: "Bitbucket PR merge ön kontrolünün ham canMerge/conflicted/vetoes durumunu okur. Merge/onay yapmaz; sonuç işlem yetkisi veya kesin güncel commit kanıtı değildir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string", "minLength": 1 },
                        "repo": { "type": "string", "minLength": 1 },
                        "pr": { "type": "integer", "minimum": 0 }
                    },
                    "required": ["project", "repo", "pr"],
                    "additionalProperties": false
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "bitbucket_pr_comments",
                description: "Pull request yorumlarını ve review aktivitelerini listeler. complete=true, yalnız güncel ve tamamlanmış sayfalama kanıtı döner; eksik veri hatadır. Onay/merge yetkisi vermez.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" },
                        "repo": { "type": "string" },
                        "pr": { "type": "integer" },
                        "complete": { "type": "boolean", "default": false, "description": "CLI --complete ile aynı: cache okumasını atla, en çok 20 sayfa/2000 aktivite; eksik sayfalama veya tekrar eden ID hatadır." }
                    },
                    "required": ["project", "repo", "pr"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "bitbucket_comment_pr",
                description: "Pull request'e genel, dosya, satır veya yanıt yorumu ekler; dry_run ile önizler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" },
                        "repo": { "type": "string" },
                        "pr": { "type": "integer" },
                        "text": { "type": "string" },
                        "path": { "type": "string" },
                        "line": { "type": "integer" },
                        "line_type": { "type": "string", "enum": ["ADDED", "REMOVED", "CONTEXT"] },
                        "file_type": { "type": "string", "enum": ["FROM", "TO"] },
                        "diff_type": { "type": "string", "enum": ["EFFECTIVE", "RANGE", "COMMIT"] },
                        "source_path": { "type": "string" },
                        "severity": { "type": "string", "enum": ["NORMAL", "BLOCKER"] },
                        "parent_id": { "type": "integer" },
                        "from_hash": { "type": "string" },
                        "to_hash": { "type": "string" },
                        "dry_run": { "type": "boolean", "default": false }
                    },
                    "required": ["project", "repo", "pr", "text"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "bitbucket_delete_pr_comment",
                description: "Pull request yorumunu siler; dry_run ile önizler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" },
                        "repo": { "type": "string" },
                        "pr": { "type": "integer" },
                        "comment_id": { "type": "integer" },
                        "version": { "type": "integer" },
                        "dry_run": { "type": "boolean", "default": false }
                    },
                    "required": ["project", "repo", "pr", "comment_id"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "bitbucket_review_status",
                description: "Kullanıcı PR review durumunu günceller; dry_run ile önizler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" },
                        "repo": { "type": "string" },
                        "pr": { "type": "integer" },
                        "user_slug": { "type": "string" },
                        "status": { "type": "string", "enum": ["APPROVED", "NEEDS_WORK", "UNAPPROVED"] },
                        "dry_run": { "type": "boolean", "default": false }
                    },
                    "required": ["project", "repo", "pr", "user_slug", "status"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "bitbucket_approve_pr",
                description: "PR'ı ön kontrollerle onaylar: OPEN/draft, kendi PR'ı, merge conflict ve son commit build durumu. Kontrol başarısızsa onay gönderilmez (force ile zorlanır); user_slug boşsa token sahibi kullanılır.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" },
                        "repo": { "type": "string" },
                        "pr": { "type": "integer" },
                        "user_slug": { "type": "string" },
                        "force": { "type": "boolean", "default": false },
                        "dry_run": { "type": "boolean", "default": false }
                    },
                    "required": ["project", "repo", "pr"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "bitbucket_decline_pr",
                description: "Açık PR'ı reddeder (decline); comment verilirse önce gerekçe yorumu ekler. dry_run ile önizler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string" },
                        "repo": { "type": "string" },
                        "pr": { "type": "integer" },
                        "comment": { "type": "string" },
                        "version": { "type": "integer" },
                        "dry_run": { "type": "boolean", "default": false }
                    },
                    "required": ["project", "repo", "pr"]
                }),
            },
        ]
    }

    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value> {
        match tool_name {
            "bitbucket_commits" | "bitbucket_branches" => {
                let commits = tool_name == "bitbucket_commits";
                self.list_repository_items_ordered(
                    req_str(args, "project")?,
                    req_str(args, "repo")?,
                    if commits { "commits" } else { "branches" },
                    opt_str(args, if commits { "ref" } else { "filter" }),
                    if commits {
                        None
                    } else {
                        opt_str(args, "order_by")
                    },
                    opt_u32(args, "start", 0),
                    opt_u32(args, "limit", 25),
                )
                .await
            }
            "bitbucket_prs" => {
                let project = req_str(args, "project")?;
                let repo = req_str(args, "repo")?;
                let state = opt_str(args, "state").unwrap_or("OPEN");
                let limit = opt_u32(args, "limit", 25);
                self.list_prs(project, repo, state, limit).await
            }
            "bitbucket_dashboard_prs" => {
                self.dashboard_prs(
                    opt_str(args, "role"),
                    opt_str(args, "state").unwrap_or("OPEN"),
                    opt_u32(args, "limit", 25),
                )
                .await
            }
            "bitbucket_diff" => {
                let project = req_str(args, "project")?;
                let repo = req_str(args, "repo")?;
                let pr_id = args.get("pr").and_then(|v| v.as_u64()).ok_or_else(|| {
                    anyhow!("Eksik veya geçersiz parametre: 'pr' (integer bekleniyor)")
                })?;
                let diff = self
                    .pr_diff_with_options(
                        project,
                        repo,
                        pr_id,
                        opt_str(args, "path"),
                        opt_u32(args, "context_lines", 10),
                        opt_str(args, "whitespace"),
                    )
                    .await?;
                match opt_str(args, "format").unwrap_or("json") {
                    "json" => Ok(diff),
                    "text" => Ok(json!({
                        "format": "text",
                        "diff": format_diff_text(&diff)
                    })),
                    "compact" => Ok(format_diff_compact(&diff)),
                    format => Err(anyhow!(
                        "Bilinmeyen Bitbucket diff formatı '{format}'; json, text veya compact kullanın"
                    )),
                }
            }
            "bitbucket_builds" => {
                let commit = req_str(args, "commit")?;
                let all = match args.get("all") {
                    None => false,
                    Some(value) => value.as_bool().context("Parametre 'all' boolean olmalı")?,
                };
                if all {
                    self.build_status_all(commit).await
                } else {
                    self.build_status(commit).await
                }
            }
            "bitbucket_create_pr" => {
                let mut reviewers = opt_string_array(args, "reviewers")?;
                if reviewers.is_empty() {
                    if let Ok(value) = std::env::var("BITBUCKET_DEFAULT_REVIEWERS") {
                        reviewers = parse_reviewer_list(&value)?;
                    }
                }
                self.create_pr(&CreatePullRequest {
                    project: req_str(args, "project")?,
                    repo: req_str(args, "repo")?,
                    from_ref: req_str(args, "from_ref")?,
                    to_ref: req_str(args, "to_ref")?,
                    title: req_str(args, "title")?,
                    description: opt_str(args, "description").unwrap_or(""),
                    reviewers: &reviewers,
                    draft: match args.get("draft") {
                        None => false,
                        Some(value) => value
                            .as_bool()
                            .ok_or_else(|| anyhow!("Parametre 'draft' boolean olmalı"))?,
                    },
                    dry_run: args
                        .get("dry_run")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                })
                .await
            }
            "bitbucket_merge_status" => {
                let object = args
                    .as_object()
                    .context("Merge durum parametreleri JSON nesnesi olmalı")?;
                anyhow::ensure!(
                    object
                        .keys()
                        .all(|key| matches!(key.as_str(), "project" | "repo" | "pr")),
                    "Merge durum sorgusu yalnız project, repo ve pr kabul eder"
                );
                let project = req_str(args, "project")?;
                let repo = req_str(args, "repo")?;
                let pr_id = args.get("pr").and_then(Value::as_u64).ok_or_else(|| {
                    anyhow!("Eksik veya geçersiz parametre: 'pr' (integer bekleniyor)")
                })?;
                self.merge_status(project, repo, pr_id).await
            }
            "bitbucket_view_pr" | "bitbucket_pr_comments" => {
                let project = req_str(args, "project")?;
                let repo = req_str(args, "repo")?;
                let pr_id = args.get("pr").and_then(Value::as_u64).ok_or_else(|| {
                    anyhow!("Eksik veya geçersiz parametre: 'pr' (integer bekleniyor)")
                })?;
                if tool_name == "bitbucket_view_pr" {
                    self.view_pr(project, repo, pr_id).await
                } else {
                    let complete = match args.get("complete") {
                        None => false,
                        Some(value) => value
                            .as_bool()
                            .context("Parametre 'complete' boolean olmalı")?,
                    };
                    if complete {
                        self.complete_pr_comments(project, repo, pr_id).await
                    } else {
                        self.pr_comments(project, repo, pr_id).await
                    }
                }
            }
            "bitbucket_comment_pr" => {
                let pr_id = args.get("pr").and_then(Value::as_u64).ok_or_else(|| {
                    anyhow!("Eksik veya geçersiz parametre: 'pr' (integer bekleniyor)")
                })?;
                let line = args
                    .get("line")
                    .and_then(Value::as_u64)
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| anyhow!("line 32-bit pozitif bir tam sayı olmalı"))?;
                let comment = PullRequestComment {
                    project: req_str(args, "project")?,
                    repo: req_str(args, "repo")?,
                    pr_id,
                    text: req_str(args, "text")?,
                    path: opt_str(args, "path"),
                    line,
                    line_type: opt_str(args, "line_type"),
                    file_type: opt_str(args, "file_type"),
                    diff_type: opt_str(args, "diff_type"),
                    source_path: opt_str(args, "source_path"),
                    severity: opt_str(args, "severity"),
                    parent_id: args.get("parent_id").and_then(Value::as_u64),
                    from_hash: opt_str(args, "from_hash"),
                    to_hash: opt_str(args, "to_hash"),
                    dry_run: args
                        .get("dry_run")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                };
                self.add_pr_comment(&comment).await
            }
            "bitbucket_delete_pr_comment" => {
                let pr_id = args.get("pr").and_then(Value::as_u64).ok_or_else(|| {
                    anyhow!("Eksik veya geçersiz parametre: 'pr' (integer bekleniyor)")
                })?;
                let comment_id = args
                    .get("comment_id")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| anyhow!("comment_id pozitif bir tam sayı olmalı"))?;
                self.delete_pr_comment(
                    req_str(args, "project")?,
                    req_str(args, "repo")?,
                    pr_id,
                    comment_id,
                    args.get("version").and_then(Value::as_u64),
                    args.get("dry_run")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                )
                .await
            }
            "bitbucket_review_status" => {
                let pr_id = args.get("pr").and_then(Value::as_u64).ok_or_else(|| {
                    anyhow!("Eksik veya geçersiz parametre: 'pr' (integer bekleniyor)")
                })?;
                self.set_pr_status(
                    req_str(args, "project")?,
                    req_str(args, "repo")?,
                    pr_id,
                    req_str(args, "user_slug")?,
                    req_str(args, "status")?,
                    args.get("dry_run")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                )
                .await
            }
            "bitbucket_approve_pr" | "bitbucket_decline_pr" => {
                let pr_id = args.get("pr").and_then(Value::as_u64).ok_or_else(|| {
                    anyhow!("Eksik veya geçersiz parametre: 'pr' (integer bekleniyor)")
                })?;
                let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
                if tool_name == "bitbucket_approve_pr" {
                    self.approve_pr(&ApprovePullRequest {
                        project: req_str(args, "project")?,
                        repo: req_str(args, "repo")?,
                        pr_id,
                        user_slug: opt_str(args, "user_slug"),
                        force: flag("force"),
                        dry_run: flag("dry_run"),
                        exact: None,
                    })
                    .await
                } else {
                    self.decline_pr(&DeclinePullRequest {
                        project: req_str(args, "project")?,
                        repo: req_str(args, "repo")?,
                        pr_id,
                        version: args.get("version").and_then(Value::as_u64),
                        comment: opt_str(args, "comment"),
                        dry_run: flag("dry_run"),
                    })
                    .await
                }
            }
            _ => Err(anyhow!("Bilinmeyen Bitbucket aracı: {tool_name}")),
        }
    }
}

/// Onay öncesi kontrolleri değerlendirir. `fail` olan kontrol varsa `ok` false olur;
/// `warn` olanlar onayı engellemez.
fn reviewer_matches(user: &Value, slug: &str) -> bool {
    user["slug"]
        .as_str()
        .or_else(|| user["name"].as_str())
        .is_some_and(|s| s.eq_ignore_ascii_case(slug))
}

fn reviewed_commit<'a>(pr: &'a Value, slug: &str) -> Option<&'a str> {
    pr["reviewers"]
        .as_array()?
        .iter()
        .find(|r| reviewer_matches(&r["user"], slug))?["lastReviewedCommit"]
        .as_str()
}

fn exact_report(
    input: &ApprovePullRequest<'_>,
    exact: &ExactApproval<'_>,
    actor: &str,
    validation: Value,
) -> Value {
    json!({"exact_contract":1,"project":input.project,"repo":input.repo,"pr":input.pr_id,
        "user_slug":actor,"source_commit":exact.source,"target_commit":exact.target,"from":exact.from,"to":exact.to,
        "mode":if exact.manual{"manual"}else{"automatic"},"validation":validation,
        "eligible":false,"approved":false,"dispatched":false,"dry_run":input.dry_run,"revision_verified":false,
        "message":"Exact approval preflight denied; no approval sent"})
}

/// This helper is called only in pre-dispatch control flow, never after
/// invoking set_pr_status. It proves no participant PUT was attempted.
fn reject_before_dispatch(mut report: Value, check: &str, detail: String) -> Value {
    report["eligible"] = json!(false);
    report["approved"] = json!(false);
    report["revision_verified"] = json!(false);
    report["validation"]["ok"] = json!(false);
    report["validation"]["already_approved"] = json!(false);
    if let Some(checks) = report["validation"]["checks"].as_array_mut() {
        checks.push(json!({"name":check,"status":"fail","detail":detail}));
    }
    report["message"] = json!(format!("{check}: {detail}; no approval sent"));
    report
}

fn exact_read_denied(
    input: &ApprovePullRequest<'_>,
    exact: &ExactApproval<'_>,
    actor: &str,
    check: &str,
    detail: String,
) -> Value {
    reject_before_dispatch(
        exact_report(
            input,
            exact,
            actor,
            json!({"ok":false,"already_approved":false,"checks":[]}),
        ),
        check,
        detail,
    )
}

fn automatic_approval_checks(validation: &Value, merge: &Value, builds: &Value) -> bool {
    validation["ok"] == true
        && merge["conflicted"] == false
        && merge["_radar_cache"]["status"] != "stale"
        && builds["exact_complete"] == true
        && builds["_radar_cache"]["status"] != "stale"
        && builds["values"].as_array().is_some_and(|rows| {
            !rows.is_empty() && rows.iter().all(|row| row["state"] == "SUCCESSFUL")
        })
}

fn exact_auto_validation(pr: &Value, merge: &Value, builds: &Value, actor: &str) -> Value {
    let mut validation = evaluate_approval(pr, merge, builds, actor);
    if builds["exact_complete"] == true && builds["values"].as_array().is_some_and(Vec::is_empty) {
        validation["ok"] = json!(false);
        if let Some(checks) = validation["checks"].as_array_mut() {
            checks.push(json!({"name":"builds_required","status":"fail","detail":"Automatic approval requires at least one successful build"}));
        }
    }
    validation
}

/// Current API reports the explicit status; older Data Center responses
/// sometimes report only the boolean approved flag. For an explicitly
/// requested manual review (never automatic), an absent status + a boolean
/// is sufficient to decide whether a *verified assigned reviewer* is already
/// approved. Do not reinterpret malformed, unknown or contradictory status.
fn exact_reviewer_approved(reviewer: &Value, manual: bool) -> Option<bool> {
    let status = reviewer.get("status");
    let approved = reviewer.get("approved");
    match status {
        Some(Value::String(s))
            if matches!(s.as_str(), "APPROVED" | "UNAPPROVED" | "NEEDS_WORK") =>
        {
            let value = s == "APPROVED";
            if approved.is_some_and(|a| a.as_bool() != Some(value)) {
                None
            } else {
                Some(value)
            }
        }
        None if manual => approved.and_then(Value::as_bool),
        _ => None,
    }
}

fn review_is_approved(pr: &Value, slug: &str, manual: bool) -> bool {
    pr["reviewers"].as_array().into_iter().flatten().any(|r| {
        reviewer_matches(&r["user"], slug) && exact_reviewer_approved(r, manual) == Some(true)
    })
}

fn exact_approval_identity(
    pr: &Value,
    input: &ApprovePullRequest<'_>,
    exact: &ExactApproval<'_>,
    slug: &str,
) -> std::result::Result<(), (&'static str, &'static str)> {
    let full = |s: &str| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit());
    let author = &pr["author"]["user"];
    let matches =
        |v: &Value, wanted: &str| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(wanted));
    let reviewers = pr["reviewers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| {
            // Both fields are aliases used by the broad approval view. Count
            // every matching row before requiring a unique canonical identity.
            matches(&r["user"]["slug"], slug) || matches(&r["user"]["name"], slug)
        })
        .collect::<Vec<_>>();
    if !full(exact.source) || !full(exact.target) || exact.from.is_empty() || exact.to.is_empty() {
        return Err((
            "identity",
            "Tam kaynak/hedef commit ve branch kimliği gerekli.",
        ));
    }
    if pr["_radar_cache"]["status"] == "stale" {
        return Err((
            "identity",
            "Güncel PR bilgisi alınamadı; önbellek eski. PR'ı yenileyin.",
        ));
    }
    if pr["id"].as_u64() != Some(input.pr_id)
        || !matches(&pr["toRef"]["repository"]["project"]["key"], input.project)
        || !matches(&pr["toRef"]["repository"]["slug"], input.repo)
    {
        return Err((
            "identity",
            "PR numarası, proje veya repo eşleşmiyor; PR'ı yenileyin.",
        ));
    }
    if pr["state"] != "OPEN" {
        return Err(("state", "PR açık değil; yalnız açık PR onaylanabilir."));
    }
    if pr["draft"] == true {
        return Err((
            "draft",
            "PR henüz Bitbucket taslağı; review yorumu taslağıyla ilgisi yok.",
        ));
    }
    if pr["fromRef"]["latestCommit"] != exact.source || pr["fromRef"]["displayId"] != exact.from {
        return Err((
            "source",
            "Kaynak commit veya branch değişti; PR'ı yenileyin.",
        ));
    }
    if pr["toRef"]["latestCommit"] != exact.target || pr["toRef"]["displayId"] != exact.to {
        return Err((
            "target",
            "Hedef commit veya branch değişti; PR'ı yenileyin.",
        ));
    }
    if author["slug"]
        .as_str()
        .or_else(|| author["name"].as_str())
        .is_none_or(|s| s.is_empty())
    {
        return Err((
            "author",
            "PR yazarı doğrulanamadı; PR'ı Bitbucket'ta kontrol edin.",
        ));
    }
    if reviewer_matches(author, slug)
        || author["name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(slug))
    {
        return Err(("author", "Kendi PR'ınızı onaylayamazsınız."));
    }
    if reviewers.len() != 1 || !reviewer_matches(&reviewers[0]["user"], slug) {
        return Err(("reviewer", "Doğrulanmış hesap PR'da tekil atanmış reviewer olarak bulunamadı; reviewer listesini ve Ayarlar'daki Bitbucket kullanıcı adını kontrol edin."));
    }
    if exact_reviewer_approved(reviewers[0], exact.manual).is_none() {
        return Err((
            "reviewer_status",
            "Reviewer durumu eksik, bilinmiyor veya çelişkili; PR'ı Bitbucket'ta kontrol edin.",
        ));
    }
    Ok(())
}

pub fn evaluate_approval(pr: &Value, merge: &Value, builds: &Value, user_slug: &str) -> Value {
    let mut checks = Vec::new();
    let mut check = |name: &str, status: &str, detail: String| {
        checks.push(json!({ "name": name, "status": status, "detail": detail }));
    };
    let same_user = |user: &Value| {
        [&user["slug"], &user["name"]]
            .iter()
            .filter_map(|v| v.as_str())
            .any(|v| v.eq_ignore_ascii_case(user_slug))
    };

    let state = pr["state"].as_str().unwrap_or("UNKNOWN");
    if state == "OPEN" {
        check("state", "pass", "PR açık".into());
    } else {
        check("state", "fail", format!("PR durumu OPEN değil: {state}"));
    }
    if pr["draft"].as_bool() == Some(true) {
        check("draft", "fail", "PR taslak (draft) durumunda".into());
    }
    if same_user(&pr["author"]["user"]) {
        check("author", "fail", "Kendi PR'ınızı onaylayamazsınız".into());
    } else {
        check(
            "author",
            "pass",
            format!(
                "Yazar: {}",
                pr["author"]["user"]["displayName"]
                    .as_str()
                    .or_else(|| pr["author"]["user"]["name"].as_str())
                    .unwrap_or("-")
            ),
        );
    }
    let reviewers = pr["reviewers"].as_array().cloned().unwrap_or_default();
    let me = reviewers.iter().find(|r| same_user(&r["user"]));
    let already_approved = me.is_some_and(|r| r["status"] == "APPROVED" || r["approved"] == true);
    if me.is_none() {
        check(
            "reviewer",
            "warn",
            format!("{user_slug} PR'da reviewer değil; onay katılımcı olarak eklenir"),
        );
    }

    if let Some(err) = merge["_error"].as_str() {
        check("merge", "fail", format!("Merge kontrolü okunamadı: {err}"));
    } else if merge["conflicted"].as_bool() == Some(true) {
        check(
            "merge",
            "fail",
            "Hedef branch ile merge conflict var".into(),
        );
    } else if !merge.is_null() {
        check("merge", "pass", "Conflict yok".into());
    }

    if let Some(err) = builds["_error"].as_str() {
        check("builds", "fail", format!("Build durumu okunamadı: {err}"));
    } else {
        let values = builds["values"].as_array().cloned().unwrap_or_default();
        let named = |wanted: &str| -> Vec<String> {
            values
                .iter()
                .filter(|b| b["state"] == wanted)
                .map(|b| {
                    b["name"]
                        .as_str()
                        .or_else(|| b["key"].as_str())
                        .unwrap_or("build")
                        .to_string()
                })
                .collect()
        };
        let failed = named("FAILED");
        let running = named("INPROGRESS");
        if !failed.is_empty() {
            check(
                "builds",
                "fail",
                format!("Başarısız build: {}", failed.join(", ")),
            );
        } else if !running.is_empty() {
            check(
                "builds",
                "fail",
                format!("Devam eden build: {}", running.join(", ")),
            );
        } else if values.is_empty() {
            check("builds", "warn", "Son commit için build durumu yok".into());
        } else {
            check("builds", "pass", format!("{} build başarılı", values.len()));
        }
    }

    let open_tasks = pr["properties"]["openTaskCount"].as_u64().unwrap_or(0);
    if open_tasks > 0 {
        check("tasks", "warn", format!("{open_tasks} açık görev var"));
    }

    let ok = !checks.iter().any(|c| c["status"] == "fail");
    json!({
        "ok": ok,
        "already_approved": already_approved,
        "title": pr["title"],
        "from": pr["fromRef"]["displayId"],
        "to": pr["toRef"]["displayId"],
        "checks": checks,
    })
}

pub fn parse_reviewer_list(value: &str) -> Result<Vec<String>> {
    let reviewers: Vec<_> = value
        .split(',')
        .map(str::trim)
        .filter(|reviewer| !reviewer.is_empty())
        .map(str::to_string)
        .collect();
    if let Some(invalid) = reviewers.iter().find(|reviewer| !valid_reviewer(reviewer)) {
        anyhow::bail!("Geçersiz reviewer kullanıcı adı: {invalid}");
    }
    Ok(reviewers)
}

pub(crate) fn jira_keys(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_uppercase() || (i > 0 && bytes[i - 1].is_ascii_alphanumeric()) {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < bytes.len() && (bytes[i].is_ascii_uppercase() || bytes[i].is_ascii_digit()) {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'-' {
            continue;
        }
        i += 1;
        let digits = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i > digits && (i == bytes.len() || !bytes[i].is_ascii_alphanumeric()) {
            let key = &text[start..i];
            if !keys.iter().any(|existing| existing == key) {
                keys.push(key.to_string());
            }
        }
    }
    keys
}

fn valid_reviewer(reviewer: &str) -> bool {
    !reviewer.is_empty()
        && reviewer
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// Formats Bitbucket DC `/diff` JSON response into a compact unified diff view for CLI output.
pub fn format_diff_text(diff_json: &Value) -> String {
    let Some(diffs) = diff_json["diffs"].as_array() else {
        return String::from("(Diff içeriği bulunamadı)");
    };

    let mut out = String::new();
    for file_diff in diffs {
        let dst = file_diff["destination"]["toString"]
            .as_str()
            .or_else(|| file_diff["source"]["toString"].as_str())
            .unwrap_or("unknown");
        out.push_str(&format!("=== {dst} ===\n"));

        if let Some(hunks) = file_diff["hunks"].as_array() {
            for hunk in hunks {
                let src_line = hunk["sourceLine"].as_u64().unwrap_or(0);
                let src_span = hunk["sourceSpan"].as_u64().unwrap_or(0);
                let dst_line = hunk["destinationLine"].as_u64().unwrap_or(0);
                let dst_span = hunk["destinationSpan"].as_u64().unwrap_or(0);
                out.push_str(&format!(
                    "@@ -{src_line},{src_span} +{dst_line},{dst_span} @@\n"
                ));

                if let Some(segments) = hunk["segments"].as_array() {
                    for seg in segments {
                        let prefix = match seg["type"].as_str().unwrap_or("CONTEXT") {
                            "ADDED" => "+",
                            "REMOVED" => "-",
                            _ => " ",
                        };
                        if let Some(lines) = seg["lines"].as_array() {
                            for line in lines {
                                let text = line["line"].as_str().unwrap_or("");
                                out.push_str(&format!("{prefix}{text}\n"));
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn format_diff_compact(diff_json: &Value) -> Value {
    let Some(diffs) = diff_json["diffs"].as_array() else {
        return json!({ "files": [], "truncated": false });
    };
    let files: Vec<_> = diffs
        .iter()
        .map(|file_diff| {
            let source = file_diff["source"]["toString"].as_str();
            let destination = file_diff["destination"]["toString"].as_str();
            let mut lines = Vec::new();
            if let Some(hunks) = file_diff["hunks"].as_array() {
                for hunk in hunks {
                    lines.push(format!(
                        "@@ -{},{} +{},{} @@",
                        hunk["sourceLine"].as_u64().unwrap_or(0),
                        hunk["sourceSpan"].as_u64().unwrap_or(0),
                        hunk["destinationLine"].as_u64().unwrap_or(0),
                        hunk["destinationSpan"].as_u64().unwrap_or(0)
                    ));
                    if let Some(segments) = hunk["segments"].as_array() {
                        for segment in segments {
                            let segment_type = segment["type"].as_str().unwrap_or("CONTEXT");
                            let (tag, number_key) = match segment_type {
                                "ADDED" => ("A", "destination"),
                                "REMOVED" => ("R", "source"),
                                _ => ("C", "destination"),
                            };
                            if let Some(segment_lines) = segment["lines"].as_array() {
                                for line in segment_lines {
                                    let line_number = line[number_key].as_u64().unwrap_or(0);
                                    lines.push(format!(
                                        "{tag} {line_number:>5} | {}",
                                        line["line"].as_str().unwrap_or("")
                                    ));
                                }
                            }
                            if segment["truncated"].as_bool() == Some(true) {
                                lines.push(String::from("… (segment truncated by Bitbucket)"));
                            }
                        }
                    }
                }
            }
            let path = destination.or(source).unwrap_or("unknown");
            let status = match (source, destination) {
                (None, Some(_)) => "ADDED",
                (Some(_), None) => "DELETED",
                (Some(source), Some(destination)) if source != destination => "MOVED",
                _ => "MODIFIED",
            };
            json!({
                "path": path,
                "source_path": source.filter(|source| Some(*source) != destination),
                "status": status,
                "binary": file_diff["binary"].as_bool().unwrap_or(false),
                "truncated": file_diff["truncated"].as_bool().unwrap_or(false),
                "lines": lines
            })
        })
        .collect();
    json!({
        "from_hash": diff_json["fromHash"],
        "to_hash": diff_json["toHash"],
        "truncated": diff_json["truncated"].as_bool().unwrap_or(false),
        "files": files
    })
}

#[cfg(test)]
mod tests {
    use super::{format_diff_compact, format_diff_text, jira_keys, parse_reviewer_list};
    use serde_json::json;

    #[test]
    fn formats_bitbucket_diff_hunks() {
        let diff = json!({
            "diffs": [{
                "destination": { "toString": "src/pay.rs" },
                "hunks": [{
                    "sourceLine": 10,
                    "sourceSpan": 2,
                    "destinationLine": 10,
                    "destinationSpan": 2,
                    "segments": [
                        { "type": "REMOVED", "lines": [{ "line": "let x = 1;" }] },
                        { "type": "ADDED", "lines": [{ "line": "let x = 2;" }] }
                    ]
                }]
            }]
        });
        let text = format_diff_text(&diff);
        assert!(text.contains("=== src/pay.rs ==="));
        assert!(text.contains("@@ -10,2 +10,2 @@"));
        assert!(text.contains("-let x = 1;"));
        assert!(text.contains("+let x = 2;"));
    }

    #[test]
    fn reviewer_lists_are_trimmed_and_validated() {
        assert_eq!(
            parse_reviewer_list(" alice, bob.smith, ").unwrap(),
            ["alice", "bob.smith"]
        );
        assert!(parse_reviewer_list("valid,not valid").is_err());
    }

    #[test]
    fn jira_keys_are_deduplicated_and_require_complete_boundaries() {
        assert_eq!(
            jira_keys("feature/PR2-123 fix PROJ-1; PROJ-1 lower-44 AB-12x"),
            ["PR2-123", "PROJ-1"]
        );
    }

    #[test]
    fn compact_diff_preserves_anchor_ready_lines_and_file_status() {
        let diff = json!({
            "fromHash": "abc",
            "toHash": "def",
            "diffs": [{
                "source": { "toString": "src/old.rs" },
                "destination": { "toString": "src/new.rs" },
                "hunks": [{
                    "sourceLine": 3,
                    "sourceSpan": 1,
                    "destinationLine": 3,
                    "destinationSpan": 1,
                    "segments": [
                        { "type": "REMOVED", "lines": [{ "source": 3, "line": "old" }] },
                        { "type": "ADDED", "lines": [{ "destination": 3, "line": "new" }] }
                    ]
                }]
            }]
        });
        let compact = format_diff_compact(&diff);
        assert_eq!(compact["from_hash"], "abc");
        assert_eq!(compact["files"][0]["status"], "MOVED");
        assert_eq!(compact["files"][0]["source_path"], "src/old.rs");
        assert_eq!(compact["files"][0]["lines"][1], "R     3 | old");
        assert_eq!(compact["files"][0]["lines"][2], "A     3 | new");
    }
}
