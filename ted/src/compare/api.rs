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

#[derive(Debug, Serialize, Default, Clone)]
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
    /// Set when the side is read from a git ref (read-only).
    pub reference: Option<super::RefInfo>,
    /// Hash of the file as shown; the line editor sends it back so a changed file is not overwritten.
    pub hash: String,
    /// 0-based lines whose value is masked, with a hash of the real line: the screen compares
    /// by the hash and never edits them.
    pub secret_lines: BTreeMap<usize, String>,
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

/// Services, comparisons and environments only: what the screens need to fill their pickers,
/// without reading a single config file.
pub fn index(cfg: &CompareConfig) -> Overview {
    Overview {
        environments: cfg.environments.clone(),
        comparisons: cfg
            .comparisons
            .iter()
            .map(|c| comparison_view(cfg, c))
            .collect(),
        services: cfg
            .services
            .iter()
            .filter(|s| s.enabled)
            .map(|s| ServiceView {
                id: s.id.clone(),
                label: if s.label.is_empty() {
                    s.id.clone()
                } else {
                    s.label.clone()
                },
            })
            .collect(),
        cells: BTreeMap::new(),
        branches: Vec::new(),
    }
}

type ServiceRow = (BTreeMap<String, Cell>, Vec<(String, String)>);

fn service_row(
    cfg: &CompareConfig,
    cache: &Cache,
    exclusions: &[store::Exclusion],
    sig: &str,
    secrets: &Secrets,
    service: &super::Service,
) -> ServiceRow {
    let mut row = BTreeMap::new();
    for c in &cfg.comparisons {
        let (Some(l), Some(r)) = (cfg.env(&c.left), cfg.env(&c.right)) else {
            continue;
        };
        let lp = cfg.resolve(service, l, c.file);
        let rp = cfg.resolve(service, r, c.file);
        let load = |env: &super::Environment, p: &Option<PathBuf>| match p {
            Some(p) => cache.load_side(service, env, p).map(|(f, _)| f),
            None => Ok(None),
        };
        let (lf, rf) = (load(l, &lp), load(r, &rp));
        let cell = match (lf, rf) {
            (Ok(lf), Ok(rf)) => cache.cell((service.id.clone(), c.id()), &lf, &rf, sig, || {
                let mut cell = Cell {
                    left_exists: lf.is_some(),
                    right_exists: rf.is_some(),
                    ..Cell::default()
                };
                let compiled = store::compile(exclusions, &service.id, &c.id());
                let opts = DiffOptions {
                    secrets,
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
                cell.state = CellState::of(
                    cell.left_exists,
                    cell.right_exists,
                    cell.error.is_some(),
                    &cell.summary,
                );
                cell.complete = cell.state.complete();
                cell
            }),
            (Err(e), _) | (_, Err(e)) => {
                let mut cell = Cell {
                    error: Some(format!("{e:#}")),
                    ..Cell::default()
                };
                cell.state = CellState::Error;
                cell
            }
        };
        row.insert(c.id(), cell);
    }
    let mut branches = Vec::new();
    for env in &cfg.environments {
        if let Some(path) = cfg.resolve(service, env, FileKind::Application) {
            let branch = match env.ref_for(service) {
                Some(r) if !r.is_empty() => Some(r),
                Some(_) => None,
                None => git::fast(&path).branch,
            };
            if let Some(branch) = branch {
                branches.push((env.id.clone(), branch));
            }
        }
    }
    (row, branches)
}

pub fn overview(
    cfg: &CompareConfig,
    cache: &Cache,
    exclusions: &[store::Exclusion],
) -> Result<Overview> {
    let secrets = Secrets::new(cfg)?.always_mask();
    let sig = serde_json::to_string(exclusions).unwrap_or_default();
    let services: Vec<_> = cfg.services.iter().filter(|s| s.enabled).collect();
    // Services are independent: read and compare them on a few threads at once.
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 8);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let rows: std::sync::Mutex<Vec<Option<ServiceRow>>> =
        std::sync::Mutex::new((0..services.len()).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..workers.min(services.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(service) = services.get(i) else {
                        break;
                    };
                    let row = service_row(cfg, cache, exclusions, &sig, &secrets, service);
                    rows.lock().unwrap()[i] = Some(row);
                }
            });
        }
    });
    let mut cells = BTreeMap::new();
    let mut branch_map: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    for (service, row) in services.iter().zip(rows.into_inner().unwrap()) {
        let (row, branches) = row.unwrap_or_default();
        cells.insert(service.id.clone(), row);
        for (env, branch) in branches {
            branch_map
                .entry(env)
                .or_default()
                .entry(branch)
                .or_default()
                .push(service.id.clone());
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
        cells,
        branches,
        ..index(cfg)
    })
}

struct Resolved<'a> {
    service: &'a super::Service,
    left_env: &'a super::Environment,
    right_env: &'a super::Environment,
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
        service: s,
        left_env: l,
        right_env: r,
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
    let load = |env: &super::Environment, p: &Option<PathBuf>| match p {
        Some(p) => cache.load_side(r.service, env, p),
        None => Ok((None, None)),
    };
    let (lf, lref) = load(r.left_env, &r.left)?;
    let (rf, rref) = load(r.right_env, &r.right)?;
    let compiled = store::compile(exclusions, service, comparison);
    let opts = DiffOptions {
        secrets: &secrets,
        exclusions: &compiled,
    };
    let (rows, summary) = diff(lf.as_deref(), rf.as_deref(), &opts);
    let view = |env: &str,
                path: &Option<PathBuf>,
                file: &Option<std::sync::Arc<super::ConfigFile>>,
                reference: Option<super::RefInfo>| FileView {
        env: env.into(),
        path: path.clone(),
        exists: file.is_some(),
        format: file.as_ref().map(|f| f.format),
        errors: file.as_ref().map(|f| f.errors.clone()).unwrap_or_default(),
        lines: file
            .as_ref()
            .map(|f| masked_lines(f, &secrets))
            .unwrap_or_default(),
        git: match &reference {
            Some(info) => git::GitInfo {
                root: path
                    .as_deref()
                    .and_then(git::find_repo)
                    .map(|(root, _)| root),
                branch: Some(info.name.clone()),
                commit: Some(info.commit.clone()).filter(|c| !c.is_empty()),
                ..git::GitInfo::default()
            },
            None => path.as_deref().map(git::fast).unwrap_or_default(),
        },
        hash: file
            .as_ref()
            .map(|f| store::content_hash(&f.text))
            .unwrap_or_default(),
        secret_lines: file
            .as_ref()
            .map(|f| {
                masked_lines(f, &secrets)
                    .iter()
                    .zip(&f.lines)
                    .enumerate()
                    .filter(|(_, (m, raw))| m != raw)
                    .map(|(i, (_, raw))| (i, store::content_hash(raw)))
                    .collect()
            })
            .unwrap_or_default(),
        reference,
    };
    let left = view(&r.comparison.left, &r.left, &lf, lref);
    let right = view(&r.comparison.right, &r.right, &rf, rref);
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
    let (from_path, to_path, from, to, from_env, to_env) = match request.to.as_str() {
        "right" => (
            &r.left,
            &r.right,
            &r.comparison.left,
            &r.comparison.right,
            r.left_env,
            r.right_env,
        ),
        "left" => (
            &r.right,
            &r.left,
            &r.comparison.right,
            &r.comparison.left,
            r.right_env,
            r.left_env,
        ),
        _ => bail!("Yön 'right' veya 'left' olmalı"),
    };
    if to_env.ref_for(r.service).is_some() {
        bail!("{to} bir git ref'inden okunuyor (salt okunur); buraya yazılamaz");
    }
    let from_path = from_path.as_ref().context("Kaynak dosya yolu yok")?;
    let to_path = to_path.as_ref().context("Hedef dosya yolu yok")?;
    let source = cache
        .load_side(r.service, from_env, from_path)?
        .0
        .context("Kaynak dosya bulunamadı")?;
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

/// Whether one side of a comparison is read from a git ref (and so is read-only).
pub fn side_is_ref(
    cfg: &CompareConfig,
    service: &str,
    comparison: &str,
    side: &str,
) -> Result<bool> {
    let r = resolve(cfg, service, comparison)?;
    let env = if side == "left" {
        r.left_env
    } else {
        r.right_env
    };
    Ok(env.ref_for(r.service).is_some())
}

/// One line of an edited file: new text, or a line of an original file by number.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum LineItem {
    Text { t: String },
    Orig { s: String, i: usize },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveLinesRequest {
    pub service: String,
    pub comparison: String,
    /// New content per side; a side that is absent is not touched.
    pub left: Option<Vec<LineItem>>,
    pub right: Option<Vec<LineItem>>,
    /// Hashes the screen was drawn from (both sides).
    pub left_hash: String,
    pub right_hash: String,
}

/// Writes the line editor's result. Lines that were not edited are taken from the
/// files themselves, so masked values never travel through the screen.
pub fn save_lines(
    cfg: &CompareConfig,
    cache: &Cache,
    store: &store::Store,
    request: &SaveLinesRequest,
) -> Result<Vec<store::HistoryEntry>> {
    let r = resolve(cfg, &request.service, &request.comparison)?;
    let load = |env: &super::Environment, p: &Option<PathBuf>| match p {
        Some(p) => cache.load_side(r.service, env, p).map(|x| x.0),
        None => Ok(None),
    };
    let lf = load(r.left_env, &r.left)?;
    let rf = load(r.right_env, &r.right)?;
    let hash = |f: &Option<std::sync::Arc<super::ConfigFile>>| {
        f.as_ref()
            .map(|f| store::content_hash(&f.text))
            .unwrap_or_default()
    };
    if hash(&lf) != request.left_hash || hash(&rf) != request.right_hash {
        bail!("Dosyalar ekran açıldıktan sonra değişti; karşılaştırmayı yenileyin");
    }
    let mut entries = Vec::new();
    for (side, items, file, path, env, from, to) in [
        (
            "left",
            &request.left,
            &lf,
            &r.left,
            r.left_env,
            &r.comparison.right,
            &r.comparison.left,
        ),
        (
            "right",
            &request.right,
            &rf,
            &r.right,
            r.right_env,
            &r.comparison.left,
            &r.comparison.right,
        ),
    ] {
        let Some(items) = items else { continue };
        if env.ref_for(r.service).is_some() {
            bail!("{to} bir git ref'inden okunuyor (salt okunur); buraya yazılamaz");
        }
        let path = path.as_ref().context("Dosya yolu tanımlı değil")?;
        let origin = |s: &str| match s {
            "left" => lf.as_ref(),
            _ => rf.as_ref(),
        };
        let mut lines = Vec::with_capacity(items.len());
        for item in items {
            match item {
                LineItem::Text { t } => {
                    if t.contains(['\n', '\r']) {
                        bail!("Satır birden fazla satır içeremez");
                    }
                    lines.push(t.clone());
                }
                LineItem::Orig { s, i } => {
                    let line = origin(s)
                        .and_then(|f| f.lines.get(*i))
                        .context("Kaynak satır bulunamadı")?;
                    lines.push(line.clone());
                }
            }
        }
        let (eol, trailing) = file.as_ref().map_or(("\n", true), |f| {
            (if f.crlf { "\r\n" } else { "\n" }, f.trailing_newline)
        });
        let mut text = lines.join(eol);
        if trailing && !lines.is_empty() {
            text.push_str(eol);
        }
        let parsed = super::ConfigFile::parse(Format::of(path), &text);
        if !parsed.errors.is_empty() && file.as_ref().is_none_or(|f| f.errors.is_empty()) {
            bail!(
                "Kaydedilecek dosya geçerli değil: {}",
                parsed.errors.join("; ")
            );
        }
        cache.forget(path);
        entries.push(store.write(
            true,
            path,
            &text,
            &request.service,
            &request.comparison,
            from,
            to,
            Vec::new(),
        )?);
        let _ = side;
    }
    if entries.is_empty() {
        bail!("Kaydedilecek değişiklik yok");
    }
    Ok(entries)
}

/// One conflicted file for the screen / CLI: blocks with a few lines of context, secrets masked.
#[derive(Debug, Serialize)]
pub struct ConflictView {
    pub file: String,
    pub blocks: usize,
    pub segments: Vec<git::Segment>,
}

fn mask_line(line: &str, secrets: &Secrets) -> String {
    let Some(at) = line.find([':', '=']) else {
        return line.to_string();
    };
    let (key, value) = (
        line[..at].trim().trim_start_matches("- "),
        line[at + 1..].trim(),
    );
    if value.is_empty() || !secrets.is_secret(key, value) {
        return line.to_string();
    }
    format!("{} {}", &line[..=at], super::MASK)
}

pub fn conflict_view(
    cfg: &CompareConfig,
    file: &str,
    text: &str,
    context: usize,
) -> Result<ConflictView> {
    let secrets = Secrets::new(cfg)?;
    let mask = |lines: Vec<String>| -> Vec<String> {
        lines.into_iter().map(|l| mask_line(&l, &secrets)).collect()
    };
    let parsed = git::parse_conflicts(text)?;
    let last = parsed.len().saturating_sub(1);
    let mut segments = Vec::new();
    let mut blocks = 0;
    for (i, segment) in parsed.into_iter().enumerate() {
        segments.push(match segment {
            git::Segment::Text { lines } => {
                // Only the lines next to a conflict are interesting.
                let keep_head = if i == 0 { 0 } else { context };
                let keep_tail = if i == last { 0 } else { context };
                let n = lines.len();
                if n > keep_head + keep_tail {
                    let skipped = n - keep_head - keep_tail;
                    let mut out: Vec<String> = lines[..keep_head].to_vec();
                    out.push(format!("⋯ {skipped} satır"));
                    out.extend_from_slice(&lines[n - keep_tail..]);
                    git::Segment::Text { lines: mask(out) }
                } else {
                    git::Segment::Text { lines: mask(lines) }
                }
            }
            git::Segment::Conflict { ours, theirs, base } => {
                blocks += 1;
                git::Segment::Conflict {
                    ours: mask(ours),
                    theirs: mask(theirs),
                    base: mask(base),
                }
            }
        });
    }
    Ok(ConflictView {
        file: file.to_string(),
        blocks,
        segments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::{Environment, RepoKind, Service};
    use std::process::Command;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    fn env(id: &str, git_ref: &str) -> Environment {
        Environment {
            id: id.into(),
            label: String::new(),
            color: String::new(),
            kind: RepoKind::Code,
            live: !git_ref.is_empty(),
            git_ref: git_ref.into(),
            application: "{root}/application.yml".into(),
            values: String::new(),
        }
    }

    #[test]
    fn live_side_reads_the_ref_not_the_working_tree_and_cells_are_cached() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("application.yml"), "a: 1\nb: 2\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "live"]);
        git(root, &["tag", "v1"]);
        // The checkout moved on: the working tree differs from the live tag.
        std::fs::write(root.join("application.yml"), "a: 1\nb: 3\nc: 4\n").unwrap();

        let mut cfg = CompareConfig::default();
        cfg.roots.insert("root".into(), root.to_path_buf());
        cfg.environments = vec![env("dev", ""), env("prod", "v1")];
        cfg.comparisons = vec![Comparison {
            left: "dev".into(),
            right: "prod".into(),
            file: FileKind::Application,
        }];
        cfg.services = vec![Service {
            id: "svc".into(),
            label: String::new(),
            vars: BTreeMap::new(),
            enabled: true,
            repository: String::new(),
            paths: BTreeMap::new(),
        }];
        cfg.validate().unwrap();
        let cache = Cache::default();
        let o = overview(&cfg, &cache, &[]).unwrap();
        let cell = &o.cells["svc"]["dev-prod"];
        assert_eq!(
            (
                cell.summary.changed,
                cell.summary.added,
                cell.summary.removed
            ),
            (1, 0, 1)
        );
        assert_eq!(
            o.branches
                .iter()
                .find(|b| b.env == "prod")
                .unwrap()
                .branches[0]
                .branch,
            "v1"
        );

        let view = diff_view(&cfg, &cache, &[], "svc", "dev-prod").unwrap();
        assert_eq!(view.right.reference.as_ref().unwrap().name, "v1");
        let request = ApplyRequest {
            service: "svc".into(),
            comparison: "dev-prod".into(),
            to: "right".into(),
            keys: vec!["b".into()],
            overrides: BTreeMap::new(),
            allow_delete: false,
        };
        let err = preview(&cfg, &cache, &request).unwrap_err().to_string();
        assert!(err.contains("salt okunur"), "{err}");
        // Copying from the live side into the working tree is allowed.
        let back = ApplyRequest {
            to: "left".into(),
            ..request
        };
        assert!(preview(&cfg, &cache, &back).is_ok());
    }

    #[test]
    fn saves_lines_from_originals_and_refuses_read_only_or_stale() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("application.yml"), "a: 1\npassword: s3cret\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "x"]);
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("application.yml"), "a: 2\n").unwrap();
        let mut cfg = CompareConfig::default();
        cfg.roots.insert("root".into(), root.to_path_buf());
        cfg.roots.insert("other".into(), other.path().to_path_buf());
        let mut dev = env("dev", "");
        dev.application = "{other}/application.yml".into();
        cfg.environments = vec![dev, env("prod", "")];
        cfg.comparisons = vec![Comparison {
            left: "dev".into(),
            right: "prod".into(),
            file: FileKind::Application,
        }];
        cfg.services = vec![Service {
            id: "svc".into(),
            label: String::new(),
            vars: BTreeMap::new(),
            enabled: true,
            repository: String::new(),
            paths: BTreeMap::new(),
        }];
        let cache = Cache::default();
        let st = store::Store::new(root.join("state").as_path());
        let v = diff_view(&cfg, &cache, &[], "svc", "dev-prod").unwrap();
        assert_eq!(
            v.right.secret_lines.keys().copied().collect::<Vec<_>>(),
            vec![1]
        );
        let req = |left: Vec<LineItem>, lh: &str| SaveLinesRequest {
            service: "svc".into(),
            comparison: "dev-prod".into(),
            left: Some(left),
            right: None,
            left_hash: lh.into(),
            right_hash: v.right.hash.clone(),
        };
        // Copy the masked right line into the left file without the secret ever being sent.
        let items = vec![
            LineItem::Orig {
                s: "left".into(),
                i: 0,
            },
            LineItem::Orig {
                s: "right".into(),
                i: 1,
            },
            LineItem::Text { t: "z: 9".into() },
        ];
        save_lines(&cfg, &cache, &st, &req(items, &v.left.hash)).unwrap();
        let text = std::fs::read_to_string(other.path().join("application.yml")).unwrap();
        assert_eq!(text, "a: 2\npassword: s3cret\nz: 9\n");
        // The file changed since the screen was drawn.
        let stale = save_lines(&cfg, &cache, &st, &req(vec![], &v.left.hash))
            .unwrap_err()
            .to_string();
        assert!(stale.contains("değişti"), "{stale}");
    }
}
