//! PR and pod operations shared by the CLI (`ted pr ...`, `ted pods ...`) and the MCP
//! tools. The daemon screens use the same underlying functions of `prs` and `pods`.
use crate::{
    config::TedConfig,
    pr_gate,
    pr_publication::{self, Ledger, Preview, Revision},
    prs::{self, DraftStore, Drafts, FileDiff},
    radar_bridge::RadarBridge,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

/// Exact direct publication request. The caller must have displayed and
/// approved the matching preview; this assertion is not proof of a human.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishRequest {
    pub indexes: Vec<usize>,
    pub expected: String,
    pub confirmed: bool,
}

/// Read-only local/remote preview of the exact selected comments.
pub async fn preview_publication(
    bridge: &RadarBridge<'_>,
    state_dir: &Path,
    project: &str,
    repo: &str,
    id: u64,
    indexes: &[usize],
) -> Result<Preview> {
    let _claim = crate::approvals::Store::new(state_dir).claim_direct_drafts(project, repo, id)?;
    let store = DraftStore::new(state_dir);
    let drafts = store.load(project, repo, id)?;
    let ledger = Ledger::load(&store, project, repo, id)?;
    let (preview, _, _) =
        prepare_direct(bridge, project, repo, id, &drafts, indexes, &ledger).await?;
    Ok(preview)
}

/// Publishes only the exact preview and selected draft payload. No direct
/// bypass accepting indexes/confirmation alone.
pub async fn publish_drafts(
    bridge: &RadarBridge<'_>,
    state_dir: &Path,
    project: &str,
    repo: &str,
    id: u64,
    request: &PublishRequest,
) -> Result<Value> {
    ensure!(
        request.confirmed,
        "Açık kullanıcı onayı gerekli: confirmed=true"
    );
    ensure!(
        request.expected.len() == 64 && request.expected.bytes().all(|b| b.is_ascii_hexdigit()),
        "Exact publication preview token required"
    );
    let _claim = crate::approvals::Store::new(state_dir).claim_direct_drafts(project, repo, id)?;
    let store = DraftStore::new(state_dir);
    let drafts = store.load(project, repo, id)?;
    let ledger = Ledger::load(&store, project, repo, id)?;
    let (preview, revision, files) = prepare_direct(
        bridge,
        project,
        repo,
        id,
        &drafts,
        &request.indexes,
        &ledger,
    )
    .await?;
    ensure!(
        preview.expected == request.expected,
        "PR revision, selected comments or draft snapshot changed; obtain and review a new preview"
    );
    publish_locked(
        bridge,
        &store,
        project,
        repo,
        id,
        drafts,
        preview.indexes,
        &files,
        Some(&revision.head),
        Some(&revision),
        ledger,
        None,
        |_| Ok(()),
    )
    .await
}

async fn prepare_direct(
    bridge: &RadarBridge<'_>,
    project: &str,
    repo: &str,
    id: u64,
    drafts: &Drafts,
    indexes: &[usize],
    ledger: &Ledger,
) -> Result<(Preview, Revision, Vec<FileDiff>)> {
    let rev = pr_publication::revision(bridge, project, repo, id).await?;
    ensure!(
        drafts.head == rev.head,
        "PR draft head changed; review the new commit before publishing"
    );
    let files = prs::diff(bridge, project, repo, id).await?;
    ensure!(
        pr_publication::revision(bridge, project, repo, id).await? == rev,
        "PR revision changed during preview; retry"
    );
    let preview =
        pr_publication::prepare(project, repo, id, &rev, drafts, indexes, &files, ledger)?;
    Ok((preview, rev, files))
}

/// Progress records the attempted comment before the write, and confirmation
/// only after the corresponding published flag was atomically persisted.
/// A crash before that receipt remains uncertain; never retry an uncertain write.
pub enum PublishProgress<'a> {
    Before(&'a prs::Draft),
    /// The ledger's local attempt save failed before any remote post was
    /// invoked. Never emit this after dispatch or for a remote error.
    NotDispatched,
    Confirmed {
        remaining: usize,
    },
}

/// The one way drafts are posted. Holds the PR draft lock across selection and
/// publishing. `select` sees the locked drafts and decides what to post.
#[allow(clippy::too_many_arguments)]
pub async fn publish_drafts_checked(
    bridge: &RadarBridge<'_>,
    state_dir: &Path,
    project: &str,
    repo: &str,
    id: u64,
    expected_head: Option<&str>,
    approval_id: &str,
    select: impl FnOnce(&prs::Drafts) -> Result<Vec<usize>>,
    progress: impl FnMut(PublishProgress<'_>) -> Result<()>,
) -> Result<Value> {
    let store = DraftStore::new(state_dir);
    let _lock = store
        .try_lock(project, repo, id)?
        .ok_or_else(|| anyhow::anyhow!(prs::DRAFTS_BUSY))?;
    let drafts = store.load(project, repo, id)?;
    let indexes = select(&drafts)?;
    if indexes.is_empty() && expected_head.is_some() {
        // Exact sealed empty queue review has no outward side effect at all.
        return Ok(json!({"drafts":drafts,"errors":[]}));
    }
    let head = expected_head.context("Exact workflow approval head required")?;
    let ledger = Ledger::load(&store, project, repo, id)?;
    check_review_head(bridge, project, repo, id, head).await?;
    let files = prs::diff(bridge, project, repo, id).await?;
    publish_locked(
        bridge,
        &store,
        project,
        repo,
        id,
        drafts,
        indexes,
        &files,
        Some(head),
        None,
        ledger,
        Some(approval_id),
        progress,
    )
    .await
}

/// Shared direct/queue send implementation; caller holds the one draft
/// claim. Durable per-comment attempts deny replay on either surface.
#[allow(clippy::too_many_arguments)]
async fn publish_locked(
    bridge: &RadarBridge<'_>,
    store: &DraftStore,
    project: &str,
    repo: &str,
    id: u64,
    mut drafts: Drafts,
    indexes: Vec<usize>,
    files: &[FileDiff],
    expected_head: Option<&str>,
    expected_revision: Option<&Revision>,
    mut ledger: Ledger,
    approval_id: Option<&str>,
    mut progress: impl FnMut(PublishProgress<'_>) -> Result<()>,
) -> Result<Value> {
    let head = expected_head.context("Exact publication head required")?;
    // Fail the whole selection before posting if any selected comment was
    // previously attempted (including an uncertain queue/direct send).
    let mut keys = std::collections::BTreeSet::new();
    let published = pr_publication::published_keys(project, repo, id, head, &drafts, files)?;
    for &i in &indexes {
        let d = drafts.drafts.get(i).context("Invalid draft index")?;
        if d.published {
            continue;
        }
        let payload = prs::comment_payload(d, files);
        let identity = pr_publication::comment_identity(project, repo, id, head, d, &payload)?;
        for key in identity.keys() {
            ensure!(
                !published.contains(key),
                "An identical comment is already published"
            );
            ensure!(
                keys.insert(key.to_owned()),
                "Identical selected comments cannot be sent twice"
            );
        }
        // Validate all remote payloads before any write (queue and direct).
        crate::radar_bridge::WriteRequest::BitbucketComment {
            project,
            repo,
            pr: id,
            text: &payload.text,
            path: &payload.path,
            line: payload.line,
            line_type: &payload.line_type,
        }
        .validate()?;
        ledger.ensure_unattempted(&identity)?;
    }
    ledger.ensure_capacity(keys.len())?;
    let before = drafts.clone();
    let mut errors = Vec::new();
    for i in indexes {
        let draft = drafts.drafts.get(i).context("Invalid draft index")?;
        if draft.published {
            continue;
        }
        // Revalidate after diff and before every comment; Bitbucket's
        // comment endpoint lacks an atomic conditional head precondition.
        if let Some(rev) = expected_revision {
            ensure!(
                pr_publication::revision(bridge, project, repo, id).await? == *rev,
                "PR source or target changed; no further comments sent"
            );
        } else {
            check_review_head(bridge, project, repo, id, head).await?;
        }
        let identity = pr_publication::comment_identity(
            project,
            repo,
            id,
            head,
            draft,
            &prs::comment_payload(draft, files),
        )?;
        progress(PublishProgress::Before(draft))?;
        if let Err(err) = ledger.mark_attempt(&identity, approval_id) {
            // We know control never reached the remote post. Clear only
            // the current queue marker, not earlier confirmed receipts.
            // Do not delete/rewrite a possibly persisted ledger attempt.
            if let Err(clear) = progress(PublishProgress::NotDispatched) {
                return Err(err.context(format!(
                    "Comment not dispatched; local receipt save failed and queue marker could not be cleared ({clear:#}); reconcile before retry"
                )));
            }
            return Err(err.context(
                "Comment not dispatched; local publication receipt could not be saved. Any persisted attempt remains blocked; inspect before retry",
            ));
        }
        let found = prs::publish(bridge, project, repo, id, &mut drafts, &[i], files).await?;
        let failed = !found.is_empty();
        errors.extend(found);
        // Atomic published flag, then shared receipt, then #88 queue receipt.
        // A crash in any earlier window remains blocked by Attempted/Confirmed.
        store.save(project, repo, id, &drafts)?;
        if !failed && drafts.drafts[i].published {
            ledger.mark_confirmed(&identity)?;
            progress(PublishProgress::Confirmed {
                remaining: drafts.drafts.iter().filter(|d| !d.published).count(),
            })?;
        }
        if failed {
            errors.push("Comment may already have been sent; stopped remaining comments. Reconcile in Bitbucket, do not retry this draft.".into());
            break;
        }
    }
    store.save_published(project, repo, id, &before, &drafts)?;
    Ok(json!({"drafts":drafts,"errors":errors}))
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

/// Exact direct approve preview and explicit apply. Automatic and manual
/// share the cross-process gate claim and durable receipt ledger.
pub async fn approve_pr(
    bridge: &RadarBridge<'_>,
    config: &TedConfig,
    state_dir: &Path,
    project: &str,
    repo: &str,
    id: u64,
    request: &crate::pr_approval::ApproveRequest,
) -> Result<Value> {
    ensure!(
        request.confirmed,
        "Açık kullanıcı onayı gerekli: confirmed=true"
    );
    ensure!(
        request.expected.len() == 64 && request.expected.bytes().all(|b| b.is_ascii_hexdigit()),
        "Exact approval preview token required"
    );
    let _claim = crate::pr_approval::claim(state_dir)?;
    let identity =
        crate::pr_approval::Identity::fresh(bridge, project, repo, id, &config.prs.user_slug)
            .await?;
    let preview = crate::pr_approval::preview(bridge, identity, true).await?;
    ensure!(
        preview.expected == request.expected,
        "PR or actor/checks changed; review a new approval preview"
    );
    ensure!(
        preview.eligible,
        "Manuel onay gönderilmedi: {}",
        preview
            .message
            .as_deref()
            .unwrap_or("PR veya reviewer doğrulanamadı; yeni onay önizlemesini kontrol edin.")
    );
    if preview.already_approved {
        return Ok(
            json!({"approved":false,"observed":true,"revision_verified":preview.revision_verified,
            "message":"Already approved in Bitbucket; no TED write or provenance"}),
        );
    }
    let mut result =
        crate::pr_approval::apply_locked(bridge, &_claim, &preview.identity, true, None).await?;
    if result["dispatched"] == true {
        // Dispatch confirmed, not proof of target-conditional atomicity.
        // Missing remote source evidence is never labelled current manual approval.
        let recorded = pr_gate::Store::new(state_dir)
            .record_manual(&preview.identity, result["revision_verified"] == true);
        if let Err(err) = &recorded {
            eprintln!("Manual PR approval provenance could not be recorded: {err:#}");
        }
        result["provenance_recorded"] = json!(recorded.is_ok());
    }
    if result["dispatched"] == false && result["approved"] == true {
        result["observed"] = json!(true);
        result["approved"] = json!(false);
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
