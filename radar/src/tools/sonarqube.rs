use crate::client::{normalize_api_base, RadarHttp};
use crate::config::ServiceEndpoint;
use crate::tools::{opt_str, req_str, McpToolSpec, ServiceTool};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use zeroize::Zeroizing;

pub struct SonarQubeClient<'a> {
    http: &'a RadarHttp,
    api_base: String,
    token: Zeroizing<String>,
}

impl<'a> SonarQubeClient<'a> {
    pub fn new(http: &'a RadarHttp, cfg: &ServiceEndpoint) -> Result<Self> {
        let base_url = cfg.base_url("SonarQube")?;
        let api_base = normalize_api_base(&base_url, "/api");
        let token = cfg.resolved_token()?;
        Ok(Self {
            http,
            api_base,
            token,
        })
    }

    /// Quality gate and measures; `branch` needs SonarQube Developer Edition or above.
    pub async fn project_status(&self, project_key: &str, branch: Option<&str>) -> Result<Value> {
        let qg_url = format!("{}/qualitygates/project_status", self.api_base);
        let measures_url = format!("{}/measures/component", self.api_base);

        let qg_req = self
            .http
            .get(&qg_url)
            .bearer_auth(&*self.token)
            .query(&[("projectKey", project_key)])
            .query(&branch.map(|b| [("branch", b)]).unwrap_or_default());

        let measures_req = self
            .http
            .get(&measures_url)
            .bearer_auth(&*self.token)
            .query(&[
                ("component", project_key),
                (
                    "metricKeys",
                    "bugs,vulnerabilities,code_smells,coverage,duplicated_lines_density",
                ),
            ])
            .query(&branch.map(|b| [("branch", b)]).unwrap_or_default());

        let (qg_res, measures_res) = tokio::join!(
            self.http.send_json(qg_req, "SonarQube QualityGate"),
            self.http.send_json(measures_req, "SonarQube Measures")
        );

        let quality_gate = qg_res?;
        let measures = measures_res?;

        Ok(json!({
            "project": project_key,
            "branch": branch,
            "quality_gate": quality_gate["projectStatus"],
            "measures": measures["component"]["measures"]
        }))
    }
}

#[async_trait]
impl<'a> ServiceTool for SonarQubeClient<'a> {
    fn tool_specs() -> Vec<McpToolSpec> {
        vec![McpToolSpec {
            effect: crate::tools::McpEffect::RemoteRead,
            name: "sonar_status",
            description:
                "SonarQube projesinin Quality Gate durumunu ve kod kalitesi metriklerini getirir.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "SonarQube proje anahtarı (projectKey)" },
                    "branch": { "type": "string", "description": "İsteğe bağlı branch (Developer Edition ve üstü)" }
                },
                "required": ["project"]
            }),
        }]
    }

    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value> {
        match tool_name {
            "sonar_status" => {
                self.project_status(req_str(args, "project")?, opt_str(args, "branch"))
                    .await
            }
            _ => Err(anyhow!("Bilinmeyen SonarQube aracı: {tool_name}")),
        }
    }
}
