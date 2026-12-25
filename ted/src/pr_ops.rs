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
    let store = DraftStore::new(state_dir);
    let mut drafts = store.load(project, repo, id)?;
    if let Some(bad) = indexes.iter().find(|i| **i >= drafts.drafts.len()) {
        bail!("Taslak {bad} yok (toplam {})", drafts.drafts.len());
    }
    let files = prs::diff(bridge, project, repo, id).await?;
    let before = drafts.clone();
    let errors = prs::publish(bridge, project, repo, id, &mut drafts, indexes, &files).await?;
    store.save_published(project, repo, id, &before, &drafts)?;
    Ok(json!({"drafts": drafts, "errors": errors}))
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
