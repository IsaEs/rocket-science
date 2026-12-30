//! Read-only symbol search (classes, interfaces, enums, records, methods,
//! functions) inside one verified worktree.
//!
//! It reuses the text-search pipeline unchanged: the same single Git
//! inventory, capability `Dir` reads (no symlink/hardlink following), one time
//! budget, byte budgets, per-hit revalidation and the final directory/HEAD/
//! branch check. Tree-sitter (Java, TypeScript, TSX) only decides where a
//! declaration is; this is not a compiler, type resolver or reference finder.
//! No source text is returned (only names, kinds and positions), so there is
//! nothing to redact. Files that do not parse cleanly are counted, never
//! guessed at.
use super::search::{
    Hit, Inventory, Limits, Loaded, ReadAhead, Scan, Skipped, StopOnDrop, Take, charge, load, note,
    revalidate, run,
};
use super::structural::Language;
use super::{Tree, Verified, parent, revision};
use anyhow::{Result, ensure};
use cap_std::fs::Dir;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tree_sitter::{Node, ParseOptions, Parser};

mod impact;
pub(super) use impact::impact_candidates;

pub const MAX_QUERY: usize = 128;
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
/// Matches kept for ranking before the scan stops (`candidates` partial reason).
const MAX_CANDIDATES: usize = 2000;
const MAX_NODES: usize = 250_000;
const MAX_DEPTH: usize = 64;
pub const KINDS: [&str; 10] = [
    "class",
    "interface",
    "enum",
    "record",
    "annotation",
    "type",
    "namespace",
    "method",
    "constructor",
    "function",
];
/// Known source languages without a parser here: counted, never hidden.
const OTHER_CODE: [&str; 17] = [
    "rs", "kt", "kts", "py", "go", "js", "jsx", "mjs", "cjs", "cs", "scala", "groovy", "c", "h",
    "cpp", "rb", "php",
];

fn validate(query: &str, kind: Option<&str>, limit: Option<usize>) -> Result<usize> {
    // Messages never echo the query.
    ensure!(!query.is_empty(), "Sembol adı boş");
    ensure!(
        query.len() <= MAX_QUERY,
        "Sembol adı en çok {MAX_QUERY} bayt olabilir"
    );
    ensure!(
        !query.chars().any(|c| c.is_control() || c.is_whitespace()),
        "Sembol adı boşluk veya kontrol karakteri içeremez"
    );
    if let Some(kind) = kind {
        ensure!(
            KINDS.contains(&kind),
            "Geçersiz sembol türü (izin verilenler: {})",
            KINDS.join(", ")
        );
    }
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    ensure!(
        (1..=MAX_LIMIT).contains(&limit),
        "Sonuç limiti 1 ile {MAX_LIMIT} arasında olmalı"
    );
    Ok(limit)
}

struct Query {
    raw: String,
    folded: String,
    ascii: bool,
    kind: Option<String>,
    qualified: bool,
}
impl Query {
    fn fold(&self, text: &str) -> String {
        if self.ascii {
            text.to_ascii_lowercase()
        } else {
            text.to_lowercase()
        }
    }
    /// 0 exact, 1 exact ignoring case, 2 prefix, 3 substring.
    fn rank(&self, name: &str, container: &str) -> Option<u8> {
        let target = if self.qualified && !container.is_empty() {
            format!("{container}.{name}")
        } else {
            name.to_owned()
        };
        if target == self.raw {
            return Some(0);
        }
        let folded = self.fold(&target);
        if folded == self.folded {
            Some(1)
        } else if folded.starts_with(&self.folded) {
            Some(2)
        } else if folded.contains(&self.folded) {
            Some(3)
        } else {
            None
        }
    }
}

struct Found {
    name: String,
    kind: &'static str,
    container: String,
    line: usize,
    end_line: usize,
    rank: u8,
}

/// Names come from the grammar's `name` field, so any non-empty, short,
/// control-free text is a legitimate name: identifiers (also with combining
/// marks), quoted TypeScript members (`"pay-now"`) and computed ones
/// (`[Symbol.iterator]`). Anything else is counted as unresolved, never skipped
/// silently.
const MAX_NAME: usize = 128;
/// A longer qualified container is not carried around: the declaration and
/// everything inside it are counted as unresolved instead.
const MAX_CONTAINER: usize = 512;

enum Stop {
    /// Too many nodes or too deep: the file is counted as unresolved.
    Complex,
    /// Deadline passed or the request was cancelled.
    Time,
}

/// Declaration kinds. `true` = may contain more declarations.
fn classify(lang: Language, kind: &str) -> Option<(&'static str, bool)> {
    match lang {
        Language::Java => Some(match kind {
            "class_declaration" => ("class", true),
            "interface_declaration" => ("interface", true),
            "enum_declaration" => ("enum", true),
            "record_declaration" => ("record", true),
            "annotation_type_declaration" => ("annotation", true),
            "method_declaration" => ("method", false),
            "constructor_declaration" | "compact_constructor_declaration" => ("constructor", false),
            _ => return None,
        }),
        _ => Some(match kind {
            "class_declaration" | "abstract_class_declaration" => ("class", true),
            "interface_declaration" => ("interface", true),
            "enum_declaration" => ("enum", true),
            "type_alias_declaration" => ("type", false),
            "internal_module" => ("namespace", true),
            "function_declaration" | "generator_function_declaration" | "function_signature" => {
                ("function", false)
            }
            "method_definition" | "method_signature" => ("method", false),
            _ => return None,
        }),
    }
}
/// Wrapper nodes whose children may hold declarations. Function and method
/// bodies are deliberately not entered: local declarations are out of scope.
fn passthrough(kind: &str) -> bool {
    matches!(
        kind,
        "program"
            | "export_statement"
            | "ambient_declaration"
            | "class_body"
            | "interface_body"
            | "enum_body"
            | "enum_body_declarations"
            | "annotation_type_body"
            | "statement_block"
            | "object_type"
            // `namespace X {}` is an expression statement in the TypeScript grammar.
            | "expression_statement"
    )
}
fn is_function_value(kind: &str) -> bool {
    matches!(kind, "arrow_function" | "function_expression" | "function")
}

struct Walk<'a> {
    lang: Language,
    bytes: &'a [u8],
    nodes: usize,
    deadline: Instant,
    cancel: &'a AtomicBool,
    query: &'a Query,
    /// Matches still accepted; filtering happens here, so nothing but matches
    /// (at most the candidate cap) is ever kept in memory.
    room: usize,
    overflow: bool,
    unresolved: usize,
    found: Vec<Found>,
}
impl Walk<'_> {
    /// Only static name shapes are accepted: identifiers, static string/number
    /// member names and computed members that are plain identifier/member
    /// chains (`[Symbol.iterator]`). Anything dynamic (calls, objects,
    /// patterns, defaults) is refused so no arbitrary source text, and no
    /// literal inside it, ever reaches a response.
    fn name_of(&self, node: Node<'_>) -> Option<String> {
        if node.end_byte() - node.start_byte() > 4 * MAX_NAME {
            return None;
        }
        let text = node.utf8_text(self.bytes).ok()?;
        let text = match node.kind() {
            "identifier"
            | "type_identifier"
            | "property_identifier"
            | "private_property_identifier" => text,
            "number" => text,
            "string" => text.get(1..text.len().checked_sub(1)?)?,
            "computed_property_name" => {
                let mut cursor = node.walk();
                let mut inner = node.named_children(&mut cursor);
                let only = inner.next()?;
                if inner.next().is_some() {
                    return None;
                }
                // Rebuilt from the allowed atoms only: comments or other
                // trivia between them never reach the response.
                return Some(format!("[{}]", self.canonical(only, 0)?))
                    .filter(|name| name.len() <= MAX_NAME);
            }
            _ => return None,
        };
        (!text.is_empty() && text.len() <= MAX_NAME && !text.chars().any(char::is_control))
            .then(|| text.to_owned())
    }
    /// `a.b.c` chains of identifiers, static strings and numbers, bounded in
    /// size and depth; `None` for anything else (calls, `a?.b`, templates ...).
    fn canonical(&self, node: Node<'_>, depth: usize) -> Option<String> {
        if depth > 8 || node.end_byte() - node.start_byte() > 4 * MAX_NAME {
            return None;
        }
        let atom = |n: Node<'_>| n.utf8_text(self.bytes).ok().map(str::to_owned);
        let text = match node.kind() {
            "identifier" | "property_identifier" | "string" | "number" => atom(node)?,
            "member_expression" => {
                let property = node.child_by_field_name("property")?;
                // `a?.b` is an optional chain, not a plain member.
                if property.kind() != "property_identifier"
                    || node.child_by_field_name("optional_chain").is_some()
                {
                    return None;
                }
                format!(
                    "{}.{}",
                    self.canonical(node.child_by_field_name("object")?, depth + 1)?,
                    atom(property)?
                )
            }
            _ => return None,
        };
        (text.len() <= MAX_NAME && !text.chars().any(char::is_control)).then_some(text)
    }
    fn record(
        &mut self,
        name: String,
        decl: Node<'_>,
        name_node: Node<'_>,
        kind: &'static str,
        container: &str,
    ) {
        if self.query.kind.as_deref().is_some_and(|k| k != kind) {
            return;
        }
        let Some(rank) = self.query.rank(&name, container) else {
            return;
        };
        if self.found.len() >= self.room {
            self.overflow = true;
            return;
        }
        self.found.push(Found {
            name,
            kind,
            container: container.to_owned(),
            line: name_node.start_position().row + 1,
            end_line: decl.end_position().row + 1,
            rank,
        });
    }
    fn visit(&mut self, node: Node<'_>, container: &str, depth: usize) -> Result<(), Stop> {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.nodes += 1;
            if self.nodes > MAX_NODES || depth > MAX_DEPTH {
                return Err(Stop::Complex);
            }
            if Instant::now() >= self.deadline || self.cancel.load(Ordering::Relaxed) {
                return Err(Stop::Time);
            }
            let kind = child.kind();
            if let Some((symbol, nested)) = classify(self.lang, kind) {
                let Some(name_node) = child.child_by_field_name("name") else {
                    self.unresolved += 1;
                    continue;
                };
                let Some(name) = self.name_of(name_node) else {
                    // An unnamed container hides its members: never promote
                    // them to the enclosing scope.
                    self.unresolved += 1;
                    continue;
                };
                let mut symbol = symbol;
                if symbol == "method"
                    && name == "constructor"
                    && !matches!(self.lang, Language::Java)
                {
                    symbol = "constructor";
                }
                let qualified = if nested {
                    let q = if container.is_empty() {
                        name.clone()
                    } else {
                        format!("{container}.{name}")
                    };
                    if q.len() > MAX_CONTAINER {
                        self.unresolved += 1;
                        continue;
                    }
                    Some(q)
                } else {
                    None
                };
                self.record(name, child, name_node, symbol, container);
                if let (Some(q), Some(body)) = (qualified, child.child_by_field_name("body")) {
                    self.visit(body, &q, depth + 1)?;
                }
            } else if !matches!(self.lang, Language::Java) {
                match kind {
                    "lexical_declaration" | "variable_declaration" => {
                        let mut inner = child.walk();
                        for declarator in child.named_children(&mut inner) {
                            if declarator.kind() == "variable_declarator"
                                && declarator
                                    .child_by_field_name("value")
                                    .is_some_and(|v| is_function_value(v.kind()))
                            {
                                self.field(declarator, "function", container);
                            }
                        }
                    }
                    "public_field_definition" => {
                        if child
                            .child_by_field_name("value")
                            .is_some_and(|v| is_function_value(v.kind()))
                        {
                            self.field(child, "method", container);
                        }
                    }
                    _ if passthrough(kind) => self.visit(child, container, depth + 1)?,
                    _ => {}
                }
            } else if passthrough(kind) {
                self.visit(child, container, depth + 1)?;
            }
        }
        Ok(())
    }
    fn field(&mut self, decl: Node<'_>, kind: &'static str, container: &str) {
        match decl
            .child_by_field_name("name")
            .and_then(|n| self.name_of(n).map(|name| (n, name)))
        {
            Some((name_node, name)) => self.record(name, decl, name_node, kind, container),
            None => self.unresolved += 1,
        }
    }
}

enum Parsed {
    Symbols {
        found: Vec<Found>,
        unresolved: usize,
        overflow: bool,
    },
    SyntaxError,
    TooComplex,
    TimedOut,
}
fn parse_symbols(
    parser: &mut Parser,
    lang: Language,
    bytes: &[u8],
    deadline: Instant,
    cancel: &AtomicBool,
    query: &Query,
    room: usize,
) -> Parsed {
    if parser.set_language(&lang.grammar()).is_err() {
        return Parsed::SyntaxError;
    }
    let mut progress =
        |_: &tree_sitter::ParseState| Instant::now() >= deadline || cancel.load(Ordering::Relaxed);
    let mut input = |offset: usize, _: tree_sitter::Point| bytes.get(offset..).unwrap_or_default();
    let tree = parser.parse_with_options(
        &mut input,
        None,
        Some(ParseOptions::new().progress_callback(&mut progress)),
    );
    let Some(tree) = tree else {
        parser.reset();
        return Parsed::TimedOut;
    };
    let root = tree.root_node();
    if root.has_error() {
        return Parsed::SyntaxError;
    }
    let mut walk = Walk {
        lang,
        bytes,
        nodes: 0,
        deadline,
        cancel,
        query,
        room,
        overflow: false,
        unresolved: 0,
        found: Vec::new(),
    };
    // The root (`program`) is itself a wrapper whose children are declarations.
    match walk.visit(root, "", 0) {
        Ok(()) => Parsed::Symbols {
            found: walk.found,
            unresolved: walk.unresolved,
            overflow: walk.overflow,
        },
        Err(Stop::Complex) => Parsed::TooComplex,
        Err(Stop::Time) => Parsed::TimedOut,
    }
}

const LANGUAGES: [&str; 3] = ["java", "typescript", "tsx"];
const SCOPE: &str = "declarations outside function bodies; no references, no type resolution";
/// Concurrent symbol scans (each parses on a blocking thread).
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
/// How long a search waits for a parse slot before answering "busy". Tests run many
/// searches in parallel on two slots, so they wait much longer than production.
#[cfg(not(test))]
pub(super) const SLOT_WAIT: Duration = Duration::from_secs(2);
#[cfg(test)]
pub(super) const SLOT_WAIT: Duration = Duration::from_secs(120);

const MATCHES: [&str; 4] = ["exact", "exact_ignore_case", "prefix", "substring"];

struct Candidate {
    rank: u8,
    path: String,
    found: Found,
    language: &'static str,
    revision: String,
    dirty: Option<bool>,
}

#[allow(clippy::too_many_arguments)]
fn scan(
    tree: Tree,
    dir: Dir,
    inventory: Inventory,
    query: &Query,
    limit: usize,
    limits: &Limits,
    started: Instant,
    cancel: &AtomicBool,
) -> Result<Scan> {
    let scan_deadline = started + limits.budget * 3 / 4;
    let final_deadline = started + limits.budget;
    let inventory_truncated = inventory.files.len() > limits.max_files;
    let mut skipped = Skipped::default();
    let mut partial: Vec<&'static str> = Vec::new();
    if inventory_truncated {
        note(&mut partial, "inventory");
    }
    let mut unsupported = 0usize;
    let mut candidates: Vec<Candidate> = Vec::new();
    let (mut scanned_files, mut scanned_bytes) = (0usize, 0u64);
    let mut parser = Parser::new();
    let workers = limits.read_workers.min(4);
    let ahead = (workers >= 2).then(|| {
        ReadAhead::new(
            inventory
                .files
                .iter()
                .take(limits.max_files)
                .filter(|p| Language::from_path(p).is_some() && !inventory.ignored.contains(*p))
                .cloned()
                .collect(),
            workers,
        )
    });
    #[cfg(test)]
    let ahead = ahead.map(|a| a.with_read_hook(limits.ahead_read.clone()));
    let mut eligible = 0usize;
    std::thread::scope(|scope| {
        // Releases the workers on every exit, including a panic of this consumer.
        let _release = ahead.as_ref().map(StopOnDrop);
        if let Some(ahead) = &ahead {
            for _ in 0..workers {
                scope.spawn(|| ahead.work(&dir, limits.max_bytes));
            }
        }
        'files: for path in inventory.files.iter().take(limits.max_files) {
            let Some(lang) = Language::from_path(path) else {
                let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
                if ext.is_some_and(|e| OTHER_CODE.contains(&e.as_str())) {
                    unsupported += 1;
                } else {
                    skipped.not_allowlisted += 1;
                }
                continue;
            };
            if inventory.ignored.contains(path) {
                skipped.ignored_tracked += 1;
                continue;
            }
            let slot = eligible;
            eligible += 1;
            if Instant::now() >= scan_deadline || cancel.load(Ordering::Relaxed) {
                note(&mut partial, "time");
                break;
            }
            let remaining = limits.max_bytes.saturating_sub(scanned_bytes);
            let fetched = match &ahead {
                Some(ahead) => match ahead.take(slot, path, scan_deadline, &|| {
                    cancel.load(Ordering::Relaxed)
                }) {
                    Take::Got(fetched) => Some(fetched),
                    Take::Halt => {
                        note(&mut partial, "time");
                        break;
                    }
                    Take::Mismatch => None,
                },
                None => None,
            };
            let (loaded, used) = match fetched {
                Some(fetched) if !fetched.parent_ok => {
                    skipped.not_regular += 1;
                    continue;
                }
                Some(fetched) => charge(fetched, remaining),
                None => {
                    let Ok((directory, name)) = parent(&dir, path) else {
                        skipped.not_regular += 1;
                        continue;
                    };
                    load(&directory, &name, remaining)
                }
            };
            scanned_bytes += used;
            let file = match loaded {
                Loaded::File(f) => f,
                Loaded::NotRegular => {
                    skipped.not_regular += 1;
                    continue;
                }
                Loaded::TooLarge => {
                    skipped.too_large += 1;
                    continue;
                }
                Loaded::Changed => {
                    skipped.changed_during_read += 1;
                    continue;
                }
                Loaded::OverBudget => {
                    note(&mut partial, "bytes");
                    break;
                }
            };
            scanned_files += 1;
            if file.bytes.contains(&0) {
                skipped.binary += 1;
                continue;
            }
            let Ok(text) = std::str::from_utf8(&file.bytes) else {
                skipped.non_utf8 += 1;
                continue;
            };
            // Exact prefilter: a symbol named X needs the text X in its file.
            let needle = query.folded.rsplit('.').next().unwrap_or(&query.folded);
            if !query.fold(text).contains(needle) {
                continue;
            }
            let room = MAX_CANDIDATES - candidates.len();
            let (found, overflow) = match parse_symbols(
                &mut parser,
                lang,
                &file.bytes,
                scan_deadline,
                cancel,
                query,
                room,
            ) {
                Parsed::Symbols {
                    found,
                    unresolved,
                    overflow,
                } => {
                    skipped.unresolved += unresolved;
                    (found, overflow)
                }
                Parsed::SyntaxError => {
                    skipped.parse_error += 1;
                    continue;
                }
                Parsed::TooComplex => {
                    skipped.unresolved += 1;
                    continue;
                }
                Parsed::TimedOut => {
                    note(&mut partial, "time");
                    break;
                }
            };
            let rev = (!found.is_empty()).then(|| revision(&tree, &file));
            for symbol in found {
                candidates.push(Candidate {
                    rank: symbol.rank,
                    path: path.clone(),
                    found: symbol,
                    language: lang.label(),
                    revision: rev.clone().unwrap_or_default(),
                    dirty: inventory.dirty.as_ref().map(|d| d.contains(path)),
                });
            }
            if overflow {
                note(&mut partial, "candidates");
                break 'files;
            }
        }
        if let Some(ahead) = &ahead {
            ahead.stop();
        }
    });
    let matched = candidates.len();
    candidates
        .sort_by(|a, b| (a.rank, &a.path, a.found.line).cmp(&(b.rank, &b.path, b.found.line)));
    if candidates.len() > limit {
        candidates.truncate(limit);
        note(&mut partial, "limit");
    }
    let mut hits: Vec<Hit> = candidates
        .into_iter()
        .map(|c| Hit {
            json: json!({
                "path": c.path,
                "line": c.found.line,
                "end_line": c.found.end_line,
                "name": c.found.name,
                "kind": c.found.kind,
                "container": (!c.found.container.is_empty()).then_some(c.found.container),
                "language": c.language,
                "match": MATCHES[usize::from(c.rank)],
                "revision": c.revision,
                "dirty": c.dirty
            }),
            path: c.path,
            revision: c.revision,
        })
        .collect();
    #[cfg(test)]
    if let Some(hook) = &limits.before_revalidate {
        hook();
    }
    let (stale, unverified, reread_files, reread) =
        revalidate(&tree, &dir, &mut hits, limits, final_deadline, &mut partial);
    let mut extra = serde_json::Map::new();
    extra.insert("kind".into(), json!(query.kind));
    extra.insert("languages".into(), json!(LANGUAGES));
    extra.insert("scope".into(), json!(SCOPE));
    extra.insert("unsupported_language_files".into(), json!(unsupported));
    extra.insert("matched".into(), json!(matched));
    extra.insert(
        "snapshot".into(),
        json!({
            "head": tree.head,
            "branch": tree.branch,
            "dirty_known": inventory.dirty.is_some(),
            "dirty_files": inventory.dirty.as_ref().map(|d| d.len())
        }),
    );
    Ok(Scan {
        tree,
        hits,
        partial,
        stale,
        unverified,
        skipped,
        scanned: (scanned_files, scanned_bytes),
        revalidated: (reread_files, reread),
        inventory_truncated,
        extra,
        symbols: true,
    })
}

pub(super) async fn search_symbols(
    tree: &Verified,
    query: String,
    kind: Option<String>,
    limit: Option<usize>,
    limits: Limits,
) -> Result<Value> {
    let limit = validate(&query, kind.as_deref(), limit)?;
    let q = Query {
        folded: if query.is_ascii() {
            query.to_ascii_lowercase()
        } else {
            query.to_lowercase()
        },
        ascii: query.is_ascii(),
        qualified: query.contains('.'),
        raw: query,
        kind,
    };
    // Parsing is CPU work: only a few searches may run at once, and a request
    // that is dropped (client gone, aborted) stops its scan at the next file.
    let permit = tokio::time::timeout(SLOT_WAIT, SLOTS.acquire())
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| {
            anyhow::anyhow!("Başka sembol aramaları sürüyor; birazdan tekrar deneyin")
        })?;
    let cancel = Arc::new(AtomicBool::new(false));
    struct Cancel(Arc<AtomicBool>);
    impl Drop for Cancel {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let _guard = Cancel(cancel.clone());
    let mut fallback = serde_json::Map::new();
    fallback.insert("kind".into(), json!(q.kind));
    fallback.insert("languages".into(), json!(LANGUAGES));
    fallback.insert("scope".into(), json!(SCOPE));
    fallback.insert("unsupported_language_files".into(), Value::Null);
    fallback.insert("matched".into(), Value::Null);
    fallback.insert(
        "snapshot".into(),
        json!({"head": tree.tree.head, "branch": tree.tree.branch, "dirty_known": false, "dirty_files": null}),
    );
    run(
        tree,
        limit,
        limits,
        true,
        fallback,
        Box::new(move |info, dir, inv, limits, started| {
            let result = scan(info, dir, inv, &q, limit, limits, started, &cancel);
            drop(permit);
            result
        }),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::super::search::tests::Fx;
    use super::super::{Action, candidates, execute, verify};
    use super::*;
    use std::{path::Path, sync::Arc};

    fn git(path: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    }
    async fn find(fx: &Fx, query: &str, kind: Option<&str>, limit: Option<usize>) -> Result<Value> {
        execute(
            &fx.tmp.path().join("state"),
            vec![fx.root.clone()],
            fx.profiles(),
            Action::SearchSymbols {
                tree: fx.tree_id().await,
                query: query.into(),
                kind: kind.map(str::to_owned),
                limit,
            },
        )
        .await
    }
    async fn with_limits(fx: &Fx, query: &str, limits: Limits) -> Value {
        let candidate = candidates(std::slice::from_ref(&fx.root), &fx.profiles())
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        let verified = verify(candidate).await.unwrap();
        search_symbols(&verified, query.into(), None, None, limits)
            .await
            .unwrap()
    }
    fn names(v: &Value) -> Vec<String> {
        v["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                format!(
                    "{}:{}:{}",
                    m["path"].as_str().unwrap(),
                    m["kind"].as_str().unwrap(),
                    m["name"].as_str().unwrap()
                )
            })
            .collect()
    }
    fn reasons(v: &Value) -> Vec<String> {
        v["partial_reasons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().unwrap().to_owned())
            .collect()
    }

    const JAVA: &[u8] = b"package demo;\n\
// class CommentedService {}\n\
public class OrderService {\n\
  private String label = \"class StringService {}\";\n\
  public OrderService() {}\n\
  public int total() {\n\
    class LocalHelper {}\n\
    return 1;\n\
  }\n\
  static class Inner {\n\
    void ship() {}\n\
  }\n\
  enum Mode { A, B }\n\
}\n\
interface OrderRepository { void save(); }\n\
record OrderId(long value) {}\n\
@interface Audited {}\n";
    const TS: &[u8] = b"export class OrderClient {\n\
  constructor() {}\n\
  send(): void {}\n\
  handler = () => 1;\n\
}\n\
export interface OrderDto { id: number }\n\
export type OrderKey = string;\n\
export enum OrderState { Open }\n\
export function orderTotal(): number { function inner() {} return 1 }\n\
export const orderLabel = () => 'x';\n\
const plain = 5;\n\
namespace Orders { export function build() {} }\n";

    #[tokio::test]
    async fn finds_java_and_typescript_declarations_with_kind_container_and_lines() {
        let fx = Fx::new(&[
            ("src/Order.java", JAVA),
            ("web/client.ts", TS),
            ("src/lib.rs", b"pub struct OrderRs;\nfn order_rs() {}\n"),
            ("src/main.kt", b"class OrderKt\n"),
            (".env", b"class OrderEnv {}\n"),
        ]);
        let found = find(&fx, "order", None, Some(200)).await.unwrap();
        let got = names(&found);
        for expected in [
            "src/Order.java:class:OrderService",
            "src/Order.java:constructor:OrderService",
            "src/Order.java:interface:OrderRepository",
            "src/Order.java:record:OrderId",
            "web/client.ts:class:OrderClient",
            "web/client.ts:interface:OrderDto",
            "web/client.ts:type:OrderKey",
            "web/client.ts:enum:OrderState",
            "web/client.ts:function:orderTotal",
            "web/client.ts:function:orderLabel",
        ] {
            assert!(got.iter().any(|g| g == expected), "{expected} in {got:?}");
        }
        // Comments, strings, local classes and nested function bodies are not symbols.
        for hidden in [
            "CommentedService",
            "StringService",
            "LocalHelper",
            "inner",
            "plain",
        ] {
            assert!(!got.iter().any(|g| g.ends_with(hidden)), "{hidden}");
        }
        assert!(
            !got.iter()
                .any(|g| g.starts_with("src/lib.rs") || g.starts_with(".env"))
        );
        let kinds = find(&fx, "Mode", Some("enum"), None).await.unwrap();
        assert_eq!(names(&kinds), ["src/Order.java:enum:Mode"]);
        assert_eq!(kinds["matches"][0]["container"], "OrderService");
        let ship = find(&fx, "OrderService.Inner.ship", None, None)
            .await
            .unwrap();
        assert_eq!(names(&ship), ["src/Order.java:method:ship"]);
        let m = &ship["matches"][0];
        assert_eq!(m["container"], "OrderService.Inner");
        assert_eq!(
            (m["line"].as_u64(), m["end_line"].as_u64()),
            (Some(11), Some(11))
        );
        assert_eq!(m["language"], "java");
        assert_eq!(m["dirty"], false);
        let ctor = find(&fx, "constructor", Some("constructor"), None)
            .await
            .unwrap();
        assert_eq!(names(&ctor), ["web/client.ts:constructor:constructor"]);
        let handler = find(&fx, "handler", None, None).await.unwrap();
        assert_eq!(names(&handler), ["web/client.ts:method:handler"]);
        let ns = find(&fx, "build", None, None).await.unwrap();
        assert_eq!(ns["matches"][0]["container"], "Orders");
        // Honest scope: unsupported source languages are counted, never silent.
        assert_eq!(found["unsupported_language_files"], 2);
        assert_eq!(found["languages"], json!(["java", "typescript", "tsx"]));
        assert_eq!(found["snapshot"]["dirty_known"], true);
        assert_eq!(found["complete"], true);
        assert!(found["matches"][0]["revision"].as_str().unwrap().len() >= 32);
    }

    #[tokio::test]
    async fn exact_matches_rank_first_then_prefix_then_substring() {
        let fx = Fx::new(&[(
            "A.java",
            b"class SuperOrder {}\nclass OrderBook {}\nclass Order {}\nclass order {}\n",
        )]);
        let found = find(&fx, "Order", None, None).await.unwrap();
        let order: Vec<_> = names(&found);
        assert_eq!(
            order,
            [
                "A.java:class:Order",
                "A.java:class:order",
                "A.java:class:OrderBook",
                "A.java:class:SuperOrder"
            ]
        );
        let limited = find(&fx, "Order", None, Some(1)).await.unwrap();
        assert_eq!(names(&limited), ["A.java:class:Order"]);
        assert_eq!(limited["complete"], false);
        assert_eq!(reasons(&limited), ["limit"]);
        assert_eq!(limited["matched"], 4);
    }

    #[tokio::test]
    async fn dirty_untracked_and_edited_files_are_current_and_marked_dirty() {
        let fx = Fx::new(&[
            ("A.java", b"class Alpha {}\n"),
            ("B.java", b"class Beta {}\n"),
        ]);
        std::fs::write(fx.tree.join("A.java"), "class Alpha {}\nclass Gamma {}\n").unwrap();
        std::fs::write(fx.tree.join("C.java"), "class Gamma2 {}\n").unwrap();
        let found = find(&fx, "gamma", None, None).await.unwrap();
        assert_eq!(names(&found), ["A.java:class:Gamma", "C.java:class:Gamma2"]);
        assert!(
            found["matches"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["dirty"] == true)
        );
        assert_eq!(found["snapshot"]["dirty_files"], 2);
        let clean = find(&fx, "Beta", None, None).await.unwrap();
        assert_eq!(clean["matches"][0]["dirty"], false);
        // Removed symbols disappear immediately: there is no index.
        std::fs::write(fx.tree.join("A.java"), "class Alpha {}\n").unwrap();
        let gone = find(&fx, "Gamma", None, None).await.unwrap();
        assert_eq!(names(&gone), ["C.java:class:Gamma2"]);
    }

    #[tokio::test]
    async fn unparsable_binary_non_utf8_and_gitignored_files_are_counted_not_guessed() {
        let fx = Fx::new(&[
            ("Bad.java", b"class Broken { void ( }\nclass Needle {}\n"),
            ("Good.java", b"class NeedleGood {}\n"),
            ("Zero.java", b"class NeedleZero {}\0\n"),
            ("Latin.java", b"class NeedleLatin {} // \xfd\n"),
            ("build/Gen.java", b"class NeedleBuild {}\n"),
            ("node_modules/x/Dep.ts", b"export class NeedleDep {}\n"),
            ("Other.java", b"class Unrelated {}\n"),
        ]);
        git(&fx.repo, &["add", "-f", "build/Gen.java"]);
        let found = find(&fx, "needle", None, None).await.unwrap();
        assert_eq!(names(&found), ["Good.java:class:NeedleGood"]);
        assert_eq!(found["skipped"]["parse_error"], 1);
        assert_eq!(found["skipped"]["binary"], 1);
        assert_eq!(found["skipped"]["non_utf8"], 1);
        assert_eq!(found["complete"], false, "a missing result is explicit");
        // Files that cannot contain the name are not parsed or counted.
        assert!(found["scanned"]["files"].as_u64().unwrap() >= 4);
    }

    #[tokio::test]
    async fn bad_input_is_refused_without_echoing_the_query() {
        let fx = Fx::new(&[("A.java", b"class A {}\n")]);
        for (query, kind, limit) in [
            ("", None, None),
            ("two words", None, None),
            ("tab\there", None, None),
            ("a", Some("struct"), None),
            ("a", None, Some(0)),
            ("a", None, Some(201)),
        ] {
            let err = find(&fx, query, kind, limit).await.unwrap_err().to_string();
            assert!(
                !err.contains("two words") && !err.contains("tab\t"),
                "{err}"
            );
        }
        let long = "x".repeat(MAX_QUERY + 1);
        let err = find(&fx, &long, None, None).await.unwrap_err().to_string();
        assert!(!err.contains(&long));
    }

    #[tokio::test]
    async fn changed_hit_file_and_moved_head_are_dropped_and_reported() {
        let fx = Fx::new(&[
            ("A.java", b"class Needle {}\n"),
            ("B.java", b"class NeedleB {}\n"),
        ]);
        let victim = fx.tree.join("A.java");
        let hook: Arc<dyn Fn() + Send + Sync> =
            Arc::new(move || std::fs::write(&victim, "class Needle { int more; }\n").unwrap());
        let found = with_limits(
            &fx,
            "needle",
            Limits {
                before_revalidate: Some(hook),
                ..Limits::default()
            },
        )
        .await;
        assert_eq!(names(&found), ["B.java:class:NeedleB"]);
        assert_eq!(found["stale"], json!({"files":1,"hits":1}));
        assert!(reasons(&found).contains(&"stale".to_owned()));
        assert_eq!(found["complete"], false);

        let tree = fx.tree.clone();
        let hook: Arc<dyn Fn() + Send + Sync> =
            Arc::new(move || git(&tree, &["commit", "-q", "--allow-empty", "-m", "moved"]));
        let moved = with_limits(
            &fx,
            "needle",
            Limits {
                before_final: Some(hook),
                ..Limits::default()
            },
        )
        .await;
        assert!(moved["matches"].as_array().unwrap().is_empty());
        assert!(reasons(&moved).contains(&"tree_changed".to_owned()));
    }

    #[tokio::test]
    async fn candidate_and_time_budgets_make_the_result_partial() {
        let fx = Fx::new(&[
            ("A.java", b"class Needle {}\n"),
            ("B.java", b"class Needle2 {}\n"),
        ]);
        let cut = with_limits(
            &fx,
            "needle",
            Limits {
                budget: Duration::ZERO,
                ..Limits::default()
            },
        )
        .await;
        assert_eq!(cut["complete"], false);
        assert!(reasons(&cut).contains(&"time".to_owned()));
        let few = with_limits(
            &fx,
            "needle",
            Limits {
                max_files: 1,
                ..Limits::default()
            },
        )
        .await;
        assert_eq!(few["inventory_truncated"], true);
        assert_eq!(few["complete"], false);
    }

    #[tokio::test]
    async fn quoted_computed_compact_constructor_and_unicode_names_are_found_with_containers() {
        let fx = Fx::new(&[
            (
                "Service.ts",
                "class Service { \"pay-now\"() {} [Symbol.iterator]() {} #hidden() {} }\n".as_bytes(),
            ),
            (
                "Order.java",
                b"record Order(int id) { Order { if (id < 0) throw new IllegalArgumentException(); } void ship() {} }\n",
            ),
            (
                "Cafe.java",
                "class Cafe\u{301} { void pay() {} }\n".as_bytes(),
            ),
        ]);
        let m = find(&fx, "iterator", Some("method"), None).await.unwrap();
        assert_eq!(names(&m), ["Service.ts:method:[Symbol.iterator]"]);
        assert_eq!(m["matches"][0]["container"], "Service");
        assert_eq!(m["complete"], true);
        let q = find(&fx, "pay-now", None, None).await.unwrap();
        assert_eq!(names(&q), ["Service.ts:method:pay-now"]);
        assert_eq!(
            names(&find(&fx, "#hidden", None, None).await.unwrap()),
            ["Service.ts:method:#hidden"]
        );
        let c = find(&fx, "Order", Some("constructor"), None).await.unwrap();
        assert_eq!(names(&c), ["Order.java:constructor:Order"]);
        assert_eq!(c["matches"][0]["container"], "Order");
        let u = find(&fx, "pay", None, None).await.unwrap();
        let cafe = u["matches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["path"] == "Cafe.java")
            .unwrap();
        assert_eq!(
            cafe["container"], "Cafe\u{301}",
            "never promoted to top level"
        );
        let class = find(&fx, "Cafe", Some("class"), None).await.unwrap();
        assert_eq!(names(&class), ["Cafe.java:class:Cafe\u{301}"]);
    }

    #[tokio::test]
    async fn unresolvable_scopes_are_counted_and_never_promoted_to_top_level() {
        // 6 nested classes with 120-char names: the qualified scope passes the
        // cap, so everything inside is reported as unresolved, not as top-level.
        let mut src = String::new();
        for i in 0..6 {
            src.push_str(&format!("class N{i}{} {{\n", "x".repeat(118)));
        }
        src.push_str("void deep() {}\n");
        src.push_str(&"}\n".repeat(6));
        let fx = Fx::new(&[("Deep.java", src.as_bytes())]);
        let found = find(&fx, "deep", None, None).await.unwrap();
        assert!(found["matches"].as_array().unwrap().is_empty());
        assert_eq!(found["complete"], false);
        assert!(found["skipped"]["unresolved"].as_u64().unwrap() >= 1);
    }

    #[tokio::test]
    async fn walk_keeps_only_bounded_matches_in_memory() {
        // ~500 KiB of valid Java: 60 nested classes and 24 000 methods.
        let mut src = String::new();
        for i in 0..60 {
            src.push_str(&format!("class C{i} {{\n"));
        }
        for i in 0..24_000 {
            src.push_str(&format!("void m{i}() {{}}\n"));
        }
        src.push_str(&"}\n".repeat(60));
        assert!(src.len() < 512 * 1024);
        let query = |text: &str| Query {
            raw: text.into(),
            folded: text.to_ascii_lowercase(),
            ascii: true,
            kind: None,
            qualified: false,
        };
        let cancel = AtomicBool::new(false);
        let mut parser = Parser::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        let miss = parse_symbols(
            &mut parser,
            Language::Java,
            src.as_bytes(),
            deadline,
            &cancel,
            &query("zzz"),
            50,
        );
        match miss {
            Parsed::Symbols {
                found, overflow, ..
            } => assert!(found.is_empty() && !overflow),
            _ => panic!("valid source"),
        }
        let all = parse_symbols(
            &mut parser,
            Language::Java,
            src.as_bytes(),
            deadline,
            &cancel,
            &query("m"),
            50,
        );
        match all {
            Parsed::Symbols {
                found, overflow, ..
            } => {
                assert_eq!(found.len(), 50, "bounded by the room, not by the file");
                assert!(overflow);
                // Containers stay short even at depth 60.
                assert!(found.iter().all(|f| f.container.len() <= MAX_CONTAINER));
            }
            _ => panic!("valid source"),
        }
        // A cancelled request stops at the next node.
        cancel.store(true, Ordering::Relaxed);
        assert!(matches!(
            parse_symbols(
                &mut parser,
                Language::Java,
                src.as_bytes(),
                deadline,
                &cancel,
                &query("m"),
                50
            ),
            Parsed::TimedOut
        ));
    }

    #[tokio::test]
    async fn inventory_timeout_keeps_the_symbol_schema_with_explicit_unknowns() {
        let fx = Fx::new(&[("A.java", b"class Needle {}\n")]);
        let cut = with_limits(
            &fx,
            "needle",
            Limits {
                budget: Duration::ZERO,
                ..Limits::default()
            },
        )
        .await;
        for key in [
            "snapshot",
            "kind",
            "languages",
            "scope",
            "unsupported_language_files",
            "matched",
        ] {
            assert!(cut.get(key).is_some(), "{key}");
        }
        assert_eq!(cut["snapshot"]["dirty_known"], false);
        assert!(cut["matched"].is_null());
        assert!(cut["skipped"].get("unresolved").is_some());
    }

    #[tokio::test]
    async fn dynamic_names_never_leak_source_text_and_are_unresolved() {
        let fx = Fx::new(&[(
            "Test.ts",
            b"class Test {\n  [lookup(\"SYNTHETIC_PRIVATE_LITERAL_A\")]() { return 1 }\n  [validate({key:\"SYNTHETIC_PRIVATE_LITERAL_B\"})]() { return 2 }\n  [Symbol.iterator]() {}\n  [a?.b]() {}\n}\nconst {hidden = \"SYNTHETIC_PRIVATE_LITERAL_C\"} = () => 1;\nconst [first] = () => 2;\n",
        )]);
        for query in ["lookup", "validate", "hidden", "first", "SYNTHETIC", "key"] {
            let found = find(&fx, query, None, None).await.unwrap();
            let body = found.to_string();
            assert!(
                !body.contains("SYNTHETIC_PRIVATE_LITERAL"),
                "{query}: {body}"
            );
            assert!(found["matches"].as_array().unwrap().is_empty(), "{query}");
            assert_eq!(found["complete"], false, "{query}");
            assert!(
                found["skipped"]["unresolved"].as_u64().unwrap() >= 1,
                "{query}"
            );
        }
        let safe = find(&fx, "iterator", None, None).await.unwrap();
        assert_eq!(names(&safe), ["Test.ts:method:[Symbol.iterator]"]);
    }

    #[tokio::test]
    async fn computed_names_are_rebuilt_without_comments_or_trivia() {
        let fx = Fx::new(&[(
            "Service.ts",
            b"class Service {\n  [Symbol /* SYNTHETIC_PRIVATE_COMMENT */ .iterator]() {}\n  [a.b.c.d.e.f.g.h.i.j.k.l]() {}\n}\n",
        )]);
        let found = find(&fx, "iterator", None, None).await.unwrap();
        assert_eq!(names(&found), ["Service.ts:method:[Symbol.iterator]"]);
        assert!(!found.to_string().contains("SYNTHETIC_PRIVATE_COMMENT"));
        let comment = find(&fx, "SYNTHETIC_PRIVATE_COMMENT", None, None)
            .await
            .unwrap();
        assert!(comment["matches"].as_array().unwrap().is_empty());
        assert!(!comment.to_string().contains("SYNTHETIC_PRIVATE_COMMENT"));
        // Over-deep member chains are unresolved, not walked without bound.
        let deep = find(&fx, "l", Some("method"), None).await.unwrap();
        assert!(deep["skipped"]["unresolved"].as_u64().unwrap() >= 1);
    }

    #[tokio::test]
    async fn search_writes_nothing() {
        let fx = Fx::new(&[("A.java", JAVA), ("b.ts", TS)]);
        let before = fx.snapshot();
        let _ = find(&fx, "Order", None, None).await.unwrap();
        assert_eq!(before, fx.snapshot());
    }
}
