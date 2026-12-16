//! Story check: what did a Jira story (and its sub-tasks) change, and are the
//! config keys it added or changed present in every environment?
//!
//! Commits come from Jira's development panel (radar `jira commits`). For each
//! compare service whose repository has commits, the story branch is looked up
//! in the local checkout of the code environment (no fetch), and its config file
//! is compared with the merge base and with each config environment.

use super::{CompareConfig, FileKind, RepoKind, Service, format::ConfigFile, format::Format};
use crate::radar_bridge::{RadarBridge, ReadRequest};
use anyhow::{Result, bail};
use futures_util::{StreamExt, stream};
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path, time::Duration};
use tokio::process::Command;

#[derive(Debug, Serialize, Clone)]
pub struct Commit {
    pub id: String,
    pub message: String,
    pub author: String,
    pub timestamp: String,
    pub url: String,
    pub issue: String,
}

#[derive(Debug, Serialize)]
pub struct RepoChange {
    pub repository: String,
    /// Compare service mapped to this repository, if any.
    pub service: Option<String>,
    pub commits: Vec<Commit>,
}

#[derive(Debug, Serialize)]
pub struct KeyRow {
    pub key: String,
    /// added / changed / removed (story vs. merge base)
    pub change: String,
    pub base: Option<String>,
    pub story: Option<String>,
    /// environment id -> value (None = missing)
    pub envs: BTreeMap<String, Option<String>>,
    pub missing: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ConfigCheck {
    pub service: String,
    pub code_env: String,
    pub branch: Option<String>,
    pub base: Option<String>,
    pub file: Option<String>,
    pub rows: Vec<KeyRow>,
    /// Config environments compared (in order).
    pub envs: Vec<String>,
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct StoryReport {
    pub issue: Value,
    pub repos: Vec<RepoChange>,
    pub configs: Vec<ConfigCheck>,
    pub warnings: Vec<String>,
}

async fn git(root: &Path, args: &[&str]) -> Result<String> {
    let run = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(15), run).await {
        Ok(Ok(out)) if out.status.success() => {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        }
        Ok(Ok(out)) => bail!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        Ok(Err(e)) => bail!("git çalıştırılamadı: {e}"),
        Err(_) => bail!("git zaman aşımı"),
    }
}

/// Newest branch (local first, then origin) whose name contains one of `keys`.
async fn story_branch(root: &Path, keys: &[String]) -> Result<Option<String>> {
    let refs = git(
        root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            "refs/heads",
            "refs/remotes/origin",
        ],
    )
    .await?;
    let keys: Vec<String> = keys.iter().map(|k| k.to_ascii_lowercase()).collect();
    let mut found: Vec<&str> = refs
        .lines()
        .filter(|r| *r != "origin/HEAD" && *r != "origin")
        .filter(|r| {
            let lower = r.to_ascii_lowercase();
            keys.iter().any(|k| {
                lower.match_indices(k.as_str()).any(|(i, _)| {
                    // Avoid PROJ-12 matching PROJ-123.
                    !lower[i + k.len()..].starts_with(|c: char| c.is_ascii_digit())
                })
            })
        })
        .collect();
    found.sort_by_key(|r| r.starts_with("origin/"));
    Ok(found.first().map(|s| s.to_string()))
}

async fn base_ref(root: &Path, configured: &str) -> Option<String> {
    let candidates: Vec<String> = if configured.is_empty() {
        vec![
            "origin/HEAD".into(),
            "origin/main".into(),
            "origin/master".into(),
        ]
    } else {
        vec![configured.into()]
    };
    for c in candidates {
        if git(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{c}^{{commit}}"),
            ],
        )
        .await
        .is_ok()
        {
            return Some(c);
        }
    }
    None
}

async fn show(root: &Path, reference: &str, rel: &str) -> Option<String> {
    git(root, &["show", &format!("{reference}:{rel}")])
        .await
        .ok()
}

/// Repository name for a service: `repository`, else `vars.repo`, else the id.
pub fn repository_of(service: &Service) -> String {
    if !service.repository.is_empty() {
        return service.repository.clone();
    }
    service
        .vars
        .get("repo")
        .cloned()
        .unwrap_or_else(|| service.id.clone())
}

pub async fn check(
    bridge: &RadarBridge<'_>,
    cfg: &CompareConfig,
    key: &str,
) -> Result<StoryReport> {
    let issue = crate::issues::detail(bridge, key).await?;
    let mut keys = vec![key.to_string()];
    keys.extend(
        issue["subtasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["key"].as_str().map(str::to_string)),
    );
    let mut warnings = Vec::new();
    let lookups = stream::iter(keys.iter().cloned().map(|k| async move {
        let r = bridge
            .read(ReadRequest::JiraCommits {
                key: &k,
                from: "",
                to: "",
            })
            .await;
        (k, r)
    }))
    .buffer_unordered(4)
    .collect::<Vec<_>>()
    .await;
    let mut by_repo: BTreeMap<String, Vec<Commit>> = BTreeMap::new();
    for (k, result) in lookups {
        match result {
            Ok(data) => {
                for c in data["commits"].as_array().into_iter().flatten() {
                    let s = |n: &str| c[n].as_str().unwrap_or_default().to_string();
                    let repository = Some(s("repository"))
                        .filter(|r| !r.is_empty())
                        .unwrap_or_else(|| "(repo adı yok)".into());
                    let list = by_repo.entry(repository).or_default();
                    if !list.iter().any(|x| x.id == s("id")) {
                        list.push(Commit {
                            id: s("id"),
                            message: s("message").lines().next().unwrap_or_default().into(),
                            author: s("author"),
                            timestamp: s("timestamp"),
                            url: s("url"),
                            issue: k.clone(),
                        });
                    }
                }
            }
            Err(e) => warnings.push(format!("{k} commit'leri okunamadı: {e:#}")),
        }
    }
    for list in by_repo.values_mut() {
        list.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    }
    let services: Vec<&Service> = cfg.services.iter().collect();
    let repos: Vec<RepoChange> = by_repo
        .into_iter()
        .map(|(repository, commits)| RepoChange {
            service: services
                .iter()
                .find(|s| repository_of(s).eq_ignore_ascii_case(&repository))
                .map(|s| s.id.clone()),
            repository,
            commits,
        })
        .collect();

    let secret = Regex::new(&cfg.secret_pattern)?;
    let code_env = cfg.environments.iter().find(|e| e.kind == RepoKind::Code);
    let config_envs: Vec<_> = cfg
        .environments
        .iter()
        .filter(|e| e.kind == RepoKind::Config)
        .collect();
    let mut configs = Vec::new();
    for repo in &repos {
        let Some(service) = repo.service.as_deref().and_then(|id| cfg.service(id)) else {
            continue;
        };
        let Some(code_env) = code_env else {
            warnings.push(
                "Ayarlarda kind = \"code\" ortam yok; story config kontrolü yapılamadı".into(),
            );
            break;
        };
        configs.push(config_check(cfg, service, code_env, &config_envs, &keys, &secret).await);
    }
    Ok(StoryReport {
        issue,
        repos,
        configs,
        warnings,
    })
}

async fn config_check(
    cfg: &CompareConfig,
    service: &Service,
    code_env: &super::Environment,
    config_envs: &[&super::Environment],
    keys: &[String],
    secret: &Regex,
) -> ConfigCheck {
    let mut out = ConfigCheck {
        service: service.id.clone(),
        code_env: code_env.id.clone(),
        branch: None,
        base: None,
        file: None,
        rows: Vec::new(),
        envs: config_envs.iter().map(|e| e.id.clone()).collect(),
        note: None,
    };
    let Some(path) = cfg.resolve(service, code_env, FileKind::Application) else {
        out.note = Some("Kod ortamı için dosya yolu yok".into());
        return out;
    };
    let Ok(root) = super::git::repo_root(&path) else {
        out.note = Some(format!("{} bir git deposunda değil", path.display()));
        return out;
    };
    let rel = path
        .strip_prefix(&root)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    out.file = Some(rel.clone());
    let branch = match story_branch(&root, keys).await {
        Ok(Some(b)) => b,
        Ok(None) => {
            out.note = Some("Story anahtarını içeren branch yerelde bulunamadı; Karşılaştır'da Fetch yapıp tekrar deneyin".into());
            return out;
        }
        Err(e) => {
            out.note = Some(format!("{e:#}"));
            return out;
        }
    };
    out.branch = Some(branch.clone());
    let Some(base) = base_ref(&root, &cfg.story_base).await else {
        out.note = Some("Base branch bulunamadı (compare.story_base)".into());
        return out;
    };
    let merge_base = git(&root, &["merge-base", &base, &branch])
        .await
        .map(|s| s.trim().to_string());
    out.base = Some(base.clone());
    let Ok(merge_base) = merge_base else {
        out.note = Some(format!("{base} ile {branch} ortak commit'i yok"));
        return out;
    };
    let format = Format::of(Path::new(&rel));
    let parse = |t: Option<String>| t.map(|t| ConfigFile::parse(format, &t));
    let (Some(story), base_file) = (
        parse(show(&root, &branch, &rel).await),
        parse(show(&root, &merge_base, &rel).await),
    ) else {
        out.note = Some(format!("{rel} story branch'inde yok"));
        return out;
    };
    let mask = |key: &str, v: &str| {
        if cfg.mask_secrets && secret.is_match(key) && !super::is_placeholder(v) {
            super::MASK.to_string()
        } else {
            v.to_string()
        }
    };
    let env_files: Vec<(String, Option<ConfigFile>)> = config_envs
        .iter()
        .map(|e| {
            let file = cfg
                .resolve(service, e, FileKind::Application)
                .and_then(|p| {
                    std::fs::read_to_string(&p)
                        .ok()
                        .map(|t| ConfigFile::parse(Format::of(&p), &t))
                });
            (e.id.clone(), file)
        })
        .collect();
    let mut seen = Vec::new();
    for leaf in &story.leaves {
        let before = base_file.as_ref().and_then(|b| b.leaf(&leaf.display));
        let change = match before {
            None => "added",
            Some(b) if b.value != leaf.value => "changed",
            _ => continue,
        };
        seen.push(leaf.display.clone());
        let envs: BTreeMap<String, Option<String>> = env_files
            .iter()
            .map(|(id, f)| {
                (
                    id.clone(),
                    f.as_ref()
                        .and_then(|f| f.leaf(&leaf.display))
                        .map(|l| mask(&leaf.display, &l.value)),
                )
            })
            .collect();
        out.rows.push(KeyRow {
            key: leaf.display.clone(),
            change: change.into(),
            base: before.map(|b| mask(&leaf.display, &b.value)),
            story: Some(mask(&leaf.display, &leaf.value)),
            missing: envs
                .iter()
                .filter(|(_, v)| v.is_none())
                .map(|(k, _)| k.clone())
                .collect(),
            envs,
        });
    }
    if let Some(b) = &base_file {
        for leaf in b.leaves.iter().filter(|l| story.leaf(&l.display).is_none()) {
            let envs: BTreeMap<String, Option<String>> = env_files
                .iter()
                .map(|(id, f)| {
                    (
                        id.clone(),
                        f.as_ref()
                            .and_then(|f| f.leaf(&leaf.display))
                            .map(|l| mask(&leaf.display, &l.value)),
                    )
                })
                .collect();
            out.rows.push(KeyRow {
                key: leaf.display.clone(),
                change: "removed".into(),
                base: Some(mask(&leaf.display, &leaf.value)),
                story: None,
                // A removed key is "missing" where it is still present.
                missing: envs
                    .iter()
                    .filter(|(_, v)| v.is_some())
                    .map(|(k, _)| k.clone())
                    .collect(),
                envs,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn finds_story_branch_without_prefix_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(root)
                    .args(["-c", "user.email=t@e", "-c", "user.name=t"])
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("f"), "x").unwrap();
        run(&["add", "."]);
        run(&["commit", "-qm", "i"]);
        run(&["branch", "feature/PROJ-123-other"]);
        run(&["branch", "feature/proj-12-coupon"]);
        let found = story_branch(root, &["PROJ-12".into()]).await.unwrap();
        assert_eq!(found.as_deref(), Some("feature/proj-12-coupon"));
        assert_eq!(story_branch(root, &["PROJ-9".into()]).await.unwrap(), None);
    }
}
