use crate::client::RadarHttp;
use crate::config::ServiceEndpoint;
use crate::tools::{opt_str, opt_u32, req_str, McpToolSpec, ServiceTool};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

pub struct OpenShiftClient<'a> {
    http: &'a RadarHttp,
    api_base: String,
    token: Zeroizing<String>,
    default_namespace: String,
}

impl<'a> OpenShiftClient<'a> {
    pub fn new(http: &'a RadarHttp, cfg: &ServiceEndpoint) -> Result<Self> {
        let raw_url = cfg.base_url("OpenShift")?;
        let api_base = raw_url
            .trim_end_matches("/apis/apps/v1")
            .trim_end_matches("/api/v1")
            .trim_end_matches('/')
            .to_string();
        let token = cfg.resolved_token()?;
        let default_namespace = cfg
            .default_namespace
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "default".to_string());
        Ok(Self {
            http,
            api_base,
            token,
            default_namespace,
        })
    }

    pub fn resolve_namespace<'b>(&'b self, namespace: Option<&'b str>) -> &'b str {
        namespace
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.default_namespace)
    }

    pub async fn list_pods(&self, namespace: Option<&str>) -> Result<Value> {
        let ns = self.resolve_namespace(namespace);
        let endpoint = format!("{}/api/v1/namespaces/{ns}/pods", self.api_base);
        let req = self.http.get(&endpoint).bearer_auth(&*self.token);
        self.http.send_json(req, "OpenShift").await
    }

    pub async fn pod_logs(
        &self,
        pod: &str,
        namespace: Option<&str>,
        tail: u32,
        container: Option<&str>,
    ) -> Result<String> {
        let ns = self.resolve_namespace(namespace);
        let endpoint = format!("{}/api/v1/namespaces/{ns}/pods/{pod}/log", self.api_base);
        let tail_str = tail.to_string();
        let mut params: Vec<(&str, &str)> = vec![("tailLines", &tail_str)];
        if let Some(c) = container.map(str::trim).filter(|s| !s.is_empty()) {
            params.push(("container", c));
        }
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(&*self.token)
            .query(&params);
        self.http.send_text(req, "OpenShift Logs").await
    }

    /// Son `tail` satırı, her satırın başında RFC3339 zaman damgasıyla getirir.
    pub async fn pod_logs_timestamped(
        &self,
        pod: &str,
        namespace: Option<&str>,
        tail: u32,
    ) -> Result<String> {
        let ns = self.resolve_namespace(namespace);
        let endpoint = format!(
            "{}/api/v1/namespaces/{ns}/pods/{}/log",
            self.api_base,
            crate::tools::path_segment(pod)
        );
        let req = self.http.get(&endpoint).bearer_auth(&*self.token).query(&[
            ("tailLines", tail.to_string()),
            ("timestamps", "true".to_string()),
        ]);
        self.http.send_text(req, "OpenShift Logs").await
    }

    pub async fn rollout_restart(
        &self,
        deployment: &str,
        namespace: Option<&str>,
    ) -> Result<Value> {
        let ns = self.resolve_namespace(namespace);
        let endpoint = format!(
            "{}/apis/apps/v1/namespaces/{ns}/deployments/{deployment}",
            self.api_base
        );
        let restarted_at = rfc3339_now();
        let patch_body = json!({
            "spec": {
                "template": {
                    "metadata": {
                        "annotations": {
                            "kubectl.kubernetes.io/restartedAt": restarted_at
                        }
                    }
                }
            }
        });
        let req = self
            .http
            .patch(&endpoint)
            .bearer_auth(&*self.token)
            .header("Content-Type", "application/strategic-merge-patch+json")
            .json(&patch_body);
        self.http.send_json(req, "OpenShift Rollout").await
    }
}

#[async_trait]
impl<'a> ServiceTool for OpenShiftClient<'a> {
    fn tool_specs() -> Vec<McpToolSpec> {
        vec![
            McpToolSpec {
                name: "oc_pods",
                description: "OpenShift namespace içindeki pod listesini, durumlarını ve restart sayılarını getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "cluster": { "type": "string", "description": "OpenShift cluster" },
                        "namespace": { "type": "string", "description": "OpenShift namespace (boşsa settings.json varsayılanı kullanılır)" }
                    }
                }),
            },
            McpToolSpec {
                name: "oc_logs",
                description: "Belirtilen OpenShift pod'unun son log satırlarını getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "cluster": { "type": "string", "description": "OpenShift cluster" },
                        "pod": { "type": "string", "description": "Pod adı" },
                        "namespace": { "type": "string", "description": "OpenShift namespace" },
                        "tail": { "type": "integer", "description": "Sondan kaç satır çekileceği", "default": 100 },
                        "container": { "type": "string", "description": "Opsiyonel container adı (multi-container pod için)" }
                    },
                    "required": ["pod"]
                }),
            },
            McpToolSpec {
                name: "oc_rollout_restart",
                description: "OpenShift deployment üzerinde sıfır kesintili rollout restart tetikler.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "cluster": { "type": "string", "description": "OpenShift cluster" },
                        "deployment": { "type": "string", "description": "Deployment adı" },
                        "namespace": { "type": "string", "description": "OpenShift namespace" }
                    },
                    "required": ["deployment"]
                }),
            },
        ]
    }

    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value> {
        match tool_name {
            "oc_pods" => self.list_pods(opt_str(args, "namespace")).await,
            "oc_logs" => {
                let pod = req_str(args, "pod")?;
                let ns = opt_str(args, "namespace");
                let tail = opt_u32(args, "tail", 100);
                let container = opt_str(args, "container");
                let logs = self.pod_logs(pod, ns, tail, container).await?;
                Ok(json!({
                    "pod": pod,
                    "namespace": self.resolve_namespace(ns),
                    "tail": tail,
                    "logs": logs
                }))
            }
            "oc_rollout_restart" => {
                let deployment = req_str(args, "deployment")?;
                let ns = opt_str(args, "namespace");
                self.rollout_restart(deployment, ns).await
            }
            _ => Err(anyhow!("Bilinmeyen OpenShift aracı: {tool_name}")),
        }
    }
}

/// Formats current UTC time as RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`) without extra dependencies.
pub fn rfc3339_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_unix_rfc3339(secs)
}

pub fn format_unix_rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    // Howard Hinnant's civil_from_days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

#[cfg(test)]
mod tests {
    use super::format_unix_rfc3339;

    #[test]
    fn formats_unix_epoch_and_known_date() {
        assert_eq!(format_unix_rfc3339(0), "1970-01-01T00:00:00Z");
        // 2024-02-29T12:34:56Z (leap day)
        assert_eq!(format_unix_rfc3339(1709210096), "2024-02-29T12:34:56Z");
    }
}
