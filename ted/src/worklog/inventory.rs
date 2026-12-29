//! Diagnostic snapshot of validated local receipt metadata only. Nothing in
//! this module claims the day, contacts Radar or authorizes reconciliation.
use super::*;

pub(super) const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ROWS: usize = 1000;
const MAX_KEY: usize = 128;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryRequest {
    pub date: String,
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    pub date: String,
    pub revision: String,
    /// Existing dispatch fence from the saved draft, not refreshed authority.
    pub full_day_blocked: bool,
    pub evidence: &'static str,
    pub entries: Vec<Row>,
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub issue: String,
    pub minutes: u32,
    pub status: EntryStatus,
    pub receipt_backend: Option<&'static str>,
    pub receipt_outcome: Option<&'static str>,
    pub receipt_id: Option<String>,
    pub blocked_reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_observation_id: Option<String>,
    pub next_action: &'static str,
}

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

fn visible_id(id: &str) -> bool {
    id.parse::<u64>()
        .is_ok_and(|n| n > 0 && n.to_string() == id)
}

fn visible_blocker(value: &str) -> &'static str {
    match value {
        "ambiguous_search" => "ambiguous_search",
        "existing_marker_conflict" => "existing_marker_conflict",
        _ => "unknown_legacy",
    }
}

/// Inventory has its own bounded read. The existing send loader uses the same
/// decoder, but is intentionally unchanged. Do not expose raw serde/io
/// errors: they may include a malformed credential, comment or local path.
pub(super) fn read_snapshot(store: &Store, date: &str) -> Result<Draft> {
    store
        .path(date)
        .map_err(|_| anyhow::anyhow!("Invalid inventory date (expected YYYY-MM-DD)"))?;
    let dir = open_tree(&store.dir, false).map_err(|_| {
        anyhow::anyhow!("Worklog inventory unavailable: missing/unsafe state directory")
    })?;
    read_snapshot_from(store, date, &dir)
}

pub(super) fn read_snapshot_from(store: &Store, date: &str, dir: &Dir) -> Result<Draft> {
    store
        .path(date)
        .map_err(|_| anyhow::anyhow!("Invalid inventory date (expected YYYY-MM-DD)"))?;
    let file = optional_regular(dir, &format!("{date}.json"))
        .map_err(|_| anyhow::anyhow!("Worklog inventory unavailable: unreadable/unsafe draft"))?
        .context("No saved worklog draft")?;
    let mut text = String::new();
    file.take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| anyhow::anyhow!("Worklog inventory unavailable: invalid draft bytes"))?;
    ensure!(
        text.len() as u64 <= MAX_BYTES,
        "Worklog inventory exceeds byte limit"
    );
    let draft = store.decode_draft(date, &text).map_err(|_| {
        anyhow::anyhow!("Worklog inventory unavailable: invalid draft or receipt fence")
    })?;
    ensure!(
        draft.entries.len() <= MAX_ROWS,
        "Worklog inventory exceeds row limit"
    );
    ensure!(
        draft.entries.iter().all(|row| row.key.len() <= MAX_KEY),
        "Worklog inventory exceeds issue key limit"
    );
    Ok(draft)
}

pub fn inventory(store: &Store, date: &str) -> Result<Inventory> {
    let draft = read_snapshot(store, date)?;
    let entries = draft
        .entries
        .iter()
        .map(|entry| {
            let receipt = entry.receipt.as_ref();
            let backend = receipt.map(|r| visible_backend(&r.payload.backend));
            let outcome = receipt.map(|r| visible_outcome(&r.outcome));
            let receipt_id =
                if matches!(backend, Some("jira" | "tempo")) && outcome != Some("unknown_legacy") {
                    receipt
                        .and_then(|r| r.id.as_deref())
                        .filter(|id| visible_id(id))
                        .map(str::to_owned)
                } else {
                    None
                };
            // Uncertain rows preserve opaque legacy diagnostics, and even a known
            // outcome or a canonical numeric ID is not fresh proof of dispatch.
            let next_action = if receipt.is_some_and(|r| r.local_observation.is_some()) {
                "recorded_local_observation_review_only"
            } else {
                match (entry.status, backend, outcome) {
                    (EntryStatus::Uncertain, Some("jira"), _) => "verify_exact_jira_id_separately",
                    (EntryStatus::Uncertain | EntryStatus::Blocked, Some("tempo"), _) => {
                        "verify_exact_tempo_marker_separately"
                    }
                    (EntryStatus::Uncertain | EntryStatus::Blocked, _, _) => {
                        "blocked_no_usable_receipt"
                    }
                    (EntryStatus::Sent, Some("jira" | "tempo"), Some("confirmed" | "observed"))
                        if receipt_id.is_some() =>
                    {
                        "recorded_sent_read_only"
                    }
                    (EntryStatus::Sent, _, _) => "legacy_sent_unverified",
                    (EntryStatus::Failed, Some("jira" | "tempo"), Some("not_dispatched")) => {
                        "recorded_not_dispatched_review_only"
                    }
                    (EntryStatus::Failed, Some("jira" | "tempo"), Some("rate_limited")) => {
                        "recorded_rate_limit_review_only"
                    }
                    (EntryStatus::Failed, _, _) => "review_unknown_receipt",
                    _ => "review_saved_draft",
                }
            };
            Row {
                issue: entry.key.clone(),
                minutes: entry.minutes,
                status: entry.status,
                local_observation_id: receipt
                    .and_then(|r| r.local_observation.as_ref())
                    .map(|o| o.receipt_id.clone()),
                receipt_backend: backend,
                receipt_outcome: outcome,
                receipt_id,
                blocked_reason: receipt
                    .and_then(|r| r.blocked_reason.as_deref())
                    .map(visible_blocker),
                next_action,
            }
        })
        .collect();
    Ok(Inventory {
        date: draft.date.clone(),
        revision: draft.revision()?,
        full_day_blocked: draft.manual_recheck_required(),
        evidence: "saved_local_only_not_remote_proof_or_retry_permission",
        entries,
    })
}
