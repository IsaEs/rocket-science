//! Read-only development child plan. This deliberately does NOT authorize or
//! dispatch creation, modify a Work record, resolve a Git ref, or launch agents.
use crate::{
    analysis_work,
    config::TedConfig,
    radar_bridge::{RadarBridge, ReadRequest, valid_identifier, valid_issue_key},
    work::{Store, Work, branch_matches_child},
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
    io::Read,
    path::{Path, PathBuf},
};

pub(crate) const MAX_SERVICES: usize = 16;
const MAX_CHILDREN: usize = 40;
const WORK_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DevelopmentPreflightConfig {
    pub enabled: bool,
    /// Exact normalized Jira API base, and explicit project (no defaults).
    pub site: String,
    pub project: String,
    pub issue_type: String,
    pub issue_type_id: String,
    pub parent_types: Vec<String>,
    /// Optional exact site-specific ID for every allowed parent type.
    pub parent_type_ids: BTreeMap<String, String>,
    pub service_field: String,
    pub content_type_field: String,
    pub services: BTreeMap<String, ServiceMapping>,
}
impl Default for DevelopmentPreflightConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            site: String::new(),
            project: String::new(),
            issue_type: "Development Task".into(),
            issue_type_id: String::new(),
            parent_types: vec!["Story".into(), "Bug".into()],
            parent_type_ids: BTreeMap::new(),
            service_field: String::new(),
            content_type_field: String::new(),
            services: BTreeMap::new(),
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceMapping {
    /// Exact PROJECT/repo identity, also required in releases.repos.
    pub repo: String,
    /// Exact text or {"id":"12345"} for an observed Jira service field.
    pub service_value: Value,
    /// Explicit option ID, never a displayed Content Type name.
    pub content_type_id: String,
    #[serde(default)]
    pub additional_fields: Map<String, Value>,
}

fn clean(s: &str, limit: usize) -> bool {
    !s.is_empty() && s.len() <= limit && s.trim() == s && !s.chars().any(char::is_control)
}
fn numeric_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}
fn field(s: &str) -> bool {
    s.len() <= 80 && !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
fn extra_field(s: &str) -> bool {
    field(s)
        && !matches!(
            s,
            "project" | "issuetype" | "summary" | "description" | "parent" | "subtasks"
        )
}
fn repo(s: &str) -> bool {
    s.len() <= 160
        && s.split_once('/')
            .is_some_and(|(a, b)| valid_identifier(a) && valid_identifier(b))
}
fn id(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| numeric_id(s))
}
fn service_value(v: &Value) -> bool {
    v.as_str().is_some_and(|s| clean(s, 160))
        || (v.as_object().is_some_and(|o| o.len() == 1) && id(&v["id"]).is_some())
}
/// Config uses canonical ID/text, read-side option objects may also include labels.
fn service_matches(configured: &Value, read: &Value) -> bool {
    if configured.is_string() {
        configured == read
    } else {
        id(&configured["id"]).is_some_and(|s| id(&read["id"]) == Some(s))
    }
}
fn explicit_value(v: &Value, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    match v {
        Value::Null => false,
        Value::String(s) => clean(s, 1024),
        Value::Array(a) => {
            !a.is_empty() && a.len() <= 64 && a.iter().all(|v| explicit_value(v, depth + 1))
        }
        Value::Object(o) => {
            !o.is_empty()
                && o.len() <= 64
                && o.iter()
                    .all(|(k, v)| field(k) && explicit_value(v, depth + 1))
        }
        _ => true,
    }
}
impl DevelopmentPreflightConfig {
    pub fn validate(&self, repos: &BTreeMap<String, String>) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        let url = tauri::Url::parse(&self.site).context("Invalid development Jira site")?;
        ensure!(
            url.as_str() == self.site
                && matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && clean(&self.site, 512)
                && url.path().ends_with("/rest/api/2"),
            "Exact normalized Jira site required"
        );
        ensure!(
            valid_issue_key(&format!("{}-1", self.project))
                && self.project.len() <= 60
                && clean(&self.issue_type, 80)
                && numeric_id(&self.issue_type_id)
                && !self.parent_types.is_empty()
                && self.parent_types.len() <= 8
                && self.parent_types.iter().all(|s| clean(s, 80)),
            "Configure exact development issue type and parent types"
        );
        let parent_names: BTreeSet<_> = self.parent_types.iter().collect();
        ensure!(
            parent_names.len() == self.parent_types.len(),
            "Duplicate parent type name"
        );
        if !self.parent_type_ids.is_empty() {
            let ids: BTreeSet<_> = self.parent_type_ids.values().collect();
            ensure!(
                self.parent_type_ids.keys().collect::<BTreeSet<_>>() == parent_names
                    && ids.len() == parent_names.len()
                    && ids
                        .iter()
                        .all(|id| numeric_id(id) && id.as_str() != self.issue_type_id),
                "Configure unique exact parent type IDs for every allowed parent name"
            );
        }
        ensure!(
            extra_field(&self.service_field)
                && self.service_field != self.content_type_field
                && self
                    .content_type_field
                    .strip_prefix("customfield_")
                    .is_some_and(numeric_id),
            "Configure distinct Jira service and Content Type fields"
        );
        ensure!(
            !self.services.is_empty() && self.services.len() <= 128,
            "Configure explicit development service mappings"
        );
        let mut repo_keys = BTreeSet::new();
        let mut values: Vec<&Value> = vec![];
        for (name, s) in &self.services {
            ensure!(
                valid_identifier(name)
                    && name.len() <= 80
                    && repo(&s.repo)
                    && repos.get(name) == Some(&s.repo)
                    && repo_keys.insert(s.repo.to_ascii_lowercase())
                    && service_value(&s.service_value)
                    && !values.contains(&&s.service_value)
                    && numeric_id(&s.content_type_id),
                "Invalid or duplicate service/repo/Content Type mapping"
            );
            values.push(&s.service_value);
            ensure!(
                s.additional_fields.len() <= 24
                    && s.additional_fields.iter().all(|(k, v)| extra_field(k)
                        && k != &self.service_field
                        && k != &self.content_type_field
                        && explicit_value(v, 0)
                        && serde_json::to_vec(v).is_ok_and(|bytes| bytes.len() <= 4096)),
                "Invalid additional development create field"
            );
        }
        Ok(())
    }
    /// The legacy CLI lacks a revision-bound create screen and cannot create
    /// configured project development children (even under a generic alias).
    pub fn guard_legacy_create(&self, key: &str, issue_type: &str) -> Result<()> {
        ensure!(
            !issue_type.trim().eq_ignore_ascii_case("Development Task")
                && (!self.enabled
                    || (key.split_once('-').is_some_and(|(p, _)| p != self.project)
                        && !issue_type.trim().eq_ignore_ascii_case(&self.issue_type))),
            "Legacy subtask creation is disabled for development tasks; use development-preflight (read-only), then explicitly reconcile/create in Jira"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlanRequest {
    pub key: String,
    pub services: Vec<String>,
    #[serde(default)]
    pub require_complete_scope: bool,
    pub expected_revision: u64,
    pub expected_draft_digest: String,
    pub expected_binding: String,
}
fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn fresh(v: &Value) -> Result<()> {
    // Exact fresh Radar responses carry no cache marker; reject a stale or
    // otherwise unexpected cache observation rather than silently treating it as live.
    ensure!(
        v.get("_radar_cache").is_none(),
        "Stale or ambiguous Jira cache evidence"
    );
    Ok(())
}
fn same_project(key: &str, project: &str) -> bool {
    key.len() <= 80
        && valid_issue_key(key)
        && key.split_once('-').is_some_and(|(p, _)| p == project)
}
fn select(cfg: &DevelopmentPreflightConfig, request: &PlanRequest) -> Result<Vec<String>> {
    ensure!(cfg.enabled, "Configure jira.development before preflight");
    ensure!(
        same_project(&request.key, &cfg.project)
            && !request.services.is_empty()
            && request.services.len() <= MAX_SERVICES,
        "Select an exact configured parent and 1..16 affected services"
    );
    let mut selected = request.services.clone();
    selected.sort();
    selected.dedup();
    ensure!(
        selected.len() == request.services.len()
            && selected.iter().all(|s| cfg.services.contains_key(s)),
        "Unknown or duplicate selected services"
    );
    Ok(selected)
}
fn local_snapshot(w: &Work, r: &PlanRequest) -> Result<()> {
    let a = w.analysis.as_ref().context("No local analysis")?;
    // A task may legitimately have no child/branch yet. Requiring development_ready
    // would make planning circular; approval readiness is only the analysis draft,
    // not package execution or permission to mutate Jira.
    ensure!(
        w.key == r.key
            && a.ready()
            && r.expected_revision == a.revision
            && r.expected_draft_digest == analysis_work::draft_digest(a)
            && r.expected_binding == w.package_binding_digest(),
        "Approved analysis/package snapshot changed or incomplete"
    );
    ensure!(
        w.packages.len() <= 128,
        "Too many local packages; review manually"
    );
    Ok(())
}
fn not_link(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        !m.file_type().is_symlink() && cap_std::fs::MetadataExt::file_attributes(m) & 0x400 == 0
    }
    #[cfg(not(windows))]
    {
        !m.file_type().is_symlink()
    }
}
fn open_dir(path: &Path) -> Result<Dir> {
    let path = std::path::absolute(path)?;
    let mut root = PathBuf::new();
    let mut names = vec![];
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
    for name in names {
        let m = dir.symlink_metadata(&name)?;
        ensure!(
            m.is_dir() && not_link(&m),
            "Linked development work directory denied"
        );
        let next = dir.open_dir_nofollow(&name)?;
        let opened = next.dir_metadata()?;
        ensure!(
            opened.is_dir() && not_link(&opened) && identity(&m) == identity(&opened),
            "Development work directory changed"
        );
        dir = next;
    }
    Ok(dir)
}
fn identity(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn work_bytes(dir: &Dir) -> Result<Vec<u8>> {
    let m = dir.symlink_metadata("work.json")?;
    ensure!(
        m.is_file() && not_link(&m) && m.nlink() == 1 && m.len() <= WORK_LIMIT as u64,
        "Unsafe or oversized local work file"
    );
    let f = dir.open_with(
        "work.json",
        OpenOptions::new().read(true).follow(FollowSymlinks::No),
    )?;
    let opened = f.metadata()?;
    ensure!(
        opened.is_file()
            && not_link(&opened)
            && opened.nlink() == 1
            && opened.len() <= WORK_LIMIT as u64
            && identity(&m) == identity(&opened),
        "Local work file changed"
    );
    let mut b = vec![];
    f.take((WORK_LIMIT + 1) as u64).read_to_end(&mut b)?;
    ensure!(b.len() <= WORK_LIMIT, "Oversized local work file");
    Ok(b)
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct ParentInventory {
    parent_id: String,
    parent_type_id: String,
    parent_type: String,
    parent_type_id_verified: bool,
    children: BTreeMap<String, String>,
}
fn verifies_issue_site(
    v: &Value,
    cfg: &DevelopmentPreflightConfig,
    key: &str,
    issue_id: &str,
) -> bool {
    v["self"].as_str().is_some_and(|s| {
        s == format!("{}/issue/{issue_id}", cfg.site) || s == format!("{}/issue/{key}", cfg.site)
    })
}
fn parent_inventory(
    v: &Value,
    key: &str,
    cfg: &DevelopmentPreflightConfig,
) -> Result<ParentInventory> {
    fresh(v)?;
    let fields = &v["fields"];
    let parent_id = id(&v["id"]).context("Missing Jira parent ID")?;
    let t = &fields["issuetype"];
    let parent_type = t["name"].as_str().context("Missing Jira parent type")?;
    let parent_type_id = id(&t["id"]).context("Missing Jira parent type ID")?;
    ensure!(
        v["key"] == key
            && verifies_issue_site(v, cfg, key, parent_id)
            && t["subtask"] == false
            && cfg.parent_types.iter().any(|n| n == parent_type)
            && fields["project"]["key"] == cfg.project,
        "Unexpected Jira parent identity/type"
    );
    let parent_type_id_verified = !cfg.parent_type_ids.is_empty();
    if parent_type_id_verified {
        ensure!(
            cfg.parent_type_ids
                .get(parent_type)
                .is_some_and(|expected| expected == parent_type_id),
            "Jira parent type ID differs from configured exact mapping"
        );
    }
    let subtasks = fields["subtasks"]
        .as_array()
        .context("Missing Jira child inventory")?;
    ensure!(
        subtasks.len() <= MAX_CHILDREN,
        "Too many Jira child tasks; review manually"
    );
    let mut children = BTreeMap::new();
    let mut ids = BTreeSet::from([parent_id]);
    for child in subtasks {
        let k = child["key"].as_str().context("Missing child key")?;
        let i = id(&child["id"]).context("Missing child identity")?;
        ensure!(
            k != key
                && same_project(k, &cfg.project)
                && ids.insert(i)
                && children.insert(k.into(), i.into()).is_none(),
            "Duplicate or mismatched Jira child"
        );
    }
    Ok(ParentInventory {
        parent_id: parent_id.into(),
        parent_type_id: parent_type_id.into(),
        parent_type: parent_type.into(),
        parent_type_id_verified,
        children,
    })
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct ChildEvidence {
    key: String,
    id: String,
    issue_type_id: String,
    issue_type: String,
    service: Option<String>,
}
fn child_evidence(
    v: &Value,
    key: &str,
    child_id: &str,
    parent: &ParentInventory,
    story: &str,
    cfg: &DevelopmentPreflightConfig,
) -> Result<ChildEvidence> {
    fresh(v)?;
    let f = &v["fields"];
    ensure!(
        v["key"] == key
            && v["id"] == child_id
            && verifies_issue_site(v, cfg, key, child_id)
            && f["project"]["key"] == cfg.project
            && f["parent"]["key"] == story
            && f["parent"]["id"] == parent.parent_id
            && f["issuetype"]["subtask"] == true,
        "Mismatched Jira child or parent relation"
    );
    let type_id = id(&f["issuetype"]["id"]).context("Missing child type ID")?;
    let t = f["issuetype"]["name"]
        .as_str()
        .filter(|s| clean(s, 80))
        .context("Missing child type name")?;
    let mut service = None;
    if type_id == cfg.issue_type_id || t.eq_ignore_ascii_case(&cfg.issue_type) {
        ensure!(
            type_id == cfg.issue_type_id && t == cfg.issue_type,
            "Conflicting Development Task ID/name"
        );
        let names: Vec<_> = cfg
            .services
            .iter()
            .filter(|(_, s)| service_matches(&s.service_value, &f[&cfg.service_field]))
            .collect();
        ensure!(
            names.len() == 1,
            "Existing development task service unknown or ambiguous; do not duplicate"
        );
        let (name, s) = names[0];
        ensure!(
            id(&f[&cfg.content_type_field]["id"]) == Some(s.content_type_id.as_str()),
            "Existing Development Task Content Type is missing or differs"
        );
        service = Some(name.clone());
    }
    Ok(ChildEvidence {
        key: key.into(),
        id: child_id.into(),
        issue_type_id: type_id.into(),
        issue_type: t.into(),
        service,
    })
}
async fn inventory(
    bridge: &RadarBridge<'_>,
    cfg: &DevelopmentPreflightConfig,
    key: &str,
) -> Result<(ParentInventory, Vec<ChildEvidence>)> {
    let fields = [
        "project".to_owned(),
        "issuetype".to_owned(),
        "subtasks".to_owned(),
    ];
    let p = bridge
        .read(ReadRequest::JiraIssueFields {
            key,
            extra_fields: &fields,
        })
        .await?;
    let parent = parent_inventory(&p, key, cfg)?;
    let mut fields = vec![
        "project".to_owned(),
        "issuetype".to_owned(),
        "parent".to_owned(),
        cfg.service_field.clone(),
        cfg.content_type_field.clone(),
    ];
    fields.sort();
    fields.dedup();
    let mut children = vec![];
    let mut seen = BTreeSet::new();
    for (k, i) in &parent.children {
        let v = bridge
            .read(ReadRequest::JiraIssueFields {
                key: k,
                extra_fields: &fields,
            })
            .await?;
        let c = child_evidence(&v, k, i, &parent, key, cfg)?;
        ensure!(
            c.service.as_ref().is_none_or(|s| seen.insert(s.clone())),
            "Multiple Jira Development Tasks for one service"
        );
        children.push(c);
    }
    Ok((parent, children))
}
/// Verify every local package before remote reads even for a partial request.
/// Planning-only rows carry no service identity and cannot prove exhaustive scope.
fn local_package_scope<'a>(
    w: &'a Work,
    cfg: &DevelopmentPreflightConfig,
) -> Result<(BTreeMap<String, &'a crate::work::Package>, usize)> {
    let mut ids = BTreeSet::new();
    let mut child_keys = BTreeSet::new();
    let mut mapped = BTreeMap::new();
    let mut planning_only = 0;
    for p in &w.packages {
        ensure!(
            clean(&p.id, 80) && ids.insert(&p.id),
            "Duplicate/invalid local package ID"
        );
        if p.is_planning_only() {
            planning_only += 1;
            continue;
        }
        // Exact Pist service/library key, not Bitbucket slug or display name.
        let (name, _) = cfg
            .services
            .get_key_value(&p.repo)
            .context("Local package lacks an exact configured Pist service key")?;
        ensure!(
            mapped.insert(name.clone(), p).is_none() && clean(&p.title, 240),
            "Duplicate local service package or invalid title"
        );
        if !p.subtask.is_empty() {
            ensure!(
                same_project(&p.subtask, &cfg.project)
                    && p.subtask != w.key
                    && child_keys.insert(&p.subtask),
                "Duplicate or invalid local subtask identity"
            );
        }
        if !p.branch.is_empty() {
            ensure!(
                !p.subtask.is_empty() && branch_matches_child(&p.branch, &p.subtask),
                "Local branch without exact child binding; review manually"
            );
        }
    }
    Ok((mapped, planning_only))
}
fn verify_local_children(
    mapped: &BTreeMap<String, &crate::work::Package>,
    children: &[ChildEvidence],
) -> Result<()> {
    for (name, p) in mapped {
        if !p.subtask.is_empty() {
            ensure!(
                children
                    .iter()
                    .any(|c| c.service.as_ref() == Some(name) && c.key == p.subtask),
                "Local subtask differs from exact observed Jira development child"
            );
        }
    }
    Ok(())
}
fn local_packages<'a>(
    w: &'a Work,
    cfg: &DevelopmentPreflightConfig,
    children: &[ChildEvidence],
) -> Result<BTreeMap<String, &'a crate::work::Package>> {
    let (mapped, _) = local_package_scope(w, cfg)?;
    verify_local_children(&mapped, children)?;
    Ok(mapped)
}

/// Coverage of the recorded local concrete identities, never inferred scope
/// from free-form requirements or a claim about missing external work.
#[derive(Debug, Serialize)]
struct ScopeCoverage {
    require_complete_scope: bool,
    recorded_service_count: usize,
    selected_service_count: usize,
    unselected_services: Vec<String>,
    planning_only_package_count: usize,
    complete_recorded_scope: bool,
    unrepresented_jira_development_services: Vec<String>,
    jira_development_scope_reconciled: bool,
}
fn scope_coverage(
    mapped: &BTreeMap<String, &crate::work::Package>,
    planning_only: usize,
    selected: &[String],
    require_complete_scope: bool,
) -> Result<ScopeCoverage> {
    ensure!(
        selected.iter().all(|name| mapped.contains_key(name)),
        "Selected service has no exact local package; prepare and review its plan first"
    );
    let unselected_services: Vec<_> = mapped
        .keys()
        .filter(|name| selected.binary_search(name).is_err())
        .cloned()
        .collect();
    let complete_recorded_scope = unselected_services.is_empty() && planning_only == 0;
    ensure!(
        !require_complete_scope || complete_recorded_scope,
        "Complete recorded scope required; omitted services: {}; unresolved planning-only package count: {}",
        unselected_services.join(", "),
        planning_only
    );
    Ok(ScopeCoverage {
        require_complete_scope,
        recorded_service_count: mapped.len(),
        selected_service_count: selected.len(),
        unselected_services,
        planning_only_package_count: planning_only,
        complete_recorded_scope,
        unrepresented_jira_development_services: Vec::new(),
        jira_development_scope_reconciled: false,
    })
}
fn fields_for(cfg: &DevelopmentPreflightConfig, name: &str) -> Map<String, Value> {
    let s = &cfg.services[name];
    let mut fields = s.additional_fields.clone();
    fields.insert(cfg.service_field.clone(), s.service_value.clone());
    fields.insert(
        cfg.content_type_field.clone(),
        json!({"id":s.content_type_id}),
    );
    fields
}
fn check_preview(
    v: &Value,
    cfg: &DevelopmentPreflightConfig,
    body: &Value,
    extras: &Map<String, Value>,
) -> Result<Value> {
    fresh(v)?;
    let c = &v["check"];
    ensure!(
        v["dry_run"] == true
            && v["method"] == "POST"
            && v["path"] == format!("{}/issue", cfg.site)
            && v["body"] == *body
            && c["checked"] == true
            && c["ok"] == true
            && c["metadata_complete"] == true
            && c["scope"] == "field_presence_only"
            && c["issue_type_id"] == cfg.issue_type_id
            && c["issue_type_name"] == cfg.issue_type
            && c["subtask"] == true
            && c["missing_required"].as_array().is_some_and(Vec::is_empty)
            && c["unknown_fields"].as_array().is_some_and(Vec::is_empty),
        "Create screen metadata incomplete or mismatched, required/unknown fields unresolved"
    );
    ensure!(
        c["field_names"][&cfg.content_type_field] == "Content Type"
            && c["value_check_version"] == 1,
        "Exact Content Type field or supported value evidence missing; update Radar/check mapping"
    );
    for (field, value) in extras {
        let f = &c["value_checks"][field];
        ensure!(
            f["status"] == "verified"
                && matches!(
                    f["kind"].as_str(),
                    Some("option" | "option_array" | "string" | "number" | "integer" | "boolean")
                ),
            "Create value for {field} is not verified by Jira metadata"
        );
        if field == &cfg.content_type_field || (field == &cfg.service_field && value.is_object()) {
            ensure!(
                f["kind"] == "option",
                "Expected single Jira option ID for {field}"
            );
        } else if field == &cfg.service_field {
            ensure!(
                f["kind"] == "string",
                "Expected exact Jira text field for {field}"
            );
        }
    }
    // Retain only decision facts, not raw metadata/option lists or arbitrary fields.
    Ok(
        json!({"metadata_complete":true,"issue_type_id":cfg.issue_type_id,"issue_type":cfg.issue_type,
        "subtask":true,"value_checks":extras.keys().map(|k|(k,&c["value_checks"][k])).collect::<BTreeMap<_,_>>()}),
    )
}
fn context_valid(v: &Value, cfg: &DevelopmentPreflightConfig) -> Result<()> {
    fresh(v)?;
    ensure!(
        v["site"] == cfg.site
            && ["actor", "profile"]
                .iter()
                .all(|k| v[k].as_str().is_some_and(|s| clean(s, 512))),
        "Exact configured Jira site/actor/profile unavailable"
    );
    Ok(())
}
pub async fn preflight(
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
    r: PlanRequest,
) -> Result<Value> {
    let cfg = &config.jira.development;
    cfg.validate(&config.releases.repos)?;
    let selected = select(cfg, &r)?;
    tokio::time::timeout(std::time::Duration::from_secs(180), async {
        let path=Store::new(state_dir).dir(&r.key)?;
        let dir=open_dir(&path)?;
        let before=work_bytes(&dir)?;
        let work:Work=serde_json::from_slice(&before)?;
        local_snapshot(&work,&r)?;
        let (packages, planning_only)=local_package_scope(&work,cfg)?;
        let mut scope=scope_coverage(&packages,planning_only,&selected,r.require_complete_scope)?;
        let bridge=RadarBridge::new(&config.radar,cwd);
        let context=bridge.worklog_context().await?;
        context_valid(&context,cfg)?;
        let (parent, children)=inventory(&bridge,cfg,&r.key).await?;
        verify_local_children(&packages,&children)?;
        scope.unrepresented_jira_development_services=children.iter().filter_map(|child|child.service.as_ref())
            .filter(|name|!packages.contains_key(*name)).cloned().collect();
        scope.unrepresented_jira_development_services.sort();
        scope.jira_development_scope_reconciled=scope.unrepresented_jira_development_services.is_empty();
        ensure!(!r.require_complete_scope||scope.jira_development_scope_reconciled,
            "Complete scope requires reconciling existing Jira Development Tasks absent from the recorded local service plan: {}",
            scope.unrepresented_jira_development_services.join(", "));
        let mut rows=vec![];
        for name in selected {
            let p=packages.get(&name).context("Selected service has no exact local package; prepare and review its plan first")?;
            let s=&cfg.services[&name];
            if let Some(c)=children.iter().find(|c|c.service.as_ref()==Some(&name)) {
                rows.push(json!({"service":name,"repo":s.repo,"package_id":p.id,"action":"reuse_existing_child",
                    "child":c.key,"child_id":c.id,"local_binding_matches":p.subtask==c.key,"creation_preview":null}));
            } else {
                let extras=fields_for(cfg,&name);
                let description=format!("Development task of {}; configured service: {name}.",r.key);
                let mut fields=extras.clone();
                fields.insert("project".into(),json!({"key":cfg.project}));
                fields.insert("parent".into(),json!({"key":r.key}));
                fields.insert("summary".into(),json!(p.title));
                fields.insert("description".into(),json!(description));
                fields.insert("issuetype".into(),json!({"name":cfg.issue_type}));
                let body=json!({"fields":fields});
                let v=bridge.read(ReadRequest::JiraDevelopmentPreview{parent:&r.key,summary:&p.title,description:&description,issue_type:&cfg.issue_type,fields:&extras}).await?;
                let check=check_preview(&v,cfg,&body,&extras)?;
                rows.push(json!({"service":name,"repo":s.repo,"package_id":p.id,"action":"missing_child_preview_only",
                    "child":null,"creation_preview":{"body":body,"metadata":check}}));
            }
        }
        // Refuse mixed evidence across a changing parent or token actor. This is
        // still a non-atomic observation; absence can never authorize a create.
        ensure!(inventory(&bridge,cfg,&r.key).await?==(parent.clone(),children.clone()) &&
            bridge.worklog_context().await?==context, "Jira context or child inventory changed during preflight");
        let current=open_dir(&path)?;
        ensure!(identity(&current.dir_metadata()?)==identity(&dir.dir_metadata()?) &&
            work_bytes(&current)?==before, "Local work snapshot changed during preflight");
        let mut plan=json!({"contract":1,"scope":"read_only_development_child_plan","key":r.key,
            "analysis_revision":r.expected_revision,"draft_digest":r.expected_draft_digest,
            "package_binding_revision":work.package_binding_revision,"package_binding_digest":r.expected_binding,
            "work_snapshot_digest":hash(&before),"jira_context":context,"inventory":parent,
            "child_evidence":children,"services":rows,"scope_coverage":scope,"apply_supported":false,"write_authorized":false,
            "warnings":["No Jira create, local binding, Git ref, deploy or launch authorization. Inventory is an advisory observation, not distributed uniqueness or a durable receipt.","Scope coverage quantifies recorded local service packages only, never infers affected services from free-form analysis or proves external completeness."]});
        plan["plan_digest"]=json!(hash(&serde_json::to_vec(&plan)?));
        Ok::<_,anyhow::Error>(plan)
    }).await.context("Development preflight timed out; no writes")?
}

/// One selected, already approved concrete package before any branch or PR
/// exists. No caller-supplied Jira evidence, arbitrary repo path or origin.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReadinessRequest {
    pub key: String,
    pub package: String,
    pub expected_revision: u64,
    pub expected_draft_digest: String,
    pub expected_binding: String,
    pub live_key: String,
    pub environment: String,
    pub epic_ref: String,
    #[serde(default)]
    pub expected_epic_sha: Option<String>,
}

/// Cross-evidence join for the *pre-branch* stage. Existing epic advisory
/// requires an OPEN PR and is deliberately not called here. Reuse the exact
/// Development Task inventory parser and the existing live-proof plumbing;
/// no create-screen dry run is needed for an already-bound child.
pub async fn readiness(
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
    request: ReadinessRequest,
) -> Result<Value> {
    use crate::package_live_proof;
    let cfg = &config.jira.development;
    cfg.validate(&config.releases.repos)?;
    ensure!(
        cfg.enabled
            && same_project(&request.key, &cfg.project)
            && valid_identifier(&request.package)
            && request.package.len() <= 80
            && clean(&request.environment, 80)
            && clean(&request.epic_ref, 512)
            && clean(&request.live_key, 128)
            && request.expected_epic_sha.as_ref().is_none_or(|s| {
                matches!(s.len(), 40 | 64)
                    && s.bytes().all(|b| b.is_ascii_hexdigit())
                    && s.bytes().any(|b| b != b'0')
            }),
        "Exact configured story, package and optional epic SHA required"
    );
    tokio::time::timeout(std::time::Duration::from_secs(180), async {
        // Preserve the stricter existing Jira preflight root boundary before
        // handing the canonical state path to the Git proof.
        let path = Store::new(state_dir).dir(&request.key)?;
        let dir = open_dir(&path).map_err(|_|anyhow::anyhow!("Local work directory unavailable or unsafe"))?;
        let state = state_dir.canonicalize().map_err(|_|anyhow::anyhow!("Local state root unavailable"))?;
        let before = work_bytes(&dir).map_err(|_|anyhow::anyhow!("Local work record unavailable or unsafe"))?;
        let work: Work = serde_json::from_slice(&before).map_err(|_|anyhow::anyhow!("Invalid local work record"))?;
        let p = work.packages.iter().find(|p|p.id==request.package).context("Exact package missing")?;
        let plan = PlanRequest {
            key: request.key.clone(), services: vec![p.repo.clone()],
            expected_revision: request.expected_revision,
            require_complete_scope: false,
            expected_binding: request.expected_binding.clone(),
            expected_draft_digest: request.expected_draft_digest.clone(),
        };
        select(cfg,&plan)?;
        local_snapshot(&work,&plan)?;
        ensure!(work.development_ready() && work.package_target_ready(&p.id)
            && matches!(p.status.as_str(),"todo"|"doing") && p.pr_url.is_empty(),
            "Current reviewed concrete new package required; existing or blocked work must be reconciled");
        let remote_repo = cfg.services.get(&p.repo).context("Exact service/repo mapping required")?;
        let (project, slug) = remote_repo.repo.split_once('/').context("Exact project/repo required")?;
        // The same configured service key and explicit live key must map to
        // the same remote identity. No fallback/default project or slug guess.
        ensure!(config.releases.repos.get(&p.repo)==Some(&remote_repo.repo)
            && config.releases.repos.get(&request.live_key)==Some(&remote_repo.repo),
            "Live key and package must share the exact configured repository");
        let agent = config.agent.repos.get(&p.repo).context("Exact configured agent repository required")?;
        let origin = agent.origin_url.as_deref().context("Configured HTTPS origin required")?;
        ensure!(package_live_proof::configured_https_repo(origin).as_deref()==Some(remote_repo.repo.as_str()),
            "Exact credential-free HTTPS origin must match configured project/repo");
        let feature_ref = format!("refs/heads/{}",p.branch);
        config.epic_integration.prebranch_target(&request.environment,project,slug,&request.epic_ref,&feature_ref,origin)?;

        let bridge = RadarBridge::new(&config.radar,cwd);
        let context = bridge.worklog_context().await.map_err(|_|anyhow::anyhow!("Fresh Jira scope unavailable"))?;
        context_valid(&context,cfg)?;
        let (parent,children) = inventory(&bridge,cfg,&request.key).await.map_err(|_|anyhow::anyhow!("Exact Jira Development Task inventory unavailable or contradictory"))?;
        let mapped = local_packages(&work,cfg,&children)?;
        ensure!(mapped.get(&p.repo).is_some_and(|entry|entry.id==p.id),
            "Exact local service binding missing");
        let child = children.iter().find(|c|c.service.as_deref()==Some(p.repo.as_str()) && c.key==p.subtask)
            .context("Exact existing Development Task child required; no child creation here")?;
        let live = package_live_proof::prove_with_epic(config,&state,package_live_proof::ProofRequest{
            key:&request.key,package:&p.id,expected_revision:request.expected_revision,
            expected_binding:&request.expected_binding,live_key:&request.live_key,
        },&package_live_proof::EpicTarget{
                reference:&request.epic_ref,expected_sha:request.expected_epic_sha.as_deref(),
            }).await.map_err(|_|anyhow::anyhow!("Exact unchanged live/epic ref evidence unavailable; review current refs and checkout"))?;
        ensure!(live["story"]==request.key && live["package"]==p.id
            && live["subtask"]==p.subtask && live["service"]==p.repo
            && live["branch"]==p.branch && live["analysis_revision"]==request.expected_revision
            && live["package_binding_digest"]==request.expected_binding
            && live["work_snapshot_digest"]==hash(&before)
            && live["epic_ref"]==request.epic_ref
            && live["origin_verified"]==true && live["local_snapshot_matches"]==true
            && live["remote_rechecked"]==true && live["task_branch_advertised"]==false
            && live["write_authorized"]==false && live["worktree_preparation_authorized"]==false,
            "Git observation does not match exact local/Jira package");
        // A fresh child inventory and scope must still agree after the
        // paired remote Git observations. They are sequential observations,
        // not a distributed transaction, reservation or execution grant.
        let (end_parent,end_children)=inventory(&bridge,cfg,&request.key).await.map_err(|_|anyhow::anyhow!("Jira inventory recheck unavailable or contradictory"))?;
        let end_context=bridge.worklog_context().await.map_err(|_|anyhow::anyhow!("Jira scope recheck unavailable"))?;
        ensure!(end_parent==parent && end_children==children && end_context==context,
            "Jira identity, scope or child inventory changed; recheck required");
        let current=open_dir(&path).map_err(|_|anyhow::anyhow!("Local work directory recheck failed"))?;
        let old_identity=dir.dir_metadata().map_err(|_|anyhow::anyhow!("Local work identity unavailable"))?;
        let current_identity=current.dir_metadata().map_err(|_|anyhow::anyhow!("Local work identity recheck failed"))?;
        let current_bytes=work_bytes(&current).map_err(|_|anyhow::anyhow!("Local work record recheck failed"))?;
        ensure!(identity(&current_identity)==identity(&old_identity)
            && current_bytes==before,
            "Local work snapshot changed; recheck required");
        let jira_evidence_digest=hash(&serde_json::to_vec(&(&context,&parent,&children))?);
        // Only selected fixed fields; never project raw Jira inventory, actor,
        // origin/path, child create body, free-form package or provider context.
        let identity_and_jira=json!({
            "contract":1,"scope":"pre_branch_read_only_evidence","status":"exact_observations_match",
            "key":request.key,"package":p.id,"service":p.repo,"repo":remote_repo.repo,
            "subtask":child.key,"subtask_id":child.id,"feature_ref":feature_ref,
            "analysis_revision":request.expected_revision,"draft_digest":request.expected_draft_digest,
            "package_binding_digest":request.expected_binding,"package_binding_revision":work.package_binding_revision,
            "work_snapshot_digest":hash(&before),"jira_evidence_digest":jira_evidence_digest,
            "jira_development_type_id":child.issue_type_id,"jira_content_type_id":remote_repo.content_type_id,
            "jira_parent_type_id_verified":parent.parent_type_id_verified,
            "jira_exact_child_rechecked":true
        });
        let git_and_limits=json!({
            "epic_environment":request.environment,"epic_ref":request.epic_ref,
            "epic_sha":live["epic_sha"],"epic_target_configured":true,"epic_local_object_verified":false,
            "live_key":request.live_key,"configured_live_ref":live["configured_ref"],
            "remote_live_ref":live["remote_ref"],"remote_live_object_sha":live["remote_object_sha"],"live_commit_sha":live["commit_sha"],
            "origin_verified":true,"local_live_snapshot_matches":true,"remote_refs_rechecked":true,
            "task_branch_advertised":false,"live_observed_at":live["checked_at"],"evidence_complete":true,
            "observation_consistency":"sequential_rechecked_not_atomic_or_reserved",
            "pr_required_before_epic_integration":true,"epic_conflict_checked":false,"deployment_proven":false,
            "jira_create_authorized":false,"worktree_preparation_authorized":false,"branch_creation_authorized":false,
            "merge_authorized":false,"deploy_authorized":false,"push_authorized":false,"provider_launch_authorized":false,
            "write_authorized":false,"apply_supported":false,
            "note":"One configured pre-branch evidence observation only. Live file is not deployment evidence; epic SHA is a remote advertisement, not a local merge or conflict check. Re-run before any separately authorized operation; no reservation or mutation."
        });
        let mut report=identity_and_jira;
        report.as_object_mut().expect("object").extend(git_and_limits.as_object().expect("object").clone());
        Ok::<_,anyhow::Error>(report)
    }).await.context("Pre-branch evidence observation timed out; no writes")?
}
