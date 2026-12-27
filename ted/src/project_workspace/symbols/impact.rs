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
const MAX_LINES_KEPT: usize = 20;
/// Declarations kept per file and in total (overloads are ambiguous anyway).
const MAX_DEFS_PER_FILE: usize = 20;
const MAX_DEFS_TOTAL: usize = 400;
/// Verified conventionally named test files remembered for name-only hints.
const MAX_TEST_FILES: usize = 5000;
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
    /// `(line, is_import)` of the first non-declaration occurrences.
    lines: Vec<(usize, bool)>,
    /// All non-declaration occurrences (counted, not stored).
    occurrences: usize,
    defs: Vec<Found>,
}

/// A conventionally named test file that was read and verified but does not
/// mention the symbol.
struct TestFile {
    path: String,
    language: &'static str,
    revision: String,
    dirty: Option<bool>,
}

/// What a result row is built from. JSON is only built for the rows that are
/// actually returned.
enum Src {
    Def(usize, usize),
    Mention(usize),
    NameOnly(String, usize),
}
struct Row {
    order: (u8, u8),
    path: String,
    src: Src,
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
    // Verified (ignored/regular/readable) test files, for the file-name convention.
    let mut test_files: BTreeMap<String, Vec<TestFile>> = BTreeMap::new();
    let mut test_count = 0usize;
    let mut total_defs = 0usize;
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
        let mut kept: Vec<(usize, bool)> = Vec::new();
        let mut total = 0usize;
        if text.contains(name) {
            for (index, line) in text.lines().enumerate() {
                if !word_hits(line, name).is_empty() {
                    total += 1;
                    if kept.len() < MAX_LINES_KEPT + MAX_DEFS_PER_FILE {
                        kept.push((index + 1, line.trim_start().starts_with("import ")));
                    }
                }
            }
        }
        let dirty = inventory.dirty.as_ref().map(|d| d.contains(path));
        if total == 0 {
            // Only files that passed every check above can become a
            // name-convention candidate; each one carries a content revision.
            if is_test_path(path) {
                if test_count == MAX_TEST_FILES {
                    note(&mut partial, "candidates");
                } else {
                    test_count += 1;
                    let (stem, ext) = stem_of(path);
                    test_files
                        .entry(test_stem(stem, ext).to_owned())
                        .or_default()
                        .push(TestFile {
                            path: path.clone(),
                            language: lang.label(),
                            revision: revision(&tree, &file),
                            dirty,
                        });
                }
            }
            continue;
        }
        let room = MAX_DEFS_PER_FILE.min(MAX_DEFS_TOTAL - total_defs);
        let found = match parse_symbols(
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
                if overflow {
                    // Declarations were cut: uniqueness is not proven.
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
        total_defs += defs.len();
        let declared: BTreeSet<usize> = defs.iter().map(|d| d.line).collect();
        let in_declared = declared
            .iter()
            .filter(|l| kept.iter().any(|(k, _)| k == *l))
            .count();
        let mut lines: Vec<(usize, bool)> = kept
            .into_iter()
            .filter(|(line, _)| !declared.contains(line))
            .collect();
        lines.truncate(MAX_LINES_KEPT);
        let occurrences = total.saturating_sub(in_declared);
        if occurrences == 0 && defs.is_empty() {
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
            dirty,
            lines,
            occurrences,
            defs,
        });
    }

    // Any two declarations (also overloads in one scope) are ambiguous: without
    // a type resolver a name cannot be tied to one of them.
    let definitions: usize = mentions.iter().map(|m| m.defs.len()).sum();
    let ambiguous = definitions > 1;
    let def_stems: BTreeSet<&str> = mentions
        .iter()
        .filter(|m| !m.defs.is_empty())
        .map(|m| stem_of(&m.path).0)
        .collect();

    let mut rows: Vec<Row> = Vec::new();
    for (i, m) in mentions.iter().enumerate() {
        for (j, d) in m.defs.iter().enumerate() {
            rows.push(Row {
                order: (0, 0),
                path: m.path.clone(),
                src: Src::Def(i, j),
            });
            let _ = d;
        }
        if m.occurrences == 0 {
            continue;
        }
        let test = is_test_path(&m.path);
        let low = (definitions != 1 || ambiguous)
            || !(m.lines.iter().any(|(_, import)| *import)
                || (test && {
                    let (stem, ext) = stem_of(&m.path);
                    def_stems.contains(test_stem(stem, ext))
                }));
        rows.push(Row {
            order: (if test { 1 } else { 2 }, u8::from(low)),
            path: m.path.clone(),
            src: Src::Mention(i),
        });
    }
    let mut unmentioned = 0usize;
    for stem in &def_stems {
        for (k, t) in test_files.get(*stem).into_iter().flatten().enumerate() {
            unmentioned += 1;
            rows.push(Row {
                order: (1, 2),
                path: t.path.clone(),
                src: Src::NameOnly((*stem).to_owned(), k),
            });
        }
    }
    rows.sort_by(|a, b| (a.order, &a.path).cmp(&(b.order, &b.path)));
    let total_rows = rows.len();
    if rows.len() > limit {
        rows.truncate(limit);
        note(&mut partial, "limit");
    }
    let mut hits: Vec<Hit> = Vec::with_capacity(rows.len());
    for r in rows {
        let (json, revision) = match r.src {
            Src::Def(i, j) => {
                let (m, d) = (&mentions[i], &mentions[i].defs[j]);
                (
                    json!({
                        "role": "definition", "path": m.path, "line": d.line, "end_line": d.end_line,
                        "kind": d.kind, "container": (!d.container.is_empty()).then(|| d.container.clone()),
                        "language": m.language, "revision": m.revision, "dirty": m.dirty
                    }),
                    m.revision.clone(),
                )
            }
            Src::Mention(i) => {
                let m = &mentions[i];
                let test = is_test_path(&m.path);
                let (stem, ext) = stem_of(&m.path);
                let convention = test && def_stems.contains(test_stem(stem, ext));
                let imports = m.lines.iter().any(|(_, import)| *import);
                let mut evidence: Vec<&str> = Vec::new();
                if imports {
                    evidence.push("import");
                }
                if m.lines.iter().any(|(_, import)| !*import) || m.occurrences > m.lines.len() {
                    evidence.push("word");
                }
                if convention {
                    evidence.push("name_convention");
                }
                let confidence = if definitions != 1 || !(imports || convention) {
                    "low"
                } else {
                    "medium"
                };
                (
                    json!({
                        "role": if test { "test" } else { "reference" },
                        "path": m.path, "confidence": confidence, "evidence": evidence,
                        "occurrences": m.occurrences,
                        "lines": m.lines.iter().take(SHOWN_LINES)
                            .map(|(line, import)| json!({"line": line, "evidence": if *import {"import"} else {"word"}}))
                            .collect::<Vec<_>>(),
                        "language": m.language, "revision": m.revision, "dirty": m.dirty
                    }),
                    m.revision.clone(),
                )
            }
            Src::NameOnly(stem, k) => {
                let t = &test_files[&stem][k];
                (
                    json!({
                        "role": "test", "path": t.path, "confidence": "low",
                        "evidence": ["name_convention"], "occurrences": 0, "lines": [],
                        "language": t.language, "revision": t.revision, "dirty": t.dirty
                    }),
                    t.revision.clone(),
                )
            }
        };
        hits.push(Hit {
            json,
            path: r.path,
            revision,
        });
    }
    #[cfg(test)]
    if let Some(hook) = &limits.before_revalidate {
        hook();
    }
    let (stale, unverified, reread_files, reread) =
        revalidate(&tree, &dir, &mut hits, limits, final_deadline, &mut partial);
    // Uniqueness must hold *after* verification: exactly one declaration that
    // survived revalidation, and nothing that could hide another one (cut
    // scan, unparsable or unreadable files, stale or unverified hits).
    let survived = hits
        .iter()
        .filter(|h| h.json["role"] == "definition")
        .count();
    let sound = skipped.parse_error
        + skipped.unresolved
        + skipped.not_regular
        + skipped.too_large
        + skipped.binary
        + skipped.non_utf8
        + skipped.changed_during_read
        + stale.1
        + unverified.1
        == 0
        && partial.iter().all(|r| *r == "limit");
    let unique_proven = definitions == 1 && survived == 1 && sound;
    if !unique_proven {
        for h in &mut hits {
            if h.json["role"] != "definition" {
                h.json["confidence"] = json!("low");
            }
        }
    }
    let mut extra = serde_json::Map::new();
    extra.insert("symbol".into(), json!(query.raw));
    extra.insert("languages".into(), json!(super::LANGUAGES));
    extra.insert("scope".into(), json!(SCOPE));
    extra.insert("unsupported_language_files".into(), json!(unsupported));
    extra.insert("matched".into(), json!(total_rows));
    extra.insert("definitions".into(), json!(definitions));
    extra.insert("ambiguous".into(), json!(ambiguous));
    extra.insert("unique_declaration_proven".into(), json!(unique_proven));
    extra.insert(
        "status".into(),
        json!(if definitions == 0 || survived == 0 {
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
    fallback.insert("unique_declaration_proven".into(), json!(false));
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

    fn gitc(path: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    }
    async fn with_limits(fx: &Fx, symbol: &str, limit: usize, limits: Limits) -> Value {
        let candidate =
            crate::project_workspace::candidates(std::slice::from_ref(&fx.root), &fx.profiles())
                .unwrap()
                .into_iter()
                .next()
                .unwrap();
        let verified = crate::project_workspace::verify(candidate).await.unwrap();
        impact_candidates(&verified, symbol.into(), Some(limit), limits)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn name_only_tests_must_pass_ignore_regular_and_symlink_checks() {
        let fx = Fx::new(&[
            ("src/Service.java", b"class Service {}\n"),
            ("src/test/ServiceTest.java", b"class ServiceTest {}\n"),
            (
                "src/test/deleted/ServiceTest.java",
                b"class ServiceTest {}\n",
            ),
            (
                "src/test/linked/ServiceTest.java",
                b"class ServiceTest {}\n",
            ),
        ]);
        std::fs::create_dir_all(fx.tree.join("build")).unwrap();
        std::fs::write(
            fx.tree.join("build/ServiceTest.java"),
            "class ServiceTest {}\n",
        )
        .unwrap();
        gitc(&fx.tree, &["add", "-f", "build/ServiceTest.java"]);
        std::fs::remove_file(fx.tree.join("src/test/deleted/ServiceTest.java")).unwrap();
        #[cfg(unix)]
        {
            let outside = fx.tmp.path().join("outside.java");
            std::fs::write(&outside, "class Outside {}\n").unwrap();
            let link = fx.tree.join("src/test/linked/ServiceTest.java");
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(&outside, &link).unwrap();
        }
        let v = impact(&fx, "Service").await.unwrap();
        let paths: Vec<&str> = v["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["path"].as_str().unwrap())
            .collect();
        assert!(paths.contains(&"src/test/ServiceTest.java"), "{paths:?}");
        let mut bad = vec![
            "build/ServiceTest.java",
            "src/test/deleted/ServiceTest.java",
        ];
        // The symlink case only exists where the fixture could create one.
        if cfg!(unix) {
            bad.push("src/test/linked/ServiceTest.java");
        }
        for bad in bad {
            assert!(!paths.contains(&bad), "{bad} leaked: {paths:?}");
        }
        assert_eq!(v["skipped"]["ignored_tracked"], 1);
        assert_eq!(v["complete"], false);
        let ok = row(&v, "src/test/ServiceTest.java");
        assert!(ok["revision"].is_string());
    }

    #[tokio::test]
    async fn same_scope_overloads_are_ambiguous_and_never_medium() {
        let fx = Fx::new(&[
            (
                "a/Service.java",
                b"class Service { void pay(int x) {} void pay(String x) {} }\n",
            ),
            ("b/Use.java", b"import fixture.pay;\nclass Use { }\n"),
        ]);
        let v = impact(&fx, "pay").await.unwrap();
        assert_eq!(v["definitions"], 2);
        assert_eq!(v["ambiguous"], true);
        assert_eq!(v["unique_declaration_proven"], false);
        assert_eq!(row(&v, "b/Use.java")["confidence"], "low");
        // Positive control: one real declaration plus an import stays medium.
        let fx = Fx::new(&[
            ("a/Service.java", b"class Service { void pay(int x) {} }\n"),
            ("b/Use.java", b"import fixture.pay;\nclass Use { }\n"),
        ]);
        let v = impact(&fx, "pay").await.unwrap();
        assert_eq!(v["unique_declaration_proven"], true);
        assert_eq!(row(&v, "b/Use.java")["confidence"], "medium");
    }

    #[tokio::test]
    async fn stale_definition_downgrades_confidence_after_revalidation() {
        let fx = Fx::new(&[
            ("a/Service.java", b"class Service {}\n"),
            (
                "b/Use.java",
                b"import x.Service;\nclass Use { Service s; }\n",
            ),
        ]);
        let def = fx.tree.join("a/Service.java");
        let limits = Limits {
            before_revalidate: Some(Arc::new(move || {
                std::fs::write(&def, "class Service { int changed; }\n").unwrap();
            })),
            ..Limits::default()
        };
        let v = with_limits(&fx, "Service", 50, limits).await;
        assert_eq!(v["status"], "unknown", "{v}");
        assert_eq!(v["unique_declaration_proven"], false);
        assert_eq!(row(&v, "b/Use.java")["confidence"], "low");
        assert!(
            v["matches"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["role"] != "definition")
        );
    }

    #[tokio::test]
    async fn final_identity_change_fails_closed() {
        let fx = Fx::new(&[
            ("a/Service.java", b"class Service {}\n"),
            (
                "b/Use.java",
                b"import x.Service;\nclass Use { Service s; }\n",
            ),
        ]);
        let tree = fx.tree.clone();
        let limits = Limits {
            before_final: Some(Arc::new(move || {
                gitc(&tree, &["commit", "-q", "--allow-empty", "-m", "moved"]);
            })),
            ..Limits::default()
        };
        let v = with_limits(&fx, "Service", 50, limits).await;
        assert_eq!(v["matches"].as_array().unwrap().len(), 0);
        assert_eq!(v["status"], "unknown", "{v}");
        assert_eq!(v["unique_declaration_proven"], false);
        assert!(v["definitions"].is_null() && v["matched"].is_null());
        assert_eq!(v["complete"], false);
        assert!(v["partial_reasons"].to_string().contains("tree_changed"));
    }

    #[tokio::test]
    async fn many_overloads_are_bounded_and_partial() {
        let overloads: String = (0..300)
            .map(|i| format!("void run(int a{i}) {{}}\n"))
            .collect();
        let class = format!("class Big {{\n{overloads}}}\n");
        let files: Vec<(String, Vec<u8>)> = (0..30)
            .map(|i| (format!("p/Big{i}.java"), class.clone().into_bytes()))
            .collect();
        let refs: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(p, b)| (p.as_str(), b.as_slice()))
            .collect();
        let fx = Fx::new(&refs);
        let v = with_limits(&fx, "run", 5, Limits::default()).await;
        assert!(v["matches"].as_array().unwrap().len() <= 5);
        assert_eq!(v["partial"], true);
        assert!(v["partial_reasons"].to_string().contains("candidates"));
        assert_eq!(v["ambiguous"], true);
        assert!(serde_json::to_vec(&v).unwrap().len() <= 128 * 1024);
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
