//! `_wiki/`: ajanın yazdığı bilgi katmanı. Radar yazmaz, yalnızca iskeleyi kurar ve denetler.
//! Her notun kaynağı `page:ID@SÜRÜM` olarak izlenir; kaynak ilerleyince not bayat olur.

use crate::mirror::{ensure_mirror, scan_pages};
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const SCHEMA_MD: &str = "# Wiki kuralları (ajanlar için)\n\n\
Bu klasör Confluence aynasının üstündeki bilgi katmanıdır. Aynadaki `page.md` dosyaları **kaynaktır**, burada yazılanlar **türetilmiş bilgidir**.\n\n\
## Not biçimi\n\n\
`concepts/<ad>.md` dosyaları şu ön yazıyla başlar:\n\n\
```\n---\ntitle: Kısa başlık\nsources:\n  - page:123@7\nstatus: draft\nconfidence: medium\nvalid_from: 2026-01-31\n---\n```\n\n\
- `sources`: notun dayandığı sayfalar ve **okuduğun sürüm** (`page:ID@SÜRÜM`). Sürüm `meta.json` içindeki `version`.\n\
- `status`: draft | reviewed. `confidence`: low | medium | high.\n\
- `valid_from` / `valid_until` (isteğe bağlı): bilginin geçerlilik aralığı, ISO tarih.\n\
- Notlar arası bağlantı: `[[ad]]`. Her not `index.md` içinden bağlanmalı.\n\n\
## Çalışma düzeni\n\n\
1. `radar confluence wiki stale` bayat notları listeler; önce onları kaynağından yeniden oku ve güncelle (sürümü de güncelle).\n\
2. Yeni bilgiyi tek yerde tut; tekrar yerine `[[bağlantı]]` ver. Çelişki bulursan notta `## Çelişkiler` başlığı aç, kaynakları yaz.\n\
3. `model.md`: sistemin kısa zihinsel modeli (bileşenler, akışlar, bilinmeyenler). Her büyük değişiklikte güncelle.\n\
4. Her oturumun sonunda `log.md` sonuna tarihli bir satır ekle (ne okundu, ne değişti, neyin belirsiz kaldığı).\n\
5. Bitirince `radar confluence wiki lint` çalıştır; hata bırakma.\n\n\
Ham sayfa içeriğini kopyalama; özetle, kaynağı belirt.\n";

const INDEX_MD: &str =
    "# Wiki dizini\n\n(Ajan: her kavram notunu buradan `[[ad]]` ile bağla.)\n\n- [[model]]\n";
const MODEL_MD: &str = "---\ntitle: Zihinsel model\nsources: []\nstatus: draft\nconfidence: low\n---\n\n# Zihinsel model\n\n(Ajan: sistemin kısa özeti, bileşenler, akışlar, bilinmeyenler.)\n";
const LOG_MD: &str = "# Çalışma günlüğü\n\n";

pub fn init(dir: &Path) -> Result<Value> {
    ensure_mirror(dir)?;
    let w = dir.join("_wiki");
    fs::create_dir_all(w.join("concepts"))?;
    let mut created = Vec::new();
    for (name, body) in [
        ("SCHEMA.md", SCHEMA_MD),
        ("index.md", INDEX_MD),
        ("model.md", MODEL_MD),
        ("log.md", LOG_MD),
    ] {
        let p = w.join(name);
        if !p.exists() {
            fs::write(&p, body)?;
            created.push(name);
        }
    }
    Ok(json!({"wiki": w.display().to_string(), "created": created}))
}

struct Note {
    rel: String,
    front: BTreeMap<String, String>,
    sources: Vec<String>,
    body: String,
}

fn parse_note(rel: String, text: &str) -> Note {
    let mut front = BTreeMap::new();
    let mut sources = Vec::new();
    let mut body = text.to_string();
    if let Some(rest) = text.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            let mut in_sources = false;
            for line in rest[..end].lines() {
                if let Some(item) = line.trim_start().strip_prefix("- ") {
                    if in_sources {
                        sources.push(item.trim().to_string());
                    }
                    continue;
                }
                in_sources = false;
                if let Some((k, v)) = line.split_once(':') {
                    let (k, v) = (k.trim().to_string(), v.trim().to_string());
                    if k == "sources" {
                        in_sources = true;
                        if v.starts_with('[') {
                            for s in v.trim_matches(|c| c == '[' || c == ']').split(',') {
                                if !s.trim().is_empty() {
                                    sources.push(s.trim().to_string());
                                }
                            }
                            in_sources = false;
                        }
                    }
                    front.insert(k, v);
                }
            }
            body = rest[end + 4..].to_string();
        }
    }
    Note {
        rel,
        front,
        sources,
        body,
    }
}

fn collect_notes(w: &Path) -> Vec<Note> {
    fn walk(cur: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(rd) = fs::read_dir(cur) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "md") {
                    out.push(p);
                }
            }
        }
    }
    let mut files = Vec::new();
    walk(w, &mut files);
    files.sort();
    files
        .into_iter()
        .filter_map(|p| {
            let rel = p.strip_prefix(w).ok()?.to_string_lossy().replace('\\', "/");
            let text = fs::read_to_string(&p).ok()?;
            Some(parse_note(rel, &text))
        })
        .collect()
}

fn wikilinks(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(p) = rest.find("[[") {
        let after = &rest[p + 2..];
        let Some(e) = after.find("]]") else { break };
        out.push(
            after[..e]
                .split('|')
                .next()
                .unwrap_or("")
                .trim()
                .to_string(),
        );
        rest = &after[e + 2..];
    }
    out
}

fn parse_source(s: &str) -> Option<(String, u64)> {
    let rest = s.strip_prefix("page:")?;
    let (id, ver) = rest.split_once('@')?;
    Some((id.trim().to_string(), ver.trim().parse().ok()?))
}

/// Bugünün ISO tarihi (UTC).
fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let z = secs / 86400 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn lint(dir: &Path) -> Result<Value> {
    ensure_mirror(dir)?;
    let w = dir.join("_wiki");
    if !w.exists() {
        anyhow::bail!("_wiki yok. Önce `radar confluence wiki init` çalıştırın.");
    }
    let pages: BTreeMap<String, u64> = scan_pages(dir)
        .into_iter()
        .map(|(_, m)| (m.id, m.version))
        .collect();
    let notes = collect_notes(&w);
    let stems: BTreeSet<String> = notes
        .iter()
        .map(|n| {
            Path::new(&n.rel)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string()
        })
        .collect();
    let index_links: BTreeSet<String> = notes
        .iter()
        .filter(|n| n.rel == "index.md")
        .flat_map(|n| wikilinks(&n.body))
        .collect();
    let now = today();
    let issues: std::cell::RefCell<Vec<Value>> = std::cell::RefCell::new(Vec::new());
    let add = |sev: &str, note: &str, msg: String| {
        issues
            .borrow_mut()
            .push(json!({"severity": sev, "note": note, "message": msg}));
    };
    // Same as `add`, plus the page and versions behind a version mismatch.
    let add_src = |sev: &str, note: &str, msg: String, id: &str, from: u64, to: u64| {
        issues.borrow_mut().push(json!({
            "severity": sev, "note": note, "message": msg,
            "page_id": id, "note_version": from, "mirror_version": to
        }));
    };
    for n in &notes {
        let is_meta = matches!(n.rel.as_str(), "SCHEMA.md" | "log.md" | "index.md");
        if is_meta {
            for l in wikilinks(&n.body) {
                if !stems.contains(&l) {
                    add("error", &n.rel, format!("[[{l}]] bağlantısı çözülmüyor"));
                }
            }
            continue;
        }
        if !n.front.contains_key("title") {
            add("error", &n.rel, "ön yazıda title yok".into());
        }
        if n.sources.is_empty() && n.rel != "model.md" {
            add("error", &n.rel, "sources boş: bilginin kaynağı yok".into());
        }
        for s in &n.sources {
            match parse_source(s) {
                None => add(
                    "error",
                    &n.rel,
                    format!("kaynak biçimi geçersiz: '{s}' (page:ID@SÜRÜM)"),
                ),
                Some((id, ver)) => match pages.get(&id) {
                    None => add("error", &n.rel, format!("kaynak sayfa aynada yok: {id}")),
                    Some(cur) if *cur > ver => add_src(
                        "stale",
                        &n.rel,
                        format!("kaynak page:{id} v{ver} -> v{cur}; not bayat"),
                        &id,
                        ver,
                        *cur,
                    ),
                    Some(cur) if *cur < ver => add_src(
                        "warning",
                        &n.rel,
                        format!("page:{id}: notta v{ver}, aynada v{cur}; ayna eski olabilir"),
                        &id,
                        ver,
                        *cur,
                    ),
                    _ => {}
                },
            }
        }
        if let Some(until) = n.front.get("valid_until").filter(|v| !v.is_empty()) {
            if until.as_str() < now.as_str() {
                add("stale", &n.rel, format!("valid_until {until} geçti"));
            }
        }
        for l in wikilinks(&n.body) {
            if !stems.contains(&l) {
                add("error", &n.rel, format!("[[{l}]] bağlantısı çözülmüyor"));
            }
        }
        let stem = Path::new(&n.rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if !index_links.contains(stem) {
            add("warning", &n.rel, "index.md içinden bağlanmamış".into());
        }
    }
    let issues = issues.into_inner();
    let count = |sev: &str| issues.iter().filter(|i| i["severity"] == sev).count();
    Ok(json!({
        "notes": notes.len(), "errors": count("error"), "stale": count("stale"),
        "warnings": count("warning"), "issues": issues
    }))
}

pub fn stale(dir: &Path) -> Result<Value> {
    let mut report = lint(dir)?;
    let list: Vec<Value> = report["issues"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["severity"] == "stale")
        .cloned()
        .collect();
    report["issues"] = json!(list);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_front_matter_sources_and_wikilinks() {
        let n = parse_note(
            "concepts/a.md".into(),
            "---\ntitle: A\nsources:\n  - page:1@2\n  - page:3@4\nstatus: draft\n---\nGörün [[b]] ve [[c|takma]].",
        );
        assert_eq!(n.sources, vec!["page:1@2", "page:3@4"]);
        assert_eq!(n.front["status"], "draft");
        assert_eq!(wikilinks(&n.body), vec!["b", "c"]);
        assert_eq!(parse_source("page:1@2"), Some(("1".into(), 2)));
        assert_eq!(today().len(), 10);
    }
}
