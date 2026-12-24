//! MCP tools for the compare screen's git operations (stash, stash apply, conflicts).
//! They reuse the exact typed operations of `ted compare git`; writes need `confirmed`.
use crate::compare::CompareConfig;
use crate::compare::{
    api,
    git::{self, GitAction},
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

const SIDE: &str = "Compare side: 'left' or 'right' (a side read from a git ref is read-only).";

fn target_props() -> Value {
    json!({
        "service":{"type":"string"},
        "comparison":{"type":"string"},
        "side":{"type":"string","description":SIDE}
    })
}

pub fn tools() -> Vec<Value> {
    let with = |extra: Value| {
        let mut p = target_props();
        p.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        p
    };
    let ro = json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false});
    let rw = json!({"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false});
    vec![
        json!({"name":"ted_compare_git_state","description":"Branch, changes, stashes, conflicted files and in-progress operation of the repository behind one compare side.",
            "inputSchema":{"type":"object","properties":target_props(),"required":["service","comparison","side"],"additionalProperties":false},"annotations":ro}),
        json!({"name":"ted_compare_git_conflicts","description":"Conflict blocks (ours/theirs/base with context, secrets masked) of one or all conflicted files. Read-only.",
            "inputSchema":{"type":"object","properties":with(json!({"file":{"type":"string"}})),"required":["service","comparison","side"],"additionalProperties":false},"annotations":ro}),
        json!({"name":"ted_compare_git_preview","description":"Dry run of a stash / stash apply / stash drop / conflict resolution: shows what would change. Changes nothing. Pass `git` = {action: stash|stashapply|stashdrop|resolvefile|resolveblocks, ...fields} (e.g. {action:'stashapply',index:0,pop:false}, {action:'resolveblocks',file,choices:['ours','theirs','both','bothreversed']}).",
            "inputSchema":{"type":"object","properties":with(json!({"git":{"type":"object"}})),"required":["service","comparison","side","git"],"additionalProperties":false},"annotations":ro}),
        json!({"name":"ted_compare_git_apply","description":"Only after the user saw the preview and explicitly approved: run the same stash / stash apply / stash drop / conflict resolution. Never pushes, fetches, checks out or commits.",
            "inputSchema":{"type":"object","properties":with(json!({"git":{"type":"object"},"confirmed":{"type":"boolean"}})),"required":["service","comparison","side","git","confirmed"],"additionalProperties":false},"annotations":rw}),
    ]
}

pub fn handles(name: &str) -> bool {
    tools().iter().any(|t| t["name"] == name)
}

/// Only these actions are reachable from MCP.
fn parse_action(v: Value) -> Result<GitAction> {
    let action: GitAction = serde_json::from_value(v).context("Geçersiz git işlemi")?;
    match action {
        GitAction::Stash { .. }
        | GitAction::StashApply { .. }
        | GitAction::StashDrop { .. }
        | GitAction::ResolveFile { .. }
        | GitAction::ResolveBlocks { .. } => Ok(action),
        _ => bail!("Bu işlem MCP'den yapılamaz (yalnız stash ve conflict çözümü)"),
    }
}

fn take_str(args: &mut serde_json::Map<String, Value>, key: &str) -> Result<String> {
    match args.remove(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s),
        _ => bail!("{key} gerekli"),
    }
}

pub async fn call(name: &str, args: Value, cfg: &CompareConfig) -> Result<Value> {
    let Value::Object(mut a) = args else {
        bail!("arguments bir nesne olmalı");
    };
    let service = take_str(&mut a, "service")?;
    let comparison = take_str(&mut a, "comparison")?;
    let side = take_str(&mut a, "side")?;
    let file = api::side_path(cfg, &service, &comparison, &side)?;
    let root = git::repo_root(&file)?;
    match name {
        "ted_compare_git_state" => {
            if !a.is_empty() {
                bail!("Bilinmeyen argüman");
            }
            Ok(serde_json::to_value(git::state(&root).await?)?)
        }
        "ted_compare_git_conflicts" => {
            let only = a.remove("file");
            if !a.is_empty() {
                bail!("Bilinmeyen argüman");
            }
            let files = match only {
                Some(Value::String(f)) => vec![f],
                None => git::state(&root).await?.conflict_files,
                _ => bail!("file metin olmalı"),
            };
            let mut views = Vec::new();
            for f in files {
                let text = git::conflict_text(&root, &f).await?;
                views.push(api::conflict_view(cfg, &f, &text, 3)?);
            }
            Ok(serde_json::to_value(views)?)
        }
        "ted_compare_git_preview" | "ted_compare_git_apply" => {
            let apply = name == "ted_compare_git_apply";
            let confirmed = a.remove("confirmed");
            let action = parse_action(a.remove("git").context("git gerekli")?)?;
            if !a.is_empty() {
                bail!("Bilinmeyen argüman");
            }
            if !apply {
                if confirmed.is_some() {
                    bail!("Önizleme confirmed kabul etmez");
                }
                return git::preview(&root, &action).await;
            }
            if confirmed != Some(Value::Bool(true)) {
                bail!("Açık kullanıcı onayı gerekli: confirmed=true");
            }
            if api::side_is_ref(cfg, &service, &comparison, &side).unwrap_or(false) {
                bail!("Bu taraf bir git ref'inden okunuyor, salt okunur");
            }
            let message = git::run(&root, &action).await?;
            Ok(json!({"message":message,"state":git::state(&root).await?}))
        }
        _ => bail!("Bilinmeyen TED compare aracı"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_stash_and_resolve_actions_are_allowed() {
        assert!(parse_action(json!({"action":"stash","message":"x"})).is_ok());
        assert!(parse_action(json!({"action":"stashapply","index":0,"pop":false})).is_ok());
        assert!(parse_action(json!({"action":"resolvefile","file":"a","take":"ours"})).is_ok());
        assert!(parse_action(json!({"action":"fetch"})).is_err());
        assert!(parse_action(json!({"action":"checkout","branch":"b"})).is_err());
        assert!(parse_action(json!({"action":"commit","files":[],"message":"m"})).is_err());
    }
    #[tokio::test]
    async fn apply_needs_confirmation_and_known_target() {
        let cfg = CompareConfig::default();
        let args = json!({"service":"s","comparison":"c","side":"left","git":{"action":"stash"}});
        assert!(call("ted_compare_git_apply", args, &cfg).await.is_err());
        assert!(handles("ted_compare_git_apply") && !handles("ted_compare_push"));
    }
}
