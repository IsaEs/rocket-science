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
use super::search::{Hit, Inventory, Limits, Loaded, Scan, Skipped, load, note, revalidate, run};
use super::structural::{Language, identifier};
use super::{Tree, Verified, parent, revision};
use anyhow::{Result, ensure};
use cap_std::fs::Dir;
use serde_json::{Value, json};
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;
use tree_sitter::{Node, ParseOptions, Parser};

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
            "constructor_declaration" => ("constructor", false),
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
    found: Vec<Found>,
}
impl Walk<'_> {
    fn push(&mut self, name_node: Node<'_>, decl: Node<'_>, kind: &'static str, container: &str) {
        if let Some(name) = identifier(name_node, self.bytes) {
            self.found.push(Found {
                name,
                kind,
                container: container.to_owned(),
                line: name_node.start_position().row + 1,
                end_line: decl.end_position().row + 1,
            });
        }
    }
    fn visit(&mut self, node: Node<'_>, container: &str, depth: usize) -> Result<(), &'static str> {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.nodes += 1;
            if self.nodes > MAX_NODES || depth > MAX_DEPTH || Instant::now() >= self.deadline {
                return Err("limit");
            }
            let kind = child.kind();
            if let Some((symbol, nested)) = classify(self.lang, kind) {
                let name_node = child.child_by_field_name("name");
                let mut symbol = symbol;
                if symbol == "method"
                    && name_node.is_some_and(|n| n.utf8_text(self.bytes) == Ok("constructor"))
                    && !matches!(self.lang, Language::Java)
                {
                    symbol = "constructor";
                }
                if let Some(name_node) = name_node {
                    self.push(name_node, child, symbol, container);
                    if nested && let Some(body) = child.child_by_field_name("body") {
                        let name = identifier(name_node, self.bytes).unwrap_or_default();
                        let qualified = if container.is_empty() {
                            name
                        } else {
                            format!("{container}.{name}")
                        };
                        self.visit(body, &qualified, depth + 1)?;
                    }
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
                                && let Some(name_node) = declarator.child_by_field_name("name")
                            {
                                self.push(name_node, declarator, "function", container);
                            }
                        }
                    }
                    "public_field_definition" => {
                        if child
                            .child_by_field_name("value")
                            .is_some_and(|v| is_function_value(v.kind()))
                            && let Some(name_node) = child.child_by_field_name("name")
                        {
                            self.push(name_node, child, "method", container);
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
}

enum Parsed {
    Symbols(Vec<Found>),
    SyntaxError,
    TimedOut,
}
fn parse_symbols(parser: &mut Parser, lang: Language, bytes: &[u8], deadline: Instant) -> Parsed {
    if parser.set_language(&lang.grammar()).is_err() {
        return Parsed::SyntaxError;
    }
    let mut progress = |_: &tree_sitter::ParseState| Instant::now() >= deadline;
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
        found: Vec::new(),
    };
    // The root (`program`) is itself a wrapper whose children are declarations.
    match walk.visit(root, "", 0) {
        Ok(()) => Parsed::Symbols(walk.found),
        Err(_) => Parsed::TimedOut,
    }
}
const MATCHES: [&str; 4] = ["exact", "exact_ignore_case", "prefix", "substring"];

struct Candidate {
    rank: u8,
    path: String,
    found: Found,
    language: &'static str,
    revision: String,
    dirty: Option<bool>,
}

fn scan(
    tree: Tree,
    dir: Dir,
    inventory: Inventory,
    query: &Query,
    limit: usize,
    limits: &Limits,
    started: Instant,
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
        if Instant::now() >= scan_deadline {
            note(&mut partial, "time");
            break;
        }
        let Ok((directory, name)) = parent(&dir, path) else {
            skipped.not_regular += 1;
            continue;
        };
        let (loaded, used) = load(
            &directory,
            &name,
            limits.max_bytes.saturating_sub(scanned_bytes),
        );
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
        let found = match parse_symbols(&mut parser, lang, &file.bytes, scan_deadline) {
            Parsed::Symbols(found) => found,
            Parsed::SyntaxError => {
                skipped.parse_error += 1;
                continue;
            }
            Parsed::TimedOut => {
                note(&mut partial, "time");
                break;
            }
        };
        let mut rev: Option<String> = None;
        for symbol in found {
            if query.kind.as_deref().is_some_and(|k| k != symbol.kind) {
                continue;
            }
            let Some(rank) = query.rank(&symbol.name, &symbol.container) else {
                continue;
            };
            if candidates.len() == MAX_CANDIDATES {
                note(&mut partial, "candidates");
                break 'files;
            }
            let revision = rev.get_or_insert_with(|| revision(&tree, &file)).clone();
            candidates.push(Candidate {
                rank,
                path: path.clone(),
                found: symbol,
                language: lang.label(),
                revision,
                dirty: inventory.dirty.as_ref().map(|d| d.contains(path)),
            });
        }
    }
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
    extra.insert("languages".into(), json!(["java", "typescript", "tsx"]));
    extra.insert(
        "scope".into(),
        json!("declarations outside function bodies; no references, no type resolution"),
    );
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
    run(
        tree,
        limit,
        limits,
        true,
        Box::new(move |info, dir, inv, limits, started| {
            scan(info, dir, inv, &q, limit, limits, started)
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
    async fn search_writes_nothing() {
        let fx = Fx::new(&[("A.java", JAVA), ("b.ts", TS)]);
        let before = fx.snapshot();
        let _ = find(&fx, "Order", None, None).await.unwrap();
        assert_eq!(before, fx.snapshot());
    }
}
