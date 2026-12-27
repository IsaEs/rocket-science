//! Evidence-based impact and test candidates for one symbol name.
//!
//! Same pipeline as the symbol search (one Git inventory, capability reads,
//! one time budget, per-hit revalidation, final identity check). For every
//! Java/TypeScript/TSX file that contains the name as a whole word it records
//! where the name occurs, and Tree-sitter tells which of those occurrences are
//! the declarations themselves. Everything else is a *candidate*, labelled
//! with the evidence that produced it (`import`, `word`, `name_convention`)
//! and a coarse confidence (`medium` or `low`, never `high`). This is not a
//! call graph or a type resolver: a name match can be a different symbol, a
//! comment or a string, and a real caller can be missing (other languages,
//! reflection, generated code, multi-line imports). No source text is returned,
//! only paths, lines and kinds of evidence.
use super::{Found, MAX_NAME, Parsed, Query, SLOTS, parse_symbols};
use crate::project_workspace::search::{
    Hit, Inventory, Limits, Loaded, Scan, Skipped, load, note, revalidate, run,
};
use crate::project_workspace::structural::Language;
use crate::project_workspace::{Tree, Verified, parent, revision};
use anyhow::{Result, ensure};
use cap_std::fs::Dir;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tree_sitter::Parser;

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
/// Files that mention the name; more than this makes the result partial.
const MAX_CANDIDATE_FILES: usize = 2000;
/// Occurrences remembered per file (the rest are only counted).
const MAX_LINES_KEPT: usize = 200;
/// Lines shown per candidate.
const SHOWN_LINES: usize = 5;
const SCOPE: &str = "whole-word name matches in Java/TypeScript/TSX files plus declaration sites; name evidence only, no call graph, no type resolution, no coverage";

fn validate(symbol: &str, limit: Option<usize>) -> Result<usize> {
    // Messages never echo the symbol.
    ensure!(
        !symbol.is_empty() && symbol.len() <= MAX_NAME,
        "Sembol adı 1-{MAX_NAME} bayt olmalı"
    );
    let mut chars = symbol.chars();
    let first = chars.next().unwrap_or(' ');
    ensure!(
        (first.is_alphabetic() || first == '_' || first == '$') && chars.all(is_ident),
        "Sembol adı tek bir tanımlayıcı olmalı (harf, rakam, _ ve $)"
    );
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    ensure!(
        (1..=MAX_LIMIT).contains(&limit),
        "Sonuç limiti 1 ile {MAX_LIMIT} arasında olmalı"
    );
    Ok(limit)
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Byte offsets of whole-word occurrences of `name` in `line`.
fn word_hits(line: &str, name: &str) -> Vec<usize> {
    line.match_indices(name)
        .filter(|(at, _)| {
            !line[..*at].chars().next_back().is_some_and(is_ident)
                && !line[at + name.len()..].chars().next().is_some_and(is_ident)
        })
        .map(|(at, _)| at)
        .collect()
}

pub(super) fn is_test_path(path: &str) -> bool {
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
    let Some((stem, ext)) = file.rsplit_once('.') else {
        return false;
    };
    match ext {
        "java" => {
            dir.contains("src/test/") || dir.starts_with("test/") || test_stem(stem, ext) != stem
        }
        "ts" | "tsx" => {
            stem.ends_with(".test")
                || stem.ends_with(".spec")
                || dir.split('/').any(|d| d == "__tests__")
        }
        _ => false,
    }
}

/// File stem without the usual test marker (`OrderServiceTest` -> `OrderService`).
fn test_stem<'a>(stem: &'a str, ext: &str) -> &'a str {
    let markers: &[&str] = if ext == "java" {
        &["ITCase", "Tests", "Test", "IT"]
    } else {
        &[".test", ".spec"]
    };
    for m in markers {
        if let Some(rest) = stem.strip_suffix(m)
            && !rest.is_empty()
        {
            return rest;
        }
    }
    stem
}

fn stem_of(path: &str) -> (&str, &str) {
    let file = path.rsplit_once('/').map_or(path, |(_, f)| f);
    file.rsplit_once('.').unwrap_or((file, ""))
}

/// One file that mentions the name.
struct FileMention {
    path: String,
    language: &'static str,
    revision: String,
    dirty: Option<bool>,
    /// `(line, is_import)` of non-declaration occurrences, in order.
    lines: Vec<(usize, bool)>,
    /// Occurrences beyond `MAX_LINES_KEPT`, counted only.
    extra: usize,
    defs: Vec<Found>,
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
    let mut mentions: Vec<FileMention> = Vec::new();
    // Test files seen in the inventory, for the file-name convention.
    let mut test_stems: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let (mut scanned_files, mut scanned_bytes) = (0usize, 0u64);
    let mut parser = Parser::new();
    let name = query.raw.as_str();
    for path in inventory.files.iter().take(limits.max_files) {
        let Some(lang) = Language::from_path(path) else {
            let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
            if ext.is_some_and(|e| super::OTHER_CODE.contains(&e.as_str())) {
                unsupported += 1;
            } else {
                skipped.not_allowlisted += 1;
            }
            continue;
        };
        if is_test_path(path) {
            let (stem, ext) = stem_of(path);
            test_stems
                .entry(test_stem(stem, ext).to_owned())
                .or_default()
                .push(path.clone());
        }
        if inventory.ignored.contains(path) {
            skipped.ignored_tracked += 1;
            continue;
        }
        if Instant::now() >= scan_deadline || cancel.load(Ordering::Relaxed) {
            note(&mut partial, "time");
            break;
        }
        let Ok((directory, file_name)) = parent(&dir, path) else {
            skipped.not_regular += 1;
            continue;
        };
        let (loaded, used) = load(
            &directory,
            &file_name,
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
        if !text.contains(name) {
            continue;
        }
        let mut occurrences: Vec<(usize, bool)> = Vec::new();
        for (index, line) in text.lines().enumerate() {
            if !word_hits(line, name).is_empty() {
                let import = line.trim_start().starts_with("import ");
                occurrences.push((index + 1, import));
            }
        }
        if occurrences.is_empty() {
            continue;
        }
        let found = match parse_symbols(
            &mut parser,
            lang,
            &file.bytes,
            scan_deadline,
            cancel,
            query,
            MAX_LINES_KEPT,
        ) {
            Parsed::Symbols {
                found,
                unresolved,
                overflow,
            } => {
                skipped.unresolved += unresolved;
                if overflow {
                    note(&mut partial, "candidates");
                }
                found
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
        let defs: Vec<Found> = found.into_iter().filter(|f| f.rank == 0).collect();
        let declared: BTreeSet<usize> = defs.iter().map(|d| d.line).collect();
        let mut lines: Vec<(usize, bool)> = occurrences
            .into_iter()
            .filter(|(line, _)| !declared.contains(line))
            .collect();
        let extra = lines.len().saturating_sub(MAX_LINES_KEPT);
        lines.truncate(MAX_LINES_KEPT);
        if lines.is_empty() && defs.is_empty() {
            continue;
        }
        if mentions.len() == MAX_CANDIDATE_FILES {
            note(&mut partial, "candidates");
            break;
        }
        mentions.push(FileMention {
            path: path.clone(),
            language: lang.label(),
            revision: revision(&tree, &file),
            dirty: inventory.dirty.as_ref().map(|d| d.contains(path)),
            lines,
            extra,
            defs,
        });
    }

    // Declarations: distinct (file, container) pairs decide ambiguity.
    let sites: BTreeSet<(&str, &str)> = mentions
        .iter()
        .flat_map(|m| {
            m.defs
                .iter()
                .map(|d| (m.path.as_str(), d.container.as_str()))
        })
        .collect();
    let definitions: usize = mentions.iter().map(|m| m.defs.len()).sum();
    let ambiguous = sites.len() > 1;
    let def_stems: BTreeSet<&str> = mentions
        .iter()
        .filter(|m| !m.defs.is_empty())
        .map(|m| stem_of(&m.path).0)
        .collect();
    let def_paths: BTreeSet<&str> = mentions
        .iter()
        .filter(|m| !m.defs.is_empty())
        .map(|m| m.path.as_str())
        .collect();
    let mentioned: BTreeSet<&str> = mentions.iter().map(|m| m.path.as_str()).collect();

    struct Row {
        order: (u8, u8),
        path: String,
        json: Value,
        revision: String,
    }
    let mut rows: Vec<Row> = Vec::new();
    let shown = |m: &FileMention| -> Vec<Value> {
        m.lines
            .iter()
            .take(SHOWN_LINES)
            .map(|(line, import)| json!({"line": line, "evidence": if *import {"import"} else {"word"}}))
            .collect()
    };
    for m in &mentions {
        for d in &m.defs {
            rows.push(Row {
                order: (0, 0),
                path: m.path.clone(),
                json: json!({
                    "role": "definition", "path": m.path, "line": d.line, "end_line": d.end_line,
                    "kind": d.kind, "container": (!d.container.is_empty()).then(|| d.container.clone()),
                    "language": m.language, "revision": m.revision, "dirty": m.dirty
                }),
                revision: m.revision.clone(),
            });
        }
        if m.lines.is_empty() {
            continue;
        }
        let test = is_test_path(&m.path);
        let (stem, ext) = stem_of(&m.path);
        let convention = test && def_stems.contains(test_stem(stem, ext));
        let imports = m.lines.iter().any(|(_, import)| *import);
        let mut evidence: Vec<&str> = Vec::new();
        if imports {
            evidence.push("import");
        }
        if m.lines.iter().any(|(_, import)| !*import) {
            evidence.push("word");
        }
        if convention {
            evidence.push("name_convention");
        }
        // Medium needs a declaration to compare against, a single candidate
        // declaration and either an import or a naming convention.
        let confidence = if definitions == 0 || ambiguous || !(imports || convention) {
            "low"
        } else {
            "medium"
        };
        rows.push(Row {
            order: (if test { 1 } else { 2 }, u8::from(confidence == "low")),
            path: m.path.clone(),
            json: json!({
                "role": if test { "test" } else { "reference" },
                "path": m.path, "confidence": confidence, "evidence": evidence,
                "occurrences": m.lines.len() + m.extra,
                "lines": shown(m),
                "language": m.language, "revision": m.revision, "dirty": m.dirty
            }),
            revision: m.revision.clone(),
        });
    }
    // Conventionally named tests of a declaring file that do not mention the
    // name at all: listed as a weaker, name-only hint.
    let mut unmentioned = 0usize;
    for stem in &def_stems {
        for path in test_stems.get(*stem).into_iter().flatten() {
            if !mentioned.contains(path.as_str()) && !def_paths.contains(path.as_str()) {
                unmentioned += 1;
                rows.push(Row {
                    order: (1, 2),
                    path: path.clone(),
                    json: json!({
                        "role": "test", "path": path, "confidence": "low",
                        "evidence": ["name_convention"], "occurrences": 0, "lines": [],
                        "language": Language::from_path(path).map(Language::label),
                        "revision": null, "dirty": null
                    }),
                    revision: String::new(),
                });
            }
        }
    }
    rows.sort_by(|a, b| (a.order, &a.path).cmp(&(b.order, &b.path)));
    let total_rows = rows.len();
    if rows.len() > limit {
        rows.truncate(limit);
        note(&mut partial, "limit");
    }
    let mut hits: Vec<Hit> = rows
        .into_iter()
        .map(|r| Hit {
            json: r.json,
            path: r.path,
            revision: r.revision,
        })
        .collect();
    // Convention-only rows were never read, so they carry no revision to
    // verify; keep them aside from the revalidated list.
    let (mut verified, name_only): (Vec<Hit>, Vec<Hit>) =
        hits.drain(..).partition(|h| !h.revision.is_empty());
    #[cfg(test)]
    if let Some(hook) = &limits.before_revalidate {
        hook();
    }
    let (stale, unverified, reread_files, reread) = revalidate(
        &tree,
        &dir,
        &mut verified,
        limits,
        final_deadline,
        &mut partial,
    );
    verified.extend(name_only);
    verified.sort_by_key(|h| {
        let order = match h.json["role"].as_str() {
            Some("definition") => 0,
            Some("test") => 1,
            _ => 2,
        };
        (order, h.json["confidence"] == "low", h.path.clone())
    });
    let mut extra = serde_json::Map::new();
    extra.insert("symbol".into(), json!(query.raw));
    extra.insert("languages".into(), json!(super::LANGUAGES));
    extra.insert("scope".into(), json!(SCOPE));
    extra.insert("unsupported_language_files".into(), json!(unsupported));
    extra.insert("matched".into(), json!(total_rows));
    extra.insert("definitions".into(), json!(definitions));
    extra.insert("ambiguous".into(), json!(ambiguous));
    extra.insert(
        "status".into(),
        json!(if definitions == 0 {
            "unknown"
        } else {
            "candidates"
        }),
    );
    extra.insert("name_only_tests".into(), json!(unmentioned));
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
        hits: verified,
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

pub(in crate::project_workspace) async fn impact_candidates(
    tree: &Verified,
    symbol: String,
    limit: Option<usize>,
    limits: Limits,
) -> Result<Value> {
    let limit = validate(&symbol, limit)?;
    let q = Query {
        folded: symbol.to_lowercase(),
        ascii: symbol.is_ascii(),
        qualified: false,
        raw: symbol,
        kind: None,
    };
    let permit = tokio::time::timeout(Duration::from_secs(2), SLOTS.acquire())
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
    fallback.insert("symbol".into(), json!(q.raw));
    fallback.insert("languages".into(), json!(super::LANGUAGES));
    fallback.insert("scope".into(), json!(SCOPE));
    fallback.insert("unsupported_language_files".into(), Value::Null);
    fallback.insert("matched".into(), Value::Null);
    fallback.insert("definitions".into(), Value::Null);
    fallback.insert("ambiguous".into(), Value::Null);
    fallback.insert("status".into(), json!("unknown"));
    fallback.insert("name_only_tests".into(), Value::Null);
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
    use super::super::super::search::tests::Fx;
    use super::super::super::{Action, execute};
    use super::*;

    const SERVICE: &[u8] = b"package demo.svc;\n\
public class OrderService {\n\
  public int total() { return 1; }\n\
}\n";
    const CALLER: &[u8] = b"package demo.web;\n\
import demo.svc.OrderService;\n\
public class Checkout {\n\
  OrderService service;\n\
  // OrderServiceX is another name\n\
}\n";
    const TEST: &[u8] = b"package demo.svc;\n\
import org.junit.Test;\n\
public class OrderServiceTest {\n\
  OrderService s = new OrderService();\n\
}\n";

    async fn impact(fx: &Fx, symbol: &str) -> Result<Value> {
        execute(
            &fx.tmp.path().join("state"),
            vec![fx.root.clone()],
            fx.profiles(),
            Action::Impact {
                tree: fx.tree_id().await,
                symbol: symbol.into(),
                limit: None,
            },
        )
        .await
    }
    fn row<'a>(v: &'a Value, path: &str) -> &'a Value {
        v["matches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["path"] == path)
            .unwrap_or_else(|| panic!("missing {path}: {v}"))
    }

    #[tokio::test]
    async fn separates_definition_tests_and_references_with_evidence() {
        let fx = Fx::new(&[
            ("src/main/java/demo/svc/OrderService.java", SERVICE),
            ("src/main/java/demo/web/Checkout.java", CALLER),
            ("src/test/java/demo/svc/OrderServiceTest.java", TEST),
            (
                "src/test/java/demo/svc/OrderServiceIT.java",
                b"class OrderServiceIT {}\n",
            ),
            ("src/main/java/demo/Other.java", b"class Other { int x; }\n"),
        ]);
        let v = impact(&fx, "OrderService").await.unwrap();
        assert_eq!(v["status"], "candidates");
        assert_eq!(v["ambiguous"], false);
        assert_eq!(v["complete"], true, "{v}");
        let def = row(&v, "src/main/java/demo/svc/OrderService.java");
        assert_eq!(def["role"], "definition");
        assert_eq!(def["kind"], "class");
        let caller = row(&v, "src/main/java/demo/web/Checkout.java");
        assert_eq!(caller["role"], "reference");
        assert_eq!(caller["confidence"], "medium");
        assert_eq!(caller["evidence"], json!(["import", "word"]));
        // The comment mentions only OrderServiceX: not a whole-word match there.
        assert_eq!(caller["occurrences"], 2);
        let test = row(&v, "src/test/java/demo/svc/OrderServiceTest.java");
        assert_eq!(test["role"], "test");
        assert_eq!(test["confidence"], "medium");
        // Name convention only: listed, but weak and unverified.
        let it = row(&v, "src/test/java/demo/svc/OrderServiceIT.java");
        assert_eq!(it["confidence"], "low");
        assert_eq!(it["evidence"], json!(["name_convention"]));
        assert!(
            v["matches"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["path"] != "src/main/java/demo/Other.java")
        );
        // No source text anywhere in the answer.
        assert!(!v.to_string().contains("new OrderService"));
    }

    #[tokio::test]
    async fn unknown_without_declaration_and_low_confidence() {
        let fx = Fx::new(&[(
            "web/use.ts",
            b"import { Ghost } from './ghost';\nGhost.run();\n",
        )]);
        let v = impact(&fx, "Ghost").await.unwrap();
        assert_eq!(v["status"], "unknown");
        for m in v["matches"].as_array().unwrap() {
            assert_eq!(m["confidence"], "low");
        }
    }

    #[tokio::test]
    async fn ambiguous_declarations_cap_confidence() {
        let fx = Fx::new(&[
            ("a/Dup.java", b"class Dup {}\n"),
            ("b/Dup.java", b"class Dup {}\n"),
            ("c/Use.java", b"import x.Dup;\nclass Use { Dup d; }\n"),
        ]);
        let v = impact(&fx, "Dup").await.unwrap();
        assert_eq!(v["ambiguous"], true);
        assert_eq!(row(&v, "c/Use.java")["confidence"], "low");
    }

    #[tokio::test]
    async fn parse_failure_is_partial_not_guessed() {
        let fx = Fx::new(&[
            ("a/Svc.java", b"class Svc {}\n"),
            ("b/Broken.java", b"class Broken { Svc s; \n"),
        ]);
        let v = impact(&fx, "Svc").await.unwrap();
        assert_eq!(v["skipped"]["parse_error"], 1);
        assert_eq!(v["complete"], false);
        assert!(
            v["matches"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["path"] != "b/Broken.java")
        );
    }

    #[tokio::test]
    async fn rejects_bad_symbols_without_echo() {
        let fx = Fx::new(&[("a/A.java", b"class A {}\n")]);
        for bad in ["", "a b", "a.b", "1abc", "x;y"] {
            let err = impact(&fx, bad).await.unwrap_err().to_string();
            assert!(!err.contains(bad) || bad.is_empty(), "{err}");
        }
    }

    #[test]
    fn whole_word_boundaries_and_unicode() {
        assert_eq!(
            word_hits("a Foo b Foo.bar FooX XFoo Foo_", "Foo"),
            vec![2, 8]
        );
        assert_eq!(word_hits("çalış Çalış", "Çalış"), vec![9]);
        assert!(is_test_path("src/test/java/A.java"));
        assert!(is_test_path("x/AIT.java"));
        assert!(is_test_path("web/a.spec.tsx"));
        assert!(!is_test_path("web/latest.ts"));
    }
}
