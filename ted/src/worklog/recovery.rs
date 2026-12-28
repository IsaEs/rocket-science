//! Evidence-only worklog recovery, separated from preparation and send.
//! All local changes are revision-bound and use the original durable day claim.
use super::*;

// The native MessageBox is not a scrollable editor. Never abbreviate the
// reviewed effect. Keep the dialog conservatively bounded and reject text
// that cannot be displayed faithfully (including bidi/zero-width controls).
const MAX_APPROVAL_UTF16: usize = 1800;
const MAX_APPROVAL_LINES: usize = 30;
fn showable(text: &str) -> bool {
    !text.chars().any(|c| {
        (c.is_control() && c != '\n')
            || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    })
        && text.encode_utf16().count() <= MAX_APPROVAL_UTF16
        && text.lines().map(|l| l.encode_utf16().count().div_ceil(64).max(1)).sum::<usize>() <= MAX_APPROVAL_LINES
}

/// Only accounting/worklog fields belong in the approval effect. A stored
/// malformed identity or credential-bearing attribute must not be disclosed.
/// Reject the whole effect instead of approving a hidden replacement value.
fn review_payload_safe(payload: &Payload) -> Result<()> {
    let site = tauri::Url::parse(&payload.context.site)
        .map_err(|_| anyhow::anyhow!("Unsafe worklog approval identity"))?;
    ensure!(
        matches!(site.scheme(), "http" | "https")
            && site.username().is_empty()
            && site.password().is_none()
            && site.query().is_none()
            && site.fragment().is_none(),
        "Unsafe worklog approval identity"
    );
    let credential_key = |key: &str| {
        let normalized: String = key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        [
            "password",
            "passwd",
            "credential",
            "authorization",
            "bearer",
            "apikey",
            "accesstoken",
            "refreshtoken",
            "secret",
        ]
        .iter()
        .any(|name| normalized.contains(name))
    };
    ensure!(
        !payload
            .attributes
            .iter()
            .any(|(key, _)| credential_key(key)),
        "Worklog credential-like attribute cannot be displayed or approved"
    );
    Ok(())
}

// Local legacy receipts may carry arbitrary remote diagnostics in free-form
// fields (especially Uncertain). Never serialize a whole Receipt into a new
// read surface. Only publish known enum labels; bind the raw values via the
// draft revision and diagnostics digest, and preserve them in local history.
fn visible_backend(value: &str) -> &'static str {
    match value {
        "jira" => "jira",
        "tempo" => "tempo",
        _ => "unknown_legacy",
    }
}
fn visible_outcome(value: &str) -> &'static str {
    match value {
        "attempted" => "attempted",
        "confirmed" => "confirmed",
        "observed" => "observed",
        "not_dispatched" => "not_dispatched",
        "rate_limited" => "rate_limited",
        "blocked" => "blocked",
        _ => "unknown_legacy",
    }
}
fn visible_blocked_reason(value: &str) -> &'static str {
    match value {
        "ambiguous_search" => "ambiguous_search",
        "existing_marker_conflict" => "existing_marker_conflict",
        _ => "unknown_legacy",
    }
}
fn visible_receipt_id(receipt: &Receipt) -> Option<&str> {
    receipt.id.as_deref().filter(|id| canonical_positive_id(id))
}

/// Reviewed full effect from a single stored draft. No client-provided
/// summary is ever trusted by the native approval or the apply route.
struct LocalApproval {
    binding: [u8; 32],
    review: String,
}

fn local_approval(
    store: &Store,
    draft: &Draft,
    issue: &str,
    expected: &str,
    effect: LocalEffect<'_>,
) -> Result<LocalApproval> {
    let entry = draft
        .entries
        .iter()
        .find(|e| e.key == issue)
        .context("Missing worklog entry")?;
    let receipt = entry
        .receipt
        .as_ref()
        .context("No immutable attempted receipt")?;
    let path = store.path(&draft.date)?;
    let canonical = path
        .canonicalize()
        .context("Worklog approval target cannot be resolved")?;
    let original = path.to_str().context("Worklog path cannot be displayed")?;
    let canonical = canonical
        .to_str()
        .context("Worklog canonical path cannot be displayed")?;
    let dir = open_tree(&store.dir, false)?;
    let (dev, ino) = identity(&dir.dir_metadata()?);
    let revision = draft.revision()?;
    review_payload_safe(&receipt.payload)?;
    ensure!(
        receipt.reconciled_from.is_none() && receipt.token == digest(&receipt.payload)?,
        "Invalid attempted receipt for approval"
    );
    // The business payload remains complete; arbitrary diagnostic classifications
    // are projected and their original values bound below.
    let receipt_json = serde_json::to_string(&serde_json::json!({
        "payload": &receipt.payload,
        "token": &receipt.token,
        "outcome": visible_outcome(&receipt.outcome),
        "id": visible_receipt_id(receipt),
        "blocked_reason": receipt.blocked_reason.as_deref().map(visible_blocked_reason),
    }))?;
    let old_entry = serde_json::to_string(&(entry.status, &entry.comment))?;
    // Legacy diagnostic strings can embed arbitrary stderr/remote bodies,
    // including credentials. Preserve them exactly in history and bind them
    // through their digest and the full draft revision; never expose them in
    // the new preview, IPC summary, or proof. They are not a business effect.
    let diagnostics = digest(&(
        &entry.error,
        &entry.note,
        &receipt.outcome,
        &receipt.blocked_reason,
        &receipt.id,
    ))?;
    let (purpose, change) = match effect {
        LocalEffect::Reconcile(id) => (
            "worklog.reconcile.local",
            format!(
                "Pozitif uzak kayıt: ID {id} (güncel tam eşleşme). Yalnız yerelde durum sent/observed; eski makbuz saklanır.\n"
            ),
        ),
        LocalEffect::Correct(replacement) => {
            review_payload_safe(replacement)?;
            (
                "worklog.correct.local",
                format!(
                    "Gönderilmediği kanıtlı kayıt yeni yerel draft olur. Eski makbuz korunur.\nYeni payload: {}\n",
                    serde_json::to_string(replacement)?
                ),
            )
        }
    };
    // Compact JSON retains exact strings/escaping and all receipt facts,
    // including account/profile/site, attributes, token, date and offset.
    let review = format!(
        "TED Worklog · yalnız yerel değişiklik\n{} · {} · rev {}\nDosya: {}\nGerçek yol: {}\nEski durum/açıklama: {}\nHata/not ve eski makbuz tanıları geçmişte aynen korunur (hassas metin gösterilmez); SHA-256 {}\nEski makbuz: {}\n{}Diğer satırlar değişmez. Bu gün otomatik yeniden gönderilmez; yeni gönderim ayrı onay gerektirir. Jira/Tempo'ya yazılmaz.\nOnaylıyor musunuz? Varsayılan Hayır.",
        draft.date,
        issue,
        revision,
        serde_json::to_string(original)?,
        serde_json::to_string(canonical)?,
        old_entry,
        diagnostics,
        receipt_json,
        change,
    );
    ensure!(
        showable(&review),
        "Worklog onay etkisi tam ve güvenli gösterilemiyor; yerel apply kapalı"
    );
    let binding = crate::approval_proof::binding(
        purpose,
        &[
            &revision,
            expected,
            original,
            canonical,
            &format!("{dev}:{ino}"),
            &review,
        ],
    );
    Ok(LocalApproval { binding, review })
}
enum LocalEffect<'a> {
    Reconcile(&'a str),
    Correct(&'a Payload),
}
#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorklogApprovalRequest {
    Reconcile {
        issue: String,
        jira_id: Option<String>,
        expected: String,
    },
    Correct {
        issue: String,
        minutes: u32,
        comment: String,
        expected: String,
    },
}

/// IPC-only prepare: repeat positive evidence and derive the exact same
/// binding from the saved state as apply. The caller captures epoch first.
pub async fn worklog_approval_prepare(
    bridge: &RadarBridge<'_>,
    cfg: &WorklogConfig,
    store: &Store,
    date: &str,
    request: &WorklogApprovalRequest,
    expected_review_digest: Option<&str>,
) -> Result<([u8; 32], String)> {
    let claim = store.claim(date)?;
    let draft = store
        .load_claimed(date, &claim)?
        .context("No saved worklog draft")?;
    let approval = match request {
        WorklogApprovalRequest::Reconcile {
            issue,
            jira_id,
            expected,
        } => {
            let view = recovery_preview_inner(
                bridge,
                &draft,
                &RecoveryRequest {
                    issue: issue.clone(),
                    jira_id: jira_id.clone(),
                },
            )
            .await?;
            ensure!(
                view.expected.as_deref() == Some(expected),
                "Worklog proof changed; review again"
            );
            local_approval(
                store,
                &draft,
                issue,
                expected,
                LocalEffect::Reconcile(view.receipt_id.as_deref().context("No positive proof")?),
            )?
        }
        WorklogApprovalRequest::Correct {
            issue,
            minutes,
            comment,
            expected,
        } => {
            let (_, view) = prepare_correction(
                bridge,
                cfg,
                &draft,
                &CorrectionRequest {
                    issue: issue.clone(),
                    minutes: *minutes,
                    comment: comment.clone(),
                },
            )
            .await?;
            ensure!(
                view.expected == *expected,
                "Worklog correction changed; review again"
            );
            local_approval(
                store,
                &draft,
                issue,
                expected,
                LocalEffect::Correct(&view.replacement),
            )?
        }
    };
    ensure!(
        expected_review_digest
            .is_none_or(|reviewed| digest(&approval.review).is_ok_and(|actual| actual == reviewed)),
        "Worklog effect shown on screen changed; review again"
    );
    ensure!(
        store
            .load_claimed(date, &claim)?
            .context("Missing approved draft")?
            .revision()?
            == draft.revision()?,
        "Worklog draft changed during approval preparation"
    );
    Ok((approval.binding, approval.review))
}

/// Read-only status inventory: metadata only, no raw worklog comment, actor
/// token, or remote read. A legacy uncertain row has no immutable proof.
#[derive(Debug, Serialize)]
pub struct Inventory {
    pub date: String,
    pub revision: String,
    pub full_day_blocked: bool,
    pub correction_count: usize,
    pub entries: Vec<InventoryRow>,
}
#[derive(Debug, Serialize)]
pub struct InventoryRow {
    pub issue: String,
    pub minutes: u32,
    pub status: EntryStatus,
    pub receipt_backend: Option<String>,
    pub receipt_outcome: Option<String>,
    pub receipt_id: Option<String>,
    pub blocked_reason: Option<String>,
    pub next_action: &'static str,
    pub reconciled: bool,
}
pub fn inventory(store: &Store, date: &str) -> Result<Inventory> {
    let draft = store.load(date)?.context("No saved worklog draft")?;
    ensure!(
        draft.entries.len() <= 1000,
        "Worklog inventory exceeds row limit"
    );
    let entries = draft
        .entries
        .iter()
        .map(|entry| InventoryRow {
            issue: entry.key.clone(),
            minutes: entry.minutes,
            status: entry.status,
            receipt_backend: entry
                .receipt
                .as_ref()
                .map(|r| visible_backend(&r.payload.backend).into()),
            receipt_outcome: entry
                .receipt
                .as_ref()
                .map(|r| visible_outcome(&r.outcome).into()),
            receipt_id: entry
                .receipt
                .as_ref()
                .and_then(visible_receipt_id)
                .map(str::to_owned),
            blocked_reason: entry
                .receipt
                .as_ref()
                .and_then(|r| r.blocked_reason.as_deref())
                .map(|r| visible_blocked_reason(r).into()),
            next_action: match (entry.status, &entry.receipt) {
                (EntryStatus::Uncertain | EntryStatus::Blocked, Some(r))
                    if r.payload.backend == "tempo" =>
                {
                    "verify_exact_tempo_marker"
                }
                (EntryStatus::Uncertain, Some(r)) if r.payload.backend == "jira" => {
                    "verify_explicit_jira_id"
                }
                (EntryStatus::Uncertain | EntryStatus::Blocked, _) => "blocked_no_immutable_proof",
                (EntryStatus::Sent, _) => "confirmed_read_only",
                (EntryStatus::Failed, Some(r)) if r.outcome == "not_dispatched" => {
                    "preview_verified_no_dispatch_correction"
                }
                (EntryStatus::Failed, Some(r)) if r.outcome == "rate_limited" => {
                    "wait_and_preview_exact_payload"
                }
                _ => "review_draft",
            },
            reconciled: entry
                .receipt
                .as_ref()
                .is_some_and(|r| r.reconciled_from.is_some()),
        })
        .collect();
    Ok(Inventory {
        date: date.into(),
        revision: draft.revision()?,
        full_day_blocked: draft.manual_recheck_required(),
        correction_count: draft.corrections.len(),
        entries,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PositiveProof {
    worklog_proof: u32,
    context: Identity,
    token: String,
    backend: String,
    issue: String,
    outcome: String,
    receipt_id: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct RecoveryPreview {
    pub date: String,
    pub issue: String,
    pub backend: String,
    pub context: Identity,
    pub revision: String,
    pub outcome: &'static str,
    pub receipt_id: Option<String>,
    pub expected: Option<String>,
    pub apply_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_digest: Option<String>,
    pub message: &'static str,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryRequest {
    pub issue: String,
    #[serde(default)]
    pub jira_id: Option<String>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryApply {
    pub issue: String,
    #[serde(default)]
    pub jira_id: Option<String>,
    pub expected: String,
    pub confirmed: bool,
    #[serde(default)]
    pub proof: Option<String>,
}
fn canonical_positive_id(s: &str) -> bool {
    s.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == s)
}
async fn recovery_preview_inner(
    bridge: &RadarBridge<'_>,
    draft: &Draft,
    request: &RecoveryRequest,
) -> Result<RecoveryPreview> {
    ensure!(
        valid_issue_key(&request.issue),
        "Invalid recovery Jira issue"
    );
    let entry = draft
        .entries
        .iter()
        .find(|e| e.key == request.issue)
        .context("Worklog entry does not exist")?;
    ensure!(
        matches!(entry.status, EntryStatus::Uncertain | EntryStatus::Blocked),
        "Worklog recovery requires an uncertain or preflight-blocked entry"
    );
    let receipt = entry.receipt.as_ref().context(
        "No immutable attempted receipt. Legacy uncertainty cannot be recovered by resemblance or user assertion")?;
    ensure!(
        receipt.reconciled_from.is_none() && receipt.token == digest(&receipt.payload)?,
        "Invalid recovery receipt fence"
    );
    let payload = &receipt.payload;
    review_payload_safe(payload)?;
    ensure!(
        payload.issue == entry.key
            && payload.date == draft.date
            && payload.minutes == entry.minutes
            && payload.comment == entry.comment.trim(),
        "Worklog receipt no longer matches saved entry"
    );
    ensure!(
        payload.backend == "tempo" && request.jira_id.is_none()
            || payload.backend == "jira"
                && request
                    .jira_id
                    .as_deref()
                    .is_some_and(canonical_positive_id),
        "Jira requires explicit positive ID; Tempo requires exact immutable marker"
    );
    if let Some(existing) = receipt.id.as_deref() {
        ensure!(
            canonical_positive_id(existing),
            "Invalid existing worklog receipt ID"
        );
        if payload.backend == "jira" {
            ensure!(
                request.jira_id.as_deref() == Some(existing),
                "Worklog proof must use existing receipt ID"
            );
        }
    }
    let revision = draft.revision()?;
    let response = bridge
        .worklog_proof(
            &payload.backend,
            &serde_json::to_string(payload)?,
            &receipt.token,
            request.jira_id.as_deref(),
        )
        .await;
    // Only the exact typed positive proof is trusted. No raw network error or
    // unknown/absent row is ever translated into a safe resend classification.
    let proof = response
        .ok()
        .and_then(|r| serde_json::from_value::<PositiveProof>(r).ok())
        .filter(|proof| {
            proof.worklog_proof == 1
                && proof.context == payload.context
                && proof.token == receipt.token
                && proof.backend == payload.backend
                && proof.issue == payload.issue
                && proof.outcome == "positive"
                && proof
                    .receipt_id
                    .as_deref()
                    .is_some_and(canonical_positive_id)
                && (payload.backend != "jira" || proof.receipt_id == request.jira_id)
                && receipt
                    .id
                    .as_ref()
                    .is_none_or(|id| proof.receipt_id.as_ref() == Some(id))
        });
    let expected = proof
        .as_ref()
        .map(|proof| {
            digest(&(
                "worklog-recovery-v1",
                &revision,
                &entry.key,
                &request.jira_id,
                proof,
            ))
        })
        .transpose()?;
    Ok(RecoveryPreview {
        date: draft.date.clone(),
        issue: entry.key.clone(),
        backend: payload.backend.clone(),
        context: payload.context.clone(),
        revision,
        outcome: if proof.is_some() {
            "positive"
        } else {
            "unknown"
        },
        receipt_id: proof.and_then(|p| p.receipt_id),
        message: if expected.is_some() {
            "Exact current positive ID verified. Explicitly confirm local-only reconciliation; no remote worklog write."
        } else {
            "No exact positive evidence. State remains blocked; absence, malformed data and failed reads never authorize a resend."
        },
        expected,
        apply_available: false,
        review: None,
        review_digest: None,
    })
}
pub async fn recovery_preview(
    bridge: &RadarBridge<'_>,
    store: &Store,
    date: &str,
    request: &RecoveryRequest,
) -> Result<RecoveryPreview> {
    let draft = store.load(date)?.context("No saved worklog draft")?;
    let mut view = recovery_preview_inner(bridge, &draft, request).await?;
    if let (Some(expected), Some(id)) = (&view.expected, &view.receipt_id)
        && let Ok(approval) = local_approval(
            store,
            &draft,
            &request.issue,
            expected,
            LocalEffect::Reconcile(id),
        )
    {
        view.apply_available = true;
        view.review_digest = Some(digest(&approval.review)?);
        view.review = Some(approval.review);
    }
    Ok(view)
}
pub async fn recovery_apply(
    bridge: &RadarBridge<'_>,
    store: &Store,
    date: &str,
    request: &RecoveryApply,
) -> Result<Inventory> {
    ensure!(
        request.proof.is_some()
            && request.expected.len() == 64
            && request.expected.bytes().all(|b| b.is_ascii_hexdigit()),
        "Trusted desktop approval proof of exact reconciliation required"
    );
    // Claim held across repeat fresh proof and atomic state persistence.
    let claim = store.claim(date)?;
    let mut draft = store
        .load_claimed(date, &claim)?
        .context("No saved worklog draft")?;
    let preview = recovery_preview_inner(
        bridge,
        &draft,
        &RecoveryRequest {
            issue: request.issue.clone(),
            jira_id: request.jira_id.clone(),
        },
    )
    .await?;
    ensure!(
        preview.expected.as_deref() == Some(request.expected.as_str()),
        "Worklog reconciliation evidence or saved revision changed; review again (no remote write)"
    );
    let id = preview.receipt_id.context("Missing positive worklog ID")?;
    let approval = local_approval(
        store,
        &draft,
        &request.issue,
        &request.expected,
        LocalEffect::Reconcile(&id),
    )?;
    crate::approval_proof::redeem(request.proof.as_deref(), approval.binding)?;
    ensure!(
        store
            .load_claimed(date, &claim)?
            .context("Missing approved draft")?
            .revision()?
            == preview.revision,
        "Worklog draft changed after approval"
    );
    let entry = draft
        .entries
        .iter_mut()
        .find(|e| e.key == request.issue)
        .context("Missing worklog entry")?;
    let receipt = entry
        .receipt
        .as_mut()
        .context("Missing attempted receipt")?;
    receipt.reconciled_from = Some(ReconciledFrom {
        prior_outcome: receipt.outcome.clone(),
        prior_id: receipt.id.clone(),
        prior_blocked_reason: receipt.blocked_reason.clone(),
        prior_error: entry.error.clone(),
        prior_note: entry.note.clone(),
        draft_revision: preview.revision.clone(),
        confirmation: request.expected.clone(),
    });
    receipt.outcome = "observed".into();
    receipt.id = Some(id);
    receipt.blocked_reason = None;
    entry.status = EntryStatus::Sent;
    entry.error = None;
    entry.note =
        Some("Existing remote worklog verified; local-only reconciliation, not sent again".into());
    // Recovery is not authorization to auto-send remaining rows.
    draft.auto_send_attempted = true;
    draft.auto_rate_retries = 1;
    persist_attempt_result(store, &draft, &claim, &preview.revision).await?;
    inventory(store, date)
}

/// A correction is available ONLY when a typed, immutable receipt proves
/// the original operation never dispatched. It retains the old receipt and
/// merely prepares a new draft; a later send still requires a fresh preview.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectionRequest {
    pub issue: String,
    pub minutes: u32,
    pub comment: String,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectionApply {
    pub issue: String,
    pub minutes: u32,
    pub comment: String,
    pub expected: String,
    pub confirmed: bool,
    #[serde(default)]
    pub proof: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct CorrectionPreview {
    pub date: String,
    pub issue: String,
    pub revision: String,
    pub expected: String,
    pub apply_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_digest: Option<String>,
    pub previous: Payload,
    pub replacement: Payload,
}
async fn prepare_correction(
    bridge: &RadarBridge<'_>,
    cfg: &WorklogConfig,
    original: &Draft,
    req: &CorrectionRequest,
) -> Result<(Draft, CorrectionPreview)> {
    ensure!(
        valid_issue_key(&req.issue)
            && (1..=1440).contains(&req.minutes)
            && req.comment.len() <= 4000,
        "Invalid worklog correction"
    );
    ensure!(
        original.corrections.len() < MAX_CORRECTIONS,
        "Worklog correction history limit"
    );
    ensure!(
        !original.manual_recheck_required(),
        "Uncertain/preflight-blocked worklogs must be resolved separately"
    );
    let index = original
        .entries
        .iter()
        .position(|e| e.key == req.issue)
        .context("Worklog entry does not exist")?;
    let old = &original.entries[index];
    let receipt = old
        .receipt
        .as_ref()
        .context("Immutable no-dispatch receipt required")?;
    ensure!(
        old.status == EntryStatus::Failed
            && receipt.outcome == "not_dispatched"
            && receipt.id.is_none()
            && receipt.blocked_reason.is_none()
            && receipt.reconciled_from.is_none()
            && receipt.token == digest(&receipt.payload)?
            && receipt.payload.issue == req.issue
            && receipt.payload.date == original.date
            && receipt.payload.minutes == old.minutes
            && receipt.payload.comment == old.comment.trim(),
        "Correction requires verified no-dispatch; uncertain, rate-limited or blocked receipts are not eligible"
    );
    let mut draft = original.clone();
    draft.entries[index].status = EntryStatus::Draft;
    draft.entries[index].receipt = None;
    draft.entries[index].error = None;
    draft.entries[index].note = None;
    // Existing edit guard pins previously attempted starts and row ordering
    // for every *other* row; correction cannot shift their timeline.
    let edits = draft
        .entries
        .iter()
        .map(|e| EntryEdit {
            key: e.key.clone(),
            minutes: if e.key == req.issue {
                req.minutes
            } else {
                e.minutes
            },
            comment: if e.key == req.issue {
                req.comment.clone()
            } else {
                e.comment.clone()
            },
        })
        .collect();
    apply_edits(&mut draft, edits)?;
    ensure!(
        original.entries.len() == draft.entries.len(),
        "Correction would change another entry"
    );
    for (i, (before, after)) in original.entries.iter().zip(&draft.entries).enumerate() {
        if i != index {
            ensure!(
                serde_json::to_vec(before)? == serde_json::to_vec(after)?,
                "Correction would change another entry"
            );
        }
    }
    let next = preview(bridge, cfg, &draft).await?;
    let replacement = next
        .entries
        .into_iter()
        .find(|p| p.issue == req.issue)
        .context("Correction replacement payload unavailable")?;
    review_payload_safe(&receipt.payload)?;
    review_payload_safe(&replacement)?;
    ensure!(replacement != receipt.payload, "Correction has no changes");
    ensure!(
        replacement.backend == receipt.payload.backend
            && replacement.context == receipt.payload.context,
        "Correction cannot change backend, profile, site or authenticated actor"
    );
    let revision = original.revision()?;
    let expected = digest(&(
        "worklog-no-dispatch-correction-v1",
        &revision,
        receipt,
        &replacement,
    ))?;
    draft.corrections.push(CorrectionRecord {
        issue: req.issue.clone(),
        receipt_before: receipt.clone(),
        prior_error: old.error.clone(),
        prior_note: old.note.clone(),
        new_payload: replacement.clone(),
        draft_revision: revision.clone(),
        confirmation: expected.clone(),
    });
    draft.auto_send_attempted = true;
    draft.auto_rate_retries = 1;
    Ok((
        draft,
        CorrectionPreview {
            date: original.date.clone(),
            issue: req.issue.clone(),
            revision,
            expected,
            apply_available: false,
            review: None,
            review_digest: None,
            previous: receipt.payload.clone(),
            replacement,
        },
    ))
}
pub async fn correction_preview(
    bridge: &RadarBridge<'_>,
    cfg: &WorklogConfig,
    store: &Store,
    date: &str,
    req: &CorrectionRequest,
) -> Result<CorrectionPreview> {
    let draft = store.load(date)?.context("No saved worklog draft")?;
    let (_, mut view) = prepare_correction(bridge, cfg, &draft, req).await?;
    if let Ok(approval) = local_approval(
        store,
        &draft,
        &req.issue,
        &view.expected,
        LocalEffect::Correct(&view.replacement),
    ) {
        view.apply_available = true;
        view.review_digest = Some(digest(&approval.review)?);
        view.review = Some(approval.review);
    }
    Ok(view)
}
pub async fn correction_apply(
    bridge: &RadarBridge<'_>,
    cfg: &WorklogConfig,
    store: &Store,
    date: &str,
    req: &CorrectionApply,
) -> Result<Inventory> {
    ensure!(
        req.proof.is_some()
            && req.expected.len() == 64
            && req.expected.bytes().all(|b| b.is_ascii_hexdigit()),
        "Trusted desktop approval proof of exact correction required"
    );
    let claim = store.claim(date)?;
    let original = store
        .load_claimed(date, &claim)?
        .context("No saved worklog draft")?;
    let (draft, view) = prepare_correction(
        bridge,
        cfg,
        &original,
        &CorrectionRequest {
            issue: req.issue.clone(),
            minutes: req.minutes,
            comment: req.comment.clone(),
        },
    )
    .await?;
    ensure!(
        view.expected == req.expected,
        "Worklog correction payload or original revision changed; preview again"
    );
    let approval = local_approval(
        store,
        &original,
        &req.issue,
        &req.expected,
        LocalEffect::Correct(&view.replacement),
    )?;
    crate::approval_proof::redeem(req.proof.as_deref(), approval.binding)?;
    ensure!(
        store
            .load_claimed(date, &claim)?
            .context("Missing approved draft")?
            .revision()?
            == view.revision,
        "Worklog draft changed after approval"
    );
    persist_attempt_result(store, &draft, &claim, &view.revision).await?;
    inventory(store, date)
}
