use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryChecks {
    version: u32,
    checks: Vec<Check>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    id: String,
    category: Category,
    pointer: String,
    question: String,
    acceptance_hint: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Category {
    Subtasks,
    Refinement,
    DevelopmentTasks,
    Other,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Presence {
    Present,
    Empty,
    MissingOrUnreturned,
}

#[derive(Debug, Serialize)]
struct CheckResult<'a> {
    id: &'a str,
    category: &'a Category,
    pointer: &'a str,
    presence: Presence,
    value: Option<&'a Value>,
    question: Option<&'a str>,
    acceptance_hint: &'a str,
}

#[derive(Debug, Serialize)]
pub struct StoryReport<'a> {
    issue: &'a str,
    source: &'static str,
    observed_at_unix: u64,
    assessment: &'static str,
    checks: Vec<CheckResult<'a>>,
}

impl StoryChecks {
    pub fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text).context("Invalid story checks")?;
        if config.version != 1 || config.checks.is_empty() {
            bail!("Story checks require version 1 and at least one check");
        }
        let mut ids = HashSet::new();
        for check in &config.checks {
            if check.id.trim().is_empty()
                || !ids.insert(&check.id)
                || check.question.trim().is_empty()
                || check.acceptance_hint.trim().is_empty()
                || !valid_pointer(&check.pointer)
            {
                bail!(
                    "Story checks require unique non-empty IDs, valid JSON pointers, questions and acceptance hints"
                );
            }
            let field = check.pointer["/fields/".len()..]
                .split('/')
                .next()
                .unwrap_or("");
            if field.is_empty()
                || !field
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                bail!("Story checks require valid Jira field IDs");
            }
        }
        Ok(config)
    }

    pub fn fields(&self) -> Vec<String> {
        let mut fields: Vec<_> = self
            .checks
            .iter()
            .map(|check| {
                check.pointer["/fields/".len()..]
                    .split('/')
                    .next()
                    .unwrap_or("")
                    .to_owned()
            })
            .collect();
        fields.sort();
        fields.dedup();
        fields
    }

    pub fn evaluate<'a>(&'a self, issue: &'a Value) -> Result<StoryReport<'a>> {
        let key = issue["key"].as_str().context("Jira issue key is missing")?;
        if !issue["fields"].is_object() {
            bail!("Jira issue fields are missing");
        }
        let observed_at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("System clock is before Unix epoch")?
            .as_secs();
        let checks = self
            .checks
            .iter()
            .map(|check| {
                let value = issue.pointer(&check.pointer);
                let presence = match value {
                    None | Some(Value::Null) => Presence::MissingOrUnreturned,
                    Some(Value::String(value)) if value.trim().is_empty() => Presence::Empty,
                    Some(Value::Array(value)) if value.is_empty() => Presence::Empty,
                    Some(Value::Object(value)) if value.is_empty() => Presence::Empty,
                    Some(_) => Presence::Present,
                };
                let question = if matches!(presence, Presence::Present) {
                    None
                } else {
                    Some(check.question.as_str())
                };
                CheckResult {
                    id: &check.id,
                    category: &check.category,
                    pointer: &check.pointer,
                    presence,
                    value,
                    question,
                    acceptance_hint: &check.acceptance_hint,
                }
            })
            .collect();
        Ok(StoryReport {
            issue: key,
            source: "radar_jira_view",
            observed_at_unix,
            assessment: "not_assessed",
            checks,
        })
    }
}

pub(crate) fn valid_pointer(pointer: &str) -> bool {
    if !pointer.starts_with("/fields/") {
        return false;
    }
    let mut chars = pointer.chars();
    while let Some(ch) = chars.next() {
        if ch == '~' && !matches!(chars.next(), Some('0' | '1')) {
            return false;
        }
    }
    true
}
