//! Confluence yerel aynası: sayfa ağacını markdown olarak indirir, yerelde arar ve
//! sürüm kontrolüyle geri gönderir. Dönüşüm kuralları için bkz. `mirror_md`.

use crate::mirror_md::{
    classify_block, decode_entities, decorate_table, md_to_xhtml_blocks, raw_marker,
    split_top_level, tpl_marker, Block, MdItem,
};
use crate::tools::confluence::ConfluenceClient;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

pub const MARKER: &str = ".radar-mirror";
pub const MIRROR_ENV: &str = "RADAR_MIRROR_DIR";
const MARKER_SCHEMA: u32 = 2;
const RENDER_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Marker {
    schema: u32,
    #[serde(default)]
    sources: Vec<Source>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Source {
    root_page_id: String,
    root_title: String,
    dir_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ancestor {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageMeta {
    pub id: String,
    pub title: String,
    pub space: String,
    pub version: u64,
    pub parent_id: Option<String>,
    pub ancestors: Vec<Ancestor>,
    pub pulled_at: u64,
    #[serde(rename = "contentHash")]
    pub content_hash: String,
    #[serde(rename = "baselineHash")]
    pub baseline_hash: String,
    #[serde(rename = "renderVersion")]
    pub render_version: u32,
    pub raw_blocks: usize,
}

fn sha_hex(data: &str) -> String {
    let digest = Sha256::digest(data.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ───────────────────────── Yol ve ad çözümleme ─────────────────────────

/// `--mirror`, yoksa `RADAR_MIRROR_DIR`. Bilinçli olarak varsayılan yol yoktur.
pub fn resolve_dir(cwd: &Path, flag: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = flag {
        return Ok(cwd.join(path));
    }
    if let Some(value) = std::env::var_os(MIRROR_ENV).filter(|v| !v.is_empty()) {
        return Ok(cwd.join(PathBuf::from(value)));
    }
    bail!(
        "Ayna klasörü belirlenemedi. Varsayılan yol bilinçli olarak yok.\n  --mirror <klasör> verin veya {MIRROR_ENV} ortam değişkenini ayarlayın."
    )
}

pub fn slugify(title: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for c in title.chars() {
        let mapped: Option<char> = match c {
            'ç' | 'Ç' => Some('c'),
            'ğ' | 'Ğ' => Some('g'),
            'ı' | 'İ' | 'I' => Some('i'),
            'ö' | 'Ö' => Some('o'),
            'ş' | 'Ş' => Some('s'),
            'ü' | 'Ü' => Some('u'),
            c if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
            _ => None,
        };
        match mapped {
            Some(m) => {
                out.push(m);
                last_dash = false;
            }
            None => {
                if !last_dash {
                    out.push('-');
                    last_dash = true;
                }
            }
        }
    }
    let trimmed = out.trim_matches('-');
    trimmed
        .chars()
        .take(60)
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

fn read_marker(dir: &Path) -> Option<Marker> {
    serde_json::from_str(&fs::read_to_string(dir.join(MARKER)).ok()?).ok()
}

fn write_marker(dir: &Path, marker: &Marker) -> Result<()> {
    fs::write(
        dir.join(MARKER),
        serde_json::to_string_pretty(marker)? + "\n",
    )?;
    Ok(())
}

pub fn ensure_mirror(dir: &Path) -> Result<()> {
    ensure_dir(dir, false).map(|_| ())
}

const LEGACY_MARKER: &str = ".tkdoc-mirror";

fn ensure_dir(dir: &Path, init: bool) -> Result<Marker> {
    if let Some(marker) = read_marker(dir) {
        return Ok(marker);
    }
    if dir.join(LEGACY_MARKER).exists() {
        bail!(
            "{} eski biçimde bir ayna ({LEGACY_MARKER}). Önce taşıyın: `radar confluence migrate --mirror {}` (önizleme), sonra `--apply`.",
            dir.display(),
            dir.display()
        );
    }
    if !init {
        bail!(
            "{} bir radar aynası değil ({MARKER} yok). Önce `radar confluence pull` çalıştırın.",
            dir.display()
        );
    }
    if dir.exists() && fs::read_dir(dir)?.next().is_some() {
        bail!(
            "{} boş değil ve bir radar aynası değil; yanlışlıkla ezmemek için durdum.",
            dir.display()
        );
    }
    fs::create_dir_all(dir)?;
    let marker = Marker {
        schema: MARKER_SCHEMA,
        sources: Vec::new(),
    };
    write_marker(dir, &marker)?;
    Ok(marker)
}

// ───────────────────────── Sayfa klasörü yazma/okuma ─────────────────────────

fn yaml_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn preview_of(src: &str) -> String {
    let label = {
        let name_end = src[1..]
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .map(|i| i + 1)
            .unwrap_or(src.len());
        let tag = src.get(1..name_end).unwrap_or("?").to_string();
        match src.find("ac:name=\"") {
            Some(p) if tag.starts_with("ac:") => {
                let rest = &src[p + 9..];
                let n = rest.find('"').unwrap_or(0);
                format!("{tag} {}", &rest[..n])
            }
            _ => tag,
        }
    };
    let mut text = String::new();
    let mut in_tag = false;
    for c in src.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text: String = decode_entities(&text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("--", "-")
        .replace('|', "/")
        .chars()
        .take(60)
        .collect();
    if text.is_empty() {
        label
    } else {
        format!("{label} | {text}")
    }
}

fn render_page(page: &Value) -> Result<(String, BTreeMap<String, String>)> {
    let storage = page["body"]["storage"]["value"].as_str().unwrap_or("");
    let parts = split_top_level(storage).unwrap_or_else(|_| vec![(storage.to_string(), false)]);
    let mut blocks = Vec::new();
    let mut raws = BTreeMap::new();
    for (src, is_el) in parts {
        match classify_block(&src, is_el) {
            Block::Md(md) => blocks.push(md),
            Block::Tpl(md, template) => {
                let id = format!("T{}", raws.len() + 1);
                blocks.push(format!("{}\n{md}", tpl_marker(&id)));
                raws.insert(id, template);
            }
            Block::Raw(raw) => {
                let id = format!("R{}", raws.len() + 1);
                blocks.push(raw_marker(&id, &preview_of(&raw)));
                raws.insert(id, raw);
            }
        }
    }
    let id = page["id"].as_str().unwrap_or("");
    let title = page["title"].as_str().unwrap_or("");
    let version = page["version"]["number"].as_u64().unwrap_or(0);
    let space = page["space"]["key"].as_str().unwrap_or("");
    let mut md = format!(
        "---\nid: {id}\ntitle: {}\nversion: {version}\nspace: {space}\n---\n\n",
        yaml_quote(title)
    );
    md.push_str(&blocks.join("\n\n"));
    md.push('\n');
    Ok((md, raws))
}

fn outline_of(md: &str) -> String {
    let mut out = String::from("# Anahat\n\n");
    let mut in_fence = false;
    for line in md.lines() {
        if line.starts_with("```") {
            in_fence = !in_fence;
        }
        if !in_fence && line.starts_with('#') {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn write_page_dir(page_dir: &Path, page: &Value) -> Result<PageMeta> {
    let storage = page["body"]["storage"]["value"]
        .as_str()
        .ok_or_else(|| anyhow!("Sayfa gövdesi (storage) gelmedi"))?;
    let (md, raws) = render_page(page)?;
    fs::create_dir_all(page_dir)?;
    fs::write(page_dir.join("page.md"), &md)?;
    fs::write(page_dir.join("raw.xhtml"), storage)?;
    fs::write(
        page_dir.join("raw-blocks.json"),
        serde_json::to_string_pretty(&raws)? + "\n",
    )?;
    fs::write(page_dir.join("outline.md"), outline_of(&md))?;
    let ancestors: Vec<Ancestor> = page["ancestors"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|a| Ancestor {
                    id: a["id"].as_str().unwrap_or("").to_string(),
                    title: a["title"].as_str().unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    let meta = PageMeta {
        id: page["id"].as_str().unwrap_or("").to_string(),
        title: page["title"].as_str().unwrap_or("").to_string(),
        space: page["space"]["key"].as_str().unwrap_or("").to_string(),
        version: page["version"]["number"].as_u64().unwrap_or(0),
        parent_id: ancestors.last().map(|a| a.id.clone()),
        ancestors,
        pulled_at: now_secs(),
        content_hash: sha_hex(&md),
        baseline_hash: sha_hex(storage),
        render_version: RENDER_VERSION,
        raw_blocks: raws.len(),
    };
    fs::write(
        page_dir.join("meta.json"),
        serde_json::to_string_pretty(&meta)? + "\n",
    )?;
    Ok(meta)
}

fn read_meta(page_dir: &Path) -> Option<PageMeta> {
    serde_json::from_str(&fs::read_to_string(page_dir.join("meta.json")).ok()?).ok()
}

fn is_dirty(page_dir: &Path, meta: &PageMeta) -> bool {
    match fs::read_to_string(page_dir.join("page.md")) {
        Ok(md) => sha_hex(&md) != meta.content_hash,
        Err(_) => false,
    }
}

/// Aynadaki tüm sayfa klasörleri: (göreli yol, meta).
pub fn scan_pages(dir: &Path) -> Vec<(String, PageMeta)> {
    fn walk(base: &Path, current: &Path, out: &mut Vec<(String, PageMeta)>) {
        let Ok(entries) = fs::read_dir(current) else {
            return;
        };
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for path in dirs {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('_') || name.starts_with('.') {
                continue;
            }
            if let Some(meta) = read_meta(&path) {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, meta));
            }
            walk(base, &path, out);
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out
}

fn write_index(dir: &Path) -> Result<usize> {
    let pages = scan_pages(dir);
    let list: Vec<Value> = pages
        .iter()
        .map(|(rel, m)| {
            json!({
                "id": m.id, "title": m.title, "path": rel, "version": m.version,
                "space": m.space, "parent_id": m.parent_id
            })
        })
        .collect();
    fs::write(
        dir.join("_index.json"),
        serde_json::to_string_pretty(&json!({ "schema": 1, "pages": list }))? + "\n",
    )?;
    let mut md = String::from("# Ayna dizini\n\n");
    for (rel, m) in &pages {
        let depth = rel.matches('/').count();
        md.push_str(&format!(
            "{}- [{}]({}/page.md) (id {}, v{})\n",
            "  ".repeat(depth),
            m.title,
            rel,
            m.id,
            m.version
        ));
    }
    fs::write(dir.join("_index.md"), md)?;
    Ok(pages.len())
}

// ───────────────────────── eski ayna taşıma ─────────────────────────

fn legacy_dirs(dir: &Path) -> Vec<PathBuf> {
    fn walk(cur: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = fs::read_dir(cur) else { return };
        let mut dirs: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for p in dirs {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('_') || name.starts_with('.') {
                continue;
            }
            if p.join("meta.json").exists() && read_meta(&p).is_none() {
                out.push(p.clone());
            }
            walk(&p, out);
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out
}

fn json_id(v: &Value) -> String {
    v.as_str()
        .map(str::to_string)
        .or_else(|| v.as_u64().map(|n| n.to_string()))
        .unwrap_or_default()
}

/// Eski biçimdeki aynayı taşır. Ağ gerekmez: sayfalar yerel `raw.xhtml` baseline'ından yeniden üretilir.
/// Eski `page.md` `page.legacy.md` olarak, eski meta `meta.legacy.json` olarak yedeklenir.
pub fn migrate(dir: &Path, apply: bool) -> Result<Value> {
    if read_marker(dir).is_some() {
        bail!("{} zaten radar aynası; taşımaya gerek yok", dir.display());
    }
    let legacy_path = dir.join(LEGACY_MARKER);
    let legacy: Value = serde_json::from_str(
        &fs::read_to_string(&legacy_path)
            .with_context(|| format!("{} bulunamadı", legacy_path.display()))?,
    )
    .context("eski işaretçi okunamadı")?;
    let mut sources: Vec<Source> = Vec::new();
    let rows: Vec<Value> = match legacy["sources"].as_array() {
        Some(list) => list.clone(),
        None if !legacy["rootPageId"].is_null() => vec![legacy.clone()],
        None => Vec::new(),
    };
    for r in rows {
        let title = r["rootTitle"].as_str().unwrap_or("").to_string();
        sources.push(Source {
            root_page_id: json_id(&r["rootPageId"]),
            dir_name: r["dirName"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| slug_or_id(&title, &json_id(&r["rootPageId"]))),
            root_title: title,
        });
    }
    let dirs = legacy_dirs(dir);
    let mut pages = Vec::new();
    for page_dir in &dirs {
        let rel = page_dir
            .strip_prefix(dir)
            .unwrap_or(page_dir)
            .to_string_lossy()
            .replace('\\', "/");
        let meta: Value = serde_json::from_str(&fs::read_to_string(page_dir.join("meta.json"))?)?;
        let Ok(storage) = fs::read_to_string(page_dir.join("raw.xhtml")) else {
            pages.push(json!({"path": rel, "status": "atlandı", "reason": "raw.xhtml yok"}));
            continue;
        };
        if apply {
            let page = json!({
                "id": json_id(&meta["id"]), "title": meta["title"],
                "space": {"key": meta["space"]}, "version": {"number": meta["version"]},
                "ancestors": meta["ancestors"].as_array().map(|a| a.iter().map(|x| json!({"id": json_id(&x["id"]), "title": x["title"]})).collect::<Vec<_>>()).unwrap_or_default(),
                "body": {"storage": {"value": storage}}
            });
            if page_dir.join("page.md").exists() {
                fs::copy(page_dir.join("page.md"), page_dir.join("page.legacy.md"))?;
            }
            fs::copy(
                page_dir.join("meta.json"),
                page_dir.join("meta.legacy.json"),
            )?;
            write_page_dir(page_dir, &page)?;
        }
        pages.push(json!({"path": rel, "id": json_id(&meta["id"]), "status": if apply { "taşındı" } else { "taşınacak" }}));
    }
    if apply {
        write_marker(
            dir,
            &Marker {
                schema: MARKER_SCHEMA,
                sources,
            },
        )?;
        write_index(dir)?;
    }
    Ok(json!({
        "applied": apply, "pages": pages,
        "note": "Eski page.md dosyaları page.legacy.md olarak yedeklendi; yerel düzenleme varsa yeni page.md'ye elle taşıyın. Eski işaretçi (.tkdoc-mirror) silinmedi."
    }))
}

// ───────────────────────── pull ─────────────────────────

pub struct PullOptions {
    pub children: bool,
    pub depth: u32,
    pub overwrite_dirty: bool,
}

struct Row {
    page: Value,
    path: PathBuf,
}

pub async fn pull(
    client: &ConfluenceClient<'_>,
    dir: &Path,
    root_id: &str,
    opts: &PullOptions,
) -> Result<Value> {
    let mut marker = ensure_dir(dir, true)?;
    let existing: HashMap<String, String> = scan_pages(dir)
        .into_iter()
        .map(|(rel, m)| (m.id, rel))
        .collect();

    let root = client.fetch_page_full(root_id).await?;
    let root_id = root["id"].as_str().unwrap_or(root_id).to_string();
    let root_title = root["title"].as_str().unwrap_or("").to_string();
    let ancestors: Vec<Ancestor> = root["ancestors"]
        .as_array()
        .map(|l| {
            l.iter()
                .map(|a| Ancestor {
                    id: a["id"].as_str().unwrap_or("").to_string(),
                    title: a["title"].as_str().unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default();

    // Kök sayfanın klasörü: mevcutsa aynı yer, bir kaynağın altındaysa altında, değilse yeni kaynak.
    let root_path: PathBuf = if let Some(rel) = existing.get(&root_id) {
        PathBuf::from(rel)
    } else if let Some((at, owner)) = ancestors.iter().enumerate().find_map(|(i, a)| {
        marker
            .sources
            .iter()
            .find(|s| s.root_page_id == a.id)
            .map(|s| (i, s.clone()))
    }) {
        let mut p = PathBuf::from(&owner.dir_name);
        for a in &ancestors[at + 1..] {
            match existing.get(&a.id) {
                Some(rel) => p = PathBuf::from(rel),
                None => p.push(slug_or_id(&a.title, &a.id)),
            }
        }
        p.push(slug_or_id(&root_title, &root_id));
        p
    } else {
        let taken: BTreeSet<String> = marker.sources.iter().map(|s| s.dir_name.clone()).collect();
        let mut name = slug_or_id(&root_title, &root_id);
        if taken.contains(&name) {
            name = format!("{name}-{root_id}");
        }
        marker.sources.push(Source {
            root_page_id: root_id.clone(),
            root_title: root_title.clone(),
            dir_name: name.clone(),
        });
        write_marker(dir, &marker)?;
        PathBuf::from(name)
    };

    let mut current: HashMap<String, PathBuf> = existing
        .iter()
        .map(|(id, rel)| (id.clone(), PathBuf::from(rel)))
        .collect();
    let mut visited: BTreeSet<String> = BTreeSet::from([root_id.clone()]);
    let mut moved: Vec<Value> = Vec::new();
    let root_rel = root_path.clone();
    let mut rows = vec![Row {
        page: root,
        path: root_path,
    }];
    let mut failed: Vec<Value> = Vec::new();
    if opts.children {
        let mut frontier = vec![(root_id.clone(), rows[0].path.clone(), 1u32)];
        while let Some((parent_id, parent_path, level)) = frontier.pop() {
            if level > opts.depth {
                continue;
            }
            match client.all_child_pages(&parent_id).await {
                Ok(children) => {
                    let mut used: BTreeSet<String> = BTreeSet::new();
                    for child in children {
                        let cid = child["id"].as_str().unwrap_or("").to_string();
                        let slug = slug_or_id(child["title"].as_str().unwrap_or(""), &cid);
                        let suffixed = format!("{slug}-{cid}");
                        let here: Option<PathBuf> = current.get(&cid).cloned();
                        // Aynı üst altında ve aynı başlıkla duruyorsa yerinde kalır (çakışma son ekini korur).
                        let keep = here.as_ref().filter(|rel| {
                            rel.parent() == Some(parent_path.as_path())
                                && rel
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .is_some_and(|n| n == slug || n == suffixed)
                        });
                        let path = match keep {
                            Some(rel) => {
                                used.insert(rel.file_name().unwrap().to_string_lossy().into_owned());
                                rel.clone()
                            }
                            None => {
                                let mut name = slug.clone();
                                if used.contains(&name) || occupied_by_other(dir, &parent_path.join(&name), &cid) {
                                    name = suffixed.clone();
                                }
                                used.insert(name.clone());
                                let target = parent_path.join(&name);
                                match here.clone() {
                                    Some(from) => match move_page_dir(dir, &from, &target, &mut current) {
                                        Ok(()) => {
                                            moved.push(json!({
                                                "id": cid,
                                                "title": child["title"],
                                                "from": rel_str(&from),
                                                "to": rel_str(&target),
                                            }));
                                            target
                                        }
                                        Err(err) => {
                                            failed.push(json!({
                                                "id": cid,
                                                "reason": format!("klasör taşınamadı ({} -> {}): {err:#}", rel_str(&from), rel_str(&target)),
                                            }));
                                            from
                                        }
                                    },
                                    None => target,
                                }
                            }
                        };
                        visited.insert(cid.clone());
                        frontier.push((cid, path.clone(), level + 1));
                        rows.push(Row { page: child, path });
                    }
                }
                Err(err) => failed.push(json!({ "id": parent_id, "reason": format!("alt sayfalar alınamadı: {err:#}") })),
            }
        }
    }

    let mut pulled = Vec::new();
    let mut skipped = Vec::new();
    for row in rows {
        let page_dir = dir.join(&row.path);
        let id = row.page["id"].as_str().unwrap_or("").to_string();
        let title = row.page["title"].as_str().unwrap_or("").to_string();
        if let Some(meta) = read_meta(&page_dir) {
            if !opts.overwrite_dirty && is_dirty(&page_dir, &meta) {
                skipped.push(json!({ "id": id, "title": title, "reason": "yerel değişiklik var" }));
                continue;
            }
        }
        match write_page_dir(&page_dir, &row.page) {
            Ok(meta) => pulled.push(json!({
                "id": id, "title": title, "version": meta.version,
                "path": row.path.to_string_lossy().replace('\\', "/"),
                "raw_blocks": meta.raw_blocks
            })),
            Err(err) => {
                failed.push(json!({ "id": id, "title": title, "reason": format!("{err:#}") }))
            }
        }
    }
    let stale = if opts.children {
        retire_missing(
            client,
            dir,
            &root_id,
            &root_rel,
            &visited,
            &marker,
            &mut failed,
        )
        .await?
    } else {
        Vec::new()
    };
    let total = write_index(dir)?;
    Ok(json!({
        "mirror": dir.display().to_string(),
        "pulled": pulled, "skipped": skipped, "moved": moved, "stale": stale,
        "failed": failed, "index_pages": total
    }))
}

fn rel_str(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Hedef klasör başka bir sayfaya (ya da sayfa olmayan bir klasöre) ait mi?
fn occupied_by_other(dir: &Path, rel: &Path, id: &str) -> bool {
    let abs = dir.join(rel);
    if !abs.exists() {
        return false;
    }
    read_meta(&abs).is_none_or(|m| m.id != id)
}

/// Sayfa klasörünü (alt klasörleriyle) taşır ve `current` içindeki alt yolları günceller.
fn move_page_dir(
    dir: &Path,
    from: &Path,
    to: &Path,
    current: &mut HashMap<String, PathBuf>,
) -> Result<()> {
    if from == to {
        return Ok(());
    }
    let target = dir.join(to);
    if target.exists() {
        bail!("hedef klasör dolu");
    }
    if to.starts_with(from) {
        bail!("klasör kendi altına taşınamaz");
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(dir.join(from), &target)?;
    for rel in current.values_mut() {
        if let Ok(rest) = rel.strip_prefix(from) {
            *rel = to.join(rest);
        }
    }
    Ok(())
}

pub const STALE_DIR: &str = "_stale";
const STALE_NOTE: &str = "stale.json";

fn is_not_found(err: &anyhow::Error) -> bool {
    format!("{err:#}").contains("HTTP 404")
}

/// Kök sayfanın klasörü altında olup bu çekimde görülmeyen sayfaları Confluence'a sorar.
/// Silinmiş ya da çöpe atılmışsa veya aynadaki hiçbir kaynağın altında değilse klasörü
/// `_stale/` altına taşır (silmez). Derinlik sınırı yüzünden görülmeyen ama hâlâ kökün
/// altında olan sayfalar ve başka bir kaynağa taşınmış sayfalar yerinde kalır.
async fn retire_missing(
    client: &ConfluenceClient<'_>,
    dir: &Path,
    root_id: &str,
    root_rel: &Path,
    visited: &BTreeSet<String>,
    marker: &Marker,
    failed: &mut Vec<Value>,
) -> Result<Vec<Value>> {
    let source_roots: BTreeSet<&str> = marker
        .sources
        .iter()
        .map(|s| s.root_page_id.as_str())
        .collect();
    let mut candidates: Vec<(String, PageMeta)> = scan_pages(dir)
        .into_iter()
        .filter(|(rel, m)| {
            !visited.contains(&m.id)
                && Path::new(rel).starts_with(root_rel)
                && Path::new(rel) != root_rel
        })
        .collect();
    // Üstten alta: üst klasör taşınınca altındakiler de onunla gider.
    candidates.sort_by_key(|(rel, _)| rel.matches('/').count());
    let mut retired: Vec<Value> = Vec::new();
    let mut gone: Vec<PathBuf> = Vec::new();
    for (rel, meta) in candidates {
        let rel_path = PathBuf::from(&rel);
        if gone.iter().any(|g| rel_path.starts_with(g)) {
            continue;
        }
        let reason = match client.fetch_page_full(&meta.id).await {
            Ok(page) if page["status"].as_str() == Some("trashed") => "deleted",
            Ok(page) => {
                let ancestors: Vec<&str> = page["ancestors"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a["id"].as_str())
                    .collect();
                if ancestors.contains(&root_id) {
                    continue; // derinlik sınırının ötesinde; hâlâ ağaçta
                }
                if ancestors.iter().any(|a| source_roots.contains(a)) {
                    continue; // başka bir kaynağa taşındı; o kaynağın çekimi yerine koyar
                }
                "moved_out"
            }
            Err(err) if is_not_found(&err) => "deleted",
            Err(err) => {
                failed
                    .push(json!({ "id": meta.id, "reason": format!("durum okunamadı: {err:#}") }));
                continue;
            }
        };
        let dirty = is_dirty(&dir.join(&rel_path), &meta);
        let mut target = Path::new(STALE_DIR).join(&rel_path);
        if dir.join(&target).exists() {
            target = Path::new(STALE_DIR).join(format!("{rel}-{}", now_secs()));
        }
        if let Some(parent) = dir.join(&target).parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(dir.join(&rel_path), dir.join(&target))
            .with_context(|| format!("{rel} _stale altına taşınamadı"))?;
        let note = json!({
            "id": meta.id, "title": meta.title, "from": rel, "reason": reason,
            "dirty": dirty, "retired_at": now_secs()
        });
        fs::write(
            dir.join(&target).join(STALE_NOTE),
            serde_json::to_string_pretty(&note)? + "\n",
        )?;
        gone.push(rel_path);
        retired.push(json!({
            "id": meta.id, "title": meta.title, "from": rel, "to": rel_str(&target),
            "reason": reason, "dirty": dirty
        }));
    }
    Ok(retired)
}

/// `_stale/` altındaki sayfa sayısı (`stale.json` notu olan klasörler).
pub fn stale_count(dir: &Path) -> usize {
    fn walk(path: &Path) -> usize {
        let Ok(entries) = fs::read_dir(path) else {
            return 0;
        };
        entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .map(|p| usize::from(p.join(STALE_NOTE).exists()) + walk(&p))
            .sum()
    }
    walk(&dir.join(STALE_DIR))
}

pub struct SyncOptions {
    pub depth: u32,
    pub overwrite_dirty: bool,
}

/// Aynadaki tüm kaynakları (`.radar-mirror` listesi) sırayla alt ağaçlarıyla çeker.
/// Bir kaynağın hatası diğerlerini durdurmaz; her kaynağın sonucu ayrı raporlanır.
pub async fn sync(client: &ConfluenceClient<'_>, dir: &Path, opts: &SyncOptions) -> Result<Value> {
    let marker = ensure_dir(dir, false)?;
    if marker.sources.is_empty() {
        bail!("Aynada kaynak yok; önce `radar confluence pull <id>` ile bir kök sayfa çekin.");
    }
    let pull_opts = PullOptions {
        children: true,
        depth: opts.depth,
        overwrite_dirty: opts.overwrite_dirty,
    };
    let mut sources = Vec::new();
    let mut totals: BTreeMap<&str, usize> = BTreeMap::new();
    let mut errors = 0usize;
    for source in &marker.sources {
        match pull(client, dir, &source.root_page_id, &pull_opts).await {
            Ok(report) => {
                for key in ["pulled", "skipped", "moved", "stale", "failed"] {
                    *totals.entry(key).or_default() += report[key].as_array().map_or(0, Vec::len);
                }
                sources.push(json!({
                    "root_page_id": source.root_page_id, "title": source.root_title,
                    "dir": source.dir_name, "ok": true, "report": report
                }));
            }
            Err(err) => {
                errors += 1;
                sources.push(json!({
                    "root_page_id": source.root_page_id, "title": source.root_title,
                    "dir": source.dir_name, "ok": false, "error": format!("{err:#}")
                }));
            }
        }
    }
    let total = write_index(dir)?;
    Ok(json!({
        "mirror": dir.display().to_string(),
        "sources": sources,
        "totals": totals,
        "source_errors": errors,
        "index_pages": total
    }))
}

fn slug_or_id(title: &str, id: &str) -> String {
    let s = slugify(title);
    if s.is_empty() {
        format!("sayfa-{id}")
    } else {
        s
    }
}

// ───────────────────────── status / find ─────────────────────────

pub async fn status(client: Option<&ConfluenceClient<'_>>, dir: &Path) -> Result<Value> {
    ensure_dir(dir, false)?;
    let mut rows = Vec::new();
    for (rel, meta) in scan_pages(dir) {
        let dirty = is_dirty(&dir.join(&rel), &meta);
        let mut row = json!({
            "id": meta.id, "title": meta.title, "path": rel,
            "version": meta.version, "dirty": dirty,
            "space": meta.space, "parent_id": meta.parent_id,
            "ancestors": meta.ancestors
        });
        if let Some(client) = client {
            match client.page_version(&meta.id).await {
                Ok(remote) => {
                    row["remote_version"] = json!(remote);
                    row["remote_ahead"] = json!(remote > meta.version);
                }
                Err(err) => row["remote_error"] = json!(format!("{err:#}")),
            }
        }
        rows.push(row);
    }
    let dirty = rows.iter().filter(|r| r["dirty"] == true).count();
    let ahead = rows.iter().filter(|r| r["remote_ahead"] == true).count();
    Ok(json!({
        "total": rows.len(), "dirty": dirty, "remote_ahead": ahead,
        "stale": stale_count(dir), "pages": rows
    }))
}

pub fn find(dir: &Path, term: &str, limit: usize) -> Result<Value> {
    ensure_dir(dir, false)?;
    let needle = term.to_lowercase();
    let mut hits = Vec::new();
    'outer: for (rel, meta) in scan_pages(dir) {
        let Ok(md) = fs::read_to_string(dir.join(&rel).join("page.md")) else {
            continue;
        };
        for (n, line) in md.lines().enumerate() {
            if line.to_lowercase().contains(&needle) {
                hits.push(json!({
                    "id": meta.id, "title": meta.title,
                    "file": format!("{rel}/page.md"), "line": n + 1, "text": line.trim()
                }));
                if hits.len() >= limit {
                    break 'outer;
                }
            }
        }
    }
    Ok(json!({ "term": term, "count": hits.len(), "hits": hits }))
}

// ───────────────────────── show / diff ─────────────────────────

/// Tek bir ayna sayfasının yerel görünümü: meta + page.md + değişiklik durumu.
pub fn show(dir: &Path, cwd: &Path, target: &str) -> Result<Value> {
    ensure_dir(dir, false)?;
    let page_dir = locate_page(dir, cwd, target)?;
    let meta = read_meta(&page_dir).ok_or_else(|| anyhow!("meta.json okunamadı"))?;
    let markdown = fs::read_to_string(page_dir.join("page.md"))?;
    let children: Vec<Value> = scan_pages(dir)
        .into_iter()
        .filter(|(_, m)| m.parent_id.as_deref() == Some(meta.id.as_str()))
        .map(|(_, m)| json!({"id": m.id, "title": m.title}))
        .collect();
    Ok(json!({
        "id": meta.id, "title": meta.title, "space": meta.space, "version": meta.version,
        "parent_id": meta.parent_id, "ancestors": meta.ancestors,
        "pulled_at": meta.pulled_at, "dirty": is_dirty(&page_dir, &meta),
        "raw_blocks": meta.raw_blocks, "children": children, "markdown": markdown
    }))
}

/// Satır tabanlı fark: ("=" | "-" | "+", satır). Ortak baş/son atılır, ortası LCS ile hesaplanır.
fn line_diff(old: &[&str], new: &[&str]) -> Option<Vec<(char, String)>> {
    let pre = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suf = old[pre..]
        .iter()
        .rev()
        .zip(new[pre..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (&old[pre..old.len() - suf], &new[pre..new.len() - suf]);
    if a.len().saturating_mul(b.len()) > 16_000_000 {
        return None;
    }
    let w = b.len() + 1;
    let mut t = vec![0u32; (a.len() + 1) * w];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            t[i * w + j] = if a[i] == b[j] {
                t[(i + 1) * w + j + 1] + 1
            } else {
                t[(i + 1) * w + j].max(t[i * w + j + 1])
            };
        }
    }
    let mut out: Vec<(char, String)> = old[..pre].iter().map(|l| ('=', (*l).into())).collect();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push(('=', a[i].into()));
            i += 1;
            j += 1;
        } else if j >= b.len() || (i < a.len() && t[(i + 1) * w + j] >= t[i * w + j + 1]) {
            out.push(('-', a[i].into()));
            i += 1;
        } else {
            out.push(('+', b[j].into()));
            j += 1;
        }
    }
    out.extend(old[old.len() - suf..].iter().map(|l| ('=', (*l).into())));
    Some(out)
}

/// page.md ile son çekilen sürümün (raw.xhtml) Markdown hali arasındaki fark.
/// Ağ gerekmez; yalnız değişen satırlar ve 2 satır bağlam döner.
pub fn diff(dir: &Path, cwd: &Path, target: &str) -> Result<Value> {
    ensure_dir(dir, false)?;
    let page_dir = locate_page(dir, cwd, target)?;
    let meta = read_meta(&page_dir).ok_or_else(|| anyhow!("meta.json okunamadı"))?;
    let raw = fs::read_to_string(page_dir.join("raw.xhtml"))?;
    let current = fs::read_to_string(page_dir.join("page.md"))?;
    let (baseline, _) = render_page(&json!({
        "id": meta.id, "title": meta.title, "space": {"key": meta.space},
        "version": {"number": meta.version}, "body": {"storage": {"value": raw}}
    }))?;
    let (old, new): (Vec<&str>, Vec<&str>) =
        (baseline.lines().collect(), current.lines().collect());
    let Some(full) = line_diff(&old, &new) else {
        return Ok(json!({
            "id": meta.id, "title": meta.title, "changed": baseline != current,
            "too_large": true, "added": 0, "removed": 0, "lines": []
        }));
    };
    let added = full.iter().filter(|(k, _)| *k == '+').count();
    let removed = full.iter().filter(|(k, _)| *k == '-').count();
    let keep: Vec<bool> = (0..full.len())
        .map(|i| {
            let lo = i.saturating_sub(2);
            let hi = (i + 3).min(full.len());
            full[lo..hi].iter().any(|(k, _)| *k != '=')
        })
        .collect();
    let lines: Vec<Value> = full
        .iter()
        .zip(&keep)
        .filter(|(_, k)| **k)
        .take(2000)
        .map(|((k, l), _)| json!({"op": k.to_string(), "text": l}))
        .collect();
    Ok(json!({
        "id": meta.id, "title": meta.title, "version": meta.version,
        "changed": added + removed > 0, "added": added, "removed": removed, "lines": lines
    }))
}

// ───────────────────────── push ─────────────────────────

pub struct PushOptions {
    pub dry_run: bool,
    pub force: bool,
    pub allow_removals: bool,
    pub outfile: Option<PathBuf>,
    pub expected_preview_sha256: Option<String>,
}

fn locate_page(dir: &Path, cwd: &Path, target: &str) -> Result<PathBuf> {
    if target.chars().all(|c| c.is_ascii_digit()) {
        if let Some((rel, _)) = scan_pages(dir).into_iter().find(|(_, m)| m.id == target) {
            return Ok(dir.join(rel));
        }
        bail!("Aynada {target} kimlikli sayfa yok");
    }
    let mut path = cwd.join(target);
    if path.file_name().is_some_and(|n| n == "page.md") {
        path.pop();
    }
    if read_meta(&path).is_none() {
        let alt = dir.join(target);
        if read_meta(&alt).is_some() {
            return Ok(alt);
        }
        bail!("{target} bir ayna sayfası klasörü değil (meta.json yok)");
    }
    Ok(path)
}

fn split_front_matter(md: &str) -> Result<(BTreeMap<String, String>, &str)> {
    let rest = md
        .strip_prefix("---\n")
        .ok_or_else(|| anyhow!("page.md başında --- ön yazısı yok"))?;
    let end = rest
        .find("\n---\n")
        .ok_or_else(|| anyhow!("page.md ön yazısı kapanmıyor"))?;
    let mut map = BTreeMap::new();
    for line in rest[..end].lines() {
        if let Some((k, v)) = line.split_once(':') {
            let v = v.trim();
            let v = if v.starts_with('"') {
                serde_json::from_str::<String>(v)
                    .unwrap_or_else(|_| v.trim_matches('"').to_string())
            } else {
                v.to_string()
            };
            map.insert(k.trim().to_string(), v);
        }
    }
    Ok((map, &rest[end + 5..]))
}

pub async fn push(
    client: &ConfluenceClient<'_>,
    dir: &Path,
    cwd: &Path,
    target: &str,
    opts: &PushOptions,
) -> Result<Value> {
    ensure_dir(dir, false)?;
    let page_dir = locate_page(dir, cwd, target)?;
    let meta = read_meta(&page_dir).ok_or_else(|| anyhow!("meta.json okunamadı"))?;
    if meta.render_version != RENDER_VERSION {
        bail!(
            "Sayfa eski dönüşüm sürümüyle çekilmiş ({}); yerel değişikliği saklayıp yeniden çekin.",
            meta.render_version
        );
    }
    let md = fs::read_to_string(page_dir.join("page.md")).context("page.md okunamadı")?;
    if !opts.force && sha_hex(&md) == meta.content_hash {
        if opts.expected_preview_sha256.is_some() {
            bail!("Önizleme değişti; yeniden önizleyin.");
        }
        return Ok(
            json!({ "status": "unchanged", "id": meta.id, "message": "Yerelde değişiklik yok" }),
        );
    }
    let (front, body) = split_front_matter(&md)?;
    if front.get("id").map(String::as_str) != Some(meta.id.as_str()) {
        bail!("Ön yazıdaki id sayfa kimliğiyle uyuşmuyor; id değiştirilemez");
    }
    let new_title = front
        .get("title")
        .cloned()
        .unwrap_or_else(|| meta.title.clone());
    if new_title.trim().is_empty() {
        bail!("Ön yazıda başlık boş olamaz");
    }

    let raws: BTreeMap<String, String> = serde_json::from_str(
        &fs::read_to_string(page_dir.join("raw-blocks.json")).unwrap_or_else(|_| "{}".into()),
    )
    .context("raw-blocks.json okunamadı")?;
    let items = md_to_xhtml_blocks(body)?;
    let mut xhtml = String::new();
    let mut used: BTreeSet<String> = BTreeSet::new();
    for item in &items {
        match item {
            MdItem::Xhtml(x) => xhtml.push_str(x),
            MdItem::Tpl(id, table) => {
                let template = raws
                    .get(id)
                    .ok_or_else(|| anyhow!("Bilinmeyen tablo şablonu {id}"))?;
                if !used.insert(id.clone()) {
                    bail!("{id} işaretçisi birden fazla kez kullanılmış");
                }
                xhtml.push_str(&decorate_table(template, table)?);
            }
            MdItem::Raw(id) => {
                let raw = raws.get(id).ok_or_else(|| {
                    anyhow!("Bilinmeyen işaretçi {id}: raw-blocks.json içinde yok")
                })?;
                if !used.insert(id.clone()) {
                    bail!("{id} işaretçisi birden fazla kez kullanılmış");
                }
                xhtml.push_str(raw);
            }
        }
    }
    let removed: Vec<Value> = raws
        .iter()
        .filter(|(id, _)| !used.contains(*id))
        .map(|(id, raw)| json!({ "id": id, "preview": preview_of(raw) }))
        .collect();
    if !removed.is_empty() && !opts.allow_removals {
        bail!(
            "{} ham blok (makro/resim vb.) kaldırılıyor: {}\nBilerek siliyorsanız --allow-removals ekleyin.",
            removed.len(),
            serde_json::to_string(&removed)?
        );
    }

    // Bind a review to the exact page, baseline version, title and generated XHTML.
    let preview_sha256 = sha_hex(&serde_json::to_string(&json!([
        client.endpoint_identity(),
        meta.id,
        meta.version,
        meta.content_hash,
        new_title,
        xhtml
    ]))?);
    if let Some(expected) = &opts.expected_preview_sha256 {
        if opts.dry_run || opts.force || opts.allow_removals || expected != &preview_sha256 {
            bail!(
                "Önizleme değişti veya güvenli gönderim koşulları sağlanamadı; yeniden önizleyin."
            );
        }
    }
    let report = json!({
        "preview_sha256": preview_sha256,
        "id": meta.id, "title": new_title, "title_changed": new_title != meta.title,
        "base_version": meta.version, "blocks": items.len(),
        "raw_kept": used.len(), "raw_removed": removed,
        "xhtml_bytes": xhtml.len()
    });
    if opts.dry_run {
        let mut report = report;
        report["status"] = json!("dry-run");
        report["preview_markdown"] = json!(md);
        report["preview_storage"] = json!(xhtml);
        if let Some(out) = &opts.outfile {
            fs::write(cwd.join(out), &xhtml)?;
            report["outfile"] = json!(out.display().to_string());
        }
        return Ok(report);
    }

    let expected = if opts.force { None } else { Some(meta.version) };
    client
        .update_page_checked(&meta.id, &new_title, &xhtml, expected)
        .await?;
    // Yeni baseline: sayfayı yeniden çek ve yaz.
    let fresh = client.fetch_page_full(&meta.id).await?;
    let new_meta = write_page_dir(&page_dir, &fresh)?;
    write_index(dir)?;
    let mut report = report;
    report["status"] = json!("pushed");
    report["new_version"] = json!(new_meta.version);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_page() -> Value {
        json!({
            "id": "10", "title": "Örnek Sayfa",
            "space": {"key": "DOC"}, "version": {"number": 3},
            "ancestors": [{"id": "1", "title": "Kök"}],
            "body": {"storage": {"value": "<h1>Giriş</h1><p>Metin <strong>kalın</strong>.</p><ac:structured-macro ac:name=\"info\"><ac:rich-text-body><p>not</p></ac:rich-text-body></ac:structured-macro><ul><li>a</li><li>b</li></ul>"}}
        })
    }

    #[test]
    fn slugify_maps_turkish_and_collapses() {
        assert_eq!(
            slugify("Çözüm Mimarisi: İş Akışı!"),
            "cozum-mimarisi-is-akisi"
        );
        assert_eq!(slugify("???"), "");
    }

    #[test]
    fn show_and_diff_report_local_edits_without_network() {
        let tmp = std::env::temp_dir().join(format!("radar-mirror-diff-{}", now_secs()));
        let page_dir = tmp.join("kok").join("ornek");
        ensure_dir(&tmp, true).unwrap();
        write_page_dir(&page_dir, &sample_page()).unwrap();
        let clean = diff(&tmp, &tmp, "10").unwrap();
        assert_eq!(clean["changed"], false);
        let md = fs::read_to_string(page_dir.join("page.md")).unwrap();
        fs::write(
            page_dir.join("page.md"),
            md.replace("# Giriş", "# Yeni Giriş"),
        )
        .unwrap();
        let d = diff(&tmp, &tmp, "10").unwrap();
        assert_eq!(d["changed"], true);
        assert_eq!(
            (d["added"].as_u64(), d["removed"].as_u64()),
            (Some(1), Some(1))
        );
        let s = show(&tmp, &tmp, "10").unwrap();
        assert_eq!(s["dirty"], true);
        assert_eq!(s["ancestors"][0]["title"], "Kök");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn page_dir_round_trips_through_push_pipeline() {
        let tmp = std::env::temp_dir().join(format!("radar-mirror-test-{}", now_secs()));
        let page_dir = tmp.join("kok").join("ornek");
        let meta = write_page_dir(&page_dir, &sample_page()).unwrap();
        assert_eq!(meta.raw_blocks, 1);
        let md = fs::read_to_string(page_dir.join("page.md")).unwrap();
        assert!(md.contains("<!-- radar:raw R1 | ac:structured-macro info"));
        assert!(md.contains("# Giriş"));
        assert!(!is_dirty(&page_dir, &meta));

        // Push hattı: ön yazıyı ayır, bloklardan XHTML üret; raw işaretçisi yerine ham blok gelir.
        let (front, body) = split_front_matter(&md).unwrap();
        assert_eq!(front["title"], "Örnek Sayfa");
        let items = md_to_xhtml_blocks(body).unwrap();
        let raws: BTreeMap<String, String> =
            serde_json::from_str(&fs::read_to_string(page_dir.join("raw-blocks.json")).unwrap())
                .unwrap();
        let mut out = String::new();
        for item in items {
            match item {
                MdItem::Xhtml(x) => out.push_str(&x),
                MdItem::Raw(id) => out.push_str(&raws[&id]),
                MdItem::Tpl(..) => unreachable!(),
            }
        }
        assert_eq!(
            out,
            sample_page()["body"]["storage"]["value"].as_str().unwrap()
        );

        fs::write(page_dir.join("page.md"), format!("{md}\nEk satır\n")).unwrap();
        assert!(is_dirty(&page_dir, &meta));
        let index = write_index(&tmp).unwrap();
        assert_eq!(index, 1);
        let found = find(
            &{
                write_marker(
                    &tmp,
                    &Marker {
                        schema: 2,
                        sources: vec![],
                    },
                )
                .unwrap();
                tmp.clone()
            },
            "ek satır",
            5,
        )
        .unwrap();
        assert_eq!(found["count"], 1);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn pull_edit_push_with_version_check_against_mock() {
        use crate::client::RadarHttp;
        use crate::config::ServiceEndpoint;
        use std::sync::{Arc, Mutex};

        let state = Arc::new(Mutex::new((
            1u64,
            String::from("<p>eski</p>"),
            Vec::<String>::new(),
        )));
        let st = Arc::clone(&state);
        let http = RadarHttp::with_mock(Arc::new(move |req| {
            let path = req.url().path().to_string();
            let mut g = st.lock().unwrap();
            let page = |id: &str, title: &str, ver: u64, body: &str, anc: Value| {
                json!({"id": id, "title": title, "space": {"key": "DOC"}, "version": {"number": ver},
                       "ancestors": anc, "body": {"storage": {"value": body}}})
            };
            match (req.method().as_str(), path.as_str()) {
                ("GET", "/rest/api/content/100/child/page") => (
                    200,
                    json!({"results": [page("101", "Alt Sayfa", g.0, &g.1, json!([{"id":"100","title":"Kök"}]))]}).to_string(),
                ),
                ("GET", "/rest/api/content/101/child/page") => (200, json!({"results": []}).to_string()),
                ("GET", "/rest/api/content/100") => {
                    (200, page("100", "Kök", 1, "<h1>Kök</h1>", json!([])).to_string())
                }
                ("GET", "/rest/api/content/101") => (
                    200,
                    page("101", "Alt Sayfa", g.0, &g.1, json!([{"id":"100","title":"Kök"}])).to_string(),
                ),
                ("PUT", "/rest/api/content/101") => {
                    let body: Value = serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
                    g.0 = body["version"]["number"].as_u64().unwrap();
                    g.1 = body["body"]["storage"]["value"].as_str().unwrap().to_string();
                    let snapshot = g.1.clone();
                    g.2.push(snapshot);
                    (200, json!({"id": "101"}).to_string())
                }
                other => (404, format!("beklenmeyen istek {other:?}")),
            }
        }));
        let cfg = ServiceEndpoint {
            url: Some("https://confluence.local".into()),
            api_url: None,
            username: None,
            token: zeroize::Zeroizing::new("t".into()),
            default_namespace: None,
            openshift_oauth: None,
            allow_process_environment: None,
        };
        let client = ConfluenceClient::new(&http, &cfg).unwrap();
        let tmp = std::env::temp_dir().join(format!("radar-mirror-e2e-{}", now_secs()));
        let opts = PullOptions {
            children: true,
            depth: 5,
            overwrite_dirty: false,
        };
        let report = pull(&client, &tmp, "100", &opts).await.unwrap();
        assert_eq!(report["pulled"].as_array().unwrap().len(), 2);
        let child = tmp.join("kok").join("alt-sayfa");
        assert!(child.join("page.md").exists());

        // Değişiklik yokken push işlem yapmaz.
        let popts = PushOptions {
            dry_run: false,
            force: false,
            allow_removals: false,
            outfile: None,
            expected_preview_sha256: None,
        };
        let r = push(&client, &tmp, &tmp, "101", &popts).await.unwrap();
        assert_eq!(r["status"], "unchanged");

        // Düzenle, dry-run, sonra gerçek push.
        let md = fs::read_to_string(child.join("page.md"))
            .unwrap()
            .replace("eski", "yeni **güçlü**");
        fs::write(child.join("page.md"), md).unwrap();
        let dry = PushOptions {
            dry_run: true,
            ..popts_clone()
        };
        let r = push(&client, &tmp, &tmp, "101", &dry).await.unwrap();
        assert_eq!(r["status"], "dry-run");
        assert_eq!(state.lock().unwrap().0, 1);
        let bound = PushOptions {
            expected_preview_sha256: Some(r["preview_sha256"].as_str().unwrap().to_string()),
            ..popts_clone()
        };
        let md = fs::read_to_string(child.join("page.md")).unwrap();
        fs::write(child.join("page.md"), format!("{md}\nBaşka değişiklik\n")).unwrap();
        assert!(push(&client, &tmp, &tmp, "101", &bound)
            .await
            .unwrap_err()
            .to_string()
            .contains("Önizleme değişti"));
        assert_eq!(state.lock().unwrap().0, 1);
        fs::write(child.join("page.md"), md).unwrap();

        // Başkası araya girdi: sürüm çakışması.
        state.lock().unwrap().0 = 2;
        let err = push(&client, &tmp, &tmp, "101", &bound).await.unwrap_err();
        assert!(err.to_string().contains("Sürüm çakışması"), "{err:#}");
        state.lock().unwrap().0 = 1;

        let r = push(&client, &tmp, &tmp, "101", &bound).await.unwrap();
        assert_eq!(r["status"], "pushed");
        assert_eq!(
            state.lock().unwrap().1,
            "<p>yeni <strong>güçlü</strong></p>"
        );
        assert_eq!(r["new_version"], 2);
        // Baseline yenilendi: artık temiz.
        let meta = read_meta(&child).unwrap();
        assert!(!is_dirty(&child, &meta));

        // Yerel değişikliği olan sayfa pull ile ezilmez.
        fs::write(
            child.join("page.md"),
            fs::read_to_string(child.join("page.md")).unwrap() + "\nnot\n",
        )
        .unwrap();
        let report = pull(&client, &tmp, "100", &opts).await.unwrap();
        assert_eq!(report["skipped"].as_array().unwrap().len(), 1);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn graph_wiki_and_migrate_work_on_local_mirror() {
        use crate::{mirror_graph, mirror_wiki};
        let tmp = std::env::temp_dir().join(format!("radar-mirror-brain-{}", now_secs()));
        write_marker(
            &{
                fs::create_dir_all(&tmp).unwrap();
                tmp.clone()
            },
            &Marker {
                schema: 2,
                sources: vec![],
            },
        )
        .unwrap();
        let a = json!({"id":"1","title":"Kök","space":{"key":"DOC"},"version":{"number":2},"ancestors":[],
            "body":{"storage":{"value":"<h1>Mimari</h1><p>Bkz PROJ-12 ve UTF-8.</p><ac:link><ri:page ri:content-title=\"Alt\"/></ac:link><p><a href=\"https://x.test/pages/viewpage.action?pageId=999\">k</a></p>"}}});
        let b = json!({"id":"2","title":"Alt","space":{"key":"DOC"},"version":{"number":5},"ancestors":[{"id":"1","title":"Kök"}],
            "body":{"storage":{"value":"<p>x</p>"}}});
        write_page_dir(&tmp.join("kok"), &a).unwrap();
        write_page_dir(&tmp.join("kok").join("alt"), &b).unwrap();
        let g = mirror_graph::build(&tmp, &[]).unwrap();
        assert_eq!(g["broken_links"], 1);
        let n = mirror_graph::neighbors(&tmp, "1", 1).unwrap();
        let ids: Vec<&str> = n["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap())
            .collect();
        assert!(
            ids.contains(&"page:2")
                && ids.contains(&"jira:PROJ-12")
                && !ids.contains(&"jira:UTF-8")
        );
        assert_eq!(mirror_graph::path(&tmp, "1", "2").unwrap()["found"], true);

        mirror_wiki::init(&tmp).unwrap();
        fs::write(
            tmp.join("_wiki/concepts/mimari.md"),
            "---\ntitle: Mimari\nsources:\n  - page:2@4\n  - page:77@1\n---\nBkz [[yok]]",
        )
        .unwrap();
        let l = mirror_wiki::lint(&tmp).unwrap();
        assert_eq!(l["stale"], 1);
        assert!(l["errors"].as_u64().unwrap() >= 2, "{l}");
        assert_eq!(
            mirror_wiki::stale(&tmp).unwrap()["issues"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let _ = fs::remove_dir_all(&tmp);

        // Eski biçim: işaretçi + eski meta + raw.xhtml
        let old = std::env::temp_dir().join(format!("radar-mirror-old-{}", now_secs()));
        let pd = old.join("kok");
        fs::create_dir_all(&pd).unwrap();
        fs::write(
            old.join(".tkdoc-mirror"),
            r#"{"schema":2,"sources":[{"rootPageId":"1","rootTitle":"Kök","dirName":"kok"}]}"#,
        )
        .unwrap();
        fs::write(
            pd.join("meta.json"),
            r#"{"id":"1","title":"Kök","space":"DOC","version":3,"ancestors":[]}"#,
        )
        .unwrap();
        fs::write(pd.join("raw.xhtml"), "<p>eski</p>").unwrap();
        fs::write(pd.join("page.md"), "eski md").unwrap();
        assert!(ensure_dir(&old, false)
            .unwrap_err()
            .to_string()
            .contains("migrate"));
        let dry = migrate(&old, false).unwrap();
        assert_eq!(dry["pages"][0]["status"], "taşınacak");
        assert!(read_marker(&old).is_none());
        migrate(&old, true).unwrap();
        assert!(read_marker(&old).is_some());
        assert!(pd.join("page.legacy.md").exists());
        assert!(fs::read_to_string(pd.join("page.md"))
            .unwrap()
            .contains("eski"));
        assert_eq!(read_meta(&pd).unwrap().version, 3);
        let _ = fs::remove_dir_all(&old);
    }

    #[tokio::test]
    async fn sync_follows_moves_and_retires_deleted_pages() {
        use crate::client::RadarHttp;
        use crate::config::ServiceEndpoint;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;

        // 1. tur: Kök(100) -> Alt Sayfa(101) -> Taşınacak(103); Kök -> Silinecek(102).
        // 2. tur: 101 "Alt Sayfa Yeni" olur, 103 "Taşındı" adıyla Kök'ün altına geçer, 102 silinir.
        let round = Arc::new(AtomicU32::new(1));
        let r = Arc::clone(&round);
        let http = RadarHttp::with_mock(Arc::new(move |req| {
            let second = r.load(Ordering::SeqCst) == 2;
            let page = |id: &str, title: &str, anc: Value| {
                json!({"id": id, "title": title, "space": {"key": "DOC"}, "version": {"number": 1},
                       "ancestors": anc, "body": {"storage": {"value": format!("<p>{title}</p>")}}})
            };
            let kok = json!([{"id": "100", "title": "Kök"}]);
            let alt_title = if second {
                "Alt Sayfa Yeni"
            } else {
                "Alt Sayfa"
            };
            let alt = page("101", alt_title, kok.clone());
            let tasinan = if second {
                page("103", "Taşındı", kok.clone())
            } else {
                page(
                    "103",
                    "Taşınacak",
                    json!([{"id": "100", "title": "Kök"}, {"id": "101", "title": "Alt Sayfa"}]),
                )
            };
            let silinecek = page("102", "Silinecek", kok.clone());
            let path = req.url().path().to_string();
            match path.as_str() {
                "/rest/api/content/100" => (200, page("100", "Kök", json!([])).to_string()),
                "/rest/api/content/100/child/page" => {
                    let list = if second {
                        json!([alt, tasinan])
                    } else {
                        json!([alt, silinecek])
                    };
                    (200, json!({ "results": list }).to_string())
                }
                "/rest/api/content/101/child/page" => {
                    let list = if second { json!([]) } else { json!([tasinan]) };
                    (200, json!({ "results": list }).to_string())
                }
                "/rest/api/content/102/child/page" | "/rest/api/content/103/child/page" => {
                    (200, json!({ "results": [] }).to_string())
                }
                "/rest/api/content/102" if second => (404, "yok".to_string()),
                "/rest/api/content/102" => (200, silinecek.to_string()),
                other => (404, format!("beklenmeyen istek {other}")),
            }
        }));
        let cfg = ServiceEndpoint {
            url: Some("https://confluence.local".into()),
            api_url: None,
            username: None,
            token: zeroize::Zeroizing::new("t".into()),
            default_namespace: None,
            allow_process_environment: None,
            openshift_oauth: None,
        };
        let client = ConfluenceClient::new(&http, &cfg).unwrap();
        let tmp = std::env::temp_dir().join(format!(
            "radar-mirror-sync-{}-{}",
            now_secs(),
            std::process::id()
        ));
        let opts = PullOptions {
            children: true,
            depth: 5,
            overwrite_dirty: false,
        };
        pull(&client, &tmp, "100", &opts).await.unwrap();
        assert!(tmp.join("kok/alt-sayfa/tasinacak/page.md").exists());
        let deleted = tmp.join("kok/silinecek");
        fs::write(
            deleted.join("page.md"),
            fs::read_to_string(deleted.join("page.md")).unwrap() + "\nyerel not\n",
        )
        .unwrap();

        round.store(2, Ordering::SeqCst);
        let report = sync(
            &client,
            &tmp,
            &SyncOptions {
                depth: 5,
                overwrite_dirty: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(report["source_errors"], 0, "{report:#}");
        let source = &report["sources"][0]["report"];
        assert_eq!(source["moved"].as_array().unwrap().len(), 2, "{source:#}");
        assert!(tmp.join("kok/alt-sayfa-yeni/page.md").exists());
        assert!(tmp.join("kok/tasindi/page.md").exists());
        assert!(!tmp.join("kok/alt-sayfa").exists());

        let stale = source["stale"].as_array().unwrap();
        assert_eq!(stale.len(), 1, "{source:#}");
        assert_eq!(stale[0]["reason"], "deleted");
        assert_eq!(stale[0]["dirty"], true);
        let retired = tmp.join(STALE_DIR).join("kok/silinecek");
        assert!(fs::read_to_string(retired.join("page.md"))
            .unwrap()
            .contains("yerel not"));
        assert!(retired.join(STALE_NOTE).exists());
        assert!(!deleted.exists());

        // _stale ne sayfa listesine ne de aramaya girer; durum sayısını verir.
        let st = status(None, &tmp).await.unwrap();
        assert_eq!(st["total"], 3);
        assert_eq!(st["stale"], 1);

        // Değişiklik yoksa ikinci senkron hiçbir şeyi taşımaz.
        let again = sync(
            &client,
            &tmp,
            &SyncOptions {
                depth: 5,
                overwrite_dirty: false,
            },
        )
        .await
        .unwrap();
        let source = &again["sources"][0]["report"];
        assert_eq!(source["moved"].as_array().unwrap().len(), 0);
        assert_eq!(source["stale"].as_array().unwrap().len(), 0);
        let _ = fs::remove_dir_all(&tmp);
    }

    fn popts_clone() -> PushOptions {
        PushOptions {
            dry_run: false,
            force: false,
            allow_removals: false,
            outfile: None,
            expected_preview_sha256: None,
        }
    }
}
