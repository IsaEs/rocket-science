//! MCP tools for pull requests and pods, the same typed operations as `ted pr ...` and
//! `ted pods ...`. Reading is free; publishing comments and approving are outward writes
//! and need `confirmed=true` (the agent must have the user's explicit go-ahead). Merging
//! and review-state changes other than the user's own approval do not exist here.
use crate::{config::TedConfig, pods, pr_ops, prs::DraftStore, radar_bridge::RadarBridge};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

fn pr_props() -> Value {
    json!({"project":{"type":"string"},"repo":{"type":"string"},"pr":{"type":"integer","minimum":1}})
}
fn pr_schema(extra: Value, required: &[&str]) -> Value {
    let mut props = pr_props();
    props
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let mut req = vec!["project", "repo", "pr"];
    req.extend_from_slice(required);
    json!({"type":"object","properties":props,"required":req,"additionalProperties":false})
}
fn pod_schema(extra: Value, required: &[&str]) -> Value {
    let mut props = json!({"namespace":{"type":"string","description":"Empty: the radar default"},"tail":{"type":"integer","minimum":1,"maximum":2000}});
    props
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    json!({"type":"object","properties":props,"required":required,"additionalProperties":false})
}

pub fn tools() -> Vec<Value> {
    let ro = json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true});
    let local = json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false});
    let write = json!({"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true});
    vec![
        json!({"name":"ted_pr_list","description":"Pull requests you review, own or take part in, with approval/check state. Read-only.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":ro}),
        json!({"name":"ted_pr_detail","description":"One pull request: head, description, comments, builds. Read-only.",
            "inputSchema":pr_schema(json!({}),&[]),"annotations":ro}),
        json!({"name":"ted_pr_diff","description":"Changed files and hunks of one pull request. Read-only.",
            "inputSchema":pr_schema(json!({}),&[]),"annotations":ro}),
        json!({"name":"ted_pr_drafts","description":"Local review comment drafts stored for one PR (from a review run). Reads local files only.",
            "inputSchema":pr_schema(json!({}),&[]),"annotations":local}),
        json!({"name":"ted_pr_publish_preview","description":"Read-only exact selected comment bodies/anchors, PR source/target commits and publication token; show to the user before asking for confirmation.",
            "inputSchema":pr_schema(json!({"indexes":{"type":"array","items":{"type":"integer","minimum":0},"minItems":1,"maxItems":100}}),&["indexes"]),"annotations":ro}),
        json!({"name":"ted_pr_publish","description":"Only after showing the exact publish preview and obtaining user's explicit approval: post those exact comments. Requires preview expected token and selected indexes. Never retry uncertain sends.",
            "inputSchema":pr_schema(json!({"indexes":{"type":"array","items":{"type":"integer","minimum":0},"minItems":1,"maxItems":100},"expected":{"type":"string","minLength":64,"maxLength":64},"confirmed":{"type":"boolean"}}),&["indexes","expected","confirmed"]),"annotations":write}),
        json!({"name":"ted_pr_approve_preview","description":"Read-only exact PR source/target and authenticated reviewer approval preview. Present the details to the user.","inputSchema":pr_schema(json!({}),&[]),"annotations":ro}),
        json!({"name":"ted_pr_approve","description":"Only after the user approves exact actor and revisions shown by preview. Requires expected and confirmed. Never merges or retries uncertainty.",
            "inputSchema":pr_schema(json!({"expected":{"type":"string","minLength":64,"maxLength":64},"confirmed":{"type":"boolean"}}),&["expected","confirmed"]),"annotations":write}),
        json!({"name":"ted_epic_pr_check","description":"Read-only technical advisory for a PR into an allow-listed epic branch ([epic_pr], off by default). Re-reads PR, builds, reviews and merge status twice. Deployment mapping is unknown: allowed is always false even when technical_checks_passed is true. Never approves, pushes, merges or deploys.",
            "inputSchema":{"type":"object","properties":{"environment":{"type":"string"},"project":{"type":"string"},"repo":{"type":"string"},"deployment_key":{"type":"string"},"epic_ref":{"type":"string"},"pr":{"type":"integer","minimum":1}},"required":["environment","project","repo","deployment_key","epic_ref","pr"],"additionalProperties":false},"annotations":ro}),
        json!({"name":"ted_epic_integration_check","description":"Read-only evidence before a live-based feature meets an epic: exact source push, fresh epic commit, exact PR, conflict check in a scratch repository (no checkout config, driver or hook runs; nothing fetched) re-read freshness check and the exact Jira link (sub-task of the story, PR in its development panel; a key in the title or branch is only a hint) and an integration proposal that stays blocked. Needs an exact [[epic_integration.allow]] entry; repo must be a Git top-level inside the configured worktree roots and its origin exactly the configured origin_url. merge_permitted and integration_eligible are always false.",
            "inputSchema":{"type":"object","properties":{"repo":{"type":"string"},"environment":{"type":"string"},"project":{"type":"string"},"repo_slug":{"type":"string"},"pr":{"type":"integer","minimum":1},"feature_ref":{"type":"string"},"feature_sha":{"type":"string"},"epic_ref":{"type":"string"},"expected_epic_sha":{"type":"string"},"jira_subtask":{"type":"string"},"jira_story":{"type":"string"}},"required":["repo","environment","project","repo_slug","pr","feature_ref","feature_sha","epic_ref"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true}}),
        json!({"name":"ted_pods_list","description":"Pods of a namespace with phase and restart counts. Read-only.",
            "inputSchema":pod_schema(json!({}),&[]),"annotations":ro}),
        json!({"name":"ted_pods_logs","description":"Last lines of one pod's log. Read-only.",
            "inputSchema":pod_schema(json!({"pod":{"type":"string"},"container":{"type":"string","description":"Container name for multi-container pods (empty: cluster default)"}}),&["pod"]),"annotations":ro}),
        json!({"name":"ted_pods_exceptions","description":"Exception groups of pods whose names start with the given services (max 10). Read-only.",
            "inputSchema":pod_schema(json!({"services":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":10}}),&["services"]),"annotations":ro}),
    ]
}

pub fn handles(name: &str) -> bool {
    tools().iter().any(|t| t["name"] == name)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    project: String,
    repo: String,
    pr: u64,
    #[serde(default)]
    indexes: Vec<usize>,
    #[serde(default)]
    confirmed: bool,
    #[serde(default)]
    expected: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PodArgs {
    #[serde(default)]
    namespace: String,
    #[serde(default = "default_tail")]
    tail: u32,
    #[serde(default)]
    pod: String,
    #[serde(default)]
    container: String,
    #[serde(default)]
    services: Vec<String>,
}
fn default_tail() -> u32 {
    300
}

pub async fn call(
    name: &str,
    args: Value,
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
) -> Result<Value> {
    let bridge = RadarBridge::new(&config.radar, cwd);
    if name.starts_with("ted_pods_") {
        let a: PodArgs = serde_json::from_value(args)?;
        if name != "ted_pods_logs" && !a.container.is_empty() {
            bail!("Container is only accepted by ted_pods_logs");
        }
        return match name {
            "ted_pods_list" => pods::list(&bridge, &a.namespace).await,
            "ted_pods_logs" => {
                pods::logs(&bridge, &a.pod, &a.namespace, a.tail, &a.container).await
            }
            "ted_pods_exceptions" => {
                pods::exceptions(&bridge, &a.services, &a.namespace, a.tail).await
            }
            _ => bail!("Bilinmeyen TED pod aracı"),
        };
    }
    if name == "ted_epic_pr_check" {
        return crate::epic_pr::check_value(&bridge, &config.epic_pr, args).await;
    }
    if name == "ted_epic_integration_check" {
        // Only repositories under the configured worktree roots; the CLI is not so limited.
        let repo = args["repo"].as_str().context("repo is required")?;
        let repo = std::fs::canonicalize(repo).context("repo cannot be resolved")?;
        let roots = crate::project_workspace::configured_roots(&config.agent.session_root);
        if !roots
            .iter()
            .filter_map(|r| std::fs::canonicalize(r).ok())
            .any(|r| repo.starts_with(r))
        {
            bail!("repo is not inside the configured worktree roots");
        }
        let mut args = args;
        args["repo"] = json!(repo);
        return crate::epic_integration::check_value(&bridge, &config.epic_integration, args).await;
    }
    if name == "ted_pr_list" {
        if args.as_object().is_none_or(|a| !a.is_empty()) {
            bail!("Bu araç argüman kabul etmez");
        }
        return pr_ops::list(&bridge, config, state_dir).await;
    }
    if !matches!(name, "ted_pr_publish" | "ted_pr_approve") && args.get("expected").is_some() {
        bail!("This tool does not accept expected");
    }
    if matches!(name, "ted_pr_publish_preview" | "ted_pr_approve_preview")
        && args.get("confirmed").is_some()
    {
        bail!("Preview accepts only target and indexes");
    }
    let has_indexes = args.get("indexes").is_some();
    let t: Target = serde_json::from_value(args)?;
    let (p, r, id) = (t.project.as_str(), t.repo.as_str(), t.pr);
    let writes = matches!(name, "ted_pr_publish" | "ted_pr_approve");
    if writes && !t.confirmed {
        bail!("Açık kullanıcı onayı gerekli: confirmed=true");
    }
    if name == "ted_pr_publish_preview" {
        if t.confirmed || t.expected.is_some() {
            bail!("Preview accepts only target and indexes");
        }
        return Ok(serde_json::to_value(
            pr_ops::preview_publication(&bridge, state_dir, p, r, id, &t.indexes).await?,
        )?);
    }
    if !writes && (t.confirmed || !t.indexes.is_empty() || t.expected.is_some()) {
        bail!("Bu araç confirmed/indexes/expected kabul etmez");
    }
    if matches!(name, "ted_pr_approve" | "ted_pr_approve_preview") && has_indexes {
        bail!("This tool does not accept indexes");
    }
    match name {
        "ted_pr_detail" => pr_ops::detail(&bridge, config, state_dir, p, r, id).await,
        "ted_pr_diff" => Ok(serde_json::to_value(
            crate::prs::diff(&bridge, p, r, id).await?,
        )?),
        "ted_pr_drafts" => Ok(serde_json::to_value(
            DraftStore::new(state_dir).load(p, r, id)?,
        )?),
        "ted_pr_publish" => {
            pr_ops::publish_drafts(
                &bridge,
                state_dir,
                p,
                r,
                id,
                &pr_ops::PublishRequest {
                    indexes: t.indexes,
                    expected: t.expected.ok_or_else(|| {
                        anyhow::anyhow!("Exact publication preview token required")
                    })?,
                    confirmed: t.confirmed,
                },
            )
            .await
        }
        "ted_pr_approve_preview" => Ok(serde_json::to_value(
            crate::pr_approval::manual_preview(&bridge, state_dir, p, r, id, &config.prs.user_slug)
                .await?,
        )?),
        "ted_pr_approve" => {
            pr_ops::approve_pr(
                &bridge,
                config,
                state_dir,
                p,
                r,
                id,
                &crate::pr_approval::ApproveRequest {
                    expected: t
                        .expected
                        .ok_or_else(|| anyhow::anyhow!("Exact approval preview token required"))?,
                    confirmed: t.confirmed,
                },
            )
            .await
        }
        _ => bail!("Bilinmeyen TED PR aracı"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tool_set_is_fixed_and_cannot_merge() {
        let names: Vec<String> = tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        for expected in [
            "ted_pr_approve",
            "ted_pr_publish",
            "ted_epic_pr_check",
            "ted_epic_integration_check",
            "ted_pods_logs",
        ] {
            assert!(names.iter().any(|n| n == expected), "{expected}");
        }
        assert!(names.iter().all(|n| !n.contains("merge")));
        for t in tools() {
            assert_eq!(t["inputSchema"]["additionalProperties"], false);
        }
        assert!(handles("ted_pr_approve") && !handles("ted_pr_merge"));
    }
    #[tokio::test]
    async fn writes_need_confirmation_and_unknown_fields_fail() {
        let cfg = TedConfig::parse("version = 1\n[radar]\nexecutable = \"radar\"\n[workflows]\ndirectory = \"workflows\"\n").unwrap();
        let tmp = tempfile::tempdir().unwrap();
        for tool in ["ted_pr_publish", "ted_pr_approve"] {
            let args = json!({"project":"P","repo":"r","pr":1,"indexes":[0]});
            let err = call(tool, args, &cfg, tmp.path(), tmp.path())
                .await
                .unwrap_err();
            assert!(format!("{err:#}").contains("onay"), "{tool}: {err:#}");
        }
        let args = json!({"project":"P","repo":"r","pr":1,"x":1});
        assert!(
            call("ted_pr_detail", args, &cfg, tmp.path(), tmp.path())
                .await
                .is_err()
        );
        let args = json!({"project":"P","repo":"r","pr":1,"confirmed":true});
        assert!(
            call("ted_pr_diff", args, &cfg, tmp.path(), tmp.path())
                .await
                .is_err()
        );
    }
}
