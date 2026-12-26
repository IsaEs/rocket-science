//! PR and pod operations shared by the CLI (`ted pr ...`, `ted pods ...`) and the MCP
//! tools. The daemon screens use the same underlying functions of `prs` and `pods`.
use crate::{
    config::TedConfig,
    pr_gate,
    prs::{self, DraftStore},
    radar_bridge::RadarBridge,
};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::path::Path;

/// Publishes stored drafts (by index) as Bitbucket comments. Outward write: callers
/// must have the user's explicit approval before calling.
pub async fn publish_drafts(
    bridge: &RadarBridge<'_>,
    state_dir: &Path,
    project: &str,
    repo: &str,
    id: u64,
    indexes: &[usize],
) -> Result<Value> {
    if indexes.is_empty() {
        bail!("En az bir taslak numarası gerekli");
    }
    publish_drafts_checked(
        bridge,
        state_dir,
        project,
        repo,
        id,
        None,
        |drafts| {
            if let Some(bad) = indexes.iter().find(|i| **i >= drafts.drafts.len()) {
                bail!("Taslak {bad} yok (toplam {})", drafts.drafts.len());
            }
            Ok(indexes.to_vec())
        },
        |_| Ok(()),
    )
    .await
}

/// The one way drafts are posted. It holds the PR's draft lock for the whole publish, so
/// the PR screen, the CLI, MCP and an approval never post the same draft twice. `select`
/// sees the drafts as they are under the lock and returns what to post (or refuses);
/// `before_post` runs before each post. Each posted draft is saved as published right
/// after its own post, so a crash part-way never posts again what already went out.
#[allow(clippy::too_many_arguments)]
pub async fn publish_drafts_checked(
    bridge: &RadarBridge<'_>,
    state_dir: &Path,
    project: &str,
    repo: &str,
    id: u64,
    expected_head: Option<&str>,
    select: impl FnOnce(&prs::Drafts) -> Result<Vec<usize>>,
    mut before_post: impl FnMut(&prs::Draft) -> Result<()>,
) -> Result<Value> {
    let store = DraftStore::new(state_dir);
    let _lock = store
        .try_lock(project, repo, id)?
        .ok_or_else(|| anyhow::anyhow!(prs::DRAFTS_BUSY))?;
    let mut drafts = store.load(project, repo, id)?;
    let indexes = select(&drafts)?;
    if indexes.is_empty() && expected_head.is_some() {
        // Exact sealed empty queue review has no outward side effect at all.
        return Ok(json!({"drafts":drafts,"errors":[]}));
    }
    if let Some(head) = expected_head {
        check_review_head(bridge, project, repo, id, head).await?;
    }
    let files = prs::diff(bridge, project, repo, id).await?;
    let before = drafts.clone();
    let mut errors = Vec::new();
    for i in indexes {
        let Some(draft) = drafts.drafts.get(i) else {
            continue;
        };
        if draft.published {
            continue;
        }
        // Queue sends revalidate the exact head after diff and before every
        // comment. Bitbucket has no conditional head precondition on this
        // comment endpoint, so this narrows but cannot eliminate remote races.
        if let Some(head) = expected_head {
            check_review_head(bridge, project, repo, id, head).await?;
        }
        before_post(draft)?;
        let found = prs::publish(bridge, project, repo, id, &mut drafts, &[i], &files).await?;
        let failed = !found.is_empty();
        errors.extend(found);
        store.save(project, repo, id, &drafts)?;
        // An approval queue write failure may mean "sent, response lost".
        // Stop rather than continue with additional comments. The direct PR
        // publish surface retains its existing behavior.
        if failed && expected_head.is_some() {
            break;
        }
    }
    store.save_published(project, repo, id, &before, &drafts)?;
    Ok(json!({"drafts": drafts, "errors": errors}))
}

async fn check_review_head(
    bridge: &RadarBridge<'_>,
    project: &str,
    repo: &str,
    id: u64,
    head: &str,
) -> Result<()> {
    use anyhow::Context;
    let pr = bridge
        .read(crate::radar_bridge::ReadRequest::BitbucketPr {
            project,
            repo,
            pr: id,
        })
        .await
        .context("Cannot read the PR to check its latest commit")?;
    let live = pr["pull_request"]["fromRef"]["latestCommit"]
        .as_str()
        .unwrap_or_default();
    if live != head {
        bail!(
            "The PR has a new commit ({}); these drafts were written for {}. No further comments were sent. Reject this card and review the new commit.",
            live.get(..8).unwrap_or(live),
            head.get(..8).unwrap_or(head)
        );
    }
    Ok(())
}

/// Approves the PR as the configured user and records the manual provenance like the screen.
pub async fn approve_pr(
    bridge: &RadarBridge<'_>,
    config: &TedConfig,
    state_dir: &Path,
    project: &str,
    repo: &str,
    id: u64,
) -> Result<Value> {
    let result = prs::approve(bridge, &config.prs, project, repo, id).await?;
    if let Err(err) =
        pr_gate::Store::new(state_dir).record_manual(project, repo, id, &config.prs.user_slug)
    {
        eprintln!("Manual PR approval provenance could not be recorded: {err:#}");
    }
    Ok(result)
}

/// Detail with the approval provenance label, as the screen shows it.
pub async fn detail(
    bridge: &RadarBridge<'_>,
    config: &TedConfig,
    state_dir: &Path,
    project: &str,
    repo: &str,
    id: u64,
) -> Result<Value> {
    let mut d = prs::detail(bridge, &config.prs, project, repo, id).await?;
    prs::annotate_approval(
        &mut d.item,
        &pr_gate::Store::new(state_dir).load(),
        &config.prs.user_slug,
    );
    Ok(serde_json::to_value(d)?)
}

/// PR list with provenance labels.
pub async fn list(bridge: &RadarBridge<'_>, config: &TedConfig, state_dir: &Path) -> Result<Value> {
    let mut items = prs::list(bridge, &config.prs).await?;
    let gate = pr_gate::Store::new(state_dir).load();
    for item in &mut items {
        prs::annotate_approval(item, &gate, &config.prs.user_slug);
    }
    Ok(serde_json::to_value(items)?)
}

pub fn parse_services(csv: &str) -> Vec<String> {
    csv.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}
