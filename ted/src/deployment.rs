use crate::{
    git_diff::validate_object_id,
    radar_bridge::{RadarBridge, ReadRequest},
    story::valid_pointer,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    version: u32,
    project: String,
    repo: String,
    pr: u64,
    issue: String,
    deployed_commit_pointer: String,
    expected_commit: String,
    build_key: String,
}

#[derive(Debug, Serialize)]
struct Observation {
    source: &'static str,
    observed_at_unix: u64,
    status: &'static str,
    value: Option<Value>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ComparisonReport<'a> {
    project: &'a str,
    repo: &'a str,
    pr_id: u64,
    issue: &'a str,
    deployed_commit_pointer: &'a str,
    build_key: &'a str,
    expected_commit: &'a str,
    freshness: &'static str,
    deployment_readiness: &'static str,
    commit_comparison: &'static str,
    jira: Observation,
    pr: Observation,
    build: Observation,
    pr_recheck: Observation,
}

impl Comparison {
    pub fn parse(text: &str) -> Result<Self> {
        let input: Self = toml::from_str(text).context("Invalid deployment comparison")?;
        if input.version != 1
            || input.build_key.trim().is_empty()
            || !valid_pointer(&input.deployed_commit_pointer)
        {
            bail!("Deployment comparison requires version 1, build key and /fields/ JSON pointer");
        }
        let field = input.field();
        if field.is_empty()
            || !field
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            bail!("Deployment comparison requires a valid Jira field ID");
        }
        validate_object_id(&input.expected_commit)?;
        Ok(input)
    }

    fn field(&self) -> &str {
        self.deployed_commit_pointer["/fields/".len()..]
            .split('/')
            .next()
            .unwrap_or("")
    }

    pub async fn inspect<'a>(&'a self, radar: &RadarBridge<'_>) -> Result<ComparisonReport<'a>> {
        let fields = vec![self.field().to_owned()];
        ReadRequest::JiraIssueFields {
            key: &self.issue,
            extra_fields: &fields,
        }
        .validate()?;
        ReadRequest::BitbucketPr {
            project: &self.project,
            repo: &self.repo,
            pr: self.pr,
        }
        .validate()?;
        ReadRequest::BitbucketBuilds {
            commit: &self.expected_commit,
        }
        .validate()?;
        let jira = observe(
            "radar_jira_view",
            radar
                .read(ReadRequest::JiraIssueFields {
                    key: &self.issue,
                    extra_fields: &fields,
                })
                .await,
            |value| {
                let commit = value
                    .pointer(&self.deployed_commit_pointer)
                    .and_then(Value::as_str)
                    .context("Deployed commit field is missing or not a string")?;
                validate_object_id(commit).context("Invalid deployed commit ID")?;
                Ok(
                    json!({"issue": self.issue, "pointer": self.deployed_commit_pointer, "commit": commit}),
                )
            },
        )?;
        let read_pr = || {
            radar.read(ReadRequest::BitbucketPr {
                project: &self.project,
                repo: &self.repo,
                pr: self.pr,
            })
        };
        let pr = observe("radar_bitbucket_pr", read_pr().await, pr_value)?;
        let build = observe(
            "radar_bitbucket_builds",
            radar
                .read(ReadRequest::BitbucketBuilds {
                    commit: &self.expected_commit,
                })
                .await,
            |value| {
                if value["isLastPage"].as_bool() != Some(true) {
                    bail!("Build result is incomplete or pagination is unknown");
                }
                let matches: Vec<_> = value["values"]
                    .as_array()
                    .context("Build values missing")?
                    .iter()
                    .filter(|build| build["key"].as_str() == Some(&self.build_key))
                    .collect();
                if matches.len() != 1 {
                    bail!(
                        "Expected exactly one build with the selected key, found {}",
                        matches.len()
                    );
                }
                let state = matches[0]["state"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .context("Build state is missing")?;
                Ok(
                    json!({"key": self.build_key, "commit": self.expected_commit, "state": state,
                "updated_date": matches[0].get("updatedDate")}),
                )
            },
        )?;
        let pr_recheck = observe("radar_bitbucket_pr", read_pr().await, pr_value)?;
        let commit_comparison = match (&jira.value, &pr.value, &pr_recheck.value) {
            (Some(jira), Some(pr), Some(recheck)) if pr == recheck => {
                if jira["commit"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&self.expected_commit))
                    && pr["source_commit"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&self.expected_commit))
                {
                    "match"
                } else {
                    "mismatch"
                }
            }
            _ => "unknown",
        };
        Ok(ComparisonReport {
            project: &self.project,
            repo: &self.repo,
            pr_id: self.pr,
            issue: &self.issue,
            deployed_commit_pointer: &self.deployed_commit_pointer,
            build_key: &self.build_key,
            expected_commit: &self.expected_commit,
            freshness: "not_assessed",
            deployment_readiness: "not_assessed",
            commit_comparison,
            jira,
            pr,
            build,
            pr_recheck,
        })
    }
}

impl ComparisonReport<'_> {
    pub fn complete(&self) -> bool {
        self.commit_comparison != "unknown" && self.build.status == "ok"
    }
}

fn pr_value(value: Value) -> Result<Value> {
    let pr = &value["pull_request"];
    let source = pr
        .pointer("/fromRef/latestCommit")
        .and_then(Value::as_str)
        .context("PR source commit is missing")?;
    validate_object_id(source).context("Invalid PR source commit")?;
    let target = pr
        .pointer("/toRef/latestCommit")
        .and_then(Value::as_str)
        .context("PR target commit is missing")?;
    validate_object_id(target).context("Invalid PR target commit")?;
    let state = pr["state"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .context("PR state is missing")?;
    Ok(json!({"id": pr["id"], "state": state, "source_commit": source, "target_commit": target}))
}

fn observe(
    source: &'static str,
    result: Result<Value>,
    extract: impl FnOnce(Value) -> Result<Value>,
) -> Result<Observation> {
    let observed_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("System clock is before Unix epoch")?
        .as_secs();
    Ok(match result.and_then(extract) {
        Ok(value) => Observation {
            source,
            observed_at_unix,
            status: "ok",
            value: Some(value),
            error: None,
        },
        Err(error) => Observation {
            source,
            observed_at_unix,
            status: "error",
            value: None,
            error: Some(format!("{error:#}")),
        },
    })
}
