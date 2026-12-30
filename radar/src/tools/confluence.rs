use crate::client::{normalize_api_base, RadarHttp};
use crate::config::ServiceEndpoint;
use crate::tools::{opt_str, opt_u32, path_segment, req_str, McpToolSpec, ServiceTool};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use zeroize::Zeroizing;

pub struct ConfluenceClient<'a> {
    http: &'a RadarHttp,
    api_root: String,
    api_base: String,
    token: Zeroizing<String>,
}

impl<'a> ConfluenceClient<'a> {
    pub fn new(http: &'a RadarHttp, cfg: &ServiceEndpoint) -> Result<Self> {
        let base_url = cfg.base_url("Confluence")?;
        let api_root = normalize_api_base(&base_url, "/rest/api");
        let api_base = normalize_api_base(&base_url, "/rest/api/content");
        let token = cfg.resolved_token()?;
        Ok(Self {
            http,
            api_root,
            api_base,
            token,
        })
    }

    /// Include the instance identity in preview fingerprints, never the token.
    pub(crate) fn endpoint_identity(&self) -> &str {
        &self.api_base
    }

    pub async fn search_cql(&self, cql: &str, limit: u32) -> Result<Value> {
        let endpoint = format!("{}/search", self.api_base);
        let req = self.http.get(&endpoint).bearer_auth(&*self.token).query(&[
            ("cql", cql),
            ("limit", &limit.to_string()),
            ("expand", "space,version"),
        ]);
        self.http.send_json(req, "Confluence").await
    }

    pub async fn read_page(&self, page_id: &str) -> Result<Value> {
        self.read_page_with_storage(page_id, true).await
    }

    pub async fn read_page_with_storage(
        &self,
        page_id: &str,
        include_storage: bool,
    ) -> Result<Value> {
        let endpoint = format!("{}/{}", self.api_base, path_segment(page_id.trim()));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("expand", "body.storage,space,version")]);
        let mut data = self.http.send_json(req, "Confluence").await?;

        if let Some(storage) = data["body"]["storage"]["value"].as_str() {
            let markdown = xhtml_to_markdown(storage);
            data["body_markdown"] = Value::String(markdown);
        }
        if !include_storage {
            if let Some(storage) = data
                .get_mut("body")
                .and_then(|body| body.get_mut("storage"))
                .and_then(|storage| storage.as_object_mut())
            {
                storage.remove("value");
            }
        }
        Ok(data)
    }

    /// Ayna için tam sayfa: storage gövdesi, sürüm, space ve üst sayfa zinciri.
    pub async fn fetch_page_full(&self, page_id: &str) -> Result<Value> {
        let endpoint = format!("{}/{}", self.api_base, path_segment(page_id.trim()));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("expand", "body.storage,version,space,ancestors")]);
        self.http.send_json(req, "Confluence").await
    }

    /// Doğrudan alt sayfaların tamamı (sayfalı), gövdeleriyle birlikte.
    pub async fn all_child_pages(&self, page_id: &str) -> Result<Vec<Value>> {
        let endpoint = format!(
            "{}/{}/child/page",
            self.api_base,
            path_segment(page_id.trim())
        );
        let limit = 50u32;
        let mut start = 0u32;
        let mut all = Vec::new();
        loop {
            let req = self.http.get(&endpoint).bearer_auth(&*self.token).query(&[
                ("expand", "body.storage,version,space,ancestors"),
                ("limit", &limit.to_string()),
                ("start", &start.to_string()),
            ]);
            let data = self.http.send_json(req, "Confluence").await?;
            let results = data["results"].as_array().cloned().unwrap_or_default();
            let count = results.len() as u32;
            all.extend(results);
            if count < limit {
                break;
            }
            start += count;
        }
        Ok(all)
    }

    pub async fn page_version(&self, page_id: &str) -> Result<u64> {
        let endpoint = format!("{}/{}", self.api_base, path_segment(page_id.trim()));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("expand", "version")]);
        let data = self.http.send_json(req, "Confluence").await?;
        data["version"]["number"]
            .as_u64()
            .ok_or_else(|| anyhow!("Confluence sayfa versiyonu okunamadı ({page_id})"))
    }

    /// Uzak sürüm beklenenden farklıysa yazmadan durur (`expected` verilmişse).
    pub async fn update_page_checked(
        &self,
        page_id: &str,
        title: &str,
        storage: &str,
        expected_version: Option<u64>,
    ) -> Result<Value> {
        let endpoint = format!("{}/{}", self.api_base, path_segment(page_id.trim()));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&[("expand", "version,space")]);
        let current = self.http.send_json(req, "Confluence").await?;
        let remote = current["version"]["number"]
            .as_u64()
            .ok_or_else(|| anyhow!("Confluence sayfa versiyonu okunamadı ({page_id})"))?;
        if let Some(expected) = expected_version {
            if remote != expected {
                return Err(anyhow!(
                    "Sürüm çakışması: aynada v{expected}, Confluence'ta v{remote}. Önce değişikliklerinizi saklayıp `radar confluence pull --overwrite-dirty` ile yeni sürümü alın, ya da bilerek ezmek için --force kullanın."
                ));
            }
        }
        let space_key = current["space"]["key"]
            .as_str()
            .ok_or_else(|| anyhow!("Confluence space anahtarı okunamadı ({page_id})"))?;
        let body = json!({
            "id": page_id,
            "type": "page",
            "title": title,
            "space": { "key": space_key },
            "body": { "storage": { "value": storage, "representation": "storage" } },
            "version": { "number": remote + 1 }
        });
        self.http
            .send_json(
                self.http
                    .put(&endpoint)
                    .bearer_auth(&*self.token)
                    .json(&body),
                "Confluence",
            )
            .await
    }

    pub async fn list_spaces(&self, limit: u32) -> Result<Value> {
        let endpoint = format!("{}/space", self.api_root);
        self.http
            .send_json(
                self.http
                    .get(&endpoint)
                    .bearer_auth(&*self.token)
                    .query(&[("limit", limit.clamp(1, 100).to_string())]),
                "Confluence",
            )
            .await
    }

    pub async fn get_space(&self, key: &str) -> Result<Value> {
        let endpoint = format!("{}/space/{}", self.api_root, path_segment(key));
        self.http
            .send_json(
                self.http.get(&endpoint).bearer_auth(&*self.token),
                "Confluence",
            )
            .await
    }

    pub async fn create_page(
        &self,
        space_key: &str,
        title: &str,
        storage: &str,
        parent_id: Option<&str>,
    ) -> Result<Value> {
        let mut body = json!({
            "type": "page",
            "title": title,
            "space": { "key": space_key },
            "body": { "storage": { "value": storage, "representation": "storage" } }
        });
        if let Some(parent_id) = parent_id {
            body["ancestors"] = json!([{ "id": parent_id }]);
        }
        let endpoint = self.api_base.clone();
        self.http
            .send_json(
                self.http
                    .post(&endpoint)
                    .bearer_auth(&*self.token)
                    .json(&body),
                "Confluence",
            )
            .await
    }

    pub async fn update_page(
        &self,
        page_id: &str,
        title: Option<&str>,
        storage: &str,
    ) -> Result<Value> {
        let mut current = self.read_page(page_id).await?;
        let version = current["version"]["number"]
            .as_u64()
            .ok_or_else(|| anyhow!("Confluence sayfa versiyonu okunamadı ({page_id})"))?;
        let current_title = current["title"]
            .as_str()
            .ok_or_else(|| anyhow!("Confluence sayfa başlığı okunamadı ({page_id})"))?;
        let space_key = current["space"]["key"]
            .as_str()
            .ok_or_else(|| anyhow!("Confluence space anahtarı okunamadı ({page_id})"))?;
        let endpoint = format!("{}/{}", self.api_base, path_segment(page_id));
        let body = json!({
            "id": page_id,
            "type": "page",
            "title": title.unwrap_or(current_title),
            "space": { "key": space_key },
            "body": { "storage": { "value": storage, "representation": "storage" } },
            "version": { "number": version + 1 }
        });
        let updated = self
            .http
            .send_json(
                self.http
                    .put(&endpoint)
                    .bearer_auth(&*self.token)
                    .json(&body),
                "Confluence",
            )
            .await?;
        if let (Some(current), Some(updated)) = (current.as_object_mut(), updated.as_object()) {
            for (key, value) in updated {
                current.insert(key.clone(), value.clone());
            }
        }
        current["body"]["storage"]["value"] = Value::String(storage.to_string());
        current["body_markdown"] = Value::String(xhtml_to_markdown(storage));
        Ok(current)
    }
}

#[async_trait]
impl<'a> ServiceTool for ConfluenceClient<'a> {
    fn tool_specs() -> Vec<McpToolSpec> {
        vec![
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "confluence_search",
                description: "Confluence Data Center üzerinde CQL sorgusu ile sayfa ve doküman arar.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "cql": { "type": "string", "description": "Confluence Query Language (örn. text ~ \"payment\" AND space = \"ARCH\")" },
                        "limit": { "type": "integer", "description": "Maksimum sonuç sayısı (varsayılan: 10)", "default": 10 }
                    },
                    "required": ["cql"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "confluence_read",
                description: "Confluence sayfa içeriğini ID ile okur ve XHTML storage formatını okunabilir Markdown'a dönüştürür.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "page_id": { "type": "string", "description": "Confluence sayfa ID değeri" },
                        "include_storage": { "type": "boolean", "default": true }
                    },
                    "required": ["page_id"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "confluence_spaces",
                description: "Confluence space listesini getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "default": 25 }
                    }
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "confluence_space",
                description: "Confluence space ayrıntılarını anahtarla getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "key": { "type": "string" } },
                    "required": ["key"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "confluence_create_page",
                description: "Confluence storage formatında sayfa oluşturur.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "space_key": { "type": "string" },
                        "title": { "type": "string" },
                        "storage": { "type": "string" },
                        "parent_id": { "type": "string" }
                    },
                    "required": ["space_key", "title", "storage"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "confluence_update_page",
                description: "Mevcut Confluence sayfasını yeni bir versiyonla günceller.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "page_id": { "type": "string" },
                        "title": { "type": "string" },
                        "storage": { "type": "string" }
                    },
                    "required": ["page_id", "storage"]
                }),
            },
        ]
    }

    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value> {
        match tool_name {
            "confluence_search" => {
                let cql = req_str(args, "cql")?;
                let limit = opt_u32(args, "limit", 10);
                self.search_cql(cql, limit).await
            }
            "confluence_read" => {
                let include_storage = args
                    .get("include_storage")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                self.read_page_with_storage(req_str(args, "page_id")?, include_storage)
                    .await
            }
            "confluence_spaces" => self.list_spaces(opt_u32(args, "limit", 25)).await,
            "confluence_space" => self.get_space(req_str(args, "key")?).await,
            "confluence_create_page" => {
                self.create_page(
                    req_str(args, "space_key")?,
                    req_str(args, "title")?,
                    req_str(args, "storage")?,
                    opt_str(args, "parent_id"),
                )
                .await
            }
            "confluence_update_page" => {
                self.update_page(
                    req_str(args, "page_id")?,
                    opt_str(args, "title"),
                    req_str(args, "storage")?,
                )
                .await
            }
            _ => Err(anyhow!("Bilinmeyen Confluence aracı: {tool_name}")),
        }
    }
}

/// Converts Confluence XHTML storage format (including `<ac:structured-macro>` blocks)
/// into clean, lightweight Markdown without external HTML parser dependencies.
pub fn xhtml_to_markdown(xhtml: &str) -> String {
    let mut out = String::with_capacity(xhtml.len());
    let mut rest = xhtml;
    let mut link_href: Option<String> = None;
    let mut in_pre = false;
    let mut in_ac_link = false;

    while !rest.is_empty() {
        if let Some(after_cdata_start) = rest.strip_prefix("<![CDATA[").filter(|_| !in_ac_link) {
            if let Some(end_idx) = after_cdata_start.find("]]>") {
                let block = &after_cdata_start[..end_idx];
                if !out.ends_with('\n') && !out.is_empty() {
                    out.push('\n');
                }
                out.push_str("```\n");
                out.push_str(block.trim_matches('\n'));
                out.push_str("\n```\n");
                rest = &after_cdata_start[end_idx + 3..];
                continue;
            }
        }

        if let Some(lt_idx) = rest.find('<') {
            let text_chunk = &rest[..lt_idx];
            if !text_chunk.is_empty() {
                if in_pre {
                    out.push_str(text_chunk);
                } else {
                    out.push_str(&decode_entities(text_chunk));
                }
            }
            let after_lt = &rest[lt_idx + 1..];
            let Some(gt_idx) = after_lt.find('>') else {
                out.push_str(&decode_entities(rest));
                break;
            };
            let raw_tag = after_lt[..gt_idx].trim();
            rest = &after_lt[gt_idx + 1..];

            let is_closing = raw_tag.starts_with('/');
            let tag_body = raw_tag.trim_start_matches('/').trim_end_matches('/').trim();
            let tag_name = tag_body
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();

            match tag_name.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    if !is_closing {
                        let level = tag_name[1..].parse::<usize>().unwrap_or(1);
                        ensure_blank_line(&mut out);
                        out.push_str(&"#".repeat(level));
                        out.push(' ');
                    } else {
                        out.push_str("\n\n");
                    }
                }
                "p" | "div" | "blockquote" => {
                    if !is_closing {
                        if tag_name == "blockquote" {
                            ensure_newline(&mut out);
                            out.push_str("> ");
                        }
                    } else {
                        out.push_str("\n\n");
                    }
                }
                "br" => out.push('\n'),
                "hr" => {
                    ensure_blank_line(&mut out);
                    out.push_str("---\n\n");
                }
                "li" => {
                    if !is_closing {
                        ensure_newline(&mut out);
                        out.push_str("- ");
                    } else {
                        ensure_newline(&mut out);
                    }
                }
                "ul" | "ol" | "table" => {
                    if is_closing {
                        ensure_blank_line(&mut out);
                    }
                }
                "tr" => {
                    if is_closing {
                        out.push('\n');
                    }
                }
                "th" | "td" => {
                    if !is_closing {
                        out.push_str("| ");
                    } else {
                        out.push(' ');
                    }
                }
                "strong" | "b" => out.push_str("**"),
                "em" | "i" => out.push('*'),
                "code" => {
                    if !in_pre {
                        out.push('`');
                    }
                }
                "pre" => {
                    if !is_closing {
                        in_pre = true;
                        ensure_newline(&mut out);
                        out.push_str("```\n");
                    } else {
                        in_pre = false;
                        ensure_newline(&mut out);
                        out.push_str("```\n\n");
                    }
                }
                // Confluence-internal links: keep the target so it is not lost.
                "ac:link" => in_ac_link = !is_closing,
                "ri:page" if !is_closing => {
                    if let Some(title) = extract_attr(tag_body, "ri:content-title") {
                        out.push_str(&format!("[[{}]]", decode_entities(&title)));
                    }
                }
                "ri:attachment" => {
                    if let Some(name) = extract_attr(tag_body, "ri:filename") {
                        out.push_str(&format!("[Ek: {}]", decode_entities(&name)));
                    }
                }
                "a" => {
                    if !is_closing {
                        link_href = extract_attr(tag_body, "href");
                        if link_href.is_some() {
                            out.push('[');
                        }
                    } else if let Some(href) = link_href.take() {
                        out.push_str(&format!("]({href})"));
                    }
                }
                _ => {
                    // Ignore <ac:*>, <ri:*>, <span>, <tbody>, etc.
                }
            }
        } else {
            out.push_str(&decode_entities(rest));
            break;
        }
    }

    collapse_whitespace(&out)
}

fn ensure_newline(buf: &mut String) {
    if !buf.is_empty() && !buf.ends_with('\n') {
        buf.push('\n');
    }
}

fn ensure_blank_line(buf: &mut String) {
    if buf.is_empty() {
        return;
    }
    if !buf.ends_with('\n') {
        buf.push_str("\n\n");
    } else if !buf.ends_with("\n\n") {
        buf.push('\n');
    }
}

fn extract_attr(tag_body: &str, attr_name: &str) -> Option<String> {
    let needle = format!("{attr_name}=");
    let lower = tag_body.to_ascii_lowercase();
    let idx = lower.find(&needle)?;
    let after = tag_body[idx + needle.len()..].trim_start();
    let quote = after.chars().next()?;
    if quote == '"' || quote == '\'' {
        let rest = &after[1..];
        let end = rest.find(quote)?;
        Some(rest[..end].to_string())
    } else {
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        Some(after[..end].to_string())
    }
}

fn decode_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

fn collapse_whitespace(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut has_line = false;
    let mut previous_empty = false;

    for line in input.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            if has_line && !previous_empty {
                output.push('\n');
                previous_empty = true;
            }
        } else {
            if has_line {
                output.push('\n');
            }
            output.push_str(trimmed);
            has_line = true;
            previous_empty = false;
        }
    }

    while output.ends_with('\n') {
        output.pop();
    }

    output
}

#[cfg(test)]
mod tests {
    #[test]
    fn internal_page_links_survive_markdown_conversion() {
        let md = super::xhtml_to_markdown(
            "<p><strong>Destek <ac:link><ri:page ri:space-key=\"K\" ri:content-title=\"API Docs\" /><ac:plain-text-link-body><![CDATA[etiket]]></ac:plain-text-link-body></ac:link></strong></p>",
        );
        assert!(md.contains("[[API Docs]]"), "{md}");
        assert!(!md.contains("```"), "{md}");
    }

    use super::{collapse_whitespace, xhtml_to_markdown};

    #[test]
    fn converts_confluence_storage_xhtml_to_markdown() {
        let xhtml = r#"<h1>Mimari Notlar</h1><p>Detaylar için <a href="https://jira.local/browse/PROJ-1">PROJ-1</a> ve <strong>kritik</strong> akış:</p><ul><li>Adım 1 &amp; doğrulama</li><li><code>cargo build</code></li></ul><ac:structured-macro ac:name="code"><ac:plain-text-body><![CDATA[fn main() { println!("ok"); }]]></ac:plain-text-body></ac:structured-macro>"#;
        let md = xhtml_to_markdown(xhtml);
        assert!(md.contains("# Mimari Notlar"));
        assert!(md.contains("[PROJ-1](https://jira.local/browse/PROJ-1)"));
        assert!(md.contains("**kritik**"));
        assert!(md.contains("- Adım 1 & doğrulama"));
        assert!(md.contains("`cargo build`"));
        assert!(md.contains("```\nfn main() { println!(\"ok\"); }\n```"));
    }

    #[test]
    fn collapse_whitespace_preserves_single_blank_lines_without_line_allocations() {
        assert_eq!(
            collapse_whitespace(" \n\nalpha  \n\n\nbeta\t\n\n"),
            "alpha\n\nbeta"
        );
    }
}
