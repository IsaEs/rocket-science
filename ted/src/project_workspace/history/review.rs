//! PR review summary: one read-only pass over the exact verified change list,
//! reusing the structural diff of each Java/TypeScript file. It only reports
//! facts proven by immutable Git objects (changed symbols, which conventional
//! test paths exist or changed). It never claims impact or coverage.
use super::*;
use std::collections::BTreeSet;
use std::time::Duration;
use tokio::time::{Instant, timeout, timeout_at};

/// Hard bounds. Hitting one makes the whole result `partial` with a reason.
const MAX_ANALYZED_FILES: usize = 60;
const MAX_LISTED_FILES: usize = 200;
const MAX_SYMBOLS_PER_FILE: usize = 50;
const MAX_SYMBOLS_TOTAL: usize = 400;
const MAX_HEAD_LOOKUPS: usize = 120;
/// Analysis (parse + candidate lookups) stops at this monotonic deadline and
/// reports `time_limit`. The final snapshot verification has its own reserve
/// and fails closed. The caller wraps everything in `HARD_LIMIT`.
const ANALYSIS_BUDGET: Duration = Duration::from_secs(15);
const FINAL_BUDGET: Duration = Duration::from_secs(5);
pub(super) const HARD_LIMIT: Duration = Duration::from_secs(30);

fn stem_ext(path: &str) -> Option<(&str, &str, &str)> {
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
    let (stem, ext) = file.rsplit_once('.')?;
    Some((dir, stem, ext))
}

pub(super) fn is_test_path(path: &str) -> bool {
    let Some((dir, stem, ext)) = stem_ext(path) else {
        return false;
    };
    match ext {
        "java" => {
            dir.split('/')
                .zip(dir.split('/').skip(1))
                .any(|(a, b)| a == "src" && b == "test")
                || ["Test", "Tests", "IT", "ITCase"]
                    .iter()
                    .any(|s| stem.len() > s.len() && stem.ends_with(s))
        }
        "ts" | "tsx" => {
            stem.ends_with(".test")
                || stem.ends_with(".spec")
                || dir.split('/').any(|d| d == "__tests__")
        }
        _ => false,
    }
}

/// Conventional test locations for one source file: `(path, rule)`. Pure name
/// matching, so the caller must label it as such and never as coverage.
pub(super) fn conventional_tests(path: &str) -> Vec<(String, &'static str)> {
    let Some((dir, stem, ext)) = stem_ext(path) else {
        return Vec::new();
    };
    let join = |d: &str, name: String| {
        if d.is_empty() {
            name
        } else {
            format!("{d}/{name}")
        }
    };
    let mut out: Vec<(String, &'static str)> = Vec::new();
    match ext {
        "java" => {
            // Match complete path components, not `src/main/javascript` or
            // `assetsrc/main/java`. Multi-module Maven layouts are supported.
            let components: Vec<_> = dir.split('/').collect();
            let mirrored = components
                .windows(3)
                .position(|w| w == ["src", "main", "java"])
                .map(|i| {
                    let mut mirrored = components.clone();
                    mirrored[i + 1] = "test";
                    mirrored.join("/")
                });
            for suffix in ["Test", "Tests", "IT", "ITCase"] {
                if let Some(m) = &mirrored {
                    out.push((
                        join(m, format!("{stem}{suffix}.java")),
                        "java_mirror_suffix",
                    ));
                }
                out.push((
                    join(dir, format!("{stem}{suffix}.java")),
                    "java_same_dir_suffix",
                ));
            }
        }
        "ts" | "tsx" => {
            for kind in ["test", "spec"] {
                for e in ["ts", "tsx"] {
                    out.push((join(dir, format!("{stem}.{kind}.{e}")), "ts_sibling_test"));
                    out.push((
                        join(&join(dir, "__tests__".into()), format!("{stem}.{kind}.{e}")),
                        "ts_tests_dir",
                    ));
                }
            }
        }
        _ => {}
    }
    let mut seen = BTreeSet::new();
    out.retain(|(p, _)| p != path && safe_path(p) && seen.insert(p.clone()));
    out
}

fn status_name(code: &str) -> &'static str {
    match code {
        "A" => "added",
        "D" => "deleted",
        _ => "modified",
    }
}

/// Every omitted lookup reason is both file-local incomplete evidence and a
/// summary-wide partial reason. Keeping the two markers derived from the same
/// set prevents a lookup budget failure from looking like a completed scan.
fn finish_test_lookup(
    entry: &mut Value,
    summary_reasons: &mut BTreeSet<&'static str>,
    file_reasons: BTreeSet<&'static str>,
) {
    if !file_reasons.is_empty() {
        entry["test_lookup"] = json!("incomplete");
        summary_reasons.extend(file_reasons);
    }
}

fn compact(row: &Value, side: &str) -> Value {
    match row.get(side).filter(|v| v.is_object()) {
        Some(at) => json!({
            "id": at["id"], "kind": at["kind"], "name": at["name"],
            "line": at["line"], "end_line": at["end_line"], "arity": at["arity"],
        }),
        None => Value::Null,
    }
}

pub(super) async fn review_summary(
    tree: &Verified,
    cfg: &ReleasesConfig,
    s: &Snapshot,
    base: Option<&str>,
    head: &str,
    commit: Option<&str>,
) -> Result<Value> {
    let deadline = Instant::now() + ANALYSIS_BUDGET;
    let changes = list_changes(tree, base, head).await?;
    let mut out_of_time = false;
    let in_diff: BTreeMap<&str, &Change> = changes.iter().map(|c| (c.path.as_str(), c)).collect();
    let tests_in_diff = changes.iter().filter(|c| is_test_path(&c.path)).count();
    let mut reasons: BTreeSet<&'static str> = BTreeSet::new();
    let mut analyzed = 0usize;
    let mut lookups = 0usize;
    let mut symbols_total = 0usize;
    let mut totals = BTreeMap::from([
        ("added", 0u64),
        ("removed", 0),
        ("changed", 0),
        ("reordered", 0),
    ]);
    let mut files = Vec::new();
    for change in &changes {
        let path = change.path.as_str();
        let language = super::super::structural::supported_language(path);
        let is_test = is_test_path(path);
        let mut entry = json!({
            "path": path,
            "git_status": status_name(&change.status),
            "language": language,
            "is_test": is_test,
            "status": "unsupported",
            "symbols": [],
            "hints": [],
            "test_candidates": [],
        });
        if language.is_some() {
            if analyzed >= MAX_ANALYZED_FILES {
                entry["status"] = json!("not_analyzed");
                entry["reason"] = json!("file_limit");
                reasons.insert("file_limit");
            } else if out_of_time || Instant::now() >= deadline {
                out_of_time = true;
                entry["status"] = json!("not_analyzed");
                entry["reason"] = json!("time_limit");
                reasons.insert("time_limit");
            } else {
                analyzed += 1;
                let step = timeout_at(
                    deadline,
                    structural_diff_with(tree, cfg, s, base, head, path, Some(&changes)),
                )
                .await;
                match step {
                    Err(_) => {
                        out_of_time = true;
                        analyzed -= 1;
                        entry["status"] = json!("not_analyzed");
                        entry["reason"] = json!("time_limit");
                        reasons.insert("time_limit");
                    }
                    Ok(Ok(r)) => {
                        entry["status"] = r["status"].clone();
                        for k in [
                            "reason",
                            "side",
                            "ambiguous_symbols",
                            "unsupported_symbol_shape",
                            "unclassified_syntax_changes",
                        ] {
                            if !r[k].is_null() {
                                entry[k] = r[k].clone();
                            }
                        }
                        let rows = r["changes"].as_array().cloned().unwrap_or_default();
                        let mut shown = Vec::new();
                        for row in &rows {
                            let kind = row["kind"].as_str().unwrap_or_default();
                            if let Some(n) = totals.get_mut(kind) {
                                *n += 1;
                            }
                            if shown.len() < MAX_SYMBOLS_PER_FILE
                                && symbols_total < MAX_SYMBOLS_TOTAL
                            {
                                symbols_total += 1;
                                shown.push(json!({"change": kind, "before": compact(row, "before"), "after": compact(row, "after")}));
                            }
                        }
                        if shown.len() < rows.len() {
                            entry["symbols_truncated"] = json!(rows.len() - shown.len());
                            reasons.insert("symbol_limit");
                        }
                        entry["symbols"] = json!(shown);
                    }
                    Ok(Err(_)) => {
                        // A moved ref/worktree is caught by the final
                        // snapshot check, which fails the whole summary.
                        entry["status"] = json!("unknown");
                        entry["reason"] = json!("evidence_unavailable");
                    }
                }
            }
        } else {
            entry["reason"] = json!("unsupported_language");
        }
        let status = entry["status"].as_str().unwrap_or_default().to_owned();
        if matches!(status.as_str(), "unknown" | "partial" | "not_analyzed") {
            reasons.insert("incomplete_files");
        }
        let mut hints: Vec<&str> = Vec::new();
        if entry["symbols"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x["change"] == "removed"))
        {
            hints.push("symbols_removed");
        }
        if entry["symbols"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x["change"] == "changed"))
        {
            hints.push("symbols_changed");
        }
        if entry["unclassified_syntax_changes"] == true {
            hints.push("unclassified_syntax_changes");
        }
        // Test candidates: only for changed Java/TS source that still exists.
        if language.is_some() && !is_test && change.status != "D" {
            let mut found = Vec::new();
            let mut lookup_reasons = BTreeSet::new();
            for (candidate, rule) in conventional_tests(path) {
                if let Some(c) = in_diff.get(candidate.as_str()) {
                    found.push(json!({"path": candidate, "basis": "name_convention", "rule": rule, "evidence": "changed_in_diff", "git_status": status_name(&c.status), "from_sha": base, "to_sha": head}));
                } else if lookups >= MAX_HEAD_LOOKUPS {
                    // The candidate was never checked. This file must say so,
                    // not merely inherit the summary-level partial marker.
                    lookup_reasons.insert("lookup_limit");
                } else if out_of_time || Instant::now() >= deadline {
                    out_of_time = true;
                    lookup_reasons.insert("time_limit");
                } else {
                    lookups += 1;
                    // An error or timeout is NOT absence: report it.
                    match timeout_at(deadline, exact_regular_or_absent(tree, head, &candidate)).await {
                        Ok(Ok(Some(_))) => found.push(json!({"path": candidate, "basis": "name_convention", "rule": rule, "evidence": "exists_at_to_revision", "revision": head})),
                        Ok(Ok(None)) => {}
                        Ok(Err(_)) => {
                            lookup_reasons.insert("lookup_failed");
                        }
                        Err(_) => {
                            out_of_time = true;
                            lookup_reasons.insert("time_limit");
                        }
                    }
                }
            }
            finish_test_lookup(&mut entry, &mut reasons, lookup_reasons);
            let touched = found
                .iter()
                .any(|f| f["evidence"] == "changed_in_diff" && f["git_status"] != "deleted");
            if entry["symbols"].as_array().is_some_and(|v| !v.is_empty()) && !touched {
                hints.push("no_conventional_test_changed_in_diff");
            }
            entry["test_candidates"] = json!(found);
        }
        entry["hints"] = json!(hints);
        if files.len() < MAX_LISTED_FILES {
            files.push(entry);
        } else {
            reasons.insert("file_list_limit");
        }
    }
    // Fail closed: if the evidence cannot be re-verified in its reserved
    // time, no summary is returned at all.
    timeout(
        FINAL_BUDGET,
        check_structural_snapshot(tree, cfg, &s.baseline.key, &s.base, &s.head, &s.repository),
    )
    .await
    .context("Son kanıt doğrulaması süre sınırını aştı; özet verilmedi")??;
    let partial = !reasons.is_empty();
    Ok(json!({
        "schema": "ted.review_summary.v1",
        "status": if partial { "partial" } else { "complete" },
        "partial_reasons": reasons,
        "tree": tree.tree.id,
        "service": tree.tree.service,
        "repository": {"project": s.repository.0, "repo": s.repository.1},
        "branch": tree.tree.branch,
        "baseline": s.baseline.key,
        "base_sha": s.base,
        "head_sha": s.head,
        "from_sha": base,
        "to_sha": head,
        "commit": commit,
        "uncommitted_excluded": true,
        "totals": {
            "files": changes.len(),
            "listed_files": files.len(),
            "analyzed_files": analyzed,
            "tests_changed_in_diff": tests_in_diff,
            "symbols": totals,
        },
        "limits": {
            "max_analyzed_files": MAX_ANALYZED_FILES,
            "max_listed_files": MAX_LISTED_FILES,
            "max_symbols_per_file": MAX_SYMBOLS_PER_FILE,
            "max_symbols_total": MAX_SYMBOLS_TOTAL,
            "max_head_lookups": MAX_HEAD_LOOKUPS,
            "analysis_budget_seconds": ANALYSIS_BUDGET.as_secs(),
            "hard_limit_seconds": HARD_LIMIT.as_secs(),
        },
        "notes": ["syntax_symbols_only", "test_candidates_are_name_conventions_not_coverage", "no_impact_or_call_graph_claim", "use_normal_diff_for_details"],
        "files": files,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exhausted_test_lookup_is_incomplete_for_affected_file() {
        let mut summary = BTreeSet::new();
        for reason in ["lookup_limit", "time_limit", "lookup_failed"] {
            let mut entry = json!({"test_candidates": []});
            finish_test_lookup(&mut entry, &mut summary, BTreeSet::from([reason]));
            assert_eq!(entry["test_lookup"], "incomplete");
            assert!(summary.contains(reason));
        }
        let mut checked = json!({"test_candidates": []});
        finish_test_lookup(&mut checked, &mut summary, BTreeSet::new());
        assert!(checked.get("test_lookup").is_none());
        assert_eq!(summary.len(), 3);
    }

    #[test]
    fn test_path_and_candidates_follow_conventions() {
        assert!(is_test_path("src/test/java/a/FooTest.java"));
        assert!(is_test_path("src/test/Foo.java"));
        assert!(is_test_path("svc/src/test/Foo.java"));
        assert!(!is_test_path("svc/assetsrc/test/java/Foo.java"));
        assert!(is_test_path("a/foo.spec.ts"));
        assert!(!is_test_path("src/main/java/a/Foo.java"));
        assert!(!is_test_path("a/Test.java"));
        let c = conventional_tests("svc/src/main/java/a/Foo.java");
        assert!(
            c.iter()
                .any(|(p, _)| p == "svc/src/test/java/a/FooTest.java")
        );
        assert!(c.iter().any(|(p, _)| p == "svc/src/main/java/a/FooIT.java"));
        assert!(
            c.iter()
                .any(|(p, _)| p == "svc/src/test/java/a/FooITCase.java")
        );
        for path in [
            "svc/src/main/javascript/Foo.java",
            "assetsrc/main/java/Foo.java",
            "svc/src/main/javaSources/Foo.java",
        ] {
            let candidates = conventional_tests(path);
            assert!(!candidates.is_empty());
            assert!(
                candidates
                    .iter()
                    .all(|(_, rule)| *rule == "java_same_dir_suffix"),
                "{path}: {candidates:?}"
            );
        }
        let c = conventional_tests("web/foo.ts");
        assert!(c.iter().any(|(p, _)| p == "web/foo.test.ts"));
        assert!(c.iter().any(|(p, _)| p == "web/__tests__/foo.spec.tsx"));
        assert!(conventional_tests("README.md").is_empty());
    }
}
