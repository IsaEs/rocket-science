//! One-shot configured direct Jira read. The caller explicitly selects the
//! same settings path and active profile as the executable. No alternate
//! provider, configuration loader, write route, fallback or credential
//! accessor is exposed.

use crate::{
    cache::ExistingCacheKeyUnavailable,
    client::{
        build_configured_read_http, normalize_api_base, BoundedBodyError, HttpClientPool,
        HttpDiagnostic, HttpDiagnosticSink, HttpStatusError, RadarHttp,
    },
    config::Settings,
    jira_read::{InvalidJiraReadResponse, JiraReadClient},
    read_control::{ReadControl, ReadControlError},
};
use radar_core::{
    budget::{ReadBudget, ReadBudgetError},
    jira::{
        BoundedSearchFailure, IssueReadRequest, SearchPager, SearchReadFailure, SearchReadRequest,
    },
};
use serde_json::Value;
use std::{collections::HashMap, fmt, net::IpAddr, path::Path, sync::Arc, time::Duration};
use tokio::time::{timeout_at, Instant};
use zeroize::Zeroizing;

/// These are the only operations accepted by the opt-in facade. A search
/// is always the bounded TED lane (1–100 results, start=0, no all mode).
pub enum JiraReadOperation<'a> {
    Issue {
        key: &'a str,
        extra_fields: Option<&'a str>,
    },
    Search {
        jql: &'a str,
        fields: &'a str,
        limit: u32,
    },
}

pub const MAX_READ_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct ReadLimits {
    pub input_bytes: usize,
    pub output_bytes: usize,
    pub timeout_seconds: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    InputLimit,
    OutputLimit,
    InvalidResponse,
    HttpStatus(u16),
    Transport,
}

impl fmt::Display for ReadFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputLimit => f.write_str("Jira read input limit exceeded"),
            Self::OutputLimit => f.write_str("Jira read output limit exceeded"),
            Self::InvalidResponse => f.write_str("Invalid Jira read response"),
            Self::HttpStatus(status) => write!(f, "Jira HTTP {status}"),
            Self::Transport => f.write_str("Jira read transport failed"),
        }
    }
}

/// Sanitized failure categories. Never expose underlying error text, URL,
/// token, response body, or the contents of a partial search result.
#[derive(Debug, PartialEq, Eq)]
pub enum ConfiguredReadError {
    InvalidRequest,
    InvalidLimits,
    InvalidPin,
    SettingsPathMismatch,
    SettingsUnavailable,
    ProfileMismatch,
    JiraUnavailable,
    InsecureTls,
    CredentialUnavailable,
    TransportSetupUnavailable,
    CacheKeyUnavailable,
    Timeout,
    Cancelled,
    Read(ReadFailure),
    Partial {
        pages: u32,
        returned: usize,
        cause: ReadFailure,
    },
}

impl fmt::Display for ConfiguredReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest => f.write_str("Invalid configured Jira read request"),
            Self::InvalidLimits => f.write_str("Invalid configured Jira read limits"),
            Self::InvalidPin => f.write_str("Invalid configured Radar settings/profile pin"),
            Self::SettingsPathMismatch => {
                f.write_str("Configured Radar settings path does not match the executable context")
            }
            Self::SettingsUnavailable => f.write_str("Configured Radar settings unavailable"),
            Self::ProfileMismatch => {
                f.write_str("Configured Radar profile is not the exact active profile")
            }
            Self::JiraUnavailable => f.write_str("Configured Jira endpoint unavailable or invalid"),
            Self::InsecureTls => {
                f.write_str("Direct configured Jira read requires certificate verification")
            }
            Self::CredentialUnavailable => f.write_str("Configured Jira credential unavailable"),
            Self::TransportSetupUnavailable => {
                f.write_str("Configured Radar transport/cache unavailable")
            }
            Self::CacheKeyUnavailable => {
                f.write_str("Existing Radar cache encryption key unavailable")
            }
            Self::Timeout => f.write_str("Configured Jira read timed out"),
            Self::Cancelled => f.write_str("Configured Jira read cancelled"),
            Self::Read(cause) => fmt::Display::fmt(cause, f),
            Self::Partial {
                pages,
                returned,
                cause,
            } => write!(
                f,
                "Jira read failed after {pages} pages ({returned} results): {cause}"
            ),
        }
    }
}

impl std::error::Error for ConfiguredReadError {}

impl From<ReadControlError> for ConfiguredReadError {
    fn from(error: ReadControlError) -> Self {
        match error {
            ReadControlError::Cancelled => Self::Cancelled,
            ReadControlError::Timeout => Self::Timeout,
        }
    }
}

struct ReadContext {
    http: RadarHttp,
    base: String,
    token: Zeroizing<String>,
}

/// Opaque, one-shot prepared read. Consuming execute prevents silently
/// reusing a previously resolved setting/credential snapshot across calls.
pub struct PreparedJiraRead<'a> {
    context: ReadContext,
    operation: JiraReadOperation<'a>,
    budget: ReadBudget,
    control: ReadControl,
}

fn valid_issue_key(key: &str) -> bool {
    let Some((project, number)) = key.split_once('-') else {
        return false;
    };
    project
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_uppercase())
        && project
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && number.bytes().any(|b| b != b'0')
}

fn validate_request(operation: &JiraReadOperation<'_>) -> Result<(), ConfiguredReadError> {
    let valid = match operation {
        JiraReadOperation::Issue { key, extra_fields } => {
            valid_issue_key(key) && IssueReadRequest::new(key, *extra_fields).is_ok()
        }
        JiraReadOperation::Search { jql, fields, limit } => {
            !jql.trim().is_empty()
                && !jql.contains('\n')
                && !fields.is_empty()
                && fields
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b',')
                && (1..=100).contains(limit)
        }
    };
    if valid {
        Ok(())
    } else {
        Err(ConfiguredReadError::InvalidRequest)
    }
}

fn pinned_settings(
    cwd: &Path,
    settings_path: &Path,
    profile: &str,
    control: &ReadControl,
) -> Result<Settings, ConfiguredReadError> {
    if !cwd.is_absolute() || !settings_path.is_absolute() || profile.trim().is_empty() {
        return Err(ConfiguredReadError::InvalidPin);
    }
    // The existing Radar path rule is authority, never a caller-selected
    // alternate settings file. Canonical comparison accounts for aliases.
    control.check()?;
    let selected =
        Settings::resolve_path(cwd).map_err(|_| ConfiguredReadError::SettingsUnavailable)?;
    control.check()?;
    let selected = selected
        .canonicalize()
        .map_err(|_| ConfiguredReadError::SettingsUnavailable)?;
    control.check()?;
    let pinned = settings_path
        .canonicalize()
        .map_err(|_| ConfiguredReadError::SettingsUnavailable)?;
    control.check()?;
    if selected != pinned {
        return Err(ConfiguredReadError::SettingsPathMismatch);
    }
    if !pinned.is_file() {
        return Err(ConfiguredReadError::InvalidPin);
    }
    control.check()?;
    let settings =
        Settings::load_path(&pinned).map_err(|_| ConfiguredReadError::SettingsUnavailable)?;
    control.check()?;
    // Existing TED requests do not pass --profile; no alternate authority.
    if settings.active_profile != profile || settings.profile(Some(profile)).is_err() {
        return Err(ConfiguredReadError::ProfileMismatch);
    }
    Ok(settings)
}

fn configured_api_base(base: &str, bypass_proxy: bool) -> Result<String, ConfiguredReadError> {
    // Reject ambiguous URL syntax before URL-library canonicalization. The
    // selected service must have an explicit authority, not an opaque path.
    let Some((_, authority_and_path)) = base.split_once("://") else {
        return Err(ConfiguredReadError::JiraUnavailable);
    };
    if authority_and_path.is_empty()
        || authority_and_path.starts_with('/')
        || authority_and_path
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
        || base
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'\\')
    {
        return Err(ConfiguredReadError::JiraUnavailable);
    }
    let url = reqwest::Url::parse(base).map_err(|_| ConfiguredReadError::JiraUnavailable)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ConfiguredReadError::JiraUnavailable);
    }
    if url.scheme() == "http" {
        // Only explicit numeric loopback with proxy bypass. Never
        // resolve a hostname to infer that cleartext is locally confined.
        let loopback = url.host_str().is_some_and(|host| {
            host.trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|address| address.is_loopback())
        });
        if !loopback || !bypass_proxy {
            return Err(ConfiguredReadError::JiraUnavailable);
        }
    }
    Ok(normalize_api_base(base, "/rest/api/2"))
}

struct SanitizedDiagnostics;
impl HttpDiagnosticSink for SanitizedDiagnostics {
    fn emit(&self, _: HttpDiagnostic<'_>) {
        // Do not forward legacy refresh or raw diagnostic details into an
        // embedding caller. Fresh read never schedules stale refresh work.
    }
}

/// Prepare a read using the executable's pinned config and active profile.
/// Request, limit, pin and configured-base URL mismatches precede
/// credential/cache access. The typed lane never follows HTTP redirects.
/// Synchronous OS config/keyring/cache setup cannot be interrupted safely;
/// its elapsed time counts against the operation deadline, and a spent
/// deadline refuses dispatch. No provider reads/network occur here except
/// resolving the existing local credential and cache authority. A desktop
/// caller must own this blocking preflight separately if it needs forcibly
/// interruptible wall-clock setup. execute uses the same deadline and spawns no
/// detached tasks; synchronous cache locks/writes and parsing/serialization
/// cannot be preempted either, so a blocking local operation may delay return.
/// The deadline is rechecked before HTTP dispatch/retries and before success. No implicit fallback is performed.
pub fn prepare_jira_read<'a>(
    cwd: &Path,
    settings_path: &Path,
    profile: &str,
    operation: JiraReadOperation<'a>,
    limits: ReadLimits,
) -> Result<PreparedJiraRead<'a>, ConfiguredReadError> {
    validate_request(&operation)?;
    validate_limits(limits)?;
    let control = ReadControl::new(Instant::now() + Duration::from_secs(limits.timeout_seconds));
    prepare_owned(
        cwd,
        settings_path,
        profile,
        operation,
        limits,
        control,
        PrepareMode::StandaloneConfigured,
    )
}

/// A caller-owned pool for the lifetime of one runtime/worker. No provider,
/// generic HTTP/credential access or mutation capability is exposed.
#[derive(Default)]
pub struct ConfiguredReadSession {
    http_pool: HttpClientPool,
}

impl ConfiguredReadSession {
    /// Use one exact deadline admitted by the owner, never reset at prepare.
    /// The prepared operation cannot outlive its session borrow. Execute
    /// within the same owner runtime with Tokio time and I/O enabled.
    /// The owned lane intentionally refuses insecure certificate settings.
    pub fn prepare<'a>(
        &'a self,
        cwd: &Path,
        settings_path: &Path,
        profile: &str,
        operation: JiraReadOperation<'a>,
        limits: ReadLimits,
        control: ReadControl,
    ) -> Result<PreparedJiraRead<'a>, ConfiguredReadError> {
        prepare_owned(
            cwd,
            settings_path,
            profile,
            operation,
            limits,
            control,
            PrepareMode::OwnedVerified(&self.http_pool),
        )
    }
}

fn validate_limits(limits: ReadLimits) -> Result<(), ConfiguredReadError> {
    if !(1..=MAX_READ_BYTES).contains(&limits.input_bytes)
        || !(1..=MAX_READ_BYTES).contains(&limits.output_bytes)
        || !(1..=600).contains(&limits.timeout_seconds)
    {
        return Err(ConfiguredReadError::InvalidLimits);
    }
    Ok(())
}

/// Explicit endpoint policy, rather than inferring trust from the
/// presence of an implementation detail such as a pooled client.
enum PrepareMode<'a> {
    StandaloneConfigured,
    OwnedVerified(&'a HttpClientPool),
}

impl PrepareMode<'_> {
    fn pool(&self) -> Option<&HttpClientPool> {
        match self {
            Self::StandaloneConfigured => None,
            Self::OwnedVerified(pool) => Some(pool),
        }
    }
}

fn prepare_owned<'a>(
    cwd: &Path,
    settings_path: &Path,
    profile: &str,
    operation: JiraReadOperation<'a>,
    limits: ReadLimits,
    control: ReadControl,
    mode: PrepareMode<'_>,
) -> Result<PreparedJiraRead<'a>, ConfiguredReadError> {
    validate_request(&operation)?;
    validate_limits(limits)?;
    control.check()?;
    if control.deadline() > Instant::now() + Duration::from_secs(limits.timeout_seconds) {
        return Err(ConfiguredReadError::InvalidLimits);
    }
    let budget = ReadBudget::new(limits.input_bytes, limits.output_bytes)
        .map_err(|_| ConfiguredReadError::InvalidLimits)?;
    let settings = pinned_settings(cwd, settings_path, profile, &control);
    control.check()?;
    let settings = settings?;
    // The active explicit owner pilot requires certificate verification;
    // the previously available standalone facade retains existing policy.
    if matches!(mode, PrepareMode::OwnedVerified(_)) && settings.network.accept_invalid_certs {
        return Err(ConfiguredReadError::InsecureTls);
    }
    let mut endpoint = settings
        .profile(Some(profile))
        .map_err(|_| ConfiguredReadError::ProfileMismatch)?
        .jira
        .clone()
        .ok_or(ConfiguredReadError::JiraUnavailable)?;
    let base = endpoint
        .base_url("Jira")
        .map_err(|_| ConfiguredReadError::JiraUnavailable)?;
    let base = configured_api_base(&base, settings.network.bypass_proxy)?;
    control.check()?;
    endpoint.bind_request_environment(&HashMap::new(), true);
    control.check()?;
    let token = endpoint.resolved_token();
    control.check()?;
    let token = token.map_err(|_| ConfiguredReadError::CredentialUnavailable)?;
    let http = build_configured_read_http(
        &settings.network,
        profile,
        &settings.cache,
        Arc::new(SanitizedDiagnostics),
        mode.pool(),
        &control,
    );
    control.check()?;
    let http = http.map_err(|error| {
        if error
            .downcast_ref::<ExistingCacheKeyUnavailable>()
            .is_some()
        {
            ConfiguredReadError::CacheKeyUnavailable
        } else if let Some(control) = error.downcast_ref::<ReadControlError>() {
            (*control).into()
        } else {
            ConfiguredReadError::TransportSetupUnavailable
        }
    })?;
    Ok(PreparedJiraRead {
        context: ReadContext { http, base, token },
        operation,
        budget,
        control,
    })
}

fn budget_failure(error: &ReadBudgetError) -> ReadFailure {
    match error {
        ReadBudgetError::InputExhausted | ReadBudgetError::InputExceeded { .. } => {
            ReadFailure::InputLimit
        }
        ReadBudgetError::OutputExceeded { .. } => ReadFailure::OutputLimit,
        ReadBudgetError::OutputEncoding => ReadFailure::InvalidResponse,
    }
}

fn classify(error: &anyhow::Error) -> ReadFailure {
    if let Some(status) = error.downcast_ref::<HttpStatusError>() {
        ReadFailure::HttpStatus(status.status)
    } else if error.downcast_ref::<BoundedBodyError>().is_some() {
        ReadFailure::InputLimit
    } else if let Some(budget) = error.downcast_ref::<ReadBudgetError>() {
        budget_failure(budget)
    } else if error.downcast_ref::<InvalidJiraReadResponse>().is_some()
        || error.downcast_ref::<serde_json::Error>().is_some()
    {
        ReadFailure::InvalidResponse
    } else {
        ReadFailure::Transport
    }
}

impl PreparedJiraRead<'_> {
    /// Deadline spans the whole read, including cumulative pages, retries,
    /// response parsing and output-budget validation. Only fresh GETs; no
    /// stale refresh task, write, subprocess or fallback.
    pub async fn execute(self) -> Result<Value, ConfiguredReadError> {
        let Self {
            context,
            operation,
            mut budget,
            control,
        } = self;
        control.check()?;
        let reader = JiraReadClient::new(&context.http, &context.base, &context.token);
        let result = tokio::select! {
            biased;
            _ = control.cancelled() => return Err(ConfiguredReadError::Cancelled),
            result = timeout_at(control.deadline(), async {
            match operation {
                JiraReadOperation::Issue { key, extra_fields } => {
                    let descriptor = IssueReadRequest::new(key, extra_fields)
                        .map_err(|_| ConfiguredReadError::InvalidRequest)?;
                    reader
                        .issue_bounded(&descriptor, &mut budget, &control)
                        .await
                        .map_err(|error| ConfiguredReadError::Read(classify(&error)))
                }
                JiraReadOperation::Search { jql, fields, limit } => {
                    let descriptor = SearchReadRequest::new(jql, Some(fields));
                    match reader
                        .search_bounded(
                            &descriptor,
                            SearchPager::new(0, limit, false),
                            &mut budget,
                            Some(&control),
                        )
                        .await
                    {
                        Ok(result) => serde_json::to_value(result)
                            .map_err(|_| ConfiguredReadError::Read(ReadFailure::InvalidResponse)),
                        Err(BoundedSearchFailure::Output(error)) => {
                            Err(ConfiguredReadError::Read(budget_failure(&error)))
                        }
                        Err(BoundedSearchFailure::Read(SearchReadFailure::FirstPage(error))) => {
                            Err(ConfiguredReadError::Read(classify(&error)))
                        }
                        Err(BoundedSearchFailure::Read(SearchReadFailure::Partial {
                            source,
                            result,
                        })) => Err(ConfiguredReadError::Partial {
                            pages: result.pages,
                            returned: result.returned,
                            cause: classify(&source),
                        }),
                    }
                }
            }
            }) => result,
        };
        control.check()?;
        result.map_err(|_| ConfiguredReadError::Timeout)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{cache_key, CacheHit, CacheStore};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn limits() -> ReadLimits {
        ReadLimits {
            input_bytes: 64 * 1024,
            output_bytes: 64 * 1024,
            timeout_seconds: 5,
        }
    }
    fn issue() -> JiraReadOperation<'static> {
        JiraReadOperation::Issue {
            key: "DEMO-1",
            extra_fields: Some("customfield_10000"),
        }
    }
    fn search() -> JiraReadOperation<'static> {
        JiraReadOperation::Search {
            jql: "project = DEMO",
            fields: "summary,status",
            limit: 3,
        }
    }
    fn write_settings(dir: &Path, url: &str, profile: &str, token: &str) -> std::path::PathBuf {
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            json!({
                "active_profile": profile,
                "network": {"accept_invalid_certs":false,"timeout_seconds":30,"bypass_proxy":true},
                // Even with encryption requested, disabled cache must never look up a key.
                "cache": {"enabled":false,"encrypt_at_rest":true},
                "profiles": {(profile): {"jira":{"url":url,"token":token}}}
            })
            .to_string(),
        )
        .unwrap();
        path
    }

    #[test]
    fn pinned_config_and_profile_are_checked_before_credential_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let alternate = tempfile::tempdir().unwrap();
        let config = write_settings(dir.path(), "https://jira.invalid", "fixture", "");
        let other = write_settings(
            alternate.path(),
            "https://jira.invalid",
            "fixture",
            "synthetic-secret",
        );
        assert_eq!(
            prepare_jira_read(dir.path(), &other, "fixture", issue(), limits()).err(),
            Some(ConfiguredReadError::SettingsPathMismatch)
        );
        assert_eq!(
            prepare_jira_read(dir.path(), &config, "different", issue(), limits()).err(),
            Some(ConfiguredReadError::ProfileMismatch)
        );
        assert_eq!(
            prepare_jira_read(dir.path(), &config, "fixture", issue(), limits()).err(),
            Some(ConfiguredReadError::CredentialUnavailable)
        );
        let invalid = JiraReadOperation::Issue {
            key: "../wrong",
            extra_fields: None,
        };
        assert_eq!(
            prepare_jira_read(dir.path(), &other, "fixture", invalid, limits()).err(),
            Some(ConfiguredReadError::InvalidRequest)
        );
        let config = write_settings(
            dir.path(),
            "https://user:private-fixture@jira.invalid",
            "fixture",
            "synthetic-secret",
        );
        let error = prepare_jira_read(dir.path(), &config, "fixture", issue(), limits())
            .err()
            .unwrap();
        assert_eq!(error, ConfiguredReadError::JiraUnavailable);
        assert!(!format!("{error:?} {error}").contains("private-fixture"));
        assert!(!format!("{error:?} {error}").contains("synthetic-secret"));
    }

    #[test]
    fn configured_endpoint_rejects_ambiguous_or_non_loopback_cleartext_before_credentials() {
        let dir = tempfile::tempdir().unwrap();
        for endpoint in [
            "http://jira.invalid",
            "http://localhost",
            "http://192.0.2.1",
            "http://[2001:db8::1]",
            "https://",
            "https:///rest/api/2",
            "https:jira.invalid",
            "ftp://jira.invalid",
            "https://jira.invalid/?private-fixture=secret",
            "https://jira.invalid/#private-fixture",
            "https://@jira.invalid",
            "https://user@jira.invalid",
            "https://user:private-fixture@jira.invalid",
            "https://jira.invalid\\ambiguous",
            "https://jira.invalid/path with space",
        ] {
            assert_eq!(
                configured_api_base(endpoint, true),
                Err(ConfiguredReadError::JiraUnavailable),
                "{endpoint}"
            );
            // No credential supplied: an accepted endpoint would return
            // CredentialUnavailable rather than the URL validation failure.
            let config = write_settings(dir.path(), endpoint, "fixture", "");
            let error = prepare_jira_read(dir.path(), &config, "fixture", issue(), limits())
                .err()
                .unwrap();
            assert_eq!(error, ConfiguredReadError::JiraUnavailable, "{endpoint}");
            assert!(!format!("{error:?} {error}").contains("private-fixture"));
        }
        assert!(configured_api_base("http://127.0.0.1:1234", false).is_err());
        for literal in ["http://127.0.0.1:1234", "http://[::1]:1234"] {
            assert_eq!(
                configured_api_base(literal, true).unwrap(),
                format!("{literal}/rest/api/2")
            );
        }
        assert_eq!(
            configured_api_base("https://jira.invalid/context", false).unwrap(),
            "https://jira.invalid/context/rest/api/2"
        );
    }

    #[test]
    fn owned_session_refuses_insecure_tls_before_credentials_without_changing_standalone() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_settings(dir.path(), "https://jira.invalid", "fixture", "");
        let mut fixture: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        fixture["network"]["accept_invalid_certs"] = json!(true);
        std::fs::write(&path, fixture.to_string()).unwrap();
        let session = ConfiguredReadSession::default();
        let control = ReadControl::new(Instant::now() + Duration::from_secs(3));
        assert_eq!(
            session
                .prepare(
                    dir.path(),
                    &path,
                    "fixture",
                    issue(),
                    limits(),
                    control.clone()
                )
                .err(),
            Some(ConfiguredReadError::InsecureTls)
        );
        assert!(!control.dispatch_started());
        assert_eq!(session.http_pool.len().unwrap(), 0);
        // Standalone still reaches the existing missing-credential check.
        assert_eq!(
            prepare_jira_read(dir.path(), &path, "fixture", issue(), limits()).err(),
            Some(ConfiguredReadError::CredentialUnavailable)
        );
    }

    #[tokio::test]
    async fn owner_session_checks_exact_deadline_cancel_and_reuses_only_its_pool() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_settings(
            dir.path(),
            "https://jira.invalid",
            "fixture",
            "synthetic-token",
        );
        let first = ConfiguredReadSession::default();
        let second = ConfiguredReadSession::default();
        let cancelled = ReadControl::new(Instant::now() + Duration::from_secs(3));
        cancelled.cancel();
        for (control, expected) in [
            (cancelled, ConfiguredReadError::Cancelled),
            (
                ReadControl::new(Instant::now()),
                ConfiguredReadError::Timeout,
            ),
            (
                ReadControl::new(Instant::now() + Duration::from_secs(60)),
                ConfiguredReadError::InvalidLimits,
            ),
        ] {
            assert_eq!(
                first
                    .prepare(dir.path(), &path, "fixture", issue(), limits(), control)
                    .err(),
                Some(expected)
            );
        }
        assert_eq!(first.http_pool.len().unwrap(), 0);
        for _ in 0..2 {
            let control = ReadControl::new(Instant::now() + Duration::from_secs(3));
            let exact = control.deadline();
            let prepared = first
                .prepare(dir.path(), &path, "fixture", issue(), limits(), control)
                .unwrap();
            assert_eq!(prepared.control.deadline(), exact);
            drop(prepared);
        }
        assert_eq!(first.http_pool.len().unwrap(), 1);
        assert_eq!(second.http_pool.len().unwrap(), 0);
        let prepared = second
            .prepare(
                dir.path(),
                &path,
                "fixture",
                issue(),
                limits(),
                ReadControl::new(Instant::now() + Duration::from_secs(3)),
            )
            .unwrap();
        drop(prepared);
        assert_eq!(second.http_pool.len().unwrap(), 1);
    }

    fn mock_prepared(
        operation: JiraReadOperation<'static>,
        handler: crate::client::MockHandler,
        cache: Option<Arc<CacheStore>>,
        input: usize,
        output: usize,
    ) -> PreparedJiraRead<'static> {
        PreparedJiraRead {
            context: ReadContext {
                http: RadarHttp::configured_read_mock(handler, cache),
                base: "https://jira.invalid/rest/api/2".into(),
                token: Zeroizing::new("synthetic-token".into()),
            },
            operation,
            budget: ReadBudget::new(input, output).unwrap(),
            control: ReadControl::new(Instant::now() + Duration::from_secs(5)),
        }
    }

    #[tokio::test]
    async fn configured_issue_strict_identity_body_and_wire_caps() {
        let value = json!({"key":"DEMO-1","fields":{"summary":"Türkçe"}});
        let body = value.to_string();
        let wire = serde_json::to_string_pretty(&value).unwrap().len() + 1;
        for (input, output, expected) in [
            (body.len(), wire, None),
            (body.len() - 1, wire, Some(ReadFailure::InputLimit)),
            (body.len(), wire - 1, Some(ReadFailure::OutputLimit)),
        ] {
            let body = body.clone();
            let prepared = mock_prepared(
                issue(),
                Arc::new(move |r| {
                    assert_eq!(r.method(), reqwest::Method::GET);
                    assert_eq!(r.url().path(), "/rest/api/2/issue/DEMO-1");
                    assert_eq!(r.headers()["authorization"], "Bearer synthetic-token");
                    assert!(r
                        .url()
                        .query_pairs()
                        .any(|(k, v)| k == "fields" && v.ends_with(",customfield_10000")));
                    (200, body.clone())
                }),
                None,
                input,
                output,
            );
            let result = prepared.execute().await;
            if let Some(failure) = expected {
                assert_eq!(result.unwrap_err(), ConfiguredReadError::Read(failure));
            } else {
                assert_eq!(result.unwrap(), value);
            }
        }
        let prepared = mock_prepared(
            issue(),
            Arc::new(|_| (200, r#"{"key":"OTHER-1","fields":{}}"#.into())),
            None,
            1024,
            1024,
        );
        assert_eq!(
            prepared.execute().await.unwrap_err(),
            ConfiguredReadError::Read(ReadFailure::InvalidResponse)
        );
    }

    #[tokio::test]
    async fn configured_search_success_requires_exact_cumulative_input_and_output_budget() {
        let first = json!({"total": 2, "issues": [{"key":"DEMO-1","fields":{"summary":"Türkçe"}}]});
        let second =
            json!({"total": 2, "issues": [{"key":"DEMO-2","fields":{"summary":"İkinci"}}]});
        let expected = json!({
            "startAt": 0, "maxResults": 3, "total": 2,
            "issues": [first["issues"][0].clone(), second["issues"][0].clone()],
            "returned": 2, "pages": 2, "complete": true, "next_start": null, "error": null
        });
        let first = first.to_string();
        let second = second.to_string();
        let input = first.len() + second.len();
        let wire = serde_json::to_string_pretty(&expected).unwrap().len() + 1;
        for (capacity, result) in [
            (wire, Ok(expected.clone())),
            (
                wire - 1,
                Err(ConfiguredReadError::Read(ReadFailure::OutputLimit)),
            ),
        ] {
            let calls = Arc::new(AtomicUsize::new(0));
            let seen = calls.clone();
            let first = first.clone();
            let second = second.clone();
            let prepared = mock_prepared(
                search(),
                Arc::new(move |request| {
                    let page = seen.fetch_add(1, Ordering::SeqCst);
                    let query: HashMap<_, _> = request.url().query_pairs().collect();
                    assert_eq!(request.method(), reqwest::Method::GET);
                    assert_eq!(request.url().path(), "/rest/api/2/search");
                    assert_eq!(query["jql"], "project = DEMO");
                    assert_eq!(query["fields"], "summary,status");
                    match page {
                        0 => {
                            assert_eq!(query["startAt"], "0");
                            assert_eq!(query["maxResults"], "3");
                            (200, first.clone())
                        }
                        1 => {
                            assert_eq!(query["startAt"], "1");
                            assert_eq!(query["maxResults"], "2");
                            (200, second.clone())
                        }
                        _ => panic!("unexpected page"),
                    }
                }),
                None,
                input,
                capacity,
            );
            assert_eq!(prepared.execute().await, result);
            assert_eq!(calls.load(Ordering::SeqCst), 2);
        }
    }

    #[tokio::test]
    async fn configured_search_refuses_malformed_pages_and_sanitizes_partial_http_error() {
        for first_failure in [true, false] {
            let calls = Arc::new(AtomicUsize::new(0));
            let seen = calls.clone();
            let prepared = mock_prepared(
                search(),
                Arc::new(move |r| {
                    assert_eq!(r.method(), reqwest::Method::GET);
                    assert_eq!(r.url().path(), "/rest/api/2/search");
                    let n = seen.fetch_add(1, Ordering::SeqCst);
                    if first_failure {
                        (200, r#"{"total":0,"error":"private-fixture"}"#.into())
                    } else if n == 0 {
                        (200, r#"{"total":3,"issues":[{"key":"DEMO-1"}]}"#.into())
                    } else {
                        (403, "private-fixture".into())
                    }
                }),
                None,
                4096,
                4096,
            );
            let error = prepared.execute().await.unwrap_err();
            if first_failure {
                assert_eq!(
                    error,
                    ConfiguredReadError::Read(ReadFailure::InvalidResponse)
                );
                assert_eq!(calls.load(Ordering::SeqCst), 1);
            } else {
                assert_eq!(
                    error,
                    ConfiguredReadError::Partial {
                        pages: 1,
                        returned: 1,
                        cause: ReadFailure::HttpStatus(403)
                    }
                );
                assert_eq!(calls.load(Ordering::SeqCst), 2);
            }
            assert!(!format!("{error:?} {error}").contains("private-fixture"));
        }
        let prepared = mock_prepared(
            issue(),
            Arc::new(|_| (401, "private-fixture".into())),
            None,
            128,
            128,
        );
        assert_eq!(
            prepared.execute().await.unwrap_err(),
            ConfiguredReadError::Read(ReadFailure::HttpStatus(401))
        );
    }

    #[tokio::test]
    async fn cancelled_response_or_retry_never_publishes_or_dispatches_again() {
        for status in [200, 429] {
            let dir = tempfile::tempdir().unwrap();
            let cache = Arc::new(CacheStore::open(&dir.path().join("cache.redb"), false).unwrap());
            let control = ReadControl::new(Instant::now() + Duration::from_secs(5));
            let cancel = control.clone();
            let calls = Arc::new(AtomicUsize::new(0));
            let seen = calls.clone();
            let mut prepared = mock_prepared(
                issue(),
                Arc::new(move |_| {
                    seen.fetch_add(1, Ordering::SeqCst);
                    cancel.cancel();
                    (status, r#"{"key":"DEMO-1","fields":{}}"#.into())
                }),
                Some(cache.clone()),
                4096,
                4096,
            );
            prepared.control = control;
            assert_eq!(
                prepared.execute().await.unwrap_err(),
                ConfiguredReadError::Cancelled
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert_eq!(cache.stats().unwrap().entries, 0);
        }
    }

    #[tokio::test]
    async fn configured_fresh_read_replaces_old_fixture_cache_without_reading_it() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(CacheStore::open(&dir.path().join("cache.redb"), false).unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let prepared = mock_prepared(
            issue(),
            Arc::new(move |_| {
                if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                    (
                        200,
                        r#"{"key":"DEMO-1","fields":{"summary":"old oversized test fixture"}}"#
                            .into(),
                    )
                } else {
                    (200, r#"{"key":"DEMO-1","fields":{}}"#.into())
                }
            }),
            Some(cache.clone()),
            r#"{"key":"DEMO-1","fields":{}}"#.len(),
            1024,
        );
        let descriptor = IssueReadRequest::new("DEMO-1", Some("customfield_10000")).unwrap();
        let req = prepared
            .context
            .http
            .get("https://jira.invalid/rest/api/2/issue/DEMO-1")
            .query(&[("fields", descriptor.fields())]);
        let cache_url = req.try_clone().unwrap().build().unwrap().url().to_string();
        let key = cache_key("fixture", "jira", &cache_url);
        assert_eq!(
            prepared.context.http.send_json(req, "Jira").await.unwrap()["fields"]["summary"],
            "old oversized test fixture"
        );
        assert!(
            matches!(cache.get(&key,"fixture").unwrap(), CacheHit::Fresh(bytes) if bytes.len() > r#"{"key":"DEMO-1","fields":{}}"#.len())
        );
        assert_eq!(
            prepared.execute().await.unwrap(),
            json!({"key":"DEMO-1","fields":{}})
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(
            matches!(cache.get(&key,"fixture").unwrap(), CacheHit::Fresh(bytes) if bytes == br#"{"key":"DEMO-1","fields":{}}"#)
        );
    }

    #[tokio::test]
    async fn expired_prepared_read_never_dispatches() {
        let mut prepared = mock_prepared(
            issue(),
            Arc::new(|_| panic!("expired read must not dispatch")),
            None,
            1024,
            1024,
        );
        prepared.control = ReadControl::new(Instant::now());
        assert_eq!(
            prepared.execute().await.unwrap_err(),
            ConfiguredReadError::Timeout
        );
    }

    #[tokio::test]
    async fn actual_configured_fixture_uses_pinned_local_settings_and_exact_get() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let config = write_settings(dir.path(), &url, "fixture", "synthetic-token");
        let prepared =
            prepare_jira_read(dir.path(), &config, "fixture", issue(), limits()).unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("GET /rest/api/2/issue/DEMO-1?fields="));
            assert!(line.contains("customfield_10000"));
            let mut authorized = false;
            loop {
                line.clear();
                if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
                authorized |= line
                    .trim()
                    .eq_ignore_ascii_case("authorization: Bearer synthetic-token");
            }
            assert!(authorized);
            let body = r#"{"key":"DEMO-1","fields":{}}"#;
            writer
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        assert_eq!(
            prepared.execute().await.unwrap(),
            json!({"key":"DEMO-1","fields":{}})
        );
        server.await.unwrap();
    }
    #[tokio::test]
    async fn actual_configured_redirect_is_a_sanitized_status_and_never_reaches_target() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let location = format!("http://{}/private-fixture", target.local_addr().unwrap());
        let url = format!("http://{}", listener.local_addr().unwrap());
        let config = write_settings(dir.path(), &url, "fixture", "synthetic-token");
        let prepared =
            prepare_jira_read(dir.path(), &config, "fixture", issue(), limits()).unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            writer.write_all(
                format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()
            ).await.unwrap();
        });
        let result = tokio::time::timeout(Duration::from_secs(10), prepared.execute()).await;
        // Join before asserting so a faulty client cannot leave a detached task.
        let mut server = server;
        match tokio::time::timeout(Duration::from_secs(2), &mut server).await {
            Ok(joined) => joined.unwrap(),
            Err(_) => {
                server.abort();
                let _ = server.await;
                panic!("redirect fixture server did not finish");
            }
        }
        let error = result.unwrap().unwrap_err();
        assert_eq!(
            error,
            ConfiguredReadError::Read(ReadFailure::HttpStatus(302))
        );
        assert!(!format!("{error:?} {error}").contains("private-fixture"));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), target.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn actual_configured_stalling_body_times_out_at_operation_deadline() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let config = write_settings(dir.path(), &url, "fixture", "synthetic-token");
        let prepared = prepare_jira_read(
            dir.path(),
            &config,
            "fixture",
            issue(),
            ReadLimits {
                timeout_seconds: 3,
                ..limits()
            },
        )
        .unwrap();
        let (body_started, body_seen) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            // A valid response header followed by an intentionally incomplete
            // body; the socket stays open until the test aborts and joins us.
            writer
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{")
                .await
                .unwrap();
            body_started.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        let result = tokio::time::timeout(Duration::from_secs(10), prepared.execute()).await;
        // Always cancel and join the task before assertions, including outer
        // watchdog failure. Never leave a listening/stalling fixture detached.
        server.abort();
        let stopped = server.await;
        assert!(stopped.unwrap_err().is_cancelled());
        assert!(body_seen.await.is_ok(), "fixture never began its response");
        assert_eq!(result.unwrap().unwrap_err(), ConfiguredReadError::Timeout);
    }
}
