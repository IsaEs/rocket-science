//! Config comparison between environments (and story branches): reads the
//! services' `application` / `values` files from local checkouts, shows key
//! differences and copies selected values from one side to the other with a
//! backup and an undoable history. Paths come from `[compare]` templates.

pub mod api;
pub mod format;
pub mod git;
pub mod import;
pub mod store;
pub mod story;

use anyhow::{Context, Result, bail};
use format::{Action, ConfigFile, Format};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

pub const MASK: &str = "••••••";

/// Credentials embedded in values: `scheme://user:pass@host`, `password=...`.
pub const DEFAULT_SECRET_VALUE_PATTERN: &str =
    r"(?i)(://[^/\s:@]+:[^/\s@]+@|(pass(word)?|pwd|secret|token)\s*=\s*[^&;,\s]+)";

/// Decides which values are secret: by key name, or by what the value looks like.
pub struct Secrets {
    key: Regex,
    value: Option<Regex>,
    pub mask: bool,
}

impl Secrets {
    pub fn new(cfg: &CompareConfig) -> Result<Self> {
        Ok(Self {
            key: Regex::new(&cfg.secret_pattern).context("compare.secret_pattern geçersiz")?,
            value: match cfg.secret_value_pattern.trim() {
                "" => None,
                p => Some(Regex::new(p).context("compare.secret_value_pattern geçersiz")?),
            },
            mask: cfg.mask_secrets,
        })
    }

    /// Masking forced on (overview cells never show values anyway).
    pub fn always_mask(mut self) -> Self {
        self.mask = true;
        self
    }

    pub fn is_secret_key(&self, key: &str) -> bool {
        self.key.is_match(key)
    }

    pub fn is_secret(&self, key: &str, value: &str) -> bool {
        !is_placeholder(value)
            && (self.key.is_match(key) || self.value.as_ref().is_some_and(|r| r.is_match(value)))
    }

    /// The value as it may be shown.
    pub fn show(&self, key: &str, value: &str) -> String {
        if self.mask && self.is_secret(key, value) {
            MASK.into()
        } else {
            value.into()
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct CompareConfig {
    /// Hide values of keys matching `secret_pattern` (or values matching
    /// `secret_value_pattern`) in the UI and the CLI.
    pub mask_secrets: bool,
    pub secret_pattern: String,
    /// Values that look like credentials whatever their key is
    /// (e.g. `user:pass@` in URLs, `password=` in connection strings).
    pub secret_value_pattern: String,
    /// Kept for old configs; a backup is always taken before a write.
    pub backup: bool,
    /// Named folders usable in path templates as `{name}`.
    pub roots: BTreeMap<String, PathBuf>,
    pub environments: Vec<Environment>,
    pub comparisons: Vec<Comparison>,
    pub services: Vec<Service>,
    /// Base ref for story checks (merge base with the story branch);
    /// empty tries origin/HEAD, origin/main, origin/master.
    pub story_base: String,
}

impl Default for CompareConfig {
    fn default() -> Self {
        Self {
            mask_secrets: true,
            secret_pattern:
                r"(?i)(pass(word)?|secret|token|api[-_]?key|private[-_]?key|credential)".into(),
            secret_value_pattern: DEFAULT_SECRET_VALUE_PATTERN.into(),
            backup: true,
            roots: BTreeMap::new(),
            environments: Vec::new(),
            comparisons: Vec::new(),
            services: Vec::new(),
            story_base: String::new(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum RepoKind {
    /// Service source repository (application file only).
    #[default]
    Code,
    /// Deployment config repository (application and values files).
    Config,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub kind: RepoKind,
    /// Only a label: comparisons with a live side are grouped separately.
    #[serde(default)]
    pub live: bool,
    /// Read the files from this git ref instead of the working tree (e.g. `origin/master`, a tag),
    /// so the result does not depend on what is checked out. `{live}` means the service's entry in
    /// the shared live-versions file. Read-only: nothing is written to such a side.
    #[serde(default, rename = "ref")]
    pub git_ref: String,
    /// Path template of the application file; `{ext}` tries yml, yaml, properties.
    pub application: String,
    /// Path template of the values file (config repositories); `{ext}` tries yml, yaml.
    #[serde(default)]
    pub values: String,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    #[default]
    Application,
    Values,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub left: String,
    pub right: String,
    #[serde(default)]
    pub file: FileKind,
}

impl Comparison {
    pub fn id(&self) -> String {
        match self.file {
            FileKind::Application => format!("{}-{}", self.left, self.right),
            FileKind::Values => format!("{}-{}-values", self.left, self.right),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub id: String,
    #[serde(default)]
    pub label: String,
    /// Extra template variables, e.g. `{ repo = "order-service", chart = "order" }`.
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Bitbucket repository name (story check); empty uses `vars.repo`, then the id.
    #[serde(default)]
    pub repository: String,
    /// Per-environment path overrides.
    #[serde(default)]
    pub paths: BTreeMap<String, PathOverride>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct PathOverride {
    #[serde(default)]
    pub application: String,
    #[serde(default)]
    pub values: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

impl CompareConfig {
    pub fn validate(&self) -> Result<()> {
        Regex::new(&self.secret_pattern).context("compare.secret_pattern is not a valid regex")?;
        Regex::new(&self.secret_value_pattern)
            .context("compare.secret_value_pattern is not a valid regex")?;
        let mut seen = std::collections::HashSet::new();
        for env in &self.environments {
            if !valid_id(&env.id) || !seen.insert(env.id.as_str()) {
                bail!("compare.environments need unique ids (letters, digits, - _ .)");
            }
            if env.application.trim().is_empty() {
                bail!("compare environment {} needs an application path", env.id);
            }
        }
        let mut cmp_ids = std::collections::HashSet::new();
        for c in &self.comparisons {
            let (Some(l), Some(r)) = (self.env(&c.left), self.env(&c.right)) else {
                bail!(
                    "compare.comparisons refer to unknown environment {} / {}",
                    c.left,
                    c.right
                );
            };
            if c.left == c.right || !cmp_ids.insert(c.id()) {
                bail!("compare.comparisons must be unique and compare two environments");
            }
            if c.file == FileKind::Values && (l.values.is_empty() || r.values.is_empty()) {
                bail!(
                    "values comparison {} needs values paths on both environments",
                    c.id()
                );
            }
        }
        let mut svc = std::collections::HashSet::new();
        for s in &self.services {
            if !valid_id(&s.id) || !svc.insert(s.id.as_str()) {
                bail!("compare.services need unique ids (letters, digits, - _ .)");
            }
            if s.paths.keys().any(|e| self.env(e).is_none()) {
                bail!("compare service {} overrides an unknown environment", s.id);
            }
        }
        Ok(())
    }

    pub fn env(&self, id: &str) -> Option<&Environment> {
        self.environments.iter().find(|e| e.id == id)
    }

    pub fn comparison(&self, id: &str) -> Option<&Comparison> {
        self.comparisons.iter().find(|c| c.id() == id)
    }

    pub fn service(&self, id: &str) -> Option<&Service> {
        self.services.iter().find(|s| s.id == id)
    }

    /// Resolves a service's file in an environment (`{ext}` to the existing extension).
    pub fn resolve(&self, service: &Service, env: &Environment, file: FileKind) -> Option<PathBuf> {
        let custom = service.paths.get(&env.id).map(|p| match file {
            FileKind::Application => p.application.as_str(),
            FileKind::Values => p.values.as_str(),
        });
        let template = match custom.filter(|t| !t.is_empty()) {
            Some(t) => t,
            None => match file {
                FileKind::Application => env.application.as_str(),
                FileKind::Values => env.values.as_str(),
            },
        };
        if template.is_empty() {
            return None;
        }
        let mut text = template.to_string();
        for (name, root) in &self.roots {
            text = text.replace(&format!("{{{name}}}"), &root.to_string_lossy());
        }
        for (name, value) in &service.vars {
            text = text.replace(&format!("{{{name}}}"), value);
        }
        text = text.replace("{service}", &service.id);
        let exts: &[&str] = match file {
            FileKind::Application => &["yml", "yaml", "properties"],
            FileKind::Values => &["yml", "yaml"],
        };
        if text.contains("{ext}") {
            let found = exts
                .iter()
                .map(|e| PathBuf::from(text.replace("{ext}", e)))
                .find(|p| p.is_file());
            return Some(found.unwrap_or_else(|| PathBuf::from(text.replace("{ext}", exts[0]))));
        }
        Some(PathBuf::from(text))
    }
}

type Cached = (SystemTime, u64, Arc<ConfigFile>);
type RefFiles = HashMap<(String, String), Option<Arc<ConfigFile>>>;

/// One overview cell, valid while both parsed files and the exclusions stay the same.
pub struct CellEntry {
    left: Option<Arc<ConfigFile>>,
    right: Option<Arc<ConfigFile>>,
    sig: String,
    pub cell: api::Cell,
}

/// Parsed files, reused while size and modification time are unchanged; files read from a git
/// ref are reused for as long as the ref points to the same commit.
#[derive(Default)]
pub struct Cache {
    files: Mutex<HashMap<PathBuf, Cached>>,
    refs: Mutex<RefFiles>,
    cells: Mutex<HashMap<(String, String), CellEntry>>,
}

fn same_file(a: &Option<Arc<ConfigFile>>, b: &Option<Arc<ConfigFile>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

/// `service = "ref"` entries of the live-versions file shared with pist and radar.
fn live_versions() -> HashMap<String, String> {
    let path = std::env::var_os("LIVE_VERSIONS_FILE")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".live-versions.toml"))
        });
    let Some(text) = path.and_then(|p| std::fs::read_to_string(p).ok()) else {
        return HashMap::new();
    };
    let Ok(value) = text.parse::<toml::Table>() else {
        return HashMap::new();
    };
    value
        .get("services")
        .and_then(|v| v.as_table())
        .map(|t| {
            t.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

impl Service {
    /// Names this service may have in the live-versions file.
    fn live_names(&self) -> Vec<&str> {
        let mut names = Vec::new();
        for n in [
            self.repository.as_str(),
            self.vars.get("repo").map_or("", String::as_str),
            self.id.as_str(),
        ] {
            if !n.is_empty() && !names.contains(&n) {
                names.push(n);
            }
        }
        names
    }
}

impl Environment {
    /// The ref this environment reads for `service`, if it reads from git.
    pub fn ref_for(&self, service: &Service) -> Option<String> {
        let r = self.git_ref.trim();
        if r.is_empty() {
            return None;
        }
        if r == "{live}" {
            let live = live_versions();
            return Some(
                service
                    .live_names()
                    .iter()
                    .find_map(|n| live.get(*n).cloned())
                    .unwrap_or_default(),
            );
        }
        Some(r.to_string())
    }
}

impl Cache {
    /// Drops everything (after a checkout changed many files).
    pub fn clear(&self) {
        self.files.lock().unwrap().clear();
        self.refs.lock().unwrap().clear();
        self.cells.lock().unwrap().clear();
    }

    /// Drops a file after ted itself wrote it.
    pub fn forget(&self, path: &Path) {
        self.files.lock().unwrap().remove(path);
    }

    /// Cell of the overview, recomputed only when a file or the exclusions changed.
    pub fn cell(
        &self,
        key: (String, String),
        left: &Option<Arc<ConfigFile>>,
        right: &Option<Arc<ConfigFile>>,
        sig: &str,
        compute: impl FnOnce() -> api::Cell,
    ) -> api::Cell {
        if let Some(e) = self.cells.lock().unwrap().get(&key)
            && e.sig == sig
            && same_file(&e.left, left)
            && same_file(&e.right, right)
        {
            return e.cell.clone();
        }
        let cell = compute();
        self.cells.lock().unwrap().insert(
            key,
            CellEntry {
                left: left.clone(),
                right: right.clone(),
                sig: sig.into(),
                cell: cell.clone(),
            },
        );
        cell
    }

    /// Loads one side of a comparison: the working-tree file, or the file at the
    /// environment's git ref. Returns the file and the commit it was read at.
    pub fn load_side(
        &self,
        service: &Service,
        env: &Environment,
        path: &Path,
    ) -> Result<(Option<Arc<ConfigFile>>, Option<RefInfo>)> {
        let Some(name) = env.ref_for(service) else {
            return Ok((self.load(path)?, None));
        };
        if name.is_empty() {
            return Ok((None, Some(RefInfo::default())));
        }
        let Some((root, gitdir)) = git::find_repo(path) else {
            bail!("{} bir git deposunda değil", path.display());
        };
        let Some(sha) = git::resolve_ref(&root, &gitdir, &name) else {
            bail!("{name} bu depoda bulunamadı ({})", root.display());
        };
        let info = RefInfo {
            name: name.clone(),
            commit: sha.chars().take(10).collect(),
        };
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let mut candidates = vec![rel.clone()];
        if let Some((stem, ext)) = rel.rsplit_once('.')
            && matches!(ext, "yml" | "yaml" | "properties")
        {
            candidates.extend(
                ["yml", "yaml", "properties"]
                    .iter()
                    .filter(|e| **e != ext)
                    .map(|e| format!("{stem}.{e}")),
            );
        }
        for rel in candidates {
            let key = (sha.clone(), rel.clone());
            if let Some(hit) = self.refs.lock().unwrap().get(&key) {
                if hit.is_some() {
                    return Ok((hit.clone(), Some(info)));
                }
                continue;
            }
            let file = git::show(&root, &sha, &rel)
                .map(|text| Arc::new(ConfigFile::parse(Format::of(Path::new(&rel)), &text)));
            let mut refs = self.refs.lock().unwrap();
            if refs.len() > 2000 {
                refs.clear();
            }
            refs.insert(key, file.clone());
            if file.is_some() {
                return Ok((file, Some(info)));
            }
        }
        Ok((None, Some(info)))
    }

    pub fn load(&self, path: &Path) -> Result<Option<Arc<ConfigFile>>> {
        let Ok(meta) = std::fs::metadata(path) else {
            return Ok(None);
        };
        if !meta.is_file() {
            return Ok(None);
        }
        let stamp = (
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            meta.len(),
        );
        if let Some((m, l, f)) = self.files.lock().unwrap().get(path)
            && (*m, *l) == stamp
        {
            return Ok(Some(Arc::clone(f)));
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("{} okunamadı", path.display()))?;
        let file = Arc::new(ConfigFile::parse(Format::of(path), &text));
        let mut files = self.files.lock().unwrap();
        if files.len() > 2000 {
            files.clear();
        }
        files.insert(path.to_path_buf(), (stamp.0, stamp.1, Arc::clone(&file)));
        Ok(Some(file))
    }
}

/// The ref and commit a side was read at.
#[derive(Debug, Serialize, Clone, Default)]
pub struct RefInfo {
    pub name: String,
    pub commit: String,
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Same,
    Changed,
    /// Only on the right.
    Added,
    /// Only on the left.
    Removed,
}

#[derive(Debug, Serialize, Clone)]
pub struct Side {
    pub value: String,
    pub line: usize,
}

#[derive(Debug, Serialize, Clone)]
pub struct Row {
    pub key: String,
    pub status: Status,
    pub secret: bool,
    pub movable: bool,
    pub left: Option<Side>,
    pub right: Option<Side>,
    /// Id of the exclusion that hides this difference.
    pub excluded_by: Option<String>,
}

#[derive(Debug, Serialize, Default, Clone, Copy)]
pub struct Summary {
    pub changed: usize,
    pub added: usize,
    pub removed: usize,
    pub excluded: usize,
    pub same: usize,
    /// Differences not hidden by an exclusion.
    pub total: usize,
}

pub struct DiffOptions<'a> {
    pub secrets: &'a Secrets,
    pub exclusions: &'a [store::CompiledExclusion],
}

/// Key-by-key comparison in left-file order; right-only keys follow the
/// nearest preceding shared key.
pub fn diff(
    left: Option<&ConfigFile>,
    right: Option<&ConfigFile>,
    opts: &DiffOptions,
) -> (Vec<Row>, Summary) {
    let empty = Vec::new();
    let l = left.map_or(&empty, |f| &f.leaves);
    let r = right.map_or(&empty, |f| &f.leaves);
    let left_pos: HashMap<&str, usize> = l
        .iter()
        .enumerate()
        .map(|(i, x)| (x.display.as_str(), i))
        .collect();
    let right_map: HashMap<&str, &format::Leaf> =
        r.iter().map(|x| (x.display.as_str(), x)).collect();
    let mut ordered: Vec<(f64, &str)> = l
        .iter()
        .enumerate()
        .map(|(i, x)| (i as f64, x.display.as_str()))
        .collect();
    let mut anchor = -1.0;
    let mut sub = 0.0;
    for x in r {
        if let Some(i) = left_pos.get(x.display.as_str()) {
            anchor = *i as f64;
            sub = 0.0;
        } else {
            sub += 0.001;
            ordered.push((anchor + sub, x.display.as_str()));
        }
    }
    ordered.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut summary = Summary::default();
    let rows: Vec<Row> = ordered
        .into_iter()
        .map(|(_, key)| {
            let lv = left_pos.get(key).map(|i| &l[*i]);
            let rv = right_map.get(key).copied();
            let status = match (lv, rv) {
                (Some(a), Some(b)) if a.value == b.value => Status::Same,
                (Some(_), Some(_)) => Status::Changed,
                (None, _) => Status::Added,
                (_, None) => Status::Removed,
            };
            let secret = opts.secrets.is_secret_key(key)
                || [lv, rv]
                    .into_iter()
                    .flatten()
                    .any(|x| opts.secrets.is_secret(key, &x.value));
            let show = |leaf: &format::Leaf| Side {
                value: if opts.secrets.mask && secret && !is_placeholder(&leaf.value) {
                    MASK.into()
                } else {
                    leaf.value.clone()
                },
                line: leaf.line,
            };
            let base = lv.or(rv).unwrap();
            let excluded_by = if status == Status::Same {
                None
            } else {
                store::match_exclusion(
                    opts.exclusions,
                    key,
                    status,
                    lv.map(|x| x.value.as_str()),
                    rv.map(|x| x.value.as_str()),
                )
            };
            match (status, &excluded_by) {
                (Status::Same, _) => summary.same += 1,
                (_, Some(_)) => summary.excluded += 1,
                (s, None) => {
                    summary.total += 1;
                    match s {
                        Status::Changed => summary.changed += 1,
                        Status::Added => summary.added += 1,
                        Status::Removed => summary.removed += 1,
                        Status::Same => {}
                    }
                }
            }
            Row {
                key: key.to_string(),
                status,
                secret,
                movable: !base.path.iter().any(|s| matches!(s, format::Seg::Index(_))),
                left: lv.map(show),
                right: rv.map(show),
                excluded_by,
            }
        })
        .collect();
    (rows, summary)
}

/// `${VAR}` references, numbers and booleans are not secrets themselves.
pub(crate) fn is_placeholder(value: &str) -> bool {
    let v = value.trim();
    (v.starts_with("${") && v.ends_with('}'))
        || v.is_empty()
        || v.parse::<f64>().is_ok()
        || v.eq_ignore_ascii_case("true")
        || v.eq_ignore_ascii_case("false")
}

/// File lines for the side-by-side view, with secret values masked.
pub fn masked_lines(file: &ConfigFile, secrets: &Secrets) -> Vec<String> {
    let mut lines = file.lines.clone();
    if !secrets.mask {
        return lines;
    }
    for leaf in &file.leaves {
        if !secrets.is_secret(&leaf.display, &leaf.value) {
            continue;
        }
        if let Some(line) = lines.get_mut(leaf.line.saturating_sub(1)) {
            let cut = match file.format {
                Format::Properties => line.find(['=', ':']).map(|i| i + 1),
                Format::Yaml => line
                    .find(": ")
                    .map(|i| i + 2)
                    .or_else(|| line.find(':').map(|i| i + 1)),
            };
            if let Some(i) = cut {
                line.truncate(i);
                line.push_str(if matches!(file.format, Format::Yaml) {
                    " "
                } else {
                    ""
                });
                line.push_str(MASK);
            }
        }
    }
    lines
}

/// Key, what happened to it, and whether the user edited the value.
pub type KeyChange = (String, Action, bool);

/// Copies `keys` from `source` into `target` (deleting keys the source lacks)
/// and returns the new target text plus per-key results.
pub fn apply(
    source: &ConfigFile,
    target: &ConfigFile,
    keys: &[String],
    overrides: &BTreeMap<String, String>,
) -> Result<(String, Vec<KeyChange>)> {
    let mut file = target.clone();
    let mut results = Vec::new();
    for key in keys {
        let edited = overrides.get(key).map(String::as_str);
        if edited == Some(MASK) {
            bail!("{key}: maskeli değer yazılamaz");
        }
        let action = file
            .apply(key, source, edited)
            .with_context(|| format!("{key} taşınamadı"))?;
        results.push((key.clone(), action, edited.is_some()));
    }
    Ok((file.render(), results))
}
