//! Bounded syntax comparison of exact, immutable Git source blobs.
//! Tree-sitter parses Java and TypeScript, but this is not a compiler, type
//! checker, general rename detector or proof of behavioral equivalence.
use super::{MAX_TEXT, hash};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use tree_sitter::{Node, ParseOptions, Parser};

const MAX_NODES: usize = 250_000;
const MAX_DEPTH: usize = 128;
const MAX_SYMBOLS: usize = 512;
const MAX_RENAME_CANDIDATES: usize = 20;
const DEADLINE: Duration = Duration::from_millis(850);

#[derive(Clone, Copy)]
pub(super) enum Language {
    Java,
    TypeScript,
    Tsx,
}
impl Language {
    pub(super) fn from_path(path: &str) -> Option<Self> {
        match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "java" => Some(Self::Java),
            "ts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            _ => None,
        }
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Java => "java",
            Self::TypeScript => "typescript",
            Self::Tsx => "tsx",
        }
    }
    pub(super) fn grammar(self) -> tree_sitter::Language {
        match self {
            Self::Java => tree_sitter_java::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        }
    }
}

pub(super) fn supported_language(path: &str) -> Option<&'static str> {
    Language::from_path(path).map(Language::label)
}

struct Budget<'a> {
    start: Instant,
    cancel: &'a AtomicBool,
    nodes: usize,
}
impl Budget<'_> {
    fn expired(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || self.start.elapsed() >= DEADLINE
    }
    fn visit(&mut self, depth: usize) -> Result<(), &'static str> {
        self.nodes += 1;
        if self.nodes > MAX_NODES || depth > MAX_DEPTH || self.expired() {
            Err("node_depth_or_time_limit")
        } else {
            Ok(())
        }
    }
}

fn feed(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}
fn white(bytes: &[u8]) -> bool {
    bytes.iter().all(u8::is_ascii_whitespace)
}
/// Hash both AST structure and every leaf's exact bytes (including literals and
/// comments). Only whitespace gaps are omitted. Never claim layout-only on
/// unaccounted non-whitespace or syntax changes (e.g. TypeScript ASI).
fn digest_node(
    node: Node<'_>,
    bytes: &[u8],
    skip: &BTreeSet<usize>,
    budget: &mut Budget<'_>,
    depth: usize,
    digest: &mut Sha256,
) -> Result<(), &'static str> {
    budget.visit(depth)?;
    if skip.contains(&node.id()) {
        return Ok(());
    }
    feed(digest, node.kind().as_bytes());
    // Some grammars split a literal into fragments. Never treat an
    // intra-literal or comment whitespace gap as formatting. Opaque raw
    // lexemes deliberately err on the side of reporting a syntax change
    // (including whitespace in a TypeScript template interpolation).
    let opaque = node.kind().contains("string")
        || node.kind().contains("comment")
        || node.kind().contains("regex")
        || matches!(node.kind(), "text_block" | "character_literal");
    if node.child_count() == 0 || opaque {
        feed(digest, &bytes[node.byte_range()]);
    } else {
        let mut at = node.start_byte();
        for i in 0..node.child_count() {
            let child = node.child(i).ok_or("invalid_tree")?;
            if child.start_byte() < at || !white(&bytes[at..child.start_byte()]) {
                return Err("unclassified_tokens");
            }
            if !skip.contains(&child.id()) {
                feed(
                    digest,
                    node.field_name_for_child(i as u32).unwrap_or("").as_bytes(),
                );
                digest_node(child, bytes, skip, budget, depth + 1, digest)?;
            }
            at = child.end_byte();
        }
        if !white(&bytes[at..node.end_byte()]) {
            return Err("unclassified_tokens");
        }
    }
    // Explicit end frame distinguishes nested AST structure from leaf tokens.
    feed(digest, b"");
    Ok(())
}
fn digest(
    node: Node<'_>,
    bytes: &[u8],
    skip: &BTreeSet<usize>,
    budget: &mut Budget<'_>,
) -> Result<String, &'static str> {
    let mut h = Sha256::new();
    digest_node(node, bytes, skip, budget, 0, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}
pub(super) fn identifier(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let text = node.utf8_text(bytes).ok()?;
    if text.is_empty() || text.len() > 128 {
        return None;
    }
    let name = text.strip_prefix('#').unwrap_or(text);
    let mut chars = name.chars();
    let first = chars.next()?;
    if !(first.is_alphabetic() || matches!(first, '_' | '$'))
        || !chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
    {
        return None;
    }
    Some(text.into())
}
fn is_type(lang: Language, kind: &str) -> bool {
    match lang {
        Language::Java => matches!(
            kind,
            "class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "record_declaration"
                | "annotation_type_declaration"
        ),
        _ => matches!(
            kind,
            "class_declaration"
                | "abstract_class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "type_alias_declaration"
        ),
    }
}
fn is_callable(lang: Language, kind: &str) -> bool {
    match lang {
        Language::Java => matches!(kind, "method_declaration" | "constructor_declaration"),
        _ => matches!(
            kind,
            "function_declaration"
                | "generator_function_declaration"
                | "function_signature"
                | "method_definition"
                | "method_signature"
        ),
    }
}
/// A type fingerprint distinguishes overloads without returning source, type
/// literals, parameter names or arbitrary signature text. Ambiguous/unsupported
/// shapes are not matched by guesswork.
fn signature(
    lang: Language,
    node: Node<'_>,
    bytes: &[u8],
    budget: &mut Budget<'_>,
) -> Result<Option<(String, usize)>, &'static str> {
    let Some(params) = node.child_by_field_name("parameters") else {
        return Ok(None);
    };
    let mut parts = Vec::new();
    let empty = BTreeSet::new();
    for p in named_children(params) {
        if p.kind().contains("comment") {
            continue;
        }
        let ty = match lang {
            Language::Java => match p.kind() {
                "receiver_parameter" => continue,
                "formal_parameter" => p.child_by_field_name("type"),
                // Varargs use a distinct grammar node and cannot be guessed
                // from punctuation in source. A single direct type node is
                // accepted; complex ambiguous forms remain partial.
                "spread_parameter" => {
                    let candidates: Vec<_> = named_children(p)
                        .into_iter()
                        .filter(|n| {
                            matches!(
                                n.kind(),
                                "type_identifier"
                                    | "integral_type"
                                    | "floating_point_type"
                                    | "boolean_type"
                                    | "scoped_type_identifier"
                                    | "generic_type"
                                    | "array_type"
                                    | "annotated_type"
                            )
                        })
                        .collect();
                    if candidates.len() != 1 {
                        return Ok(None);
                    }
                    Some(candidates[0])
                }
                _ => return Ok(None),
            },
            _ => match p.kind() {
                "required_parameter" | "optional_parameter" => p.child_by_field_name("type"),
                _ => return Ok(None),
            },
        };
        // Java requires a type. TS can omit it, but duplicate identities are
        // detected below and never arbitrarily assigned to an overload.
        if matches!(lang, Language::Java) && ty.is_none() {
            return Ok(None);
        }
        let sig = if let Some(ty) = ty {
            digest(ty, bytes, &empty, budget)?
        } else {
            "inferred".into()
        };
        let dimensions = if let Some(d) = p.child_by_field_name("dimensions") {
            digest(d, bytes, &empty, budget)?
        } else {
            String::new()
        };
        parts.push(format!("{}:{sig}:{dimensions}", p.kind()));
    }
    let refs: Vec<_> = parts.iter().map(String::as_bytes).collect();
    Ok(Some((hash(&refs), parts.len())))
}

#[derive(Clone, Serialize)]
struct Location {
    id: String,
    kind: String,
    name: String,
    line: usize,
    end_line: usize,
    arity: Option<usize>,
}
#[derive(Clone)]
struct Symbol {
    at: Location,
    scope: String,
    digest: String,
    // Exact declaration bytes excluding only the name token. Internal
    // evidence, never returned as raw source or as a fingerprint.
    name_excluded_digest: Option<String>,
    position: usize,
}
struct Parsed {
    symbols: BTreeMap<String, Symbol>,
    ambiguous: BTreeSet<String>,
    unsupported_shape: bool,
    syntax: String,
    outside: String,
}
struct Collector<'a, 'b, 'c> {
    lang: Language,
    bytes: &'a [u8],
    budget: &'b mut Budget<'c>,
    symbols: BTreeMap<String, Symbol>,
    ambiguous: BTreeSet<String>,
    skip: BTreeSet<usize>,
    unsupported_shape: bool,
    count: usize,
}
impl Collector<'_, '_, '_> {
    fn collect(
        &mut self,
        node: Node<'_>,
        scope: &str,
        depth: usize,
        top_level: bool,
    ) -> Result<(), &'static str> {
        self.budget.visit(depth)?;
        let kind = node.kind();
        // Only declaration containers are traversed. No attempt to identify
        // local functions/classes inside arbitrary expressions or method bodies.
        if matches!(
            kind,
            "program"
                | "class_body"
                | "interface_body"
                | "enum_body"
                | "enum_body_declarations"
                | "annotation_type_body"
                | "export_statement"
                | "ambient_declaration"
        ) {
            for child in named_children(node) {
                self.collect(child, scope, depth + 1, top_level)?;
            }
            return Ok(());
        }
        let ty = is_type(self.lang, kind);
        let callable = is_callable(self.lang, kind);
        if !ty && !callable {
            if matches!(
                kind,
                "compact_constructor_declaration" | "annotation_type_element_declaration"
            ) {
                self.unsupported_shape = true;
            }
            return Ok(());
        }
        let Some(name_node) = node.child_by_field_name("name") else {
            self.unsupported_shape = true;
            return Ok(());
        };
        let Some(name) = identifier(name_node, self.bytes) else {
            self.unsupported_shape = true;
            return Ok(());
        };
        let qualified = if scope.is_empty() {
            name.clone()
        } else {
            format!("{scope}.{name}")
        };
        if qualified.len() > 512 || self.count >= MAX_SYMBOLS {
            return Err("symbol_limit");
        }
        let (sig, arity) = if callable {
            let Some((sig, arity)) = signature(self.lang, node, self.bytes, self.budget)? else {
                self.unsupported_shape = true;
                return Ok(());
            };
            (sig, Some(arity))
        } else {
            (String::new(), None)
        };
        let id = hash(&[kind.as_bytes(), qualified.as_bytes(), sig.as_bytes()]);
        let entry = Symbol {
            at: Location {
                id: id.clone(),
                kind: kind.into(),
                name: qualified.clone(),
                line: node.start_position().row + 1,
                end_line: node.end_position().row
                    + usize::from(
                        node.end_position().column != 0
                            || node.end_position().row == node.start_position().row,
                    ),
                arity,
            },
            scope: scope.into(),
            digest: digest(node, self.bytes, &BTreeSet::new(), self.budget)?,
            // Only concrete, nontrivial function/method declarations. A
            // constructor, signature, empty body or comment-only body is
            // insufficient evidence. Nested function bodies are not collected,
            // so the added hashing is bounded by immutable blob size.
            name_excluded_digest: if callable
                && matches!(
                    kind,
                    "function_declaration"
                        | "generator_function_declaration"
                        | "method_declaration"
                        | "method_definition"
                )
                && name != "constructor"
                && node.child_by_field_name("body").is_some_and(|body| {
                    (0..body.named_child_count())
                        .filter_map(|i| body.named_child(i))
                        .any(|child| !child.kind().contains("comment"))
                }) {
                Some(hash(&[
                    &self.bytes[node.start_byte()..name_node.start_byte()],
                    &self.bytes[name_node.end_byte()..node.end_byte()],
                ]))
            } else {
                None
            },
            position: node.start_byte(),
        };
        self.count += 1;
        if self.symbols.insert(id.clone(), entry).is_some() {
            self.ambiguous.insert(id);
        }
        // Outside digest ignores complete top-level symbols. Nested changes
        // remain reflected in class digest; its child rows add detail.
        if top_level {
            self.skip.insert(node.id());
        }
        if ty && let Some(body) = node.child_by_field_name("body") {
            self.collect(body, &qualified, depth + 1, false)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct ParseFailure {
    code: &'static str,
    line: Option<usize>,
}
impl From<&'static str> for ParseFailure {
    fn from(code: &'static str) -> Self {
        Self { code, line: None }
    }
}
fn parse(lang: Language, bytes: &[u8], budget: &mut Budget<'_>) -> Result<Parsed, ParseFailure> {
    if bytes.len() > MAX_TEXT {
        return Err("source_limit".into());
    }
    if bytes.contains(&0) || std::str::from_utf8(bytes).is_err() {
        return Err("binary_or_non_utf8".into());
    }
    let mut parser = Parser::new();
    parser
        .set_language(&lang.grammar())
        .map_err(|_| "grammar_unavailable")?;
    let mut progress = |_: &tree_sitter::ParseState| budget.expired();
    let mut input = |offset: usize, _: tree_sitter::Point| bytes.get(offset..).unwrap_or_default();
    let tree = parser
        .parse_with_options(
            &mut input,
            None,
            Some(ParseOptions::new().progress_callback(&mut progress)),
        )
        .ok_or("parse_time_limit")?;
    let root = tree.root_node();
    if root.has_error() {
        let mut node = root;
        for depth in 0..MAX_DEPTH {
            budget.visit(depth)?;
            if node.is_error() || node.is_missing() {
                break;
            }
            let Some(next) = (0..node.child_count())
                .filter_map(|i| node.child(i))
                .find(Node::has_error)
            else {
                break;
            };
            node = next;
        }
        return Err(ParseFailure {
            code: "parse_error",
            line: Some(node.start_position().row + 1),
        });
    }
    if !white(&bytes[..root.start_byte()]) || !white(&bytes[root.end_byte()..]) {
        return Err("unclassified_tokens".into());
    }
    let syntax = digest(root, bytes, &BTreeSet::new(), budget)?;
    let mut c = Collector {
        lang,
        bytes,
        budget,
        symbols: BTreeMap::new(),
        ambiguous: BTreeSet::new(),
        skip: BTreeSet::new(),
        unsupported_shape: false,
        count: 0,
    };
    c.collect(root, "", 0, true)?;
    let outside = digest(root, bytes, &c.skip, c.budget)?;
    Ok(Parsed {
        symbols: c.symbols,
        ambiguous: c.ambiguous,
        unsupported_shape: c.unsupported_shape,
        syntax,
        outside,
    })
}
fn ranks(symbols: &BTreeMap<String, Symbol>, common: &BTreeSet<String>) -> BTreeMap<String, usize> {
    let mut ordered: Vec<_> = symbols
        .iter()
        .filter(|(id, _)| common.contains(*id))
        .collect();
    ordered.sort_by(|(_, a), (_, b)| a.scope.cmp(&b.scope).then(a.position.cmp(&b.position)));
    let mut counts = BTreeMap::<&str, usize>::new();
    ordered
        .into_iter()
        .map(|(id, s)| {
            let rank = counts.entry(&s.scope).or_default();
            let entry = (id.clone(), *rank);
            *rank += 1;
            entry
        })
        .collect()
}

/// Pair only unique same-scope concrete callables whose declaration is
/// byte-identical except for the name token. A matching unchanged declaration
/// disqualifies the group too: identical bodies do not establish identity.
/// Keep original added/removed rows; this is low-confidence advisory evidence.
fn rename_candidates(
    before: &Parsed,
    after: &Parsed,
    common: &BTreeSet<String>,
) -> (Vec<Value>, &'static str) {
    type Fingerprint<'a> = (&'a str, &'a str, &'a str);
    fn groups(parsed: &Parsed) -> BTreeMap<Fingerprint<'_>, Vec<&Symbol>> {
        let mut groups = BTreeMap::<Fingerprint<'_>, Vec<&Symbol>>::new();
        for symbol in parsed.symbols.values() {
            if let Some(digest) = &symbol.name_excluded_digest {
                groups
                    .entry((&symbol.scope, &symbol.at.kind, digest))
                    .or_default()
                    .push(symbol);
            }
        }
        groups
    }
    let previous = groups(before);
    let following = groups(after);
    let mut pairs = Vec::new();
    for (key, old) in previous {
        if let ([a], Some([b])) = (old.as_slice(), following.get(&key).map(Vec::as_slice))
            && a.at.name != b.at.name
            && !common.contains(&a.at.id)
            && !common.contains(&b.at.id)
        {
            pairs.push((*a, *b));
        }
    }
    pairs.sort_by(|(a, b), (c, d)| {
        (a.at.line, b.at.line, &a.at.id, &b.at.id).cmp(&(c.at.line, d.at.line, &c.at.id, &d.at.id))
    });
    let status = if pairs.len() > MAX_RENAME_CANDIDATES {
        "truncated"
    } else {
        "checked"
    };
    let rows = pairs
        .into_iter()
        .take(MAX_RENAME_CANDIDATES)
        .map(|(before, after)| {
            json!({
                "evidence": "unique_same_scope_exact_declaration_except_name",
                "confidence": "low",
                "before": before.at,
                "after": after.at,
            })
        })
        .collect();
    (rows, status)
}

pub(super) fn compare(
    path: &str,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
    cancel: &AtomicBool,
) -> Value {
    let Some(lang) = Language::from_path(path) else {
        return json!({"status":"unsupported","language":null,"reason":"unsupported_language","changes":[]});
    };
    let mut budget = Budget {
        start: Instant::now(),
        cancel,
        nodes: 0,
    };
    // A missing side represents a proven absent Git blob, not an empty source
    // substituted when an object read or parse failed.
    let parse_side = |bytes: Option<&[u8]>, budget: &mut Budget<'_>| {
        parse(lang, bytes.unwrap_or_default(), budget)
    };
    let mut a = match parse_side(before, &mut budget) {
        Ok(v) => v,
        Err(e) => {
            return json!({"status":"unknown","language":lang.label(),"reason":e.code,"side":"before","line":e.line,"changes":[]});
        }
    };
    let mut b = match parse_side(after, &mut budget) {
        Ok(v) => v,
        Err(e) => {
            return json!({"status":"unknown","language":lang.label(),"reason":e.code,"side":"after","line":e.line,"changes":[]});
        }
    };
    let ambiguous: BTreeSet<_> = a.ambiguous.union(&b.ambiguous).cloned().collect();
    for id in &ambiguous {
        a.symbols.remove(id);
        b.symbols.remove(id);
    }
    let common: BTreeSet<_> = a
        .symbols
        .keys()
        .filter(|id| b.symbols.contains_key(*id))
        .cloned()
        .collect();
    let (ar, br) = (ranks(&a.symbols, &common), ranks(&b.symbols, &common));
    let ids: BTreeSet<_> = a.symbols.keys().chain(b.symbols.keys()).collect();
    let mut changes = Vec::new();
    for id in ids {
        let old = a.symbols.get(id);
        let new = b.symbols.get(id);
        let status = match (old, new) {
            (None, Some(_)) => "added",
            (Some(_), None) => "removed",
            (Some(x), Some(y)) if x.digest != y.digest => "changed",
            (Some(_), Some(_)) if ar.get(id) != br.get(id) => "reordered",
            _ => continue,
        };
        changes.push(json!({"kind":status,"before":old.map(|x|&x.at),"after":new.map(|x|&x.at)}));
    }
    changes.sort_by_key(|v| {
        v["after"]["line"]
            .as_u64()
            .or_else(|| v["before"]["line"].as_u64())
            .unwrap_or_default()
    });
    let partial = a.unsupported_shape || b.unsupported_shape || !ambiguous.is_empty();
    let same_syntax = a.syntax == b.syntax;
    let status = if partial {
        "partial"
    } else if before == after {
        "identical_source"
    } else if before.is_some() && after.is_some() && same_syntax {
        "layout_only"
    } else {
        "compared"
    };
    let (rename_candidates, rename_candidate_status) =
        if partial || before.is_none() || after.is_none() || budget.expired() {
            (Vec::new(), "unavailable")
        } else {
            rename_candidates(&a, &b, &common)
        };
    json!({"status":status,"language":lang.label(),"changes":changes,
        "rename_candidates":rename_candidates,"rename_candidate_status":rename_candidate_status,
        "ambiguous_symbols":ambiguous.len(),"unsupported_symbol_shape":a.unsupported_shape||b.unsupported_shape,
        "unclassified_syntax_changes":a.outside!=b.outside||(!same_syntax&&status=="compared"&&changes.is_empty()),
        "source_presence":{"before":before.is_some(),"after":after.is_some()}})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn diff(path: &str, before: &str, after: &str) -> Value {
        compare(
            path,
            Some(before.as_bytes()),
            Some(after.as_bytes()),
            &AtomicBool::new(false),
        )
    }
    fn rows(r: &Value, name: &str, kind: &str) -> Vec<Value> {
        r["changes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| {
                e["kind"] == kind && (e["before"]["name"] == name || e["after"]["name"] == name)
            })
            .cloned()
            .collect()
    }
    #[test]
    fn unique_same_scope_callable_rename_is_advisory_and_source_free() {
        let old = r#"class A { String previous(int n) { return "synthetic private literal"; } }"#;
        let new = old.replace("previous", "current");
        let r = diff("A.java", old, &new);
        assert_eq!(r["rename_candidate_status"], "checked", "{r}");
        let pair = &r["rename_candidates"][0];
        assert_eq!(r["rename_candidates"].as_array().unwrap().len(), 1);
        assert_eq!(pair["before"]["name"], "A.previous");
        assert_eq!(pair["after"]["name"], "A.current");
        assert_eq!(pair["confidence"], "low");
        assert_eq!(
            pair["evidence"],
            "unique_same_scope_exact_declaration_except_name"
        );
        assert_eq!(rows(&r, "A.previous", "removed").len(), 1);
        assert_eq!(rows(&r, "A.current", "added").len(), 1);
        assert!(!r.to_string().contains("synthetic private literal"));
        let ts = diff(
            "app.ts",
            "export function previous(x:number){return x+1}",
            "export function current(x:number){return x+1}",
        );
        assert_eq!(ts["rename_candidates"].as_array().unwrap().len(), 1, "{ts}");
    }
    #[test]
    fn rename_candidates_reject_ambiguity_empty_moved_or_changed_body() {
        for (a, b) in [
            (
                "class A { int previous(){return 1;} int existing(){return 1;} }",
                "class A { int current(){return 1;} int existing(){return 1;} }",
            ),
            (
                "class A { int previous(){return 1;} }",
                "class A { int current(){return 1;} int duplicate(){return 1;} }",
            ),
            (
                "class A { void previous(){} }",
                "class A { void current(){} }",
            ),
            (
                "class A { void previous(){/* x */} }",
                "class A { void current(){/* x */} }",
            ),
            (
                "class A { int previous(){return 1;} } class B {}",
                "class A {} class B {int current(){return 1;}}",
            ),
            (
                "class A { int previous(){return 1;} }",
                "class A { int current(){return 2;} }",
            ),
            (
                "class A { int previous(){return 1;} }",
                "class A { int current() { return 1; } }",
            ),
        ] {
            let r = diff("A.java", a, b);
            assert_eq!(r["rename_candidates"], json!([]), "{r}");
        }
        let partial = diff(
            "A.java",
            "class A { int old(){return 1;} int same(){return 2;} int same(){return 3;} }",
            "class A { int newName(){return 1;} int same(){return 2;} int same(){return 3;} }",
        );
        assert_eq!(partial["rename_candidate_status"], "unavailable");
        assert_eq!(partial["rename_candidates"], json!([]));
    }
    #[test]
    fn rename_candidates_are_bounded_and_deterministic() {
        let source = |prefix: &str| {
            let methods = (0..25)
                .map(|i| format!("int {prefix}{i}(){{return {i};}}"))
                .collect::<Vec<_>>()
                .join("\n");
            format!("class A {{\n{methods}\n}}")
        };
        let r = diff("A.java", &source("old"), &source("newName"));
        assert_eq!(r["rename_candidate_status"], "truncated", "{r}");
        assert_eq!(
            r["rename_candidates"].as_array().unwrap().len(),
            MAX_RENAME_CANDIDATES
        );
        assert_eq!(r["rename_candidates"][0]["before"]["name"], "A.old0");
        assert_eq!(r["rename_candidates"][19]["after"]["name"], "A.newName19");
        assert_eq!(r["changes"].as_array().unwrap().len(), 51);
    }
    #[test]
    fn java_layout_and_literals_are_distinguished_without_source_leak() {
        let old = "class A { String f(int x) { return \"private fixture\"; } }";
        let layout = "class A {\n String f( int x ) {\n return \"private fixture\";\n }\n}";
        let r = diff("src/A.java", old, layout);
        assert_eq!(r["status"], "layout_only", "{r}");
        assert_eq!(r["changes"], json!([]));
        let changed = layout.replace("private fixture", "private  fixture");
        let r = diff("src/A.java", old, &changed);
        assert_eq!(r["status"], "compared", "{r}");
        assert_eq!(rows(&r, "A.f", "changed").len(), 1);
        assert_eq!(rows(&r, "A", "changed").len(), 1);
        assert!(!r.to_string().contains("private fixture"));
        assert!(!r.to_string().contains("private  fixture"));
    }
    #[test]
    fn java_overloads_rename_reorder_removed_test_and_unclassified_import() {
        let old = r#"import a.Foo; class A {
            int f(int x) { return 1; }
            int f(String x) { return 2; }
            void before() {}
            void after() {}
            void oldName() {}
            @Test void removedTest() {}
        }"#;
        let new = r#"import b.Foo; class A {
            int f(int renamed) { return 3; }
            int f(String x) { return 2; }
            void after() {}
            void before() {}
            void newName() {}
            @Test void addedTest() {}
        }"#;
        let r = diff("A.java", old, new);
        assert_eq!(r["status"], "compared", "{r}");
        let f = rows(&r, "A.f", "changed");
        assert_eq!(f.len(), 1, "overloads remain distinct: {r}");
        assert_eq!(f[0]["before"]["id"], f[0]["after"]["id"]);
        for (name, kind) in [
            ("A.oldName", "removed"),
            ("A.newName", "added"),
            ("A.removedTest", "removed"),
            ("A.addedTest", "added"),
            ("A.before", "reordered"),
            ("A.after", "reordered"),
        ] {
            assert_eq!(rows(&r, name, kind).len(), 1, "{name} {kind}: {r}");
        }
        assert_eq!(r["unclassified_syntax_changes"], true);
        let moved = diff(
            "A.java",
            "class A {void m(){}} class B {}",
            "class A {} class B {void m(){}}",
        );
        assert_eq!(rows(&moved, "A.m", "removed").len(), 1);
        assert_eq!(rows(&moved, "B.m", "added").len(), 1);
        assert!(rows(&moved, "B.m", "reordered").is_empty());
    }
    #[test]
    fn typescript_named_functions_parse_and_asi_is_not_layout_only() {
        let old = "export function f(value: number):number { return value+1; }";
        let new = "export function f(value: number):number { return value+2; }";
        let r = diff("src/app.ts", old, new);
        assert_eq!(r["status"], "compared", "{r}");
        assert_eq!(rows(&r, "f", "changed").len(), 1);
        let asi = diff(
            "app.ts",
            "function f(){return 1}",
            "function f(){return\n1}",
        );
        assert_ne!(asi["status"], "layout_only", "{asi}");
        let template = diff(
            "app.ts",
            "function f(){return `a b`;}",
            "function f(){return `a  b`;}",
        );
        assert_ne!(template["status"], "layout_only", "{template}");
        assert_eq!(rows(&template, "f", "changed").len(), 1);
        let vars = diff("app.ts", "const v=1;", "const v=2;");
        assert_eq!(vars["unclassified_syntax_changes"], true, "{vars}");
    }
    #[test]
    fn invalid_unsupported_absent_and_cancellation_are_explicit() {
        let bad = diff("A.java", "class A {}", "class A { void a( {");
        assert_eq!(bad["status"], "unknown", "{bad}");
        assert_eq!(bad["reason"], "parse_error");
        assert_eq!(bad["side"], "after");
        assert_eq!(bad["changes"], json!([]));
        let unsupported = diff("pom.xml", "<a/>", "<b/>");
        assert_eq!(unsupported["status"], "unsupported");
        let cancelled = compare(
            "A.java",
            Some(b"class A{}"),
            Some(b"class B{}"),
            &AtomicBool::new(true),
        );
        assert_eq!(cancelled["status"], "unknown");
        let gone = compare(
            "A.java",
            Some(b"class A {void test(){}}"),
            None,
            &AtomicBool::new(false),
        );
        assert_eq!(gone["source_presence"]["after"], false);
        assert_eq!(rows(&gone, "A.test", "removed").len(), 1, "{gone}");
        let big = vec![b' '; MAX_TEXT + 1];
        let limited = compare(
            "A.java",
            Some(b"class A{}"),
            Some(&big),
            &AtomicBool::new(false),
        );
        assert_eq!(limited["reason"], "source_limit");
        let invalid = compare(
            "A.java",
            Some(b"class A{}"),
            Some(&[0xff]),
            &AtomicBool::new(false),
        );
        assert_eq!(invalid["reason"], "binary_or_non_utf8");
    }
    #[test]
    fn duplicate_symbol_ids_are_partial_not_arbitrarily_paired() {
        let r = diff(
            "A.java",
            "class A { void f(int x) {} void f(int y) {} }",
            "class A { void f(int x) {} }",
        );
        assert_eq!(r["status"], "partial", "{r}");
        assert_eq!(r["ambiguous_symbols"], 1);
        assert!(rows(&r, "A.f", "removed").is_empty());
        assert!(rows(&r, "A.f", "changed").is_empty());
    }
}
