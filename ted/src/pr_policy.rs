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

/// One rule as written in a policy file or in `[[pr_gate.rules]]` of ted.toml.
#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RuleSpec {
    pub id: String,
    pub target_pattern: String,
    pub source_pattern: Option<String>,
    pub decision: RuleDecision,
    pub limits: Option<Limits>,
    /// Applies only if the latest comment by `author_pattern` (after the last
    /// push) matches `text_pattern`, e.g. an AI reviewer that wrote "APPROVE".
    #[serde(default)]
    pub comment: Option<CommentCondition>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct CommentCondition {
    /// Matched against the author's user slug, user name and display name.
    pub author_pattern: String,
    pub text_pattern: String,
}

#[derive(Debug)]
struct Rule {
    id: String,
    target_pattern: Regex,
    source_pattern: Option<Regex>,
    decision: RuleDecision,
    limits: Option<Limits>,
    comment: Option<(Regex, Regex)>,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleDecision {
    AutoApprove,
    Review,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Changed files at most; unset = no file limit.
    #[serde(default)]
    pub max_files: Option<u64>,
    /// Added + deleted lines at most; unset = no line limit.
    #[serde(default)]
    pub max_changed_lines: Option<u64>,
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
    /// PR comments since the last push, oldest first; needed by comment rules.
    #[serde(default)]
    comments: Option<Vec<Comment>>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Comment {
    /// User slug, user name and display name of the author.
    pub authors: Vec<String>,
    pub text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PrState {
    Open,
    Closed,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ChangeStats {
    pub complete: bool,
    pub has_binary: bool,
    pub files: u64,
    pub added: u64,
    pub deleted: u64,
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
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
    pub decision: Decision,
    pub rule: Option<&'a str>,
    pub reason: &'a str,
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
        Self::from_rules(spec.rules)
    }

    /// Builds a policy from rules (e.g. `[[pr_gate.rules]]`); may be empty.
    pub fn from_rules(specs: Vec<RuleSpec>) -> Result<Self> {
        let mut ids = HashSet::new();
        let mut rules = Vec::with_capacity(specs.len());
        for rule in specs {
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
            if let Some(limits) = &rule.limits {
                if !matches!(rule.decision, RuleDecision::AutoApprove) {
                    bail!(
                        "PR rule {}: limits are only supported for auto_approve",
                        rule.id
                    );
                }
                if limits.max_files.is_none() && limits.max_changed_lines.is_none() {
                    bail!(
                        "PR rule {}: limits need max_files or max_changed_lines",
                        rule.id
                    );
                }
            }
            let comment = rule
                .comment
                .as_ref()
                .map(|c| -> Result<(Regex, Regex)> {
                    if c.author_pattern.is_empty() || c.text_pattern.is_empty() {
                        bail!("PR rule {}: comment patterns must not be empty", rule.id);
                    }
                    Ok((
                        Regex::new(&c.author_pattern).with_context(|| {
                            format!("Invalid comment author pattern in rule {}", rule.id)
                        })?,
                        Regex::new(&c.text_pattern).with_context(|| {
                            format!("Invalid comment text pattern in rule {}", rule.id)
                        })?,
                    ))
                })
                .transpose()?;
            rules.push(Rule {
                id: rule.id,
                target_pattern,
                source_pattern,
                decision: rule.decision,
                limits: rule.limits,
                comment,
            });
        }
        Ok(Self { rules })
    }

    fn branch_rules<'s, 'b>(
        &'s self,
        source: &'b str,
        target: &'b str,
    ) -> impl Iterator<Item = &'s Rule> + use<'s, 'b> {
        self.rules.iter().filter(move |rule| {
            rule.target_pattern.is_match(target)
                && rule
                    .source_pattern
                    .as_ref()
                    .is_none_or(|pattern| pattern.is_match(source))
        })
    }

    /// Id of the first rule whose branch patterns match, ignoring other conditions.
    pub fn matching_rule<'s>(&'s self, source: &str, target: &str) -> Option<&'s str> {
        self.branch_rules(source, target)
            .next()
            .map(|rule| rule.id.as_str())
    }

    /// Whether a rule for these branches needs comments / diff statistics.
    pub fn needs(&self, source: &str, target: &str) -> (bool, bool) {
        self.branch_rules(source, target)
            .fold((false, false), |(c, s), rule| {
                (c || rule.comment.is_some(), s || rule.limits.is_some())
            })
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
            if let Some((author, text)) = &rule.comment {
                let Some(comments) = &pr.comments else {
                    return Ok(result(
                        Decision::Blocked,
                        Some(&rule.id),
                        "PR comments are missing",
                    ));
                };
                let latest = comments
                    .iter()
                    .rev()
                    .find(|c| c.authors.iter().any(|a| author.is_match(a)));
                if !latest.is_some_and(|c| text.is_match(&c.text)) {
                    continue;
                }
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
                if limits.max_files.is_some_and(|max| stats.files > max)
                    || limits.max_changed_lines.is_some_and(|max| lines > max)
                {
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
    /// A snapshot of a Bitbucket PR as radar returns it (`bb dashboard-prs`,
    /// `bb view-pr`). `me` is the reviewer's user slug; empty means "listed
    /// for me as reviewer" and own-PR detection is left to radar's approve checks.
    pub fn from_bitbucket(pr: &serde_json::Value, me: &str) -> Self {
        let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
        let is_me = |user: &serde_json::Value| {
            !me.is_empty()
                && [&user["slug"], &user["name"]]
                    .iter()
                    .filter_map(|v| v.as_str())
                    .any(|v| v.eq_ignore_ascii_case(me))
        };
        let reviewers = pr["reviewers"].as_array().cloned().unwrap_or_default();
        Self {
            project: text(&pr["toRef"]["repository"]["project"]["key"]),
            repo: text(&pr["toRef"]["repository"]["slug"]),
            pr: pr["id"].as_u64().unwrap_or(0),
            state: if pr["state"].as_str().unwrap_or("OPEN") == "OPEN" {
                PrState::Open
            } else {
                PrState::Closed
            },
            draft: pr["draft"].as_bool().unwrap_or(false),
            assigned_to_me: me.is_empty() || reviewers.iter().any(|r| is_me(&r["user"])),
            is_own: is_me(&pr["author"]["user"]),
            source_branch: text(&pr["fromRef"]["displayId"]),
            target_branch: text(&pr["toRef"]["displayId"]),
            source_commit: text(&pr["fromRef"]["latestCommit"]),
            target_commit: text(&pr["toRef"]["latestCommit"]),
            change_stats: None,
            comments: None,
        }
    }

    pub fn set_comments(&mut self, comments: Vec<Comment>) {
        self.comments = Some(comments);
    }

    pub fn set_change_stats(&mut self, stats: ChangeStats) {
        self.change_stats = Some(stats);
    }

    pub fn source_commit(&self) -> &str {
        &self.source_commit
    }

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
