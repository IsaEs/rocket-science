//! Ayna üstünde deterministik graf (yapay zekasız): sayfa, bölüm, Jira anahtarı, dış bağlantı.
//! Çıktı `_graph/nodes.jsonl` ve `_graph/edges.jsonl`; ajanlar doğrudan okuyabilir.

use crate::mirror::{ensure_mirror, scan_pages, AgentRoot, PageMeta};
use anyhow::{bail, Result};
use serde::Deserialize;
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

const MAX_NODES: usize = 20_000;
const MAX_EDGES: usize = 100_000;
const MAX_LINE: usize = 16 * 1024;
const MAX_NODE_ID: usize = 1024;
const MAX_LEGACY_OUTPUT: usize = 4 * 1024 * 1024;
pub const MAX_AGENT_DEPTH: u32 = 3;
pub const MAX_AGENT_NODES: usize = 100;
pub const MAX_AGENT_EDGES: usize = 400;

type Edge = (String, String, String);

struct Graph {
    nodes: BTreeMap<String, Value>,
    edges: Vec<Edge>,
    // One edge-index entry per endpoint (self-edge only once); construct
    // once, then BFS touches only the adjacency of visited vertices.
    adjacency: HashMap<String, Vec<usize>>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_NODE_ID && !id.chars().any(char::is_control)
}

// Parse required identity fields directly from JSON. Reading a Value first
// would silently keep the last duplicate field and manufacture an apparently
// complete topology from contradictory cached input. Optional legacy labels
// are still untrusted display payload and are never returned by the agent view.
#[derive(Deserialize)]
struct CachedNode {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(flatten)]
    fields: serde_json::Map<String, Value>,
}
#[derive(Deserialize)]
struct CachedEdge {
    from: String,
    to: String,
    #[serde(rename = "type")]
    kind: String,
}

fn parse_graph(nodes_text: &str, edges_text: &str) -> Result<Graph> {
    let mut nodes = BTreeMap::new();
    for line in nodes_text.lines().filter(|l| !l.trim().is_empty()) {
        anyhow::ensure!(
            line.len() <= MAX_LINE && nodes.len() < MAX_NODES,
            "Graph node bound exceeded"
        );
        anyhow::ensure!(line.trim_start().starts_with('{'), "Malformed graph node");
        let CachedNode {
            id,
            kind,
            mut fields,
        } = serde_json::from_str(line).map_err(|_| anyhow::anyhow!("Malformed graph node"))?;
        anyhow::ensure!(valid_id(&id), "Invalid graph node identity");
        anyhow::ensure!(
            ["page", "section", "jira", "site"].contains(&kind.as_str())
                && id.starts_with(&format!("{kind}:")),
            "Invalid graph node type"
        );
        if kind == "page" {
            anyhow::ensure!(
                id.strip_prefix("page:")
                    .is_some_and(crate::mirror_agent::valid_page_id),
                "Invalid graph page identity"
            );
        }
        fields.insert("id".into(), json!(id));
        fields.insert("type".into(), json!(kind));
        anyhow::ensure!(
            nodes.insert(id, Value::Object(fields)).is_none(),
            "Duplicate graph node identity"
        );
    }
    let mut edges = Vec::new();
    let mut unique = BTreeSet::new();
    let mut adjacency: HashMap<String, Vec<usize>> = HashMap::new();
    for line in edges_text.lines().filter(|l| !l.trim().is_empty()) {
        anyhow::ensure!(
            line.len() <= MAX_LINE && edges.len() < MAX_EDGES,
            "Graph edge bound exceeded"
        );
        anyhow::ensure!(line.trim_start().starts_with('{'), "Malformed graph edge");
        let CachedEdge {
            from: f,
            to: t,
            kind: ty,
        } = serde_json::from_str(line).map_err(|_| anyhow::anyhow!("Malformed graph edge"))?;
        anyhow::ensure!(valid_id(&f) && valid_id(&t), "Invalid graph edge endpoint");
        let (Some(a), Some(b)) = (nodes.get(&f), nodes.get(&t)) else {
            bail!("Dangling graph edge");
        };
        let kinds = match ty.as_str() {
            "parent_of" | "links_to" => ("page", "page"),
            "contains" => ("page", "section"),
            "mentions_jira" => ("page", "jira"),
            "links_site" => ("page", "site"),
            _ => bail!("Unknown graph edge type"),
        };
        anyhow::ensure!(
            a["type"] == kinds.0 && b["type"] == kinds.1,
            "Graph edge endpoint type mismatch"
        );
        let e = (f.clone(), t.clone(), ty);
        anyhow::ensure!(unique.insert(e.clone()), "Duplicate graph edge");
        let ix = edges.len();
        adjacency.entry(f.clone()).or_default().push(ix);
        if t != f {
            adjacency.entry(t).or_default().push(ix);
        }
        edges.push(e);
    }
    Ok(Graph {
        nodes,
        edges,
        adjacency,
    })
}

fn load(dir: &Path, pinned: Option<&AgentRoot>) -> Result<Graph> {
    let (nodes, edges) = crate::mirror::derived_graph_files(dir, pinned).map_err(|_| {
        anyhow::anyhow!("Missing, unsafe or oversized cached graph; no automatic rebuild")
    })?;
    parse_graph(&nodes, &edges)
}

fn adjacent<'a>(g: &'a Graph, id: &str) -> impl Iterator<Item = (usize, &'a Edge)> {
    g.adjacency
        .get(id)
        .into_iter()
        .flatten()
        .map(|&ix| (ix, &g.edges[ix]))
}

fn legacy_output(mut v: Value) -> Result<Value> {
    v["source"] = json!("derived_local_graph");
    v["provenance"] = json!("unverified_legacy_cache");
    v["authoritative"] = json!(false);
    v["source_revision_verified"] = json!(false);
    v["snapshot_generation_verified"] = json!(false);
    anyhow::ensure!(
        serde_json::to_string_pretty(&v)?.len() <= MAX_LEGACY_OUTPUT,
        "Graph response bound exceeded"
    );
    Ok(v)
}

/// Agent graph view intentionally projects only numeric page IDs and known
/// link kinds. Cached title/path, section, Jira, site, raw fields and wiki
/// contents are never returned. Legacy graph lacks source digest and an
/// atomic generation manifest; topology is a candidate, never current fact.
pub fn agent_neighbors(root: &AgentRoot, page_id: &str, depth: u32, limit: usize) -> Result<Value> {
    anyhow::ensure!(
        crate::mirror_agent::valid_page_id(page_id)
            && (1..=MAX_AGENT_DEPTH).contains(&depth)
            && (1..=MAX_AGENT_NODES).contains(&limit),
        "Invalid graph query bounds"
    );
    let g = load(Path::new(""), Some(root))?;
    let start = format!("page:{page_id}");
    anyhow::ensure!(
        g.nodes.contains_key(&start),
        "Page not found in cached graph"
    );
    let mut seen = BTreeMap::from([(start.clone(), 0u32)]);
    let mut queue = VecDeque::from([start]);
    let mut selected = BTreeSet::new();
    let mut truncated = false;
    while let Some(cur) = queue.pop_front() {
        let d = seen[&cur];
        if d >= depth {
            continue;
        }
        for (ix, (f, t, ty)) in adjacent(&g, &cur) {
            if !matches!(ty.as_str(), "links_to" | "parent_of") {
                continue;
            }
            let other = if f == &cur { t } else { f };
            if !seen.contains_key(other) {
                if seen.len() >= limit {
                    truncated = true;
                    continue;
                }
                seen.insert(other.clone(), d + 1);
                queue.push_back(other.clone());
            }
            if selected.len() >= MAX_AGENT_EDGES && !selected.contains(&ix) {
                truncated = true;
            } else {
                selected.insert(ix);
            }
        }
    }
    let nodes: Vec<_> = seen
        .iter()
        .map(|(id, d)| json!({"page_id": &id[5..], "distance": d}))
        .collect();
    let edges: Vec<_> = selected
        .iter()
        .map(|&ix| {
            let (f, t, ty) = &g.edges[ix];
            json!({"from_page_id": &f[5..], "to_page_id": &t[5..], "type": ty})
        })
        .collect();
    Ok(
        json!({"source":"derived_local_graph","provenance":"unverified_legacy_cache",
        "authoritative":false,"source_revision_verified":false,"snapshot_generation_verified":false,
        "start_page_id":page_id,"nodes":nodes,"edges":edges,
        "cached_traversal_complete":!truncated,"truncated":truncated,
        "issue_count":if truncated {1} else {0},
        "note":"Candidate topology only; read exact page/version/hash through local-context before using it as evidence. Wiki notes remain derived."}),
    )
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
    let g = load(dir, None)?;
    let start = norm_id(id);
    if !g.nodes.contains_key(&start) {
        bail!("Grafta {start} düğümü yok");
    }
    let mut seen: BTreeMap<String, u32> = BTreeMap::from([(start.clone(), 0)]);
    let mut queue = VecDeque::from([start.clone()]);
    let mut out_edges = Vec::new();
    let mut emitted = BTreeSet::new();
    while let Some(cur) = queue.pop_front() {
        let d = seen[&cur];
        if d >= depth {
            continue;
        }
        for (ix, (f, t, ty)) in adjacent(&g, &cur) {
            let other = if *f == cur { t } else { f };
            if emitted.insert(ix) {
                out_edges.push(json!({"from": f, "to": t, "type": ty}));
            }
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
    legacy_output(json!({"start": start, "nodes": nodes, "edges": out_edges}))
}

pub fn path(dir: &Path, from: &str, to: &str) -> Result<Value> {
    let g = load(dir, None)?;
    let (a, b) = (norm_id(from), norm_id(to));
    anyhow::ensure!(
        g.nodes.contains_key(&a) && g.nodes.contains_key(&b),
        "Graph path endpoint not found"
    );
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
            return legacy_output(json!({"found": true, "length": p.len() - 1, "path": nodes}));
        }
        for (_, (f, t, _)) in adjacent(&g, &cur) {
            let other = if *f == cur { t } else { f };
            if seen.insert(other.clone()) {
                prev.insert(other.clone(), cur.clone());
                queue.push_back(other.clone());
            }
        }
    }
    legacy_output(json!({"found": false}))
}

/// Hiçbir sayfadan bağlantı almayan ve kimseye bağlanmayan sayfalar (üst-alt ilişkisi sayılmaz).
pub fn orphans(dir: &Path) -> Result<Value> {
    let g = load(dir, None)?;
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
    legacy_output(json!({"count": list.len(), "pages": list}))
}

pub fn broken_links(dir: &Path) -> Result<Value> {
    let text = crate::mirror::derived_broken_links(dir)
        .map_err(|_| anyhow::anyhow!("Missing, unsafe or oversized cached broken-link report"))?;
    let list: Vec<Value> = serde_json::from_str(&text)
        .map_err(|_| anyhow::anyhow!("Malformed cached broken-link report"))?;
    legacy_output(json!({"count": list.len(), "links": list}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_duplicate_required_json_fields_are_ambiguous() {
        let nodes = r#"{"id":"page:1","type":"page"}
{"id":"page:2","type":"page"}"#;
        for bad in [
            r#"{"id":"page:1","id":"page:2","type":"page"}"#,
            r#"{"id":"page:1","type":"site","type":"page"}"#,
            r#"{"id":"page:1","type":"page","type":"page"}"#,
            r#"{"id":"page:1","\u0069d":"page:2","type":"page"}"#,
            r#"["page:1","page"]"#,
            r#"{"id":"page:1"}"#,
        ] {
            assert!(
                parse_graph(bad, "").is_err(),
                "ambiguous node identity accepted"
            );
        }
        for bad in [
            r#"{"from":"page:2","from":"page:1","to":"page:2","type":"links_to"}"#,
            r#"{"from":"page:1","to":"page:1","to":"page:2","type":"links_to"}"#,
            r#"{"from":"page:1","to":"page:2","type":"parent_of","type":"links_to"}"#,
            r#"["page:1","page:2","links_to"]"#,
            r#"{"from":"page:1","to":"page:2"}"#,
        ] {
            assert!(
                parse_graph(nodes, bad).is_err(),
                "ambiguous edge identity accepted"
            );
        }
        assert!(parse_graph(
            nodes,
            r#"{"from":"page:1","to":"page:2","type":"links_to"}"#
        )
        .is_ok());
    }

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
    #[test]
    fn adjacency_matches_scan_oracle_and_never_scans_unrelated_edges() {
        for n in [2_000, 20_000] {
            let nodes = (1..=n)
                .map(|i| json!({"id":format!("page:{i}"),"type":"page"}).to_string())
                .collect::<Vec<_>>()
                .join("\n");
            let edges = (1..n).map(|i| json!({"from":format!("page:{i}"),"to":format!("page:{}",i+1),"type":"links_to"}).to_string()).collect::<Vec<_>>().join("\n");
            let begin = std::time::Instant::now();
            let g = parse_graph(&nodes, &edges).unwrap();
            let parse_ms = begin.elapsed().as_secs_f64() * 1000.0;
            let now = std::time::Instant::now();
            let mut queue = VecDeque::from(["page:1".to_owned()]);
            let mut seen = BTreeSet::from(["page:1".to_owned()]);
            let mut visits = 0usize;
            while let Some(cur) = queue.pop_front() {
                for (_, (a, b, _)) in adjacent(&g, &cur) {
                    visits += 1;
                    let other = if a == &cur { b } else { a };
                    if seen.insert(other.clone()) {
                        queue.push_back(other.clone());
                    }
                }
            }
            let adjacency_ms = now.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(seen.len(), n);
            assert_eq!(visits, 2 * (n - 1));
            if n == 2_000 {
                let old_start = std::time::Instant::now();
                let mut old_seen = BTreeSet::from(["page:1".to_owned()]);
                let mut old_queue = VecDeque::from(["page:1".to_owned()]);
                let mut old_visits = 0usize;
                while let Some(cur) = old_queue.pop_front() {
                    for (a, b, _) in &g.edges {
                        old_visits += 1;
                        let other = if a == &cur {
                            b
                        } else if b == &cur {
                            a
                        } else {
                            continue;
                        };
                        if old_seen.insert(other.clone()) {
                            old_queue.push_back(other.clone());
                        }
                    }
                }
                assert_eq!(old_seen, seen);
                assert_eq!(old_visits, n * (n - 1));
                eprintln!("graph {n}: parse {parse_ms:.2}ms; adjacency {adjacency_ms:.2}ms/{visits}; scan {:.2}ms/{old_visits}",old_start.elapsed().as_secs_f64()*1000.0);
            } else {
                eprintln!("graph {n}: parse {parse_ms:.2}ms; adjacency {adjacency_ms:.2}ms/{visits}; equivalent full scan would visit {}",n*(n-1));
            }
        }
    }
}
