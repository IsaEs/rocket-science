//! Epic PR advisory: evaluates technical PR evidence for an allow-listed test
//! environment. Jira deployment-task mapping remains unknown, so it never
//! returns allowed=true, approves, pushes or merges.
//!
//! `[pr_gate]` answers a different question (should TED approve a PR waiting for
//! me) and keeps doing so; this gate only reads. Both are driven by the same
//! Bitbucket facts, so the approval itself stays in `pr_approval` and nothing here
//! can write. The verdict is the same in CLI, MCP and HTTP because all three call
//! [`check_value`].
//!
//! Rules, all of which must hold (anything else is a refusal with the reasons):
//! - `[epic_pr] enabled = true` (default off) and the request matches an
//!   `[[epic_pr.allow]]` entry exactly: environment, project, repository,
//!   deployment key and epic ref. Production-like environments and anything not in
//!   the list are refused before Bitbucket is even read.
//! - The PR is OPEN, not a draft, and targets exactly that epic ref.
//! - Source and target are full commit IDs. The builds are read for the exact
//!   source commit: at least one, all successful, none missing from
//!   `required_builds`. The review is an approval whose `lastReviewedCommit` is that
//!   source commit, no reviewer asks for changes.
//! - Bitbucket's merge check says `canMerge=true`, `conflicted=false`, no vetoes.
//! - Everything is read twice; the second read is the one answered, and the two
//!   reads must agree on the commits and on every fact above. Stale cached radar
//!   answers count as failures.

use crate::radar_bridge::{RadarBridge, ReadRequest, valid_identifier};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
#[serde(deny_unknown_fields, default)]
pub struct EpicPrConfig {
    /// Off unless set; nothing is allowed while off.
    pub enabled: bool,
    /// Approvals of the exact source commit that are needed (default 1).
    pub min_approvals: Option<u32>,
    /// Servers without draft PRs never send a `draft` field. Off (default): a PR
    /// without that field is refused. On: a missing field counts as not a draft.
    pub assume_no_drafts: bool,
    /// Build keys that must be present and successful. Empty: at least one build,
    /// and every build reported for the commit must be successful.
    pub required_builds: Vec<String>,
    /// What may be answered "yes"; matched exactly, no patterns.
    pub allow: Vec<EpicAllow>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct EpicAllow {
    pub environment: String,
    pub project: String,
    pub repo: String,
    /// Your own key for what is deployed (service or deployment name).
    pub deployment_key: String,
    /// Target branch, exactly, e.g. `epic/example`.
    pub epic_ref: String,
    /// Must be `"test"`: this gate is only for explicitly configured test deployments.
    pub purpose: String,
    /// Forks whose PRs may be answered, as `PROJECT/repo`. Empty: the PR must come
    /// from the same repository as its target.
    #[serde(default)]
    pub source_repos: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EpicRequest {
    pub environment: String,
    pub project: String,
    pub repo: String,
    pub deployment_key: String,
    pub epic_ref: String,
    pub pr: u64,
}

#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Serialize)]
pub struct Verdict {
    /// Always false until an actual Jira deployment task is verified.
    pub allowed: bool,
    /// Technical read-only checks, distinct from eligibility/authorization.
    pub technical_checks_passed: bool,
    pub request: EpicRequest,
    /// Always false: `deployment_key` is only matched as a label, never checked
    /// against a Jira deployment task.
    pub deployment_key_verified: bool,
    pub deployment_mapping_status: &'static str,
    pub deployment_key_note: &'static str,
    /// Always false: this verdict is a read, never permission to push or merge.
    pub git_or_merge_authorized: bool,
    pub source_commit: Option<String>,
    pub target_commit: Option<String>,
    pub checks: Vec<Check>,
    /// Moment of the final read this verdict is based on.
    pub read_at: String,
    /// Always says what the verdict is worth; callers must read it.
    pub valid_only_for: String,
    /// Number of complete read rounds that agreed (0 when refused before reading).
    pub reads: u32,
    pub checked_at: String,
}

const KEY_NOTE: &str = "Deployment mapping is unknown: deployment_key is only an allow-list label, not a verified Jira deployment task. A caller must check the task itself. No permission to proceed is given.";

const NOTICE: &str = "Technical evidence only, for the source commit and moment it was read. Deployment eligibility unknown; no permission to act.";

fn notice(source: Option<&str>, read_at: &str) -> String {
    format!(
        "Technical evidence only for source commit {} as read at {read_at}; deployment eligibility unknown; no permission to act.",
        source.unwrap_or("(unknown)")
    )
}

/// Production is never answered yes, whatever the list says. A name counts as
/// production when one of its words is a production word (`prod-eu`, `live`);
/// `preprod` is its own word and stays a normal, listable environment.
pub fn is_production(environment: &str) -> bool {
    environment
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| matches!(w, "prod" | "production" | "prd" | "live"))
}

fn plain(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
        && !s.contains("..")
}

impl EpicPrConfig {
    pub fn validate(&self) -> Result<()> {
        if self.enabled && self.allow.is_empty() {
            bail!("epic_pr.enabled needs at least one [[epic_pr.allow]] entry");
        }
        if !(1..=10).contains(&self.min_approvals.unwrap_or(1)) {
            bail!("epic_pr.min_approvals must be 1..10");
        }
        if self.required_builds.iter().any(|b| b.trim().is_empty()) {
            bail!("epic_pr.required_builds must not contain empty keys");
        }
        for a in &self.allow {
            if !plain(&a.environment) || a.environment.contains('/') {
                bail!("epic_pr.allow environment must be a plain name");
            }
            if a.purpose != "test" {
                bail!("epic_pr.allow purpose must be \"test\"");
            }
            if is_production(&a.environment) {
                bail!("epic_pr.allow never accepts a production environment");
            }
            if !valid_identifier(&a.project) || !valid_identifier(&a.repo) {
                bail!("epic_pr.allow project and repo must be plain identifiers");
            }
            if !plain(&a.deployment_key) || !plain(&a.epic_ref) {
                bail!("epic_pr.allow deployment_key and epic_ref must be plain, non-empty");
            }
            for s in &a.source_repos {
                let ok = s
                    .split_once('/')
                    .is_some_and(|(p, r)| valid_identifier(p) && valid_identifier(r));
                if !ok {
                    bail!("epic_pr.allow source_repos entries must look like PROJECT/repo");
                }
            }
            if matches!(
                a.epic_ref.to_ascii_lowercase().as_str(),
                "main" | "master" | "develop" | "development" | "trunk" | "default"
            ) || a.epic_ref.to_ascii_lowercase().starts_with("release/")
            {
                bail!(
                    "epic_pr.allow epic_ref must be an epic branch, not a default or release branch"
                );
            }
            if a.epic_ref.starts_with('/') || a.epic_ref.ends_with('/') {
                bail!("epic_pr.allow epic_ref must be a branch name such as epic/example");
            }
        }
        Ok(())
    }

    /// Every allow entry must map to the configured `[deploy]` side: its environment
    /// is a `[[deploy.environments]]` name and its repository is in `deploy.repos`.
    /// Names are not guessed, a free-text alias is a configuration error.
    pub fn validate_against(&self, deploy: &crate::deploy::DeployConfig) -> Result<()> {
        for a in &self.allow {
            if deploy.environment(&a.environment).is_none() {
                bail!(
                    "epic_pr.allow environment `{}` is not a [[deploy.environments]] name",
                    a.environment
                );
            }
            let repo = format!("{}/{}", a.project, a.repo);
            if !deploy.repos.iter().any(|r| r.eq_ignore_ascii_case(&repo)) {
                bail!("epic_pr.allow repository `{repo}` is not listed in deploy.repos");
            }
        }
        Ok(())
    }

    fn matching(&self, r: &EpicRequest) -> Option<&EpicAllow> {
        self.allow.iter().find(|a| {
            a.environment.eq_ignore_ascii_case(&r.environment)
                && a.project.eq_ignore_ascii_case(&r.project)
                && a.repo.eq_ignore_ascii_case(&r.repo)
                && a.deployment_key == r.deployment_key
                && a.epic_ref == r.epic_ref
        })
    }
}

impl EpicRequest {
    fn validate(&self) -> Result<()> {
        if !plain(&self.environment)
            || !valid_identifier(&self.project)
            || !valid_identifier(&self.repo)
            || !plain(&self.deployment_key)
            || !plain(&self.epic_ref)
            || self.pr == 0
        {
            bail!("Invalid epic PR request");
        }
        Ok(())
    }
}

fn fail(name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        name,
        passed: false,
        detail: detail.into(),
    }
}
fn pass(name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        name,
        passed: true,
        detail: detail.into(),
    }
}
fn stale(v: &Value) -> bool {
    v["_radar_cache"]["status"] == "stale" || v.get("_error").is_some()
}

/// One complete read of everything the verdict depends on.
struct Observation {
    pr: Value,
    merge: Value,
    builds: Value,
    /// Heads of the source and target branches, read from the branch lists.
    heads: Option<(String, String)>,
    /// The PR read once more after merge status, builds and branches.
    pr_final: Value,
}

async fn observe(bridge: &RadarBridge<'_>, r: &EpicRequest) -> Result<Observation> {
    let raw = bridge
        .read(ReadRequest::BitbucketPr {
            project: &r.project,
            repo: &r.repo,
            pr: r.pr,
        })
        .await?;
    let pr = raw["pull_request"].clone();
    let source = commit(&pr["fromRef"]["latestCommit"]);
    let merge = bridge
        .read(ReadRequest::BitbucketMergeStatus {
            project: &r.project,
            repo: &r.repo,
            pr: r.pr,
        })
        .await?;
    // Without a valid source commit there is nothing to ask builds about; the
    // evaluation then fails on the commit check.
    let builds = match source.as_deref() {
        Some(c) => {
            bridge
                .read(ReadRequest::BitbucketBuildsAll { commit: c })
                .await?
        }
        None => Value::Null,
    };
    let heads = branch_heads(bridge, r, &pr).await?;
    let pr_final = bridge
        .read(ReadRequest::BitbucketPr {
            project: &r.project,
            repo: &r.repo,
            pr: r.pr,
        })
        .await?["pull_request"]
        .clone();
    Ok(Observation {
        pr,
        merge,
        builds,
        heads,
        pr_final,
    })
}

/// Actual heads of the source and target branches, from Bitbucket's branch lists
/// (not from the PR's own advertised commits). `None` when a branch is not found.
async fn branch_heads(
    bridge: &RadarBridge<'_>,
    r: &EpicRequest,
    pr: &Value,
) -> Result<Option<(String, String)>> {
    let head = async |project: &str, repo: &str, branch: &str| -> Result<Option<String>> {
        if branch.is_empty() || !valid_identifier(project) || !valid_identifier(repo) {
            return Ok(None);
        }
        let list = bridge
            .read(ReadRequest::BitbucketBranchExact {
                project,
                repo,
                branch,
            })
            .await?;
        if stale(&list) {
            return Ok(None);
        }
        let hits: Vec<&Value> = list["values"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| {
                b["displayId"].as_str() == Some(branch)
                    && b["id"].as_str() == Some(format!("refs/heads/{branch}").as_str())
            })
            .collect();
        Ok(match hits.as_slice() {
            [one] => commit(&one["latestCommit"]),
            _ => None, // missing or ambiguous
        })
    };
    let from = &pr["fromRef"];
    let source = head(
        from["repository"]["project"]["key"]
            .as_str()
            .unwrap_or_default(),
        from["repository"]["slug"].as_str().unwrap_or_default(),
        from["displayId"].as_str().unwrap_or_default(),
    )
    .await?;
    let target = head(
        &r.project,
        &r.repo,
        pr["toRef"]["displayId"].as_str().unwrap_or_default(),
    )
    .await?;
    Ok(source.zip(target))
}

fn commit(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|c| crate::git_diff::validate_object_id(c).is_ok())
        .map(str::to_ascii_lowercase)
}

fn user(v: &Value) -> String {
    v["slug"]
        .as_str()
        .or_else(|| v["name"].as_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Pure decision over one observation. Returns the checks and a fingerprint of
/// every fact used, so two reads can be compared.
fn evaluate(
    cfg: &EpicPrConfig,
    entry: &EpicAllow,
    r: &EpicRequest,
    o: &Observation,
) -> (Vec<Check>, Value, Option<String>, Option<String>) {
    let mut checks = Vec::new();
    let pr = &o.pr;
    let identity_ok = pr["id"].as_u64() == Some(r.pr)
        && pr["toRef"]["repository"]["project"]["key"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(&r.project))
        && pr["toRef"]["repository"]["slug"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(&r.repo));
    checks.push(if identity_ok {
        pass("identity", "Bitbucket answered for this exact PR")
    } else {
        fail("identity", "Bitbucket PR does not match project/repo/id")
    });
    let state = pr["state"].as_str().unwrap_or_default();
    let draft_field = pr["draft"].as_bool();
    let draft = draft_field.unwrap_or(false);
    checks.push(if state != "OPEN" || stale(pr) {
        fail("open", format!("state={state:?}"))
    } else if draft {
        fail("open", "PR is a draft")
    } else if draft_field.is_none() && !cfg.assume_no_drafts {
        fail(
            "open",
            "Bitbucket sent no `draft` field, so draft state is unknown; set epic_pr.assume_no_drafts = true only for servers without draft PRs",
        )
    } else {
        pass("open", "PR is open and not a draft")
    });
    let target = pr["toRef"]["displayId"].as_str().unwrap_or_default();
    let target_full = pr["toRef"]["id"].as_str();
    checks.push(
        if target == entry.epic_ref
            && target_full == Some(format!("refs/heads/{}", entry.epic_ref).as_str())
            && pr["fromRef"]["id"].as_str().is_some_and(|f| {
                pr["fromRef"]["displayId"]
                    .as_str()
                    .is_some_and(|d| !d.is_empty() && f == format!("refs/heads/{d}"))
            })
        {
            pass("epic_ref", format!("targets {target}"))
        } else {
            fail("epic_ref", format!("targets {target:?}, not the epic ref"))
        },
    );
    let from_repo = format!(
        "{}/{}",
        pr["fromRef"]["repository"]["project"]["key"]
            .as_str()
            .unwrap_or_default(),
        pr["fromRef"]["repository"]["slug"]
            .as_str()
            .unwrap_or_default()
    );
    let same_repo = from_repo.eq_ignore_ascii_case(&format!("{}/{}", r.project, r.repo));
    let named = entry
        .source_repos
        .iter()
        .any(|s| s.eq_ignore_ascii_case(&from_repo));
    checks.push(if same_repo || named {
        pass("source_repo", format!("source repository {from_repo}"))
    } else {
        fail(
            "source_repo",
            format!("source repository {from_repo:?} is not the target repository and not in source_repos"),
        )
    });
    let source = commit(&pr["fromRef"]["latestCommit"]);
    let target_commit = commit(&pr["toRef"]["latestCommit"]);
    checks.push(if source.is_some() && target_commit.is_some() {
        pass("commits", "exact source and target commit IDs known")
    } else {
        fail("commits", "source or target is not a full commit ID")
    });

    // Builds of the exact source commit.
    let values: Vec<&Value> = o.builds["values"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let state_of = |v: &Value| v["state"].as_str().unwrap_or_default().to_string();
    let mut builds: Vec<(String, String)> = values
        .iter()
        .map(|v| {
            (
                v["key"].as_str().unwrap_or_default().to_string(),
                state_of(v),
            )
        })
        .collect();
    builds.sort();
    let keys: std::collections::BTreeSet<&String> = builds.iter().map(|(k, _)| k).collect();
    let paged = o.builds["isLastPage"] == true
        && o.builds["start"].as_u64() == Some(0)
        && o.builds["size"].as_u64() == Some(builds.len() as u64);
    let complete = paged
        && builds.iter().all(|(k, _)| !k.trim().is_empty())
        && keys.len() == builds.len()
        && !stale(&o.builds);
    let all_ok = !builds.is_empty() && builds.iter().all(|(_, s)| s == "SUCCESSFUL");
    let required_ok = cfg
        .required_builds
        .iter()
        .all(|k| builds.iter().any(|(b, s)| b == k && s == "SUCCESSFUL"));
    checks.push(if source.is_some() && complete && all_ok && required_ok {
        pass(
            "builds",
            format!("{} build(s) successful for the source commit", builds.len()),
        )
    } else {
        fail(
            "builds",
            if !complete {
                "build list incomplete, paged, duplicated, has an unnamed build or is from a stale cache".to_string()
            } else if builds.is_empty() {
                "no build for the source commit".to_string()
            } else {
                format!("builds not all successful or required missing: {builds:?}")
            },
        )
    });

    // Review of the exact source commit.
    let author = user(&pr["author"]["user"]);
    let mut approvals = std::collections::BTreeSet::new();
    let mut needs_work = false;
    for rev in pr["reviewers"].as_array().into_iter().flatten() {
        let who = user(&rev["user"]);
        match rev["status"].as_str() {
            Some("NEEDS_WORK") => needs_work = true,
            _ if who.is_empty() => {} // unidentified reviewers never count
            Some("APPROVED")
                if who != author
                    && source.is_some()
                    && rev["lastReviewedCommit"]
                        .as_str()
                        .map(str::to_ascii_lowercase)
                        == source =>
            {
                approvals.insert(who);
            }
            _ => {}
        }
    }
    let approvals: Vec<String> = approvals.into_iter().collect();
    let need = cfg.min_approvals.unwrap_or(1) as usize;
    checks.push(if author.is_empty() {
        fail(
            "review",
            "PR author has no identity, so the author's own approval cannot be excluded",
        )
    } else if approvals.len() >= need && !needs_work {
        pass("review", format!("{} approval(s) of the exact source commit", approvals.len()))
    } else {
        fail(
            "review",
            format!(
                "{} of {need} approval(s) of the exact source commit; changes requested: {needs_work}",
                approvals.len()
            ),
        )
    });

    // Bitbucket's own merge verdict.
    let m = &o.merge;
    let vetoes = m["vetoes"].as_array();
    checks.push(
        if m["canMerge"] == true
            && m["conflicted"] == false
            && vetoes.is_some_and(|v| v.is_empty())
            && !stale(m)
        {
            pass("merge_status", "canMerge, no conflict, no veto")
        } else {
            fail(
                "merge_status",
                format!(
                    "canMerge={} conflicted={} vetoes={}",
                    m["canMerge"],
                    m["conflicted"],
                    vetoes.map_or("unknown".to_string(), |v| v.len().to_string())
                ),
            )
        },
    );
    checks.push(match (&o.heads, &source, &target_commit) {
        (Some((s, t)), Some(sc), Some(tc)) if s == sc && t == tc => pass(
            "branch_heads",
            "branch lists show the same source and target heads",
        ),
        _ => fail(
            "branch_heads",
            "actual source/target branch heads are missing or differ from the PR's commits",
        ),
    });
    let identity_of = |v: &Value| {
        json!([
            v["id"],
            v["version"],
            v["state"],
            v["draft"],
            v["author"]["user"],
            v["fromRef"]["id"],
            v["fromRef"]["displayId"],
            v["fromRef"]["latestCommit"],
            v["fromRef"]["repository"]["project"]["key"],
            v["fromRef"]["repository"]["slug"],
            v["toRef"]["id"],
            v["toRef"]["displayId"],
            v["toRef"]["latestCommit"],
            v["toRef"]["repository"]["project"]["key"],
            v["toRef"]["repository"]["slug"],
            v["reviewers"],
        ])
    };
    let final_ok = !o.pr_final.is_null()
        && !stale(&o.pr_final)
        && identity_of(&o.pr_final) == identity_of(&o.pr);
    checks.push(if final_ok {
        pass(
            "final_snapshot",
            "the PR read again after builds and merge check is unchanged",
        )
    } else {
        fail(
            "final_snapshot",
            "the PR changed while builds and merge status were read",
        )
    });
    let fingerprint = json!({
        "state": state, "draft": draft, "from_repo": from_repo, "target": target,
        "version": pr["version"], "from_ref": pr["fromRef"]["id"],
        "from_display": pr["fromRef"]["displayId"], "to_ref": pr["toRef"]["id"],
        "author": pr["author"]["user"],
        "source": source, "target_commit": target_commit,
        "builds": builds, "approvals": approvals, "needs_work": needs_work,
        "can_merge": m["canMerge"], "conflicted": m["conflicted"],
        "vetoes": vetoes.map(Vec::len),
    });
    (checks, fingerprint, source, target_commit)
}

/// The verdict. Errors only for invalid requests and unreadable radar answers;
/// a refusal is a normal answer with `allowed = false`.
pub async fn check(
    bridge: &RadarBridge<'_>,
    cfg: &EpicPrConfig,
    r: &EpicRequest,
) -> Result<Verdict> {
    r.validate()?;
    let now = || chrono::Local::now().to_rfc3339();
    let refused = |detail: String| Verdict {
        allowed: false,
        technical_checks_passed: false,
        git_or_merge_authorized: false,
        deployment_key_verified: false,
        deployment_mapping_status: "unknown",
        deployment_key_note: KEY_NOTE,
        request: r.clone(),
        source_commit: None,
        target_commit: None,
        checks: vec![
            fail("allow_list", detail),
            fail("deployment_mapping", KEY_NOTE),
        ],
        read_at: now(),
        valid_only_for: NOTICE.into(),
        reads: 0,
        checked_at: now(),
    };
    if !cfg.enabled {
        return Ok(refused("[epic_pr] is not enabled".into()));
    }
    if is_production(&r.environment) {
        return Ok(refused("production is never allowed".into()));
    }
    let Some(entry) = cfg.matching(r) else {
        return Ok(refused(
            "environment, repository, deployment key and epic ref are not an allowed combination"
                .into(),
        ));
    };
    let first = observe(bridge, r).await.context("First read failed")?;
    let (first_checks, before, ..) = evaluate(cfg, entry, r, &first);
    // The answer comes from this second, last read.
    let last = observe(bridge, r).await.context("Final read failed")?;
    let read_at = chrono::Local::now().to_rfc3339();
    let (mut checks, after, source, target) = evaluate(cfg, entry, r, &last);
    checks.push(if first_checks.iter().all(|c| c.passed) {
        pass("first_read", "the first read passed every check too")
    } else {
        fail("first_read", "the first read already failed a check")
    });
    checks.push(if before == after {
        pass(
            "stable",
            "two reads agree on commits, builds, reviews and merge status",
        )
    } else {
        fail("stable", "the PR changed between the two reads; ask again")
    });
    let source_for_notice = source.clone();
    let technical_checks_passed = checks.iter().all(|c| c.passed);
    // A successful technical advisory is not deployment eligibility. Until a
    // Jira deployment mapping is proven, explicitly refuse every verdict.
    checks.push(fail("deployment_mapping", KEY_NOTE));
    Ok(Verdict {
        allowed: false,
        technical_checks_passed,
        git_or_merge_authorized: false,
        deployment_key_verified: false,
        deployment_mapping_status: "unknown",
        deployment_key_note: KEY_NOTE,
        request: r.clone(),
        source_commit: source,
        target_commit: target,
        checks,
        read_at: read_at.clone(),
        valid_only_for: notice(source_for_notice.as_deref(), &read_at),
        reads: 2,
        checked_at: now(),
    })
}

/// Shared entry of CLI, MCP and HTTP: JSON arguments in, verdict JSON out.
pub async fn check_value(
    bridge: &RadarBridge<'_>,
    cfg: &EpicPrConfig,
    args: Value,
) -> Result<Value> {
    let req: EpicRequest = serde_json::from_value(args).context("Invalid epic PR request")?;
    Ok(serde_json::to_value(check(bridge, cfg, &req).await?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "0123456789abcdef0123456789abcdef01234567";
    const TGT: &str = "1111111111111111111111111111111111111111";

    fn cfg() -> EpicPrConfig {
        toml::from_str(
            r#"
enabled = true
[[allow]]
environment = "test"
project = "DEMO"
repo = "svc"
deployment_key = "svc-a"
epic_ref = "epic/example"
purpose = "test"
"#,
        )
        .unwrap()
    }
    fn req() -> EpicRequest {
        EpicRequest {
            environment: "test".into(),
            project: "DEMO".into(),
            repo: "svc".into(),
            deployment_key: "svc-a".into(),
            epic_ref: "epic/example".into(),
            pr: 7,
        }
    }
    fn obs() -> Observation {
        obs_raw() // pr_final stays Null: the helpers below mirror `pr` unless a test sets it
    }
    fn obs_raw() -> Observation {
        Observation {
            pr: json!({"id":7,"state":"OPEN","draft":false,
                "author":{"user":{"slug":"dev"}},
                "fromRef":{"id":"refs/heads/feature/x","displayId":"feature/x","latestCommit":SRC,
                    "repository":{"slug":"svc","project":{"key":"DEMO"}}},
                "toRef":{"id":"refs/heads/epic/example","displayId":"epic/example","latestCommit":TGT,
                    "repository":{"slug":"svc","project":{"key":"DEMO"}}},
                "reviewers":[{"user":{"slug":"rev"},"status":"APPROVED","lastReviewedCommit":SRC}]}),
            merge: json!({"canMerge":true,"conflicted":false,"vetoes":[]}),
            builds: json!({"values":[{"key":"ci","state":"SUCCESSFUL"}],"isLastPage":true,"size":1,"start":0}),
            heads: Some((SRC.into(), TGT.into())),
            pr_final: Value::Null,
        }
    }
    fn synced(o: &Observation) -> Observation {
        Observation {
            pr: o.pr.clone(),
            merge: o.merge.clone(),
            builds: o.builds.clone(),
            heads: o.heads.clone(),
            pr_final: if o.pr_final.is_null() {
                o.pr.clone()
            } else {
                o.pr_final.clone()
            },
        }
    }
    fn verdict(o: &Observation) -> Vec<Check> {
        let c = cfg();
        evaluate(&c, c.matching(&req()).unwrap(), &req(), &synced(o)).0
    }
    fn failed(o: &Observation) -> Vec<&'static str> {
        verdict(o)
            .into_iter()
            .filter(|c| !c.passed)
            .map(|c| c.name)
            .collect()
    }

    #[test]
    fn happy_path_passes_every_check() {
        assert!(failed(&obs()).is_empty());
    }

    #[test]
    fn production_words_are_refused_but_preprod_is_a_normal_name() {
        for e in ["prod", "PRODUCTION", "prod-eu", "live", "eu.prd"] {
            assert!(is_production(e), "{e}");
        }
        for e in ["test", "preprod", "uat", "product-demo"] {
            assert!(!is_production(e), "{e}");
        }
        let mut c = cfg();
        c.allow[0].environment = "prod".into();
        assert!(c.validate().is_err());
    }

    #[test]
    fn each_fact_can_refuse_alone() {
        let mut o = obs();
        o.pr["state"] = json!("MERGED");
        assert_eq!(failed(&o), ["open"]);
        let mut o = obs();
        o.pr["draft"] = json!(true);
        assert_eq!(failed(&o), ["open"]);
        // Missing field: refused with its name, unless the server has no drafts.
        let mut o = obs();
        o.pr.as_object_mut().unwrap().remove("draft");
        assert_eq!(failed(&o), ["open"]);
        assert!(
            verdict(&o)
                .iter()
                .any(|c| c.detail.contains("`draft` field"))
        );
        let mut c = cfg();
        c.assume_no_drafts = true;
        let r = req();
        assert!(
            evaluate(&c, c.matching(&r).unwrap(), &r, &synced(&o))
                .0
                .iter()
                .all(|k| k.passed)
        );
        let mut o = obs();
        o.pr["toRef"]["displayId"] = json!("epic/other");
        assert!(failed(&o).contains(&"epic_ref"));
        let mut o = obs();
        o.pr["fromRef"]["latestCommit"] = json!("abc");
        assert!(failed(&o).contains(&"commits"));
        let mut o = obs();
        o.builds["values"][0]["state"] = json!("FAILED");
        assert_eq!(failed(&o), ["builds"]);
        let mut o = obs();
        o.builds["isLastPage"] = json!(false);
        assert_eq!(failed(&o), ["builds"]);
        let mut o = obs();
        o.builds["values"] = json!([]);
        assert_eq!(failed(&o), ["builds"]);
        let mut o = obs();
        o.merge["canMerge"] = json!(false);
        assert_eq!(failed(&o), ["merge_status"]);
        let mut o = obs();
        o.merge["conflicted"] = json!(true);
        assert_eq!(failed(&o), ["merge_status"]);
        let mut o = obs();
        o.merge["vetoes"] = json!([{"summaryMessage":"x"}]);
        assert_eq!(failed(&o), ["merge_status"]);
        let mut o = obs();
        o.merge.as_object_mut().unwrap().remove("vetoes");
        assert_eq!(failed(&o), ["merge_status"]);
        let mut o = obs();
        o.merge["_radar_cache"] = json!({"status":"stale"});
        assert_eq!(failed(&o), ["merge_status"]);
    }

    #[test]
    fn source_repository_is_pinned_unless_a_fork_is_named() {
        let mut o = obs();
        o.pr["fromRef"]["repository"]["slug"] = json!("fork");
        assert_eq!(failed(&o), ["source_repo"]);
        o.pr["fromRef"]["repository"]
            .as_object_mut()
            .unwrap()
            .remove("slug");
        assert_eq!(failed(&o), ["source_repo"]);
        let mut c = cfg();
        c.allow[0].source_repos = vec!["demo/fork".into()];
        assert!(c.validate().is_ok());
        let mut o = obs();
        o.pr["fromRef"]["repository"]["slug"] = json!("fork");
        let r = req();
        assert!(
            evaluate(&c, c.matching(&r).unwrap(), &r, &synced(&o))
                .0
                .iter()
                .all(|k| k.passed)
        );
        c.allow[0].source_repos = vec!["bad".into()];
        assert!(c.validate().is_err());
    }

    #[test]
    fn reviewers_must_be_distinct_identified_and_refs_full() {
        let mut c = cfg();
        c.min_approvals = Some(2);
        let r = req();
        let mut o = obs();
        // Same reviewer twice, and one without identity: still one approval.
        let rev = o.pr["reviewers"][0].clone();
        o.pr["reviewers"].as_array_mut().unwrap().push(rev);
        o.pr["reviewers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"user":{},"status":"APPROVED","lastReviewedCommit":SRC}));
        let (checks, ..) = evaluate(&c, c.matching(&r).unwrap(), &r, &synced(&o));
        assert!(checks.iter().any(|k| k.name == "review" && !k.passed));
        let mut o = obs();
        o.pr["toRef"].as_object_mut().unwrap().remove("id");
        assert!(failed(&o).contains(&"epic_ref"));
        let mut o = obs();
        o.pr["fromRef"]["id"] = json!("refs/tags/v1");
        assert!(failed(&o).contains(&"epic_ref"));
        let mut c = cfg();
        c.allow[0].purpose = "deploy".into();
        assert!(c.validate().is_err());
    }

    #[test]
    fn branch_heads_final_snapshot_and_build_lists_are_proven() {
        let mut o = obs();
        o.heads = Some((TGT.into(), TGT.into()));
        assert_eq!(failed(&o), ["branch_heads"]);
        let mut o = obs();
        o.heads = None;
        assert_eq!(failed(&o), ["branch_heads"]);
        let mut o = obs();
        o.pr_final = o.pr.clone();
        o.pr_final["fromRef"]["latestCommit"] = json!(TGT);
        assert_eq!(failed(&o), ["final_snapshot"]);
        let mut o = obs();
        o.pr_final = o.pr.clone();
        o.pr_final["reviewers"] = json!([]);
        assert_eq!(failed(&o), ["final_snapshot"]);
        let mut o = obs();
        o.builds["values"] = json!([
            {"key":"ci","state":"SUCCESSFUL"},{"key":"ci","state":"FAILED"}]);
        o.builds["size"] = json!(2);
        assert_eq!(failed(&o), ["builds"]);
        let mut o = obs();
        o.builds["size"] = json!(5);
        assert_eq!(failed(&o), ["builds"]);
        let mut o = obs();
        o.builds["start"] = json!(25);
        assert_eq!(failed(&o), ["builds"]);
    }

    #[test]
    fn allow_entries_must_map_to_the_deploy_config() {
        let deploy: crate::deploy::DeployConfig = toml::from_str(
            r#"
repos = ["DEMO/svc"]
[[environments]]
name = "test"
jql = "x"
"#,
        )
        .unwrap();
        assert!(cfg().validate_against(&deploy).is_ok());
        let mut c = cfg();
        c.allow[0].environment = "canli".into();
        assert!(c.validate_against(&deploy).is_err(), "free-text alias");
        let mut c = cfg();
        c.allow[0].repo = "other".into();
        assert!(c.validate_against(&deploy).is_err());
        assert!(cfg().validate_against(&Default::default()).is_err());
    }

    #[test]
    fn unnamed_builds_and_changed_identity_are_refused() {
        let mut o = obs();
        o.builds["values"] = json!([{"state":"SUCCESSFUL"}]);
        assert_eq!(failed(&o), ["builds"]);
        let mut o = obs();
        o.builds.as_object_mut().unwrap().remove("size");
        assert_eq!(failed(&o), ["builds"]);
        let mut o = obs();
        o.pr["version"] = json!(8);
        o.pr_final = o.pr.clone();
        o.pr_final["version"] = json!(9);
        assert_eq!(failed(&o), ["final_snapshot"]);
        let mut o = obs();
        o.pr_final = o.pr.clone();
        o.pr_final["fromRef"]["repository"]["slug"] = json!("fork");
        assert_eq!(failed(&o), ["final_snapshot"]);
        let mut o = obs();
        o.pr_final = json!({"_error":"x"});
        assert_eq!(failed(&o), ["final_snapshot"]);
    }

    #[test]
    fn exact_radar_reads_use_complete_forms() {
        let c = "0123456789abcdef0123456789abcdef01234567";
        let all = ReadRequest::BitbucketBuildsAll { commit: c };
        assert_eq!(all.args().unwrap(), ["bb", "builds", "--all", c]);
        let b = ReadRequest::BitbucketBranchExact {
            project: "DEMO",
            repo: "svc",
            branch: "epic/example",
        };
        assert!(
            b.args()
                .unwrap()
                .windows(2)
                .any(|w| w == ["--exact", "epic/example"])
        );
        let bad = ReadRequest::BitbucketBranchExact {
            project: "DEMO",
            repo: "svc",
            branch: "--all",
        };
        assert!(bad.args().is_err());
    }

    #[test]
    fn epic_ref_is_never_a_default_branch_and_rounds_compare_identity() {
        for bad in ["main", "master", "develop", "release/1.0"] {
            let mut c = cfg();
            c.allow[0].epic_ref = bad.into();
            assert!(c.validate().is_err(), "{bad}");
        }
        let mut o = obs();
        o.pr["fromRef"]["id"] = json!("refs/heads/other");
        assert!(failed(&o).contains(&"epic_ref"), "id must match displayId");
        let c = cfg();
        let r = req();
        let a = evaluate(&c, c.matching(&r).unwrap(), &r, &synced(&obs())).1;
        let mut o = obs();
        o.pr["version"] = json!(4);
        let b = evaluate(&c, c.matching(&r).unwrap(), &r, &synced(&o)).1;
        assert_ne!(a, b, "a version change between rounds is visible");
    }

    #[test]
    fn review_must_be_an_approval_of_the_exact_source_commit() {
        let mut o = obs();
        o.pr["reviewers"][0]["lastReviewedCommit"] = json!(TGT);
        assert_eq!(failed(&o), ["review"]);
        let mut o = obs();
        o.pr["author"] = json!({"user":{}});
        assert_eq!(failed(&o), ["review"]);
        let mut o = obs();
        o.pr["reviewers"][0]["user"]["slug"] = json!("dev"); // the author
        assert_eq!(failed(&o), ["review"]);
        let mut o = obs();
        o.pr["reviewers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"user":{"slug":"other"},"status":"NEEDS_WORK","lastReviewedCommit":SRC}));
        assert_eq!(failed(&o), ["review"]);
    }

    #[test]
    fn required_builds_and_min_approvals_are_enforced() {
        let mut c = cfg();
        c.required_builds = vec!["deploy-check".into()];
        let r = req();
        assert!(
            evaluate(&c, c.matching(&r).unwrap(), &r, &synced(&obs()))
                .0
                .iter()
                .any(|k| k.name == "builds" && !k.passed)
        );
        let mut c = cfg();
        c.min_approvals = Some(2);
        assert!(
            evaluate(&c, c.matching(&r).unwrap(), &r, &synced(&obs()))
                .0
                .iter()
                .any(|k| k.name == "review" && !k.passed)
        );
    }

    #[test]
    fn allow_list_is_exact_and_config_is_default_off() {
        let c = cfg();
        for edit in [
            |r: &mut EpicRequest| r.environment = "uat".into(),
            |r: &mut EpicRequest| r.repo = "other".into(),
            |r: &mut EpicRequest| r.deployment_key = "svc-b".into(),
            |r: &mut EpicRequest| r.epic_ref = "epic/example2".into(),
            |r: &mut EpicRequest| r.epic_ref = "epic/*".into(),
        ] {
            let mut r = req();
            edit(&mut r);
            assert!(c.matching(&r).is_none());
        }
        assert!(c.matching(&req()).is_some());
        assert!(!EpicPrConfig::default().enabled);
        assert!(
            toml::from_str::<EpicPrConfig>("enabled = true\nunknown = 1").is_err(),
            "unknown keys are rejected"
        );
        let on = EpicPrConfig {
            enabled: true,
            ..Default::default()
        };
        assert!(on.validate().is_err(), "enabled needs an allow entry");
        assert!(cfg().validate().is_ok());
    }
}
