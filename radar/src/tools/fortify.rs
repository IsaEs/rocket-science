use crate::client::{normalize_api_base, RadarHttp};
use crate::config::ServiceEndpoint;
use crate::tools::{opt_str, opt_u32, req_str, McpToolSpec, ServiceTool};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use zeroize::Zeroizing;

pub struct FortifyClient<'a> {
    http: &'a RadarHttp,
    api_base: String,
    token: Zeroizing<String>,
}

impl<'a> FortifyClient<'a> {
    pub fn new(http: &'a RadarHttp, cfg: &ServiceEndpoint) -> Result<Self> {
        let base_url = cfg.base_url("Fortify")?;
        let api_base = normalize_api_base(&base_url, "/api/v1");
        let token = cfg.resolved_token()?;
        Ok(Self {
            http,
            api_base,
            token,
        })
    }

    pub async fn list_issues(
        &self,
        app_version_id: &str,
        severity: Option<&str>,
        limit: u32,
    ) -> Result<Value> {
        let endpoint = format!(
            "{}/projectVersions/{}/issues",
            self.api_base,
            app_version_id.trim()
        );
        let limit_str = limit.to_string();
        let mut params: Vec<(&str, String)> = vec![("limit", limit_str)];

        let sev_query = match severity.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("all") => None,
            Some("critical") => Some("[fortify priority order]:critical".to_string()),
            Some("high") => Some("[fortify priority order]:high".to_string()),
            _ => Some(
                "[fortify priority order]:critical OR [fortify priority order]:high".to_string(),
            ),
        };

        if let Some(q) = sev_query {
            params.push(("q", q));
        }

        let req = self
            .http
            .get(&endpoint)
            .header(
                "Authorization",
                format!("FortifyToken {}", self.token.as_str()),
            )
            .query(&params);
        self.http.send_json(req, "Fortify SSC").await
    }
}

#[async_trait]
impl<'a> ServiceTool for FortifyClient<'a> {
    fn tool_specs() -> Vec<McpToolSpec> {
        vec![McpToolSpec {
            effect: crate::tools::McpEffect::RemoteRead,
            name: "fortify_issues",
            description: "Fortify SSC üzerinde uygulama versiyonu için statik kod analizi güvenlik bulgularını (varsayılan: Critical ve High) getirir.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Fortify Application Version ID" },
                    "severity": { "type": "string", "description": "Filtre: critical_high (varsayılan), critical, high, all", "default": "critical_high" },
                    "limit": { "type": "integer", "description": "Maksimum bulgu sayısı (varsayılan: 50)", "default": 50 }
                },
                "required": ["project"]
            }),
        }]
    }

    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value> {
        match tool_name {
            "fortify_issues" => {
                let project = req_str(args, "project")?;
                let severity = opt_str(args, "severity");
                let limit = opt_u32(args, "limit", 50);
                self.list_issues(project, severity, limit).await
            }
            _ => Err(anyhow!("Bilinmeyen Fortify aracı: {tool_name}")),
        }
    }
}
