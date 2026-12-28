//! Log mesajlarındaki XML/JSON yüklerini bulur, ayrıştırır ve parça parça sunar.
//!
//! Akış: `extract` mesajın içinden yükleri bulur (önek metin serbest), `outline`
//! yapının haritasını verir, `select` yol ile alan çeker. Ayrıştırıcılar bağımlılık
//! eklemeden yazıldı. Hiçbir servis/şema adı kodda yoktur; her şey yol ve anahtar
//! listesiyle ayarlanır.

use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fmt {
    Json,
    Xml,
}

/// XML ve JSON'u aynı modelde tutan düğüm. JSON dizisi, aynı adlı kardeşler olur.
#[derive(Debug, Clone, Default)]
pub struct Node {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub text: Option<String>,
    pub kids: Vec<Node>,
}

#[derive(Debug, Clone)]
pub struct Payload {
    pub fmt: Fmt,
    /// Yükten önce aynı satırda duran metin (ör. "response")
    pub label: String,
    pub start: usize,
    pub end: usize,
    pub root: Node,
}

// ---------------------------------------------------------------- çıkarma

pub fn extract(text: &str) -> Vec<Payload> {
    let b = text.as_bytes();
    let mut out: Vec<Payload> = Vec::new();
    let mut i = 0;
    let mut prev_end = 0;
    while i < b.len() {
        let c = b[i];
        let found = if c == b'{' || c == b'[' {
            json_end(b, i).and_then(|end| {
                let v: Value = serde_json::from_str(&text[i..end]).ok()?;
                meaningful(&v).then(|| (Fmt::Json, json_root(&v), end))
            })
        } else if c == b'<' {
            parse_xml(text, i).map(|(n, end)| (Fmt::Xml, n, end))
        } else {
            None
        };
        if let Some((fmt, mut root, end)) = found {
            deep_expand(&mut root, 0);
            out.push(Payload {
                fmt,
                label: label_before(text, prev_end, i),
                start: i,
                end,
                root,
            });
            prev_end = end;
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn label_before(text: &str, floor: usize, at: usize) -> String {
    let line_start = text[..at]
        .rfind('\n')
        .map(|p| p + 1)
        .unwrap_or(0)
        .max(floor);
    let raw = text[line_start..at]
        .trim()
        .trim_end_matches([':', '=', '-'])
        .trim();
    let tail: Vec<char> = raw.chars().rev().take(60).collect();
    tail.into_iter().rev().collect()
}

fn meaningful(v: &Value) -> bool {
    match v {
        Value::Object(m) => !m.is_empty(),
        Value::Array(a) => a.iter().any(|x| x.is_object() || x.is_array()),
        _ => false,
    }
}

fn json_end(b: &[u8], start: usize) -> Option<usize> {
    let (mut depth, mut in_str, mut esc) = (0usize, false, false);
    for (off, &c) in b[start..].iter().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
            }
            continue;
        }
        match c {
            b'"' => in_str = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + off + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Metin değerinin kendisi XML/JSON ise (ör. JSON içinde string olarak gömülü) açar.
fn deep_expand(n: &mut Node, depth: usize) {
    if depth > 8 {
        return;
    }
    if n.kids.is_empty() {
        if let Some(t) = &n.text {
            let tt = t.trim();
            if tt.starts_with(['<', '{', '[']) {
                let found = extract(tt);
                if found.len() == 1 && found[0].start == 0 && found[0].end == tt.len() {
                    let p = found.into_iter().next().unwrap();
                    n.kids = p.root.kids;
                    n.attrs.extend(p.root.attrs);
                    n.text = p.root.text;
                }
            }
        }
    }
    for k in &mut n.kids {
        deep_expand(k, depth + 1);
    }
}

// ---------------------------------------------------------------- JSON

fn json_root(v: &Value) -> Node {
    let mut root = Node {
        name: "$".into(),
        ..Default::default()
    };
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                from_json(k, x, &mut root.kids);
            }
        }
        Value::Array(a) => {
            for x in a {
                from_json("item", x, &mut root.kids);
            }
        }
        _ => root.text = Some(scalar(v)),
    }
    root
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn from_json(name: &str, v: &Value, out: &mut Vec<Node>) {
    match v {
        Value::Object(m) => {
            let mut n = Node {
                name: name.into(),
                ..Default::default()
            };
            for (k, x) in m {
                from_json(k, x, &mut n.kids);
            }
            out.push(n);
        }
        Value::Array(a) => {
            if a.is_empty() {
                out.push(Node {
                    name: name.into(),
                    ..Default::default()
                });
            }
            for x in a {
                from_json(name, x, out);
            }
        }
        other => out.push(Node {
            name: name.into(),
            text: Some(scalar(other)),
            ..Default::default()
        }),
    }
}

// ---------------------------------------------------------------- XML

fn parse_xml(s: &str, start: usize) -> Option<(Node, usize)> {
    let mut i = start;
    loop {
        let rest = &s[i..];
        if rest.starts_with("<?") {
            i += rest.find("?>")? + 2;
        } else if rest.starts_with("<!--") {
            i += rest.find("-->")? + 3;
        } else if rest.starts_with("<!DOCTYPE") {
            i += rest.find('>')? + 1;
        } else {
            break;
        }
        while s.as_bytes().get(i).is_some_and(|c| c.is_ascii_whitespace()) {
            i += 1;
        }
    }
    let node = parse_element(s, &mut i, 0)?;
    Some((node, i))
}

fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn parse_element(s: &str, i: &mut usize, depth: usize) -> Option<Node> {
    if depth > 200 {
        return None;
    }
    let b = s.as_bytes();
    if b.get(*i) != Some(&b'<') || !b.get(*i + 1).is_some_and(|c| is_name_start(*c)) {
        return None;
    }
    *i += 1;
    let ns = *i;
    while *i < b.len() && !b[*i].is_ascii_whitespace() && b[*i] != b'/' && b[*i] != b'>' {
        *i += 1;
    }
    let raw = &s[ns..*i];
    let mut node = Node {
        name: raw.rsplit(':').next().unwrap_or(raw).to_string(),
        ..Default::default()
    };
    loop {
        while *i < b.len() && b[*i].is_ascii_whitespace() {
            *i += 1;
        }
        match b.get(*i)? {
            b'/' => {
                if b.get(*i + 1) == Some(&b'>') {
                    *i += 2;
                    return Some(node);
                }
                return None;
            }
            b'>' => {
                *i += 1;
                break;
            }
            _ => {
                let an = *i;
                while *i < b.len()
                    && !b[*i].is_ascii_whitespace()
                    && !matches!(b[*i], b'=' | b'>' | b'/')
                {
                    *i += 1;
                }
                let aname = &s[an..*i];
                if aname.is_empty() || b.get(*i) != Some(&b'=') {
                    return None;
                }
                *i += 1;
                let q = *b.get(*i)?;
                if q != b'"' && q != b'\'' {
                    return None;
                }
                *i += 1;
                let vs = *i;
                while *i < b.len() && b[*i] != q {
                    *i += 1;
                }
                if *i >= b.len() {
                    return None;
                }
                let val = decode(&s[vs..*i]);
                *i += 1;
                if aname != "xmlns" && !aname.starts_with("xmlns:") {
                    let local = aname.rsplit(':').next().unwrap_or(aname);
                    node.attrs.push((local.to_string(), val));
                }
            }
        }
    }
    let mut text = String::new();
    loop {
        let rest = s.get(*i..)?;
        if rest.is_empty() {
            return None;
        }
        if rest.starts_with("</") {
            let end = rest.find('>')?;
            if rest[2..end].trim() != raw {
                return None;
            }
            *i += end + 1;
            break;
        } else if rest.starts_with("<!--") {
            *i += rest.find("-->")? + 3;
        } else if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>")?;
            text.push_str(&rest[9..end]);
            *i += end + 3;
        } else if rest.starts_with('<') {
            node.kids.push(parse_element(s, i, depth + 1)?);
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            text.push_str(&decode(&rest[..end]));
            *i += end;
        }
    }
    let t = text.trim();
    if !t.is_empty() {
        node.text = Some(t.to_string());
    }
    Some(node)
}

fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        match rest.find(';').filter(|e| *e <= 10) {
            Some(e) => {
                let ent = &rest[1..e];
                let ch = match ent {
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "amp" => Some('&'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => ent
                        .strip_prefix("#x")
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                        .and_then(char::from_u32),
                };
                match ch {
                    Some(c) => {
                        out.push(c);
                        rest = &rest[e + 1..];
                    }
                    None => {
                        out.push('&');
                        rest = &rest[1..];
                    }
                }
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------- maskeleme

pub struct Masker {
    keys: Vec<String>,
}

impl Masker {
    pub fn default_keys() -> Vec<String> {
        [
            "passport",
            "pasaport",
            "cardnumber",
            "cardno",
            "cvv",
            "surname",
            "givenname",
            "firstname",
            "lastname",
            "email",
            "phone",
            "tckn",
            "iban",
            "birthdate",
            "dob",
            "docnumber",
            "idnumber",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    pub fn new(enabled: bool, extra: Option<&str>) -> Self {
        let mut keys = Vec::new();
        if enabled {
            keys = Self::default_keys();
            if let Some(e) = extra {
                keys.extend(
                    e.split(',')
                        .map(|k| k.trim().to_lowercase())
                        .filter(|k| !k.is_empty()),
                );
            }
        }
        Masker { keys }
    }

    pub fn enabled(&self) -> bool {
        !self.keys.is_empty()
    }

    pub fn value(&self, name: &str, val: &str) -> String {
        if !self.enabled() {
            return val.to_string();
        }
        let ln = name.to_lowercase();
        if self.keys.iter().any(|k| ln.contains(k.as_str())) {
            return "***".into();
        }
        mask_cards(val)
    }
}

/// 13-19 haneli, Luhn'u geçen sayı dizilerini maskeler.
fn mask_cards(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let mut j = i;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            let run: String = chars[i..j].iter().collect();
            if (13..=19).contains(&run.len()) && luhn(&run) {
                out.push_str("***");
            } else {
                out.push_str(&run);
            }
            i = j;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn luhn(d: &str) -> bool {
    let mut sum = 0;
    for (n, c) in d.chars().rev().enumerate() {
        let mut v = c.to_digit(10).unwrap_or(0);
        if n % 2 == 1 {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
    }
    sum % 10 == 0
}

// ---------------------------------------------------------------- harita

fn shape(n: &Node) -> String {
    let uniq: BTreeSet<String> = n.kids.iter().map(shape).collect();
    if uniq.is_empty() {
        n.name.clone()
    } else {
        format!(
            "{}{{{}}}",
            n.name,
            uniq.into_iter().collect::<Vec<_>>().join(",")
        )
    }
}

fn flagged(name: &str) -> bool {
    let l = name.to_lowercase();
    ["error", "fault", "exception", "hata"]
        .iter()
        .any(|k| l.contains(k))
}

fn group(kids: &[Node]) -> Vec<(&str, Vec<&Node>)> {
    let mut g: Vec<(&str, Vec<&Node>)> = Vec::new();
    for k in kids {
        match g.iter_mut().find(|(n, _)| *n == k.name) {
            Some((_, v)) => v.push(k),
            None => g.push((&k.name, vec![k])),
        }
    }
    g
}

fn leaf_kind(t: &str) -> String {
    if t.parse::<f64>().is_ok() {
        "sayı".into()
    } else {
        format!("metin, {} krk", t.chars().count())
    }
}

pub fn outline(root: &Node, max_depth: usize) -> String {
    let mut s = String::new();
    s.push_str(&format!("{}\n", root.name));
    outline_kids(root, 1, max_depth, &mut s);
    let mut hits = Vec::new();
    find_flagged(root, root.name.as_str(), &mut hits);
    if !hits.is_empty() {
        s.push_str("\nDikkat çeken alanlar:\n");
        for h in hits.iter().take(10) {
            s.push_str(&format!("  ⚠ {h}\n"));
        }
    }
    s
}

fn outline_kids(n: &Node, level: usize, max: usize, s: &mut String) {
    let ind = "  ".repeat(level);
    for (name, items) in group(&n.kids) {
        let first = items[0];
        let mut line = format!("{ind}{}{name}", if flagged(name) { "⚠ " } else { "" });
        if items.len() > 1 {
            line.push_str(&format!(" ×{}", items.len()));
        }
        if !first.attrs.is_empty() {
            let a: Vec<String> = first.attrs.iter().map(|(k, _)| format!("@{k}")).collect();
            line.push_str(&format!(" [{}]", a.join(",")));
        }
        if first.kids.is_empty() {
            if let Some(t) = &first.text {
                line.push_str(&format!(" ({})", leaf_kind(t)));
            }
        } else if items.len() > 1 {
            let sigs: BTreeSet<String> = items.iter().map(|x| shape(x)).collect();
            if sigs.len() == 1 {
                line.push_str(" (hepsi aynı yapıda)");
            } else {
                line.push_str(&format!(" ({} farklı yapı)", sigs.len()));
            }
        }
        s.push_str(&line);
        s.push('\n');
        if !first.kids.is_empty() {
            if level < max {
                outline_kids(first, level + 1, max, s);
            } else {
                s.push_str(&format!("{ind}  … ({} alt öğe)\n", first.kids.len()));
            }
        }
    }
}

fn find_flagged(n: &Node, path: &str, out: &mut Vec<String>) {
    for (name, items) in group(&n.kids) {
        for (i, k) in items.iter().enumerate() {
            let p = if items.len() > 1 {
                format!("{path}/{name}[{i}]")
            } else {
                format!("{path}/{name}")
            };
            if flagged(name) {
                out.push(p.clone());
            }
            find_flagged(k, &p, out);
        }
    }
}

// ---------------------------------------------------------------- yol seçimi

enum Seg {
    Name(String, Option<usize>),
    Any,
    Deep,
    Attr(String),
}

fn parse_path(path: &str) -> Vec<Seg> {
    let p = if path.contains('/') {
        path.to_string()
    } else {
        path.replace('.', "/")
    };
    p.split('/')
        .filter(|s| !s.is_empty())
        .map(|s| match s {
            "*" => Seg::Any,
            "**" => Seg::Deep,
            _ if s.starts_with('@') => Seg::Attr(s[1..].to_string()),
            _ => match s.strip_suffix(']').and_then(|x| x.rsplit_once('[')) {
                Some((n, idx)) => Seg::Name(n.to_string(), idx.parse().ok()),
                None => Seg::Name(s.to_string(), None),
            },
        })
        .collect()
}

pub enum Hit<'a> {
    Node(&'a Node),
    Val(String),
}

pub fn select<'a>(root: &'a Node, path: &str) -> Vec<(String, Hit<'a>)> {
    let mut segs = parse_path(path);
    if let Some(Seg::Name(n, None)) = segs.first() {
        if n.eq_ignore_ascii_case(&root.name) {
            segs.remove(0);
        }
    }
    let mut out = Vec::new();
    walk(root, &root.name, &segs, &mut out);
    out
}

fn walk<'a>(n: &'a Node, path: &str, segs: &[Seg], out: &mut Vec<(String, Hit<'a>)>) {
    let Some(seg) = segs.first() else {
        out.push((path.to_string(), Hit::Node(n)));
        return;
    };
    let rest = &segs[1..];
    match seg {
        Seg::Attr(a) => {
            for (k, v) in &n.attrs {
                if k.eq_ignore_ascii_case(a) {
                    out.push((format!("{path}/@{k}"), Hit::Val(v.clone())));
                }
            }
        }
        Seg::Deep => {
            walk(n, path, rest, out);
            for (name, items) in group(&n.kids) {
                for (i, k) in items.iter().enumerate() {
                    walk(k, &child_path(path, name, i, items.len()), segs, out);
                }
            }
        }
        Seg::Any => {
            for (name, items) in group(&n.kids) {
                for (i, k) in items.iter().enumerate() {
                    walk(k, &child_path(path, name, i, items.len()), rest, out);
                }
            }
        }
        Seg::Name(want, idx) => {
            for (name, items) in group(&n.kids) {
                if !name.eq_ignore_ascii_case(want) {
                    continue;
                }
                for (i, k) in items.iter().enumerate() {
                    if idx.is_none_or(|x| x == i) {
                        walk(k, &child_path(path, name, i, items.len()), rest, out);
                    }
                }
            }
        }
    }
}

fn child_path(path: &str, name: &str, i: usize, total: usize) -> String {
    if total > 1 {
        format!("{path}/{name}[{i}]")
    } else {
        format!("{path}/{name}")
    }
}

/// Bulunamayan ad için en yakın düğüm adları.
pub fn suggest(root: &Node, path: &str) -> Vec<String> {
    let want = parse_path(path)
        .into_iter()
        .rev()
        .find_map(|s| match s {
            Seg::Name(n, _) => Some(n.to_lowercase()),
            _ => None,
        })
        .unwrap_or_default();
    let mut names = BTreeSet::new();
    collect_names(root, &mut names);
    let mut scored: Vec<(usize, String)> = names
        .into_iter()
        .filter_map(|n| {
            let l = n.to_lowercase();
            let d = if l.contains(&want) || want.contains(&l) {
                0
            } else {
                lev(&l, &want)
            };
            (d <= 2).then_some((d, n))
        })
        .collect();
    scored.sort();
    scored.into_iter().take(8).map(|(_, n)| n).collect()
}

fn collect_names(n: &Node, out: &mut BTreeSet<String>) {
    for k in &n.kids {
        out.insert(k.name.clone());
        collect_names(k, out);
    }
}

fn lev(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            let c = usize::from(a[i - 1] != b[j - 1]);
            cur.push((prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + c));
        }
        prev = cur;
    }
    prev[b.len()]
}

// ---------------------------------------------------------------- yazdırma

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}…(+{} krk)", s.chars().count() - max)
    }
}

pub fn render_hit(hit: &Hit, name: &str, m: &Masker, max_chars: usize) -> String {
    match hit {
        Hit::Val(v) => clip(&m.value(name, v), max_chars),
        Hit::Node(n) if n.kids.is_empty() => clip(
            &m.value(&n.name, n.text.as_deref().unwrap_or("")),
            max_chars,
        ),
        Hit::Node(n) => {
            let mut s = String::new();
            render_tree(n, 0, m, max_chars, &mut s);
            s
        }
    }
}

fn render_tree(n: &Node, level: usize, m: &Masker, max_chars: usize, s: &mut String) {
    let ind = "  ".repeat(level);
    let mut line = format!("{ind}{}", n.name);
    for (k, v) in &n.attrs {
        line.push_str(&format!(" @{k}={}", clip(&m.value(k, v), max_chars)));
    }
    if let Some(t) = &n.text {
        line.push_str(&format!(": {}", clip(&m.value(&n.name, t), max_chars)));
    }
    s.push_str(&line);
    s.push('\n');
    for (name, items) in group(&n.kids) {
        let total = items.len();
        for (i, k) in items.iter().enumerate() {
            if total > 1 {
                s.push_str(&format!("{ind}  [{name}#{i}]\n"));
            }
            let _ = name;
            render_tree(k, level + 1, m, max_chars, s);
        }
    }
}

// ---------------------------------------------------------------- parça birleştirme

/// Aynı anahtara sahip mesajları chunk alanına göre sıralayıp metinlerini birleştirir.
/// `messages`: Graylog benzeri düz nesneler. Eksik sıra numarası uyarı olarak döner.
pub fn join_chunks(
    messages: &[Value],
    chunk_field: &str,
    key_fields: &[String],
    text_fields: &[String],
) -> Vec<JoinedMessage> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: std::collections::HashMap<String, Vec<(Option<u64>, String)>> =
        Default::default();
    for m in messages {
        let key = key_fields
            .iter()
            .map(|f| field_text(m, f))
            .collect::<Vec<_>>()
            .join("|");
        let chunk = m.get(chunk_field).and_then(|v| match v {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        });
        let text = text_fields
            .iter()
            .map(|f| field_text(m, f))
            .find(|t| !t.is_empty())
            .unwrap_or_default();
        if !groups.contains_key(&key) {
            order.push(key.clone());
        }
        groups.entry(key).or_default().push((chunk, text));
    }
    order
        .into_iter()
        .map(|key| {
            let mut parts = groups.remove(&key).unwrap_or_default();
            parts.sort_by_key(|p| p.0.unwrap_or(0));
            let mut warnings = Vec::new();
            let nums: Vec<u64> = parts.iter().filter_map(|p| p.0).collect();
            if let (Some(&lo), Some(&hi)) = (nums.iter().min(), nums.iter().max()) {
                let missing: Vec<String> = (lo..=hi)
                    .filter(|n| !nums.contains(n))
                    .map(|n| n.to_string())
                    .collect();
                if !missing.is_empty() {
                    warnings.push(format!("eksik parça: {}", missing.join(",")));
                }
                if nums.len() != nums.iter().collect::<BTreeSet<_>>().len() {
                    warnings.push("aynı parça numarası birden çok kez var (aynı anahtarlı ayrı çağrılar karışmış olabilir)".into());
                }
            }
            JoinedMessage {
                key,
                chunks: parts.len(),
                text: parts.into_iter().map(|p| p.1).collect::<String>(),
                warnings,
            }
        })
        .collect()
}

pub struct JoinedMessage {
    pub key: String,
    pub chunks: usize,
    pub text: String,
    pub warnings: Vec<String>,
}

fn field_text(m: &Value, f: &str) -> String {
    m.get(f).map(scalar).unwrap_or_default()
}

// ---------------------------------------------------------------- yerel saklama

/// Mesaj metnini yerelde saklar; AI'a yalnızca kısa bir tutamaç (handle) gider.
/// Dizin: RADAR_PAYLOAD_DIR veya ~/.radar/payloads. 24 saatten eski dosyalar silinir.
pub fn store_dir() -> anyhow::Result<std::path::PathBuf> {
    #[cfg(test)]
    if let Some(dir) = TEST_STORE_DIR.with(|dir| dir.borrow().clone()) {
        return Ok(dir);
    }
    if let Ok(d) = std::env::var("RADAR_PAYLOAD_DIR") {
        return Ok(d.into());
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map_err(|_| anyhow::anyhow!("Kullanıcı ana dizini bulunamadı"))?;
    Ok(std::path::PathBuf::from(home)
        .join(".radar")
        .join("payloads"))
}

// Tests calling the synchronous storage/command APIs get an explicit directory
// scoped to that test thread. Never mutate process-global RADAR_PAYLOAD_DIR:
// parallel tests can otherwise mark/read/prune another test's payloads.
#[cfg(test)]
thread_local! {
    static TEST_STORE_DIR: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct TestStoreDir {
    previous: Option<std::path::PathBuf>,
    dir: tempfile::TempDir,
    // A thread-local override must be restored on its creating thread.
    _not_send: std::marker::PhantomData<std::rc::Rc<()>>,
}

#[cfg(test)]
impl TestStoreDir {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().expect("isolated payload fixture");
        let previous = TEST_STORE_DIR.with(|slot| slot.replace(Some(dir.path().to_owned())));
        Self {
            previous,
            dir,
            _not_send: std::marker::PhantomData,
        }
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        self.dir.path()
    }
}

#[cfg(test)]
impl Drop for TestStoreDir {
    fn drop(&mut self) {
        TEST_STORE_DIR.with(|slot| slot.replace(self.previous.take()));
        // The TempDir removes only this fixture after the override is restored.
    }
}

pub fn store_put(text: &str) -> anyhow::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let dir = store_dir()?;
    std::fs::create_dir_all(&dir)?;
    prune(&dir);
    let digest = Sha256::digest(text.as_bytes());
    let handle: String = std::iter::once('p')
        .chain(digest.iter().take(5).flat_map(|b| {
            let h = format!("{b:02x}");
            h.chars().collect::<Vec<_>>()
        }))
        .collect();
    let path = dir.join(format!("{handle}.txt"));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(&path)?.write_all(text.as_bytes())?;
    let _ = std::fs::remove_file(dir.join(format!("{handle}.nomask")));
    Ok(handle)
}

/// Bu tutamaç için maskeleme kapalı çalıştırıldı (ayar: graylog_chunks.mask).
pub fn store_mark_unmasked(handle: &str) -> anyhow::Result<()> {
    std::fs::write(store_dir()?.join(format!("{handle}.nomask")), b"")?;
    Ok(())
}

pub fn store_unmasked(handle: &str) -> bool {
    let h = handle.trim_start_matches('@');
    h.chars().all(|c| c.is_ascii_alphanumeric())
        && store_dir().is_ok_and(|d| d.join(format!("{h}.nomask")).exists())
}

pub fn store_get(handle: &str) -> anyhow::Result<String> {
    let h = handle.trim_start_matches('@');
    if h.is_empty() || !h.chars().all(|c| c.is_ascii_alphanumeric()) {
        anyhow::bail!("Geçersiz tutamaç: {handle}");
    }
    let path = store_dir()?.join(format!("{h}.txt"));
    std::fs::read_to_string(&path).map_err(|_| {
        anyhow::anyhow!("`{h}` tutamacı bulunamadı (24 saat sonra silinir); yeniden getirin")
    })
}

fn prune(dir: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d.as_secs() > 24 * 3600);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"INFO response: <?xml version="1.0"?><ns:Resp xmlns:ns="u"><ns:Offer id="1"><Price>10.5</Price></ns:Offer><ns:Offer id="2"><Price>11</Price></ns:Offer><Errors><Error><Code>X1</Code></Error></Errors><Pax><Surname>Doe</Surname></Pax></ns:Resp> trailing"#;

    #[test]
    fn finds_xml_with_prefix() {
        let p = extract(XML);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].label, "INFO response");
        assert_eq!(p[0].root.name, "Resp");
    }

    #[test]
    fn outline_collapses_and_flags() {
        let p = extract(XML);
        let o = outline(&p[0].root, 3);
        assert!(o.contains("Offer ×2 [@id] (hepsi aynı yapıda)"), "{o}");
        assert!(o.contains("⚠ Errors"), "{o}");
        assert!(o.contains("Resp/Errors/Error"), "{o}");
    }

    #[test]
    fn select_by_path_and_mask() {
        let p = extract(XML);
        let h = select(&p[0].root, "Offer[1]/Price");
        assert_eq!(h.len(), 1);
        let m = Masker::new(true, None);
        assert_eq!(render_hit(&h[0].1, "Price", &m, 100), "11");
        let s = select(&p[0].root, "**/Surname");
        assert_eq!(render_hit(&s[0].1, "Surname", &m, 100), "***");
        assert_eq!(select(&p[0].root, "Offer/@id").len(), 2);
    }

    #[test]
    fn json_with_label_and_embedded() {
        let t = r#"request body={"a":{"b":[{"c":1},{"c":2}]},"x":"{\"y\":5}"} end"#;
        let p = extract(t);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].label, "request body");
        assert_eq!(select(&p[0].root, "a.b[1].c").len(), 1);
        assert_eq!(select(&p[0].root, "x/y").len(), 1);
    }

    #[test]
    fn suggests_close_names() {
        let p = extract(XML);
        assert!(suggest(&p[0].root, "Ofer").contains(&"Offer".to_string()));
    }

    #[test]
    fn card_numbers_masked() {
        assert_eq!(mask_cards("pan 4111111111111111 ok"), "pan *** ok");
        assert_eq!(mask_cards("id 1234567890123"), "id 1234567890123");
    }

    #[test]
    fn store_round_trip() {
        let dir = TestStoreDir::new();
        assert_eq!(store_dir().unwrap(), dir.path());
        let h = store_put("abc <a>1</a>").unwrap();
        assert!(h.starts_with('p') && h.len() == 11);
        assert_eq!(store_get(&format!("@{h}")).unwrap(), "abc <a>1</a>");
        assert!(store_get("../x").is_err());
    }

    #[test]
    fn parallel_payload_directories_and_mask_markers_are_isolated() {
        use std::{sync::mpsc, time::Duration};
        let (a_tx, a_rx) = mpsc::channel();
        let (b_tx, b_rx) = mpsc::channel();
        std::thread::scope(|scope| {
            let workers: Vec<_> = [(false, a_tx, b_rx), (true, b_tx, a_rx)]
                .into_iter()
                .map(|(unmasked, tx, rx)| {
                    scope.spawn(move || {
                        let dir = TestStoreDir::new();
                        let handle = store_put("same content <R/>").unwrap();
                        if unmasked {
                            store_mark_unmasked(&handle).unwrap();
                        }
                        // Same handle simultaneously in separate fixtures. A
                        // failure in either worker cannot deadlock the test.
                        tx.send(()).unwrap();
                        rx.recv_timeout(Duration::from_secs(5)).unwrap();
                        assert_eq!(store_dir().unwrap(), dir.path());
                        assert_eq!(store_get(&handle).unwrap(), "same content <R/>");
                        assert_eq!(store_unmasked(&handle), unmasked);
                        assert_eq!(
                            dir.path().join(format!("{handle}.nomask")).exists(),
                            unmasked
                        );
                        tx.send(()).unwrap();
                        rx.recv_timeout(Duration::from_secs(5)).unwrap();
                    })
                })
                .collect();
            for worker in workers {
                worker.join().unwrap();
            }
        });
    }

    #[test]
    fn scoped_payload_directory_restores_after_unwind_and_removes_fixture() {
        let outer = TestStoreDir::new();
        let mut inner_path = None;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let inner = TestStoreDir::new();
            inner_path = Some(inner.path().to_owned());
            assert_eq!(store_dir().unwrap(), inner.path());
            panic!("synthetic fixture unwind");
        }));
        assert!(result.is_err());
        assert_eq!(store_dir().unwrap(), outer.path());
        assert!(!inner_path.unwrap().exists());
    }

    #[test]
    fn joins_chunks_and_warns() {
        let msgs: Vec<Value> = serde_json::from_str(
            r#"[{"k":"a","chunkId":1,"m":"B"},{"k":"a","chunkId":0,"m":"A"},{"k":"a","chunkId":3,"m":"D"}]"#,
        )
        .unwrap();
        let j = join_chunks(&msgs, "chunkId", &["k".into()], &["m".into()]);
        assert_eq!(j.len(), 1);
        assert_eq!(j[0].text, "ABD");
        assert!(j[0].warnings[0].contains('2'));
    }
}
