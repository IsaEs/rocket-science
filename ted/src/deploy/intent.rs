//! Historical accepted deploy intent, not a deploy/test/health authority.
//! The expected SHA is captured only when the existing trigger succeeds,
//! never inferred from a later HEAD, deployed SHA, PR URL or legacy outcome.
use super::{DeployConfig, Item, split_repo};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedCommitBinding {
    schema_version: u8,
    env: String,
    key: String,
    service: String,
    repo: String,
    branch: String,
    expected_sha: String,
    observed_at: i64,
    accepted_at: i64,
}

/// Bad/future binding data must not invalidate the underlying legacy watcher
/// row. It only removes that optional expected-target projection.
pub(crate) fn deserialize_optional<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ExpectedCommitBinding>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|v| serde_json::from_value(v).ok()))
}

/// Inputs to the same validation from the current status view and the bounded
/// summary snapshot. Only the exact numbered attempt/outcome identity is read.
pub(crate) struct Observation<'a> {
    pub env: &'a str,
    pub key: &'a str,
    pub service: &'a str,
    pub repo: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub checked_at: Option<i64>,
    pub stale: bool,
    pub error: bool,
    pub head: Option<&'a str>,
    pub deployed: Option<&'a str>,
    pub attempt: Option<(&'a str, i64)>,
    pub last: Option<(&'a str, i64)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExpectedIntent {
    pub expected_sha: String,
    pub accepted_at: i64,
    pub revision: String,
}

fn sha(value: &str) -> bool {
    value.len() == 40
        && value.bytes().all(|b| b.is_ascii_hexdigit())
        && value.bytes().any(|b| b != b'0')
}
fn fresh(at: i64, now: i64, max_age: u32) -> bool {
    at > 0 && at <= now && now.saturating_sub(at) <= i64::from(max_age)
}
fn safe_name(value: &str, spaces: bool) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value.trim() == value
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') || (spaces && b == b' ')
        })
}
fn hash<T: Serialize>(value: T) -> Option<String> {
    Some(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).ok()?)
    ))
}

impl<'a> From<&'a Item> for Observation<'a> {
    fn from(item: &'a Item) -> Self {
        Self {
            env: &item.env,
            key: &item.key,
            service: &item.service,
            repo: item.repo.as_deref(),
            branch: item.branch.as_deref(),
            checked_at: item.checked_at,
            stale: item.stale,
            error: item.error.is_some(),
            head: item.head.as_deref(),
            deployed: item.deployed.as_deref(),
            attempt: item.attempt.as_ref().map(|a| (a.target.as_str(), a.at)),
            last: item.last.as_ref().map(|a| (a.target.as_str(), a.at)),
        }
    }
}

impl Observation<'_> {
    fn scope(&self, cfg: &DeployConfig) -> Option<(&str, &str, i64)> {
        let repo = self.repo?;
        let branch = self.branch?;
        let at = self.checked_at?;
        if self.stale
            || self.error
            || !safe_name(self.env, false)
            || self.key.len() > 80
            || !crate::radar_bridge::valid_issue_key(self.key)
            || self
                .key
                .split_once('-')
                .is_none_or(|(_, n)| n.starts_with('0'))
            || !safe_name(self.service, true)
            || at <= 0
            || cfg
                .environments
                .iter()
                .filter(|e| e.name == self.env)
                .count()
                != 1
            || repo.len() > 256
            || split_repo(repo).is_none()
            || cfg.repos.iter().filter(|r| r.as_str() == repo).count() != 1
            || !crate::work::valid_branch(branch)
            || cfg.branch_pattern.len() > 4096
            || !cfg.branch_pattern.contains("{key}")
            || !regex::Regex::new(
                &cfg.branch_pattern
                    .replace("{key}", &regex::escape(self.key)),
            )
            .ok()?
            .is_match(branch)
        {
            return None;
        }
        Some((repo, branch, at))
    }

    pub(crate) fn scope_revision(&self, cfg: &DeployConfig) -> Option<String> {
        let (repo, branch, at) = self.scope(cfg)?;
        // No raw repository/branch in the evidence summary; binds the card
        // to the same recorded observation without treating HEAD as expected.
        hash((
            "deploy-card-scope-v1",
            self.env,
            self.key,
            self.service,
            repo,
            branch,
            at,
            self.head,
            self.deployed,
            self.attempt,
            self.last,
        ))
    }
}

impl ExpectedCommitBinding {
    /// Called on success of the already-existing trigger, with its recorded
    /// exact target. Legacy/short/stale observations create no new binding.
    pub(super) fn accepted(
        cfg: &DeployConfig,
        item: &Item,
        target: &str,
        accepted_at: i64,
    ) -> Option<Self> {
        let row = Observation::from(item);
        let (repo, branch, observed_at) = row.scope(cfg)?;
        if row.head != Some(target)
            || !sha(target)
            || !fresh(
                observed_at,
                accepted_at,
                super::summary::DEFAULT_MAX_AGE_SECONDS,
            )
        {
            return None;
        }
        Some(Self {
            schema_version: 1,
            env: row.env.into(),
            key: row.key.into(),
            service: row.service.into(),
            repo: repo.into(),
            branch: branch.into(),
            expected_sha: target.to_ascii_lowercase(),
            observed_at,
            accepted_at,
        })
    }

    pub(crate) fn projection(
        &self,
        cfg: &DeployConfig,
        row: &Observation<'_>,
        now: i64,
        max_age: u32,
    ) -> Option<ExpectedIntent> {
        let (repo, branch, current_at) = row.scope(cfg)?;
        if self.schema_version != 1
            || self.env != row.env
            || self.key != row.key
            || self.service != row.service
            || self.repo != repo
            || self.branch != branch
            || !sha(&self.expected_sha)
            || self.expected_sha != self.expected_sha.to_ascii_lowercase()
            || !fresh(self.accepted_at, now, max_age)
            || !fresh(self.observed_at, self.accepted_at, max_age)
            || !fresh(current_at, now, max_age)
            || current_at < self.observed_at
        {
            return None;
        }
        let retained = if let Some((target, at)) = row.attempt {
            sha(target) && target.eq_ignore_ascii_case(&self.expected_sha) && at == self.accepted_at
        } else if let Some((target, at)) = row.last {
            sha(target)
                && target.eq_ignore_ascii_case(&self.expected_sha)
                && (self.accepted_at..=current_at).contains(&at)
        } else {
            false
        };
        if !retained {
            return None;
        }
        Some(ExpectedIntent {
            expected_sha: self.expected_sha.clone(),
            accepted_at: self.accepted_at,
            revision: hash(("deploy-intent-v1", self))?,
        })
    }

    /// Drop on any observed scope drift (including errors); do not allow the
    /// old branch binding to reappear if the task later maps back.
    pub(super) fn retained(&self, cfg: &DeployConfig, item: &Item, now: i64) -> bool {
        self.projection(
            cfg,
            &Observation::from(item),
            now,
            super::summary::DEFAULT_MAX_AGE_SECONDS,
        )
        .is_some()
    }
}

pub(crate) fn card_projection(
    cfg: &DeployConfig,
    item: &Item,
    now: i64,
) -> (Option<String>, Option<ExpectedIntent>) {
    let row = Observation::from(item);
    if !row
        .checked_at
        .is_some_and(|at| fresh(at, now, super::summary::DEFAULT_MAX_AGE_SECONDS))
    {
        return (None, None);
    }
    (
        row.scope_revision(cfg),
        item.expected_commit_binding
            .as_ref()
            .and_then(|b| b.projection(cfg, &row, now, super::summary::DEFAULT_MAX_AGE_SECONDS)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::{Attempt, Build, DeployEnvironment, Outcome};

    const NOW: i64 = 2_000_000_000;
    const TARGET: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const NEXT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    fn cfg() -> DeployConfig {
        DeployConfig {
            repos: vec!["DEMO/app".into()],
            environments: vec![DeployEnvironment {
                name: "dev".into(),
                label: "DEV".into(),
                jql: "fixture".into(),
                auto: false,
                transition_fields: Default::default(),
                jenkins_target: String::new(),
            }],
            ..Default::default()
        }
    }
    fn row() -> Item {
        Item {
            env: "dev".into(),
            key: "DEMO-1".into(),
            service: "App".into(),
            repo: Some("DEMO/app".into()),
            branch: Some("epic/DEMO-1_dev".into()),
            checked_at: Some(NOW - 10),
            head: Some(TARGET.into()),
            ..Default::default()
        }
    }
    fn attempt(target: &str, at: i64) -> Attempt {
        Attempt {
            target: target.into(),
            at,
            previous_version: None,
            previous_build: Build::Unknown,
            previous_build_url: None,
            saw_running: false,
            auto: false,
            unconfirmed: false,
            ..Attempt::default()
        }
    }
    #[test]
    fn accepted_target_remains_independent_of_new_head_and_deployed_result() {
        let c = cfg();
        let mut i = row();
        assert!(card_projection(&c, &i, NOW).1.is_none());
        // Merely recording a legacy attempt/last with exact SHA isn't binding.
        i.attempt = Some(attempt(TARGET, NOW));
        assert!(card_projection(&c, &i, NOW).1.is_none());
        i.expected_commit_binding = ExpectedCommitBinding::accepted(&c, &i, TARGET, NOW);
        let p = card_projection(&c, &i, NOW).1.unwrap();
        assert_eq!(p.expected_sha, TARGET);
        let first_scope = card_projection(&c, &i, NOW).0.unwrap();
        i.head = Some(NEXT.into());
        i.deployed = Some(NEXT.into());
        i.checked_at = Some(NOW + 5);
        i.attempt = None;
        i.last = Some(Outcome {
            target: TARGET.into(),
            at: NOW + 5,
            ok: false,
            auto: false,
            message: String::new(),
            retry: false,
        });
        let (scope, intent) = card_projection(&c, &i, NOW + 5);
        assert_ne!(scope.unwrap(), first_scope);
        let p2 = intent.unwrap();
        assert_eq!(p2.expected_sha, TARGET);
        assert_eq!(p2.revision, p.revision);
        assert!(
            i.expected_commit_binding
                .as_ref()
                .unwrap()
                .retained(&c, &i, NOW + 5)
        );
    }
    #[test]
    fn manual_card_scope_requires_fresh_observation() {
        let c = cfg();
        let mut i = row();
        let max_age = i64::from(super::super::summary::DEFAULT_MAX_AGE_SECONDS);
        for at in [None, Some(0), Some(NOW - max_age - 1), Some(NOW + 1)] {
            i.checked_at = at;
            assert!(card_projection(&c, &i, NOW).0.is_none());
            assert!(card_projection(&c, &i, NOW).1.is_none());
        }
        for at in [NOW - max_age, NOW] {
            i.checked_at = Some(at);
            assert!(card_projection(&c, &i, NOW).0.is_some());
            assert!(card_projection(&c, &i, NOW).1.is_none());
        }
    }
    #[test]
    fn target_scope_age_and_attempt_must_all_match() {
        let c = cfg();
        let mut i = row();
        i.expected_commit_binding = ExpectedCommitBinding::accepted(&c, &i, TARGET, NOW);
        i.attempt = Some(attempt(TARGET, NOW));
        assert!(card_projection(&c, &i, NOW).1.is_some());
        let changes: [fn(&mut Item); 8] = [
            |i: &mut Item| i.repo = Some("DEMO/wrong".into()),
            |i: &mut Item| i.branch = Some("epic/DEMO-1_other".into()),
            |i: &mut Item| i.service = "Other".into(),
            |i: &mut Item| i.stale = true,
            |i: &mut Item| i.error = Some("fixture failure".into()),
            |i: &mut Item| i.checked_at = Some(NOW + 100),
            |i: &mut Item| i.attempt = Some(attempt(NEXT, NOW)),
            |i: &mut Item| i.attempt = Some(attempt(TARGET, NOW - 1)),
        ];
        for change in changes {
            let mut changed = i.clone();
            change(&mut changed);
            assert!(card_projection(&c, &changed, NOW).1.is_none());
        }
        assert!(card_projection(&c, &i, NOW + 3601).1.is_none());
        assert!(ExpectedCommitBinding::accepted(&c, &i, NEXT, NOW).is_none());
        let mut stale = row();
        stale.checked_at = Some(NOW - 3601);
        assert!(ExpectedCommitBinding::accepted(&c, &stale, TARGET, NOW).is_none());
        let mut short = row();
        short.head = Some("aaaaaaa".into());
        assert!(ExpectedCommitBinding::accepted(&c, &short, "aaaaaaa", NOW).is_none());
        let mut duplicate_cfg = c.clone();
        duplicate_cfg.repos.push("DEMO/app".into());
        assert!(card_projection(&duplicate_cfg, &i, NOW).1.is_none());
        let mut malformed = serde_json::to_value(&i).unwrap();
        malformed["expected_commit_binding"] =
            serde_json::json!({"schema_version":99,"unexpected":true});
        let restored: Item = serde_json::from_value(malformed).unwrap();
        assert!(restored.expected_commit_binding.is_none());
        assert_eq!(restored.head, i.head);
    }
}
