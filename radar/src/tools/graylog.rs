use crate::client::{normalize_api_base, RadarHttp};
use crate::config::ServiceEndpoint;
use crate::tools::{opt_str, opt_u32, req_str, McpToolSpec, ServiceTool};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use zeroize::Zeroizing;

/// Endpoint identity for opt-in saved-report receipts. No credential, URL or
/// profile name is returned. The source is the selected configured API endpoint,
/// not a proof of the credential's account or current server access.
pub fn provenance_source_id(
    cfg: &ServiceEndpoint,
    profile: &str,
    environment: &str,
    network: &crate::config::NetworkConfig,
) -> Result<String> {
    use sha2::{Digest, Sha256};
    if environment.is_empty() || profile.is_empty() {
        anyhow::bail!("Graylog provenance requires an explicit scope");
    }
    let api_base = normalize_api_base(&cfg.base_url("Graylog")?, "/api");
    let (url, _) = crate::client::graylog_provenance_endpoint(&api_base, network)?;
    let data = serde_json::to_vec(&json!([
        "radar-graylog-source-v1",
        profile,
        environment,
        url.as_str()
    ]))?;
    Ok(format!("{:x}", Sha256::digest(data)))
}

/// Bound to the exact explicit absolute-window arguments used by TED.
pub fn provenance_window_id(
    query: &str,
    from: &str,
    to: &str,
    limit: u32,
    stream: &str,
) -> Result<String> {
    use sha2::{Digest, Sha256};
    let data = serde_json::to_vec(&json!([
        "radar-graylog-window-v1",
        query,
        from,
        to,
        limit,
        stream
    ]))?;
    Ok(format!("{:x}", Sha256::digest(data)))
}

pub struct GraylogClient<'a> {
    http: &'a RadarHttp,
    api_base: String,
    token: Zeroizing<String>,
}

impl<'a> GraylogClient<'a> {
    pub fn new(http: &'a RadarHttp, cfg: &ServiceEndpoint) -> Result<Self> {
        let base_url = cfg.base_url("Graylog")?;
        let api_base = normalize_api_base(&base_url, "/api");
        let token = cfg.resolved_token()?;
        Ok(Self {
            http,
            api_base,
            token,
        })
    }

    pub async fn search_relative(
        &self,
        query: &str,
        range_seconds: u32,
        limit: u32,
    ) -> Result<Value> {
        self.search_relative_fields(query, range_seconds, limit, None, None)
            .await
    }

    pub async fn search_relative_fields(
        &self,
        query: &str,
        range_seconds: u32,
        limit: u32,
        fields: Option<&str>,
        stream_id: Option<&str>,
    ) -> Result<Value> {
        let endpoint = format!("{}/search/universal/relative", self.api_base);
        let mut params = vec![
            ("query", query.to_string()),
            ("range", range_seconds.max(1).to_string()),
            ("limit", limit.clamp(1, 300).to_string()),
        ];
        if let Some(fields) = fields {
            params.push(("fields", fields.to_string()));
        }
        Self::add_stream_filter(&mut params, stream_id)?;
        let req = self
            .http
            .get(&endpoint)
            .basic_auth(&*self.token, Some("token"))
            .header("Accept", "application/json")
            .query(&params);
        self.http.send_json(req, "Graylog").await
    }

    pub async fn search_absolute(
        &self,
        query: &str,
        from: &str,
        to: &str,
        limit: u32,
        fields: Option<&str>,
        stream_id: Option<&str>,
    ) -> Result<Value> {
        let req = self.absolute_request(query, from, to, limit, fields, stream_id)?;
        self.http.send_json(req, "Graylog").await
    }

    pub async fn search_absolute_provenance(
        &self,
        query: &str,
        from: &str,
        to: &str,
        limit: u32,
        stream_id: &str,
    ) -> Result<Value> {
        let req = self.absolute_request(query, from, to, limit, None, Some(stream_id))?;
        self.http.send_graylog_provenance_json(req).await
    }

    fn absolute_request(
        &self,
        query: &str,
        from: &str,
        to: &str,
        limit: u32,
        fields: Option<&str>,
        stream_id: Option<&str>,
    ) -> Result<reqwest::RequestBuilder> {
        if from.trim().is_empty() || to.trim().is_empty() {
            anyhow::bail!("Graylog mutlak arama için --from ve --to birlikte verilmelidir");
        }
        let endpoint = format!("{}/search/universal/absolute", self.api_base);
        let mut params = vec![
            ("query", query.to_string()),
            ("from", from.to_string()),
            ("to", to.to_string()),
            ("limit", limit.clamp(1, 300).to_string()),
        ];
        if let Some(fields) = fields {
            params.push(("fields", fields.to_string()));
        }
        Self::add_stream_filter(&mut params, stream_id)?;
        let req = self
            .http
            .get(&endpoint)
            .basic_auth(&*self.token, Some("token"))
            .header("Accept", "application/json")
            .query(&params);
        Ok(req)
    }

    fn add_stream_filter(params: &mut Vec<(&str, String)>, stream_id: Option<&str>) -> Result<()> {
        if let Some(id) = stream_id {
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                anyhow::bail!("Graylog stream_id geçersiz");
            }
            params.push(("filter", format!("streams:{id}")));
        }
        Ok(())
    }

    pub async fn list_streams(&self, limit: u32) -> Result<Value> {
        let endpoint = format!("{}/streams", self.api_base);
        let req = self
            .http
            .get(&endpoint)
            .basic_auth(&*self.token, Some("token"))
            .header("Accept", "application/json")
            .query(&[
                ("page", "1"),
                ("per_page", &limit.clamp(1, 100).to_string()),
            ]);
        self.http.send_json(req, "Graylog").await
    }
}

#[async_trait]
impl<'a> ServiceTool for GraylogClient<'a> {
    fn tool_specs() -> Vec<McpToolSpec> {
        vec![
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "graylog_search",
                description: "Graylog üzerinde göreli zaman aralığında log araması yapar.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Graylog Lucene arama sorgusu (örn. level:ERROR AND service:payment)" },
                        "graylog_environment": { "type": "string", "description": "Graylog ortamı" },
                        "range": { "type": "integer", "description": "Geriye dönük arama aralığı (saniye, varsayılan: 900)", "default": 900 },
                        "limit": { "type": "integer", "description": "Maksimum log satırı sayısı (varsayılan: 50)", "default": 50 },
                        "from": { "type": "string", "description": "Mutlak zaman aralığı başlangıcı (Graylog timestamp)" },
                        "to": { "type": "string", "description": "Mutlak zaman aralığı sonu (Graylog timestamp)" },
                        "fields": { "type": "string", "description": "Dönen alanlar, virgülle ayrılmış" },
                        "stream_id": { "type": "string", "description": "Graylog stream ID filtresi" }
                    },
                    "required": ["query"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "graylog_streams",
                description: "Seçilen Graylog ortamındaki stream listesini getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "graylog_environment": { "type": "string" },
                        "limit": { "type": "integer", "default": 25 }
                    }
                }),
            },
        ]
    }

    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value> {
        match tool_name {
            "graylog_search" => {
                let query = req_str(args, "query")?;
                let range = opt_u32(args, "range", 900);
                let limit = opt_u32(args, "limit", 50);
                let from = opt_str(args, "from");
                let to = opt_str(args, "to");
                if from.is_some() != to.is_some() {
                    anyhow::bail!("Graylog mutlak arama için 'from' ve 'to' birlikte verilmelidir");
                }
                let fields = opt_str(args, "fields");
                if let (Some(from), Some(to)) = (from, to) {
                    self.search_absolute(query, from, to, limit, fields, opt_str(args, "stream_id"))
                        .await
                } else {
                    self.search_relative_fields(
                        query,
                        range,
                        limit,
                        fields,
                        opt_str(args, "stream_id"),
                    )
                    .await
                }
            }
            "graylog_streams" => self.list_streams(opt_u32(args, "limit", 25)).await,
            _ => Err(anyhow!("Bilinmeyen Graylog aracı: {tool_name}")),
        }
    }
}
