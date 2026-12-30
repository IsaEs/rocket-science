use crate::client::RadarHttp;
use crate::config::{ProfileConfig, ServiceEndpoint};
use crate::tools::bitbucket::BitbucketClient;
use crate::tools::confluence::ConfluenceClient;
use crate::tools::fortify::FortifyClient;
use crate::tools::graylog::GraylogClient;
use crate::tools::jira::JiraClient;
use crate::tools::openshift::OpenShiftClient;
use crate::tools::sonarqube::SonarQubeClient;
use crate::tools::McpToolSpec;
use anyhow::Result;
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct DiagnoseOptions {
    pub issue_key: String,
    pub project: Option<String>,
    pub repo: Option<String>,
    pub sonar_project: Option<String>,
    pub namespace: Option<String>,
    pub graylog_query: Option<String>,
    pub graylog_environment: Option<String>,
    pub cluster: Option<String>,
    pub range_seconds: u32,
}

#[derive(Debug, Clone)]
pub struct ServiceHealthOptions {
    pub service_name: String,
    pub namespace: Option<String>,
    pub sonar_project: Option<String>,
    pub fortify_version: Option<String>,
    pub graylog_environment: Option<String>,
    pub cluster: Option<String>,
    pub range_seconds: u32,
}

pub fn correlation_tool_specs() -> Vec<McpToolSpec> {
    vec![
        McpToolSpec {
            effect: crate::tools::McpEffect::RemoteRead,
            name: "radar_diagnose",
            description: "Bir Jira issue anahtarı için Jira, Confluence, Bitbucket, Graylog, SonarQube ve OpenShift verilerini paralel çekip tek raporda birleştirir.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "issue_key": { "type": "string", "description": "Jira issue anahtarı (örn. PROJ-123)" },
                    "project": { "type": "string", "description": "Opsiyonel Bitbucket proje anahtarı" },
                    "repo": { "type": "string", "description": "Opsiyonel Bitbucket repository slug" },
                    "sonar_project": { "type": "string", "description": "Opsiyonel SonarQube proje anahtarı" },
                    "namespace": { "type": "string", "description": "Opsiyonel OpenShift namespace" },
                    "graylog_query": { "type": "string", "description": "Opsiyonel özel Graylog sorgusu (varsayılan: issue_key)" },
                    "graylog_environment": { "type": "string", "description": "Graylog ortamı" },
                    "cluster": { "type": "string", "description": "OpenShift cluster" },
                    "range": { "type": "integer", "description": "Graylog arama süresi (saniye, varsayılan: 3600)", "default": 3600 }
                },
                "required": ["issue_key"]
            }),
        },
        McpToolSpec {
            effect: crate::tools::McpEffect::RemoteRead,
            name: "radar_service_health",
            description: "Bir servis için OpenShift pod sağlığı, Graylog hata logları, SonarQube kalitesi ve opsiyonel Fortify güvenlik bulgularını paralel toplar.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "service": { "type": "string", "description": "Servis adı (örn. payment-service)" },
                    "namespace": { "type": "string", "description": "Opsiyonel OpenShift namespace" },
                    "sonar_project": { "type": "string", "description": "Opsiyonel SonarQube proje anahtarı (varsayılan: service)" },
                    "fortify_version": { "type": "string", "description": "Opsiyonel Fortify Application Version ID" },
                    "graylog_environment": { "type": "string", "description": "Graylog ortamı" },
                    "cluster": { "type": "string", "description": "OpenShift cluster" },
                    "range": { "type": "integer", "description": "Graylog hata arama süresi (saniye, varsayılan: 900)", "default": 900 }
                },
                "required": ["service"]
            }),
        },
    ]
}

fn wrap_outcome(res: Result<Value>) -> Value {
    match res {
        Ok(data) => json!({ "status": "ok", "data": data }),
        Err(err) => json!({ "status": "error", "error": err.to_string() }),
    }
}

fn not_configured(service: &str) -> Value {
    json!({
        "status": "not_configured",
        "message": format!("settings.json içinde {service} tanımlı değil")
    })
}

async fn run_if_configured<'a, F, Fut>(
    cfg: Option<&'a ServiceEndpoint>,
    service: &str,
    f: F,
) -> Value
where
    F: FnOnce(&'a ServiceEndpoint) -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    match cfg {
        Some(ep) => wrap_outcome(f(ep).await),
        None => not_configured(service),
    }
}

async fn run_selected<'a, F, Fut>(
    cfg: Result<Option<&'a ServiceEndpoint>>,
    service: &str,
    f: F,
) -> Value
where
    F: FnOnce(&'a ServiceEndpoint) -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    match cfg {
        Ok(cfg) => run_if_configured(cfg, service, f).await,
        Err(err) => wrap_outcome(Err(err)),
    }
}

pub async fn diagnose_issue(
    http: &RadarHttp,
    profile: &ProfileConfig,
    opts: &DiagnoseOptions,
) -> Value {
    let jira_fut = run_if_configured(profile.jira.as_ref(), "jira", |cfg| async move {
        let client = JiraClient::new(http, cfg)?;
        client.view_issue(&opts.issue_key).await
    });

    let confluence_fut = run_if_configured(
        profile.confluence.as_ref(),
        "confluence",
        |cfg| async move {
            let client = ConfluenceClient::new(http, cfg)?;
            let cql = format!("text ~ \"{}\"", opts.issue_key);
            client.search_cql(&cql, 5).await
        },
    );

    let bb_fut = async {
        let Some(cfg) = profile.bitbucket.as_ref() else {
            return not_configured("bitbucket");
        };
        let (Some(project), Some(repo)) = (opts.project.as_deref(), opts.repo.as_deref()) else {
            return json!({
                "status": "skipped",
                "message": "Bitbucket korelasyonu için --project ve --repo parametreleri gereklidir"
            });
        };
        wrap_outcome(
            async {
                let client = BitbucketClient::new(http, cfg)?;
                let prs = client.list_prs(project, repo, "ALL", 25).await?;
                let needle = opts.issue_key.to_ascii_lowercase();
                let matching: Vec<Value> = prs["values"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter(|pr| {
                                let title = pr["title"].as_str().unwrap_or("").to_ascii_lowercase();
                                let desc = pr["description"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_ascii_lowercase();
                                let branch = pr["fromRef"]["displayId"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_ascii_lowercase();
                                title.contains(&needle)
                                    || desc.contains(&needle)
                                    || branch.contains(&needle)
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();

                let latest_commit = matching
                    .first()
                    .and_then(|pr| pr["fromRef"]["latestCommit"].as_str())
                    .map(str::to_string);

                let builds = if let Some(commit) = latest_commit.as_deref() {
                    Some(
                        client
                            .build_status(commit)
                            .await
                            .unwrap_or_else(|e| json!({ "error": e.to_string() })),
                    )
                } else {
                    None
                };

                Ok(json!({
                    "matching_prs": matching,
                    "latest_commit": latest_commit,
                    "builds": builds
                }))
            }
            .await,
        )
    };

    let graylog_fut = run_selected(
        profile.graylog_endpoint(opts.graylog_environment.as_deref()),
        "graylog",
        |cfg| async move {
            let client = GraylogClient::new(http, cfg)?;
            let query = opts.graylog_query.as_deref().unwrap_or(&opts.issue_key);
            client.search_relative(query, opts.range_seconds, 20).await
        },
    );

    let sonar_fut = async {
        let Some(cfg) = profile.sonarqube.as_ref() else {
            return not_configured("sonarqube");
        };
        let Some(project) = opts.sonar_project.as_deref() else {
            return json!({
                "status": "skipped",
                "message": "SonarQube kontrolü için --sonar-project parametresi gereklidir"
            });
        };
        wrap_outcome(
            async {
                let client = SonarQubeClient::new(http, cfg)?;
                client.project_status(project, None).await
            }
            .await,
        )
    };

    let oc_fut = run_selected(
        profile.openshift_endpoint(opts.cluster.as_deref()),
        "openshift",
        |cfg| async move {
            let client = OpenShiftClient::new(http, cfg)?;
            let pods = client.list_pods(opts.namespace.as_deref()).await?;
            let summary = summarize_pods(&pods, None);
            Ok(json!({
                "namespace": client.resolve_namespace(opts.namespace.as_deref()),
                "pods": summary
            }))
        },
    );

    let (jira, confluence, bitbucket, graylog, sonarqube, openshift) = tokio::join!(
        jira_fut,
        confluence_fut,
        bb_fut,
        graylog_fut,
        sonar_fut,
        oc_fut
    );

    json!({
        "issue_key": opts.issue_key,
        "jira": jira,
        "confluence": confluence,
        "bitbucket": bitbucket,
        "graylog": graylog,
        "sonarqube": sonarqube,
        "openshift": openshift
    })
}

pub async fn service_health(
    http: &RadarHttp,
    profile: &ProfileConfig,
    opts: &ServiceHealthOptions,
) -> Value {
    let oc_fut = run_selected(
        profile.openshift_endpoint(opts.cluster.as_deref()),
        "openshift",
        |cfg| async move {
            let client = OpenShiftClient::new(http, cfg)?;
            let pods = client.list_pods(opts.namespace.as_deref()).await?;
            let matching = summarize_pods(&pods, Some(&opts.service_name));
            Ok(json!({
                "namespace": client.resolve_namespace(opts.namespace.as_deref()),
                "pods": matching
            }))
        },
    );

    let graylog_fut = run_selected(
        profile.graylog_endpoint(opts.graylog_environment.as_deref()),
        "graylog",
        |cfg| async move {
            let client = GraylogClient::new(http, cfg)?;
            let query = format!("level:ERROR AND \"{}\"", opts.service_name);
            client.search_relative(&query, opts.range_seconds, 25).await
        },
    );

    let sonar_fut = run_if_configured(profile.sonarqube.as_ref(), "sonarqube", |cfg| async move {
        let client = SonarQubeClient::new(http, cfg)?;
        let key = opts.sonar_project.as_deref().unwrap_or(&opts.service_name);
        client.project_status(key, None).await
    });

    let fortify_fut = async {
        let Some(cfg) = profile.fortify.as_ref() else {
            return not_configured("fortify");
        };
        let Some(ver) = opts.fortify_version.as_deref() else {
            return json!({
                "status": "skipped",
                "message": "Fortify taraması için --fortify-version parametresi gereklidir"
            });
        };
        wrap_outcome(
            async {
                let client = FortifyClient::new(http, cfg)?;
                client.list_issues(ver, Some("critical_high"), 25).await
            }
            .await,
        )
    };

    let (openshift, graylog, sonarqube, fortify) =
        tokio::join!(oc_fut, graylog_fut, sonar_fut, fortify_fut);

    json!({
        "service": opts.service_name,
        "openshift": openshift,
        "graylog": graylog,
        "sonarqube": sonarqube,
        "fortify": fortify
    })
}

fn summarize_pods(pods_json: &Value, name_filter: Option<&str>) -> Vec<Value> {
    let filter_lower = name_filter.map(|s| s.to_ascii_lowercase());
    pods_json["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|pod| match &filter_lower {
                    Some(needle) => pod["metadata"]["name"]
                        .as_str()
                        .map(|n| n.to_ascii_lowercase().contains(needle))
                        .unwrap_or(false),
                    None => true,
                })
                .map(|pod| {
                    let restarts: u64 = pod["status"]["containerStatuses"]
                        .as_array()
                        .map(|cs| cs.iter().filter_map(|c| c["restartCount"].as_u64()).sum())
                        .unwrap_or(0);
                    let ready = pod["status"]["containerStatuses"]
                        .as_array()
                        .map(|cs| cs.iter().all(|c| c["ready"].as_bool().unwrap_or(false)))
                        .unwrap_or(false);
                    json!({
                        "name": pod["metadata"]["name"],
                        "phase": pod["status"]["phase"],
                        "ready": ready,
                        "restarts": restarts,
                        "node": pod["spec"]["nodeName"]
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}
