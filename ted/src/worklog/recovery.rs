//! Read-only proof of existing remote facts. The saved immutable attempted
//! receipt selects the account, backend and business payload; callers can
//! provide only the exact saved revision, entry key and (Jira) positive ID.
//! The preview has no claim or mutation. The separately native-gated local
//! observation annotation does not modify the attempted outcome or send anything.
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

pub(super) fn positive_id(s: &str) -> bool {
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

/// Durable local annotation, not a dispatch confirmation or authorization.
/// Old drafts remain byte-compatible (the receipt field is omitted when absent).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalObservation {
    pub schema: u32,
    pub receipt_id: String,
    pub original_revision: String,
    pub receipt_token: String,
    pub context_digest: String,
    pub evidence_digest: String,
    pub reviewed_at: String,
}

fn canonical_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl LocalObservation {
    fn evidence_digest(&self, receipt: &Receipt) -> Result<String> {
        digest(&(
            "worklog.native_local_observation.v1",
            self.schema,
            &self.original_revision,
            &self.receipt_token,
            &self.context_digest,
            &receipt.payload.backend,
            &receipt.payload.issue,
            &receipt.payload.date,
            &self.receipt_id,
        ))
    }

    pub(super) fn validate(&self, receipt: &Receipt, status: EntryStatus) -> Result<()> {
        ensure!(
            self.schema == 1
                && matches!(receipt.payload.backend.as_str(), "jira" | "tempo")
                && self.reviewed_at.len() <= 64
                && positive_id(&self.receipt_id)
                && canonical_digest(&self.original_revision)
                && self.receipt_token == receipt.token
                && self.context_digest == digest(&receipt.payload.context)?
                && self.evidence_digest == self.evidence_digest(receipt)?
                && chrono::DateTime::parse_from_rfc3339(&self.reviewed_at).is_ok()
                && matches!(
                    (status, receipt.outcome.as_str()),
                    (EntryStatus::Uncertain, "attempted")
                )
                && receipt.id.as_ref().is_none_or(|id| id == &self.receipt_id),
            "Invalid saved local worklog observation"
        );
        Ok(())
    }
}

struct Candidate {
    observation: LocalObservation,
    binding: [u8; 32],
    summary: String,
}

/// Prepare the candidate only from exact positive evidence. This never edits a
/// receipt or mints a proof, and caller-supplied evidence is not accepted.
fn candidate(
    draft: &Draft,
    request: &RecoveryRequest,
    view: &RecoveryPreview,
    expected_id: &str,
    root_identity: (u64, u64),
) -> Result<Candidate> {
    ensure!(
        positive_id(expected_id)
            && view.outcome == "positive"
            && view.receipt_id.as_deref() == Some(expected_id)
            && view.revision == request.revision
            && draft.revision()? == request.revision
            && view.date == request.date
            && view.issue == request.issue
            && draft.manual_recheck_required(),
        "No current exact positive observation"
    );
    let entry = draft
        .entries
        .iter()
        .find(|e| e.key == request.issue)
        .context("Worklog entry absent")?;
    let receipt = entry.receipt.as_ref().context("Attempted receipt absent")?;
    ensure!(
        receipt.local_observation.is_none(),
        "Local observation already recorded; no overwrite"
    );
    ensure!(
        view.backend == receipt.payload.backend
            && matches!(
                (entry.status, receipt.outcome.as_str()),
                (EntryStatus::Uncertain, "attempted")
            )
            && receipt.id.as_ref().is_none_or(|id| id == expected_id),
        "Worklog receipt no longer eligible"
    );
    // A positive remote ID must not be claimed by another local entry for
    // the same backend/account. Unknown or duplicate evidence is not accepted.
    ensure!(
        !draft
            .entries
            .iter()
            .filter(|e| e.key != entry.key)
            .any(|e| e.receipt.as_ref().is_some_and(|r| r.payload.backend
                == receipt.payload.backend
                && r.payload.context == receipt.payload.context
                && (r
                    .id
                    .as_deref()
                    .is_some_and(|id| !positive_id(id) || id == expected_id)
                    || r.local_observation
                        .as_ref()
                        .is_some_and(|o| o.receipt_id == expected_id)))),
        "Remote worklog ID is already associated with another entry"
    );
    let mut observation = LocalObservation {
        schema: 1,
        receipt_id: expected_id.into(),
        original_revision: request.revision.clone(),
        receipt_token: receipt.token.clone(),
        context_digest: digest(&receipt.payload.context)?,
        evidence_digest: String::new(),
        reviewed_at: String::new(),
    };
    observation.evidence_digest = observation.evidence_digest(receipt)?;
    let scope = format!("{}:{}", root_identity.0, root_identity.1);
    let binding = crate::approval_proof::binding(
        "worklog.record_local_observation.v1",
        &[&scope, &observation.evidence_digest],
    );
    let summary = format!(
        "Yerel kanıt kaydı — gönderim veya mutabakat onayı DEĞİL.\n\nTarih: {}\nİş: {}\nDakika: {}\nKaynak: {}\nUzak kayıt ID: {}\nTaslak SHA-256: {}\nKanıt SHA-256: {}\n\nSadece mevcut pozitif okuma kanıtı kaydedilir. İş durumu ve günün gönderim engeli korunur; hiçbir uzak kayıt yazılmaz veya tekrar gönderilmez.",
        request.date,
        entry.key,
        entry.minutes,
        view.backend,
        expected_id,
        request.revision,
        observation.evidence_digest
    );
    Ok(Candidate {
        observation,
        binding,
        summary,
    })
}

/// Desktop IPC may show this exact summary in the native OS dialog.
/// No proof is minted here, and this entry point is not exposed via HTTP/CLI/MCP.
pub async fn native_evidence_prepare(
    bridge: &RadarBridge<'_>,
    store: &Store,
    request: &RecoveryRequest,
    expected_id: &str,
) -> Result<([u8; 32], String)> {
    ensure!(positive_id(expected_id), "Invalid positive ID");
    let root =
        open_tree(&store.dir, false).map_err(|_| anyhow::anyhow!("Worklog state unavailable"))?;
    let root_identity = identity(&root.dir_metadata()?);
    let view = recovery_preview(bridge, store, request).await?;
    let draft = inventory::read_snapshot_from(store, &request.date, &root)?;
    ensure!(
        root_identity == identity(&open_tree(&store.dir, false)?.dir_metadata()?),
        "Worklog state changed"
    );
    let c = candidate(&draft, request, &view, expected_id, root_identity)?;
    Ok((c.binding, c.summary))
}

/// Re-observe the remote read-only evidence after the OS dialog. Only a
/// purpose-bound native proof can authorize the atomic local annotation.
/// Full-day status and all dispatch/retry fences remain unchanged.
pub async fn native_evidence_record(
    bridge: &RadarBridge<'_>,
    store: &Store,
    request: &RecoveryRequest,
    expected_id: &str,
    proof: &str,
) -> Result<()> {
    let claim = store.claim(&request.date)?;
    let view = recovery_preview(bridge, store, request).await?;
    claim.validate(store, &request.date)?;
    let draft = inventory::read_snapshot_from(store, &request.date, &claim.dir)?;
    let c = candidate(
        &draft,
        request,
        &view,
        expected_id,
        identity(&claim.dir.dir_metadata()?),
    )?;
    persist_local_observation(store, &claim, draft, request, c, proof).await
}

async fn persist_local_observation(
    store: &Store,
    claim: &DayClaim,
    mut draft: Draft,
    request: &RecoveryRequest,
    mut c: Candidate,
    proof: &str,
) -> Result<()> {
    crate::approval_proof::redeem(Some(proof), c.binding)?;
    c.observation.reviewed_at = chrono::Utc::now().to_rfc3339();
    let entry = draft
        .entries
        .iter_mut()
        .find(|e| e.key == request.issue)
        .context("Worklog entry absent")?;
    let receipt = entry.receipt.as_mut().context("Attempted receipt absent")?;
    c.observation.validate(receipt, entry.status)?;
    receipt.local_observation = Some(c.observation);
    ensure!(draft.manual_recheck_required(), "Worklog day fence changed");
    // The desired immutable revision is compared under the same claim.
    // Handle a successful rename followed by sync/report failure idempotently;
    // no second native proof, remote call, or remote write is involved.
    let bytes = serde_json::to_vec_pretty(&draft)?;
    ensure!(
        bytes.len() as u64 <= inventory::MAX_BYTES,
        "Local observation exceeds bounded draft size"
    );
    let desired = draft.revision()?;
    retry_local_receipt(|| {
        complete_local_observation(store, claim, &draft, &request.revision, &bytes, &desired)
    })
    .await
}

fn complete_local_observation(
    store: &Store,
    claim: &DayClaim,
    draft: &Draft,
    original: &str,
    bytes: &[u8],
    desired: &str,
) -> Result<()> {
    claim.validate(store, &draft.date)?;
    let found = inventory::read_snapshot_from(store, &draft.date, &claim.dir)?.revision()?;
    if found == desired {
        #[cfg(unix)]
        claim.dir.try_clone()?.into_std_file().sync_all()?;
        return Ok(());
    }
    ensure!(
        found == original,
        "Saved worklog revision changed before local record"
    );
    atomic_write(&claim.dir, &format!("{}.json", draft.date), bytes, || {
        claim.validate(store, &draft.date)?;
        ensure!(
            inventory::read_snapshot_from(store, &draft.date, &claim.dir)?.revision()? == original,
            "Saved worklog revision changed before local replacement"
        );
        Ok(())
    })
}

#[cfg(test)]
mod native_observation_tests {
    use super::*;
    use serde_json::json;

    const DATE: &str = "2026-12-15";
    fn fixture_draft() -> Draft {
        let payload = Payload {
            backend: "jira".into(),
            context: Identity {
                profile: "fixture".into(),
                site: "https://jira.example/rest/api/2".into(),
                actor: "fixture".into(),
            },
            issue: "DEMO-1".into(),
            date: DATE.into(),
            start: "09:00".into(),
            utc_offset: "+00:00".into(),
            minutes: 60,
            comment: "SECRET_COMMENT".into(),
            attributes: vec![],
            marker: String::new(),
        };
        serde_json::from_value(json!({
            "date":DATE,"prepared_at":"","target_minutes":120,"already_logged_minutes":0,
            "entries":[{"key":"DEMO-1","minutes":60,"status":"uncertain","comment":"SECRET_COMMENT",
            "receipt":{"payload":payload,"token":digest(&payload).unwrap(),"outcome":"attempted","id":null}},
            {"key":"DEMO-2","minutes":60,"status":"draft"}]
        })).unwrap()
    }

    #[tokio::test]
    async fn native_positive_observation_is_exact_atomic_and_never_reopens_day() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let exe = root.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
        assert!(
            std::process::Command::new("rustc")
                .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
                .arg(&exe)
                .status()
                .unwrap()
                .success()
        );
        let cfg = crate::config::RadarConfig {
            executable: exe,
            timeout_seconds: 5,
            max_output_bytes: 65536,
            no_daemon: true,
        };
        let bridge = RadarBridge::new(&cfg, &root);
        let store = Store::new(&root);
        let draft = fixture_draft();
        store.save(&draft).unwrap();
        let path = store.path(DATE).unwrap();
        let before = std::fs::read(&path).unwrap();
        let request = RecoveryRequest {
            date: DATE.into(),
            issue: "DEMO-1".into(),
            revision: draft.revision().unwrap(),
            jira_id: Some("42".into()),
        };
        let mode = root.join("worklog-proof-mode");
        std::fs::write(&mode, "positive").unwrap();
        let (binding, summary) = native_evidence_prepare(&bridge, &store, &request, "42")
            .await
            .unwrap();
        assert!(!summary.contains("SECRET_"));
        assert!(summary.contains("42") && summary.contains(&request.revision));
        // Real bridge is re-read, not a caller-provided evidence JSON or prior observation.
        assert!(
            native_evidence_record(&bridge, &store, &request, "42", "invalid")
                .await
                .is_err()
        );
        let unrelated = crate::approval_proof::mint(crate::approval_proof::binding(
            "analysis.approve",
            &[&request.revision],
        ))
        .unwrap();
        assert!(
            native_evidence_record(&bridge, &store, &request, "42", &unrelated)
                .await
                .is_err()
        );
        let proof = crate::approval_proof::mint(binding).unwrap();
        std::fs::write(&mode, "unknown").unwrap();
        assert!(
            native_evidence_record(&bridge, &store, &request, "42", &proof)
                .await
                .is_err()
        );
        std::fs::write(&mode, "wrong-id").unwrap();
        assert!(
            native_evidence_record(&bridge, &store, &request, "42", &proof)
                .await
                .is_err()
        );
        assert_eq!(before, std::fs::read(&path).unwrap());
        std::fs::write(&mode, "positive").unwrap();
        // Stale exact revision and competing claim fail closed without recording.
        let mut changed = draft.clone();
        changed.warnings.push("changed".into());
        store.save(&changed).unwrap();
        assert!(
            native_evidence_record(&bridge, &store, &request, "42", &proof)
                .await
                .is_err()
        );
        store.save(&draft).unwrap();
        let claim = store.claim(DATE).unwrap();
        assert!(
            native_evidence_record(&bridge, &store, &request, "42", &proof)
                .await
                .is_err()
        );
        drop(claim);
        // One local positive ID cannot already be claimed by a different entry.
        let mut dup = draft.clone();
        let mut other = dup.entries[0].receipt.clone().unwrap();
        other.payload.issue = "DEMO-2".into();
        other.payload.comment = String::new();
        other.token = digest(&other.payload).unwrap();
        other.outcome = "confirmed".into();
        other.id = Some("042".into());
        dup.entries[1].receipt = Some(other);
        dup.entries[1].status = EntryStatus::Sent;
        store.save(&dup).unwrap();
        let duplicate = RecoveryRequest {
            revision: dup.revision().unwrap(),
            date: DATE.into(),
            issue: "DEMO-1".into(),
            jira_id: Some("42".into()),
        };
        assert!(
            native_evidence_prepare(&bridge, &store, &duplicate, "42")
                .await
                .is_err()
        );
        store.save(&draft).unwrap();
        // Re-mint for a fresh explicit synthetic intent (test-only method).
        let (binding, _) = native_evidence_prepare(&bridge, &store, &request, "42")
            .await
            .unwrap();
        let proof = crate::approval_proof::mint(binding).unwrap();
        native_evidence_record(&bridge, &store, &request, "42", &proof)
            .await
            .unwrap();
        let recorded = std::fs::read(&path).unwrap();
        let latest = store.load(DATE).unwrap().unwrap();
        let claim = store.claim(DATE).unwrap();
        let filename = format!("{DATE}.json");
        let before_id =
            identity(&normal_file(&open_regular(&claim.dir, &filename).unwrap()).unwrap());
        // Simulate recovery after successful rename but failed sync/report:
        // exact desired revision is recognized without replacing the file.
        complete_local_observation(
            &store,
            &claim,
            &latest,
            &request.revision,
            &recorded,
            &latest.revision().unwrap(),
        )
        .unwrap();
        assert_eq!(
            before_id,
            identity(&normal_file(&open_regular(&claim.dir, &filename).unwrap()).unwrap())
        );
        drop(claim);
        assert_eq!(latest.entries[0].status, EntryStatus::Uncertain);
        assert!(latest.manual_recheck_required());
        let receipt = latest.entries[0].receipt.as_ref().unwrap();
        assert_eq!(
            receipt.token,
            draft.entries[0].receipt.as_ref().unwrap().token
        );
        assert_eq!(receipt.outcome, "attempted");
        assert!(receipt.id.is_none());
        assert_eq!(receipt.local_observation.as_ref().unwrap().receipt_id, "42");
        let inventory = inventory::inventory(&store, DATE).unwrap();
        assert!(inventory.full_day_blocked);
        assert_eq!(inventory.summary.held_local_observation_review, 1);
        assert_eq!(inventory.summary.uncertain, 1);
        assert_eq!(
            inventory.entries[0].next_action,
            "recorded_local_observation_review_only"
        );
        assert_eq!(
            inventory.entries[0].local_observation_id.as_deref(),
            Some("42")
        );
        assert!(
            native_evidence_record(&bridge, &store, &request, "42", &proof)
                .await
                .is_err()
        );
        let refreshed = RecoveryRequest {
            revision: latest.revision().unwrap(),
            date: DATE.into(),
            issue: "DEMO-1".into(),
            jira_id: Some("42".into()),
        };
        assert!(
            native_evidence_prepare(&bridge, &store, &refreshed, "42")
                .await
                .is_err()
        );
        assert_eq!(recorded, std::fs::read(&path).unwrap());
        // No remotely dispatched operation in the fake Radar audit.
        assert!(!root.join("worklog-attempts").exists());
        let config = crate::config::WorklogConfig::default();
        assert!(preview(&bridge, &config, &latest).await.is_err());
        assert!(!root.join("worklog-attempts").exists());
        // A later conflicting stored ID also invalidates the local observation.
        let mut conflicting = latest.clone();
        conflicting.entries[1] = dup.entries[1].clone();
        store.save(&conflicting).unwrap();
        assert!(store.load(DATE).is_err());
        std::fs::write(&path, &recorded).unwrap();
        // Invalid stored evidence cannot silently be treated as a fresh record.
        let mut tampered: serde_json::Value = serde_json::from_slice(&recorded).unwrap();
        tampered["entries"][0]["receipt"]["local_observation"]["receipt_id"] = json!("99");
        std::fs::write(&path, tampered.to_string()).unwrap();
        assert!(store.load(DATE).is_err());
        assert!(!root.join("worklog-attempts").exists());

        // Tempo uses the immutable marker, never a caller-selected Jira ID.
        let mut tempo = fixture_draft();
        let r = tempo.entries[0].receipt.as_mut().unwrap();
        r.payload.backend = "tempo".into();
        r.payload.utc_offset.clear();
        r.payload.marker = format!("[ted:{DATE}:DEMO-1]");
        r.token = digest(&r.payload).unwrap();
        store.save(&tempo).unwrap();
        let tempo_request = RecoveryRequest {
            date: DATE.into(),
            issue: "DEMO-1".into(),
            revision: tempo.revision().unwrap(),
            jira_id: None,
        };
        let (binding, _) = native_evidence_prepare(&bridge, &store, &tempo_request, "42")
            .await
            .unwrap();
        let proof = crate::approval_proof::mint(binding).unwrap();
        native_evidence_record(&bridge, &store, &tempo_request, "42", &proof)
            .await
            .unwrap();
        assert!(store.load(DATE).unwrap().unwrap().manual_recheck_required());
        assert!(!root.join("worklog-attempts").exists());
        // The preflight-blocked legacy recheck path is intentionally not
        // eligible, even if the exact marker currently has positive evidence.
        let r = tempo.entries[0].receipt.as_mut().unwrap();
        r.outcome = "blocked".into();
        r.blocked_reason = Some("ambiguous_search".into());
        tempo.entries[0].status = EntryStatus::Blocked;
        store.save(&tempo).unwrap();
        let blocked = RecoveryRequest {
            date: DATE.into(),
            issue: "DEMO-1".into(),
            revision: tempo.revision().unwrap(),
            jira_id: None,
        };
        assert!(
            native_evidence_prepare(&bridge, &store, &blocked, "42")
                .await
                .is_err()
        );
        assert!(!root.join("worklog-attempts").exists());
    }
}
