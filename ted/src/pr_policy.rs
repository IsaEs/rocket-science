use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug)]
pub struct PrPolicy {
    rules: Vec<Rule>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicySpec {
    version: u32,
    rules: Vec<RuleSpec>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleSpec {
    id: String,
    target_pattern: String,
    source_pattern: Option<String>,
    decision: RuleDecision,
    limits: Option<Limits>,
}

#[derive(Debug)]
struct Rule {
    id: String,
    target_pattern: Regex,
    source_pattern: Option<Regex>,
    decision: RuleDecision,
    limits: Option<Limits>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RuleDecision {
    AutoApprove,
    Review,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    max_files: u64,
    max_changed_lines: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrSnapshot {
    project: String,
    repo: String,
    pr: u64,
    state: PrState,
    draft: bool,
    assigned_to_me: bool,
    is_own: bool,
    source_branch: String,
    target_branch: String,
    source_commit: String,
    target_commit: String,
    change_stats: Option<ChangeStats>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PrState {
    Open,
    Closed,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeStats {
    complete: bool,
    has_binary: bool,
    files: u64,
    added: u64,
    deleted: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Skip,
    Blocked,
    AutoApprove,
    Review,
}

#[derive(Debug, Serialize)]
pub struct Evaluation<'a> {
    project: &'a str,
    repo: &'a str,
    pr: u64,
    source_commit: &'a str,
    target_commit: &'a str,
    decision: Decision,
    rule: Option<&'a str>,
    reason: &'a str,
}

impl PrPolicy {
    pub fn parse(text: &str) -> Result<Self> {
        let spec: PolicySpec = toml::from_str(text).context("Invalid PR policy")?;
        if spec.version != 1 {
            bail!("Unsupported PR policy version: {}", spec.version);
        }
        if spec.rules.is_empty() {
            bail!("PR policy must contain at least one rule");
        }
        let mut ids = HashSet::new();
        let mut rules = Vec::with_capacity(spec.rules.len());
        for rule in spec.rules {
            if rule.id.trim().is_empty() || !ids.insert(rule.id.clone()) {
                bail!("PR rule ids must be non-empty and unique");
            }
            if rule.target_pattern.is_empty()
                || rule.source_pattern.as_ref().is_some_and(String::is_empty)
            {
                bail!("PR rule {} has an empty branch pattern", rule.id);
            }
            let target_pattern = Regex::new(&rule.target_pattern)
                .with_context(|| format!("Invalid target pattern in rule {}", rule.id))?;
            let source_pattern = rule
                .source_pattern
                .as_ref()
                .map(|pattern| {
                    Regex::new(pattern)
                        .with_context(|| format!("Invalid source pattern in rule {}", rule.id))
                })
                .transpose()?;
            if rule.limits.is_some() && !matches!(rule.decision, RuleDecision::AutoApprove) {
                bail!(
                    "PR rule {}: limits are only supported for auto_approve",
                    rule.id
                );
            }
            rules.push(Rule {
                id: rule.id,
                target_pattern,
                source_pattern,
                decision: rule.decision,
                limits: rule.limits,
            });
        }
        Ok(Self { rules })
    }

    pub fn evaluate<'a>(&'a self, pr: &'a PrSnapshot) -> Result<Evaluation<'a>> {
        pr.validate()?;
        let result = |decision, rule, reason| Evaluation {
            project: &pr.project,
            repo: &pr.repo,
            pr: pr.pr,
            source_commit: &pr.source_commit,
            target_commit: &pr.target_commit,
            decision,
            rule,
            reason,
        };
        if !matches!(pr.state, PrState::Open) {
            return Ok(result(Decision::Skip, None, "PR is not open"));
        }
        if pr.draft {
            return Ok(result(Decision::Skip, None, "PR is a draft"));
        }
        if pr.is_own {
            return Ok(result(
                Decision::Skip,
                None,
                "Own PR requires a separate workflow",
            ));
        }
        if !pr.assigned_to_me {
            return Ok(result(Decision::Skip, None, "Reviewer is not assigned"));
        }
        for rule in &self.rules {
            if !rule.target_pattern.is_match(&pr.target_branch)
                || rule
                    .source_pattern
                    .as_ref()
                    .is_some_and(|pattern| !pattern.is_match(&pr.source_branch))
            {
                continue;
            }
            if let Some(limits) = &rule.limits {
                let Some(stats) = &pr.change_stats else {
                    return Ok(result(
                        Decision::Blocked,
                        Some(&rule.id),
                        "Diff statistics are missing",
                    ));
                };
                if !stats.complete || stats.has_binary {
                    return Ok(result(
                        Decision::Blocked,
                        Some(&rule.id),
                        "Diff is incomplete or contains binary files",
                    ));
                }
                let lines = stats
                    .added
                    .checked_add(stats.deleted)
                    .context("Changed line count overflow")?;
                if stats.files > limits.max_files || lines > limits.max_changed_lines {
                    continue;
                }
            }
            return Ok(result(
                match rule.decision {
                    RuleDecision::AutoApprove => Decision::AutoApprove,
                    RuleDecision::Review => Decision::Review,
                },
                Some(&rule.id),
                "First applicable rule",
            ));
        }
        Ok(result(Decision::Skip, None, "No applicable rule"))
    }
}

impl PrSnapshot {
    fn validate(&self) -> Result<()> {
        if self.pr == 0
            || [
                &self.project,
                &self.repo,
                &self.source_branch,
                &self.target_branch,
            ]
            .iter()
            .any(|value| value.trim().is_empty())
        {
            bail!("PR identity and branch fields must not be empty");
        }
        for (name, value) in [
            ("source_commit", &self.source_commit),
            ("target_commit", &self.target_commit),
        ] {
            if !matches!(value.len(), 40 | 64) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("{name} must be a full 40- or 64-character hexadecimal object ID");
            }
        }
        Ok(())
    }
}
