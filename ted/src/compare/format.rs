//! Reading and editing `.yml` / `.yaml` / `.properties` config files.
//!
//! Reading flattens every file into leaves keyed by a display path
//! (`spring.datasource.url`, `list[0].name`). Writing is line based, so
//! comments, ordering and formatting of untouched keys stay as they are.

use anyhow::{Context, Result, bail};
use saphyr::{LoadableYamlNode, MarkedYaml, Scalar, YamlData};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Yaml,
    Properties,
}

impl Format {
    pub fn of(path: &std::path::Path) -> Self {
        match path.extension().and_then(|e| e.to_str()) {
            Some(ext) if ext.eq_ignore_ascii_case("properties") => Self::Properties,
            _ => Self::Yaml,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Seg {
    Key(String),
    Index(usize),
}

#[derive(Debug, Clone)]
pub struct Leaf {
    /// Document index (YAML files may hold several `---` documents).
    pub doc: usize,
    pub path: Vec<Seg>,
    pub display: String,
    pub value: String,
    /// 1-based line of the key (or of the value for list items).
    pub line: usize,
    /// The value is a list of scalars kept as one leaf (`[a, b]`).
    pub list: bool,
}

/// A mapping key, used to find where to edit a YAML file.
#[derive(Debug, Clone)]
struct KeyNode {
    line: usize,
    indent: usize,
}

#[derive(Debug, Clone)]
pub struct ConfigFile {
    pub format: Format,
    pub text: String,
    pub lines: Vec<String>,
    pub leaves: Vec<Leaf>,
    pub errors: Vec<String>,
    /// YAML: key path (doc + keys) -> key position.
    keys: HashMap<(usize, Vec<String>), KeyNode>,
    /// YAML: 1-based first line of each document's content.
    doc_starts: Vec<usize>,
    pub crlf: bool,
    pub trailing_newline: bool,
}

pub fn display_path(doc: usize, path: &[Seg]) -> String {
    let mut out = String::new();
    if doc > 0 {
        out.push_str(&format!("---{doc} "));
    }
    let mut first = true;
    for seg in path {
        match seg {
            Seg::Index(i) => out.push_str(&format!("[{i}]")),
            Seg::Key(k) => {
                if !first {
                    out.push('.');
                }
                if k.contains(['.', ' ', '[', ']']) {
                    out.push_str(&format!("\"{k}\""));
                } else {
                    out.push_str(k);
                }
            }
        }
        first = false;
    }
    out
}

fn scalar_text(node: &MarkedYaml) -> Option<String> {
    Some(match &node.data {
        YamlData::Value(Scalar::Null) => String::new(),
        YamlData::Value(Scalar::Boolean(b)) => b.to_string(),
        YamlData::Value(Scalar::Integer(i)) => i.to_string(),
        YamlData::Value(Scalar::FloatingPoint(f)) => f.to_string(),
        YamlData::Value(Scalar::String(s)) => s.to_string(),
        YamlData::Representation(s, _, _) => s.to_string(),
        YamlData::Tagged(_, inner) => return scalar_text(inner),
        YamlData::Alias(_) => "*alias".into(),
        _ => return None,
    })
}

impl ConfigFile {
    pub fn parse(format: Format, source: &str) -> Self {
        let text = source
            .strip_prefix('\u{feff}')
            .unwrap_or(source)
            .to_string();
        let crlf = text.contains("\r\n");
        let trailing_newline = text.ends_with('\n');
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let mut file = Self {
            format,
            text,
            lines,
            leaves: Vec::new(),
            errors: Vec::new(),
            keys: HashMap::new(),
            doc_starts: Vec::new(),
            crlf,
            trailing_newline,
        };
        match format {
            Format::Properties => file.parse_properties(),
            Format::Yaml => file.parse_yaml(),
        }
        file
    }

    fn parse_yaml(&mut self) {
        let docs = match MarkedYaml::load_from_str(&self.text) {
            Ok(docs) => docs,
            Err(err) => {
                self.errors.push(err.to_string());
                return;
            }
        };
        for (doc, node) in docs.iter().enumerate() {
            self.doc_starts.push(node.span.start.line().max(1));
            self.walk(doc, node, &mut Vec::new(), None);
        }
    }

    fn walk(
        &mut self,
        doc: usize,
        node: &MarkedYaml,
        path: &mut Vec<Seg>,
        key_line: Option<usize>,
    ) {
        let line = key_line.unwrap_or(node.span.start.line());
        match &node.data {
            YamlData::Mapping(map) => {
                if map.is_empty() {
                    if !path.is_empty() {
                        self.add_leaf(doc, path, "{}".into(), line, false);
                    }
                    return;
                }
                for (key, value) in map.iter() {
                    let name = scalar_text(key).unwrap_or_else(|| "?".into());
                    path.push(Seg::Key(name));
                    if path.iter().all(|s| matches!(s, Seg::Key(_))) {
                        let names = path
                            .iter()
                            .map(|s| match s {
                                Seg::Key(k) => k.clone(),
                                Seg::Index(_) => unreachable!(),
                            })
                            .collect();
                        self.keys.entry((doc, names)).or_insert(KeyNode {
                            line: key.span.start.line(),
                            indent: key.span.start.col(),
                        });
                    }
                    self.walk(doc, value, path, Some(key.span.start.line()));
                    path.pop();
                }
            }
            YamlData::Sequence(items) => {
                if items.is_empty() {
                    self.add_leaf(doc, path, "[]".into(), line, true);
                } else if let Some(values) =
                    items.iter().map(scalar_text).collect::<Option<Vec<_>>>()
                {
                    self.add_leaf(doc, path, format!("[{}]", values.join(", ")), line, true);
                } else {
                    for (i, item) in items.iter().enumerate() {
                        path.push(Seg::Index(i));
                        self.walk(doc, item, path, None);
                        path.pop();
                    }
                }
            }
            _ => {
                let value = scalar_text(node).unwrap_or_default();
                if !path.is_empty() {
                    self.add_leaf(doc, path, value, line, false);
                }
            }
        }
    }

    fn add_leaf(&mut self, doc: usize, path: &[Seg], value: String, line: usize, list: bool) {
        let display = display_path(doc, path);
        if self.leaves.iter().any(|l| l.display == display) {
            return;
        }
        self.leaves.push(Leaf {
            doc,
            path: path.to_vec(),
            display,
            value,
            line,
            list,
        });
    }

    fn parse_properties(&mut self) {
        for entry in properties_entries(&self.lines) {
            let path = vec![Seg::Key(entry.key.clone())];
            if self.leaves.iter().any(|l| l.display == entry.key) {
                continue;
            }
            self.leaves.push(Leaf {
                doc: 0,
                display: entry.key,
                path,
                value: entry.value,
                line: entry.start + 1,
                list: false,
            });
        }
    }

    pub fn leaf(&self, display: &str) -> Option<&Leaf> {
        self.leaves.iter().find(|l| l.display == display)
    }

    pub fn render(&self) -> String {
        let newline = if self.crlf { "\r\n" } else { "\n" };
        let mut text = self.lines.join(newline);
        if self.trailing_newline && !self.lines.is_empty() {
            text.push_str(newline);
        }
        text
    }

    /// Source lines of a leaf, with the key indentation removed (YAML only).
    fn yaml_block(&self, leaf: &Leaf) -> Option<Vec<String>> {
        let names = key_names(&leaf.path)?;
        let node = self.keys.get(&(leaf.doc, names))?;
        let end = self.block_end(node.line, node.indent);
        Some(
            self.lines[node.line - 1..end]
                .iter()
                .map(|l| strip_indent(l, node.indent))
                .collect(),
        )
    }

    /// Last 1-based line that belongs to the key at `line` with `indent`.
    fn block_end(&self, line: usize, indent: usize) -> usize {
        let mut end = line;
        for (i, text) in self.lines.iter().enumerate().skip(line) {
            let trimmed = text.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if text.starts_with("---") || text.starts_with("...") {
                break;
            }
            let ind = text.len() - trimmed.len();
            let seq_item = ind == indent && (trimmed == "-" || trimmed.starts_with("- "));
            if ind <= indent && !seq_item {
                break;
            }
            end = i + 1;
        }
        end
    }

    /// Last 1-based line of a document (before the next `---`).
    fn doc_end(&self, doc: usize) -> usize {
        let start = self.doc_starts.get(doc).copied().unwrap_or(1);
        let mut end = start.saturating_sub(1);
        for (i, text) in self.lines.iter().enumerate().skip(start.saturating_sub(1)) {
            if i + 1 > start && (text.starts_with("---") || text.starts_with("...")) {
                break;
            }
            if !text.trim().is_empty() && !text.trim_start().starts_with('#') {
                end = i + 1;
            }
        }
        end
    }

    /// Writes `value` for `leaf_path` (taken from `source` unless `override_value`
    /// is given) or deletes it when the source does not have it.
    pub fn apply(
        &mut self,
        display: &str,
        source: &ConfigFile,
        override_value: Option<&str>,
    ) -> Result<Action> {
        let src = source.leaf(display);
        let target = self.leaf(display).cloned();
        let path = src
            .map(|l| (l.doc, l.path.clone()))
            .or_else(|| target.as_ref().map(|l| (l.doc, l.path.clone())))
            .context("Anahtar iki dosyada da yok")?;
        let action = match (src, override_value) {
            (None, None) => {
                if target.is_none() {
                    return Ok(Action::Unchanged);
                }
                self.remove(display)?;
                Action::Deleted
            }
            (_, Some(value)) => {
                let leaf = src.cloned().unwrap_or_else(|| target.clone().unwrap());
                self.set(&path.1, path.0, Body::Scalar(value.to_string(), leaf.list))?;
                Action::Set
            }
            (Some(leaf), None) => {
                let body = match (source.format, self.format) {
                    (Format::Yaml, Format::Yaml) => source
                        .yaml_block(leaf)
                        .map(Body::Block)
                        .unwrap_or(Body::Scalar(leaf.value.clone(), leaf.list)),
                    (Format::Properties, Format::Properties) => {
                        Body::Raw(properties_raw_value(&source.lines, leaf.line - 1))
                    }
                    _ => Body::Scalar(leaf.value.clone(), leaf.list),
                };
                self.set(&leaf.path.clone(), leaf.doc, body)?;
                Action::Set
            }
        };
        let reparsed = ConfigFile::parse(self.format, &self.render());
        if let Some(err) = reparsed.errors.first() {
            bail!("Değişiklik sonrası dosya okunamadı ({display}): {err}");
        }
        *self = reparsed;
        Ok(action)
    }

    fn remove(&mut self, display: &str) -> Result<()> {
        let leaf = self.leaf(display).cloned().context("Anahtar hedefte yok")?;
        match self.format {
            Format::Properties => {
                let entry = properties_entries(&self.lines)
                    .into_iter()
                    .find(|e| e.key == leaf.display)
                    .context("Anahtar hedefte yok")?;
                self.lines.drain(entry.start..=entry.end);
            }
            Format::Yaml => {
                let names = key_names(&leaf.path)
                    .context("Liste içindeki öğeler taşınamaz; dosyayı elle düzenleyin")?;
                self.remove_key(leaf.doc, &names)?;
                // Drop parents that became empty.
                let mut parent = names;
                parent.pop();
                while !parent.is_empty() {
                    let reparsed = ConfigFile::parse(Format::Yaml, &self.render());
                    let has_children = reparsed.keys.keys().any(|(d, k)| {
                        *d == leaf.doc && k.len() > parent.len() && k.starts_with(&parent)
                    });
                    if has_children {
                        break;
                    }
                    *self = reparsed;
                    self.remove_key(leaf.doc, &parent)?;
                    parent.pop();
                }
            }
        }
        Ok(())
    }

    fn remove_key(&mut self, doc: usize, names: &[String]) -> Result<()> {
        let node = self
            .keys
            .get(&(doc, names.to_vec()))
            .cloned()
            .context("Anahtar hedefte bulunamadı")?;
        let end = self.block_end(node.line, node.indent);
        self.lines.drain(node.line - 1..end);
        Ok(())
    }

    fn set(&mut self, path: &[Seg], doc: usize, body: Body) -> Result<()> {
        match self.format {
            Format::Properties => {
                let key = match path {
                    [Seg::Key(k)] => k.clone(),
                    _ => display_path(0, path),
                };
                let value = match body {
                    Body::Raw(raw) => raw,
                    Body::Scalar(v, _) => escape_properties(&v),
                    Body::Block(_) => unreachable!(),
                };
                let entries = properties_entries(&self.lines);
                if let Some(entry) = entries.iter().find(|e| e.key == key) {
                    let sep = entry.separator.clone();
                    let indent: String = self.lines[entry.start]
                        .chars()
                        .take_while(|c| c.is_whitespace())
                        .collect();
                    self.lines.drain(entry.start..=entry.end);
                    self.lines.insert(
                        entry.start,
                        format!("{indent}{}{sep}{value}", entry.raw_key),
                    );
                } else {
                    // After the key with the longest shared dotted prefix, else at the end.
                    let best = entries
                        .iter()
                        .map(|e| (shared_prefix(&e.key, &key), e.end))
                        .filter(|(n, _)| *n > 0)
                        .max_by_key(|(n, end)| (*n, *end));
                    let at = best.map(|(_, end)| end + 1).unwrap_or(self.lines.len());
                    self.lines.insert(at, format!("{key}={value}"));
                }
                Ok(())
            }
            Format::Yaml => {
                let names = key_names(path)
                    .context("Liste içindeki öğeler taşınamaz; dosyayı elle düzenleyin")?;
                let block = |indent: usize| -> Vec<String> {
                    let pad = " ".repeat(indent);
                    match &body {
                        Body::Block(lines) => lines
                            .iter()
                            .map(|l| {
                                if l.is_empty() {
                                    String::new()
                                } else {
                                    format!("{pad}{l}")
                                }
                            })
                            .collect(),
                        Body::Scalar(v, list) => {
                            vec![format!(
                                "{pad}{}: {}",
                                yaml_key(names.last().unwrap()),
                                yaml_scalar(v, *list)
                            )]
                        }
                        Body::Raw(v) => vec![format!(
                            "{pad}{}: {}",
                            yaml_key(names.last().unwrap()),
                            yaml_scalar(v, false)
                        )],
                    }
                };
                if let Some(node) = self.keys.get(&(doc, names.clone())).cloned() {
                    let end = self.block_end(node.line, node.indent);
                    let new = block(node.indent);
                    self.lines.splice(node.line - 1..end, new);
                    return Ok(());
                }
                // Deepest existing parent.
                let mut depth = names.len() - 1;
                while depth > 0 && !self.keys.contains_key(&(doc, names[..depth].to_vec())) {
                    depth -= 1;
                }
                let (insert_at, indent) = if depth == 0 {
                    if self.doc_starts.len() <= doc && doc > 0 {
                        bail!("Hedef dosyada {}. doküman yok", doc + 1);
                    }
                    let indent = self
                        .keys
                        .iter()
                        .filter(|((d, k), _)| *d == doc && k.len() == 1)
                        .map(|(_, n)| n.indent)
                        .min()
                        .unwrap_or(0);
                    (self.doc_end(doc), indent)
                } else {
                    let parent = self.keys[&(doc, names[..depth].to_vec())].clone();
                    if parent_has_scalar_value(&self.lines[parent.line - 1]) {
                        bail!(
                            "{} hedefte bir değer; altına anahtar eklenemez",
                            names[..depth].join(".")
                        );
                    }
                    let child_indent = self
                        .keys
                        .iter()
                        .filter(|((d, k), _)| {
                            *d == doc && k.len() == depth + 1 && k.starts_with(&names[..depth])
                        })
                        .map(|(_, n)| n.indent)
                        .min()
                        .unwrap_or(parent.indent + 2);
                    (self.block_end(parent.line, parent.indent), child_indent)
                };
                let step = if depth == 0 {
                    2
                } else {
                    indent
                        .saturating_sub(
                            self.keys
                                .get(&(doc, names[..depth].to_vec()))
                                .map_or(0, |p| p.indent),
                        )
                        .max(2)
                };
                let mut new = Vec::new();
                let mut ind = indent;
                for name in &names[depth..names.len() - 1] {
                    new.push(format!("{}{}:", " ".repeat(ind), yaml_key(name)));
                    ind += step;
                }
                new.extend(block(ind));
                let at = insert_at.min(self.lines.len());
                self.lines.splice(at..at, new);
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Set,
    Deleted,
    Unchanged,
}

enum Body {
    /// YAML lines copied from the source (key line first), indentation removed.
    Block(Vec<String>),
    /// A plain value (bool = render `[a, b]` as a flow list).
    Scalar(String, bool),
    /// A `.properties` value exactly as written in the source.
    Raw(String),
}

fn key_names(path: &[Seg]) -> Option<Vec<String>> {
    path.iter()
        .map(|s| match s {
            Seg::Key(k) => Some(k.clone()),
            Seg::Index(_) => None,
        })
        .collect()
}

fn strip_indent(line: &str, indent: usize) -> String {
    let lead = line.len() - line.trim_start_matches(' ').len();
    line[lead.min(indent)..].to_string()
}

fn shared_prefix(a: &str, b: &str) -> usize {
    a.split('.')
        .zip(b.split('.'))
        .take_while(|(x, y)| x == y)
        .count()
}

fn parent_has_scalar_value(line: &str) -> bool {
    // `key: value` (not `key:` or `key: # comment`).
    let Some((_, rest)) = split_key(line) else {
        return false;
    };
    let rest = rest.trim();
    !rest.is_empty() && !rest.starts_with('#') && !rest.starts_with('&')
}

fn split_key(line: &str) -> Option<(&str, &str)> {
    let t = line.trim_start();
    let mut in_quote: Option<char> = None;
    for (i, c) in t.char_indices() {
        match (in_quote, c) {
            (Some(q), c) if c == q => in_quote = None,
            (None, '"' | '\'') if i == 0 => in_quote = Some(c),
            (None, ':') if t[i + 1..].is_empty() || t[i + 1..].starts_with(' ') => {
                return Some((&t[..i], &t[i + 1..]));
            }
            _ => {}
        }
    }
    None
}

fn yaml_key(name: &str) -> String {
    if name.is_empty()
        || name.contains([':', '#', '"', '\'', '{', '}', '[', ']', ','])
        || name.starts_with(['-', '?', '&', '*', '!', '|', '>', '%', '@', '`', ' '])
        || name.ends_with(' ')
    {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        name.to_string()
    }
}

fn yaml_scalar(value: &str, list: bool) -> String {
    let t = value.trim();
    if list && t.starts_with('[') && t.ends_with(']') {
        return t.to_string();
    }
    let plain_ok = !value.is_empty()
        && value == t
        && !value.contains(": ")
        && !value.contains(" #")
        && !value.ends_with(':')
        && !value.starts_with([
            '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%',
            '@', '`',
        ])
        && !value.contains(['\n', '\t']);
    if plain_ok || value.starts_with("${") && !value.contains(['\n', '"', '#']) {
        value.to_string()
    } else {
        format!(
            "\"{}\"",
            value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
                .replace('\t', "\\t")
        )
    }
}

fn escape_properties(value: &str) -> String {
    let mut out = String::new();
    for (i, c) in value.chars().enumerate() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            ' ' if i == 0 => out.push_str("\\ "),
            c => out.push(c),
        }
    }
    out
}

#[derive(Debug)]
struct PropEntry {
    key: String,
    raw_key: String,
    value: String,
    separator: String,
    /// 0-based first and last line (continuations included).
    start: usize,
    end: usize,
}

fn properties_entries(lines: &[String]) -> Vec<PropEntry> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let start = i;
        let trimmed = lines[i].trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
            i += 1;
            continue;
        }
        let mut logical = String::new();
        loop {
            let part = lines[i].trim_start();
            let continued = part.ends_with('\\') && !part.ends_with("\\\\");
            logical.push_str(if continued {
                &part[..part.len() - 1]
            } else {
                part
            });
            if continued && i + 1 < lines.len() {
                i += 1;
            } else {
                break;
            }
        }
        let end = i;
        i += 1;
        let (raw_key, separator, raw_value) = split_property(&logical);
        out.push(PropEntry {
            key: unescape_properties(&raw_key),
            raw_key,
            value: unescape_properties(&raw_value),
            separator,
            start,
            end,
        });
    }
    out
}

fn split_property(line: &str) -> (String, String, String) {
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '=' | ':' | ' ' | '\t' => {
                let key = line[..i].to_string();
                let rest = &line[i..];
                // Separator: whitespace, then at most one '=' or ':', then whitespace.
                let mut sep_len = 0;
                let bytes: Vec<char> = rest.chars().collect();
                while sep_len < bytes.len() && bytes[sep_len].is_whitespace() {
                    sep_len += 1;
                }
                if sep_len < bytes.len() && (bytes[sep_len] == '=' || bytes[sep_len] == ':') {
                    sep_len += 1;
                }
                while sep_len < bytes.len() && bytes[sep_len].is_whitespace() {
                    sep_len += 1;
                }
                let sep: String = bytes[..sep_len].iter().collect();
                let value: String = bytes[sep_len..].iter().collect();
                return (key, sep, value);
            }
            _ => {}
        }
    }
    (line.to_string(), "=".into(), String::new())
}

fn properties_raw_value(lines: &[String], start: usize) -> String {
    let entries = properties_entries(lines);
    let Some(entry) = entries.iter().find(|e| e.start == start) else {
        return String::new();
    };
    let joined = lines[entry.start..=entry.end]
        .iter()
        .map(|l| l.trim_start())
        .collect::<Vec<_>>()
        .join("\n");
    let first = joined.lines().next().unwrap_or_default();
    let (_, sep, _) = split_property(first);
    joined[entry.raw_key.len() + sep.len()..].replace('\n', "\n    ")
}

fn unescape_properties(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(ch) => out.push(ch),
                    None => out.push_str(&hex),
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaml(text: &str) -> ConfigFile {
        let f = ConfigFile::parse(Format::Yaml, text);
        assert!(f.errors.is_empty(), "{:?}", f.errors);
        f
    }

    fn values(f: &ConfigFile) -> Vec<(String, String)> {
        f.leaves
            .iter()
            .map(|l| (l.display.clone(), l.value.clone()))
            .collect()
    }

    #[test]
    fn flattens_yaml_with_lists_and_documents() {
        let f = yaml(
            "a:\n  b: 1 # c\n  list: [x, y]\n  items:\n    - name: n1\n  empty: {}\n---\nz: \"q\"\n",
        );
        assert_eq!(
            values(&f),
            [
                ("a.b".into(), "1".into()),
                ("a.list".into(), "[x, y]".into()),
                ("a.items[0].name".into(), "n1".into()),
                ("a.empty".into(), "{}".into()),
                ("---1 z".into(), "q".into()),
            ]
        );
        assert_eq!(f.leaf("a.b").unwrap().line, 2);
    }

    #[test]
    fn copies_sets_adds_and_deletes_keeping_comments() {
        let source =
            yaml("# src\na:\n  b: new\n  c:\n    - p\n    - q\n  d:\n    e: \"x: y\"\nf: 1\n");
        let mut target =
            yaml("# keep me\na:\n  b: old   # inline\n  g: 2   # other\nf: 1\nh: gone\n");
        assert_eq!(target.apply("a.b", &source, None).unwrap(), Action::Set);
        assert_eq!(target.apply("a.c", &source, None).unwrap(), Action::Set);
        assert_eq!(target.apply("a.d.e", &source, None).unwrap(), Action::Set);
        assert_eq!(target.apply("h", &source, None).unwrap(), Action::Deleted);
        assert_eq!(
            target.render(),
            "# keep me\na:\n  b: new\n  g: 2   # other\n  c:\n    - p\n    - q\n  d:\n    e: \"x: y\"\nf: 1\n"
        );
        target.apply("a.g", &source, Some("v: 1")).unwrap();
        assert_eq!(target.leaf("a.g").unwrap().value, "v: 1");
        // Removing the last child removes the empty parent.
        let mut t = yaml("x:\n  y:\n    z: 1\nw: 2\n");
        t.apply("x.y.z", &yaml("w: 2\n"), None).unwrap();
        assert_eq!(t.render(), "w: 2\n");
    }

    #[test]
    fn adds_into_empty_file_and_respects_four_space_indent() {
        let source = yaml("a:\n    b:\n        c: 1\n");
        let mut target = yaml("a:\n    k: v\n");
        target.apply("a.b.c", &source, None).unwrap();
        assert_eq!(target.render(), "a:\n    k: v\n    b:\n        c: 1\n");
        let mut empty = ConfigFile::parse(Format::Yaml, "");
        empty.apply("a.b.c", &source, None).unwrap();
        assert_eq!(empty.leaf("a.b.c").unwrap().value, "1");
    }

    #[test]
    fn properties_round_trip_and_cross_format() {
        let mut p = ConfigFile::parse(
            Format::Properties,
            "# c\nserver.port=8080\nspring.a = x\\\n  y\nkey\\ with\\ space: v\r\n",
        );
        assert_eq!(
            values(&p),
            [
                ("server.port".into(), "8080".into()),
                ("spring.a".into(), "xy".into()),
                ("key with space".into(), "v".into()),
            ]
        );
        let src = ConfigFile::parse(Format::Properties, "spring.a=z\nspring.b=new\n");
        p.apply("spring.a", &src, None).unwrap();
        p.apply("spring.b", &src, None).unwrap();
        p.apply("server.port", &src, None).unwrap();
        assert_eq!(
            p.render(),
            "# c\r\nspring.a = z\r\nspring.b=new\r\nkey\\ with\\ space: v\r\n"
        );

        let y = yaml("server:\n  port: 9090\n");
        let mut props = ConfigFile::parse(Format::Properties, "server.port=1\n");
        props.apply("server.port", &y, None).unwrap();
        assert_eq!(props.render(), "server.port=9090\n");
    }

    #[test]
    fn refuses_list_items_and_children_of_scalars() {
        let source = yaml("a:\n  - n: 1\nb:\n  c: 1\n");
        let mut target = yaml("a:\n  - n: 2\nb: scalar\n");
        assert!(target.apply("a[0].n", &source, None).is_err());
        assert!(target.apply("b.c", &source, None).is_err());
    }
}
