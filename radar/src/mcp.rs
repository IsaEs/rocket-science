use crate::client::{build_http_client_with_cache, RadarHttp};
use crate::config::{CacheConfig, NetworkConfig, ProfileConfig, ServiceEndpoint, Settings};
use crate::correlation::{
    correlation_tool_specs, diagnose_issue, service_health, DiagnoseOptions, ServiceHealthOptions,
};
use crate::release_check::{release_check, release_check_tool_spec, ReleaseCheckOptions};
use crate::tools::bitbucket::BitbucketClient;
use crate::tools::confluence::ConfluenceClient;
use crate::tools::fortify::FortifyClient;
use crate::tools::graylog::GraylogClient;
use crate::tools::jenkins::JenkinsClient;
use crate::tools::jira::JiraClient;
use crate::tools::openshift::OpenShiftClient;
use crate::tools::sonarqube::SonarQubeClient;
use crate::tools::tempo::TempoClient;
use crate::tools::{all_service_tool_specs, opt_str, opt_u32, req_str, McpToolSpec, ServiceTool};
use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const PROTOCOL_VERSION: &str = "2024-11-05";

struct CachedHttpClient {
    network: NetworkConfig,
    profile: String,
    cache: CacheConfig,
    fresh: bool,
    http: Arc<RadarHttp>,
}

pub struct McpContext {
    pub profile_override: Option<String>,
    pub graylog_environment: Option<String>,
    pub cluster: Option<String>,
    fresh: bool,
    local_mirror: Option<crate::mirror_agent::Scope>,
    remote_mirror_preview: Option<crate::mirror_sync_preview::RemoteScope>,
    http_client: Arc<Mutex<Option<CachedHttpClient>>>,
}

impl McpContext {
    pub fn new(
        profile_override: Option<String>,
        graylog_environment: Option<String>,
        cluster: Option<String>,
    ) -> Self {
        Self {
            profile_override,
            graylog_environment,
            cluster,
            fresh: false,
            local_mirror: None,
            remote_mirror_preview: None,
            http_client: Arc::new(Mutex::new(None)),
        }
    }

    pub fn with_fresh(mut self, fresh: bool) -> Self {
        self.fresh = fresh;
        self
    }

    fn http_client(
        &self,
        network: &NetworkConfig,
        profile: &str,
        cache: &CacheConfig,
    ) -> Result<Arc<RadarHttp>> {
        let mut client = self
            .http_client
            .lock()
            .map_err(|_| anyhow!("MCP HTTP istemcisi kilidi kullanılamıyor"))?;
        if let Some(cached) = client.as_ref() {
            if cached.network == *network
                && cached.profile == profile
                && cached.cache == *cache
                && cached.fresh == self.fresh
            {
                return Ok(Arc::clone(&cached.http));
            }
        }
        let http = Arc::new(build_http_client_with_cache(
            network,
            profile,
            cache,
            self.fresh,
            crate::output::http_diagnostics(),
        )?);
        *client = Some(CachedHttpClient {
            network: network.clone(),
            profile: profile.to_string(),
            cache: cache.clone(),
            fresh: self.fresh,
            http: Arc::clone(&http),
        });
        Ok(http)
    }
}

pub fn all_mcp_tools() -> Vec<McpToolSpec> {
    let mut specs = all_service_tool_specs();
    specs.extend(correlation_tool_specs());
    specs.push(crate::trace::trace_tool_spec());
    specs.push(release_check_tool_spec());
    specs.push(crate::live::live_tool_spec());
    specs.extend(crate::payload_cmd::tool_specs());
    specs
}

pub async fn run_mcp_server(
    profile_override: Option<String>,
    graylog_environment: Option<String>,
    cluster: Option<String>,
    fresh: bool,
    local_mirror_root: Option<&Path>,
    mirror_preview_endpoint: Option<&str>,
) -> Result<()> {
    let mut ctx = McpContext::new(profile_override, graylog_environment, cluster).with_fresh(fresh);
    if mirror_preview_endpoint.is_some() && local_mirror_root.is_none() {
        anyhow::bail!("Remote mirror preview requires a separately confirmed pinned local root");
    }
    if let Some(root) = local_mirror_root {
        // The user's separate absolute-root launch confirmation and enabled
        // profile are both required. Pin once, never reload a broader root
        // from a tool call or changed settings.json.
        let settings = crate::mirror_agent::load_settings(None)?;
        ctx.local_mirror = Some(crate::mirror_agent::Scope::from_settings(
            &settings,
            ctx.profile_override.as_deref(),
            root,
        )?);
        if let Some(endpoint) = mirror_preview_endpoint {
            ctx.remote_mirror_preview =
                Some(crate::mirror_sync_preview::RemoteScope::from_settings(
                    &settings,
                    ctx.profile_override.as_deref(),
                    endpoint,
                )?);
        }
    }
    eprintln!(
        "Radar MCP Server v{} STDIO modunda dinliyor...",
        env!("CARGO_PKG_VERSION")
    );
    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    let mut stdout = tokio::io::stdout();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_line(trimmed, &ctx).await {
            let mut payload = serde_json::to_string(&resp)?;
            payload.push('\n');
            stdout.write_all(payload.as_bytes()).await?;
            stdout.flush().await?;
        }
    }

    Ok(())
}

pub async fn handle_jsonrpc_line(line: &str, ctx: &McpContext) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(err) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32700,
                    "message": format!("Geçersiz JSON: {err}")
                }
            }));
        }
    };

    let id = req.get("id").cloned();
    let method = match req.get("method").and_then(|m| m.as_str()) {
        Some(m) => m,
        None => {
            return id.map(|req_id| {
                jsonrpc_error(req_id, -32600, "Geçersiz JSON-RPC isteği: 'method' eksik")
            });
        }
    };
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    // Notifications (no `id`) do not expect a response.
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let req_id = id.unwrap_or(Value::Null);

    match method {
        "initialize" => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": "radar",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        })),
        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {}
        })),
        "tools/list" => {
            let mut tools = all_mcp_tools();
            if ctx.local_mirror.is_some() {
                tools.extend(crate::mirror_agent::specs());
            }
            if ctx.remote_mirror_preview.is_some() {
                tools.push(crate::mirror_sync_preview::spec());
            }
            Some(json!({"jsonrpc":"2.0", "id":req_id,"result":{"tools":tools}}))
        }
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(|v| v.as_str()) else {
                return Some(jsonrpc_error(
                    req_id,
                    -32602,
                    "tools/call için 'params.name' alanı zorunludur",
                ));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let result = match execute_mcp_tool(tool_name, &args, ctx).await {
                Ok(val) => {
                    let text =
                        serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": (tool_name.starts_with("confluence_local_") || tool_name == crate::mirror_sync_preview::TOOL) && val["issue_count"].as_u64().unwrap_or(0) > 0
                    })
                }
                Err(err) => json!({
                    "content": [{ "type": "text", "text": format!("Hata: {err}") }],
                    "isError": true
                }),
            };

            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": result
            }))
        }
        other => Some(jsonrpc_error(
            req_id,
            -32601,
            &format!("Desteklenmeyen MCP metodu: {other}"),
        )),
    }
}

async fn execute_mcp_tool(tool_name: &str, args: &Value, ctx: &McpContext) -> Result<Value> {
    if tool_name == crate::mirror_sync_preview::TOOL {
        let remote = ctx
            .remote_mirror_preview
            .as_ref()
            .context("Remote mirror preview not separately enabled")?;
        let local = ctx
            .local_mirror
            .as_ref()
            .context("Local mirror not pinned")?;
        return remote.call(local, args).await;
    }
    if tool_name.starts_with("confluence_local_") {
        return ctx.local_mirror.as_ref()
            .context("Yerel ayna ajan aracı etkin değil; profil ve kesin kök ile MCP yeniden başlatılmalı")?
            .call(tool_name, args);
    }
    // Yerel dosya okur; settings.json gerekmez.
    if tool_name == crate::live::TOOL_NAME {
        return crate::live::list_at(&crate::live::path()?);
    }
    match tool_name {
        "payload_outline" => return crate::payload_cmd::tool_outline(args),
        "payload_get" => return crate::payload_cmd::tool_get(args),
        _ => {}
    }
    let settings = Settings::load_optional()?
        .context("settings.json bulunamadı. Lütfen çalışma dizininde veya ~/.radar/settings.json konumunda oluşturun.")?;
    let profile_name = ctx
        .profile_override
        .as_deref()
        .unwrap_or(&settings.active_profile);
    let profile = settings.profile(Some(profile_name))?;
    let http = ctx.http_client(&settings.network, profile_name, &settings.cache)?;

    dispatch_tool(&http, profile, tool_name, args, ctx).await
}

fn require_endpoint<'a>(
    ep: Option<&'a ServiceEndpoint>,
    name: &str,
) -> Result<&'a ServiceEndpoint> {
    ep.with_context(|| format!("settings.json içinde '{name}' yapılandırması yok"))
}

pub async fn dispatch_tool(
    http: &RadarHttp,
    profile: &ProfileConfig,
    tool_name: &str,
    args: &Value,
    ctx: &McpContext,
) -> Result<Value> {
    if tool_name == crate::mirror_sync_preview::TOOL {
        let remote = ctx
            .remote_mirror_preview
            .as_ref()
            .context("Remote mirror preview not separately enabled")?;
        let local = ctx
            .local_mirror
            .as_ref()
            .context("Local mirror not pinned")?;
        return remote.call(local, args).await;
    }
    if tool_name.starts_with("confluence_local_") {
        // Never interpret optional local names as remote Confluence requests,
        // even when a caller bypasses the normal STDIO routing helper.
        return ctx
            .local_mirror
            .as_ref()
            .context("Yerel ayna ajan aracı etkin değil")?
            .call(tool_name, args);
    }
    let selector = |key| -> Result<Option<&str>> {
        if args.get(key).is_some() {
            Ok(Some(req_str(args, key)?.trim()))
        } else {
            Ok(None)
        }
    };
    let cluster = selector("cluster")?.or(ctx.cluster.as_deref());
    let graylog_environment =
        selector("graylog_environment")?.or(ctx.graylog_environment.as_deref());
    if tool_name.starts_with("jira_") {
        let client = JiraClient::new(http, require_endpoint(profile.jira.as_ref(), "jira")?)?;
        return client.call_tool(tool_name, args).await;
    }
    if tool_name.starts_with("db_") {
        return crate::tools::database::DatabaseClient::new(http, profile)
            .call_tool(tool_name, args)
            .await;
    }
    if tool_name.starts_with("tempo_") {
        let client = TempoClient::new(http, require_endpoint(profile.jira.as_ref(), "jira")?)?;
        return client.call_tool(tool_name, args).await;
    }
    if tool_name.starts_with("confluence_") {
        let client = ConfluenceClient::new(
            http,
            require_endpoint(profile.confluence.as_ref(), "confluence")?,
        )?;
        return client.call_tool(tool_name, args).await;
    }
    if tool_name.starts_with("bitbucket_") {
        let client = BitbucketClient::new(
            http,
            require_endpoint(profile.bitbucket.as_ref(), "bitbucket")?,
        )?;
        let reviewers_not_supplied = match args.get("reviewers") {
            None => true,
            Some(Value::Array(reviewers)) => reviewers.is_empty(),
            Some(_) => false,
        };
        if tool_name == "bitbucket_create_pr"
            && reviewers_not_supplied
            && !profile.bitbucket_default_reviewers.is_empty()
        {
            let mut effective_args = args.clone();
            effective_args["reviewers"] = json!(profile.bitbucket_default_reviewers);
            return client.call_tool(tool_name, &effective_args).await;
        }
        return client.call_tool(tool_name, args).await;
    }
    if tool_name.starts_with("oc_") {
        let client = OpenShiftClient::new(
            http,
            require_endpoint(profile.openshift_endpoint(cluster)?, "openshift")?,
        )?;
        return client.call_tool(tool_name, args).await;
    }
    if tool_name == "graylog_payloads" {
        let client = GraylogClient::new(
            http,
            require_endpoint(profile.graylog_endpoint(graylog_environment)?, "graylog")?,
        )?;
        let found = client.call_tool("graylog_search", args).await?;
        let depth = opt_u32(args, "depth", 3) as usize;
        let masking = profile
            .graylog_chunks
            .mask_enabled(graylog_environment.or(profile.graylog_default_environment.as_deref()));
        return crate::payload_cmd::fetch_payloads(&found, &profile.graylog_chunks, depth, masking);
    }
    if tool_name.starts_with("graylog_") {
        let client = GraylogClient::new(
            http,
            require_endpoint(profile.graylog_endpoint(graylog_environment)?, "graylog")?,
        )?;
        return client.call_tool(tool_name, args).await;
    }
    if tool_name.starts_with("sonar_") {
        let client = SonarQubeClient::new(
            http,
            require_endpoint(profile.sonarqube.as_ref(), "sonarqube")?,
        )?;
        return client.call_tool(tool_name, args).await;
    }
    if tool_name.starts_with("fortify_") {
        let client =
            FortifyClient::new(http, require_endpoint(profile.fortify.as_ref(), "fortify")?)?;
        return client.call_tool(tool_name, args).await;
    }

    if tool_name.starts_with("jenkins_") {
        let client =
            JenkinsClient::new(http, require_endpoint(profile.jenkins.as_ref(), "jenkins")?)?;
        return client.call_tool(tool_name, args).await;
    }

    match tool_name {
        "radar_diagnose" => {
            let opts = DiagnoseOptions {
                issue_key: req_str(args, "issue_key")?.to_string(),
                project: opt_str(args, "project").map(str::to_string),
                repo: opt_str(args, "repo").map(str::to_string),
                sonar_project: opt_str(args, "sonar_project").map(str::to_string),
                namespace: opt_str(args, "namespace").map(str::to_string),
                graylog_query: opt_str(args, "graylog_query").map(str::to_string),
                graylog_environment: graylog_environment.map(str::to_string),
                cluster: cluster.map(str::to_string),
                range_seconds: opt_u32(args, "range", 3600),
            };
            Ok(diagnose_issue(http, profile, &opts).await)
        }
        "radar_service_health" => {
            let opts = ServiceHealthOptions {
                service_name: req_str(args, "service")?.to_string(),
                namespace: opt_str(args, "namespace").map(str::to_string),
                sonar_project: opt_str(args, "sonar_project").map(str::to_string),
                fortify_version: opt_str(args, "fortify_version").map(str::to_string),
                graylog_environment: graylog_environment.map(str::to_string),
                cluster: cluster.map(str::to_string),
                range_seconds: opt_u32(args, "range", 900),
            };
            Ok(service_health(http, profile, &opts).await)
        }
        "radar_trace" => {
            let opts =
                crate::trace::TraceOptions::from_mcp_args(args, graylog_environment, cluster)?;
            crate::trace::trace(http, profile, &opts).await
        }
        "radar_release_check" => {
            let opts = ReleaseCheckOptions::from_mcp_args(args)?;
            Ok(release_check(&http.fresh_copy(), profile, &opts).await)
        }
        _ => Err(anyhow!("Bilinmeyen MCP aracı: {tool_name}")),
    }
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const EXPECTED_MCP_TOOL_COUNT: usize = 65;

    #[test]
    fn all_mcp_tools_have_unique_names_and_object_schemas() {
        let tools = all_mcp_tools();
        assert_eq!(tools.len(), EXPECTED_MCP_TOOL_COUNT);
        let mut names = HashSet::new();
        for tool in tools {
            assert!(
                names.insert(tool.name),
                "Duplicate tool name: {}",
                tool.name
            );
            assert_eq!(tool.input_schema["type"], "object");
        }
        for expected in [
            "jira_create",
            "jira_update",
            "confluence_create_page",
            "confluence_update_page",
            "bitbucket_create_pr",
            "bitbucket_merge_status",
            "bitbucket_comment_pr",
            "bitbucket_review_status",
            "bitbucket_approve_pr",
            "bitbucket_decline_pr",
            "graylog_streams",
            "jira_worklogs",
            "jira_worklog_add",
            "jira_worklog_update",
            "jira_worklog_delete",
            "tempo_worklogs",
            "tempo_worklog_update",
            "tempo_worklog_delete",
            "tempo_worklog_add",
            "tempo_attributes",
            "db_list",
            "db_query",
            "db_execute",
        ] {
            assert!(names.contains(expected), "Missing MCP tool: {expected}");
        }
    }

    #[test]
    fn mcp_context_reuses_one_http_client() {
        let ctx = McpContext::new(None, None, None);
        let network = crate::config::NetworkConfig {
            accept_invalid_certs: false,
            timeout_seconds: 30,
            bypass_proxy: true,
        };
        let cache = CacheConfig {
            enabled: false,
            encrypt_at_rest: false,
        };
        let first = ctx.http_client(&network, "default", &cache).unwrap();
        let second = ctx.http_client(&network, "default", &cache).unwrap();
        assert!(Arc::ptr_eq(&first, &second));

        let changed_network = NetworkConfig {
            timeout_seconds: 45,
            ..network
        };
        let refreshed = ctx
            .http_client(&changed_network, "default", &cache)
            .unwrap();
        assert!(!Arc::ptr_eq(&second, &refreshed));
    }

    #[tokio::test]
    async fn mcp_protocol_handlers_work() {
        let ctx = McpContext::new(None, None, None);

        let init = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            &ctx,
        )
        .await
        .expect("initialize yanıt dönmeli");
        assert_eq!(init["id"], 1);
        assert_eq!(init["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(init["result"]["serverInfo"]["name"], "radar");

        let notif = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            &ctx,
        )
        .await;
        assert!(notif.is_none());

        let list = handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#, &ctx)
            .await
            .unwrap();
        let listed_tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(listed_tools.len(), EXPECTED_MCP_TOOL_COUNT);
        let listed_names: HashSet<_> = listed_tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        let registered_tools = all_mcp_tools();
        let registered_names: HashSet<_> = registered_tools.iter().map(|tool| tool.name).collect();
        assert_eq!(listed_names, registered_names);
        assert!(listed_names.contains("bitbucket_merge_status"));

        let bad_json = handle_jsonrpc_line("{not-json", &ctx).await.unwrap();
        assert_eq!(bad_json["error"]["code"], -32700);

        let unknown = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"unknown/method"}"#,
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(unknown["error"]["code"], -32601);

        let missing_name = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{}}"#,
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(missing_name["error"]["code"], -32602);
    }

    #[tokio::test]
    async fn dispatch_tool_reports_missing_service_config() {
        let http = RadarHttp::with_mock(std::sync::Arc::new(|_| (500, String::new())));
        let empty_profile = ProfileConfig {
            jira: None,
            confluence: None,
            confluence_local: None,
            bitbucket: None,
            bitbucket_default_reviewers: Vec::new(),
            sonarqube: None,
            fortify: None,
            graylog: None,
            openshift: None,
            jenkins: None,
            graylog_environments: Default::default(),
            graylog_default_environment: None,
            openshift_clusters: Default::default(),
            openshift_default_cluster: None,
            release_gate: Default::default(),
            graylog_chunks: Default::default(),
            databases: Default::default(),
            default_database: None,
        };
        let err = dispatch_tool(
            &http,
            &empty_profile,
            "jira_view",
            &json!({"key": "PROJ-1"}),
            &McpContext::new(None, None, None),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("jira"));
    }
}
