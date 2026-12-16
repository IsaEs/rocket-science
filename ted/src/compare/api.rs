//! Views served to the UI (and the CLI) for the compare screens.

use super::{
    Cache, CompareConfig, Comparison, DiffOptions, FileKind, Row, Summary, diff, format::Format,
    git, masked_lines, store,
};
use anyhow::{Context, Result, bail};
use regex::Regex;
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

#[derive(Debug, Serialize, Default)]
pub struct Cell {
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

fn secret_regex(cfg: &CompareConfig) -> Result<Regex> {
    Regex::new(&cfg.secret_pattern).context("compare.secret_pattern geçersiz")
}

pub fn overview(
    cfg: &CompareConfig,
    cache: &Cache,
    exclusions: &[store::Exclusion],
) -> Result<Overview> {
    let secret = secret_regex(cfg)?;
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
                        secret: &secret,
                        mask: true,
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
    let secret = secret_regex(cfg)?;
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
        secret: &secret,
        mask: cfg.mask_secrets,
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
            .map(|f| masked_lines(f, &secret, cfg.mask_secrets))
            .unwrap_or_default(),
        git: path.as_deref().map(git::fast).unwrap_or_default(),
    };
    Ok(DiffView {
        service: service.into(),
        comparison: comparison.into(),
        left: view(&r.comparison.left, &r.left, &lf),
        right: view(&r.comparison.right, &r.right, &rf),
        rows,
        summary,
    })
}

/// Copies the selected keys and records the write. Returns the history entry.
pub fn apply(
    cfg: &CompareConfig,
    cache: &Cache,
    store: &store::Store,
    request: &ApplyRequest,
) -> Result<store::HistoryEntry> {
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
    let target = match cache.load(to_path)? {
        Some(t) => t,
        None => {
            if !to_path.parent().is_some_and(|p| p.is_dir()) {
                bail!("Hedef klasör yok: {}", to_path.display());
            }
            std::sync::Arc::new(super::ConfigFile::parse(Format::of(to_path), ""))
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
    cache.forget(to_path);
    store.write(
        cfg.backup,
        to_path,
        &text,
        &request.service,
        &request.comparison,
        from,
        to,
        results
            .into_iter()
            .map(|(key, action, edited)| store::KeyResult {
                key,
                action,
                edited,
            })
            .collect(),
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
