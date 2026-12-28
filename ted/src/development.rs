//! Exact, reviewable development-task preparation. No Git modification, PR
//! merge, deploy or Jira transition occurs here. The only external write is a
//! separately confirmed, snapshot-bound creation of ONE missing development
//! task; unknown dispatch outcomes leave a permanent local fence.
use crate::{
    config::TedConfig,
    radar_bridge::{RadarBridge, ReadRequest, WriteRequest, valid_identifier, valid_issue_key},
    work::{Store, Work},
};
use anyhow::{Context, Result, bail, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, Metadata, OpenOptions},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAX_SERVICES: usize = 12;
const MAX_CHILDREN: usize = 40;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DevelopmentConfig {
    pub enabled: bool,
    /// Explicit single-writer opt-in; absence permits preview only.
    pub authority: Option<DevelopmentAuthority>,
    pub issue_type: String,
    pub parent_types: Vec<String>,
    /// Exact Jira field that explicitly identifies a service (not a summary guess).
    pub service_field: String,
    /// Exact Jira custom field ID for Content Type; value is mandatory per service.
    pub content_type_field: String,
    pub services: BTreeMap<String, ServiceConfig>,
}

impl Default for DevelopmentConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            authority: None,
            issue_type: "Development Task".into(),
            parent_types: vec!["Story".into(), "Bug".into()],
            service_field: String::new(),
            content_type_field: String::new(),
            services: BTreeMap::new(),
        }
    }
}

/// Local installation enrollment is not human approval or global uniqueness.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DevelopmentAuthority {
    pub single_writer: bool,
    pub site: String,
    pub project: String,
    pub fingerprint: String,
}

fn scope_valid(site: &str, project: &str) -> Result<()> {
    ensure!(
        clean_text(site, 512)
            && (site.starts_with("https://") || site.starts_with("http://"))
            && site.ends_with("/rest/api/2")
            && !site.contains(['@', '?', '#'])
            && valid_issue_key(&format!("{project}-1")),
        "Exact Jira API site and uppercase project identity required"
    );
    Ok(())
}

impl DevelopmentAuthority {
    fn validate(&self) -> Result<()> {
        scope_valid(&self.site, &self.project)?;
        ensure!(
            self.single_writer,
            "Development authority requires explicit single_writer=true"
        );
        ensure!(
            self.fingerprint.len() == 64 && self.fingerprint.bytes().all(|b| b.is_ascii_hexdigit()),
            "Configure an enrolled local authority fingerprint"
        );
        Ok(())
    }
}

fn canonical_machine_id(raw: &str) -> Result<String> {
    let normalized = raw.trim().replace('-', "").to_ascii_lowercase();
    ensure!(
        normalized.len() == 32
            && normalized.bytes().all(|b| b.is_ascii_hexdigit())
            && normalized.bytes().any(|b| b != b'0'),
        "Stable local device identity unavailable"
    );
    Ok(normalized)
}

#[cfg(windows)]
fn machine_id() -> Result<String> {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
    };
    let key: Vec<u16> = r"SOFTWARE\Microsoft\Cryptography"
        .encode_utf16()
        .chain([0])
        .collect();
    let value: Vec<u16> = "MachineGuid".encode_utf16().chain([0]).collect();
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    ensure!(
        result == 0
            && size >= 2
            && size.is_multiple_of(2)
            && size as usize <= buf.len() * 2
            && buf[size as usize / 2 - 1] == 0,
        "Stable local device identity unavailable"
    );
    let raw = String::from_utf16(&buf[..size as usize / 2 - 1])
        .map_err(|_| anyhow::anyhow!("Stable local device identity unavailable"))?;
    canonical_machine_id(&raw)
}

#[cfg(target_os = "macos")]
fn machine_id() -> Result<String> {
    // Fixed local system executable, no shell, never log its raw output.
    let out = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .output()
        .map_err(|_| anyhow::anyhow!("Stable local device identity unavailable"))?;
    ensure!(
        out.status.success() && out.stdout.len() <= 128 * 1024,
        "Stable local device identity unavailable"
    );
    let text = std::str::from_utf8(&out.stdout)
        .map_err(|_| anyhow::anyhow!("Stable local device identity unavailable"))?;
    let ids = text
        .lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix("\"IOPlatformUUID\" = \"")
                .and_then(|s| s.strip_suffix('"'))
        })
        .collect::<Vec<_>>();
    ensure!(ids.len() == 1, "Stable local device identity unavailable");
    canonical_machine_id(ids[0])
}

#[cfg(target_os = "linux")]
fn machine_id() -> Result<String> {
    let raw = std::fs::read_to_string("/etc/machine-id")
        .map_err(|_| anyhow::anyhow!("Stable local device identity unavailable"))?;
    canonical_machine_id(&raw)
}
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn machine_id() -> Result<String> {
    bail!("Stable local device identity unavailable")
}

fn fingerprint_for(state_dir: &Path, site: &str, project: &str, device: &str) -> Result<String> {
    scope_valid(site, project)?;
    let dir = open_dir(state_dir)?;
    let canonical = state_dir
        .canonicalize()
        .context("Canonical authority state directory unavailable")?;
    pin_current(&canonical, &dir)?;
    let canonical = canonical
        .to_str()
        .context("Canonical authority state directory cannot be represented")?;
    // Scoped local enrollment fingerprint, not a secret nor an authorization.
    // Never return/serialize the raw machine identifier.
    sha(
        &json!({"domain":"ted-development-local-authority-v1","device":device,
        "state_dir":canonical,"site":site,"project":project}),
    )
}

/// Operator diagnostic only: prints a scoped fingerprint, never enrolls or approves.
pub fn authority_fingerprint(state_dir: &Path, site: &str, project: &str) -> Result<String> {
    fingerprint_for(state_dir, site, project, &machine_id()?)
}

fn authority_local(cfg: &DevelopmentConfig, state_dir: &Path, key: &str) -> Result<()> {
    authority_local_using(cfg, state_dir, key, authority_fingerprint)
}
fn authority_local_using(
    cfg: &DevelopmentConfig,
    state_dir: &Path,
    key: &str,
    fingerprint: impl FnOnce(&Path, &str, &str) -> Result<String>,
) -> Result<()> {
    let a = cfg
        .authority
        .as_ref()
        .context("Development mutation disabled: local single-writer authority not enrolled")?;
    a.validate()?;
    ensure!(
        key.split_once('-')
            .is_some_and(|(project, _)| project == a.project),
        "Development mutation denied: authority project mismatch"
    );
    ensure!(
        fingerprint(state_dir, &a.site, &a.project)? == a.fingerprint,
        "Development mutation denied: configured authority belongs to a different device/state directory"
    );
    Ok(())
}
fn authority_context(
    cfg: &DevelopmentConfig,
    state_dir: &Path,
    key: &str,
    context: &Value,
) -> Result<()> {
    authority_local(cfg, state_dir, key)?;
    let a = cfg.authority.as_ref().expect("local authority validated");
    ensure!(
        context["site"] == a.site,
        "Development mutation denied: fresh Jira site differs from authority scope"
    );
    Ok(())
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConfig {
    /// Exact observed Jira field values (may differ from the create payload).
    pub service_match: Value,
    pub content_type_match: Value,
    /// Explicit fields to submit: service, Content Type and other required fields.
    pub create_fields: Map<String, Value>,
    /// Exact service name yielded by the deployment summary regex.
    pub deployment_service: String,
    /// Target-environment key -> exact shared live-versions key and ref kind.
    pub live: BTreeMap<String, LiveSource>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LiveSource {
    pub key: String,
    pub kind: RefKind,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    Branch,
    Tag,
}

fn field_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
fn clean_text(s: &str, max: usize) -> bool {
    !s.is_empty() && s.trim() == s && s.len() <= max && !s.chars().any(char::is_control)
}
fn present(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty() && !s.chars().any(char::is_control),
        Value::Array(v) => !v.is_empty() && v.iter().all(present),
        Value::Object(v) => !v.is_empty() && v.values().all(present),
        _ => true,
    }
}
fn creation_value(v: &Value) -> bool {
    present(v) && serde_json::to_vec(v).is_ok_and(|bytes| bytes.len() <= 4096)
}
fn create_matches_read(write: &Value, read: &Value) -> bool {
    match (write, read) {
        (Value::Object(w), Value::Object(r)) => {
            !w.is_empty()
                && w.iter()
                    .all(|(k, v)| r.get(k).is_some_and(|rv| create_matches_read(v, rv)))
        }
        (Value::Array(w), Value::Array(r)) => {
            w.len() == r.len() && w.iter().zip(r).all(|(w, r)| create_matches_read(w, r))
        }
        _ => write == read,
    }
}
impl DevelopmentConfig {
    pub fn validate(&self) -> Result<()> {
        if let Some(authority) = &self.authority {
            authority.validate()?;
        }
        if !self.enabled {
            return Ok(());
        }
        ensure!(
            clean_text(&self.issue_type, 80)
                && !self.parent_types.is_empty()
                && self.parent_types.iter().all(|t| clean_text(t, 80)),
            "Configure exact Jira development and parent issue types"
        );
        ensure!(
            field_id(&self.service_field)
                && self.service_field != self.content_type_field
                && !matches!(
                    self.service_field.as_str(),
                    "project" | "issuetype" | "summary" | "description" | "parent" | "subtasks"
                )
                && self
                    .content_type_field
                    .strip_prefix("customfield_")
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())),
            "Configure distinct Jira service and Content Type field IDs"
        );
        ensure!(
            !self.services.is_empty() && self.services.len() <= 128,
            "Configure explicit development service mappings (1..128)"
        );
        let mut repo_matches = Vec::<&Value>::new();
        for (name, service) in &self.services {
            ensure!(
                valid_identifier(name)
                    && name.len() <= 80
                    && clean_text(&service.deployment_service, 160)
                    && creation_value(&service.service_match)
                    && creation_value(&service.content_type_match),
                "Invalid development service mapping"
            );
            ensure!(
                !repo_matches.contains(&&service.service_match),
                "Development service evidence must be unique"
            );
            repo_matches.push(&service.service_match);
            ensure!(
                (2..=30).contains(&service.create_fields.len())
                    && service.create_fields.get(&self.service_field).is_some_and(
                        |v| creation_value(v) && create_matches_read(v, &service.service_match)
                    )
                    && service
                        .create_fields
                        .get(&self.content_type_field)
                        .is_some_and(|v| creation_value(v)
                            && create_matches_read(v, &service.content_type_match)),
                "Every service needs explicit Content Type and service creation values"
            );
            for (field, value) in &service.create_fields {
                ensure!(
                    field_id(field)
                        && !matches!(
                            field.as_str(),
                            "project"
                                | "issuetype"
                                | "summary"
                                | "description"
                                | "parent"
                                | "subtasks"
                        )
                        && creation_value(value),
                    "Invalid development creation field or value"
                );
            }
            ensure!(!service.live.is_empty() && service.live.iter().all(|(env, source)|
                valid_identifier(env) && valid_identifier(&source.key)),
                "Configure exact live-version key per target environment");
        }
        Ok(())
    }

    /// The old generic subtask adapter cannot dispatch the configured
    /// development issue type with no field/child/approval evidence.
    pub fn guard_legacy_create(&self, requested: &str) -> Result<()> {
        ensure!(
            !requested.eq_ignore_ascii_case(&self.issue_type)
                && !requested.eq_ignore_ascii_case("Development Task"),
            "Development tasks require `ted work development-preflight` and an exact confirmed apply; generic subtask creation is not authorized"
        );
        Ok(())
    }
}

fn check_fresh(v: &Value) -> Result<()> {
    ensure!(
        v["_radar_cache"]["status"] != "stale",
        "Stale upstream evidence; retry the read, no write"
    );
    Ok(())
}

fn sha(value: &Value) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
fn exact_key(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| s.len() <= 80 && valid_issue_key(s))
        .context("Missing or invalid exact Jira key")
}
fn repo_parts(repo: &str) -> Result<(&str, &str)> {
    let (p, r) = repo
        .split_once('/')
        .context("An exact PROJECT/repo mapping is required")?;
    ensure!(
        valid_identifier(p) && valid_identifier(r),
        "Invalid repository mapping"
    );
    Ok((p, r))
}
fn full_sha(v: &Value) -> Result<String> {
    let s = v.as_str().context("Missing full commit SHA")?;
    crate::git_diff::validate_object_id(s)?;
    Ok(s.to_ascii_lowercase())
}
fn bool_true(v: &Value) -> bool {
    v == &Value::Bool(true)
}

/// Ref kind comes from explicit configuration. No implicit HEAD, latest release
/// or ambiguous branch/tag interpretation.
fn normalize_live(raw: &str, kind: RefKind) -> Result<String> {
    let name = match kind {
        RefKind::Branch => {
            ensure!(
                !raw.starts_with("refs/tags/"),
                "Configured live ref kind conflicts with recorded tag"
            );
            raw.strip_prefix("refs/heads/")
                .or_else(|| raw.strip_prefix("refs/remotes/origin/"))
                .or_else(|| raw.strip_prefix("origin/"))
                .unwrap_or(raw)
        }
        RefKind::Tag => {
            ensure!(
                !raw.starts_with("refs/heads/")
                    && !raw.starts_with("origin/")
                    && !raw.starts_with("refs/remotes/"),
                "Configured live ref kind conflicts with recorded branch"
            );
            raw.strip_prefix("refs/tags/").unwrap_or(raw)
        }
    };
    ensure!(
        clean_text(name, 240)
            && !name.starts_with(['-', '/', '.'])
            && !name.starts_with("refs/")
            && !name.contains("..")
            && !name.ends_with('/')
            && !name.contains("//")
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "-_./".contains(c)),
        "Recorded live ref is not an unambiguous branch/tag name"
    );
    Ok(format!(
        "refs/{}/{name}",
        if matches!(kind, RefKind::Branch) {
            "heads"
        } else {
            "tags"
        }
    ))
}

fn approval_snapshot(work: &Work) -> Result<Value> {
    ensure!(
        crate::analysis_work::development_status(work).0,
        "Exact approved analysis and bound development session are required before development preflight"
    );
    let state = work
        .analysis
        .as_ref()
        .filter(|a| a.ready())
        .context("Exact approved analysis revision is required before development preflight")?;
    Ok(json!({"revision":state.revision, "digest":sha(&serde_json::to_value(&state.approval)?)?}))
}

fn local_packages(work: &Work, repo: &str, child: Option<&str>) -> Result<Value> {
    let (_, slug) = repo_parts(repo)?;
    // Legacy slug-only or empty work package prevents guessing a second package.
    let candidates = work
        .packages
        .iter()
        .filter(|p| {
            p.repo.eq_ignore_ascii_case(repo)
                || p.repo.eq_ignore_ascii_case(slug)
                || child.is_some_and(|key| p.subtask == key)
        })
        .collect::<Vec<_>>();
    ensure!(
        candidates.len() <= 1,
        "Multiple local packages claim the same service"
    );
    if let Some(p) = candidates.first() {
        ensure!(
            p.repo == repo && (p.subtask.is_empty() || child == Some(p.subtask.as_str())),
            "Existing local package does not prove the exact repository/task"
        );
        ensure!(clean_text(&p.title, 240), "Invalid local package title");
        Ok(json!({"id":p.id,"title":p.title,"repo":p.repo,"branch":p.branch,"subtask":p.subtask}))
    } else {
        Ok(Value::Null)
    }
}

fn jira_id(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        !s.is_empty()
            && s.len() <= 80
            && !s.starts_with('0')
            && s.bytes().all(|b| b.is_ascii_digit())
    })
}
fn child_keys(parent: &Value, key: &str, cfg: &DevelopmentConfig) -> Result<Vec<String>> {
    check_fresh(parent)?;
    ensure!(
        parent["key"] == key
            && jira_id(&parent["id"])
            && parent["fields"]["issuetype"]["subtask"] == false
            && parent["fields"]["issuetype"]["name"]
                .as_str()
                .is_some_and(|s| cfg.parent_types.iter().any(|x| x == s)),
        "Parent is not an exact configured Story/Bug"
    );
    let rows = parent["fields"]["subtasks"]
        .as_array()
        .context("Jira parent did not return complete subtask inventory")?;
    ensure!(
        rows.len() <= MAX_CHILDREN,
        "Too many child tasks; review manually"
    );
    let mut keys = BTreeSet::new();
    for row in rows {
        let child = exact_key(&row["key"])?;
        ensure!(
            child != key
                && child.split_once('-').map(|(p, _)| p) == key.split_once('-').map(|(p, _)| p)
                && keys.insert(child.to_owned()),
            "Invalid/duplicate Jira child"
        );
    }
    Ok(keys.into_iter().collect())
}

fn child_identity(
    child: &Value,
    key: &str,
    parent: &str,
    cfg: &DevelopmentConfig,
) -> Result<Value> {
    check_fresh(child)?;
    ensure!(
        child["key"] == key
            && jira_id(&child["id"])
            && key.split_once('-').map(|(p, _)| p) == parent.split_once('-').map(|(p, _)| p)
            && child["fields"]["parent"]["key"] == parent
            && child["fields"]["issuetype"]["subtask"] == true,
        "Jira child relation is not exact"
    );
    let issue_type = child["fields"]["issuetype"]["name"]
        .as_str()
        .filter(|s| clean_text(s, 80))
        .context("Child issue type missing")?;
    let fields = &child["fields"];
    let evidence = json!({"key":key,"id":child["id"],"type":issue_type,
        "service":fields[&cfg.service_field],"content_type":fields[&cfg.content_type_field]});
    Ok(evidence)
}

fn identify_services<'a>(
    cfg: &'a DevelopmentConfig,
    children: &'a [Value],
) -> Result<BTreeMap<String, String>> {
    let mut existing = BTreeMap::new();
    for child in children {
        if child["type"] != cfg.issue_type {
            continue;
        }
        let services: Vec<_> = cfg
            .services
            .iter()
            .filter(|(_, s)| child["service"] == s.service_match)
            .collect();
        ensure!(
            services.len() == 1,
            "Existing development task service identity unknown/ambiguous; do not create a duplicate"
        );
        let (name, service) = services[0];
        ensure!(
            child["content_type"] == service.content_type_match,
            "Existing development task has missing or different Content Type; fix explicitly instead of duplicating"
        );
        ensure!(
            existing
                .insert(name.clone(), exact_key(&child["key"])?.to_owned())
                .is_none(),
            "Multiple development tasks for a service; resolve before creating more"
        );
    }
    Ok(existing)
}

fn deploy_tasks(
    data: &Value,
    cfg: &TedConfig,
    wanted: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>> {
    check_fresh(data)?;
    ensure!(
        bool_true(&data["complete"]) && data["startAt"] == 0 && data["error"].is_null(),
        "Incomplete deployment issue search; no exact target can be chosen"
    );
    let rows = data["issues"]
        .as_array()
        .context("Missing deployment issue list")?;
    ensure!(
        data["total"].as_u64() == Some(rows.len() as u64) && rows.len() <= 100,
        "Deployment inventory size mismatch"
    );
    let re = regex::Regex::new(&cfg.deploy.service_pattern)
        .context("Invalid deployment service pattern")?;
    ensure!(
        re.captures_len() > 1,
        "Deployment service pattern must explicitly capture the service"
    );
    let mut found = BTreeMap::new();
    let mut keys = BTreeSet::new();
    for row in rows {
        let key = exact_key(&row["key"])?;
        ensure!(keys.insert(key), "Duplicate deployment task evidence");
        let summary = row["fields"]["summary"]
            .as_str()
            .context("Deployment task summary missing")?;
        let service = re
            .captures(summary)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().trim())
            .filter(|s| !s.is_empty())
            .context("Deployment service cannot be determined from configured pattern")?;
        if wanted.contains(service) {
            ensure!(
                found.insert(service.to_owned(), key.to_owned()).is_none(),
                "Multiple Deployment tasks match service/environment"
            );
        }
    }
    ensure!(
        wanted.iter().all(|s| found.contains_key(s)),
        "Missing exact Deployment task in configured environment"
    );
    Ok(found)
}

fn branch_matches(data: &Value, expected: impl Fn(&str) -> bool) -> Result<(String, String)> {
    check_fresh(data)?;
    ensure!(
        data["isLastPage"] == true && data["start"].as_u64() == Some(0),
        "Bitbucket branch list incomplete; no exact match can be established"
    );
    let rows = data["values"].as_array().context("Missing branch list")?;
    let mut found = Vec::new();
    for b in rows {
        let name = b["displayId"]
            .as_str()
            .context("Malformed Bitbucket branch identity")?;
        ensure!(
            b["id"] == format!("refs/heads/{name}"),
            "Bitbucket branch namespace mismatch"
        );
        if expected(name) {
            found.push((name.to_string(), full_sha(&b["latestCommit"])?));
        }
    }
    ensure!(
        found.len() == 1,
        "Expected exactly one matching Bitbucket branch"
    );
    Ok(found.remove(0))
}

async fn resolve_live(bridge: &RadarBridge<'_>, repo: &str, reference: &str) -> Result<String> {
    let (project, repo) = repo_parts(repo)?;
    if let Some(name) = reference.strip_prefix("refs/heads/") {
        let data = bridge
            .read(ReadRequest::BitbucketBranches {
                project,
                repo,
                filter: name,
            })
            .await?;
        return Ok(branch_matches(&data, |s| s == name)?.1);
    }
    ensure!(
        reference.starts_with("refs/tags/"),
        "Unsupported live ref kind"
    );
    let data = bridge
        .read(ReadRequest::BitbucketCommits {
            project,
            repo,
            reference,
            limit: 1,
        })
        .await?;
    check_fresh(&data)?;
    let rows = data["values"]
        .as_array()
        .context("Missing exact tag commit history")?;
    ensure!(
        rows.len() == 1 && data["start"].as_u64() == Some(0),
        "Exact tag commit could not be resolved"
    );
    full_sha(&rows[0]["id"])
}

async fn resolve_target(
    bridge: &RadarBridge<'_>,
    config: &TedConfig,
    repo: &str,
    task: &str,
) -> Result<(String, String)> {
    ensure!(
        config.deploy.repos.iter().any(|r| r == repo),
        "Repository not explicitly allowed by deploy.repos"
    );
    let (project, repo) = repo_parts(repo)?;
    ensure!(
        config.deploy.branch_pattern.contains("{key}"),
        "Deployment branch pattern must bind exact task key"
    );
    let re = regex::Regex::new(
        &config
            .deploy
            .branch_pattern
            .replace("{key}", &regex::escape(task)),
    )?;
    let data = bridge
        .read(ReadRequest::BitbucketBranches {
            project,
            repo,
            filter: task,
        })
        .await?;
    branch_matches(&data, |s| {
        s.starts_with("epic/")
            && re
                .find(s)
                .is_some_and(|m| m.start() == 0 && m.end() == s.len())
            && s.strip_prefix("epic/")
                .and_then(|n| n.strip_prefix(task))
                .is_some_and(|tail| tail.is_empty() || tail.starts_with(['_', '-']))
    })
}

fn planned_body(
    key: &str,
    cfg: &DevelopmentConfig,
    service_name: &str,
    s: &ServiceConfig,
    title: &str,
) -> Value {
    let project = key.split_once('-').expect("validated key").0;
    let mut fields = s.create_fields.clone();
    fields.insert("project".into(), json!({"key":project}));
    fields.insert("parent".into(), json!({"key":key}));
    fields.insert("summary".into(), json!(title));
    fields.insert("issuetype".into(), json!({"name":cfg.issue_type}));
    fields.insert(
        "description".into(),
        json!(format!(
            "Development task of {key}; configured service: {service_name}."
        )),
    );
    json!({"fields":fields})
}

fn guard_check(v: &Value, cfg: &DevelopmentConfig, body: &Value) -> Result<Value> {
    check_fresh(v)?;
    let check = &v["check"];
    ensure!(
        v["dry_run"] == true
            && v["body"] == *body
            && check["checked"] == true
            && check["ok"] == true
            && check["metadata_complete"] == true
            && check["subtask"] == true
            && check["missing_required"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && check["unknown_fields"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "Jira create metadata is incomplete or required/unknown fields are unresolved"
    );
    ensure!(
        check["field_names"][&cfg.content_type_field]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("Content Type")),
        "Configured Content Type field is not confirmed by Jira create metadata"
    );
    Ok(check.clone())
}

fn service_config<'a>(cfg: &'a TedConfig, name: &str) -> Result<(&'a ServiceConfig, &'a str)> {
    let service = cfg
        .jira
        .development
        .services
        .get(name)
        .context("Service is not explicitly configured")?;
    let repo = cfg
        .releases
        .repos
        .get(name)
        .context("Service needs exact releases.repos mapping; default project not allowed")?;
    repo_parts(repo)?;
    Ok((service, repo))
}

fn request_valid(
    config: &TedConfig,
    key: &str,
    environment: &str,
    services: &[String],
) -> Result<Vec<String>> {
    let cfg = &config.jira.development;
    ensure!(
        cfg.enabled,
        "Configure jira.development before preparing development tasks"
    );
    cfg.validate()?;
    ensure!(
        key.len() <= 80 && valid_issue_key(key),
        "Invalid Jira parent key"
    );
    ensure!(
        valid_identifier(environment),
        "Invalid deployment environment"
    );
    ensure!(
        !services.is_empty() && services.len() <= MAX_SERVICES,
        "Select 1..12 exact affected service keys"
    );
    let mut ordered = services.to_vec();
    ordered.sort();
    ordered.dedup();
    ensure!(
        ordered.len() == services.len(),
        "Repeated service selection"
    );
    let mut repos = BTreeSet::new();
    let mut deploy_names = BTreeSet::new();
    for name in &ordered {
        let (s, repo) = service_config(config, name)?;
        ensure!(
            repos.insert(repo.to_ascii_lowercase()) && deploy_names.insert(&s.deployment_service),
            "Selected services must have distinct exact repositories and deployment identities"
        );
        ensure!(
            s.live.contains_key(environment),
            "No exact live source for selected service/environment"
        );
    }
    Ok(ordered)
}

async fn parent_inventory(
    bridge: &RadarBridge<'_>,
    cfg: &DevelopmentConfig,
    key: &str,
) -> Result<Value> {
    let parent = bridge
        .read(ReadRequest::JiraIssueFields {
            key,
            extra_fields: &["issuetype".into()],
        })
        .await?;
    let keys = child_keys(&parent, key, cfg)?;
    let mut children = Vec::new();
    let fields = [
        "issuetype".into(),
        cfg.service_field.clone(),
        cfg.content_type_field.clone(),
    ];
    for child in keys {
        let v = bridge
            .read(ReadRequest::JiraIssueFields {
                key: &child,
                extra_fields: &fields,
            })
            .await?;
        children.push(child_identity(&v, &child, key, cfg)?);
    }
    Ok(
        json!({"parent_id":parent["id"],"parent_type":parent["fields"]["issuetype"]["name"],"children":children}),
    )
}

/// Read-only exact preflight. The agent must specify its affected services;
/// this is not a model-based scope inference nor an authorization to merge.
pub async fn preflight(
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
    key: &str,
    environment: &str,
    services: &[String],
) -> Result<Value> {
    let ordered = request_valid(config, key, environment, services)?;
    // One bounded preflight cannot accumulate arbitrary many upstream waits.
    tokio::time::timeout(
        std::time::Duration::from_secs(180),
        preflight_inner(config, cwd, state_dir, key, environment, &ordered),
    )
    .await
    .context("Development preflight timed out; no change made")?
}

async fn preflight_inner(
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
    key: &str,
    environment: &str,
    services: &[String],
) -> Result<Value> {
    let cfg = &config.jira.development;
    let envs: Vec<_> = config
        .deploy
        .environments
        .iter()
        .filter(|e| e.name == environment)
        .collect();
    ensure!(
        envs.len() == 1,
        "No unique configured deployment environment"
    );
    let env = envs[0];
    let store = Store::new(state_dir);
    let work_path = store.dir(key)?;
    let dir = open_dir(&work_path)?;
    let work = load_work(&dir, key)?;
    let approval = approval_snapshot(&work)?;
    let bridge = RadarBridge::new(&config.radar, cwd);
    let context = bridge.worklog_context().await?;
    for k in ["site", "profile", "actor"] {
        ensure!(
            context[k].as_str().is_some_and(|s| clean_text(s, 512)),
            "Exact Jira context unavailable"
        );
    }
    let inventory = parent_inventory(&bridge, cfg, key).await?;
    let children = inventory["children"].as_array().expect("typed inventory");
    let existing = identify_services(cfg, children)?;
    let unresolved = unresolved_attempt(&dir, config, &context, &inventory, &existing)?;
    let live = bridge.read(ReadRequest::LiveVersions).await?;
    check_fresh(&live)?;
    let wanted = services
        .iter()
        .map(|n| cfg.services[n].deployment_service.clone())
        .collect::<BTreeSet<_>>();
    let dep = bridge
        .read(ReadRequest::JiraSearch {
            jql: &env.jql,
            fields: "summary",
            limit: 100,
        })
        .await?;
    let deployments = deploy_tasks(&dep, config, &wanted)?;
    let mut rows = Vec::new();
    for name in services {
        let (s, repo) = service_config(config, name)?;
        let source = &s.live[environment];
        let raw = live["services"][&source.key]
            .as_str()
            .context("Missing exact shared live-version entry")?;
        let reference = normalize_live(raw, source.kind)?;
        let base_sha = resolve_live(&bridge, repo, &reference).await?;
        let deployment_task = &deployments[&s.deployment_service];
        let (target_branch, target_sha) =
            resolve_target(&bridge, config, repo, deployment_task).await?;
        let child = existing.get(name).map(String::as_str);
        let package = local_packages(&work, repo, child)?;
        let title = package["title"]
            .as_str()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("{}: {name}", cfg.issue_type));
        let (body, metadata) = if child.is_some() || unresolved {
            (Value::Null, Value::Null)
        } else {
            let body = planned_body(key, cfg, name, s, &title);
            let dry = bridge
                .read(ReadRequest::JiraDevelopmentPreview {
                    parent: key,
                    summary: &title,
                    description: body["fields"]["description"].as_str().unwrap(),
                    issue_type: &cfg.issue_type,
                    fields: &s.create_fields,
                })
                .await?;
            let metadata = guard_check(&dry, cfg, &body)?;
            (body, metadata)
        };
        rows.push(
            json!({"service":name,"repo":repo,"package":package,"task":child,
            "task_action":if child.is_some(){"reuse"}else if unresolved{"blocked_uncertain_dispatch"}else{"create"},
            "create_body":body,"create_check":metadata,"live_key":source.key,
            "live_reference":reference,"baseline_sha":base_sha,
            "deployment_task":deployment_task,"target_branch":target_branch,"target_sha":target_sha,
            "suggested_work_branch":child.map(|c|format!("feature/{c}")),
            "git_or_merge_authorized":false}),
        );
    }
    ensure!(
        bridge.worklog_context().await? == context,
        "Jira context changed during preflight"
    );
    pin_current(&work_path, &dir)?;
    let current = load_work(&dir, key)?;
    ensure!(
        approval_snapshot(&current)? == approval && current.packages == work.packages,
        "Local analysis or packages changed during preflight"
    );
    let authority_ready = authority_context(cfg, state_dir, key, &context).is_ok();
    let mut body = json!({"contract":1,"parent":key,"environment":environment,"services":services,
        "jira_context":context,"inventory":inventory,"analysis":approval,"rows":rows,
        "config_digest":sha(&json!({"development":cfg,"repos":config.releases.repos,"environment":env,"branch_pattern":config.deploy.branch_pattern,"service_pattern":config.deploy.service_pattern}))?,
        "local_authority_ready":authority_ready,"human_approval_required":true,"native_dialog_supported":cfg!(windows),
        "note":"Read-only evidence. One service requires an independent native desktop approval. Local authority is an enrollment guard, not approval. No PR merge/deploy authorization."});
    body["revision"] = json!(sha(&body)?);
    Ok(body)
}

/// Open the configured work directory component-by-component without links;
/// write the immutable dispatch fence only inside the pinned directory.
fn not_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        !meta.file_type().is_symlink()
            && cap_std::fs::MetadataExt::file_attributes(meta) & 0x400 == 0
    }
    #[cfg(not(windows))]
    {
        !meta.file_type().is_symlink()
    }
}
fn open_dir(path: &Path) -> Result<Dir> {
    let path = std::path::absolute(path)?;
    let mut root = PathBuf::new();
    let mut names = Vec::new();
    for c in path.components() {
        use std::path::Component::*;
        match c {
            Prefix(_) | RootDir => root.push(c.as_os_str()),
            Normal(n) => names.push(n.to_owned()),
            CurDir => {}
            ParentDir => bail!("Development work directory traversal denied"),
        }
    }
    let mut dir = Dir::open_ambient_dir(root, ambient_authority())?;
    for n in names {
        let m = dir.symlink_metadata(&n)?;
        ensure!(
            m.is_dir() && not_link(&m),
            "Linked development work directory denied"
        );
        dir = dir.open_dir_nofollow(&n)?;
        ensure!(
            not_link(&dir.dir_metadata()?),
            "Linked development work directory denied"
        );
    }
    Ok(dir)
}
fn identity(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn pin_current(path: &Path, dir: &Dir) -> Result<()> {
    let a = identity(&dir.dir_metadata()?);
    let b = identity(&open_dir(path)?.dir_metadata()?);
    ensure!(a == b, "Development work directory changed");
    Ok(())
}

fn lock_file(dir: &Dir, name: &str) -> Result<(crate::file_lock::FileLock, (u64, u64))> {
    let f = dir.open_with(
        name,
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .follow(FollowSymlinks::No),
    )?;
    let m = f.metadata()?;
    ensure!(
        m.is_file() && not_link(&m) && m.nlink() == 1,
        "Unsafe development/work lock"
    );
    let id = identity(&m);
    let lock = crate::file_lock::FileLock::try_from_file(f.into_std())?
        .context("Development/work apply busy")?;
    check_lock(dir, name, id)?;
    Ok((lock, id))
}
fn check_lock(dir: &Dir, name: &str, id: (u64, u64)) -> Result<()> {
    let f = dir.open_with(
        name,
        OpenOptions::new().read(true).follow(FollowSymlinks::No),
    )?;
    let m = f.metadata()?;
    ensure!(
        m.is_file() && not_link(&m) && m.nlink() == 1 && identity(&m) == id,
        "Development/work lock changed"
    );
    Ok(())
}
fn regular_bytes(dir: &Dir, name: &str, limit: usize) -> Result<Vec<u8>> {
    let f = dir.open_with(
        name,
        OpenOptions::new().read(true).follow(FollowSymlinks::No),
    )?;
    let m = f.metadata()?;
    ensure!(
        m.is_file() && not_link(&m) && m.nlink() == 1 && m.len() <= limit as u64,
        "Unsafe or oversized development state file"
    );
    let mut bytes = Vec::new();
    f.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "Development state file exceeded limit"
    );
    Ok(bytes)
}
const WORK_LIMIT: usize = 4 * 1024 * 1024;
fn load_work(dir: &Dir, key: &str) -> Result<Work> {
    let work: Work = serde_json::from_slice(&regular_bytes(dir, "work.json", WORK_LIMIT)?)?;
    ensure!(work.key == key, "Local work record key mismatch");
    Ok(work)
}
fn attempt_name(repo: &str) -> Result<String> {
    Ok(format!(
        ".development-attempt-{}.json",
        sha(&json!(repo.to_ascii_lowercase()))?
    ))
}
fn attempt_file(dir: &Dir, repo: &str, service: &str, plan: &Value, revision: &str) -> Result<()> {
    let name = attempt_name(repo)?;
    let mut f=dir.open_with(&name,OpenOptions::new().write(true).create_new(true).follow(FollowSymlinks::No))
        .context("An earlier attempt may have dispatched; no retry. Recheck Jira evidence; do not remove this fence")?;
    f.write_all(&serde_json::to_vec(
        &json!({"contract":1,"parent_id":plan["inventory"]["parent_id"],
        "context":plan["jira_context"],"service":service,"repo":repo,
        "approved_revision":revision,"state":"dispatch_attempted"}),
    )?)?;
    f.sync_all()?;
    #[cfg(unix)]
    dir.try_clone()?.into_std_file().sync_all()?;
    Ok(())
}
/// An uncertain earlier attempt blocks any new missing task on this parent
/// until fresh positive existing-child evidence matches its exact service,
/// repo, parent and context. No deletion/absence-based retry.
fn unresolved_attempt(
    dir: &Dir,
    config: &TedConfig,
    context: &Value,
    inventory: &Value,
    existing: &BTreeMap<String, String>,
) -> Result<bool> {
    let mut count = 0;
    for entry in dir.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(".development-attempt-") {
            continue;
        }
        count += 1;
        ensure!(
            count <= MAX_CHILDREN,
            "Development attempt history too large; manual reconciliation required"
        );
        let a: Value = serde_json::from_slice(&regular_bytes(dir, name, 8192)?)?;
        let service = a["service"]
            .as_str()
            .context("Malformed development attempt")?;
        let repo = a["repo"]
            .as_str()
            .context("Malformed development attempt")?;
        if a["contract"] != 1
            || a["state"] != "dispatch_attempted"
            || a["parent_id"] != inventory["parent_id"]
            || a["context"] != *context
            || attempt_name(repo)? != name
            || !service_config(config, service).is_ok_and(|(_, r)| r == repo)
            || !existing.contains_key(service)
        {
            return Ok(true);
        }
    }
    Ok(false)
}
/// Preserve the old Work record, never truncate a predictable temp file and
/// replace only the exact original still protected by the pinned work lock.
fn save_work(dir: &Dir, path: &Path, work: &Work, prior: &[u8], lock: (u64, u64)) -> Result<()> {
    // Preserve the legacy Store's original backup behavior, with no-follow.
    match dir.open_with(
        "work.pre-workspace.json",
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No),
    ) {
        Ok(mut f) => {
            f.write_all(prior)?;
            f.sync_all()?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            regular_bytes(dir, "work.pre-workspace.json", WORK_LIMIT)?;
        }
        Err(e) => return Err(e.into()),
    }
    let bytes = serde_json::to_vec_pretty(work)?;
    ensure!(
        bytes.len() <= WORK_LIMIT,
        "Development work record too large"
    );
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce)
        .map_err(|_| anyhow::anyhow!("Cannot allocate work record temp name"))?;
    let tmp = format!(".development-work-{:032x}", u128::from_le_bytes(nonce));
    let mut file = dir.open_with(
        &tmp,
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No),
    )?;
    let result = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        let id = identity(&file.metadata()?);
        drop(file);
        pin_current(path, dir)?;
        check_lock(dir, ".work.lock", lock)?;
        ensure!(
            regular_bytes(dir, "work.json", WORK_LIMIT)? == prior,
            "Concurrent local work change; do not overwrite"
        );
        let opened = dir.open_with(
            &tmp,
            OpenOptions::new().read(true).follow(FollowSymlinks::No),
        )?;
        let m = opened.metadata()?;
        ensure!(
            not_link(&m) && m.is_file() && m.nlink() == 1 && identity(&m) == id,
            "Temporary work record changed"
        );
        drop(opened);
        dir.rename(&tmp, dir, "work.json")?;
        #[cfg(unix)]
        dir.try_clone()?.into_std_file().sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = dir.remove_file(&tmp);
    }
    result
}
/// A canonical preflight from the authoritative local Work record and fresh
/// upstream reads, not a client-supplied action body. The selected service and
/// entire plan are bound using the shared human-proof table.
fn selected_row<'a>(plan: &'a Value, service: &str, revision: &str) -> Result<&'a Value> {
    ensure!(
        revision.len() == 64 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid development revision"
    );
    ensure!(
        plan["revision"] == revision,
        "Development preview changed; inspect and approve the new revision"
    );
    let row = plan["rows"]
        .as_array()
        .context("Development rows missing")?
        .iter()
        .find(|r| r["service"] == service)
        .context("Service was not in the approved preview")?;
    ensure!(
        matches!(row["task_action"].as_str(), Some("create" | "reuse")),
        "Earlier dispatch may be uncertain; no new task can be created"
    );
    Ok(row)
}

fn approval_binding(plan: &Value, service: &str) -> Result<[u8; 32]> {
    let snapshot = serde_json::to_string(plan)?;
    Ok(crate::approval_proof::binding(
        "jira.development.apply",
        &[service, &snapshot],
    ))
}

/// Show every external action fact (including every field sent) from the exact
/// selected canonical row. No truncation or user-supplied dialog text.
fn approval_summary(
    cfg: &DevelopmentConfig,
    plan: &Value,
    service: &str,
    revision: &str,
) -> Result<String> {
    let row = selected_row(plan, service, revision)?;
    let context = &plan["jira_context"];
    let settings = cfg
        .services
        .get(service)
        .context("Development service not configured")?;
    let parent = plan["parent"].as_str().context("Missing parent identity")?;
    let project = parent.split_once('-').context("Missing Jira project")?.0;
    let action = row["task_action"].as_str().unwrap();
    let action_detail = if action == "create" {
        format!(
            "Jira create: POST /issue\nExact request body: {}",
            serde_json::to_string(&row["create_body"])?
        )
    } else {
        let task = row["task"].as_str().context("Missing reusable child")?;
        let child = plan["inventory"]["children"]
            .as_array()
            .context("Missing child inventory")?
            .iter()
            .find(|c| c["key"] == task)
            .context("Reusable child missing from inventory")?;
        format!(
            "Local package binding only (no Jira POST): {}",
            serde_json::to_string(child)?
        )
    };
    let summary = format!(
        "TED development task · approve exactly ONE service\nSite: {}\nAccount: {} · profile: {}\nProject: {project} · parent: {parent} ({})\nSelected service: {service} · repo: {}\nContent Type: {} = {}\nEnvironment: {} · live ref: {}\nLive SHA: {}\nDeployment task: {} · epic ref: {}\nEpic SHA: {}\nAnalysis revision: {} · approval digest: {}\nPreflight revision: {revision}\nSelected scope: {}\nLocal package: {}\n{action_detail}\nNo Git, merge, deploy or transition. Default: No.",
        context["site"].as_str().context("Missing Jira site")?,
        context["actor"].as_str().context("Missing Jira account")?,
        context["profile"]
            .as_str()
            .context("Missing Radar profile")?,
        plan["inventory"]["parent_id"],
        row["repo"].as_str().context("Missing repository")?,
        cfg.content_type_field,
        serde_json::to_string(&settings.content_type_match)?,
        plan["environment"],
        row["live_reference"],
        row["baseline_sha"],
        row["deployment_task"],
        row["target_branch"],
        row["target_sha"],
        plan["analysis"]["revision"],
        plan["analysis"]["digest"],
        plan["services"],
        row["package"],
    );
    // A native dialog is not a scrolling document. Reject a body too long to
    // show in full, or formatting characters that can visually reorder facts.
    ensure!(summary.encode_utf16().count()<=1800 && summary.lines().count()<=20
        && !summary.chars().any(|c|matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200b}'..='\u{200d}'|'\u{feff}')),
        "Exact development action cannot be shown safely in full; no approval issued");
    Ok(summary)
}

/// Called by the trusted dashboard command before the native confirmation.
/// Reproduces the exact stored-state/preflight revision and computes binding;
/// never mints a proof itself.
#[allow(clippy::too_many_arguments)]
pub async fn approval_prepare(
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
    key: &str,
    environment: &str,
    services: &[String],
    service: &str,
    revision: &str,
) -> Result<([u8; 32], String)> {
    authority_local(&config.jira.development, state_dir, key)?;
    let plan = preflight(config, cwd, state_dir, key, environment, services).await?;
    authority_context(
        &config.jira.development,
        state_dir,
        key,
        &plan["jira_context"],
    )?;
    let summary = approval_summary(&config.jira.development, &plan, service, revision)?;
    Ok((approval_binding(&plan, service)?, summary))
}

/// Applies one exact service from a freshly reproduced plan. The legacy bool
/// is not human approval. No CLI/MCP client can mint or forward native proof.
#[allow(clippy::too_many_arguments)]
pub async fn apply(
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
    key: &str,
    environment: &str,
    services: &[String],
    service: &str,
    revision: &str,
    _confirmed: bool,
    proof: Option<&str>,
) -> Result<Value> {
    request_valid(config, key, environment, services)?;
    authority_local(&config.jira.development, state_dir, key)?;
    ensure!(
        proof.is_some_and(|p| p.len() == 32 && p.bytes().all(|b| b.is_ascii_hexdigit())),
        "Development mutation requires independent human approval proof from TED desktop"
    );
    let store = Store::new(state_dir);
    let path = store.dir(key)?;
    let dir = open_dir(&path)?;
    let (_claim, claim_id) = lock_file(&dir, ".development.lock")?;
    let plan = preflight(config, cwd, state_dir, key, environment, services).await?;
    authority_context(
        &config.jira.development,
        state_dir,
        key,
        &plan["jira_context"],
    )?;
    let row = selected_row(&plan, service, revision)?;
    // Enforce the same full, displayable native action on redeem as mint.
    approval_summary(&config.jira.development, &plan, service, revision)?;
    let repo = row["repo"].as_str().unwrap();
    let cfg = &config.jira.development;
    let s = &cfg.services[service];
    let bridge = RadarBridge::new(&config.radar, cwd);
    pin_current(&path, &dir)?;
    check_lock(&dir, ".development.lock", claim_id)?;
    // Keep approval/package mutation fenced through the bounded dispatch.
    // Store::lock refuses rather than block a runtime worker during dispatch.
    let (_work_lock, work_lock_id) = lock_file(&dir, ".work.lock")?;
    pin_current(&path, &dir)?;
    check_lock(&dir, ".work.lock", work_lock_id)?;
    let work = load_work(&dir, key)?;
    ensure!(
        approval_snapshot(&work)? == plan["analysis"]
            && local_packages(&work, repo, row["task"].as_str())? == row["package"],
        "Analysis or local package changed before dispatch"
    );
    let live_context = bridge.worklog_context().await?;
    authority_context(cfg, state_dir, key, &live_context)?;
    ensure!(
        live_context == plan["jira_context"],
        "Jira context changed before dispatch"
    );
    pin_current(&path, &dir)?;
    check_lock(&dir, ".development.lock", claim_id)?;
    check_lock(&dir, ".work.lock", work_lock_id)?;
    crate::approval_proof::redeem(proof, approval_binding(&plan, service)?)
        .context("Development task human approval proof is invalid, expired or not issued for this exact action")?;
    let task = if let Some(child) = row["task"].as_str() {
        child.to_owned()
    } else {
        let body = &row["create_body"];
        let guard = json!({"context":plan["jira_context"],"inventory":plan["inventory"],"service_field":cfg.service_field,
            "content_type_field":cfg.content_type_field,"check":row["create_check"],"body":body});
        attempt_file(&dir, repo, service, &plan, revision)?;
        check_lock(&dir, ".development.lock", claim_id)?;
        check_lock(&dir, ".work.lock", work_lock_id)?;
        pin_current(&path, &dir)?;
        let result=bridge.write(WriteRequest::JiraDevelopmentCreate{
            parent:key,summary:body["fields"]["summary"].as_str().unwrap(),
            description:body["fields"]["description"].as_str().unwrap(),issue_type:&cfg.issue_type,
            fields:&s.create_fields,guard:&guard
        }).await.context("Development dispatch outcome not confirmed; durable attempt fence retained, never resend")?;
        let child = exact_key(&result["key"])?.to_owned();
        ensure!(
            child != key,
            "Invalid new child key; attempt fence retained"
        );
        // A fresh child read, not the POST echo alone, proves the exact mapping.
        let fields = [
            "issuetype".into(),
            cfg.service_field.clone(),
            cfg.content_type_field.clone(),
        ];
        let checked = bridge
            .read(ReadRequest::JiraIssueFields {
                key: &child,
                extra_fields: &fields,
            })
            .await?;
        let evidence = child_identity(&checked, &child, key, cfg)?;
        ensure!(
            evidence["type"] == cfg.issue_type
                && evidence["service"] == s.service_match
                && evidence["content_type"] == s.content_type_match
                && bridge.worklog_context().await? == plan["jira_context"],
            "Created child identity not yet confirmed; durable attempt fence retained, never resend"
        );
        child
    };
    // Bind a verified child to the existing exact local package (or one new
    // package). A concurrent local edit must not be overwritten.
    pin_current(&path, &dir)?;
    check_lock(&dir, ".work.lock", work_lock_id)?;
    check_lock(&dir, ".development.lock", claim_id)?;
    let prior = regular_bytes(&dir, "work.json", WORK_LIMIT)?;
    let mut work: Work = serde_json::from_slice(&prior)?;
    ensure!(work.key == key, "Local work record key mismatch");
    ensure!(
        approval_snapshot(&work)? == plan["analysis"],
        "Jira task exists, but analysis changed; reconcile local package without resending"
    );
    let local = if row["task"].is_null() {
        local_packages(&work, repo, None)?
    } else {
        local_packages(&work, repo, Some(&task))?
    };
    ensure!(
        local == row["package"],
        "Jira task exists, but local package changed; do not resend"
    );
    let package_id = if let Some(id) = local["id"].as_str() {
        let p = work
            .packages
            .iter_mut()
            .find(|p| p.id == id)
            .context("Local package disappeared")?;
        p.subtask = task.clone();
        id.to_owned()
    } else {
        let id = crate::work::next_id("p", work.packages.iter().map(|p| p.id.clone()));
        work.packages.push(crate::work::Package {
            id: id.clone(),
            title: format!("{}: {service}", cfg.issue_type),
            repo: repo.to_owned(),
            branch: String::new(),
            status: "todo".into(),
            pr_url: String::new(),
            note: String::new(),
            subtask: task.clone(),
        });
        id
    };
    save_work(&dir, &path, &work, &prior, work_lock_id)?;
    Ok(
        json!({"task":task,"package":package_id,"service":service,"repo":repo,
        "baseline_sha":row["baseline_sha"],"live_reference":row["live_reference"],
        "suggested_work_branch":format!("feature/{task}"),"deployment_task":row["deployment_task"],
        "target_branch":row["target_branch"],"git_or_merge_authorized":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> DevelopmentConfig {
        serde_json::from_value(json!({
            "enabled":true,"service_field":"customfield_1001","content_type_field":"customfield_1002",
            "services":{"alpha":{"service_match":{"id":"10","value":"Alpha"},"content_type_match":{"id":"20","value":"Code"},
              "create_fields":{"customfield_1001":{"id":"10"},"customfield_1002":{"id":"20"}},
              "deployment_service":"Alpha","live":{"test":{"key":"alpha-test","kind":"branch"}}}}
        })).unwrap()
    }

    #[test]
    fn content_type_is_mandatory_and_reuse_is_exact() {
        let cfg = config();
        cfg.validate().unwrap();
        let child = json!({"type":"Development Task","service":{"id":"10","value":"Alpha"},"content_type":{"id":"20","value":"Code"},"key":"SYN-2"});
        assert_eq!(
            identify_services(&cfg, std::slice::from_ref(&child)).unwrap()["alpha"],
            "SYN-2"
        );
        assert!(identify_services(&cfg, &[child.clone(), child.clone()]).is_err());
        let mut wrong = child.clone();
        wrong["content_type"] = Value::Null;
        assert!(identify_services(&cfg, &[wrong]).is_err());
        let mut wrong = cfg.clone();
        wrong
            .services
            .get_mut("alpha")
            .unwrap()
            .create_fields
            .remove("customfield_1002");
        assert!(wrong.validate().is_err());
        assert!(cfg.guard_legacy_create("Development Task").is_err());
        assert!(cfg.guard_legacy_create("Sub-task").is_ok());
    }

    #[test]
    fn exact_live_branch_rejects_partial_ambiguous_or_missing_proof() {
        assert_eq!(
            normalize_live("origin/release/test", RefKind::Branch).unwrap(),
            "refs/heads/release/test"
        );
        assert!(normalize_live("refs/tags/r1", RefKind::Branch).is_err());
        assert!(normalize_live("HEAD~1", RefKind::Branch).is_err());
        let id = "a".repeat(40);
        let mut data = json!({"isLastPage":true,"start":0,"values":[{"id":"refs/heads/release/test","displayId":"release/test","latestCommit":id}]});
        assert_eq!(
            branch_matches(&data, |n| n == "release/test").unwrap().1,
            id
        );
        assert!(branch_matches(&data, |n| n == "main").is_err());
        data["isLastPage"] = json!(false);
        assert!(branch_matches(&data, |_| true).is_err());
        data["isLastPage"] = json!(true);
        data["values"][0]["latestCommit"] = json!("aabbcc");
        assert!(branch_matches(&data, |_| true).is_err());
    }
    #[test]
    fn scoped_fingerprint_is_device_state_site_and_project_bound() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let alternate = root.join("another-state");
        std::fs::create_dir(&alternate).unwrap();
        let site = "https://jira.example.invalid/rest/api/2";
        let device = "11111111111111111111111111111111";
        let f = fingerprint_for(&root, site, "DEMO", device).unwrap();
        assert_eq!(f, fingerprint_for(&root, site, "DEMO", device).unwrap());
        assert_ne!(f, fingerprint_for(&root, site, "OTHER", device).unwrap());
        assert_ne!(
            f,
            fingerprint_for(&root, "https://other.invalid/rest/api/2", "DEMO", device).unwrap()
        );
        assert_ne!(
            f,
            fingerprint_for(&alternate, site, "DEMO", device).unwrap()
        );
        assert_ne!(
            f,
            fingerprint_for(&root, site, "DEMO", "22222222222222222222222222222222").unwrap()
        );
        assert!(!f.contains(device));
        assert!(fingerprint_for(&root, site, "../DEMO", device).is_err());
        assert!(canonical_machine_id("00000000-0000-0000-0000-000000000000").is_err());
        assert!(canonical_machine_id("invalid").is_err());
        assert!(
            crate::approval_proof::redeem(
                None,
                crate::approval_proof::binding("jira.development.apply", &["fixture"])
            )
            .is_err()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn private_authorized_synthetic_dispatch_fences_and_reuses() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let state = root.join("state");
        let wd = state.join("work/DEMO-1");
        std::fs::create_dir_all(&wd).unwrap();
        let draft = json!({"problem":"fixture","requirements":"fixture","acceptance_criteria":"fixture","assumptions":"","open_questions":"","decisions_risks":""});
        let record = json!({"key":"DEMO-1","analysis":{"revision":1,"draft":draft,"updated_at":null,"approval":{"revision":1,"draft":draft,"reviewed_at":"2026-12-15T09:00:00Z","accepted_questions":true,"question_reason":""}}});
        std::fs::write(wd.join("work.json"), record.to_string()).unwrap();
        let radar = root.join(format!("development-radar{}", std::env::consts::EXE_SUFFIX));
        assert!(
            std::process::Command::new("rustc")
                .args([
                    "--edition=2021",
                    "tests/fixtures/development-radar.rs",
                    "-o"
                ])
                .arg(&radar)
                .status()
                .unwrap()
                .success()
        );
        let raw = format!(
            r#"version=1
[radar]
executable={}
no_daemon=true
[workflows]
directory="workflows"
runner=false
[deploy]
enabled=false
repos=["BT/alpha"]
[[deploy.environments]]
name="test"
jql="project = DEMO"
auto=false
[releases.repos]
alpha="BT/alpha"
[jira.development]
enabled=true
service_field="customfield_1"
content_type_field="customfield_2"
[jira.development.services.alpha]
service_match={{id="10"}}
content_type_match={{id="20"}}
deployment_service="Alpha"
create_fields={{customfield_1={{id="10"}},customfield_2={{id="20"}}}}
[jira.development.services.alpha.live.test]
key="alpha-test"
kind="branch"
"#,
            serde_json::to_string(&radar.to_string_lossy()).unwrap()
        );
        let mut stale_target = record.clone();
        stale_target["analysis"]["approval"]["same_session"] = json!({"record_id":"s1","provider":"claude","external_id":"00000000-0000-4000-8000-000000000001","cwd":root,"canonical_cwd":root,"repo":"","branch":""});
        let stale_target: Work = serde_json::from_value(stale_target).unwrap();
        assert!(approval_snapshot(&stale_target).is_err());
        let mut cfg = TedConfig::parse(&raw).unwrap();
        let site = "http://127.0.0.1:1/rest/api/2";
        let fp = authority_fingerprint(&state, site, "DEMO").unwrap();
        cfg.jira.development.authority = Some(DevelopmentAuthority {
            single_writer: true,
            site: site.into(),
            project: "DEMO".into(),
            fingerprint: fp,
        });
        let services = vec!["alpha".to_owned()];
        assert!(
            authority_context(
                &cfg.jira.development,
                &state,
                "DEMO-1",
                &json!({"site":site})
            )
            .is_ok()
        );
        assert!(
            authority_context(
                &cfg.jira.development,
                &state,
                "OTHER-1",
                &json!({"site":site})
            )
            .is_err()
        );
        assert!(
            authority_context(
                &cfg.jira.development,
                &state,
                "DEMO-1",
                &json!({"site":"https://other.invalid/rest/api/2"})
            )
            .is_err()
        );
        let other_state = root.join("alternate");
        std::fs::create_dir(&other_state).unwrap();
        assert!(authority_local(&cfg.jira.development, &other_state, "DEMO-1").is_err());
        assert!(
            authority_local_using(&cfg.jira.development, &state, "DEMO-1", |_, _, _| bail!(
                "Stable local device identity unavailable"
            ))
            .is_err()
        );
        let preview = preflight(&cfg, &root, &state, "DEMO-1", "test", &services)
            .await
            .unwrap();
        assert_eq!(preview["local_authority_ready"], true);
        let rev = preview["revision"].as_str().unwrap();
        let (binding, summary) = approval_prepare(
            &cfg, &root, &state, "DEMO-1", "test", &services, "alpha", rev,
        )
        .await
        .unwrap();
        assert!(
            summary.contains(site)
                && summary.contains("BT/alpha")
                && summary.contains("customfield_2")
                && summary.contains(&"a".repeat(40))
                && summary.contains("POST /issue")
        );
        assert!(summary.contains(&"b".repeat(40)) && summary.contains(rev));
        let mut oversized = preview.clone();
        oversized["rows"][0]["create_body"]["fields"]["description"] = json!("x".repeat(2000));
        assert!(approval_summary(&cfg.jira.development, &oversized, "alpha", rev).is_err());
        let mut foreign = cfg.clone();
        foreign
            .jira
            .development
            .authority
            .as_mut()
            .unwrap()
            .fingerprint = "0".repeat(64);
        let proof = crate::approval_proof::mint(binding).unwrap();
        assert!(
            apply(
                &foreign,
                &root,
                &state,
                "DEMO-1",
                "test",
                &services,
                "alpha",
                rev,
                true,
                Some(&proof)
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("different device/state directory")
        );
        assert!(
            apply(
                &cfg, &root, &state, "DEMO-1", "test", &services, "alpha", rev, true, None
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("human approval proof")
        );
        assert!(
            apply(
                &cfg,
                &root,
                &state,
                "DEMO-1",
                "test",
                &services,
                "alpha",
                rev,
                true,
                Some("00000000000000000000000000000000")
            )
            .await
            .is_err()
        );
        let wrong = crate::approval_proof::mint(crate::approval_proof::binding(
            "analysis.approve",
            &["fixture"],
        ))
        .unwrap();
        assert!(
            apply(
                &cfg,
                &root,
                &state,
                "DEMO-1",
                "test",
                &services,
                "alpha",
                rev,
                true,
                Some(&wrong)
            )
            .await
            .is_err()
        );
        // Wrong binding burns proof; wrong service and stale config cannot send.
        assert!(
            crate::approval_proof::redeem(
                Some(&wrong),
                crate::approval_proof::binding("analysis.approve", &["fixture"])
            )
            .is_err()
        );
        assert!(
            apply(
                &cfg,
                &root,
                &state,
                "DEMO-1",
                "test",
                &services,
                "beta",
                rev,
                true,
                Some(&proof)
            )
            .await
            .is_err()
        );
        let mut stale_cfg = cfg.clone();
        stale_cfg
            .jira
            .development
            .parent_types
            .push("Different".into());
        assert!(
            apply(
                &stale_cfg,
                &root,
                &state,
                "DEMO-1",
                "test",
                &services,
                "alpha",
                rev,
                true,
                Some(&proof)
            )
            .await
            .is_err()
        );
        let mut bad_site = cfg.clone();
        let other = "https://other.invalid/rest/api/2";
        let a = bad_site.jira.development.authority.as_mut().unwrap();
        a.site = other.into();
        a.fingerprint = authority_fingerprint(&state, other, "DEMO").unwrap();
        assert!(
            apply(
                &bad_site,
                &root,
                &state,
                "DEMO-1",
                "test",
                &services,
                "alpha",
                rev,
                true,
                Some(&proof)
            )
            .await
            .is_err()
        );
        assert!(!root.join("attempted").exists());
        let changed:crate::analysis_work::AnalysisDraft=serde_json::from_value(json!({"problem":"new","requirements":"fixture","acceptance_criteria":"fixture","assumptions":"","open_questions":"","decisions_risks":""})).unwrap();
        let store = Store::new(&state);
        store.analysis_save("DEMO-1", 1, changed.clone()).unwrap();
        assert!(
            apply(
                &cfg,
                &root,
                &state,
                "DEMO-1",
                "test",
                &services,
                "alpha",
                rev,
                true,
                Some(&proof)
            )
            .await
            .is_err()
        );
        assert!(!root.join("attempted").exists());
        std::fs::write(wd.join("work.json"), record.to_string()).unwrap();
        std::fs::write(root.join("delay"), "").unwrap();
        std::fs::write(root.join("lost"), "").unwrap();
        let proof = crate::approval_proof::mint(binding).unwrap();
        let retained = proof.clone();
        let (c, r, st, ss, rv) = (
            cfg.clone(),
            root.clone(),
            state.clone(),
            services.clone(),
            rev.to_owned(),
        );
        let child = tokio::spawn(async move {
            apply(
                &c,
                &r,
                &st,
                "DEMO-1",
                "test",
                &ss,
                "alpha",
                &rv,
                false,
                Some(&proof),
            )
            .await
        });
        for _ in 0..300 {
            if root.join("attempted").exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(root.join("attempted").exists());
        assert!(
            apply(
                &cfg,
                &root,
                &state,
                "DEMO-1",
                "test",
                &services,
                "alpha",
                rev,
                true,
                Some(&retained)
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("busy")
        );
        assert!(
            store
                .add_package("DEMO-1", "racing edit", "BT/alpha", "")
                .is_err()
        );
        assert!(store.analysis_save("DEMO-1", 1, changed).is_err());
        std::fs::write(root.join("release"), "").unwrap();
        assert!(child.await.unwrap().is_err());
        assert!(crate::approval_proof::redeem(Some(&retained), binding).is_err());
        let blocked = preflight(&cfg, &root, &state, "DEMO-1", "test", &services)
            .await
            .unwrap();
        assert_eq!(
            blocked["rows"][0]["task_action"],
            "blocked_uncertain_dispatch"
        );
        assert!(
            approval_prepare(
                &cfg,
                &root,
                &state,
                "DEMO-1",
                "test",
                &services,
                "alpha",
                blocked["revision"].as_str().unwrap()
            )
            .await
            .is_err()
        );
        std::fs::write(root.join("created"), "").unwrap();
        let observed = preflight(&cfg, &root, &state, "DEMO-1", "test", &services)
            .await
            .unwrap();
        assert_eq!(observed["rows"][0]["task_action"], "reuse");
        let observed_rev = observed["revision"].as_str().unwrap();
        let (binding, summary) = approval_prepare(
            &cfg,
            &root,
            &state,
            "DEMO-1",
            "test",
            &services,
            "alpha",
            observed_rev,
        )
        .await
        .unwrap();
        assert!(summary.contains("no Jira POST"));
        let reuse_proof = crate::approval_proof::mint(binding).unwrap();
        let result = apply(
            &cfg,
            &root,
            &state,
            "DEMO-1",
            "test",
            &services,
            "alpha",
            observed_rev,
            false,
            Some(&reuse_proof),
        )
        .await
        .unwrap();
        assert_eq!(result["task"], "DEMO-2");
        assert!(
            apply(
                &cfg,
                &root,
                &state,
                "DEMO-1",
                "test",
                &services,
                "alpha",
                observed_rev,
                true,
                Some(&reuse_proof)
            )
            .await
            .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(root.join("attempted"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
}
