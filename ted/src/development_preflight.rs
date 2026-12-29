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

const MAX_SERVICES: usize = 12;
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
        "Select an exact configured parent and 1..12 affected services"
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
fn local_packages<'a>(
    w: &'a Work,
    cfg: &DevelopmentPreflightConfig,
    children: &[ChildEvidence],
) -> Result<BTreeMap<String, &'a crate::work::Package>> {
    let mut ids = BTreeSet::new();
    let mut child_keys = BTreeSet::new();
    let mut mapped = BTreeMap::new();
    for p in &w.packages {
        ensure!(
            clean(&p.id, 80) && ids.insert(&p.id),
            "Duplicate/invalid local package ID"
        );
        if p.is_planning_only() {
            continue;
        }
        // Work::Package.repo is the exact Pist service/library key, not a
        // Bitbucket PROJECT/repo or slug. The validated explicit config map
        // binds that key to the separately reported remote repository.
        let (name, _) = cfg
            .services
            .get_key_value(&p.repo)
            .context("Local package lacks an exact configured Pist service key")?;
        ensure!(
            mapped.insert(name.clone(), p).is_none() && clean(&p.title, 240),
            "Duplicate local service package or invalid title"
        );
        let observed = children.iter().find(|c| c.service.as_deref() == Some(name));
        if !p.subtask.is_empty() {
            ensure!(
                child_keys.insert(&p.subtask) && observed.is_some_and(|c| c.key == p.subtask),
                "Local subtask differs from exact observed Jira development child"
            );
        }
        if !p.branch.is_empty() {
            ensure!(
                !p.subtask.is_empty() && branch_matches_child(&p.branch, &p.subtask),
                "Local branch without exact child binding; review manually"
            );
        }
    }
    Ok(mapped)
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
        let bridge=RadarBridge::new(&config.radar,cwd);
        let context=bridge.worklog_context().await?;
        context_valid(&context,cfg)?;
        let (parent, children)=inventory(&bridge,cfg,&r.key).await?;
        let packages=local_packages(&work,cfg,&children)?;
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
            "child_evidence":children,"services":rows,"apply_supported":false,"write_authorized":false,
            "warnings":["No Jira create, local binding, Git ref, deploy or launch authorization. Inventory is an advisory observation, not distributed uniqueness or a durable receipt."]});
        plan["plan_digest"]=json!(hash(&serde_json::to_vec(&plan)?));
        Ok::<_,anyhow::Error>(plan)
    }).await.context("Development preflight timed out; no writes")?
}
