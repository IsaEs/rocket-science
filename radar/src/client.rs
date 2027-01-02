use crate::cache::{
    cache_key, cache_policy, invalidation_target, service_id, CacheHit, CacheStore, CacheWrite,
};
use crate::config::{CacheConfig, NetworkConfig};
use crate::read_control::{check as check_read_control, ReadControl};
use anyhow::{anyhow, Context, Result};
use reqwest::{Client, Request, RequestBuilder, Response};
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
/// `--json` reports the status in the error envelope (`error_envelope` in main.rs). The message
/// still starts with `<service> HTTP <status>` for people and for a TED that predates it.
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

impl HttpStatusError {
    pub(crate) fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            retry_after: None,
            message: message.into(),
        }
    }
}

#[cfg(test)]
pub type MockHandler = Arc<dyn Fn(&reqwest::Request) -> (u16, String) + Send + Sync>;

/// Per-client transport diagnostics. The caller owns the destination.
/// No raw request/response/settings objects are exposed. Failure detail is
/// exactly the existing formatted error (which may contain legacy shortened
/// response text); future destinations must not assume it is sanitized.
pub(crate) enum HttpDiagnostic<'a> {
    StaleCache {
        service: &'a str,
    },
    CacheRefreshWriteFailed {
        detail: &'a str,
    },
    CacheRefreshUpstreamFailed {
        detail: &'a str,
    },
    CacheRefreshLockFailed,
    RateLimitedRetry {
        service: &'a str,
        wait_seconds: u64,
        attempt: u32,
        max_attempts: u32,
    },
}

impl std::fmt::Display for HttpDiagnostic<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::StaleCache { service } => write!(
                f, "Radar: {service} yanıtı stale cache'den veriliyor; arka planda yenileniyor"
            ),
            Self::CacheRefreshWriteFailed { detail } => write!(
                f, "Radar cache yenilemesi başarısız: {detail}"
            ),
            Self::CacheRefreshUpstreamFailed { detail } => write!(
                f, "Radar cache arka plan yenilemesi başarısız: {detail}"
            ),
            Self::CacheRefreshLockFailed => f.write_str("Radar cache yenileme kilidi kullanılamıyor"),
            Self::RateLimitedRetry { service, wait_seconds, attempt, max_attempts } => write!(
                f, "Radar: {service} istek sınırına takıldı (429); {wait_seconds} sn sonra yeniden denenecek ({attempt}/{max_attempts})"
            ),
        }
    }
}

pub(crate) trait HttpDiagnosticSink: Send + Sync {
    /// Do not retain borrowed event data. Delivery is synchronous, as was
    /// stderr output before injection. No I/O result changes request outcomes.
    fn emit(&self, event: HttpDiagnostic<'_>);
}

#[cfg(test)]
fn discard_diagnostics() -> Arc<dyn HttpDiagnosticSink> {
    struct Discard;
    impl HttpDiagnosticSink for Discard {
        fn emit(&self, _: HttpDiagnostic<'_>) {}
    }
    Arc::new(Discard)
}

#[cfg(test)]
#[derive(Default)]
struct RecordingDiagnostics(Mutex<Vec<String>>);

#[cfg(test)]
impl HttpDiagnosticSink for RecordingDiagnostics {
    fn emit(&self, event: HttpDiagnostic<'_>) {
        self.0.lock().unwrap().push(event.to_string());
    }
}

#[derive(Clone)]
pub struct RadarHttp {
    client: Client,
    network: NetworkConfig,
    diagnostics: Arc<dyn HttpDiagnosticSink>,
    request_limit: Arc<Semaphore>,
    cache: Option<Arc<CacheStore>>,
    profile: String,
    fresh: bool,
    refresh: Arc<RefreshState>,
    #[cfg(test)]
    mock: Option<MockHandler>,
}

// All refresh bookkeeping belongs to one configured HTTP client. A
// cloned/fresh/exact variant sees the same state; an independently built
// client has a distinct owner even when it reuses the reqwest pool. This
// groups the existing bookkeeping; it does not yet own spawned task handles
// or change cancellation/flush behavior.
#[derive(Default)]
struct RefreshState {
    keys: Mutex<HashSet<String>>,
    pending: AtomicUsize,
    notify: tokio::sync::Notify,
}

impl RefreshState {
    fn claim(
        self: &Arc<Self>,
        key: &str,
        diagnostics: &Arc<dyn HttpDiagnosticSink>,
    ) -> Result<Option<RefreshClaim>> {
        let mut keys = self
            .keys
            .lock()
            .map_err(|_| anyhow!("Cache yenileme kilidi kullanılamıyor"))?;
        if !keys.insert(key.to_owned()) {
            return Ok(None);
        }
        Ok(Some(RefreshClaim {
            owner: self.clone(),
            key: key.to_owned(),
            diagnostics: diagnostics.clone(),
            counted: None,
        }))
    }

    fn begin(self: &Arc<Self>) -> RefreshCounterGuard {
        let guard = RefreshCounterGuard {
            owner: self.clone(),
        };
        self.pending.fetch_add(1, Ordering::AcqRel);
        guard
    }

    /// Wait until the existing counted refreshes are idle. This is an
    /// observation, not closure of admission: a new refresh may still begin.
    /// Register before observing the count so the final notification cannot
    /// be lost between checking and awaiting.
    async fn wait_idle(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.pending.load(Ordering::Acquire) == 0 {
                return;
            }
            notified.await;
        }
    }
}

struct RefreshCounterGuard {
    owner: Arc<RefreshState>,
}

impl Drop for RefreshCounterGuard {
    fn drop(&mut self) {
        // On the transition to idle, wake every registered observer.
        // notify_one could leave another waiter asleep indefinitely.
        if self.owner.pending.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.owner.notify.notify_waiters();
        }
    }
}

/// Own the dedup key from insertion through task completion. Generation
/// failure and cancellation drop the claim too. The pending count starts
/// only after generation succeeds, just as before.
struct RefreshClaim {
    owner: Arc<RefreshState>,
    key: String,
    diagnostics: Arc<dyn HttpDiagnosticSink>,
    counted: Option<RefreshCounterGuard>,
}

impl RefreshClaim {
    fn prepare(
        mut self,
        generation: impl FnOnce() -> Result<Option<u64>>,
    ) -> Result<(Self, Option<u64>)> {
        let generation = generation()?;
        self.counted = Some(self.owner.begin());
        Ok((self, generation))
    }
}

impl Drop for RefreshClaim {
    fn drop(&mut self) {
        match self.owner.keys.lock() {
            Ok(mut keys) => {
                keys.remove(&self.key);
            }
            Err(_) => self
                .diagnostics
                .emit(HttpDiagnostic::CacheRefreshLockFailed),
        }
        // A waiter sees a completed count only after the dedup key was
        // released (the existing normal completion order).
        drop(self.counted.take());
    }
}

impl RadarHttp {
    #[cfg(test)]
    pub fn new(net: &NetworkConfig) -> Result<Self> {
        Self::build(net, None, String::new(), false, discard_diagnostics())
    }

    pub fn new_with_cache(
        net: &NetworkConfig,
        profile: &str,
        cache_config: &CacheConfig,
        fresh: bool,
        diagnostics: Arc<dyn HttpDiagnosticSink>,
    ) -> Result<Self> {
        let cache = if cache_config.enabled {
            Some(Arc::new(CacheStore::open_default(
                cache_config.encrypt_at_rest,
            )?))
        } else {
            None
        };
        Self::build(net, cache, profile.to_string(), fresh, diagnostics)
    }

    fn build(
        net: &NetworkConfig,
        cache: Option<Arc<CacheStore>>,
        profile: String,
        fresh: bool,
        diagnostics: Arc<dyn HttpDiagnosticSink>,
    ) -> Result<Self> {
        Self::build_with_client(
            build_reqwest_client(net)?,
            net,
            cache,
            profile,
            fresh,
            diagnostics,
        )
    }

    fn build_with_client(
        client: Client,
        network: &NetworkConfig,
        cache: Option<Arc<CacheStore>>,
        profile: String,
        fresh: bool,
        diagnostics: Arc<dyn HttpDiagnosticSink>,
    ) -> Result<Self> {
        Ok(Self {
            client,
            network: network.clone(),
            diagnostics,
            request_limit: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            cache,
            profile,
            fresh,
            refresh: Arc::new(RefreshState::default()),
            #[cfg(test)]
            mock: None,
        })
    }

    #[cfg(test)]
    pub fn with_mock(handler: MockHandler) -> Self {
        Self::with_mock_and_diagnostics(handler, discard_diagnostics())
    }

    #[cfg(test)]
    fn with_mock_and_diagnostics(
        handler: MockHandler,
        diagnostics: Arc<dyn HttpDiagnosticSink>,
    ) -> Self {
        Self {
            client: Client::new(),
            network: NetworkConfig {
                accept_invalid_certs: false,
                timeout_seconds: 30,
                bypass_proxy: true,
            },
            diagnostics,
            request_limit: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            cache: None,
            profile: String::new(),
            fresh: false,
            refresh: Arc::new(RefreshState::default()),
            mock: Some(handler),
        }
    }

    #[cfg(all(test, feature = "configured-read"))]
    #[allow(
        dead_code,
        reason = "configured library fixture, not executable fixture"
    )]
    pub(crate) fn configured_read_mock(
        handler: MockHandler,
        cache: Option<Arc<CacheStore>>,
    ) -> Self {
        let mut client = Self::with_mock(handler).fresh_copy();
        client.cache = cache;
        client.profile = "fixture".into();
        client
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

    /// Positive recovery evidence has a stricter transport boundary than
    /// legacy worklog context/add paths. Only verified HTTPS or literal
    /// loopback HTTP (local fixtures) can produce positive evidence.
    pub(crate) fn exact_worklog_proof_copy(&self, api: &str) -> Result<Self> {
        let url =
            reqwest::Url::parse(api).map_err(|_| anyhow!("Invalid worklog proof endpoint"))?;
        let loopback = url
            .host_str()
            .and_then(|host| {
                host.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .ok()
            })
            .is_some_and(|ip| ip.is_loopback());
        anyhow::ensure!(
            url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && ((url.scheme() == "https" && !self.network.accept_invalid_certs)
                    || (url.scheme() == "http" && loopback))
                && self.network.timeout_seconds > 0,
            "Worklog proof requires verified HTTPS or literal loopback HTTP"
        );
        let mut copy = self.fresh_copy();
        if loopback {
            copy.network.bypass_proxy = true;
        }
        copy.client = build_reqwest_client_policy(&copy.network, false)?;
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
        let (text, stale) = self
            .send_text_with_cache_state(req, service, None, None)
            .await?;
        parse_json_response(&text, stale, service)
    }

    /// Bounded fresh JSON fixture convenience; direct facade sends an absolute deadline. A fresh configured
    /// GET retains the existing generation-guarded cache write, but rejects
    /// over-budget decoded bytes before JSON parsing. Returns decoded input
    /// length for a caller that must budget all search pages cumulatively.
    /// Unlike legacy stdout limits, this may reject large raw/whitespace
    /// input even when the eventual serialized JSON would be small.
    #[cfg(test)]
    pub(crate) async fn send_bounded_fresh_json(
        &self,
        req: RequestBuilder,
        service: &str,
        max_bytes: usize,
    ) -> Result<(Value, usize)> {
        self.send_bounded_fresh_json_until(req, service, max_bytes, None)
            .await
    }

    #[cfg(any(test, feature = "configured-read"))]
    pub(crate) async fn send_bounded_fresh_json_until(
        &self,
        req: RequestBuilder,
        service: &str,
        max_bytes: usize,
        control: Option<&ReadControl>,
    ) -> Result<(Value, usize)> {
        let (text, stale) = self
            .send_text_with_cache_state(req, service, Some(max_bytes), control)
            .await?;
        let bytes = text.len();
        let result = parse_json_response(&text, stale, service);
        check_read_control(control)?;
        Ok((result?, bytes))
    }

    /// Executes a request and returns raw response text, surfacing HTTP status and body on failure.
    pub async fn send_text(&self, req: RequestBuilder, service: &str) -> Result<String> {
        self.send_text_with_cache_state(req, service, None, None)
            .await
            .map(|(body, _)| body)
    }

    /// Logs must be fresh and bounded whether the upstream uses Content-Length,
    /// chunked or compressed transport. This route never reads/writes the cache.
    pub(crate) async fn send_bounded_text(
        &self,
        req: RequestBuilder,
        service: &str,
        max_bytes: usize,
    ) -> Result<String> {
        let request = req
            .build()
            .map_err(|_| anyhow!("{service} isteği oluşturulamadı"))?;
        anyhow::ensure!(
            is_read(&request),
            "Sınırlı metin isteği yalnız okumayı destekler"
        );
        self.send_upstream(request, service, Some(max_bytes), None)
            .await
    }

    /// Worklog reconciliation's read-only POST search is a narrowly scoped
    /// exception to the GET/HEAD bounded reader. Never use it for a write URL.
    /// No cache, redirects (caller uses exact_worklog_copy), or error bodies.
    pub(crate) async fn send_worklog_proof_json(
        &self,
        req: RequestBuilder,
        max_bytes: usize,
    ) -> Result<Value> {
        let request = req
            .header(reqwest::header::CACHE_CONTROL, "no-cache, no-store")
            .build()
            .map_err(|_| anyhow!("Invalid worklog proof request"))?;
        anyhow::ensure!(
            request.method() == reqwest::Method::GET
                || (request.method() == reqwest::Method::POST
                    && request
                        .url()
                        .path()
                        .ends_with("/rest/tempo-timesheets/4/worklogs/search")),
            "Worklog proof may only read",
        );
        // Unlike the generic text reader, positive evidence requires a
        // complete 200 response, never 206 or a pagination/range header.
        // A throttled or failed read remains unknown (no retries here).
        let _permit = self
            .request_limit
            .acquire()
            .await
            .context("Worklog proof connection unavailable")?;
        let response = self
            .client
            .execute(request)
            .await
            .map_err(|_| anyhow!("Worklog proof request unavailable"))?;
        anyhow::ensure!(
            response.status() == reqwest::StatusCode::OK
                && !response
                    .headers()
                    .contains_key(reqwest::header::CONTENT_RANGE)
                && !response.headers().contains_key(reqwest::header::LINK),
            "Worklog proof requires a complete HTTP 200 observation"
        );
        let ages = response.headers().get_all(reqwest::header::AGE);
        let mut ages = ages.iter();
        let fresh_age = ages.next().is_none_or(|age| {
            let value = age.as_bytes();
            !value.is_empty() && value.iter().all(|b| *b == b'0')
        });
        anyhow::ensure!(
            !response.headers().contains_key(reqwest::header::WARNING)
                && fresh_age
                && ages.next().is_none(),
            "Worklog proof refuses aged, ambiguous or warning-bearing responses"
        );
        let text = read_bounded_text(response, "Worklog proof", max_bytes).await?;
        // The log reader preserves lossy UTF-8 for display; evidence must
        // instead fail closed even if a replacement character could match.
        anyhow::ensure!(!text.contains('�'), "Invalid UTF-8 worklog evidence");
        serde_json::from_str::<UniqueJson>(&text)
            .map(|v| v.0)
            .context("Invalid or ambiguous worklog evidence JSON")
    }

    async fn send_text_with_cache_state(
        &self,
        req: RequestBuilder,
        service: &str,
        max_body_bytes: Option<usize>,
        control: Option<&ReadControl>,
    ) -> Result<(String, bool)> {
        check_read_control(control)?;
        let request = req
            .build()
            .with_context(|| format!("{service} isteği oluşturulamadı"))?;
        if let Some(limit) = max_body_bytes {
            // Before any cache operation, including generation lookup.
            // No stale-cache read, refresh scheduling, or write method is
            // eligible for the experimental bounded fresh GET lane.
            anyhow::ensure!(self.fresh, "Sınırlı JSON isteği fresh istemci gerektirir");
            anyhow::ensure!(
                request.method() == reqwest::Method::GET,
                "Sınırlı JSON isteği yalnız GET destekler"
            );
            anyhow::ensure!(limit > 0, body_limit_error(service, limit));
        }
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
                .map(|cache| {
                    cache.generation_checked(control.is_some(), &|| check_read_control(control))
                })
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
                        self.diagnostics
                            .emit(HttpDiagnostic::StaleCache { service });
                        return Ok((
                            String::from_utf8(body).context("Cache yanıtı UTF-8 değil")?,
                            true,
                        ));
                    }
                    CacheHit::Miss => {}
                }
            }
        }

        // Cache generation lookup is synchronous. Recheck before dispatch
        // and before publishing a complete body to the cache.
        check_read_control(control)?;
        let body = self
            .send_upstream(request, service, max_body_bytes, control)
            .await?;
        check_read_control(control)?;
        if let (Some(cache), Some(key), Some((tier, resource))) =
            (&self.cache, cache_key.as_deref(), policy)
        {
            cache.put_at_generation_checked(
                CacheWrite {
                    key,
                    profile: &self.profile,
                    service: &service_key,
                    resource: &resource,
                    tier,
                    payload: body.as_bytes(),
                },
                generation,
                control.is_some(),
                &|| check_read_control(control),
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
        check_read_control(control)?;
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
        let Some(claim) = self.refresh.claim(key, &self.diagnostics)? else {
            return Ok(());
        };
        let http = self.clone();
        let service = service.to_string();
        let (claim, generation) = claim.prepare(|| {
            self.cache
                .as_ref()
                .map(|cache| cache.generation())
                .transpose()
        })?;
        tokio::spawn(async move {
            let claim = claim;
            match http.send_upstream(request, &service, None, None).await {
                Ok(body) => {
                    if let (Some(cache), Some((tier, resource))) = (&http.cache, policy) {
                        if let Err(err) = cache.put_at_generation(
                            CacheWrite {
                                key: &claim.key,
                                profile: &http.profile,
                                service: service_id(&service),
                                resource: &resource,
                                tier,
                                payload: body.as_bytes(),
                            },
                            generation,
                        ) {
                            http.diagnostics
                                .emit(HttpDiagnostic::CacheRefreshWriteFailed {
                                    detail: &format!("{err:#}"),
                                });
                        }
                    }
                }
                Err(err) => http
                    .diagnostics
                    .emit(HttpDiagnostic::CacheRefreshUpstreamFailed {
                        detail: &format!("{err:#}"),
                    }),
            }
        });
        Ok(())
    }

    pub async fn wait_for_cache_refreshes(&self) -> Result<()> {
        self.refresh.wait_idle().await;
        Ok(())
    }

    /// Dedicated Graylog provenance client. Ordinary Graylog and worklog
    /// traffic retain their existing transport policies.
    pub(crate) fn exact_graylog_provenance_copy(&self, api: &str) -> Result<Self> {
        let (_, loopback) = graylog_provenance_endpoint(api, &self.network)?;
        let mut copy = self.fresh_copy();
        if loopback {
            copy.network.bypass_proxy = true;
        }
        copy.client = build_reqwest_client_policy(&copy.network, false)?;
        copy.cache = None;
        Ok(copy)
    }

    /// Complete, fresh, bounded GET observation. Reject an aged or ambiguous
    /// HTTP response before consuming any payload, and never read error bodies.
    pub(crate) async fn send_graylog_provenance_json(&self, req: RequestBuilder) -> Result<Value> {
        let request = req
            .header(reqwest::header::CACHE_CONTROL, "no-cache, no-store")
            .build()
            .map_err(|_| anyhow!("Invalid Graylog provenance request"))?;
        anyhow::ensure!(
            request.method() == reqwest::Method::GET
                && request.url().path().ends_with("/search/universal/absolute"),
            "Graylog provenance requires exact absolute read"
        );
        let _permit = self
            .request_limit
            .acquire()
            .await
            .context("Graylog provenance unavailable")?;
        let response = self
            .client
            .execute(request)
            .await
            .map_err(|_| anyhow!("Graylog provenance request unavailable"))?;
        anyhow::ensure!(
            response.status() == reqwest::StatusCode::OK
                && !response
                    .headers()
                    .contains_key(reqwest::header::CONTENT_RANGE)
                && !response.headers().contains_key(reqwest::header::LINK),
            "Graylog provenance requires a complete HTTP 200 observation"
        );
        let ages = response.headers().get_all(reqwest::header::AGE);
        let mut ages = ages.iter();
        let fresh_age = ages.next().is_none_or(|age| {
            let value = age.as_bytes();
            !value.is_empty() && value.iter().all(|b| *b == b'0')
        });
        anyhow::ensure!(
            !response.headers().contains_key(reqwest::header::WARNING)
                && fresh_age
                && ages.next().is_none(),
            "Graylog provenance refuses aged, ambiguous or warning-bearing responses"
        );
        let text = read_bounded_text(response, "Graylog provenance", 4 * 1024 * 1024).await?;
        anyhow::ensure!(
            !text.contains('�'),
            "Invalid UTF-8 Graylog provenance response"
        );
        serde_json::from_str::<UniqueJson>(&text)
            .map(|v| v.0)
            .map_err(|_| anyhow!("Invalid or ambiguous Graylog provenance JSON"))
    }

    async fn send_upstream(
        &self,
        request: Request,
        service: &str,
        max_body_bytes: Option<usize>,
        control: Option<&ReadControl>,
    ) -> Result<String> {
        let _permit = self
            .request_limit
            .acquire()
            .await
            .context("HTTP eşzamanlılık izni alınamadı")?;

        // Rate limits (429) mean the server did nothing, so a read can simply wait and retry.
        let retryable = matches!(request.method().as_str(), "GET" | "HEAD");
        let mut attempt = 0;
        loop {
            // The configured lane may have waited on a permit or retry
            // cooldown. Never initiate another HTTP read past its deadline.
            check_read_control(control)?;
            let current = match request.try_clone() {
                Some(copy) if retryable && attempt < MAX_RATE_LIMIT_RETRIES => copy,
                // Writes and streamed bodies are sent once; passing the limit disables retry.
                _ => {
                    return self
                        .execute_once(
                            request,
                            service,
                            MAX_RATE_LIMIT_RETRIES,
                            max_body_bytes,
                            control,
                        )
                        .await
                        .map(|(body, _)| body);
                }
            };
            let result = self
                .execute_once(current, service, attempt, max_body_bytes, control)
                .await?;
            check_read_control(control)?;
            match result {
                (body, None) => return Ok(body),
                (_, Some(wait)) => {
                    attempt += 1;
                    self.diagnostics.emit(HttpDiagnostic::RateLimitedRetry {
                        service,
                        wait_seconds: wait.as_secs().max(1),
                        attempt,
                        max_attempts: MAX_RATE_LIMIT_RETRIES,
                    });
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
        max_body_bytes: Option<usize>,
        control: Option<&ReadControl>,
    ) -> Result<(String, Option<Duration>)> {
        check_read_control(control)?;
        #[cfg(test)]
        if let Some(handler) = &self.mock {
            if let Some(control) = control {
                control.mark_dispatch_started();
            }
            let (status_code, body) = handler(&request);
            if status_code == 429 && attempt < MAX_RATE_LIMIT_RETRIES && is_read(&request) {
                return Ok((String::new(), Some(backoff(attempt, None))));
            }
            if !(200..300).contains(&status_code) {
                return Err(HttpStatusError {
                    status: status_code,
                    retry_after: None,
                    message: if max_body_bytes.is_some() {
                        format!("{service} HTTP {status_code}")
                    } else {
                        format!("{service} HTTP {status_code}: {}", short_error_body(&body))
                    },
                }
                .into());
            }
            if let Some(limit) = max_body_bytes {
                anyhow::ensure!(body.len() <= limit, body_limit_error(service, limit));
            }
            return Ok((body, None));
        }

        let reads = is_read(&request);
        check_read_control(control)?;
        if let Some(control) = control {
            control.mark_dispatch_started();
        }
        let result = self.client.execute(request).await;
        check_read_control(control)?;
        let resp = if max_body_bytes.is_some() {
            result.map_err(|_| anyhow!("{service} isteği gönderilemedi"))?
        } else {
            result.with_context(|| format!("{service} isteği gönderilemedi"))?
        };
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
        let body = match (max_body_bytes, status.is_success()) {
            (Some(limit), true) => read_bounded_text(resp, service, limit).await?,
            // Failed log responses may contain secrets or arbitrarily large
            // pages. Keep trusted status/Retry-After, never read their bodies.
            (Some(_), false) => String::new(),
            (None, _) => resp
                .text()
                .await
                .with_context(|| format!("{service} yanıtı okunamadı"))?,
        };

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
                message: if max_body_bytes.is_some() {
                    format!("{service} HTTP {status}{wait}")
                } else {
                    format!("{service} HTTP {status}: {}{wait}", short_error_body(&body))
                },
            }
            .into());
        }

        Ok((body, None))
    }
}

/// Canonical configured endpoint and whether direct loopback transport is
/// required. Metadata lookup verifies the same network policy as capture.
pub(crate) fn graylog_provenance_endpoint(
    api: &str,
    network: &NetworkConfig,
) -> Result<(reqwest::Url, bool)> {
    let url =
        reqwest::Url::parse(api).map_err(|_| anyhow!("Invalid Graylog provenance endpoint"))?;
    let loopback = url
        .host_str()
        .and_then(|host| {
            host.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .ok()
        })
        .is_some_and(|ip| ip.is_loopback());
    anyhow::ensure!(
        url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && ((url.scheme() == "https" && !network.accept_invalid_certs)
                || (url.scheme() == "http" && loopback))
            && network.timeout_seconds > 0,
        "Graylog provenance requires verified HTTPS or literal loopback HTTP"
    );
    Ok((url, loopback))
}

/// Evidence JSON must not use a duplicate key to hide contradictory facts
/// (Value normally accepts the last occurrence). Strict only for proof reads,
/// not the legacy Radar display/parser contract.
struct UniqueJson(Value);
impl<'de> serde::Deserialize<'de> for UniqueJson {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        use serde::de::{self, MapAccess, SeqAccess, Visitor};
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = UniqueJson;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON with unique object keys")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::Bool(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::from(v)))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::from(v)))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| UniqueJson(Value::Number(n)))
                    .ok_or_else(|| E::custom("Invalid evidence number"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::String(v.into())))
            }
            fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::String(v)))
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(UniqueJson(v)) = a.next_element::<UniqueJson>()? {
                    out.push(v)
                }
                Ok(UniqueJson(Value::Array(out)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut out = serde_json::Map::new();
                while let Some((k, UniqueJson(v))) = a.next_entry::<String, UniqueJson>()? {
                    if out.insert(k, v).is_some() {
                        return Err(de::Error::custom("Duplicate evidence field"));
                    }
                }
                Ok(UniqueJson(Value::Object(out)))
            }
        }
        d.deserialize_any(V)
    }
}

fn parse_json_response(text: &str, stale: bool, service: &str) -> Result<Value> {
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    let mut value = serde_json::from_str::<Value>(text)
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

/// Shared post-auth successful-body reader for static and OAuth logs. Reqwest
/// decodes HTTP compression before yielding chunks; enforce the actual byte
/// count, not just the optional advertised length. Radar disables reqwest's
/// charset feature, so preserve its existing lossy UTF-8 text behavior.
pub(crate) async fn read_bounded_text(
    mut response: Response,
    service: &str,
    max_bytes: usize,
) -> Result<String> {
    anyhow::ensure!(
        response
            .content_length()
            .is_none_or(|n| n <= max_bytes as u64),
        body_limit_error(service, max_bytes)
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow!("{service} yanıtı okunamadı"))?
    {
        anyhow::ensure!(
            chunk.len() <= max_bytes.saturating_sub(bytes.len()),
            body_limit_error(service, max_bytes)
        );
        let next = bytes.len() + chunk.len();
        if next > bytes.capacity() {
            // Grow geometrically up to the cap, not beyond it.
            let capacity = next
                .checked_next_power_of_two()
                .unwrap_or(max_bytes)
                .min(max_bytes);
            bytes
                .try_reserve_exact(capacity - bytes.len())
                .map_err(|_| anyhow!("{service} yanıtı bellek sınırı"))?;
        }
        bytes.extend_from_slice(&chunk);
    }
    bounded_lossy_utf8(bytes, service, max_bytes)
}

/// Radar preserves reqwest's lossy UTF-8 semantics, but invalid input may
/// expand to a longer replacement string. Measure that size *before* any
/// second allocation, and reserve at most the allowed decoded byte count.
fn bounded_lossy_utf8(bytes: Vec<u8>, service: &str, max_bytes: usize) -> Result<String> {
    anyhow::ensure!(
        bytes.len() <= max_bytes,
        body_limit_error(service, max_bytes)
    );
    match String::from_utf8(bytes) {
        Ok(valid) => Ok(valid),
        Err(invalid) => {
            let bytes = invalid.as_bytes();
            let mut decoded_len = 0;
            for chunk in bytes.utf8_chunks() {
                let replacement_len = if chunk.invalid().is_empty() {
                    0
                } else {
                    '�'.len_utf8()
                };
                let chunk_len = chunk.valid().len() + replacement_len;
                anyhow::ensure!(
                    chunk_len <= max_bytes.saturating_sub(decoded_len),
                    body_limit_error(service, max_bytes)
                );
                decoded_len += chunk_len;
            }
            let mut text = String::new();
            text.try_reserve_exact(decoded_len)
                .map_err(|_| anyhow!("{service} yanıtı bellek sınırı"))?;
            for chunk in bytes.utf8_chunks() {
                text.push_str(chunk.valid());
                if !chunk.invalid().is_empty() {
                    text.push('�');
                }
            }
            Ok(text)
        }
    }
}

#[derive(Debug)]
pub(crate) struct BoundedBodyError {
    service: String,
    max_bytes: usize,
}
impl std::fmt::Display for BoundedBodyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} yanıtı {} bayt sınırını aştı; tam yanıt okunamadı",
            self.service, self.max_bytes
        )
    }
}
impl std::error::Error for BoundedBodyError {}

fn body_limit_error(service: &str, max_bytes: usize) -> BoundedBodyError {
    BoundedBodyError {
        service: service.to_owned(),
        max_bytes,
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
    clients: Mutex<HashMap<(NetworkConfig, bool), Client>>,
}

impl HttpClientPool {
    fn client(&self, network: &NetworkConfig) -> Result<Client> {
        self.client_with_redirect_policy(network, true)
    }

    fn client_with_redirect_policy(
        &self,
        network: &NetworkConfig,
        redirects: bool,
    ) -> Result<Client> {
        self.client_with_redirect_policy_checked(network, redirects, None)
    }

    fn client_with_redirect_policy_checked(
        &self,
        network: &NetworkConfig,
        redirects: bool,
        control: Option<&ReadControl>,
    ) -> Result<Client> {
        check_read_control(control)?;
        let mut clients = self
            .clients
            .lock()
            .map_err(|_| anyhow!("HTTP client pool lock is poisoned"))?;
        check_read_control(control)?;
        // Never reuse a permissive legacy client for a restricted read.
        let key = (network.clone(), redirects);
        if let Some(client) = clients.get(&key) {
            return Ok(client.clone());
        }
        let client = build_reqwest_client_policy(network, redirects)?;
        check_read_control(control)?;
        clients.insert(key, client.clone());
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
    diagnostics: Arc<dyn HttpDiagnosticSink>,
) -> Result<RadarHttp> {
    RadarHttp::new_with_cache(net, profile, cache, fresh, diagnostics)
}

pub fn build_http_client_with_pool(
    net: &NetworkConfig,
    profile: &str,
    cache_config: &CacheConfig,
    fresh: bool,
    pool: &HttpClientPool,
    diagnostics: Arc<dyn HttpDiagnosticSink>,
) -> Result<RadarHttp> {
    let cache = if cache_config.enabled {
        Some(Arc::new(CacheStore::open_default(
            cache_config.encrypt_at_rest,
        )?))
    } else {
        None
    };
    RadarHttp::build_with_client(
        pool.client(net)?,
        net,
        cache,
        profile.to_string(),
        fresh,
        diagnostics,
    )
}

static SHARED_HTTP_CLIENT_POOL: OnceLock<HttpClientPool> = OnceLock::new();

pub fn build_http_client_with_shared_pool(
    net: &NetworkConfig,
    profile: &str,
    cache_config: &CacheConfig,
    fresh: bool,
    diagnostics: Arc<dyn HttpDiagnosticSink>,
) -> Result<RadarHttp> {
    let pool = SHARED_HTTP_CLIENT_POOL.get_or_init(HttpClientPool::default);
    build_http_client_with_pool(net, profile, cache_config, fresh, pool, diagnostics)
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

/// Fresh-only configured read using the same cache/pool, but distinct
/// no-redirect clients and never minting an encryption key. No new cache
/// authority is introduced.
#[cfg(feature = "configured-read")]
#[allow(
    dead_code,
    reason = "configured library, not the feature-unified binary"
)]
pub(crate) fn build_configured_read_http(
    net: &NetworkConfig,
    profile: &str,
    cache_config: &CacheConfig,
    diagnostics: Arc<dyn HttpDiagnosticSink>,
    owner_pool: Option<&HttpClientPool>,
    control: &ReadControl,
) -> Result<RadarHttp> {
    check_read_control(Some(control))?;
    let cache = if cache_config.enabled {
        Some(Arc::new(CacheStore::open_default_existing_key(
            cache_config.encrypt_at_rest,
            &|| check_read_control(Some(control)),
        )?))
    } else {
        None
    };
    check_read_control(Some(control))?;
    let pool =
        owner_pool.unwrap_or_else(|| SHARED_HTTP_CLIENT_POOL.get_or_init(HttpClientPool::default));
    let client = pool.client_with_redirect_policy_checked(net, false, Some(control))?;
    check_read_control(Some(control))?;
    RadarHttp::build_with_client(client, net, cache, profile.to_string(), true, diagnostics)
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
    fn refresh_state_is_shared_by_client_copies_not_by_independent_clients() {
        let http = RadarHttp::with_mock(Arc::new(|_| panic!("no transport use")));
        let clone = http.clone();
        let fresh = http.fresh_copy();
        let exact = http.exact_worklog_copy().unwrap();
        let other = RadarHttp::with_mock(Arc::new(|_| panic!("no transport use")));
        for copy in [&clone, &fresh, &exact] {
            assert!(Arc::ptr_eq(&http.refresh, &copy.refresh));
        }
        assert!(!Arc::ptr_eq(&http.refresh, &other.refresh));
        http.refresh
            .keys
            .lock()
            .unwrap()
            .insert("fixture-key".to_owned());
        assert!(clone.refresh.keys.lock().unwrap().contains("fixture-key"));
        assert!(other.refresh.keys.lock().unwrap().is_empty());
        let first = http.refresh.begin();
        let second = fresh.refresh.begin();
        assert_eq!(exact.refresh.pending.load(Ordering::Acquire), 2);
        assert_eq!(other.refresh.pending.load(Ordering::Acquire), 0);
        drop(first);
        assert_eq!(clone.refresh.pending.load(Ordering::Acquire), 1);
        drop(second);
        assert_eq!(http.refresh.pending.load(Ordering::Acquire), 0);
    }

    #[tokio::test]
    async fn waiter_and_guard_use_same_owner_without_transport() {
        use std::{
            future::Future,
            task::{Context, Poll, Waker},
        };
        let http = RadarHttp::with_mock(Arc::new(|_| panic!("no transport use")));
        let clone = http.clone();
        let other = RadarHttp::with_mock(Arc::new(|_| panic!("no transport use")));
        let guard = clone.refresh.begin();
        other.wait_for_cache_refreshes().await.unwrap();
        let mut waiter = std::pin::pin!(http.wait_for_cache_refreshes());
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(waiter.as_mut().poll(&mut cx), Poll::Pending));
        drop(guard);
        assert!(matches!(waiter.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
    }

    #[test]
    fn final_refresh_wakes_all_waiters_and_they_recheck_new_work() {
        use std::{
            future::Future,
            task::{Context, Poll, Wake, Waker},
        };

        #[derive(Default)]
        struct WakeCount(AtomicUsize);
        impl Wake for WakeCount {
            fn wake(self: Arc<Self>) {
                self.wake_by_ref();
            }
            fn wake_by_ref(self: &Arc<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let owner = Arc::new(RefreshState::default());
        let one = owner.begin();
        let two = owner.begin();
        let first_count = Arc::new(WakeCount::default());
        let second_count = Arc::new(WakeCount::default());
        let first_waker = Waker::from(first_count.clone());
        let second_waker = Waker::from(second_count.clone());
        let mut first_cx = Context::from_waker(&first_waker);
        let mut second_cx = Context::from_waker(&second_waker);
        let mut first = std::pin::pin!(owner.wait_idle());
        let mut second = std::pin::pin!(owner.wait_idle());

        assert!(matches!(first.as_mut().poll(&mut first_cx), Poll::Pending));
        assert!(matches!(
            second.as_mut().poll(&mut second_cx),
            Poll::Pending
        ));
        drop(one);
        assert_eq!(first_count.0.load(Ordering::SeqCst), 0);
        assert_eq!(second_count.0.load(Ordering::SeqCst), 0);
        drop(two);
        assert_eq!(first_count.0.load(Ordering::SeqCst), 1);
        assert_eq!(second_count.0.load(Ordering::SeqCst), 1);

        // A new refresh begins before the woken observers are polled. They
        // must recheck the count, not treat an old wake as proof of idleness.
        let newer = owner.begin();
        assert!(matches!(first.as_mut().poll(&mut first_cx), Poll::Pending));
        assert!(matches!(
            second.as_mut().poll(&mut second_cx),
            Poll::Pending
        ));
        drop(newer);
        assert_eq!(first_count.0.load(Ordering::SeqCst), 2);
        assert_eq!(second_count.0.load(Ordering::SeqCst), 2);
        assert!(matches!(
            first.as_mut().poll(&mut first_cx),
            Poll::Ready(())
        ));
        assert!(matches!(
            second.as_mut().poll(&mut second_cx),
            Poll::Ready(())
        ));
    }

    #[test]
    fn refresh_claim_releases_key_when_generation_read_fails() {
        let owner = Arc::new(RefreshState::default());
        let diagnostics = discard_diagnostics();
        let claim = owner.claim("fixture", &diagnostics).unwrap().unwrap();
        assert!(owner.claim("fixture", &diagnostics).unwrap().is_none());
        let error = claim
            .prepare(|| Err(anyhow!("synthetic generation failure")))
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "synthetic generation failure");
        assert_eq!(owner.pending.load(Ordering::Acquire), 0);
        assert!(owner.keys.lock().unwrap().is_empty());
        let claim = owner.claim("fixture", &diagnostics).unwrap().unwrap();
        let (claim, generation) = claim.prepare(|| Ok(Some(7))).unwrap();
        assert_eq!(generation, Some(7));
        assert_eq!(owner.pending.load(Ordering::Acquire), 1);
        drop(claim);
        assert!(owner.keys.lock().unwrap().is_empty());
        assert_eq!(owner.pending.load(Ordering::Acquire), 0);
    }

    #[tokio::test]
    async fn refresh_claim_drops_with_unpolled_or_aborted_task() {
        let http = RadarHttp::with_mock(Arc::new(|_| panic!("no transport use")));
        let owner = &http.refresh;
        let prepare = || {
            owner
                .claim("fixture", &http.diagnostics)
                .unwrap()
                .unwrap()
                .prepare(|| Ok(None))
                .unwrap()
                .0
        };
        let claim = prepare();
        let waiting = async move {
            let _claim = claim;
            std::future::pending::<()>().await;
        };
        assert_eq!(owner.pending.load(Ordering::Acquire), 1);
        drop(waiting); // cancellation before the task has been polled
        assert!(owner.keys.lock().unwrap().is_empty());
        assert_eq!(owner.pending.load(Ordering::Acquire), 0);

        let claim = prepare();
        let (started, ready) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _claim = claim;
            started.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        ready.await.unwrap();
        assert!(owner.claim("fixture", &http.diagnostics).unwrap().is_none());
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(owner.keys.lock().unwrap().is_empty());
        assert_eq!(owner.pending.load(Ordering::Acquire), 0);
        http.wait_for_cache_refreshes().await.unwrap();
        drop(prepare()); // the same key can be scheduled again
        assert_eq!(owner.pending.load(Ordering::Acquire), 0);
    }

    #[test]
    fn shared_client_pool_reuses_clients_for_matching_network_settings() {
        let pool = HttpClientPool::default();
        let network = network();
        let _first = pool.client(&network).unwrap();
        let _second = pool.client(&network).unwrap();
        assert_eq!(pool.len().unwrap(), 1);
        let _restricted = pool.client_with_redirect_policy(&network, false).unwrap();
        let _restricted_again = pool.client_with_redirect_policy(&network, false).unwrap();
        assert_eq!(pool.len().unwrap(), 2);
        let _legacy_again = pool.client(&network).unwrap();
        assert_eq!(pool.len().unwrap(), 2);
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
        let prod = RadarHttp::build(
            &network(),
            Some(Arc::clone(&cache)),
            "prod".into(),
            false,
            discard_diagnostics(),
        )
        .unwrap();
        let uat = RadarHttp::build(
            &network(),
            Some(Arc::clone(&cache)),
            "uat".into(),
            false,
            discard_diagnostics(),
        )
        .unwrap();
        let fresh = RadarHttp::build(
            &network(),
            Some(cache),
            "prod".into(),
            true,
            discard_diagnostics(),
        )
        .unwrap();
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
    async fn bounded_fresh_json_preserves_cache_generation_write_and_rejects_other_lanes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(CacheStore::open(&dir.path().join("fixture.redb"), false).unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let race_cache = cache.clone();
        let mut http = RadarHttp::with_mock(Arc::new(move |_| {
            match seen.fetch_add(1, Ordering::SeqCst) {
                0 => (200, r#"{"value":"previous larger cache value"}"#.into()),
                1 => (200, r#"{"value":2}"#.into()),
                2 => (200, r#"{"value":"oversized fixture body"}"#.into()),
                3 => (403, "private refusal fixture".into()),
                4 => {
                    // Deterministic invalidation between generation capture
                    // and publication. A valid response must not revive cache.
                    race_cache.clear().unwrap();
                    (200, r#"{"value":3}"#.into())
                }
                _ => panic!("unexpected request"),
            }
        }));
        http.cache = Some(cache.clone());
        http.profile = "fixture".into();
        let url = "https://jira.invalid/rest/api/2/search";
        let key = cache_key("fixture", "jira", url);
        let cap = r#"{"value":2}"#.len();
        assert_eq!(
            http.send_json(http.get(url), "Jira").await.unwrap()["value"],
            "previous larger cache value"
        );
        assert!(
            matches!(cache.get(&key, "fixture").unwrap(), CacheHit::Fresh(bytes) if bytes.len() > cap)
        );

        let error = http
            .send_bounded_fresh_json(http.get(url), "Jira", cap)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("fresh"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let fresh = http.fresh_copy();
        let error = fresh
            .send_bounded_fresh_json(fresh.post(url), "Jira", cap)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("GET"));
        assert!(fresh
            .send_bounded_fresh_json(fresh.get(url), "Jira", 0)
            .await
            .unwrap_err()
            .downcast_ref::<BoundedBodyError>()
            .is_some());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(
            matches!(cache.get(&key, "fixture").unwrap(), CacheHit::Fresh(bytes) if bytes.len() > cap)
        );

        // Fresh ignores the larger cached body and publishes the exact small
        // decoded bytes using the existing cache generation/write policy.
        let generation = cache.generation().unwrap();
        let (value, bytes) = fresh
            .send_bounded_fresh_json(fresh.get(url), "Jira", cap)
            .await
            .unwrap();
        assert_eq!(value["value"], 2);
        assert_eq!(bytes, cap);
        assert_eq!(cache.generation().unwrap(), generation);
        assert!(
            matches!(cache.get(&key, "fixture").unwrap(), CacheHit::Fresh(bytes) if bytes == br#"{"value":2}"#)
        );

        let error = fresh
            .send_bounded_fresh_json(fresh.get(url), "Jira", cap)
            .await
            .unwrap_err();
        assert!(error.downcast_ref::<BoundedBodyError>().is_some());
        let error = fresh
            .send_bounded_fresh_json(fresh.get(url), "Jira", cap)
            .await
            .unwrap_err();
        assert_eq!(error.downcast_ref::<HttpStatusError>().unwrap().status, 403);
        assert!(!format!("{error:#}").contains("private refusal"));
        assert!(
            matches!(cache.get(&key, "fixture").unwrap(), CacheHit::Fresh(bytes) if bytes == br#"{"value":2}"#)
        );

        let (value, bytes) = fresh
            .send_bounded_fresh_json(fresh.get(url), "Jira", cap)
            .await
            .unwrap();
        assert_eq!(value["value"], 3);
        assert_eq!(bytes, cap);
        assert_ne!(cache.generation().unwrap(), generation);
        assert!(matches!(
            cache.get(&key, "fixture").unwrap(),
            CacheHit::Miss
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 5);
        assert!(fresh.refresh.keys.lock().unwrap().is_empty());
        assert_eq!(fresh.refresh.pending.load(Ordering::Acquire), 0);
    }

    #[tokio::test]
    async fn stale_refresh_diagnostics_stay_with_the_injected_client_sink() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(CacheStore::open(&dir.path().join("fixture.redb"), false).unwrap());
        let diagnostics = Arc::new(RecordingDiagnostics::default());
        let other_diagnostics = Arc::new(RecordingDiagnostics::default());
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let mut http = RadarHttp::with_mock_and_diagnostics(
            Arc::new(move |_| {
                if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                    (200, r#"{"value":1}"#.into())
                } else {
                    (503, "fixture unavailable".into())
                }
            }),
            diagnostics.clone(),
        );
        http.cache = Some(cache.clone());
        http.profile = "fixture".into();
        let other = RadarHttp::with_mock_and_diagnostics(
            Arc::new(|_| (200, r#"{"value":2}"#.into())),
            other_diagnostics.clone(),
        );
        let url = "https://confluence.invalid/rest/api/content/42";
        assert_eq!(
            http.send_json(http.get(url), "Confluence").await.unwrap()["value"],
            1
        );
        cache
            .set_entry_age(
                &cache_key("fixture", "confluence", url),
                crate::cache::CacheTier::Content.ttl_seconds().0 + 1,
            )
            .unwrap();
        let cloned = http.clone();
        let stale = cloned
            .send_json(cloned.get(url), "Confluence")
            .await
            .unwrap();
        assert_eq!(stale["value"], 1);
        assert_eq!(stale["_radar_cache"]["status"], "stale");
        http.wait_for_cache_refreshes().await.unwrap();
        assert_eq!(
            other.send_json(other.get(url), "Confluence").await.unwrap()["value"],
            2
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let mut events = diagnostics.0.lock().unwrap().clone();
        events.sort(); // background refresh may finish before the stale notice
        let mut expected = vec![
            "Radar: Confluence yanıtı stale cache'den veriliyor; arka planda yenileniyor"
                .to_owned(),
            "Radar cache arka plan yenilemesi başarısız: Confluence HTTP 503: fixture unavailable"
                .to_owned(),
        ];
        expected.sort();
        assert_eq!(events, expected);
        assert!(other_diagnostics.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn stale_content_is_marked_and_refreshed_in_background() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_json_requests(listener, 2));
        let path = temporary_cache_path("swr");
        let cache = Arc::new(CacheStore::open(&path, false).unwrap());
        let http = RadarHttp::build(
            &network(),
            Some(Arc::clone(&cache)),
            "prod".into(),
            false,
            discard_diagnostics(),
        )
        .unwrap();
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
    #[tokio::test]
    async fn worklog_proof_requires_secure_endpoint_but_keeps_legacy_policy() {
        let net = crate::config::NetworkConfig {
            accept_invalid_certs: false,
            timeout_seconds: 3,
            bypass_proxy: false,
        };
        let http = super::RadarHttp::new(&net).unwrap();
        for endpoint in [
            "http://192.0.2.1/rest/api/2",
            "http://localhost/rest/api/2",
            "https://user@example.invalid/rest/api/2",
            "https://example.invalid/rest/api/2?secret=fixture",
            "https://example.invalid/rest/api/2#fragment",
            "ftp://example.invalid/rest/api/2",
        ] {
            assert!(
                http.exact_worklog_proof_copy(endpoint).is_err(),
                "{endpoint}"
            );
        }
        for endpoint in ["http://127.0.0.1/rest/api/2", "http://[::1]/rest/api/2"] {
            let proof = http.exact_worklog_proof_copy(endpoint).unwrap();
            assert!(proof.network.bypass_proxy);
            assert!(proof.cache.is_none());
        }
        let secure = "https://example.invalid/rest/api/2";
        assert!(
            !http
                .exact_worklog_proof_copy(secure)
                .unwrap()
                .network
                .bypass_proxy
        );
        let insecure = super::RadarHttp::new(&crate::config::NetworkConfig {
            accept_invalid_certs: true,
            ..net
        })
        .unwrap();
        assert!(insecure.exact_worklog_proof_copy(secure).is_err());
        // Context and add still have their previous transport behavior.
        assert!(
            insecure
                .exact_worklog_copy()
                .unwrap()
                .network
                .accept_invalid_certs
        );
    }

    #[test]
    fn graylog_provenance_network_policy_is_local_only_for_http() {
        let net = crate::config::NetworkConfig {
            accept_invalid_certs: false,
            timeout_seconds: 3,
            bypass_proxy: false,
        };
        for api in [
            "http://192.0.2.1/api",
            "http://localhost/api",
            "https://user@example.invalid/api",
            "https://example.invalid/api?secret=fixture",
            "https://example.invalid/api#fragment",
        ] {
            assert!(super::graylog_provenance_endpoint(api, &net).is_err());
        }
        for api in ["http://127.0.0.1/api", "http://[::1]/api"] {
            assert!(super::graylog_provenance_endpoint(api, &net).unwrap().1);
        }
        let secure = "https://example.invalid/api";
        assert!(!super::graylog_provenance_endpoint(secure, &net).unwrap().1);
        let insecure = crate::config::NetworkConfig {
            accept_invalid_certs: true,
            ..net
        };
        assert!(super::graylog_provenance_endpoint(secure, &insecure).is_err());
    }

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

    async fn serve_response(raw: Vec<u8>) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut reader = BufReader::new(reader);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            // Bounded reader may close before draining an oversized response.
            let _ = writer.write_all(&raw).await;
            let _ = writer.shutdown().await;
        });
        (format!("http://{address}/log"), server)
    }

    fn local_http() -> super::RadarHttp {
        super::RadarHttp::new(&crate::config::NetworkConfig {
            accept_invalid_certs: false,
            timeout_seconds: 3,
            bypass_proxy: true,
        })
        .unwrap()
    }

    #[tokio::test]
    async fn expired_bounded_fresh_transport_rejects_before_dispatch() {
        let http = super::RadarHttp::with_mock(std::sync::Arc::new(|_| {
            panic!("expired read must not dispatch")
        }))
        .fresh_copy();
        let error = http
            .send_bounded_fresh_json_until(
                http.get("https://jira.invalid/rest/api/2/search"),
                "Jira",
                1024,
                Some(&crate::read_control::ReadControl::new(
                    tokio::time::Instant::now(),
                )),
            )
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "Configured Jira read timed out");
    }

    #[tokio::test]
    async fn bounded_fresh_json_checks_decoded_bytes_for_fixed_chunked_and_compressed_bodies() {
        use std::io::Write;
        let http = local_http().fresh_copy();
        let body = br#"{"value":"fixture"}"#;
        for cap in [body.len() + 1, body.len(), body.len() - 1] {
            let mut raw = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .into_bytes();
            raw.extend_from_slice(body);
            let (url, server) = serve_response(raw).await;
            let result = http
                .send_bounded_fresh_json(http.get(&url), "Jira", cap)
                .await;
            if cap >= body.len() {
                let (value, bytes) = result.unwrap();
                assert_eq!(value["value"], "fixture");
                assert_eq!(bytes, body.len());
            } else {
                assert!(result
                    .unwrap_err()
                    .downcast_ref::<super::BoundedBodyError>()
                    .is_some());
            }
            server.await.unwrap();
        }

        let mut raw =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        for chunk in [&body[..5], &body[5..]] {
            raw.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
            raw.extend_from_slice(chunk);
            raw.extend_from_slice(b"\r\n");
        }
        raw.extend_from_slice(b"0\r\n\r\n");
        for cap in [body.len(), body.len() - 1] {
            let (url, server) = serve_response(raw.clone()).await;
            let result = http
                .send_bounded_fresh_json(http.get(&url), "Jira", cap)
                .await;
            if cap == body.len() {
                assert_eq!(result.unwrap().1, cap);
            } else {
                assert!(result
                    .unwrap_err()
                    .downcast_ref::<super::BoundedBodyError>()
                    .is_some());
            }
            server.await.unwrap();
        }

        let large = format!(r#"{{"value":"{}"}}"#, "x".repeat(4096));
        let mut compressed = Vec::new();
        {
            let mut writer = brotli::CompressorWriter::new(&mut compressed, 4096, 3, 20);
            writer.write_all(large.as_bytes()).unwrap();
        }
        assert!(compressed.len() < large.len() - 1);
        let mut raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            compressed.len()
        ).into_bytes();
        raw.extend_from_slice(&compressed);
        for cap in [large.len(), large.len() - 1] {
            let (url, server) = serve_response(raw.clone()).await;
            let result = http
                .send_bounded_fresh_json(http.get(&url), "Jira", cap)
                .await;
            if cap == large.len() {
                assert_eq!(result.unwrap().1, cap);
            } else {
                assert!(result
                    .unwrap_err()
                    .downcast_ref::<super::BoundedBodyError>()
                    .is_some());
            }
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn bounded_fresh_json_preserves_status_without_reading_error_body() {
        let http = local_http().fresh_copy();
        for code in [401, 403, 429, 503] {
            let raw = format!(
                "HTTP/1.1 {code} Fixture\r\nRetry-After: 60\r\nContent-Length: 999999999\r\nConnection: close\r\n\r\nprivate-fixture"
            ).into_bytes();
            let (url, server) = serve_response(raw).await;
            let error = http
                .send_bounded_fresh_json(http.get(&url), "Jira", 8)
                .await
                .unwrap_err();
            let status = error.downcast_ref::<super::HttpStatusError>().unwrap();
            assert_eq!(status.status, code);
            assert_eq!(status.retry_after.as_deref(), Some("60"));
            assert!(!format!("{error:#}").contains("private-fixture"));
            server.await.unwrap();
        }
    }

    #[test]
    fn bounded_lossy_utf8_preserves_legacy_replacement_and_rejects_expansion() {
        // Every malformed sequence follows the same replacement rule as
        // String::from_utf8_lossy while the final length is checked first.
        for bytes in [
            [34_u8, 0xff, 34].as_slice(),
            b"\xef\xbb\xbf\xc3\xa7\xff\n".as_slice(),
            b"a\xf0\x90\x80z\xe2\x82".as_slice(),
            b"\xff\xff\xff".as_slice(),
            b"valid".as_slice(),
        ] {
            let expected = String::from_utf8_lossy(bytes).into_owned();
            assert_eq!(
                super::bounded_lossy_utf8(bytes.to_vec(), "Jira", expected.len()).unwrap(),
                expected
            );
            assert!(
                super::bounded_lossy_utf8(bytes.to_vec(), "Jira", expected.len() - 1)
                    .unwrap_err()
                    .downcast_ref::<super::BoundedBodyError>()
                    .is_some()
            );
        }
    }

    #[tokio::test]
    async fn bounded_log_reader_preserves_small_lossy_utf8_and_rejects_oversize_or_short_body() {
        // UTF-8 sequence crossing HTTP chunks, BOM and malformed sequence.
        // Both paths share the post-auth decoder; do not weaken OAuth TLS.
        let mut raw =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        raw.extend_from_slice(b"4\r\n\xef\xbb\xbf\xc3\r\n3\r\n\xa7\xff\n\r\n0\r\n\r\n");
        let expected = String::from_utf8_lossy(b"\xef\xbb\xbf\xc3\xa7\xff\n").into_owned();
        let (url, server) = serve_response(raw.clone()).await;
        let http = local_http();
        assert_eq!(
            http.send_bounded_text(http.get(&url), "OpenShift Logs", expected.len())
                .await
                .unwrap(),
            expected
        );
        server.await.unwrap();
        let (url, server) = serve_response(raw).await;
        let response = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(3))
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .unwrap();
        assert_eq!(
            super::read_bounded_text(response, "OpenShift Logs", expected.len())
                .await
                .unwrap(),
            expected
        );
        server.await.unwrap();

        for (raw, limit, expected_error) in [
            (b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nprivate-x".to_vec(), 8, "bayt sınırını aştı"),
            (b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\npriv\r\n5\r\nate-x\r\n0\r\n\r\n".to_vec(), 8, "bayt sınırını aştı"),
            (b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\npriv".to_vec(), 8, "yanıtı okunamadı"),
            (b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\xff\xff\xff\xff".to_vec(), 8, "bayt sınırını aştı"),
        ] {
            let (url, server) = serve_response(raw).await;
            let err = http.send_bounded_text(http.get(&url), "OpenShift Logs", limit).await.unwrap_err();
            assert!(err.to_string().contains(expected_error), "{err:#}");
            assert!(!format!("{err:#}").contains("priv"));
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn bounded_log_reader_rejects_decompressed_body_and_keeps_trusted_status() {
        use std::io::Write;
        let http = local_http();
        let mut compressed = Vec::new();
        {
            let mut writer = brotli::CompressorWriter::new(&mut compressed, 4096, 3, 20);
            writer.write_all(&vec![b'x'; 4096]).unwrap();
        }
        assert!(compressed.len() < 128);
        let mut raw = format!("HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", compressed.len()).into_bytes();
        raw.extend_from_slice(&compressed);
        let (url, server) = serve_response(raw).await;
        let err = http
            .send_bounded_text(http.get(&url), "OpenShift Logs", 128)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("bayt sınırını aştı"), "{err}");
        server.await.unwrap();
        for code in [401, 403, 503] {
            let raw = format!("HTTP/1.1 {code} Denied\r\nContent-Length: 999999999\r\nConnection: close\r\n\r\nsecret-fixture").into_bytes();
            let (url, server) = serve_response(raw).await;
            let err = http
                .send_bounded_text(http.get(&url), "OpenShift Logs", 8)
                .await
                .unwrap_err();
            assert_eq!(
                err.downcast_ref::<super::HttpStatusError>().unwrap().status,
                code
            );
            assert!(!format!("{err:#}").contains("secret-fixture"));
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn bounded_text_keeps_read_retry_and_does_not_retry_forbidden() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let attempts = Arc::new(AtomicUsize::new(0));
        let count = attempts.clone();
        let http = super::RadarHttp::with_mock(Arc::new(move |_| {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                (429, "secret".into())
            } else {
                (200, "valid".into())
            }
        }));
        assert_eq!(
            http.send_bounded_text(http.get("http://fixture/log"), "OpenShift Logs", 5)
                .await
                .unwrap(),
            "valid"
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let http = super::RadarHttp::with_mock(Arc::new(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            (403, "private-fixture".into())
        }));
        let err = http
            .send_bounded_text(http.get("http://fixture/log"), "OpenShift Logs", 5)
            .await
            .unwrap_err();
        assert_eq!(
            err.downcast_ref::<super::HttpStatusError>().unwrap().status,
            403
        );
        assert!(!err.to_string().contains("private-fixture"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn http_diagnostic_display_preserves_legacy_text() {
        use super::HttpDiagnostic::*;
        for (event, expected) in [
            (
                StaleCache { service: "Jira" },
                "Radar: Jira yanıtı stale cache'den veriliyor; arka planda yenileniyor",
            ),
            (
                CacheRefreshWriteFailed { detail: "fixture" },
                "Radar cache yenilemesi başarısız: fixture",
            ),
            (
                CacheRefreshUpstreamFailed { detail: "fixture" },
                "Radar cache arka plan yenilemesi başarısız: fixture",
            ),
            (
                CacheRefreshLockFailed,
                "Radar cache yenileme kilidi kullanılamıyor",
            ),
            (
                RateLimitedRetry {
                    service: "Jira",
                    wait_seconds: 2,
                    attempt: 1,
                    max_attempts: 3,
                },
                "Radar: Jira istek sınırına takıldı (429); 2 sn sonra yeniden denenecek (1/3)",
            ),
        ] {
            assert_eq!(event.to_string(), expected);
        }
    }

    #[tokio::test]
    async fn reads_retry_on_429_and_then_succeed() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let diagnostics = std::sync::Arc::new(super::RecordingDiagnostics::default());
        let http = super::RadarHttp::with_mock_and_diagnostics(
            std::sync::Arc::new(move |_| {
                if seen.fetch_add(1, Ordering::SeqCst) < 2 {
                    (429, "<html><title>Too Many Requests</title></html>".into())
                } else {
                    (200, "{\"ok\":true}".into())
                }
            }),
            diagnostics.clone(),
        );
        let http = http.fresh_copy();
        let value = http
            .send_json(http.get("http://jira.local/x"), "Jira")
            .await
            .unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let events = diagnostics.0.lock().unwrap();
        assert_eq!(events.len(), 2);
        for (idx, event) in events.iter().enumerate() {
            assert_eq!(
                event,
                &super::HttpDiagnostic::RateLimitedRetry {
                    service: "Jira",
                    wait_seconds: super::backoff(idx as u32, None).as_secs().max(1),
                    attempt: idx as u32 + 1,
                    max_attempts: super::MAX_RATE_LIMIT_RETRIES,
                }
                .to_string()
            );
            assert!(!event.contains("Too Many Requests"));
        }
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
