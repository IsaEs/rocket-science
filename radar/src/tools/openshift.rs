use crate::client::{read_bounded_text, RadarHttp};
use crate::config::ServiceEndpoint;
use crate::tools::{opt_str, opt_u32, req_str, McpToolSpec, ServiceTool};
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use reqwest::{Client, Response, StatusCode, Url};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// Standalone and timestamped log reads share the same decoded-body limit.
const MAX_LOG_BYTES: usize = 4 * 1024 * 1024;
const MAX_TRACE_POD_LIST_BYTES: usize = 8 * 1024 * 1024;

pub struct OpenShiftClient<'a> {
    http: &'a RadarHttp,
    api_base: String,
    auth: OpenShiftAuth,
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
        let auth = match &cfg.openshift_oauth {
            None => OpenShiftAuth::Static(cfg.resolved_token()?),
            Some(_) => OpenShiftAuth::OAuth(OAuthLogin::new(
                cfg,
                &api_base,
                http.profile_name(),
                http.network_config(),
            )?),
        };
        let default_namespace = cfg
            .default_namespace
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "default".to_string());
        Ok(Self {
            http,
            api_base,
            auth,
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
        let ns = crate::tools::path_segment(self.resolve_namespace(namespace));
        let endpoint = format!("{}/api/v1/namespaces/{ns}/pods", self.api_base);
        match &self.auth {
            OpenShiftAuth::Static(token) => {
                self.http
                    .send_json(self.http.get(&endpoint).bearer_auth(&**token), "OpenShift")
                    .await
            }
            OpenShiftAuth::OAuth(login) => login
                .read(&endpoint, &[])
                .await?
                .json()
                .await
                .map_err(|_| anyhow!("OpenShift API geçersiz JSON döndürdü")),
        }
    }

    /// Trace selects live pods from a bounded list, never stale cache. The
    /// ordinary oc_pods topology API retains its existing cache behavior.
    pub(crate) async fn list_pods_for_trace(&self, namespace: &str) -> Result<Value> {
        let ns = crate::tools::path_segment(self.resolve_namespace(Some(namespace)));
        let endpoint = format!("{}/api/v1/namespaces/{ns}/pods", self.api_base);
        let text = self
            .read_bounded(
                &endpoint,
                &[],
                "OpenShift Pod List",
                MAX_TRACE_POD_LIST_BYTES,
            )
            .await?;
        serde_json::from_str(&text).map_err(|_| anyhow!("OpenShift API geçersiz JSON döndürdü"))
    }

    pub async fn pod_logs(
        &self,
        pod: &str,
        namespace: Option<&str>,
        tail: u32,
        container: Option<&str>,
    ) -> Result<String> {
        let ns = crate::tools::path_segment(self.resolve_namespace(namespace));
        let endpoint = format!(
            "{}/api/v1/namespaces/{ns}/pods/{}/log",
            self.api_base,
            crate::tools::path_segment(pod)
        );
        let tail_str = tail.to_string();
        let mut params: Vec<(&str, &str)> = vec![("tailLines", &tail_str)];
        if let Some(c) = container.map(str::trim).filter(|s| !s.is_empty()) {
            params.push(("container", c));
        }
        self.read_logs(&endpoint, &params).await
    }

    /// Son `tail` satırı, her satırın başında RFC3339 zaman damgasıyla getirir.
    pub async fn pod_logs_timestamped(
        &self,
        pod: &str,
        namespace: Option<&str>,
        tail: u32,
    ) -> Result<String> {
        let ns = crate::tools::path_segment(self.resolve_namespace(namespace));
        let endpoint = format!(
            "{}/api/v1/namespaces/{ns}/pods/{}/log",
            self.api_base,
            crate::tools::path_segment(pod)
        );
        self.read_logs(
            &endpoint,
            &[("tailLines", &tail.to_string()), ("timestamps", "true")],
        )
        .await
    }

    async fn read_logs(&self, endpoint: &str, params: &[(&str, &str)]) -> Result<String> {
        self.read_bounded(endpoint, params, "OpenShift Logs", MAX_LOG_BYTES)
            .await
    }

    async fn read_bounded(
        &self,
        endpoint: &str,
        params: &[(&str, &str)],
        service: &str,
        max_bytes: usize,
    ) -> Result<String> {
        match &self.auth {
            OpenShiftAuth::Static(token) => {
                self.http
                    .send_bounded_text(
                        self.http.get(endpoint).bearer_auth(&**token).query(params),
                        service,
                        max_bytes,
                    )
                    .await
            }
            OpenShiftAuth::OAuth(login) => {
                read_bounded_text(login.read(endpoint, params).await?, service, max_bytes).await
            }
        }
    }

    pub async fn rollout_restart(
        &self,
        deployment: &str,
        namespace: Option<&str>,
    ) -> Result<Value> {
        let ns = crate::tools::path_segment(self.resolve_namespace(namespace));
        let endpoint = format!(
            "{}/apis/apps/v1/namespaces/{ns}/deployments/{}",
            self.api_base,
            crate::tools::path_segment(deployment)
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
        match &self.auth {
            OpenShiftAuth::Static(token) => {
                let req = self
                    .http
                    .patch(&endpoint)
                    .bearer_auth(&**token)
                    .header("Content-Type", "application/strategic-merge-patch+json")
                    .json(&patch_body);
                self.http.send_json(req, "OpenShift Rollout").await
            }
            OpenShiftAuth::OAuth(login) => login.write(&endpoint, &patch_body).await,
        }
    }
}

enum OpenShiftAuth {
    Static(Zeroizing<String>),
    OAuth(OAuthLogin),
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct TokenState {
    token: Option<Zeroizing<String>>,
    retry_after: Option<u64>,
}

struct OAuthLogin {
    client: Client,
    authorize_url: Url,
    username: String,
    password: Zeroizing<String>,
    cache_account: String,
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Cross-process coordination (including Windows, where Radar IPC is unavailable).
/// The lock file contains no secrets; the token and cooldown are only in OS keyring.
async fn lock_cache(account: String) -> Result<File> {
    tokio::task::spawn_blocking(move || {
        let path = crate::cache::default_cache_path()?.with_file_name(format!("{account}.lock"));
        let parent = path
            .parent()
            .ok_or_else(|| anyhow!("OpenShift cache yolu geçersiz"))?;
        std::fs::create_dir_all(parent)
            .map_err(|_| anyhow!("OpenShift cache klasörü açılamadı"))?;
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).write(true).read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(path)
            .map_err(|_| anyhow!("OpenShift OAuth cache kilidi açılamadı"))?;
        let deadline = Instant::now() + Duration::from_secs(35);
        loop {
            match fs2::FileExt::try_lock_exclusive(&file) {
                Ok(()) => return Ok(file),
                Err(e)
                    if e.raw_os_error() == fs2::lock_contended_error().raw_os_error()
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => bail!("OpenShift OAuth cache kilidi alınamadı"),
            }
        }
    })
    .await
    .map_err(|_| anyhow!("OpenShift OAuth cache görevi başarısız"))?
}

fn load_token_state(entry: &keyring::Entry) -> Result<TokenState> {
    match entry.get_password() {
        Ok(value) => serde_json::from_str(&Zeroizing::new(value))
            .map_err(|_| anyhow!("OpenShift OAuth cache kaydı geçersiz")),
        Err(keyring::Error::NoEntry) => Ok(TokenState::default()),
        Err(_) => bail!("OpenShift OAuth OS keyring okunamadı"),
    }
}

fn save_token_state(entry: &keyring::Entry, state: &TokenState) -> Result<()> {
    let value = Zeroizing::new(
        serde_json::to_string(state)
            .map_err(|_| anyhow!("OpenShift OAuth cache kaydı oluşturulamadı"))?,
    );
    entry
        .set_password(&value)
        .map_err(|_| anyhow!("OpenShift OAuth OS keyring yazılamadı"))
}

fn trusted_https(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| anyhow!("OpenShift geçersiz HTTPS URL"))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        bail!("OpenShift OAuth için kullanıcı bilgisi, query veya fragment içermeyen HTTPS URL gerekli");
    }
    Ok(url)
}

pub(crate) fn validate_oauth_config(cfg: &ServiceEndpoint) -> Result<()> {
    let oauth = cfg
        .openshift_oauth
        .as_ref()
        .ok_or_else(|| anyhow!("OpenShift OAuth yapılandırması eksik"))?;
    if !cfg.token.is_empty() {
        bail!("OpenShift OAuth ve statik token aynı anda kullanılamaz");
    }
    validate_oauth_urls(
        &cfg.base_url("OpenShift")?,
        &oauth.authorize_url,
        cfg.username.as_deref().unwrap_or_default(),
    )?;
    let password = oauth.password(cfg.allow_process_environment != Some(false))?;
    if password.is_empty() {
        bail!("OpenShift OAuth parola boş");
    }
    Ok(())
}

pub(crate) fn validate_oauth_urls(
    api_url: &str,
    authorize_url: &str,
    username: &str,
) -> Result<()> {
    trusted_https(api_url)?;
    if trusted_https(authorize_url)?.path() != "/oauth/authorize" {
        bail!("OpenShift OAuth authorize_url yolu /oauth/authorize olmalı");
    }
    if username.trim().is_empty() || username.contains(':') {
        bail!("OpenShift OAuth kullanıcı adı eksik veya geçersiz");
    }
    Ok(())
}

impl OAuthLogin {
    fn new(
        cfg: &ServiceEndpoint,
        api_base: &str,
        profile: &str,
        network: &crate::config::NetworkConfig,
    ) -> Result<Self> {
        validate_oauth_config(cfg)?;
        let oauth = cfg.openshift_oauth.as_ref().expect("validated");
        let authorize_url = trusted_https(&oauth.authorize_url)?;
        let username = cfg.username.clone().expect("validated");
        let password = oauth.password(cfg.allow_process_environment != Some(false))?;
        // Hash only non-secret identity fields; never persist a password or password hash.
        let mut hash = Sha256::new();
        for part in [
            profile,
            api_base,
            authorize_url.as_str(),
            &username,
            &oauth.password_ref,
        ] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        let cache_account = format!("oc-oauth-{:x}", hash.finalize());
        // Do not inherit allow_invalid_certs, and never follow redirects, even same-origin.
        let mut builder = Client::builder()
            .https_only(true)
            // Corporate proxies/WAFs often answer 403 to requests without a User-Agent.
            .user_agent(concat!("radar-cli/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(network.timeout_seconds.clamp(1, 30)));
        if network.bypass_proxy {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|_| anyhow!("OpenShift güvenli HTTPS istemcisi oluşturulamadı"))?;
        Ok(Self {
            client,
            authorize_url,
            username,
            password,
            cache_account,
        })
    }

    fn token_entry(&self) -> Result<keyring::Entry> {
        keyring::Entry::new("radar", &self.cache_account)
            .map_err(|_| anyhow!("OpenShift OAuth OS keyring açılamadı"))
    }

    async fn token(&self, rejected: Option<&str>) -> Result<Zeroizing<String>> {
        let _lock = lock_cache(self.cache_account.clone()).await?;
        let entry = self.token_entry()?;
        cached_token(&entry, rejected, || self.login()).await
    }

    async fn login(&self) -> Result<Zeroizing<String>> {
        let response = self
            .client
            .get(self.authorize_url.clone())
            .query(&[
                ("client_id", "openshift-challenging-client"),
                ("response_type", "token"),
            ])
            .header("X-CSRF-Token", "1")
            .basic_auth(&self.username, Some(&*self.password))
            .send()
            .await
            .map_err(|_| anyhow!("OpenShift OAuth sunucusuna güvenli bağlantı kurulamadı"))?;
        if response.status() != StatusCode::FOUND {
            bail!(
                "OpenShift OAuth giriş reddedildi (HTTP {}){}; etkileşimli SSO/MFA desteklenmez",
                response.status(),
                rejection_hint(response.headers())
            );
        }
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|h| h.to_str().ok())
            .ok_or_else(|| anyhow!("OpenShift OAuth token yanıtı eksik"))?;
        parse_token_redirect(&self.authorize_url, location)
    }

    async fn read(&self, endpoint: &str, params: &[(&str, &str)]) -> Result<Response> {
        let token = self.token(None).await?;
        let first = self
            .client
            .get(endpoint)
            .bearer_auth(&*token)
            .query(params)
            .send()
            .await
            .map_err(|_| anyhow!("OpenShift API bağlantısı başarısız"))?;
        // A permission failure (403) or network/server error is not a reason to reauthenticate.
        if first.status() != StatusCode::UNAUTHORIZED {
            return check_response(first);
        }
        let next = self.token(Some(&token)).await?;
        let response = self
            .client
            .get(endpoint)
            .bearer_auth(&*next)
            .query(params)
            .send()
            .await
            .map_err(|_| anyhow!("OpenShift API bağlantısı başarısız"))?;
        if response.status() == StatusCode::UNAUTHORIZED {
            self.invalidate(&next, true).await?;
        }
        check_response(response)
    }

    async fn invalidate(&self, rejected: &str, cooldown: bool) -> Result<()> {
        let _lock = lock_cache(self.cache_account.clone()).await?;
        let entry = self.token_entry()?;
        let mut state = load_token_state(&entry)?;
        if state.token.as_deref().map(String::as_str) == Some(rejected) {
            state.token = None;
            state.retry_after = cooldown.then(|| unix_seconds() + 90);
            save_token_state(&entry, &state)?;
        }
        Ok(())
    }

    async fn write(&self, endpoint: &str, body: &Value) -> Result<Value> {
        let token = self.token(None).await?;
        let response = self
            .client
            .patch(endpoint)
            .bearer_auth(&*token)
            .header("Content-Type", "application/strategic-merge-patch+json")
            .json(body)
            .send()
            .await
            .map_err(|_| {
                anyhow!(
                    "OpenShift Rollout bağlantısı başarısız; otomatik olarak tekrar gönderilmedi"
                )
            })?;
        if response.status() == StatusCode::UNAUTHORIZED {
            // Never replay a write. Next explicit call may authenticate normally.
            self.invalidate(&token, false).await?;
        }
        check_response(response)?
            .json()
            .await
            .map_err(|_| anyhow!("OpenShift Rollout geçersiz JSON döndürdü"))
    }
}

async fn cached_token<F, Fut>(
    entry: &keyring::Entry,
    rejected: Option<&str>,
    login: F,
) -> Result<Zeroizing<String>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Zeroizing<String>>>,
{
    let mut state = load_token_state(entry)?;
    if let Some(token) = &state.token {
        if rejected != Some(token.as_str()) {
            return Ok(token.clone());
        }
    }
    if state.retry_after.is_some_and(|t| t > unix_seconds()) {
        bail!("OpenShift OAuth yenilemesi geçici olarak bekletiliyor");
    }
    // Record cooldown before contacting OAuth, so even a killed CLI or a crashed
    // process cannot immediately flood the identity provider with password attempts.
    state.token = None;
    state.retry_after = Some(unix_seconds() + 90);
    save_token_state(entry, &state)?;
    let token = login().await?;
    state.retry_after = None;
    state.token = Some(token.clone());
    save_token_state(entry, &state)?;
    Ok(token)
}

/// Coarse, non-identifying hints to tell a proxy/WAF 403 from an IdP rejection.
/// Only the auth scheme word and the server product token are shown; realms,
/// hostnames, cookies, tokens and redirect targets are never echoed.
fn rejection_hint(headers: &reqwest::header::HeaderMap) -> String {
    let token = |name: &str, stop: &[char]| -> Option<String> {
        let value = headers.get(name)?.to_str().ok()?;
        let word: String = value
            .trim()
            .chars()
            .take_while(|c| !c.is_whitespace() && !stop.contains(c))
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .take(24)
            .collect();
        (!word.is_empty()).then_some(word)
    };
    let mut parts = Vec::new();
    if let Some(v) = token("www-authenticate", &[',']) {
        parts.push(format!("auth-scheme: {v}"));
    }
    if let Some(v) = token("server", &['/']) {
        parts.push(format!("server: {v}"));
    }
    if headers.contains_key("via") {
        parts.push("via: proxy".to_string());
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" [{}]", parts.join("; "))
    }
}

fn check_response(response: Response) -> Result<Response> {
    if !response.status().is_success() {
        let status = response.status();
        return Err(crate::client::HttpStatusError::new(
            status.as_u16(),
            format!("OpenShift HTTP {status}"),
        )
        .into());
    }
    Ok(response)
}

fn parse_token_redirect(authorize: &Url, location: &str) -> Result<Zeroizing<String>> {
    let mut redirect = authorize
        .join(location)
        .map_err(|_| anyhow!("OpenShift OAuth token yönlendirmesi geçersiz"))?;
    if redirect.origin() != authorize.origin()
        || redirect.path() != "/oauth/token/implicit"
        || !redirect.username().is_empty()
        || redirect.password().is_some()
        || redirect.query().is_some()
    {
        bail!("OpenShift OAuth beklenmeyen token yönlendirmesi");
    }
    let fragment = Zeroizing::new(redirect.fragment().unwrap_or_default().to_string());
    redirect.set_fragment(None);
    redirect.set_query(Some(&fragment));
    let mut result = None;
    for (key, val) in redirect.query_pairs() {
        if key == "error" {
            bail!("OpenShift OAuth giriş reddedildi");
        }
        if key == "access_token" {
            if val.is_empty() || result.is_some() {
                bail!("OpenShift OAuth token yanıtı geçersiz");
            }
            result = Some(Zeroizing::new(val.into_owned()));
        }
    }
    result.ok_or_else(|| anyhow!("OpenShift OAuth token yanıtı eksik"))
}

#[async_trait]
impl<'a> ServiceTool for OpenShiftClient<'a> {
    fn tool_specs() -> Vec<McpToolSpec> {
        vec![
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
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
                effect: crate::tools::McpEffect::RemoteRead,
                name: "oc_logs",
                description: "Belirtilen OpenShift pod'unun son log satırlarını getirir (4 MiB sınırı aşılırsa açık hata; tail değerini azaltın).",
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
                effect: crate::tools::McpEffect::ExternalWrite,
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

    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn token_redirect_is_never_followed_or_accepted_from_a_different_origin() {
        let base = Url::parse("https://oauth.example.invalid/oauth/authorize").unwrap();
        assert_eq!(
            parse_token_redirect(
                &base,
                "/oauth/token/implicit#access_token=sha256~fake&expires_in=3600"
            )
            .unwrap()
            .as_str(),
            "sha256~fake"
        );
        for redirect in [
            "https://evil.example.invalid/oauth/token/implicit#access_token=fake",
            "/login#access_token=fake",
            "/oauth/token/implicit#access_token=fake&access_token=other",
            "/oauth/token/implicit#error=access_denied&access_token=fake",
            "/oauth/token/implicit?access_token=fake",
        ] {
            assert!(parse_token_redirect(&base, redirect).is_err());
        }
    }

    #[test]
    fn validates_only_trusted_https_and_rejects_inline_password() {
        let valid = "https://oauth.example.invalid/oauth/authorize";
        assert!(validate_oauth_urls("https://api.example.invalid:6443", valid, "dev").is_ok());
        for url in [
            "http://oauth.example.invalid/oauth/authorize",
            "https://user:password@oauth.example.invalid/oauth/authorize",
            "https://oauth.example.invalid/oauth/authorize?x=1",
        ] {
            assert!(validate_oauth_urls("https://api.example.invalid", url, "dev").is_err());
        }
        let cfg: ServiceEndpoint = serde_json::from_value(json!({
            "api_url": "https://api.example.invalid", "username": "dev",
            "openshift_oauth": {"authorize_url":valid, "password_ref":"plaintext-forbidden"}
        }))
        .unwrap();
        assert!(validate_oauth_config(&cfg).is_err());
        assert!(!format!("{cfg:?}").contains("plaintext-forbidden"));
    }

    #[tokio::test]
    async fn mock_keyring_reuses_token_and_renews_a_rejected_token_once() {
        let entry =
            keyring::Entry::new_with_credential(Box::new(keyring::mock::MockCredential::default()));
        let calls = AtomicUsize::new(0);
        let login = || async {
            let count = calls.fetch_add(1, Ordering::SeqCst);
            Ok(Zeroizing::new(format!("synthetic-token-{count}")))
        };
        assert_eq!(
            cached_token(&entry, None, login).await.unwrap().as_str(),
            "synthetic-token-0"
        );
        assert_eq!(
            cached_token(&entry, None, login).await.unwrap().as_str(),
            "synthetic-token-0"
        );
        assert_eq!(
            cached_token(&entry, Some("synthetic-token-0"), login)
                .await
                .unwrap()
                .as_str(),
            "synthetic-token-1"
        );
        assert_eq!(
            cached_token(&entry, Some("synthetic-token-0"), login)
                .await
                .unwrap()
                .as_str(),
            "synthetic-token-1"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(cached_token(&entry, Some("synthetic-token-1"), || async {
            Err(anyhow!("synthetic OAuth failure"))
        })
        .await
        .is_err());
        assert!(cached_token(&entry, None, login).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn formats_unix_epoch_and_known_date() {
        assert_eq!(format_unix_rfc3339(0), "1970-01-01T00:00:00Z");
        // 2024-02-29T12:34:56Z (leap day)
        assert_eq!(format_unix_rfc3339(1709210096), "2024-02-29T12:34:56Z");
    }
}
