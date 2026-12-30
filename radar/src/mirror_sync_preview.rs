//! One-page, read-only mirror preflight. Existing mirror metadata does not
//! establish historic origin authority; compare only against a separately
//! confirmed configured endpoint. No method here calls any mirror writer.
use crate::config::Settings;
use crate::mirror::{SyncLocalEvidence, SyncLocalSnapshot};
use crate::mirror_agent;
use crate::tools::McpToolSpec;
use anyhow::{anyhow, ensure, Result};
use reqwest::{header, Client, StatusCode, Url};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;
use zeroize::Zeroizing;

pub const TOOL: &str = "confluence_mirror_sync_preview";
const REMOTE_BODY_LIMIT: usize = 2 * 1024 * 1024;
const STORAGE_LIMIT: usize = 1024 * 1024;
const REQUEST_BUDGET_SECS: u64 = 10;
fn sha(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

fn canonical_endpoint(raw: &str) -> Result<Url> {
    ensure!(raw.len() <= 4096, "Invalid Confluence endpoint");
    let mut url = Url::parse(raw).map_err(|_| anyhow!("Invalid Confluence endpoint"))?;
    // Bearer credential must not traverse a plaintext non-loopback endpoint.
    let local = url
        .host_str()
        .and_then(|host| {
            host.trim_matches(|c| c == '[' || c == ']')
                .parse::<std::net::IpAddr>()
                .ok()
        })
        .is_some_and(|ip| ip.is_loopback());
    ensure!(
        (url.scheme() == "https" || (url.scheme() == "http" && local))
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && !url.path().contains('%'),
        "Unsafe Confluence preview endpoint"
    );
    let path = url.path().trim_end_matches('/');
    let content = if path.ends_with("/rest/api/content") {
        path.to_string()
    } else if path.ends_with("/rest/api") {
        format!("{path}/content")
    } else {
        format!("{path}/rest/api/content")
    };
    url.set_path(&content);
    Ok(url)
}

/// Construct only after separate explicit endpoint confirmation, and capture
/// credentials and network policy from that selected startup profile. No
/// settings reload can redirect an existing MCP scope to a different server.
pub(crate) struct RemoteScope {
    endpoint: Url,
    token: Zeroizing<String>,
    client: Client,
}

impl RemoteScope {
    pub(crate) fn from_settings(
        settings: &Settings,
        profile: Option<&str>,
        confirmed: &str,
    ) -> Result<Self> {
        let cfg = settings
            .profile(profile)
            .map_err(|_| anyhow!("Preview profile unavailable"))?
            .confluence
            .as_ref()
            .ok_or_else(|| anyhow!("Confluence preview configuration missing"))?;
        let endpoint = canonical_endpoint(
            &cfg.base_url("Confluence")
                .map_err(|_| anyhow!("Confluence preview endpoint missing"))?,
        )?;
        ensure!(
            endpoint == canonical_endpoint(confirmed)?,
            "Confirmed endpoint differs from configured profile"
        );
        // Exact evidence is not credible when TLS certificate checks are disabled.
        ensure!(
            endpoint.scheme() != "https" || !settings.network.accept_invalid_certs,
            "Confluence preview requires validated HTTPS certificates"
        );
        ensure!(
            settings.network.timeout_seconds > 0,
            "Invalid preview timeout"
        );
        let token = cfg
            .resolved_token()
            .map_err(|_| anyhow!("Confluence preview credential unavailable"))?;
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(
                settings.network.timeout_seconds.min(REQUEST_BUDGET_SECS),
            ))
            .danger_accept_invalid_certs(false)
            .pool_max_idle_per_host(1)
            .tcp_nodelay(true)
            .gzip(true)
            .brotli(true)
            .user_agent(concat!("radar-cli/", env!("CARGO_PKG_VERSION")));
        if settings.network.bypass_proxy {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|_| anyhow!("Confluence preview client unavailable"))?;
        Ok(Self {
            endpoint,
            token,
            client,
        })
    }

    async fn observe(&self, id: &str) -> std::result::Result<RemoteSnapshot, &'static str> {
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| "remote_unavailable")?
            .push(id);
        let response = self
            .client
            .get(url)
            .bearer_auth(&*self.token)
            .header(header::CACHE_CONTROL, "no-cache, no-store")
            .query(&[("expand", "body.storage,version,space,ancestors")])
            .send()
            .await
            .map_err(|_| "remote_unavailable")?;
        match response.status() {
            StatusCode::NOT_FOUND => return Err("remote_not_found_unconfirmed"),
            StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => return Err("remote_access_denied"),
            StatusCode::PARTIAL_CONTENT => return Err("remote_partial"),
            StatusCode::OK => {}
            _ => return Err("remote_unavailable"),
        }
        // A cache that explicitly reports an aged or warning-bearing response
        // cannot be used as fresh evidence. No-cache alone is not proof.
        if response
            .headers()
            .get_all(header::AGE)
            .iter()
            .any(|age| age.to_str().ok().and_then(|v| v.parse::<u64>().ok()) != Some(0))
            || response.headers().contains_key(header::WARNING)
        {
            return Err("remote_stale_response");
        }
        if response.headers().contains_key(header::CONTENT_RANGE)
            || response.headers().contains_key(header::LINK)
        {
            return Err("remote_partial");
        }
        let text =
            crate::client::read_bounded_text(response, "Mirror sync preview", REMOTE_BODY_LIMIT)
                .await
                .map_err(|_| "remote_partial")?;
        // Generic bounded reader has intentionally lossy UTF-8 display behavior.
        // For evidence reject the replacement character instead of guessing.
        if text.contains('�') {
            return Err("remote_partial");
        }
        parse_remote(&text, id)
    }

    pub(crate) async fn preview(&self, local: &mirror_agent::Scope, id: &str) -> Result<Value> {
        ensure!(
            numeric_id(id),
            "Canonical positive numeric page ID required"
        );
        let mut result = json!({
            "schema":1,"page_id":id,"source":"mirror_sync_preview",
            "endpoint_sha256":sha(self.endpoint.as_str()),"origin_verified":false,
            "apply_available":false,"write_allowed":false,
            "complete":false,"issue_count":1,"remote_checked":false,
            "outcome":"local_incomplete","local":null,"remote":null
        });
        let snapshot = match local.sync_preview_snapshot(id) {
            Ok(SyncLocalEvidence::Active(snapshot)) => snapshot,
            other => {
                result["outcome"] = json!(match other {
                    Ok(SyncLocalEvidence::Missing) => "local_missing",
                    Ok(SyncLocalEvidence::Stale) => "local_stale",
                    Ok(SyncLocalEvidence::Ambiguous) => "local_ambiguous",
                    _ => "local_incomplete",
                });
                return Ok(result);
            }
        };
        let dirty = snapshot.content_sha256 != snapshot.meta.content_hash;
        result["local"] = json!({"version":snapshot.meta.version,"dirty":dirty,
            "content_sha256":snapshot.content_sha256,"baseline_sha256":snapshot.meta.baseline_hash,
            "revision":snapshot.revision});
        result["remote_checked"] = json!(true);
        // Two complete reads detect disagreement, not simultaneous global
        // transactions. Bound the total remote comparison independently.
        let remote = tokio::time::timeout(Duration::from_secs(2 * REQUEST_BUDGET_SECS), async {
            let first = self.observe(id).await?;
            let second = self.observe(id).await?;
            if first != second {
                return Err("remote_changed_during_check");
            }
            Ok(first)
        })
        .await
        .unwrap_or(Err("remote_unavailable"));

        // Always re-observe local identity/hash/catalog—even when the remote
        // request fails. Never present a stale local revision as current.
        match local.sync_preview_snapshot(id) {
            Ok(SyncLocalEvidence::Active(after)) if after.revision == snapshot.revision => {}
            _ => {
                result["outcome"] = json!("local_changed_during_check");
                result["local"] = Value::Null;
                return Ok(result);
            }
        }
        let remote = match remote {
            Ok(observed) => observed,
            Err(reason) => {
                result["outcome"] = json!(reason);
                return Ok(result);
            }
        };
        let (outcome, location_changed, metadata_changed) = classify(&snapshot, &remote, dirty);
        result["remote"] = json!({"version":remote.version,"storage_sha256":remote.storage_sha256,
            "location_changed":location_changed,"metadata_changed":metadata_changed});
        result["outcome"] = json!(outcome);
        result["complete"] = json!(true);
        result["issue_count"] = json!(0);
        // Complete means a bounded observation only, never sync authorization.
        Ok(result)
    }

    pub(crate) async fn call(&self, local: &mirror_agent::Scope, args: &Value) -> Result<Value> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            page_id: String,
        }
        ensure!(args.is_object(), "Preview expects a page_id object");
        let args: Args = serde_json::from_value(args.clone())
            .map_err(|_| anyhow!("Invalid mirror preview arguments"))?;
        self.preview(local, &args.page_id).await
    }
}

fn numeric_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0] != b'0'
        && s.bytes().all(|b| b.is_ascii_digit())
}
fn metadata_text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
#[derive(Debug, PartialEq, Eq)]
struct RemoteSnapshot {
    version: u64,
    title: String,
    space: String,
    ancestors: Vec<(String, String)>,
    storage_sha256: String,
}
#[derive(Deserialize)]
struct RemotePage {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    title: String,
    version: Version,
    space: Space,
    ancestors: Vec<Ancestor>,
    body: Body,
}
#[derive(Deserialize)]
struct Version {
    number: u64,
}
#[derive(Deserialize)]
struct Space {
    key: String,
}
#[derive(Deserialize)]
struct Ancestor {
    id: String,
    title: String,
}
#[derive(Deserialize)]
struct Body {
    storage: Storage,
}
#[derive(Deserialize)]
struct Storage {
    representation: String,
    value: String,
}

fn parse_remote(text: &str, id: &str) -> std::result::Result<RemoteSnapshot, &'static str> {
    // Typed decoding directly from JSON rejects duplicate consumed fields.
    // Validate object shapes too, since a derived serde struct accepts arrays.
    // Unconsumed Confluence metadata is allowed, never used as evidence.
    let page: RemotePage = serde_json::from_str(text).map_err(|_| "remote_partial")?;
    let shape: Value = serde_json::from_str(text).map_err(|_| "remote_partial")?;
    if !shape.is_object()
        || !shape["version"].is_object()
        || !shape["space"].is_object()
        || !shape["body"].is_object()
        || !shape["body"]["storage"].is_object()
        || !shape["ancestors"]
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_object))
    {
        return Err("remote_partial");
    }
    if page.id != id || page.kind != "page" {
        return Err("remote_identity_mismatch");
    }
    if page.status != "current" {
        return Err("remote_not_current");
    }
    let mut seen = std::collections::BTreeSet::new();
    if page.version.number == 0
        || !metadata_text(&page.title, 2048)
        || !metadata_text(&page.space.key, 256)
        || page.body.storage.representation != "storage"
        || page.body.storage.value.len() > STORAGE_LIMIT
        || page.ancestors.len() > 64
        || !page.ancestors.iter().all(|a| {
            numeric_id(&a.id)
                && a.id != id
                && metadata_text(&a.title, 2048)
                && seen.insert(a.id.clone())
        })
    {
        return Err("remote_partial");
    }
    Ok(RemoteSnapshot {
        version: page.version.number,
        title: page.title,
        space: page.space.key,
        ancestors: page
            .ancestors
            .into_iter()
            .map(|a| (a.id, a.title))
            .collect(),
        storage_sha256: sha(&page.body.storage.value),
    })
}

fn classify(
    local: &SyncLocalSnapshot,
    remote: &RemoteSnapshot,
    dirty: bool,
) -> (&'static str, bool, bool) {
    let location_changed = local.meta.space != remote.space
        || local
            .meta
            .ancestors
            .iter()
            .map(|a| a.id.as_str())
            .ne(remote.ancestors.iter().map(|(id, _)| id.as_str()));
    let metadata_changed = local.meta.title != remote.title
        || location_changed
        || local
            .meta
            .ancestors
            .iter()
            .map(|a| a.title.as_str())
            .ne(remote.ancestors.iter().map(|(_, title)| title.as_str()));
    let outcome = if remote.version < local.meta.version {
        "remote_version_regressed"
    } else if location_changed {
        "remote_location_changed"
    } else if remote.version == local.meta.version
        && (metadata_changed || remote.storage_sha256 != local.meta.baseline_hash)
    {
        "same_version_drift"
    } else if remote.version > local.meta.version && dirty {
        "both_changed"
    } else if remote.version > local.meta.version {
        "remote_ahead_review"
    } else if dirty {
        "local_dirty"
    } else {
        "matching_observation"
    };
    (outcome, location_changed, metadata_changed)
}

pub(crate) fn spec() -> McpToolSpec {
    McpToolSpec{
        effect: crate::tools::McpEffect::RemoteRead,
        name: TOOL,
        description:"Explicitly opted-in pinned local mirror plus separately confirmed configured HTTPS endpoint: compare one exact active page ID with fresh bounded remote facts. Metadata/hashes only, no content, writes, pull, sync, push, stale retirement, move or approval. Historic origin is unproven.",
        input_schema:json!({"type":"object","properties":{"page_id":{"type":"string","pattern":"^[1-9][0-9]{0,63}$"}},"required":["page_id"],"additionalProperties":false})
    }
}
