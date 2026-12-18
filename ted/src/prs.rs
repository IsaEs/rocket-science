//! PR screen: the user's open PRs (to review / authored), details with build,
//! target-branch Sonar and a config-change rule, the diff, and review drafts
//! that are only published when the user picks them.
//!
//! Sonar runs only on release branches in many pipelines, so a PR never gets a
//! "Sonar passed" badge: only the target release branch's last analysis is
//! shown, labelled as such (`release_branch_pattern`).

use crate::radar_bridge::{RadarBridge, ReadRequest, WriteRequest};
use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct PrConfig {
    /// PRs per group.
    pub limit: u32,
    /// Target branches on which the pipeline runs Sonar.
    pub release_branch_pattern: String,
    /// Sonar project key template (`{project}`, `{repo}`); empty hides Sonar.
    pub sonar_project: String,
    /// Ask Sonar for the target branch's analysis (Developer Edition and above).
    pub sonar_branch: bool,
    /// Changed files that count as config changes.
    pub config_file_pattern: String,
    /// Jira keys in PR title/branch.
    pub key_pattern: String,
    /// Your Bitbucket user slug; enables "Onayla". Empty hides it.
    pub user_slug: String,
    /// Extra instructions copied into the review task file (`ted review prepare`).
    pub review_instructions: String,
    /// Changed files hidden from the diff views (test files by default); a toggle shows them.
    pub diff_hide_pattern: String,
}

impl Default for PrConfig {
    fn default() -> Self {
        Self {
            limit: 50,
            release_branch_pattern: "^release/".into(),
            sonar_project: "{repo}".into(),
            sonar_branch: false,
            config_file_pattern:
                r"(^|/)(application|bootstrap)[^/]*\.(ya?ml|properties)$|(^|/)values[^/]*\.ya?ml$"
                    .into(),
            key_pattern: r"[A-Z][A-Z0-9]+-\d+".into(),
            user_slug: String::new(),
            review_instructions: String::new(),
            diff_hide_pattern: r"(^|/)(src/test|tests?|__tests__)/|(Test|Tests|IT|Spec)\.[A-Za-z]+$|\.(test|spec)\.[jt]sx?$"
                .into(),
        }
    }
}

impl PrConfig {
    pub fn validate(&self) -> Result<()> {
        for (name, re) in [
            ("release_branch_pattern", &self.release_branch_pattern),
            ("config_file_pattern", &self.config_file_pattern),
            ("key_pattern", &self.key_pattern),
            ("diff_hide_pattern", &self.diff_hide_pattern),
        ] {
            Regex::new(re).with_context(|| format!("prs.{name} is not a valid regex"))?;
        }
        if !(1..=100).contains(&self.limit) {
            bail!("prs.limit must be 1..100");
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Clone)]
pub struct PrItem {
    pub group: String,
    pub project: String,
    pub repo: String,
    pub id: u64,
    pub title: String,
    pub from: String,
    pub to: String,
    pub author: String,
    pub updated: i64,
    pub issue: Option<String>,
    pub approvals: usize,
    pub reviewers: usize,
    pub url: String,
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

pub fn item(group: &str, pr: &Value, key: &Regex) -> PrItem {
    let reviewers = pr["reviewers"].as_array().cloned().unwrap_or_default();
    let title = s(&pr["title"]);
    let from = s(&pr["fromRef"]["displayId"]);
    PrItem {
        group: group.into(),
        project: s(&pr["toRef"]["repository"]["project"]["key"]),
        repo: s(&pr["toRef"]["repository"]["slug"]),
        id: pr["id"].as_u64().unwrap_or(0),
        issue: key
            .find(&title)
            .map(|m| m.as_str().to_string())
            .or_else(|| {
                key.find(&from.to_ascii_uppercase())
                    .map(|m| m.as_str().to_string())
            }),
        title,
        from,
        to: s(&pr["toRef"]["displayId"]),
        author: s(&pr["author"]["user"]["displayName"]),
        updated: pr["updatedDate"].as_i64().unwrap_or(0),
        approvals: reviewers
            .iter()
            .filter(|r| r["approved"].as_bool() == Some(true))
            .count(),
        reviewers: reviewers.len(),
        url: s(&pr["links"]["self"][0]["href"]),
    }
}

/// PRs waiting for my review, then the ones I opened.
pub async fn list(bridge: &RadarBridge<'_>, cfg: &PrConfig) -> Result<Vec<PrItem>> {
    let key = Regex::new(&cfg.key_pattern)?;
    let (review, mine) = tokio::join!(
        bridge.read(ReadRequest::BitbucketDashboardPrs {
            role: "reviewer",
            limit: cfg.limit
        }),
        bridge.read(ReadRequest::BitbucketDashboardPrs {
            role: "author",
            limit: cfg.limit
        }),
    );
    let mut out = Vec::new();
    for (group, data) in [
        ("Benden review bekleyen", review?),
        ("Benim açtıklarım", mine?),
    ] {
        out.extend(
            data["values"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|pr| item(group, pr, &key)),
        );
    }
    Ok(out)
}

#[derive(Debug, Serialize)]
pub struct Sonar {
    /// The target is a release branch (Sonar runs there).
    pub applies: bool,
    pub project: String,
    pub branch: String,
    pub status: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Detail {
    pub item: PrItem,
    pub description: String,
    pub state: String,
    pub head: String,
    pub files: Vec<(String, String)>,
    pub builds: Vec<(String, String, String)>,
    pub sonar: Option<Sonar>,
    /// Changed files that look like config.
    pub config_files: Vec<String>,
    pub can_approve: bool,
    pub can_draft: bool,
}

pub async fn detail(
    bridge: &RadarBridge<'_>,
    cfg: &PrConfig,
    project: &str,
    repo: &str,
    id: u64,
) -> Result<Detail> {
    let data = bridge
        .read(ReadRequest::BitbucketPr {
            project,
            repo,
            pr: id,
        })
        .await?;
    let pr = &data["pull_request"];
    let key = Regex::new(&cfg.key_pattern)?;
    let mut it = item("", pr, &key);
    if it.project.is_empty() {
        it.project = project.into();
        it.repo = repo.into();
    }
    let files: Vec<(String, String)> = data["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| (s(&c["type"]), s(&c["path"]["toString"])))
        .collect();
    let head = s(&pr["fromRef"]["latestCommit"]);
    let builds = if head.len() == 40 {
        match bridge
            .read(ReadRequest::BitbucketBuilds { commit: &head })
            .await
        {
            Ok(b) => b["values"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| {
                    (
                        Some(s(&v["name"]))
                            .filter(|n| !n.is_empty())
                            .unwrap_or_else(|| s(&v["key"])),
                        s(&v["state"]),
                        s(&v["url"]),
                    )
                })
                .collect(),
            Err(e) => vec![("build".into(), "ERROR".into(), format!("{e:#}"))],
        }
    } else {
        Vec::new()
    };
    let release = Regex::new(&cfg.release_branch_pattern)?;
    let sonar = if cfg.sonar_project.is_empty() {
        None
    } else {
        let project_key = cfg
            .sonar_project
            .replace("{project}", project)
            .replace("{repo}", repo);
        let applies = release.is_match(&it.to);
        let mut out = Sonar {
            applies,
            project: project_key.clone(),
            branch: it.to.clone(),
            status: None,
            error: None,
        };
        if applies {
            let branch = if cfg.sonar_branch { it.to.as_str() } else { "" };
            match bridge
                .read(ReadRequest::SonarStatus {
                    project: &project_key,
                    branch,
                })
                .await
            {
                Ok(v) => out.status = v["quality_gate"]["status"].as_str().map(str::to_string),
                Err(e) => out.error = Some(format!("{e:#}")),
            }
        }
        Some(out)
    };
    let config_re = Regex::new(&cfg.config_file_pattern)?;
    Ok(Detail {
        config_files: files
            .iter()
            .filter(|(_, p)| config_re.is_match(p))
            .map(|(_, p)| p.clone())
            .collect(),
        description: s(&pr["description"]),
        state: s(&pr["state"]),
        head,
        files,
        builds,
        sonar,
        can_approve: !cfg.user_slug.is_empty(),
        can_draft: true,
        item: it,
    })
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct DiffLine {
    /// "+", "-" or " "
    pub kind: String,
    pub text: String,
    /// Line number in the new file (or old file for removed lines).
    pub line: u32,
}

#[derive(Debug, Serialize, Clone)]
pub struct FileDiff {
    pub path: String,
    pub hunks: Vec<Vec<DiffLine>>,
}

/// Bitbucket diff JSON to files and hunks.
pub fn parse_diff(data: &Value) -> Vec<FileDiff> {
    data["diffs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| {
            let path = d["destination"]["toString"]
                .as_str()
                .or(d["source"]["toString"].as_str())
                .unwrap_or_default()
                .to_string();
            let hunks = d["hunks"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|h| {
                    h["segments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .flat_map(|seg| {
                            let kind = match seg["type"].as_str() {
                                Some("ADDED") => "+",
                                Some("REMOVED") => "-",
                                _ => " ",
                            };
                            seg["lines"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(move |l| DiffLine {
                                    kind: kind.into(),
                                    text: s(&l["line"]),
                                    line: if kind == "-" {
                                        l["source"].as_u64()
                                    } else {
                                        l["destination"].as_u64()
                                    }
                                    .unwrap_or(0) as u32,
                                })
                        })
                        .collect()
                })
                .collect();
            FileDiff { path, hunks }
        })
        .collect()
}

pub async fn diff(
    bridge: &RadarBridge<'_>,
    project: &str,
    repo: &str,
    id: u64,
) -> Result<Vec<FileDiff>> {
    Ok(parse_diff(
        &bridge
            .read(ReadRequest::BitbucketDiff {
                project,
                repo,
                pr: id,
            })
            .await?,
    ))
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Draft {
    /// "Önemli", "Öneri" or "Not"
    pub severity: String,
    pub path: String,
    pub line: u32,
    pub text: String,
    #[serde(default)]
    pub published: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct Drafts {
    pub head: String,
    pub drafts: Vec<Draft>,
}

pub struct DraftStore {
    dir: PathBuf,
}

impl DraftStore {
    pub fn new(state_dir: &std::path::Path) -> Self {
        Self {
            dir: state_dir.join("reviews"),
        }
    }

    fn path(&self, project: &str, repo: &str, id: u64) -> Result<PathBuf> {
        let ok = |v: &str| {
            !v.is_empty()
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                && !v.contains("..")
        };
        if !ok(project) || !ok(repo) {
            bail!("Geçersiz proje veya repo");
        }
        Ok(self.dir.join(format!("{project}__{repo}__{id}.json")))
    }

    pub fn load(&self, project: &str, repo: &str, id: u64) -> Result<Drafts> {
        match std::fs::read_to_string(self.path(project, repo, id)?) {
            Ok(t) => serde_json::from_str(&t).context("Taslak dosyası bozuk"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Drafts::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, project: &str, repo: &str, id: u64, drafts: &Drafts) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(
            self.path(project, repo, id)?,
            serde_json::to_vec_pretty(drafts)?,
        )?;
        Ok(())
    }
}

/// Publishes the drafts at `indexes` as PR comments; marks them published.
pub async fn publish(
    bridge: &RadarBridge<'_>,
    project: &str,
    repo: &str,
    id: u64,
    drafts: &mut Drafts,
    indexes: &[usize],
    diff: &[FileDiff],
) -> Result<Vec<String>> {
    let mut errors = Vec::new();
    for &i in indexes {
        let Some(d) = drafts.drafts.get(i).cloned() else {
            continue;
        };
        if d.published {
            continue;
        }
        // Anchor to the line only if that line is in the diff.
        let line_type = diff
            .iter()
            .find(|f| f.path == d.path)
            .and_then(|f| {
                f.hunks
                    .iter()
                    .flatten()
                    .find(|l| l.line == d.line && l.kind != "-")
            })
            .map(|l| if l.kind == "+" { "ADDED" } else { "CONTEXT" });
        let in_diff = diff.iter().any(|f| f.path == d.path);
        let text = if d.severity == "Önemli" || d.severity == "Öneri" {
            format!("**{}**: {}", d.severity, d.text)
        } else {
            d.text.clone()
        };
        let request = WriteRequest::BitbucketComment {
            project,
            repo,
            pr: id,
            text: &text,
            path: if in_diff { &d.path } else { "" },
            line: if line_type.is_some() { d.line } else { 0 },
            line_type: line_type.unwrap_or(""),
        };
        match bridge.write(request).await {
            Ok(_) => drafts.drafts[i].published = true,
            Err(e) => errors.push(format!("{}:{} {e:#}", d.path, d.line)),
        }
    }
    Ok(errors)
}

pub async fn approve(
    bridge: &RadarBridge<'_>,
    cfg: &PrConfig,
    project: &str,
    repo: &str,
    id: u64,
) -> Result<Value> {
    if cfg.user_slug.is_empty() {
        bail!("prs.user_slug ayarlı değil");
    }
    bridge
        .write(WriteRequest::BitbucketApprove {
            project,
            repo,
            pr: id,
            user_slug: &cfg.user_slug,
        })
        .await?;
    Ok(json!({ "approved": true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_diff_and_drafts() {
        let data = json!({"diffs": [{"destination": {"toString": "src/a.yml"}, "hunks": [{"segments": [
            {"type": "CONTEXT", "lines": [{"source": 1, "destination": 1, "line": "a:"}]},
            {"type": "REMOVED", "lines": [{"source": 2, "destination": 2, "line": "  b: 1"}]},
            {"type": "ADDED", "lines": [{"source": 3, "destination": 2, "line": "  b: 2"}]}
        ]}]}]});
        let files = parse_diff(&data);
        assert_eq!(files[0].path, "src/a.yml");
        let kinds: Vec<_> = files[0].hunks[0]
            .iter()
            .map(|l| (l.kind.as_str(), l.line))
            .collect();
        assert_eq!(kinds, [(" ", 1), ("-", 2), ("+", 2)]);
    }

    #[test]
    fn items_take_issue_from_title_or_branch() {
        let key = Regex::new(r"[A-Z][A-Z0-9]+-\d+").unwrap();
        let pr = json!({"id": 4, "title": "Fix", "fromRef": {"displayId": "feature/proj-12-x"}, "toRef": {"displayId": "release/r1", "repository": {"slug": "svc", "project": {"key": "P"}}}, "reviewers": [{"approved": true}, {"approved": false}]});
        let it = item("g", &pr, &key);
        assert_eq!(it.issue.as_deref(), Some("PROJ-12"));
        assert_eq!((it.approvals, it.reviewers), (1, 2));
    }
}
