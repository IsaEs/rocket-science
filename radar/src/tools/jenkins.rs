use crate::client::RadarHttp;
use crate::config::ServiceEndpoint;
use crate::tools::{opt_str, opt_u32, path_segment, req_str, McpToolSpec, ServiceTool};
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use zeroize::Zeroizing;

const DEFAULT_LOG_LINES: u32 = 200;
// Works for both a folder and a leaf job: no history traversal or workflow stage expansion.
const JOB_TREE: &str = "fullName,url,color,jobs[name,color,url],\
    lastBuild[number,result,building,timestamp,duration,url]";
const BUILD_SUMMARY_TREE: &str = "number,result,building,url";
const BUILD_TREE: &str = "fullDisplayName,number,result,building,timestamp,duration,url,\
    actions[causes[shortDescription]],changeSet[items[commitId,msg]],\
    changeSets[items[commitId,msg]]";

pub struct JenkinsClient<'a> {
    http: &'a RadarHttp,
    base: String,
    username: String,
    token: Zeroizing<String>,
}

impl<'a> JenkinsClient<'a> {
    pub fn new(http: &'a RadarHttp, cfg: &ServiceEndpoint) -> Result<Self> {
        Ok(Self {
            http,
            base: cfg.base_url("Jenkins")?,
            username: cfg
                .username
                .clone()
                .context("Jenkins için 'username' tanımlı değil")?,
            token: cfg.resolved_token()?,
        })
    }

    /// `folder/job` becomes `{base}/job/folder/job/job`; no job means the root.
    fn job_url(&self, job: Option<&str>) -> Result<String> {
        let mut url = self.base.clone();
        for part in job.unwrap_or_default().split('/').filter(|p| !p.is_empty()) {
            // URL parsers collapse even percent-encoded dot segments.
            if matches!(part, "." | "..") {
                bail!("Geçersiz Jenkins job adı: {part}");
            }
            url.push_str("/job/");
            url.push_str(&path_segment(part));
        }
        Ok(url)
    }

    fn build_url(&self, job: &str, build: &str) -> Result<String> {
        let symbolic = build.starts_with("last") && build.ends_with("Build");
        if build.is_empty()
            || !(symbolic && build.bytes().all(|b| b.is_ascii_alphabetic())
                || build.bytes().all(|b| b.is_ascii_digit()))
        {
            bail!("Geçersiz build: '{build}' (numara veya lastBuild, lastFailedBuild gibi)");
        }
        if job.split('/').all(str::is_empty) {
            bail!("Jenkins job adı boş olamaz");
        }
        Ok(format!("{}/{build}", self.job_url(Some(job))?))
    }

    async fn get_json(&self, url: &str, tree: &str) -> Result<Value> {
        let req = self
            .http
            .get(&format!("{url}/api/json"))
            .basic_auth(&self.username, Some(self.token.as_str()))
            .query(&[("tree", tree)]);
        self.http.send_json(req, "Jenkins").await
    }

    pub async fn job(&self, job: Option<&str>) -> Result<Value> {
        self.get_json(&self.job_url(job)?, JOB_TREE).await
    }

    pub async fn build(&self, job: &str, build: &str) -> Result<Value> {
        self.get_json(&self.build_url(job, build)?, BUILD_TREE)
            .await
    }

    pub async fn build_summary(&self, job: &str, build: &str) -> Result<Value> {
        self.get_json(&self.build_url(job, build)?, BUILD_SUMMARY_TREE)
            .await
    }

    /// Returns the last `lines` lines of the build console.
    // shortcut: downloads the whole console then trims; use progressiveText if logs get too big.
    pub async fn log(&self, job: &str, build: &str, lines: u32) -> Result<String> {
        let url = format!("{}/consoleText", self.build_url(job, build)?);
        let req = self
            .http
            .get(&url)
            .basic_auth(&self.username, Some(self.token.as_str()));
        let text = self.http.send_text(req, "Jenkins").await?;
        let all: Vec<_> = text.lines().collect();
        Ok(all[all.len().saturating_sub(lines as usize)..].join("\n"))
    }
}

/// MCP clients may send the build as a number or a string.
fn build_arg(args: &Value) -> String {
    match args.get("build") {
        Some(Value::Number(number)) => number.to_string(),
        _ => opt_str(args, "build").unwrap_or("lastBuild").to_string(),
    }
}

#[async_trait]
impl<'a> ServiceTool for JenkinsClient<'a> {
    fn tool_specs() -> Vec<McpToolSpec> {
        let job = json!({ "type": "string", "description": "Job yolu (örn. klasor/servis/main)" });
        let build = json!({ "type": "string", "description": "Build numarası veya lastBuild (varsayılan), lastFailedBuild, lastSuccessfulBuild", "default": "lastBuild" });
        vec![
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jenkins_job",
                description: "Jenkins job veya klasör bilgisini ve yalnız son build’i getirir; job verilmezse kök job listesini döner.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "job": job }
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jenkins_build",
                description: "Jenkins build sonucunu, tetikleyen nedeni ve commit'leri getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": { "job": job, "build": build, "summary": {"type": "boolean", "default": false, "description": "Only build result and URL; omit changes and causes"} },
                    "required": ["job"]
                }),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "jenkins_log",
                description: "Jenkins build konsol çıktısının son satırlarını getirir.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "job": job,
                        "build": build,
                        "lines": { "type": "integer", "description": "Son kaç satır (varsayılan: 200)", "default": DEFAULT_LOG_LINES }
                    },
                    "required": ["job"]
                }),
            },
        ]
    }

    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value> {
        match tool_name {
            "jenkins_job" => self.job(opt_str(args, "job")).await,
            "jenkins_build" if args["summary"] == true => {
                self.build_summary(req_str(args, "job")?, &build_arg(args))
                    .await
            }
            "jenkins_build" => self.build(req_str(args, "job")?, &build_arg(args)).await,
            "jenkins_log" => {
                let job = req_str(args, "job")?;
                let build = build_arg(args);
                let lines = opt_u32(args, "lines", DEFAULT_LOG_LINES);
                let log = self.log(job, &build, lines).await?;
                Ok(json!({ "job": job, "build": build, "log": log }))
            }
            _ => Err(anyhow!("Bilinmeyen Jenkins aracı: {tool_name}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn builds_folder_urls_authenticates_and_tails_logs() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let http = RadarHttp::with_mock(Arc::new(move |request| {
            recorded.lock().unwrap().push((
                request.url().path().to_string(),
                request.headers()["authorization"]
                    .to_str()
                    .unwrap()
                    .to_string(),
            ));
            (200, "one\ntwo\nthree\n".to_string())
        }));
        let cfg = ServiceEndpoint {
            url: Some("https://ci.local/jenkins/".into()),
            api_url: None,
            username: Some("user".into()),
            token: Zeroizing::new("pass".into()),
            default_namespace: None,
            openshift_oauth: None,
            allow_process_environment: None,
        };
        let client = JenkinsClient::new(&http, &cfg).unwrap();

        let log = client
            .call_tool(
                "jenkins_log",
                &json!({"job": "team/my app", "build": 7, "lines": 2}),
            )
            .await
            .unwrap();

        assert_eq!(log["log"], "two\nthree");
        assert_eq!(
            seen.lock().unwrap()[0],
            (
                "/jenkins/job/team/job/my%20app/7/consoleText".to_string(),
                "Basic dXNlcjpwYXNz".to_string()
            )
        );
        assert!(client.build("..", "1").await.is_err());
        assert!(client.build("app", "1/../..").await.is_err());
        assert!(client.build("/", "lastBuild").await.is_err());
    }
    #[tokio::test]
    async fn folder_and_build_summary_do_not_request_history_or_stages() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let http = RadarHttp::with_mock(Arc::new(move |req| {
            let tree = req
                .url()
                .query_pairs()
                .find(|(k, _)| k == "tree")
                .unwrap()
                .1
                .into_owned();
            recorded
                .lock()
                .unwrap()
                .push((req.url().path().to_string(), tree));
            (200, "{}".into())
        }));
        let cfg = ServiceEndpoint {
            url: Some("https://ci.local/jenkins/".into()),
            api_url: None,
            username: Some("user".into()),
            token: Zeroizing::new("pass".into()),
            default_namespace: None,
            openshift_oauth: None,
            allow_process_environment: None,
        };
        let client = JenkinsClient::new(&http, &cfg).unwrap();
        client.job(Some("team")).await.unwrap();
        client.build_summary("team/service", "42").await.unwrap();
        let requests = seen.lock().unwrap();
        assert_eq!(requests[0].0, "/jenkins/job/team/api/json");
        assert!(requests[0].1.contains("jobs[name,color,url]"));
        assert!(!requests[0].1.contains("builds["));
        assert_eq!(
            requests[1],
            (
                "/jenkins/job/team/job/service/42/api/json".into(),
                "number,result,building,url".into()
            )
        );
        assert!(requests
            .iter()
            .all(|(path, tree)| !path.contains("wfapi") && !tree.contains("fullStages")));
    }
}
