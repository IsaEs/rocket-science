use crate::cache::{
    cache_key, cache_policy, invalidation_target, service_id, CacheHit, CacheStore, CacheWrite,
};
use crate::config::{CacheConfig, NetworkConfig};
use anyhow::{anyhow, Context, Result};
use reqwest::{Client, Request, RequestBuilder};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Semaphore;

const MAX_CONCURRENT_REQUESTS: usize = 16;
const MAX_RATE_LIMIT_RETRIES: u32 = 3;
const MAX_RETRY_WAIT_SECS: u64 = 30;

/// Trusted HTTP status from the transport, not text found in response bodies.
#[derive(Debug)]
pub(crate) struct HttpStatusError {
    pub status: u16,
    pub retry_after: Option<String>,
    message: String,
}
impl std::fmt::Display for HttpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for HttpStatusError {}

#[cfg(test)]
pub type MockHandler = Arc<dyn Fn(&reqwest::Request) -> (u16, String) + Send + Sync>;

#[derive(Clone)]
pub struct RadarHttp {
    client: Client,
    network: NetworkConfig,
    request_limit: Arc<Semaphore>,
    cache: Option<Arc<CacheStore>>,
    profile: String,
    fresh: bool,
    refreshing: Arc<Mutex<HashSet<String>>>,
    refresh_count: Arc<AtomicUsize>,
    refresh_notify: Arc<tokio::sync::Notify>,
    #[cfg(test)]
    mock: Option<MockHandler>,
}

struct RefreshCounterGuard {
    count: Arc<AtomicUsize>,
    notify: Arc<tokio::sync::Notify>,
}

impl Drop for RefreshCounterGuard {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::AcqRel);
        self.notify.notify_one();
    }
}

impl RadarHttp {
    #[cfg(test)]
    pub fn new(net: &NetworkConfig) -> Result<Self> {
        Self::build(net, None, String::new(), false)
    }

    pub fn new_with_cache(
        net: &NetworkConfig,
        profile: &str,
        cache_config: &CacheConfig,
        fresh: bool,
    ) -> Result<Self> {
        let cache = if cache_config.enabled {
            Some(Arc::new(CacheStore::open_default(
                cache_config.encrypt_at_rest,
            )?))
        } else {
            None
        };
        Self::build(net, cache, profile.to_string(), fresh)
    }

    fn build(
        net: &NetworkConfig,
        cache: Option<Arc<CacheStore>>,
        profile: String,
        fresh: bool,
    ) -> Result<Self> {
        Self::build_with_client(build_reqwest_client(net)?, net, cache, profile, fresh)
    }

    fn build_with_client(
        client: Client,
        network: &NetworkConfig,
        cache: Option<Arc<CacheStore>>,
        profile: String,
        fresh: bool,
    ) -> Result<Self> {
        Ok(Self {
            client,
            network: network.clone(),
            request_limit: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            cache,
            profile,
            fresh,
            refreshing: Arc::new(Mutex::new(HashSet::new())),
            refresh_count: Arc::new(AtomicUsize::new(0)),
            refresh_notify: Arc::new(tokio::sync::Notify::new()),
            #[cfg(test)]
            mock: None,
        })
    }

    #[cfg(test)]
    pub fn with_mock(handler: MockHandler) -> Self {
        Self {
            client: Client::new(),
            network: NetworkConfig {
                accept_invalid_certs: false,
                timeout_seconds: 30,
                bypass_proxy: true,
            },
            request_limit: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            cache: None,
            profile: String::new(),
            fresh: false,
            refreshing: Arc::new(Mutex::new(HashSet::new())),
            refresh_count: Arc::new(AtomicUsize::new(0)),
            refresh_notify: Arc::new(tokio::sync::Notify::new()),
            mock: Some(handler),
        }
    }

    /// Aynı bağlantı havuzunu kullanan, cache okumasını atlayan bir kopya döner.
    pub fn fresh_copy(&self) -> Self {
        let mut copy = self.clone();
        copy.fresh = true;
        copy
    }

    /// Exact worklog calls must never follow redirects or read stale cache.
    /// Keep the configured TLS/proxy/timeout behavior and shared request limit.
    pub(crate) fn exact_worklog_copy(&self) -> Result<Self> {
        let mut copy = self.fresh_copy();
        copy.client = build_reqwest_client_policy(&self.network, false)?;
        copy.cache = None;
        Ok(copy)
    }

    pub(crate) fn network_config(&self) -> &NetworkConfig {
        &self.network
    }

    pub(crate) fn profile_name(&self) -> &str {
        &self.profile
    }

    pub fn get(&self, url: &str) -> RequestBuilder {
        self.client.get(url)
    }

    pub fn post(&self, url: &str) -> RequestBuilder {
        self.client.post(url)
    }

    pub fn put(&self, url: &str) -> RequestBuilder {
        self.client.put(url)
    }

    pub fn patch(&self, url: &str) -> RequestBuilder {
        self.client.patch(url)
    }

    pub fn delete(&self, url: &str) -> RequestBuilder {
        self.client.delete(url)
    }

    /// Executes a request and parses JSON, surfacing HTTP status and response body on failure.
    pub async fn send_json(&self, req: RequestBuilder, service: &str) -> Result<Value> {
        let (text, stale) = self.send_text_with_cache_state(req, service).await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        let mut value = serde_json::from_str::<Value>(&text)
            .with_context(|| format!("{service} API geçersiz JSON döndürdü"))?;
        if stale {
            if let Value::Object(object) = &mut value {
                object.insert(
                    "_radar_cache".to_string(),
                    serde_json::json!({ "status": "stale" }),
                );
            }
        }
        Ok(value)
    }

    /// Executes a request and returns raw response text, surfacing HTTP status and body on failure.
    pub async fn send_text(&self, req: RequestBuilder, service: &str) -> Result<String> {
        self.send_text_with_cache_state(req, service)
            .await
            .map(|(body, _)| body)
    }

    async fn send_text_with_cache_state(
        &self,
        req: RequestBuilder,
        service: &str,
    ) -> Result<(String, bool)> {
        let request = req
            .build()
            .with_context(|| format!("{service} isteği oluşturulamadı"))?;
        let method = request.method().as_str().to_string();
        let path = request.url().path().to_string();
        let url = request.url().as_str().to_string();
        let service_key = service_id(service).to_string();
        // Jenkins job names can look like other APIs' paths, and build state must be live.
        let policy = cache_policy(&method, &path)
            .filter(|_| service_key != "jenkins" && !path.ends_with("/query/service"));
        let cache_key = policy
            .as_ref()
            .map(|_| cache_key(&self.profile, &service_key, &url));
        let generation = if cache_key.is_some() {
            self.cache
                .as_ref()
                .map(|cache| cache.generation())
                .transpose()?
        } else {
            None
        };

        if !self.fresh {
            if let (Some(cache), Some(key)) = (&self.cache, cache_key.as_deref()) {
                match cache.get(key, &self.profile)? {
                    CacheHit::Fresh(body) => {
                        return Ok((
                            String::from_utf8(body).context("Cache yanıtı UTF-8 değil")?,
                            false,
                        ));
                    }
                    CacheHit::Stale(body) => {
                        self.schedule_refresh(request.try_clone(), key, service, policy)?;
                        eprintln!(
                            "Radar: {service} yanıtı stale cache'den veriliyor; arka planda yenileniyor"
                        );
                        return Ok((
                            String::from_utf8(body).context("Cache yanıtı UTF-8 değil")?,
                            true,
                        ));
                    }
                    CacheHit::Miss => {}
                }
            }
        }

        let body = self.send_upstream(request, service).await?;
        if let (Some(cache), Some(key), Some((tier, resource))) =
            (&self.cache, cache_key.as_deref(), policy)
        {
            cache.put_at_generation(
                CacheWrite {
                    key,
                    profile: &self.profile,
                    service: &service_key,
                    resource: &resource,
                    tier,
                    payload: body.as_bytes(),
                },
                generation,
            )?;
        } else if let Some(cache) = &self.cache {
            if let Some((service, fragment)) = invalidation_target(&method, &path) {
                if fragment == "*" {
                    cache.invalidate_service(&self.profile, service)?;
                } else {
                    cache.invalidate_resource(&self.profile, service, &fragment)?;
                }
            }
        }
        Ok((body, false))
    }

    fn schedule_refresh(
        &self,
        request: Option<Request>,
        key: &str,
        service: &str,
        policy: Option<(crate::cache::CacheTier, String)>,
    ) -> Result<()> {
        let Some(request) = request else {
            return Ok(());
        };
        let mut refreshing = self
            .refreshing
            .lock()
            .map_err(|_| anyhow!("Cache yenileme kilidi kullanılamıyor"))?;
        if !refreshing.insert(key.to_string()) {
            return Ok(());
        }
        drop(refreshing);

        let http = self.clone();
        let key = key.to_string();
        let service = service.to_string();
        let generation = self
            .cache
            .as_ref()
            .map(|cache| cache.generation())
            .transpose()?;
        let refresh_guard = RefreshCounterGuard {
            count: Arc::clone(&self.refresh_count),
            notify: Arc::clone(&self.refresh_notify),
        };
        self.refresh_count.fetch_add(1, Ordering::AcqRel);
        tokio::spawn(async move {
            let _refresh_guard = refresh_guard;
            match http.send_upstream(request, &service).await {
                Ok(body) => {
                    if let (Some(cache), Some((tier, resource))) = (&http.cache, policy) {
                        if let Err(err) = cache.put_at_generation(
                            CacheWrite {
                                key: &key,
                                profile: &http.profile,
                                service: service_id(&service),
                                resource: &resource,
                                tier,
                                payload: body.as_bytes(),
                            },
                            generation,
                        ) {
                            eprintln!("Radar cache yenilemesi başarısız: {err:#}");
                        }
                    }
                }
                Err(err) => eprintln!("Radar cache arka plan yenilemesi başarısız: {err:#}"),
            }
            match http.refreshing.lock() {
                Ok(mut refreshing) => {
                    refreshing.remove(&key);
                }
                Err(_) => eprintln!("Radar cache yenileme kilidi kullanılamıyor"),
            }
        });
        Ok(())
    }

    pub async fn wait_for_cache_refreshes(&self) -> Result<()> {
        loop {
            let notified = self.refresh_notify.notified();
            if self.refresh_count.load(Ordering::Acquire) == 0 {
                return Ok(());
            }
            notified.await;
        }
    }

    async fn send_upstream(&self, request: Request, service: &str) -> Result<String> {
        let _permit = self
            .request_limit
            .acquire()
            .await
            .context("HTTP eşzamanlılık izni alınamadı")?;

        // Rate limits (429) mean the server did nothing, so a read can simply wait and retry.
        let retryable = matches!(request.method().as_str(), "GET" | "HEAD");
        let mut attempt = 0;
        loop {
            let current = match request.try_clone() {
                Some(copy) if retryable && attempt < MAX_RATE_LIMIT_RETRIES => copy,
                // Writes and streamed bodies are sent once; passing the limit disables retry.
                _ => {
                    return self
                        .execute_once(request, service, MAX_RATE_LIMIT_RETRIES)
                        .await
                        .map(|(body, _)| body);
                }
            };
            match self.execute_once(current, service, attempt).await? {
                (body, None) => return Ok(body),
                (_, Some(wait)) => {
                    attempt += 1;
                    eprintln!(
                        "Radar: {service} istek sınırına takıldı (429); {} sn sonra yeniden denenecek ({attempt}/{MAX_RATE_LIMIT_RETRIES})",
                        wait.as_secs().max(1)
                    );
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    /// Sends one request. A retryable 429 returns `Ok((_, Some(wait)))` instead of failing.
    async fn execute_once(
        &self,
        request: Request,
        service: &str,
        attempt: u32,
    ) -> Result<(String, Option<Duration>)> {
        #[cfg(test)]
        if let Some(handler) = &self.mock {
            let (status_code, body) = handler(&request);
            if status_code == 429 && attempt < MAX_RATE_LIMIT_RETRIES && is_read(&request) {
                return Ok((String::new(), Some(backoff(attempt, None))));
            }
            if !(200..300).contains(&status_code) {
                return Err(HttpStatusError {
                    status: status_code,
                    retry_after: None,
                    message: format!("{service} HTTP {status_code}: {}", short_error_body(&body)),
                }
                .into());
            }
            return Ok((body, None));
        }

        let reads = is_read(&request);
        let resp = self
            .client
            .execute(request)
            .await
            .with_context(|| format!("{service} isteği gönderilemedi"))?;
        let status = resp.status();
        let has_retry_header = resp.headers().contains_key(reqwest::header::RETRY_AFTER);
        let retry_header = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| {
                !v.is_empty()
                    && v.len() <= 80
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b" ,:-".contains(&b))
            })
            .map(str::to_string)
            .or_else(|| has_retry_header.then(|| "unrecognized".to_string()));
        let retry_after = retry_header.as_deref().and_then(|v| v.parse::<u64>().ok());
        // Never truncate a server's longer cooldown or guess an HTTP-date.
        // Propagate the header to the caller when it cannot fit the read retry budget.
        if status.as_u16() == 429
            && reads
            && attempt < MAX_RATE_LIMIT_RETRIES
            && (retry_header.is_none()
                || retry_after.is_some_and(|secs| secs <= MAX_RETRY_WAIT_SECS))
        {
            return Ok((String::new(), Some(backoff(attempt, retry_after))));
        }
        let body = resp
            .text()
            .await
            .with_context(|| format!("{service} yanıtı okunamadı"))?;

        if !status.is_success() {
            let wait = if status.as_u16() == 429 {
                retry_header
                    .as_ref()
                    .map(|v| format!(" [Retry-After: {v}]"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            return Err(HttpStatusError {
                status: status.as_u16(),
                retry_after: retry_header,
                message: format!("{service} HTTP {status}: {}{wait}", short_error_body(&body)),
            }
            .into());
        }

        Ok((body, None))
    }
}

fn is_read(request: &Request) -> bool {
    matches!(request.method().as_str(), "GET" | "HEAD")
}

/// Waits for `Retry-After` seconds when the server sent it, else 1 s, 2 s, 4 s…, at most 30 s.
fn backoff(attempt: u32, retry_after: Option<u64>) -> Duration {
    if cfg!(test) {
        return Duration::from_millis(1);
    }
    let secs = retry_after.unwrap_or(1u64 << attempt.min(5));
    Duration::from_secs(secs.clamp(1, MAX_RETRY_WAIT_SECS))
}

/// Error text for a failed response: HTML error pages (proxies, Jira's 429 page)
/// shrink to their title instead of dumping markup; anything else is cut short.
fn short_error_body(body: &str) -> String {
    let trimmed = body.trim_start();
    let lower = trimmed.get(..15).unwrap_or(trimmed).to_ascii_lowercase();
    if lower.starts_with("<!doctype") || lower.starts_with("<html") {
        let title = trimmed
            .to_ascii_lowercase()
            .find("<title>")
            .and_then(|start| {
                let rest = &trimmed[start + 7..];
                rest.to_ascii_lowercase()
                    .find("</title>")
                    .map(|end| rest[..end].trim().to_string())
            });
        return title.unwrap_or_else(|| "HTML yanıtı".to_string());
    }
    trimmed.chars().take(400).collect()
}

#[derive(Default)]
pub struct HttpClientPool {
    clients: Mutex<HashMap<NetworkConfig, Client>>,
}

impl HttpClientPool {
    fn client(&self, network: &NetworkConfig) -> Result<Client> {
        let mut clients = self
            .clients
            .lock()
            .map_err(|_| anyhow!("HTTP client pool lock is poisoned"))?;
        if let Some(client) = clients.get(network) {
            return Ok(client.clone());
        }
        let client = build_reqwest_client(network)?;
        clients.insert(network.clone(), client.clone());
        Ok(client)
    }

    #[cfg(test)]
    pub fn len(&self) -> Result<usize> {
        self.clients
            .lock()
            .map(|clients| clients.len())
            .map_err(|_| anyhow!("HTTP client pool lock is poisoned"))
    }
}

fn build_reqwest_client(net: &NetworkConfig) -> Result<Client> {
    build_reqwest_client_policy(net, true)
}

fn build_reqwest_client_policy(net: &NetworkConfig, redirects: bool) -> Result<Client> {
    let mut builder = Client::builder()
        .timeout(Duration::from_secs(net.timeout_seconds))
        .danger_accept_invalid_certs(net.accept_invalid_certs)
        .pool_max_idle_per_host(10)
        .tcp_nodelay(true)
        .gzip(true)
        .brotli(true)
        .user_agent(concat!("radar-cli/", env!("CARGO_PKG_VERSION")));

    if !redirects {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    if net.bypass_proxy {
        builder = builder.no_proxy();
    }
    Ok(builder.build()?)
}

pub fn build_http_client_with_cache(
    net: &NetworkConfig,
    profile: &str,
    cache: &CacheConfig,
    fresh: bool,
) -> Result<RadarHttp> {
    RadarHttp::new_with_cache(net, profile, cache, fresh)
}

pub fn build_http_client_with_pool(
    net: &NetworkConfig,
    profile: &str,
    cache_config: &CacheConfig,
    fresh: bool,
    pool: &HttpClientPool,
) -> Result<RadarHttp> {
    let cache = if cache_config.enabled {
        Some(Arc::new(CacheStore::open_default(
            cache_config.encrypt_at_rest,
        )?))
    } else {
        None
    };
    RadarHttp::build_with_client(pool.client(net)?, net, cache, profile.to_string(), fresh)
}

static SHARED_HTTP_CLIENT_POOL: OnceLock<HttpClientPool> = OnceLock::new();

pub fn build_http_client_with_shared_pool(
    net: &NetworkConfig,
    profile: &str,
    cache_config: &CacheConfig,
    fresh: bool,
) -> Result<RadarHttp> {
    let pool = SHARED_HTTP_CLIENT_POOL.get_or_init(HttpClientPool::default);
    build_http_client_with_pool(net, profile, cache_config, fresh, pool)
}

/// Appends `suffix` (e.g. `"/api"`) only if `base` does not already end with it.
pub fn normalize_api_base(base: &str, suffix: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    if trimmed.ends_with(suffix) {
        trimmed.to_string()
    } else {
        format!("{trimmed}{suffix}")
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use crate::cache::CacheStore;
    use crate::config::NetworkConfig;
    use std::path::PathBuf;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    fn network() -> NetworkConfig {
        NetworkConfig {
            accept_invalid_certs: false,
            timeout_seconds: 30,
            bypass_proxy: true,
        }
    }

    #[test]
    fn shared_client_pool_reuses_clients_for_matching_network_settings() {
        let pool = HttpClientPool::default();
        let network = network();
        let _first = pool.client(&network).unwrap();
        let _second = pool.client(&network).unwrap();
        assert_eq!(pool.len().unwrap(), 1);
    }

    fn temporary_cache_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "radar-http-cache-{name}-{}.redb",
            std::process::id()
        ))
    }

    fn remove_cache_files(path: &PathBuf) {
        let _ = std::fs::remove_file(path);
        let mut lock_name = path.as_os_str().to_os_string();
        lock_name.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock_name));
    }

    async fn serve_json_requests(listener: TcpListener, count: usize) {
        for value in 1..=count {
            let (stream, _) = listener.accept().await.unwrap();
            let (read_half, mut writer) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap() > 0 && line != "\r\n" && line != "\n" {
                line.clear();
            }
            let body = format!(r#"{{"value":{value}}}"#);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            writer.write_all(response.as_bytes()).await.unwrap();
            writer.flush().await.unwrap();
        }
    }

    #[tokio::test]
    async fn cache_hit_is_profile_isolated_and_fresh_forces_network_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_json_requests(listener, 3));
        let path = temporary_cache_path("profile");
        let cache = Arc::new(CacheStore::open(&path, false).unwrap());
        let prod =
            RadarHttp::build(&network(), Some(Arc::clone(&cache)), "prod".into(), false).unwrap();
        let uat =
            RadarHttp::build(&network(), Some(Arc::clone(&cache)), "uat".into(), false).unwrap();
        let fresh = RadarHttp::build(&network(), Some(cache), "prod".into(), true).unwrap();
        let url = format!("http://{address}/rest/api/2/search?jql=project%3DCORE");

        assert_eq!(
            prod.send_json(prod.get(&url), "Jira").await.unwrap()["value"],
            1
        );
        assert_eq!(
            prod.send_json(prod.get(&url), "Jira").await.unwrap()["value"],
            1
        );
        assert_eq!(
            uat.send_json(uat.get(&url), "Jira").await.unwrap()["value"],
            2
        );
        assert_eq!(
            fresh.send_json(fresh.get(&url), "Jira").await.unwrap()["value"],
            3
        );
        server.await.unwrap();
        drop((prod, uat, fresh));
        remove_cache_files(&path);
    }

    #[tokio::test]
    async fn stale_content_is_marked_and_refreshed_in_background() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_json_requests(listener, 2));
        let path = temporary_cache_path("swr");
        let cache = Arc::new(CacheStore::open(&path, false).unwrap());
        let http =
            RadarHttp::build(&network(), Some(Arc::clone(&cache)), "prod".into(), false).unwrap();
        let url = format!("http://{address}/rest/api/content/42");
        assert_eq!(
            http.send_json(http.get(&url), "Confluence").await.unwrap()["value"],
            1
        );
        let key = cache_key("prod", "confluence", &url);
        cache
            .set_entry_age(&key, crate::cache::CacheTier::Content.ttl_seconds().0 + 1)
            .unwrap();

        let stale = http.send_json(http.get(&url), "Confluence").await.unwrap();
        assert_eq!(stale["value"], 1);
        assert_eq!(stale["_radar_cache"]["status"], "stale");
        http.wait_for_cache_refreshes().await.unwrap();
        assert_eq!(
            http.send_json(http.get(&url), "Confluence").await.unwrap()["value"],
            2
        );
        server.await.unwrap();
        drop((http, cache));
        remove_cache_files(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_api_base;

    #[test]
    fn normalize_api_base_avoids_duplicate_suffix() {
        assert_eq!(
            normalize_api_base("https://graylog.local/", "/api"),
            "https://graylog.local/api"
        );
        assert_eq!(
            normalize_api_base("https://graylog.local/api/", "/api"),
            "https://graylog.local/api"
        );
        assert_eq!(
            normalize_api_base("https://fortify.local/ssc", "/api/v1"),
            "https://fortify.local/ssc/api/v1"
        );
        assert_eq!(
            normalize_api_base("https://fortify.local/ssc/api/v1", "/api/v1"),
            "https://fortify.local/ssc/api/v1"
        );
    }

    #[test]
    fn html_error_pages_shrink_to_their_title() {
        let page = "<!doctype html><html><head><title>HTTP Status 429 – Too Many Requests</title><style>body{}</style></head><body>x</body></html>";
        assert_eq!(
            super::short_error_body(page),
            "HTTP Status 429 – Too Many Requests"
        );
        assert_eq!(super::short_error_body("plain text"), "plain text");
        assert_eq!(
            super::short_error_body("<html>no title</html>"),
            "HTML yanıtı"
        );
    }

    #[tokio::test]
    async fn reads_retry_on_429_and_then_succeed() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let http = super::RadarHttp::with_mock(std::sync::Arc::new(move |_| {
            if seen.fetch_add(1, Ordering::SeqCst) < 2 {
                (429, "<html><title>Too Many Requests</title></html>".into())
            } else {
                (200, "{\"ok\":true}".into())
            }
        }));
        let value = http
            .send_json(http.get("http://jira.local/x"), "Jira")
            .await
            .unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn persistent_429_gives_a_short_error_and_writes_are_not_retried() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let http = super::RadarHttp::with_mock(std::sync::Arc::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            (429, "<html><title>Too Many Requests</title></html>".into())
        }));
        let error = http
            .send_json(http.get("http://jira.local/x"), "Jira")
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(error, "Jira HTTP 429: Too Many Requests");
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        calls.store(0, Ordering::SeqCst);
        assert!(http
            .send_json(http.post("http://jira.local/x"), "Jira")
            .await
            .is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
