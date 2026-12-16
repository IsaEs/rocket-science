//! Imports exclusion rules from the older config-compare tool's settings file
//! (`{ "exclusions": [...], "comparisons": [...] }`, or a bare array).
//!
//! Differences in behaviour are reported, never hidden: old comparison ids are
//! mapped to ted's `left-right[-values]` ids through the old `comparisons`
//! list, rules whose comparison has no counterpart are skipped, and old regex
//! rules (which could also match the raw file line) are flagged.

use super::{
    CompareConfig, Comparison, FileKind,
    store::{Exclusion, Ignore, PatternKind, compile_one},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Deserialize)]
struct LegacyComparison {
    id: String,
    left: String,
    right: String,
    #[serde(default, rename = "fileType")]
    file_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LegacyExclusion {
    #[serde(default)]
    id: String,
    #[serde(default)]
    pattern: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    ignore: String,
    #[serde(default)]
    service: String,
    #[serde(default)]
    comparison: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(Debug, Serialize, Clone)]
pub struct Skipped {
    pub id: String,
    pub pattern: String,
    pub reason: String,
}

#[derive(Debug, Serialize, Default)]
pub struct ImportReport {
    /// Rules in the file.
    pub found: usize,
    /// Of those, enabled.
    pub enabled: usize,
    pub imported: usize,
    /// Already present (same id or same rule).
    pub duplicates: usize,
    pub skipped: Vec<Skipped>,
    /// Old comparison id -> ted comparison id.
    pub comparison_map: HashMap<String, String>,
    /// Services named by rules but missing from `[compare].services`.
    pub unknown_services: Vec<String>,
    /// Regex rules: the old tool also matched them against the raw file line.
    pub regex_rules: usize,
    pub warnings: Vec<String>,
}

fn map_comparison(
    cfg: &CompareConfig,
    legacy: &HashMap<String, LegacyComparison>,
    id: &str,
) -> Option<String> {
    if id.is_empty() || id == "*" {
        return Some("*".into());
    }
    if let Some(c) = legacy.get(id) {
        let file = match c.file_type.as_deref() {
            Some("values") => FileKind::Values,
            _ => FileKind::Application,
        };
        let ted_id = Comparison {
            left: c.left.clone(),
            right: c.right.clone(),
            file,
        }
        .id();
        return cfg.comparison(&ted_id).map(|c| c.id());
    }
    cfg.comparison(id).map(|c| c.id())
}

fn same_rule(a: &Exclusion, b: &Exclusion) -> bool {
    a.pattern == b.pattern
        && a.kind == b.kind
        && a.service == b.service
        && a.comparison == b.comparison
        && a.ignore == b.ignore
}

/// Returns the merged exclusion list (existing first) and what happened.
pub fn legacy_exclusions(
    cfg: &CompareConfig,
    existing: &[Exclusion],
    text: &str,
) -> Result<(Vec<Exclusion>, ImportReport)> {
    let json: Value = serde_json::from_str(text).context("Eski ayar dosyası JSON değil")?;
    let (rules, comparisons) = match &json {
        Value::Array(_) => (json.clone(), Value::Array(vec![])),
        Value::Object(o) => (
            o.get("exclusions")
                .cloned()
                .context("Dosyada `exclusions` listesi yok")?,
            o.get("comparisons")
                .cloned()
                .unwrap_or(Value::Array(vec![])),
        ),
        _ => bail!("Eski ayar dosyası nesne veya liste olmalı"),
    };
    let rules: Vec<LegacyExclusion> =
        serde_json::from_value(rules).context("`exclusions` okunamadı")?;
    let legacy: HashMap<String, LegacyComparison> =
        serde_json::from_value::<Vec<LegacyComparison>>(comparisons)
            .context("`comparisons` okunamadı")?
            .into_iter()
            .map(|c| (c.id.clone(), c))
            .collect();

    let mut list = existing.to_vec();
    let mut ids: HashSet<String> = list.iter().map(|e| e.id.clone()).collect();
    let mut report = ImportReport {
        found: rules.len(),
        ..Default::default()
    };
    let mut unknown_services = HashSet::new();
    for (i, rule) in rules.into_iter().enumerate() {
        let enabled = rule.enabled.unwrap_or(true);
        if enabled {
            report.enabled += 1;
        }
        let skip = |reason: &str| Skipped {
            id: rule.id.clone(),
            pattern: rule.pattern.clone(),
            reason: reason.into(),
        };
        if rule.pattern.trim().is_empty() || rule.pattern.len() > 500 {
            report
                .skipped
                .push(skip("desen boş veya 500 karakterden uzun"));
            continue;
        }
        let Some(comparison) = map_comparison(cfg, &legacy, &rule.comparison) else {
            report.skipped.push(skip(&format!(
                "karşılaştırma `{}` ted ayarlarında yok",
                rule.comparison
            )));
            continue;
        };
        if comparison != "*" && comparison != rule.comparison {
            report
                .comparison_map
                .insert(rule.comparison.clone(), comparison.clone());
        }
        let service = if rule.service.is_empty() {
            "*".to_string()
        } else {
            rule.service.clone()
        };
        if service != "*" && cfg.service(&service).is_none() {
            unknown_services.insert(service.clone());
        }
        let kind = if rule.kind == "regex" {
            PatternKind::Regex
        } else {
            PatternKind::Glob
        };
        let ignore = match rule.ignore.as_str() {
            "value" => Ignore::Value,
            _ => Ignore::All,
        };
        let id = if !rule.id.is_empty() && rule.id.len() <= 64 {
            rule.id.clone()
        } else {
            format!("legacy-{i}")
        };
        let exclusion = Exclusion {
            id,
            pattern: rule.pattern.clone(),
            kind,
            service,
            comparison,
            ignore,
            note: rule.note.clone(),
            enabled,
        };
        if let Err(e) = compile_one(&exclusion) {
            report
                .skipped
                .push(skip(&format!("desen ted'de derlenemedi: {e:#}")));
            continue;
        }
        if ids.contains(&exclusion.id) || list.iter().any(|e| same_rule(e, &exclusion)) {
            report.duplicates += 1;
            continue;
        }
        if kind == PatternKind::Regex {
            report.regex_rules += 1;
        }
        ids.insert(exclusion.id.clone());
        list.push(exclusion);
        report.imported += 1;
    }
    report.unknown_services = unknown_services.into_iter().collect();
    report.unknown_services.sort();
    if report.regex_rules > 0 {
        report.warnings.push(format!(
            "{} regex kuralı eski araçta ham dosya satırıyla da eşleşebiliyordu; ted yalnız `anahtar` ve `anahtar: değer` ile eşleştirir",
            report.regex_rules
        ));
    }
    if !report.unknown_services.is_empty() {
        report.warnings.push(format!(
            "{} servis [compare].services içinde yok; bu kurallar servis eklenene kadar etkisiz",
            report.unknown_services.len()
        ));
    }
    if !report.skipped.is_empty() {
        report.warnings.push(format!(
            "{} kural alınmadı; fark sayıları eski araçla birebir karşılaştırılamaz",
            report.skipped.len()
        ));
    }
    Ok((list, report))
}
