//! Confluence storage XHTML <-> sınırlı Markdown dönüşümü (ayna için).
//!
//! İlke: bir blok yalnızca XHTML -> Markdown -> XHTML gidiş-dönüşü özgün bloğun kanonik
//! biçimiyle birebir aynıysa Markdown olur. Aksi halde `Raw` kalır ve işaretçiyle taşınır.

use anyhow::{anyhow, bail, Result};

// ───────────────────────── XML ağacı ─────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Text(String),
    Elem {
        name: String,
        attrs: Vec<(String, String)>,
        children: Vec<Node>,
    },
}

#[derive(Debug)]
enum Tok {
    Start {
        name: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    },
    End(String),
    Text(String),
    /// CDATA, yorum, işleme yönergesi: ağaca alınmaz, blok ham kalır.
    Opaque,
}

fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                '>' => return Some(i),
                _ => {}
            },
        }
    }
    None
}

fn parse_attrs(body: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '=' {
            i += 1;
        }
        let key: String = chars[start..i].iter().collect();
        if key.is_empty() {
            i += 1;
            continue;
        }
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < chars.len() && chars[i] == '=' {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
                let q = chars[i];
                i += 1;
                let vs = i;
                while i < chars.len() && chars[i] != q {
                    i += 1;
                }
                value = chars[vs..i].iter().collect();
                i += 1;
            } else {
                let vs = i;
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
                value = chars[vs..i].iter().collect();
            }
        }
        attrs.push((key, value));
    }
    attrs
}

fn next_tok(rest: &str) -> Option<(Tok, usize)> {
    if rest.is_empty() {
        return None;
    }
    if let Some(after) = rest.strip_prefix("<![CDATA[") {
        let end = after.find("]]>")?;
        return Some((Tok::Opaque, 9 + end + 3));
    }
    if let Some(after) = rest.strip_prefix("<!--") {
        let end = after.find("-->")?;
        return Some((Tok::Opaque, 4 + end + 3));
    }
    if rest.starts_with("<?") || rest.starts_with("<!") {
        let end = rest.find('>')?;
        return Some((Tok::Opaque, end + 1));
    }
    if let Some(after) = rest.strip_prefix('<') {
        let end = find_tag_end(after)?;
        let raw = &after[..end];
        let consumed = 1 + end + 1;
        if let Some(name) = raw.strip_prefix('/') {
            return Some((Tok::End(name.trim().to_ascii_lowercase()), consumed));
        }
        let self_closing = raw.trim_end().ends_with('/');
        let body = raw.trim_end().trim_end_matches('/').trim();
        let name_end = body.find(char::is_whitespace).unwrap_or(body.len());
        let name = body[..name_end].to_ascii_lowercase();
        if name.is_empty() {
            return None;
        }
        let attrs = parse_attrs(&body[name_end..]);
        return Some((
            Tok::Start {
                name,
                attrs,
                self_closing,
            },
            consumed,
        ));
    }
    let end = rest.find('<').unwrap_or(rest.len());
    Some((Tok::Text(rest[..end].to_string()), end))
}

/// Local diff preflight before recursive rendering. The existing renderer
/// remains unchanged for remote pull/push; only this explicit local read uses
/// these limits. Unparseable or deeply nested input must not reach it.
pub(super) fn bounded_local_render_input(xhtml: &str) -> bool {
    const MAX_DEPTH: usize = 64;
    const MAX_TOKENS: usize = 50_000;
    let mut pos = 0;
    let mut depth = 0usize;
    let mut tokens = 0;
    while pos < xhtml.len() {
        let Some((tok, used)) = next_tok(&xhtml[pos..]) else {
            return false;
        };
        tokens += 1;
        if used == 0 || tokens > MAX_TOKENS {
            return false;
        }
        match tok {
            Tok::Start {
                self_closing: false,
                ..
            } => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return false;
                }
            }
            Tok::End(_) => {
                let Some(next) = depth.checked_sub(1) else {
                    return false;
                };
                depth = next;
            }
            _ => {}
        }
        pos += used;
    }
    depth == 0
}

/// Üst düzey parçalar: `(kaynak, bir_eleman_mi)`. Boşluk dışı düz metin de parça olur.
pub fn split_top_level(xhtml: &str) -> Result<Vec<(String, bool)>> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < xhtml.len() {
        let rest = &xhtml[pos..];
        let (tok, used) = next_tok(rest).ok_or_else(|| anyhow!("XHTML ayrıştırılamadı"))?;
        match tok {
            Tok::Text(t) => {
                if !t.trim().is_empty() {
                    out.push((t, false));
                }
                pos += used;
            }
            Tok::Opaque => {
                out.push((rest[..used].to_string(), false));
                pos += used;
            }
            Tok::End(_) => bail!("Üst düzeyde eşleşmeyen kapanış etiketi"),
            Tok::Start { self_closing, .. } => {
                let mut depth = if self_closing { 0 } else { 1 };
                let mut end = used;
                while depth > 0 {
                    let r = &rest[end..];
                    let (t, u) = next_tok(r).ok_or_else(|| anyhow!("Kapanmamış etiket"))?;
                    match t {
                        Tok::Start { self_closing, .. } => {
                            if !self_closing {
                                depth += 1;
                            }
                        }
                        Tok::End(_) => depth -= 1,
                        _ => {}
                    }
                    end += u;
                }
                out.push((rest[..end].to_string(), true));
                pos += end;
            }
        }
    }
    Ok(out)
}

/// Tek bir elemanı ağaca çevirir; CDATA/yorum içeriyorsa veya bozuksa `None`.
pub fn parse_element(src: &str) -> Option<Node> {
    type Open = (String, Vec<(String, String)>, Vec<Node>);
    let mut stack: Vec<Open> = Vec::new();
    let mut root: Option<Node> = None;
    let mut pos = 0;
    while pos < src.len() {
        let (tok, used) = next_tok(&src[pos..])?;
        pos += used;
        match tok {
            Tok::Opaque => return None,
            Tok::Text(t) => {
                stack.last_mut()?.2.push(Node::Text(t));
            }
            Tok::Start {
                name,
                attrs,
                self_closing,
            } => {
                if self_closing {
                    let node = Node::Elem {
                        name,
                        attrs,
                        children: Vec::new(),
                    };
                    match stack.last_mut() {
                        Some(top) => top.2.push(node),
                        None => root = Some(node),
                    }
                } else {
                    stack.push((name, attrs, Vec::new()));
                }
            }
            Tok::End(name) => {
                let (n, attrs, children) = stack.pop()?;
                if n != name {
                    return None;
                }
                let node = Node::Elem {
                    name: n,
                    attrs,
                    children,
                };
                match stack.last_mut() {
                    Some(top) => top.2.push(node),
                    None => root = Some(node),
                }
            }
        }
    }
    if stack.is_empty() {
        root
    } else {
        None
    }
}

// ───────────────────────── Varlıklar ─────────────────────────

pub fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub fn encode_entities(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

// ───────────────────────── Kanonik biçim ─────────────────────────

fn is_block_container(name: &str) -> bool {
    matches!(
        name,
        "ul" | "ol" | "table" | "tbody" | "thead" | "tr" | "blockquote"
    )
}

fn canon_name(name: &str) -> &str {
    match name {
        "b" => "strong",
        "i" => "em",
        other => other,
    }
}

fn canon(node: &Node, out: &mut String) {
    match node {
        Node::Text(t) => out.push_str(&encode_entities(&decode_entities(t))),
        Node::Elem {
            name,
            attrs,
            children,
        } => {
            let name = canon_name(name);
            out.push('<');
            out.push_str(name);
            let mut sorted = attrs.clone();
            sorted.sort();
            for (k, v) in &sorted {
                out.push_str(&format!(
                    " {k}=\"{}\"",
                    encode_entities(&decode_entities(v))
                ));
            }
            let kids: Vec<&Node> = if is_block_container(name) {
                children
                    .iter()
                    .filter(|c| !matches!(c, Node::Text(t) if t.trim().is_empty()))
                    .collect()
            } else {
                children.iter().collect()
            };
            // Hücre içindeki tek <p>, hücrenin kendisiyle eşdeğer sayılır.
            if matches!(name, "td" | "th") {
                if let [Node::Elem {
                    name: pn,
                    attrs: pa,
                    children: pc,
                }] = kids.as_slice()
                {
                    if pn == "p" && pa.is_empty() {
                        out.push('>');
                        for c in pc {
                            canon(c, out);
                        }
                        out.push_str(&format!("</{name}>"));
                        return;
                    }
                }
            }
            if kids.is_empty() {
                out.push_str("/>");
            } else {
                out.push('>');
                for c in kids {
                    canon(c, out);
                }
                out.push_str(&format!("</{name}>"));
            }
        }
    }
}

pub fn canonical(xhtml: &str) -> Option<String> {
    let node = parse_element(xhtml)?;
    let mut out = String::new();
    canon(&node, &mut out);
    Some(out)
}

// ───────────────────────── XHTML -> Markdown ─────────────────────────

fn plain_text_ok(decoded: &str, in_table: bool) -> bool {
    if decoded.contains(['*', '`', '[', ']', '\\', '\n', '\r', '\u{a0}']) {
        return false;
    }
    if in_table && decoded.contains('|') {
        return false;
    }
    if decoded.contains("<!--") || decoded.contains("-->") {
        return false;
    }
    true
}

#[derive(Clone, Copy)]
struct InlineCtx {
    in_table: bool,
    allow_br: bool,
}

fn inline_md(children: &[Node], ctx: InlineCtx, out: &mut String) -> Option<()> {
    for child in children {
        match child {
            Node::Text(t) => {
                let d = decode_entities(t);
                if encode_entities(&d) != *t || !plain_text_ok(&d, ctx.in_table) {
                    return None;
                }
                out.push_str(&d);
            }
            Node::Elem {
                name,
                attrs,
                children,
            } => match name.as_str() {
                "strong" | "b" if attrs.is_empty() => {
                    out.push_str("**");
                    inline_md(children, ctx, out)?;
                    out.push_str("**");
                }
                "em" | "i" if attrs.is_empty() => {
                    out.push('*');
                    inline_md(children, ctx, out)?;
                    out.push('*');
                }
                "code" if attrs.is_empty() => {
                    let [Node::Text(t)] = children.as_slice() else {
                        return None;
                    };
                    let d = decode_entities(t);
                    if encode_entities(&d) != *t
                        || d.contains(['`', '\n', '\r'])
                        || d.is_empty()
                        || (ctx.in_table && d.contains('|'))
                    {
                        return None;
                    }
                    out.push('`');
                    out.push_str(&d);
                    out.push('`');
                }
                "a" if attrs.len() == 1 && attrs[0].0 == "href" => {
                    let href = decode_entities(&attrs[0].1);
                    if href.is_empty() || href.contains([')', ' ', '(', '\n', '|']) {
                        return None;
                    }
                    out.push('[');
                    inline_md(children, ctx, out)?;
                    out.push_str("](");
                    out.push_str(&href);
                    out.push(')');
                }
                "br" if attrs.is_empty() && children.is_empty() && ctx.allow_br => {
                    out.push_str("\\\n");
                }
                _ => return None,
            },
        }
    }
    Some(())
}

fn first_line_is_block_like(s: &str) -> bool {
    let t = s.trim_start();
    t.starts_with('#')
        || t.starts_with("- ")
        || t.starts_with("> ")
        || t.starts_with('|')
        || t.starts_with("```")
        || t == "---"
        || t.starts_with("<!--")
        || starts_with_ordered(t)
}

fn starts_with_ordered(t: &str) -> bool {
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    digits > 0 && t[digits..].starts_with(". ")
}

fn list_md(node: &Node, level: usize, out: &mut Vec<String>) -> Option<()> {
    let Node::Elem {
        name,
        attrs,
        children,
    } = node
    else {
        return None;
    };
    if !attrs.is_empty() {
        return None;
    }
    let ordered = name == "ol";
    let mut n = 0;
    for child in children {
        match child {
            Node::Text(t) if t.trim().is_empty() => {}
            Node::Elem {
                name: li,
                attrs,
                children: li_children,
            } if li == "li" && attrs.is_empty() => {
                n += 1;
                let mut text = String::new();
                let mut nested = Vec::new();
                for part in li_children {
                    match part {
                        Node::Elem { name, .. } if name == "ul" || name == "ol" => {
                            nested.push(part)
                        }
                        other => {
                            if !nested.is_empty() {
                                return None;
                            }
                            inline_md(
                                std::slice::from_ref(other),
                                InlineCtx {
                                    in_table: false,
                                    allow_br: false,
                                },
                                &mut text,
                            )?;
                        }
                    }
                }
                if text.trim().is_empty() || first_line_is_block_like(&text) {
                    return None;
                }
                let marker = if ordered {
                    format!("{n}. ")
                } else {
                    "- ".to_string()
                };
                out.push(format!("{}{}{}", "  ".repeat(level), marker, text));
                for sub in nested {
                    list_md(sub, level + 1, out)?;
                }
            }
            _ => return None,
        }
    }
    if n == 0 {
        return None;
    }
    Some(())
}

fn table_md(node: &Node) -> Option<String> {
    let Node::Elem {
        attrs, children, ..
    } = node
    else {
        return None;
    };
    if !attrs.is_empty() {
        return None;
    }
    let elems: Vec<&Node> = children
        .iter()
        .filter(|c| !matches!(c, Node::Text(t) if t.trim().is_empty()))
        .collect();
    let [Node::Elem {
        name,
        attrs,
        children: body,
    }] = elems.as_slice()
    else {
        return None;
    };
    if name != "tbody" || !attrs.is_empty() {
        return None;
    }
    let mut rows: Vec<(bool, Vec<String>)> = Vec::new();
    for row in body {
        match row {
            Node::Text(t) if t.trim().is_empty() => {}
            Node::Elem {
                name,
                attrs,
                children,
            } if name == "tr" && attrs.is_empty() => {
                let mut header: Option<bool> = None;
                let mut cells = Vec::new();
                for cell in children {
                    match cell {
                        Node::Text(t) if t.trim().is_empty() => {}
                        Node::Elem {
                            name,
                            attrs,
                            children,
                        } if (name == "td" || name == "th") && attrs.is_empty() => {
                            let is_h = name == "th";
                            if header.is_some_and(|h| h != is_h) {
                                return None;
                            }
                            header = Some(is_h);
                            let inner: &[Node] = match children.as_slice() {
                                [Node::Elem {
                                    name: pn,
                                    attrs: pa,
                                    children: pc,
                                }] if pn == "p" && pa.is_empty() => pc,
                                other => other,
                            };
                            let mut text = String::new();
                            inline_md(
                                inner,
                                InlineCtx {
                                    in_table: true,
                                    allow_br: false,
                                },
                                &mut text,
                            )?;
                            if text.trim() != text {
                                return None;
                            }
                            cells.push(text);
                        }
                        _ => return None,
                    }
                }
                if cells.is_empty() {
                    return None;
                }
                rows.push((header.unwrap_or(false), cells));
            }
            _ => return None,
        }
    }
    let (first, rest) = rows.split_first()?;
    if !first.0 || rest.iter().any(|r| r.0) {
        return None;
    }
    let width = first.1.len();
    if rest.iter().any(|r| r.1.len() != width) {
        return None;
    }
    let mut lines = Vec::new();
    lines.push(format!("| {} |", first.1.join(" | ")));
    lines.push(format!("|{}|", vec![" --- "; width].join("|")));
    for r in rest {
        lines.push(format!("| {} |", r.1.join(" | ")));
    }
    Some(lines.join("\n"))
}

/// Tek bir üst düzey eleman için Markdown üretir (gidiş-dönüş doğrulaması çağıranda).
fn element_md(node: &Node) -> Option<String> {
    let Node::Elem {
        name,
        attrs,
        children,
    } = node
    else {
        return None;
    };
    match name.as_str() {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if attrs.is_empty() => {
            let level: usize = name[1..].parse().ok()?;
            let mut text = String::new();
            inline_md(
                children,
                InlineCtx {
                    in_table: false,
                    allow_br: false,
                },
                &mut text,
            )?;
            if text.trim().is_empty() || text.trim() != text {
                return None;
            }
            Some(format!("{} {}", "#".repeat(level), text))
        }
        "p" if attrs.is_empty() => {
            let mut text = String::new();
            inline_md(
                children,
                InlineCtx {
                    in_table: false,
                    allow_br: true,
                },
                &mut text,
            )?;
            if text.trim().is_empty() || text.trim() != text || first_line_is_block_like(&text) {
                return None;
            }
            Some(text)
        }
        "ul" | "ol" => {
            let mut lines = Vec::new();
            list_md(node, 0, &mut lines)?;
            Some(lines.join("\n"))
        }
        "blockquote" if attrs.is_empty() => {
            let kids: Vec<&Node> = children
                .iter()
                .filter(|c| !matches!(c, Node::Text(t) if t.trim().is_empty()))
                .collect();
            let [Node::Elem {
                name: pn,
                attrs: pa,
                children: pc,
            }] = kids.as_slice()
            else {
                return None;
            };
            if pn != "p" || !pa.is_empty() {
                return None;
            }
            let mut text = String::new();
            inline_md(
                pc,
                InlineCtx {
                    in_table: false,
                    allow_br: false,
                },
                &mut text,
            )?;
            if text.trim().is_empty() || text.trim() != text {
                return None;
            }
            Some(format!("> {text}"))
        }
        "hr" if attrs.is_empty() && children.is_empty() => Some("---".to_string()),
        "pre" if attrs.is_empty() => {
            let [Node::Text(t)] = children.as_slice() else {
                return None;
            };
            let d = decode_entities(t);
            if d.contains("```") || d.is_empty() || d.ends_with('\n') || d.starts_with('\n') {
                return None;
            }
            Some(format!("```\n{d}\n```"))
        }
        "table" => table_md(node),
        _ => None,
    }
}

pub enum Block {
    Md(String),
    Raw(String),
    /// Süslemeli (class, colgroup vb.) ama içeriği markdown'a çevrilebilen tablo:
    /// (markdown, özgün XHTML şablonu).
    Tpl(String, String),
}

/// Üst düzey XHTML parçasını Markdown veya ham bloğa çevirir.
pub fn classify_block(src: &str, is_element: bool) -> Block {
    classify_inner(src, is_element, true)
}

fn classify_inner(src: &str, is_element: bool, allow_tpl: bool) -> Block {
    if !is_element {
        return Block::Raw(src.to_string());
    }
    let Some(node) = parse_element(src) else {
        return Block::Raw(src.to_string());
    };
    let Some(md) = element_md(&node) else {
        // Süslemeli tablo: süsleri soyup yeniden dene; şablon push'ta geri uygulanır.
        if allow_tpl && matches!(&node, Node::Elem { name, .. } if name == "table") {
            if let Some(stripped) = strip_table(&node) {
                let mut plain = String::new();
                ser(&stripped, &mut plain);
                if let Block::Md(md) = classify_inner(&plain, true, false) {
                    return Block::Tpl(md, src.to_string());
                }
            }
        }
        return Block::Raw(src.to_string());
    };
    // Gidiş-dönüş: üretilen XHTML özgün bloğun kanonik biçimiyle aynı olmalı.
    let back = match md_to_xhtml_blocks(&md) {
        Ok(items) if items.len() == 1 => match &items[0] {
            MdItem::Xhtml(x) => x.clone(),
            MdItem::Raw(_) | MdItem::Tpl(..) => return Block::Raw(src.to_string()),
        },
        _ => return Block::Raw(src.to_string()),
    };
    match (canonical(src), canonical(&back)) {
        (Some(a), Some(b)) if a == b => Block::Md(md),
        _ => Block::Raw(src.to_string()),
    }
}

// ───────────────────────── Markdown -> XHTML ─────────────────────────

// ───────────────────────── Tablo şablonları ─────────────────────────

/// Düğümü ham haliyle (metin olduğu gibi) serileştirir.
pub fn ser(node: &Node, out: &mut String) {
    match node {
        Node::Text(t) => out.push_str(t),
        Node::Elem {
            name,
            attrs,
            children,
        } => {
            out.push('<');
            out.push_str(name);
            for (k, v) in attrs {
                out.push_str(&format!(" {k}=\"{v}\""));
            }
            if children.is_empty() {
                out.push_str(" />");
            } else {
                out.push('>');
                for c in children {
                    ser(c, out);
                }
                out.push_str(&format!("</{name}>"));
            }
        }
    }
}

/// table/tbody/tr/td/th özniteliklerini ve colgroup'u atar.
fn strip_table(node: &Node) -> Option<Node> {
    let Node::Elem { name, children, .. } = node else {
        return Some(node.clone());
    };
    match name.as_str() {
        "table" | "tbody" | "tr" | "td" | "th" => {
            let kids = children
                .iter()
                .filter(|c| !matches!(c, Node::Elem { name, .. } if name == "colgroup"))
                .map(strip_table)
                .collect::<Option<Vec<_>>>()?;
            Some(Node::Elem {
                name: name.clone(),
                attrs: Vec::new(),
                children: kids,
            })
        }
        _ => Some(node.clone()),
    }
}

fn elems(children: &[Node]) -> Vec<&Node> {
    children
        .iter()
        .filter(|c| matches!(c, Node::Elem { .. }))
        .collect()
}

/// Yeni (süssüz) tabloya şablondaki öznitelikleri ve colgroup'u konum eşlemesiyle uygular.
pub fn decorate_table(template_src: &str, new_xhtml: &str) -> Result<String> {
    let tpl = parse_element(template_src).ok_or_else(|| anyhow!("Tablo şablonu çözülemedi"))?;
    let mut new = parse_element(new_xhtml).ok_or_else(|| anyhow!("Tablo üretilemedi"))?;
    let (
        Node::Elem {
            attrs: t_attrs,
            children: t_kids,
            ..
        },
        Node::Elem {
            attrs: n_attrs,
            children: n_kids,
            ..
        },
    ) = (&tpl, &mut new)
    else {
        bail!("Tablo şablonu geçersiz");
    };
    *n_attrs = t_attrs.clone();
    let colgroup = t_kids
        .iter()
        .find(|c| matches!(c, Node::Elem { name, .. } if name == "colgroup"))
        .cloned();
    let t_tbody = elems(t_kids)
        .into_iter()
        .find(|c| matches!(c, Node::Elem { name, .. } if name == "tbody"));
    if let (
        Some(Node::Elem {
            attrs: tb_attrs,
            children: tb_kids,
            ..
        }),
        Some(Node::Elem {
            attrs: nb_attrs,
            children: nb_kids,
            ..
        }),
    ) = (
        t_tbody,
        n_kids
            .iter_mut()
            .find(|c| matches!(c, Node::Elem { name, .. } if name == "tbody")),
    ) {
        *nb_attrs = tb_attrs.clone();
        let t_rows: Vec<&Node> = elems(tb_kids)
            .into_iter()
            .filter(|c| matches!(c, Node::Elem { name, .. } if name == "tr"))
            .collect();
        let mut ri = 0;
        for row in nb_kids.iter_mut() {
            let Node::Elem {
                name,
                attrs: r_attrs,
                children: cells,
            } = row
            else {
                continue;
            };
            if name != "tr" {
                continue;
            }
            if let Some(Node::Elem {
                attrs: tr_attrs,
                children: tr_cells,
                ..
            }) = t_rows.get(ri)
            {
                *r_attrs = tr_attrs.clone();
                let t_cells = elems(tr_cells);
                let mut ci = 0;
                for cell in cells.iter_mut() {
                    if let Node::Elem { attrs: c_attrs, .. } = cell {
                        if let Some(Node::Elem { attrs: ta, .. }) = t_cells.get(ci) {
                            *c_attrs = ta.clone();
                        }
                        ci += 1;
                    }
                }
            }
            ri += 1;
        }
    }
    if let Some(cg) = colgroup {
        n_kids.insert(0, cg);
    }
    let mut out = String::new();
    ser(&new, &mut out);
    Ok(out)
}

#[derive(Debug, PartialEq)]
pub enum MdItem {
    Xhtml(String),
    /// `<!-- radar:tpl ID -->` işaretçisinin izlediği tablo
    Tpl(String, String),
    /// `<!-- radar:raw ID ... -->` işaretçisi
    Raw(String),
}

pub fn raw_marker(id: &str, preview: &str) -> String {
    if preview.is_empty() {
        format!("<!-- radar:raw {id} -->")
    } else {
        format!("<!-- radar:raw {id} | {preview} -->")
    }
}

fn parse_tpl_marker(line: &str) -> Option<String> {
    marker_id(line, "<!-- radar:tpl ")
}

fn parse_raw_marker(line: &str) -> Option<String> {
    marker_id(line, "<!-- radar:raw ")
}

pub fn tpl_marker(id: &str) -> String {
    format!("<!-- radar:tpl {id} -->")
}

fn marker_id(line: &str, prefix: &str) -> Option<String> {
    let inner = line
        .trim()
        .strip_prefix(prefix)?
        .strip_suffix("-->")?
        .trim();
    let id = inner.split([' ', '|']).next()?.trim();
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

/// Satır içi Markdown -> XHTML.
pub fn inline_to_xhtml(s: &str) -> Result<String> {
    let chars: Vec<char> = s.chars().collect();
    let (out, _) = inline_parse(&chars, 0, None)?;
    Ok(out)
}

fn inline_parse(chars: &[char], mut i: usize, until: Option<&str>) -> Result<(String, usize)> {
    let mut out = String::new();
    let mut text = String::new();
    let flush = |text: &mut String, out: &mut String| {
        if !text.is_empty() {
            out.push_str(&encode_entities(text));
            text.clear();
        }
    };
    while i < chars.len() {
        let c = chars[i];
        let two: String = chars[i..chars.len().min(i + 2)].iter().collect();
        if let Some(end) = until {
            if end == "**" && two == "**" {
                flush(&mut text, &mut out);
                return Ok((out, i + 2));
            }
            if end == "*" && c == '*' {
                flush(&mut text, &mut out);
                return Ok((out, i + 1));
            }
            if end == "]" && c == ']' {
                flush(&mut text, &mut out);
                return Ok((out, i + 1));
            }
        }
        match c {
            '\\' if i + 1 < chars.len() && chars[i + 1] == '\n' => {
                flush(&mut text, &mut out);
                out.push_str("<br />");
                i += 2;
            }
            '\\' => bail!("Geçersiz ters eğik çizgi (yalnızca satır sonunda kullanılır)"),
            '*' if two == "**" => {
                flush(&mut text, &mut out);
                let (inner, next) = inline_parse(chars, i + 2, Some("**"))
                    .map_err(|_| anyhow!("Kapanmamış ** (kalın)"))?;
                if next > chars.len() || !chars[..next].ends_with(&['*', '*']) {
                    bail!("Kapanmamış ** (kalın)");
                }
                out.push_str(&format!("<strong>{inner}</strong>"));
                i = next;
            }
            '*' => {
                flush(&mut text, &mut out);
                let (inner, next) = inline_parse(chars, i + 1, Some("*"))
                    .map_err(|_| anyhow!("Kapanmamış * (italik)"))?;
                if next == 0 || chars.get(next - 1) != Some(&'*') || next <= i + 1 {
                    bail!("Kapanmamış * (italik)");
                }
                out.push_str(&format!("<em>{inner}</em>"));
                i = next;
            }
            '`' => {
                flush(&mut text, &mut out);
                let rest = &chars[i + 1..];
                let end = rest
                    .iter()
                    .position(|&x| x == '`')
                    .ok_or_else(|| anyhow!("Kapanmamış ` (kod)"))?;
                let code: String = rest[..end].iter().collect();
                out.push_str(&format!("<code>{}</code>", encode_entities(&code)));
                i += end + 2;
            }
            '[' => {
                flush(&mut text, &mut out);
                let (inner, next) = inline_parse(chars, i + 1, Some("]"))
                    .map_err(|_| anyhow!("Kapanmamış [ (bağlantı)"))?;
                if next == 0 || chars.get(next - 1) != Some(&']') {
                    bail!("Kapanmamış [ (bağlantı)");
                }
                if chars.get(next) != Some(&'(') {
                    bail!("Bağlantı metninden sonra (url) bekleniyordu");
                }
                let rest = &chars[next + 1..];
                let end = rest
                    .iter()
                    .position(|&x| x == ')')
                    .ok_or_else(|| anyhow!("Kapanmamış ( (bağlantı adresi)"))?;
                let href: String = rest[..end].iter().collect();
                out.push_str(&format!("<a href=\"{}\">{inner}</a>", encode_attr(&href)));
                i = next + 1 + end + 1;
            }
            ']' => bail!("Eşleşmeyen ]"),
            _ => {
                text.push(c);
                i += 1;
            }
        }
    }
    if until.is_some() {
        bail!("Kapanmamış biçim işareti");
    }
    flush(&mut text, &mut out);
    Ok((out, i))
}

fn encode_attr(s: &str) -> String {
    encode_entities(s).replace('"', "&quot;")
}

fn is_list_line(line: &str) -> Option<(usize, bool, &str)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[indent..];
    if let Some(t) = rest.strip_prefix("- ") {
        return Some((indent, false, t));
    }
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && rest[digits..].starts_with(". ") {
        return Some((indent, true, &rest[digits + 2..]));
    }
    None
}

struct ListItem {
    text: String,
    children: Vec<ListLevel>,
}
struct ListLevel {
    ordered: bool,
    items: Vec<ListItem>,
}

fn build_list(lines: &[&str]) -> Result<ListLevel> {
    fn parse_level(
        lines: &[(usize, bool, String)],
        pos: &mut usize,
        level: usize,
    ) -> Result<ListLevel> {
        let ordered = lines[*pos].1;
        let mut items: Vec<ListItem> = Vec::new();
        while *pos < lines.len() {
            let (indent, ord, text) = &lines[*pos];
            if indent % 2 != 0 {
                bail!("Liste girintisi 2 boşluk katları olmalı: '{text}'");
            }
            let lvl = indent / 2;
            if lvl < level {
                break;
            }
            if lvl > level {
                let last = items
                    .last_mut()
                    .ok_or_else(|| anyhow!("Liste girintisi üst öğesiz: '{text}'"))?;
                if lvl != level + 1 {
                    bail!("Liste girintisi bir seviyeden fazla atlıyor: '{text}'");
                }
                last.children.push(parse_level(lines, pos, level + 1)?);
                continue;
            }
            if *ord != ordered {
                bail!("Aynı seviyede numaralı ve madde işaretli liste karışmış: '{text}'");
            }
            items.push(ListItem {
                text: text.clone(),
                children: Vec::new(),
            });
            *pos += 1;
        }
        Ok(ListLevel { ordered, items })
    }
    let parsed: Vec<(usize, bool, String)> = lines
        .iter()
        .map(|l| {
            let (i, o, t) = is_list_line(l).expect("liste satırı");
            (i, o, t.to_string())
        })
        .collect();
    let mut pos = 0;
    let level = parse_level(&parsed, &mut pos, 0)?;
    if pos != parsed.len() {
        bail!("Liste yapısı çözülemedi");
    }
    Ok(level)
}

fn list_xhtml(level: &ListLevel) -> Result<String> {
    let tag = if level.ordered { "ol" } else { "ul" };
    let mut out = format!("<{tag}>");
    for item in &level.items {
        out.push_str("<li>");
        out.push_str(&inline_to_xhtml(&item.text)?);
        for child in &item.children {
            out.push_str(&list_xhtml(child)?);
        }
        out.push_str("</li>");
    }
    out.push_str(&format!("</{tag}>"));
    Ok(out)
}

fn split_row(line: &str) -> Result<Vec<String>> {
    let t = line.trim();
    let inner = t
        .strip_prefix('|')
        .and_then(|x| x.strip_suffix('|'))
        .ok_or_else(|| anyhow!("Tablo satırı | ile başlayıp bitmeli: '{line}'"))?;
    Ok(inner.split('|').map(|c| c.trim().to_string()).collect())
}

fn table_xhtml(lines: &[&str]) -> Result<String> {
    if lines.len() < 2 {
        bail!("Tablo en az başlık ve ayırıcı satırı içermeli");
    }
    let header = split_row(lines[0])?;
    let sep = split_row(lines[1])?;
    if sep.len() != header.len()
        || sep
            .iter()
            .any(|c| !c.chars().all(|ch| ch == '-' || ch == ':') || c.is_empty())
    {
        bail!("Tablo ayırıcı satırı (| --- | --- |) geçersiz");
    }
    let mut out = String::from("<table><tbody><tr>");
    for h in &header {
        out.push_str(&format!("<th>{}</th>", inline_to_xhtml(h)?));
    }
    out.push_str("</tr>");
    for line in &lines[2..] {
        let cells = split_row(line)?;
        if cells.len() != header.len() {
            bail!("Tablo satırında hücre sayısı başlıkla uyuşmuyor: '{line}'");
        }
        out.push_str("<tr>");
        for c in &cells {
            out.push_str(&format!("<td>{}</td>", inline_to_xhtml(c)?));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table>");
    Ok(out)
}

/// Gövde Markdown'unu bloklara ayırıp XHTML üretir. Hatalarda satır numarası verir.
pub fn md_to_xhtml_blocks(md: &str) -> Result<Vec<MdItem>> {
    let lines: Vec<&str> = md.lines().collect();
    let mut items = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let at = |e: anyhow::Error| anyhow!("page.md satır ~{}: {e:#}", i + 1);
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        if let Some(id) = parse_raw_marker(line) {
            items.push(MdItem::Raw(id));
            i += 1;
            continue;
        }
        if let Some(id) = parse_tpl_marker(line) {
            let mut j = i + 1;
            while j < lines.len() && lines[j].trim().is_empty() {
                j += 1;
            }
            let mut k = j;
            while k < lines.len() && lines[k].trim_start().starts_with('|') {
                k += 1;
            }
            if k == j {
                return Err(at(anyhow!(
                    "radar:tpl işaretçisinden sonra tablo bekleniyordu"
                )));
            }
            items.push(MdItem::Tpl(id, table_xhtml(&lines[j..k]).map_err(at)?));
            i = k;
            continue;
        }
        if line.trim_start().starts_with("<!--") {
            return Err(at(anyhow!(
                "Tanınmayan yorum satırı; yalnızca radar:raw işaretçileri kullanılabilir"
            )));
        }
        if let Some(rest) = line.strip_prefix("```") {
            if !rest.trim().is_empty() {
                return Err(at(anyhow!("Kod bloğu dil etiketi desteklenmiyor")));
            }
            let mut body = Vec::new();
            let mut j = i + 1;
            let mut closed = false;
            while j < lines.len() {
                if lines[j] == "```" {
                    closed = true;
                    break;
                }
                body.push(lines[j]);
                j += 1;
            }
            if !closed {
                return Err(at(anyhow!("Kapanmamış ``` kod bloğu")));
            }
            items.push(MdItem::Xhtml(format!(
                "<pre>{}</pre>",
                encode_entities(&body.join("\n"))
            )));
            i = j + 1;
            continue;
        }
        if line == "---" {
            items.push(MdItem::Xhtml("<hr />".to_string()));
            i += 1;
            continue;
        }
        let hashes = line.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
            let text = line[hashes + 1..].trim();
            let x = inline_to_xhtml(text).map_err(at)?;
            items.push(MdItem::Xhtml(format!("<h{hashes}>{x}</h{hashes}>")));
            i += 1;
            continue;
        }
        if let Some(text) = line.strip_prefix("> ") {
            if lines.get(i + 1).is_some_and(|l| l.starts_with('>')) {
                return Err(at(anyhow!(
                    "Çok satırlı alıntı desteklenmiyor; tek satır kullanın"
                )));
            }
            let x = inline_to_xhtml(text).map_err(at)?;
            items.push(MdItem::Xhtml(format!(
                "<blockquote><p>{x}</p></blockquote>"
            )));
            i += 1;
            continue;
        }
        if line.trim_start().starts_with('|') {
            let mut j = i;
            while j < lines.len() && lines[j].trim_start().starts_with('|') {
                j += 1;
            }
            items.push(MdItem::Xhtml(table_xhtml(&lines[i..j]).map_err(at)?));
            i = j;
            continue;
        }
        if is_list_line(line).is_some() {
            let mut j = i;
            while j < lines.len() && is_list_line(lines[j]).is_some() {
                j += 1;
            }
            let level = build_list(&lines[i..j]).map_err(at)?;
            items.push(MdItem::Xhtml(list_xhtml(&level).map_err(at)?));
            i = j;
            continue;
        }
        // Paragraf: boş satıra kadar; satır sonu ters eğik çizgi = <br />.
        let mut j = i;
        let mut buf = String::new();
        while j < lines.len() {
            let l = lines[j];
            if l.trim().is_empty() {
                break;
            }
            if j > i
                && (parse_raw_marker(l).is_some()
                    || parse_tpl_marker(l).is_some()
                    || l.starts_with("```")
                    || l.starts_with('#')
                    || l.trim_start().starts_with('|')
                    || is_list_line(l).is_some()
                    || l.starts_with("> ")
                    || l == "---")
            {
                break;
            }
            if let Some(stripped) = l.strip_suffix('\\') {
                buf.push_str(stripped);
                buf.push_str("\\\n");
            } else {
                buf.push_str(l);
                if j + 1 < lines.len() && !lines[j + 1].trim().is_empty() {
                    buf.push(' ');
                }
            }
            j += 1;
        }
        let x = inline_to_xhtml(buf.trim_end()).map_err(at)?;
        items.push(MdItem::Xhtml(format!("<p>{x}</p>")));
        i = j;
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md_of(x: &str) -> Option<String> {
        match classify_block(x, true) {
            Block::Md(m) => Some(m),
            Block::Raw(_) | Block::Tpl(..) => None,
        }
    }

    #[test]
    fn simple_blocks_round_trip() {
        assert_eq!(md_of("<h2>Başlık</h2>").unwrap(), "## Başlık");
        assert_eq!(
            md_of("<p>Merhaba <strong>dünya</strong> ve <a href=\"https://x.test/a\">bağ</a>.</p>")
                .unwrap(),
            "Merhaba **dünya** ve [bağ](https://x.test/a)."
        );
        assert_eq!(
            md_of("<ul><li>bir<ul><li>iç</li></ul></li><li>iki</li></ul>").unwrap(),
            "- bir\n  - iç\n- iki"
        );
        assert_eq!(
            md_of("<ol><li>a</li><li>b</li></ol>").unwrap(),
            "1. a\n2. b"
        );
        assert_eq!(md_of("<hr />").unwrap(), "---");
        assert_eq!(
            md_of("<pre>a &lt; b\nc</pre>").unwrap(),
            "```\na < b\nc\n```"
        );
    }

    #[test]
    fn tables_round_trip_with_paragraph_cells() {
        let x = "<table><tbody><tr><th><p>Ad</p></th><th>Değer</th></tr><tr><td><p>x</p></td><td>1</td></tr></tbody></table>";
        let md = md_of(x).unwrap();
        assert_eq!(md, "| Ad | Değer |\n| --- | --- |\n| x | 1 |");
    }

    #[test]
    fn unsafe_blocks_stay_raw() {
        assert!(md_of("<p style=\"color:red\">x</p>").is_none());
        assert!(md_of("<p>a *yıldız* b</p>").is_none());
        assert!(md_of("<p>a<ac:link><ri:page ri:content-title=\"X\"/></ac:link></p>").is_none());
        assert!(md_of("<ac:structured-macro ac:name=\"code\"><ac:plain-text-body><![CDATA[x]]></ac:plain-text-body></ac:structured-macro>").is_none());
        assert!(md_of("<p>x&nbsp;y</p>").is_none());
        assert!(md_of("<p></p>").is_none());
        assert!(md_of("<table><tbody><tr><td>a</td></tr></tbody></table>").is_none());
    }

    #[test]
    fn decorated_tables_become_templates_and_keep_decorations() {
        let x = "<table class=\"confluenceTable\"><colgroup><col style=\"width: 50%\"/><col/></colgroup><tbody><tr><th class=\"h\">Ad</th><th>Değer</th></tr><tr><td class=\"c\">x</td><td>1</td></tr></tbody></table>";
        let Block::Tpl(md, tpl) = classify_block(x, true) else {
            panic!("şablon bekleniyordu");
        };
        assert_eq!(md, "| Ad | Değer |\n| --- | --- |\n| x | 1 |");
        let edited = "| Ad | Değer |\n| --- | --- |\n| y | 2 |\n| z | 3 |";
        let items = md_to_xhtml_blocks(&format!("{}\n{edited}", tpl_marker("T1"))).unwrap();
        let MdItem::Tpl(id, table) = &items[0] else {
            panic!()
        };
        assert_eq!(id, "T1");
        let out = decorate_table(&tpl, table).unwrap();
        assert!(out.starts_with("<table class=\"confluenceTable\"><colgroup>"));
        assert!(out.contains("<th class=\"h\">Ad</th>"));
        assert!(out.contains("<td class=\"c\">y</td><td>2</td>"));
        assert!(out.contains("<td>z</td><td>3</td>"));
    }

    #[test]
    fn splits_top_level_with_nesting_and_macros() {
        let x = "<h1>A</h1>\n<p>x</p><ac:structured-macro ac:name=\"info\"><ac:rich-text-body><p>i</p></ac:rich-text-body></ac:structured-macro><p/>";
        let parts = split_top_level(x).unwrap();
        assert_eq!(parts.len(), 4);
        assert!(parts[2].0.starts_with("<ac:structured-macro"));
        assert!(parts[2].0.ends_with("</ac:structured-macro>"));
    }

    #[test]
    fn markdown_to_xhtml_parses_blocks_and_markers() {
        let md = "# T\n\nMetin **kalın** `kod`\\\nikinci\n\n<!-- radar:raw R1 | makro -->\n\n- a\n  1. b\n\n> alıntı";
        let items = md_to_xhtml_blocks(md).unwrap();
        assert_eq!(items[0], MdItem::Xhtml("<h1>T</h1>".into()));
        assert_eq!(
            items[1],
            MdItem::Xhtml(
                "<p>Metin <strong>kalın</strong> <code>kod</code><br />ikinci</p>".into()
            )
        );
        assert_eq!(items[2], MdItem::Raw("R1".into()));
        assert_eq!(
            items[3],
            MdItem::Xhtml("<ul><li>a<ol><li>b</li></ol></li></ul>".into())
        );
    }

    #[test]
    fn markdown_errors_carry_line_and_reason() {
        assert!(md_to_xhtml_blocks("a **b")
            .unwrap_err()
            .to_string()
            .contains("satır"));
        assert!(md_to_xhtml_blocks("<!-- gizli -->").is_err());
        assert!(md_to_xhtml_blocks("```\nx").is_err());
    }
}
