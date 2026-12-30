//! Read-only proof of existing remote facts. The saved immutable attempted
//! receipt selects the account, backend and business payload; callers can
//! provide only the exact saved revision, entry key and (Jira) positive ID.
//! This module contains no apply, send, receipt rewrite or claim operation.
use super::*;

#[derive(Debug)]
pub struct RecoveryRequest {
    pub date: String,
    pub issue: String,
    pub revision: String,
    pub jira_id: Option<String>,
}
// Explicit object-only request grammar; unlike derived struct deserialization,
// a positional JSON array cannot masquerade as named approval/evidence fields.
impl<'de> Deserialize<'de> for RecoveryRequest {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            date: String,
            issue: String,
            revision: String,
            #[serde(default)]
            jira_id: Option<String>,
        }
        struct Object;
        impl<'de> serde::de::Visitor<'de> for Object {
            type Value = RecoveryRequest;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("worklog recovery argument object")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let Fields {
                    date,
                    issue,
                    revision,
                    jira_id,
                } = Fields::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                Ok(RecoveryRequest {
                    date,
                    issue,
                    revision,
                    jira_id,
                })
            }
        }
        decoder.deserialize_map(Object)
    }
}

/// A typed envelope parsed directly from Radar stdout before any JSON Value
/// conversion, so duplicate and unknown fields fail closed.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PositiveProof {
    worklog_proof: u32,
    context_digest: String,
    token: String,
    backend: String,
    issue: String,
    outcome: String,
    receipt_id: Option<String>,
}

/// Allowlisted diagnostic categories, never raw provider errors or authority.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryDiagnosis {
    ExactPositiveObservation,
    ExactPositivePreflightBlocked,
    RemoteFactsUnverified,
    ProofUnavailable,
    ProofBindingMismatch,
}

/// A proposed *future* local review, not an executable action or approval.
#[derive(Debug, Serialize)]
pub struct LocalReviewPlan {
    pub action: &'static str,
    pub unchanged_status: EntryStatus,
    pub native_confirmation_required: bool,
    pub local_write_available: bool,
    pub remote_write_available: bool,
    pub day_unlock_available: bool,
}

#[derive(Debug, Serialize)]
pub struct RecoveryPreview {
    pub date: String,
    pub issue: String,
    pub revision: String,
    pub backend: &'static str,
    pub status: EntryStatus,
    pub outcome: &'static str,
    pub receipt_id: Option<String>,
    pub apply_available: bool,
    pub retry_allowed: bool,
    pub full_day_blocked: bool,
    pub evidence: &'static str,
    pub diagnosis: RecoveryDiagnosis,
    pub review_plan: Option<LocalReviewPlan>,
    pub message: &'static str,
}

fn positive_id(s: &str) -> bool {
    s.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == s)
}

/// Check the same payload boundary in saved inventory and the actual
/// preview. A locally eligible row still requires an explicit fresh proof.
pub(super) fn proof_payload_json(payload: &Payload) -> Result<String> {
    let payload_json = serde_json::to_string(payload)?;
    ensure!(
        payload_json.len() <= 32 * 1024,
        "Stored worklog proof payload exceeds limit"
    );
    Ok(payload_json)
}

pub async fn recovery_preview(
    bridge: &RadarBridge<'_>,
    store: &Store,
    request: &RecoveryRequest,
) -> Result<RecoveryPreview> {
    ensure!(
        request.issue.len() <= 128
            && valid_issue_key(&request.issue)
            && request.revision.len() == 64
            && request.revision.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid recovery issue or revision"
    );
    // Bounded regular-file/no-follow loader shared with the inventory read.
    // Do not create a lock file or claim a day for this observation.
    let draft = inventory::read_snapshot(store, &request.date)?;
    let revision = draft.revision()?;
    ensure!(
        revision == request.revision,
        "Saved worklog revision changed; refresh inventory"
    );
    let entry = draft
        .entries
        .iter()
        .find(|e| e.key == request.issue)
        .context("Worklog entry is not present")?;
    ensure!(
        matches!(entry.status, EntryStatus::Uncertain | EntryStatus::Blocked),
        "Recovery preview requires an uncertain or preflight-blocked entry"
    );
    let receipt = entry
        .receipt
        .as_ref()
        .context("No immutable attempted receipt")?;
    ensure!(
        matches!(
            (entry.status, receipt.outcome.as_str()),
            (EntryStatus::Uncertain, "attempted") | (EntryStatus::Blocked, "blocked")
        ),
        "No recognized attempted receipt; review separately"
    );
    let payload = &receipt.payload;
    let backend = match payload.backend.as_str() {
        "jira" => "jira",
        "tempo" => "tempo",
        _ => bail!("Unsupported saved worklog backend"),
    };
    ensure!(
        (backend == "tempo" && request.jira_id.is_none())
            || (backend == "jira" && request.jira_id.as_deref().is_some_and(positive_id)),
        "Jira requires explicit positive ID; Tempo uses the immutable marker"
    );
    if let Some(id) = receipt.id.as_deref() {
        ensure!(
            positive_id(id) && (backend != "jira" || request.jira_id.as_deref() == Some(id)),
            "Existing receipt ID differs or is invalid"
        );
    }

    // The snapshot decoder already verifies payload digest and entry/date
    // fields. The proof command also independently validates canonical facts,
    // authenticated account and the selected exact remote record.
    let payload_json = proof_payload_json(payload)?;
    let context_digest = digest(&payload.context)?;
    let observation = bridge
        .worklog_proof(
            backend,
            &payload_json,
            &receipt.token,
            request.jira_id.as_deref(),
        )
        .await;
    // Separate an unavailable/malformed proof transport from a parsed but
    // mismatched envelope or a correctly bound unknown observation. None
    // of these distinctions proves absence, failure to dispatch or retry.
    let (proof, diagnosis) = match observation {
        Err(_) => (None, RecoveryDiagnosis::ProofUnavailable),
        Ok(p)
            if p.worklog_proof != 2
                || p.context_digest != context_digest
                || p.token != receipt.token
                || p.backend != payload.backend
                || p.issue != entry.key =>
        {
            (None, RecoveryDiagnosis::ProofBindingMismatch)
        }
        Ok(p) if p.outcome == "unknown" && p.receipt_id.is_none() => {
            (None, RecoveryDiagnosis::RemoteFactsUnverified)
        }
        Ok(p)
            if p.outcome == "positive"
                && p.receipt_id.as_deref().is_some_and(positive_id)
                && (backend != "jira" || p.receipt_id == request.jira_id)
                && receipt
                    .id
                    .as_ref()
                    .is_none_or(|id| p.receipt_id.as_ref() == Some(id)) =>
        {
            let diagnosis = if entry.status == EntryStatus::Uncertain {
                RecoveryDiagnosis::ExactPositiveObservation
            } else {
                RecoveryDiagnosis::ExactPositivePreflightBlocked
            };
            (Some(p), diagnosis)
        }
        Ok(_) => (None, RecoveryDiagnosis::ProofBindingMismatch),
    };

    // Fresh positive evidence for an older saved revision must not be shown
    // as a current observation when another process edits/sends the draft.
    let latest = inventory::read_snapshot(store, &request.date)?;
    ensure!(
        latest.revision()? == revision,
        "Saved worklog revision changed during proof; refresh inventory"
    );

    let positive = proof.is_some();
    // Even a fresh exact positive observation cannot mutate the receipt,
    // classify it as sent, clear the day fence or authorize a dispatch.
    // Native human authority and a separate atomic local review are absent.
    let review_plan =
        (diagnosis == RecoveryDiagnosis::ExactPositiveObservation).then_some(LocalReviewPlan {
            action: "record_positive_observation_only",
            unchanged_status: entry.status,
            native_confirmation_required: true,
            local_write_available: false,
            remote_write_available: false,
            day_unlock_available: false,
        });
    Ok(RecoveryPreview {
        date: draft.date.clone(),
        issue: entry.key.clone(),
        revision,
        backend,
        status: entry.status,
        outcome: if positive { "positive" } else { "unknown" },
        receipt_id: proof.and_then(|p| p.receipt_id),
        apply_available: false,
        retry_allowed: false,
        full_day_blocked: draft.manual_recheck_required(),
        evidence: "fresh_exact_read_only_observation_not_approval",
        diagnosis,
        review_plan,
        message: if positive {
            "Exact current positive evidence observed; no local reconciliation performed. Day remains blocked; no resend permission."
        } else {
            "No exact positive evidence. Missing, ambiguous, failed or incompatible reads never authorize a retry."
        },
    })
}
