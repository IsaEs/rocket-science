//! Ayna üstünde deterministik graf (yapay zekasız): sayfa, bölüm, Jira anahtarı, dış bağlantı.
//! Çıktı `_graph/nodes.jsonl` ve `_graph/edges.jsonl`; ajanlar doğrudan okuyabilir.

use crate::mirror::{ensure_mirror, scan_pages, PageMeta};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::Path;

const NOT_JIRA: &[&str] = &[
    "UTF", "ISO", "SHA", "HTTP", "TLS", "RFC", "AES", "MD", "TCP", "UDP", "SSL", "IEEE", "RSA",
    "JDK", "JWT", "ES", "PDF", "ASCII", "CVE", "CWE",
];

fn heading_slug(title: &str) -> String {
    crate::mirror::slugify(title)
}

fn jira_keys(text: &str, allowed: &[String]) -> BTreeSet<String> {
    let bytes: Vec<char> = text.chars().collect();
    let mut out = BTreeSet::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_uppercase() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_uppercase() || bytes[j].is_ascii_digit()) {
                j += 1;
            }
            let prefix: String = bytes[i..j].iter().collect();
            if j < bytes.len()
                && bytes[j] == '-'
                && prefix.len() >= 2
                && prefix
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_uppercase())
            {
                let mut k = j + 1;
                while k < bytes.len() && bytes[k].is_ascii_digit() {
                    k += 1;
                }
                let ok_end = k >= bytes.len() || !bytes[k].is_ascii_alphanumeric();
                if k > j + 1 && ok_end {
                    let allowed_ok = if allowed.is_empty() {
                        !NOT_JIRA.contains(&prefix.as_str())
                    } else {
                        allowed.iter().any(|a| a == &prefix)
                    };
                    if allowed_ok {
                        let num: String = bytes[j + 1..k].iter().collect();
                        out.insert(format!("{prefix}-{num}"));
                    }
                }
                i = k;
                continue;
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
    out
}

fn attr_values(xhtml: &str, attr: &str) -> Vec<String> {
    let needle = format!("{attr}=\"");
    let mut out = Vec::new();
    let mut rest = xhtml;
    while let Some(p) = rest.find(&needle) {
        let after = &rest[p + needle.len()..];
        let Some(end) = after.find('"') else { break };
        out.push(after[..end].to_string());
        rest = &after[end..];
    }
    out
}

fn page_id_in_url(url: &str) -> Option<String> {
    for key in ["pageId=", "/pages/"] {
        if let Some(p) = url.find(key) {
            let digits: String = url[p + key.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            if !digits.is_empty() {
                return Some(digits);
            }
        }
    }
    None
}

pub fn build(dir: &Path, jira_projects: &[String]) -> Result<Value> {
    ensure_mirror(dir)?;
    let pages = scan_pages(dir);
    let by_id: HashMap<&str, &PageMeta> = pages.iter().map(|(_, m)| (m.id.as_str(), m)).collect();
    let mut by_title: HashMap<(String, String), &str> = HashMap::new();
    for (_, m) in &pages {
        by_title.insert((m.space.clone(), m.title.to_lowercase()), m.id.as_str());
    }
    let mut nodes: BTreeMap<String, Value> = BTreeMap::new();
    let mut edges: BTreeSet<(String, String, String)> = BTreeSet::new();
    let mut broken: Vec<Value> = Vec::new();

    for (rel, m) in &pages {
        let pid = format!("page:{}", m.id);
        nodes.insert(
            pid.clone(),
            json!({"id": pid, "type": "page", "title": m.title, "path": rel, "version": m.version, "space": m.space}),
        );
        if let Some(parent) = &m.parent_id {
            if by_id.contains_key(parent.as_str()) {
                edges.insert((format!("page:{parent}"), pid.clone(), "parent_of".into()));
            }
        }
        let md = fs::read_to_string(dir.join(rel).join("page.md")).unwrap_or_default();
        let mut in_fence = false;
        for line in md.lines() {
            if line.starts_with("```") {
                in_fence = !in_fence;
            }
            let hashes = line.chars().take_while(|&c| c == '#').count();
            if !in_fence && (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
                let title = line[hashes + 1..].trim();
                let sid = format!("section:{}#{}", m.id, heading_slug(title));
                nodes.insert(
                    sid.clone(),
                    json!({"id": sid, "type": "section", "title": title, "level": hashes, "page": m.id}),
                );
                edges.insert((pid.clone(), sid, "contains".into()));
            }
        }
        let xhtml = fs::read_to_string(dir.join(rel).join("raw.xhtml")).unwrap_or_default();
        // Jira anahtarları (metin üzerinden)
        for key in jira_keys(&md, jira_projects) {
            let jid = format!("jira:{key}");
            nodes
                .entry(jid.clone())
                .or_insert_with(|| json!({"id": jid, "type": "jira", "key": key}));
            edges.insert((pid.clone(), jid, "mentions_jira".into()));
        }
        // Sayfa bağlantıları: ri:page başlığı ve href içindeki pageId
        let titles = attr_values(&xhtml, "ri:content-title");
        let spaces = attr_values(&xhtml, "ri:space-key");
        for (i, title) in titles.iter().enumerate() {
            let space = spaces.get(i).cloned().unwrap_or_else(|| m.space.clone());
            match by_title.get(&(space.clone(), title.to_lowercase())) {
                Some(target) => {
                    if *target != m.id {
                        edges.insert((pid.clone(), format!("page:{target}"), "links_to".into()));
                    }
                }
                None => broken.push(json!({"from": m.id, "from_title": m.title, "target_title": title, "space": space, "reason": "aynada yok"})),
            }
        }
        for href in attr_values(&xhtml, "href") {
            if let Some(target) = page_id_in_url(&href) {
                if by_id.contains_key(target.as_str()) {
                    if target != m.id {
                        edges.insert((pid.clone(), format!("page:{target}"), "links_to".into()));
                    }
                } else {
                    broken.push(json!({"from": m.id, "from_title": m.title, "target_id": target, "reason": "aynada yok"}));
                }
            } else if href.starts_with("http") {
                let host = href.split('/').nth(2).unwrap_or("").to_string();
                let did = format!("site:{host}");
                nodes
                    .entry(did.clone())
                    .or_insert_with(|| json!({"id": did, "type": "site", "host": host}));
                edges.insert((pid.clone(), did, "links_site".into()));
            }
        }
    }

    let gdir = dir.join("_graph");
    fs::create_dir_all(&gdir)?;
    let nodes_out: Vec<String> = nodes.values().map(Value::to_string).collect();
    fs::write(gdir.join("nodes.jsonl"), nodes_out.join("\n") + "\n")?;
    let edges_out: Vec<String> = edges
        .iter()
        .map(|(f, t, ty)| json!({"from": f, "to": t, "type": ty}).to_string())
        .collect();
    fs::write(gdir.join("edges.jsonl"), edges_out.join("\n") + "\n")?;
    fs::write(
        gdir.join("broken-links.json"),
        serde_json::to_string_pretty(&broken)? + "\n",
    )?;
    Ok(json!({"nodes": nodes.len(), "edges": edges.len(), "broken_links": broken.len()}))
}

struct Graph {
    nodes: BTreeMap<String, Value>,
    edges: Vec<(String, String, String)>,
}

fn load(dir: &Path) -> Result<Graph> {
    ensure_mirror(dir)?;
    let gdir = dir.join("_graph");
    if !gdir.join("edges.jsonl").exists() {
        bail!("Graf yok. Önce `radar confluence graph build` çalıştırın.");
    }
    let mut nodes = BTreeMap::new();
    for line in fs::read_to_string(gdir.join("nodes.jsonl"))?.lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if let Some(id) = v["id"].as_str() {
                nodes.insert(id.to_string(), v.clone());
            }
        }
    }
    let mut edges = Vec::new();
    for line in fs::read_to_string(gdir.join("edges.jsonl"))?.lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            edges.push((
                v["from"].as_str().unwrap_or("").to_string(),
                v["to"].as_str().unwrap_or("").to_string(),
                v["type"].as_str().unwrap_or("").to_string(),
            ));
        }
    }
    Ok(Graph { nodes, edges })
}

fn node_ref(g: &Graph, id: &str) -> Value {
    g.nodes
        .get(id)
        .cloned()
        .unwrap_or_else(|| json!({"id": id}))
}

fn norm_id(id: &str) -> String {
    if id.contains(':') {
        id.to_string()
    } else {
        format!("page:{id}")
    }
}

pub fn neighbors(dir: &Path, id: &str, depth: u32) -> Result<Value> {
    let g = load(dir)?;
    let start = norm_id(id);
    if !g.nodes.contains_key(&start) {
        bail!("Grafta {start} düğümü yok");
    }
    let mut seen: HashMap<String, u32> = HashMap::from([(start.clone(), 0)]);
    let mut queue = VecDeque::from([start.clone()]);
    let mut out_edges = Vec::new();
    while let Some(cur) = queue.pop_front() {
        let d = seen[&cur];
        if d >= depth {
            continue;
        }
        for (f, t, ty) in &g.edges {
            let other = if *f == cur {
                t
            } else if *t == cur {
                f
            } else {
                continue;
            };
            out_edges.push(json!({"from": f, "to": t, "type": ty}));
            if !seen.contains_key(other) {
                seen.insert(other.clone(), d + 1);
                queue.push_back(other.clone());
            }
        }
    }
    let nodes: Vec<Value> = seen
        .iter()
        .map(|(id, d)| {
            let mut n = node_ref(&g, id);
            n["distance"] = json!(d);
            n
        })
        .collect();
    Ok(json!({"start": start, "nodes": nodes, "edges": out_edges}))
}

pub fn path(dir: &Path, from: &str, to: &str) -> Result<Value> {
    let g = load(dir)?;
    let (a, b) = (norm_id(from), norm_id(to));
    let mut prev: HashMap<String, String> = HashMap::new();
    let mut queue = VecDeque::from([a.clone()]);
    let mut seen = BTreeSet::from([a.clone()]);
    while let Some(cur) = queue.pop_front() {
        if cur == b {
            let mut p = vec![b.clone()];
            let mut c = &b;
            while let Some(pr) = prev.get(c) {
                p.push(pr.clone());
                c = pr;
            }
            p.reverse();
            let nodes: Vec<Value> = p.iter().map(|id| node_ref(&g, id)).collect();
            return Ok(json!({"found": true, "length": p.len() - 1, "path": nodes}));
        }
        for (f, t, _) in &g.edges {
            let other = if *f == cur {
                t
            } else if *t == cur {
                f
            } else {
                continue;
            };
            if seen.insert(other.clone()) {
                prev.insert(other.clone(), cur.clone());
                queue.push_back(other.clone());
            }
        }
    }
    Ok(json!({"found": false}))
}

/// Hiçbir sayfadan bağlantı almayan ve kimseye bağlanmayan sayfalar (üst-alt ilişkisi sayılmaz).
pub fn orphans(dir: &Path) -> Result<Value> {
    let g = load(dir)?;
    let mut linked: BTreeSet<&str> = BTreeSet::new();
    for (f, t, ty) in &g.edges {
        if ty == "links_to" {
            linked.insert(f);
            linked.insert(t);
        }
    }
    let list: Vec<Value> = g
        .nodes
        .iter()
        .filter(|(id, n)| n["type"] == "page" && !linked.contains(id.as_str()))
        .map(|(_, n)| n.clone())
        .collect();
    Ok(json!({"count": list.len(), "pages": list}))
}

pub fn broken_links(dir: &Path) -> Result<Value> {
    ensure_mirror(dir)?;
    let p = dir.join("_graph").join("broken-links.json");
    if !p.exists() {
        bail!("Graf yok. Önce `radar confluence graph build` çalıştırın.");
    }
    let list: Vec<Value> = serde_json::from_str(&fs::read_to_string(p)?)?;
    Ok(json!({"count": list.len(), "links": list}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jira_keys_skip_common_false_positives() {
        let keys = jira_keys("Bkz PROJ-12 ve UTF-8, ABC-7x, (CORE-340).", &[]);
        assert_eq!(
            keys.into_iter().collect::<Vec<_>>(),
            vec!["CORE-340", "PROJ-12"]
        );
        let only = jira_keys("PROJ-1 CORE-2", &["CORE".to_string()]);
        assert_eq!(only.into_iter().collect::<Vec<_>>(), vec!["CORE-2"]);
    }

    #[test]
    fn page_ids_are_read_from_urls() {
        assert_eq!(
            page_id_in_url("https://x/pages/viewpage.action?pageId=123"),
            Some("123".into())
        );
        assert_eq!(
            page_id_in_url("https://x/spaces/A/pages/456/T"),
            Some("456".into())
        );
        assert_eq!(page_id_in_url("https://x/y"), None);
    }
}
