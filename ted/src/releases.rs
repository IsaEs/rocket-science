//! Manual check of the live versions list: is the branch each service runs in
//! production still the newest release branch of its repository?
//!
//! Runs only when asked (`ted releases check` or the button in the UI). It reads the
//! shared live versions list through radar and the release branches of each
//! repository from Bitbucket, most recently changed first. Nothing is written
//! anywhere except the local report.

use crate::radar_bridge::{RadarBridge, ReadRequest};
use anyhow::{Context, Result, bail};
use futures_util::future::join_all;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct ReleasesConfig {
    /// Service name (as in the live versions list) -> Bitbucket `PROJECT/repo`.
    pub repos: BTreeMap<String, String>,
    /// When set, a service without an entry in `repos` is looked up as `PROJECT/<service>`.
    pub default_project: String,
    /// Bitbucket's text filter for the branch list.
    pub filter: String,
    /// Which branches count as release branches.
    pub branch_pattern: String,
    /// Release branches that never count as "newer" (test, snapshot, hotfix ...).
    pub skip_pattern: String,
    /// How many newer branches to show per service.
    pub show_newer: usize,
}

impl Default for ReleasesConfig {
    fn default() -> Self {
        Self {
            repos: BTreeMap::new(),
            default_project: String::new(),
            filter: "release".into(),
            branch_pattern: "^release/".into(),
            skip_pattern: r"(?i)(^|[/_-])(test|snapshot|hotfix)([/_-]|\d|$)".into(),
            show_newer: 3,
        }
    }
}

impl ReleasesConfig {
    pub fn validate(&self) -> Result<()> {
        Regex::new(&self.branch_pattern).context("releases.branch_pattern is not a valid regex")?;
        if !self.skip_pattern.is_empty() {
            Regex::new(&self.skip_pattern).context("releases.skip_pattern is not a valid regex")?;
        }
        if self.filter.trim().is_empty() {
            bail!("releases.filter must not be empty");
        }
        for (service, repo) in &self.repos {
            if split_repo(repo).is_none() {
                bail!("releases.repos.{service} must look like \"PROJECT/repo\"");
            }
        }
        Ok(())
    }

    fn repo_of(&self, service: &str) -> Option<String> {
        self.repos.get(service).cloned().or_else(|| {
            (!self.default_project.is_empty())
                .then(|| format!("{}/{service}", self.default_project))
        })
    }
}

fn split_repo(repo: &str) -> Option<(&str, &str)> {
    let (project, slug) = repo.split_once('/')?;
    (!project.is_empty() && !slug.is_empty() && !slug.contains('/')).then_some((project, slug))
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// The live branch is the most recently changed release branch.
    Current,
    /// Newer release branches exist.
    Outdated,
    /// The live branch was not found among the repository's release branches.
    NotFound,
    /// The live reference is not a release branch (a tag, for example): not checked.
    NotBranch,
    /// No repository is configured for the service.
    NoRepo,
    Error,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ServiceCheck {
    pub service: String,
    pub live: String,
    pub repo: Option<String>,
    pub status: Status,
    /// Release branches changed after the live one, newest first.
    #[serde(default)]
    pub newer: Vec<String>,
    /// Total count of newer branches (may exceed `newer`).
    #[serde(default)]
    pub newer_count: usize,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct Report {
    pub checked_at: String,
    pub services: Vec<ServiceCheck>,
}

/// `origin/release/x` and `refs/heads/release/x` both name `release/x`.
pub fn branch_name(reference: &str) -> &str {
    let r = reference.trim();
    r.strip_prefix("refs/heads/")
        .or_else(|| r.strip_prefix("refs/remotes/origin/"))
        .or_else(|| r.strip_prefix("origin/"))
        .unwrap_or(r)
}

/// Decides one service from its branch list (most recently changed first).
pub fn evaluate(
    cfg: &ReleasesConfig,
    branch: &Regex,
    skip: Option<&Regex>,
    live: &str,
    branches: &[String],
) -> (Status, Vec<String>, usize) {
    let live = branch_name(live);
    if !branch.is_match(live) {
        return (Status::NotBranch, Vec::new(), 0);
    }
    let Some(position) = branches.iter().position(|b| b == live) else {
        return (Status::NotFound, Vec::new(), 0);
    };
    let newer: Vec<String> = branches[..position]
        .iter()
        .filter(|b| branch.is_match(b) && !skip.is_some_and(|s| s.is_match(b)))
        .cloned()
        .collect();
    let count = newer.len();
    let status = if count == 0 {
        Status::Current
    } else {
        Status::Outdated
    };
    (
        status,
        newer.into_iter().take(cfg.show_newer).collect(),
        count,
    )
}

/// Checks every service of the live versions list (`radar live` output).
pub async fn check(bridge: &RadarBridge<'_>, cfg: &ReleasesConfig, live: &Value) -> Result<Report> {
    cfg.validate()?;
    let branch = Regex::new(&cfg.branch_pattern)?;
    let skip = (!cfg.skip_pattern.is_empty())
        .then(|| Regex::new(&cfg.skip_pattern))
        .transpose()?;
    let services = live["services"]
        .as_object()
        .context("Radar returned invalid live versions")?;
    let checks = services.iter().map(|(service, reference)| {
        let reference = reference.as_str().unwrap_or_default().to_string();
        let (branch, skip) = (&branch, skip.as_ref());
        async move {
            let repo = cfg.repo_of(service);
            let mut result = ServiceCheck {
                service: service.clone(),
                live: reference.clone(),
                repo: repo.clone(),
                status: Status::NoRepo,
                newer: Vec::new(),
                newer_count: 0,
                error: None,
            };
            if !branch.is_match(branch_name(&reference)) {
                result.status = Status::NotBranch;
                return result;
            }
            let Some((project, slug)) = repo.as_deref().and_then(split_repo) else {
                return result;
            };
            let listed = bridge
                .read(ReadRequest::BitbucketBranchesByChange {
                    project,
                    repo: slug,
                    filter: &cfg.filter,
                })
                .await;
            match listed {
                Ok(data) => {
                    let names: Vec<String> = data["values"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|b| b["displayId"].as_str().map(String::from))
                        .collect();
                    let (status, newer, count) = evaluate(cfg, branch, skip, &reference, &names);
                    result.status = status;
                    result.newer = newer;
                    result.newer_count = count;
                }
                Err(err) => {
                    result.status = Status::Error;
                    result.error = Some(format!("{err:#}"));
                }
            }
            result
        }
    });
    let services = join_all(checks).await;
    Ok(Report {
        checked_at: chrono::Local::now().to_rfc3339(),
        services,
    })
}

/// The last report, kept so the UI can show it without asking Bitbucket again.
pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("release-check.json"),
        }
    }

    pub fn load(&self) -> Result<Option<Report>> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => {
                Ok(Some(serde_json::from_str(&text).with_context(|| {
                    format!("Cannot parse {}", self.path.display())
                })?))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("Cannot read {}", self.path.display())),
        }
    }

    pub fn save(&self, report: &Report) -> Result<()> {
        crate::triage::write_atomic(&self.path, &serde_json::to_vec_pretty(report)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(live: &str, branches: &[&str]) -> (Status, Vec<String>, usize) {
        let cfg = ReleasesConfig::default();
        let branch = Regex::new(&cfg.branch_pattern).unwrap();
        let skip = Regex::new(&cfg.skip_pattern).unwrap();
        let names: Vec<String> = branches.iter().map(|s| s.to_string()).collect();
        evaluate(&cfg, &branch, Some(&skip), live, &names)
    }

    #[test]
    fn newest_branch_is_current() {
        let r = run("origin/release/B", &["release/B", "release/A"]);
        assert_eq!(r.0, Status::Current);
    }

    #[test]
    fn newer_release_makes_it_outdated_but_hotfix_does_not() {
        let r = run(
            "release/A",
            &[
                "release/C",
                "release/hotfix-1",
                "release/B_test",
                "release/B",
                "release/A",
            ],
        );
        assert_eq!(r.0, Status::Outdated);
        assert_eq!(r.1, vec!["release/C", "release/B"]);
        assert_eq!(r.2, 2);
    }

    #[test]
    fn tags_and_missing_branches() {
        assert_eq!(run("v1.4.2", &["release/A"]).0, Status::NotBranch);
        assert_eq!(run("release/Z", &["release/A"]).0, Status::NotFound);
    }

    #[test]
    fn repo_lookup() {
        let mut cfg = ReleasesConfig::default();
        assert_eq!(cfg.repo_of("order"), None);
        cfg.default_project = "PROJ".into();
        assert_eq!(cfg.repo_of("order").as_deref(), Some("PROJ/order"));
        cfg.repos
            .insert("order".into(), "CORE/order-service".into());
        assert_eq!(cfg.repo_of("order").as_deref(), Some("CORE/order-service"));
    }
}
