//! Views served to the UI (and the CLI) for the compare screens.

use super::{
    Cache, CompareConfig, Comparison, DiffOptions, FileKind, Row, Secrets, Summary, diff,
    format::{Action, Format},
    git, masked_lines, store,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};

#[derive(Debug, Serialize)]
pub struct ComparisonView {
    pub id: String,
    pub left: String,
    pub right: String,
    pub file: FileKind,
    pub live: bool,
    pub label: String,
}

/// What a comparison cell means. Counts are only a verdict when the state is
/// `same` or `different`; a missing file is never "no difference".
#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CellState {
    Same,
    Different,
    MissingLeft,
    MissingRight,
    #[default]
    MissingBoth,
    Error,
}

impl CellState {
    pub fn of(left_exists: bool, right_exists: bool, error: bool, summary: &Summary) -> Self {
        match (error, left_exists, right_exists) {
            (true, _, _) => Self::Error,
            (_, false, false) => Self::MissingBoth,
            (_, false, true) => Self::MissingLeft,
            (_, true, false) => Self::MissingRight,
            _ if summary.total == 0 => Self::Same,
            _ => Self::Different,
        }
    }

    /// Both files were read, so the counts can be trusted as a comparison.
    pub fn complete(self) -> bool {
        matches!(self, Self::Same | Self::Different)
    }
}

#[derive(Debug, Serialize, Default)]
pub struct Cell {
    pub state: CellState,
    /// Same as `state` being `same` or `different`.
    pub complete: bool,
    pub left_exists: bool,
    pub right_exists: bool,
    pub summary: Summary,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct BranchGroup {
    pub branch: String,
    pub services: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct EnvBranches {
    pub env: String,
    pub branches: Vec<BranchGroup>,
}

#[derive(Debug, Serialize)]
pub struct Overview {
    pub environments: Vec<super::Environment>,
    pub comparisons: Vec<ComparisonView>,
    pub services: Vec<ServiceView>,
    /// service -> comparison -> cell
    pub cells: BTreeMap<String, BTreeMap<String, Cell>>,
    pub branches: Vec<EnvBranches>,
}

#[derive(Debug, Serialize)]
pub struct ServiceView {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Serialize)]
pub struct FileView {
    pub env: String,
    pub path: Option<PathBuf>,
    pub exists: bool,
    pub format: Option<Format>,
    pub errors: Vec<String>,
    pub lines: Vec<String>,
    pub git: git::GitInfo,
}

#[derive(Debug, Serialize)]
pub struct DiffView {
    pub service: String,
    pub comparison: String,
    pub state: CellState,
    pub complete: bool,
    pub left: FileView,
    pub right: FileView,
    pub rows: Vec<Row>,
    pub summary: Summary,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyRequest {
    pub service: String,
    pub comparison: String,
    /// "right" copies left -> right, "left" copies right -> left.
    pub to: String,
    pub keys: Vec<String>,
    #[serde(default)]
    pub overrides: BTreeMap<String, String>,
    /// Keys the source lacks are deleted from the target only when this is set.
    #[serde(default)]
    pub allow_delete: bool,
}

/// What an apply would do, without writing anything.
#[derive(Debug, Serialize)]
pub struct ApplyPreview {
    pub service: String,
    pub comparison: String,
    pub from: String,
    pub to: String,
    pub file: PathBuf,
    /// The target file does not exist yet and would be created.
    pub created: bool,
    pub keys: Vec<store::KeyResult>,
    /// Keys that would be removed from the target.
    pub deletes: Vec<String>,
    /// Always true: a backup is taken before every write.
    pub backup: bool,
}

fn label(cfg: &CompareConfig, env: &str) -> String {
    cfg.env(env)
        .map(|e| {
            if e.label.is_empty() {
                e.id.clone()
            } else {
                e.label.clone()
            }
        })
        .unwrap_or_else(|| env.into())
}

fn comparison_view(cfg: &CompareConfig, c: &Comparison) -> ComparisonView {
    let live = [&c.left, &c.right]
        .iter()
        .any(|e| cfg.env(e).is_some_and(|e| e.live));
    ComparisonView {
        id: c.id(),
        left: c.left.clone(),
        right: c.right.clone(),
        file: c.file,
        live,
        label: format!("{} ↔ {}", label(cfg, &c.left), label(cfg, &c.right)),
    }
}

pub fn overview(
    cfg: &CompareConfig,
    cache: &Cache,
    exclusions: &[store::Exclusion],
) -> Result<Overview> {
    let secrets = Secrets::new(cfg)?.always_mask();
    let services: Vec<_> = cfg.services.iter().filter(|s| s.enabled).collect();
    let mut cells = BTreeMap::new();
    let mut branch_map: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    for service in &services {
        let mut row = BTreeMap::new();
        for c in &cfg.comparisons {
            let (Some(l), Some(r)) = (cfg.env(&c.left), cfg.env(&c.right)) else {
                continue;
            };
            let lp = cfg.resolve(service, l, c.file);
            let rp = cfg.resolve(service, r, c.file);
            let mut cell = Cell::default();
            let load = |p: &Option<PathBuf>| -> Result<Option<std::sync::Arc<super::ConfigFile>>> {
                match p {
                    Some(p) => cache.load(p),
                    None => Ok(None),
                }
            };
            match (load(&lp), load(&rp)) {
                (Ok(lf), Ok(rf)) => {
                    cell.left_exists = lf.is_some();
                    cell.right_exists = rf.is_some();
                    let compiled = store::compile(exclusions, &service.id, &c.id());
                    let opts = DiffOptions {
                        secrets: &secrets,
                        exclusions: &compiled,
                    };
                    if lf.is_some() || rf.is_some() {
                        cell.summary = diff(lf.as_deref(), rf.as_deref(), &opts).1;
                    }
                    let parse_errors: Vec<_> = lf
                        .iter()
                        .chain(rf.iter())
                        .flat_map(|f| f.errors.clone())
                        .collect();
                    if !parse_errors.is_empty() {
                        cell.error = Some(parse_errors.join("; "));
                    }
                }
                (Err(e), _) | (_, Err(e)) => cell.error = Some(format!("{e:#}")),
            }
            cell.state = CellState::of(
                cell.left_exists,
                cell.right_exists,
                cell.error.is_some(),
                &cell.summary,
            );
            cell.complete = cell.state.complete();
            row.insert(c.id(), cell);
        }
        cells.insert(service.id.clone(), row);
        for env in &cfg.environments {
            if let Some(path) = cfg.resolve(service, env, FileKind::Application)
                && let Some(branch) = git::fast(&path).branch
            {
                branch_map
                    .entry(env.id.clone())
                    .or_default()
                    .entry(branch)
                    .or_default()
                    .push(service.id.clone());
            }
        }
    }
    let branches = cfg
        .environments
        .iter()
        .filter_map(|e| {
            branch_map.remove(&e.id).map(|b| EnvBranches {
                env: e.id.clone(),
                branches: b
                    .into_iter()
                    .map(|(branch, services)| BranchGroup { branch, services })
                    .collect(),
            })
        })
        .collect();
    Ok(Overview {
        environments: cfg.environments.clone(),
        comparisons: cfg
            .comparisons
            .iter()
            .map(|c| comparison_view(cfg, c))
            .collect(),
        services: services
            .iter()
            .map(|s| ServiceView {
                id: s.id.clone(),
                label: if s.label.is_empty() {
                    s.id.clone()
                } else {
                    s.label.clone()
                },
            })
            .collect(),
        cells,
        branches,
    })
}

struct Resolved<'a> {
    comparison: &'a Comparison,
    left: Option<PathBuf>,
    right: Option<PathBuf>,
}

fn resolve<'a>(cfg: &'a CompareConfig, service: &str, comparison: &str) -> Result<Resolved<'a>> {
    let s = cfg.service(service).context("Servis ayarlarda yok")?;
    let c = cfg
        .comparison(comparison)
        .context("Karşılaştırma ayarlarda yok")?;
    let l = cfg.env(&c.left).context("Ortam yok")?;
    let r = cfg.env(&c.right).context("Ortam yok")?;
    Ok(Resolved {
        comparison: c,
        left: cfg.resolve(s, l, c.file),
        right: cfg.resolve(s, r, c.file),
    })
}

pub fn diff_view(
    cfg: &CompareConfig,
    cache: &Cache,
    exclusions: &[store::Exclusion],
    service: &str,
    comparison: &str,
) -> Result<DiffView> {
    let r = resolve(cfg, service, comparison)?;
    let secrets = Secrets::new(cfg)?;
    let lf = match &r.left {
        Some(p) => cache.load(p)?,
        None => None,
    };
    let rf = match &r.right {
        Some(p) => cache.load(p)?,
        None => None,
    };
    let compiled = store::compile(exclusions, service, comparison);
    let opts = DiffOptions {
        secrets: &secrets,
        exclusions: &compiled,
    };
    let (rows, summary) = diff(lf.as_deref(), rf.as_deref(), &opts);
    let view = |env: &str,
                path: &Option<PathBuf>,
                file: &Option<std::sync::Arc<super::ConfigFile>>| FileView {
        env: env.into(),
        path: path.clone(),
        exists: file.is_some(),
        format: file.as_ref().map(|f| f.format),
        errors: file.as_ref().map(|f| f.errors.clone()).unwrap_or_default(),
        lines: file
            .as_ref()
            .map(|f| masked_lines(f, &secrets))
            .unwrap_or_default(),
        git: path.as_deref().map(git::fast).unwrap_or_default(),
    };
    let left = view(&r.comparison.left, &r.left, &lf);
    let right = view(&r.comparison.right, &r.right, &rf);
    let state = CellState::of(
        left.exists,
        right.exists,
        !left.errors.is_empty() || !right.errors.is_empty(),
        &summary,
    );
    Ok(DiffView {
        service: service.into(),
        comparison: comparison.into(),
        state,
        complete: state.complete(),
        left,
        right,
        rows,
        summary,
    })
}

struct Planned {
    preview: ApplyPreview,
    text: String,
    to_path: PathBuf,
}

fn plan(cfg: &CompareConfig, cache: &Cache, request: &ApplyRequest) -> Result<Planned> {
    if request.keys.is_empty() || request.keys.len() > 2000 {
        bail!("Taşınacak anahtar seçilmedi");
    }
    let r = resolve(cfg, &request.service, &request.comparison)?;
    let (from_path, to_path, from, to) = match request.to.as_str() {
        "right" => (&r.left, &r.right, &r.comparison.left, &r.comparison.right),
        "left" => (&r.right, &r.left, &r.comparison.right, &r.comparison.left),
        _ => bail!("Yön 'right' veya 'left' olmalı"),
    };
    let from_path = from_path.as_ref().context("Kaynak dosya yolu yok")?;
    let to_path = to_path.as_ref().context("Hedef dosya yolu yok")?;
    let source = cache.load(from_path)?.context("Kaynak dosya bulunamadı")?;
    if !source.errors.is_empty() {
        bail!("Kaynak dosya okunamadı: {}", source.errors.join("; "));
    }
    let (target, created) = match cache.load(to_path)? {
        Some(t) => (t, false),
        None => {
            if !to_path.parent().is_some_and(|p| p.is_dir()) {
                bail!("Hedef klasör yok: {}", to_path.display());
            }
            (
                std::sync::Arc::new(super::ConfigFile::parse(Format::of(to_path), "")),
                true,
            )
        }
    };
    if !target.errors.is_empty() {
        bail!("Hedef dosya okunamadı: {}", target.errors.join("; "));
    }
    let known: HashMap<&str, ()> = source
        .leaves
        .iter()
        .chain(&target.leaves)
        .map(|l| (l.display.as_str(), ()))
        .collect();
    if let Some(k) = request
        .keys
        .iter()
        .find(|k| !known.contains_key(k.as_str()))
    {
        bail!("Anahtar dosyalarda yok: {k}");
    }
    let (text, results) = super::apply(&source, &target, &request.keys, &request.overrides)?;
    let keys: Vec<store::KeyResult> = results
        .into_iter()
        .map(|(key, action, edited)| store::KeyResult {
            key,
            action,
            edited,
        })
        .collect();
    let deletes = keys
        .iter()
        .filter(|k| k.action == Action::Deleted)
        .map(|k| k.key.clone())
        .collect();
    Ok(Planned {
        preview: ApplyPreview {
            service: request.service.clone(),
            comparison: request.comparison.clone(),
            from: from.clone(),
            to: to.clone(),
            file: to_path.clone(),
            created,
            keys,
            deletes,
            backup: true,
        },
        text,
        to_path: to_path.clone(),
    })
}

/// What `apply` would write; nothing changes on disk.
pub fn preview(cfg: &CompareConfig, cache: &Cache, request: &ApplyRequest) -> Result<ApplyPreview> {
    Ok(plan(cfg, cache, request)?.preview)
}

/// Copies the selected keys and records the write. Returns the history entry.
/// Refuses to delete keys unless `allow_delete` is set; always backs up first.
pub fn apply(
    cfg: &CompareConfig,
    cache: &Cache,
    store: &store::Store,
    request: &ApplyRequest,
) -> Result<store::HistoryEntry> {
    let planned = plan(cfg, cache, request)?;
    let p = planned.preview;
    if !p.deletes.is_empty() && !request.allow_delete {
        bail!(
            "Bu işlem hedeften {} anahtar siler ({}); onaylamak için silmeye izin verin (CLI: --allow-delete)",
            p.deletes.len(),
            p.deletes.join(", ")
        );
    }
    cache.forget(&planned.to_path);
    store.write(
        true,
        &planned.to_path,
        &planned.text,
        &request.service,
        &request.comparison,
        &p.from,
        &p.to,
        p.keys,
    )
}

/// Path of one side ("left" / "right") of a comparison for a service.
pub fn side_path(
    cfg: &CompareConfig,
    service: &str,
    comparison: &str,
    side: &str,
) -> Result<PathBuf> {
    let r = resolve(cfg, service, comparison)?;
    match side {
        "left" => r.left,
        "right" => r.right,
        _ => bail!("Taraf 'left' veya 'right' olmalı"),
    }
    .context("Bu taraf için dosya yolu tanımlı değil")
}
