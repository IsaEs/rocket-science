//! One exact checked manual/automatic approval contract. Every TED approval
//! holds the same cross-process gate claim; durable receipts precede dispatch.
use crate::{
    file_lock::FileLock,
    radar_bridge::{RadarBridge, ReadRequest, WriteRequest},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};

const MAX_RECEIPTS: usize = 10_000;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub project: String,
    pub repo: String,
    pub pr: u64,
    pub actor: String,
    pub source: String,
    pub target: String,
    pub from: String,
    pub to: String,
}
impl Identity {
    pub fn from_pr(p: &str, r: &str, id: u64, actor: &str, pr: &Value) -> Result<Self> {
        let val = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let out = Self {
            project: val(&pr["toRef"]["repository"]["project"]["key"]),
            repo: val(&pr["toRef"]["repository"]["slug"]),
            pr: id,
            actor: actor.to_ascii_lowercase(),
            source: val(&pr["fromRef"]["latestCommit"]),
            target: val(&pr["toRef"]["latestCommit"]),
            from: val(&pr["fromRef"]["displayId"]),
            to: val(&pr["toRef"]["displayId"]),
        };
        ensure!(
            pr["id"].as_u64() == Some(id)
                && pr["toRef"]["repository"]["project"]["key"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(p))
                && pr["toRef"]["repository"]["slug"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(r)),
            "PR identity cannot be verified"
        );
        out.request(true, true).validate()?;
        Ok(out)
    }
    fn request(&self, manual: bool, preview: bool) -> WriteRequest<'_> {
        WriteRequest::BitbucketApproveChecked {
            project: &self.project,
            repo: &self.repo,
            pr: self.pr,
            user_slug: &self.actor,
            source: &self.source,
            target: &self.target,
            from: &self.from,
            to: &self.to,
            manual,
            preview,
        }
    }
    pub async fn fresh(
        bridge: &RadarBridge<'_>,
        p: &str,
        r: &str,
        id: u64,
        actor: &str,
    ) -> Result<Self> {
        let raw = bridge
            .read(ReadRequest::BitbucketPr {
                project: p,
                repo: r,
                pr: id,
            })
            .await?;
        Self::from_pr(p, r, id, actor, &raw["pull_request"])
    }
    fn same_pr_actor(&self, other: &Self) -> bool {
        self.project.eq_ignore_ascii_case(&other.project)
            && self.repo.eq_ignore_ascii_case(&other.repo)
            && self.pr == other.pr
            && self.actor == other.actor
    }
    fn check_report(&self, r: &Value, manual: bool, preview: bool) -> Result<()> {
        ensure!(
            r["exact_contract"] == 1
                && r["project"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&self.project))
                && r["repo"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&self.repo))
                && r["pr"] == self.pr
                && r["user_slug"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&self.actor))
                && r["source_commit"] == self.source
                && r["target_commit"] == self.target
                && r["from"] == self.from
                && r["to"] == self.to
                && r["mode"] == if manual { "manual" } else { "automatic" }
                && r["dry_run"] == preview
                && r["eligible"].is_boolean()
                && r["approved"].is_boolean()
                && r["dispatched"].is_boolean()
                && r["revision_verified"].is_boolean()
                && r["validation"]["already_approved"].is_boolean()
                && r["validation"]["checks"].is_array()
                && (!preview || r["dispatched"] == false),
            "Radar exact approval contract mismatch; update Radar, no fallback"
        );
        if r["dispatched"] == false {
            ensure!(
                r.get("result").is_none()
                    && (r["approved"] == false || r["validation"]["already_approved"] == true)
                    && (r["revision_verified"] == false || r["approved"] == true),
                "Contradictory no-dispatch receipt; reconcile in Bitbucket"
            );
        } else {
            let user = &r["result"]["user"];
            ensure!(
                !preview
                    && r["approved"] == true
                    && r["eligible"] == true
                    && r["validation"]["already_approved"] == false
                    && user["slug"]
                        .as_str()
                        .or_else(|| user["name"].as_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case(&self.actor))
                    && r["result"]["status"] == "APPROVED"
                    && r["result"]
                        .get("approved")
                        .is_none_or(|a| a.as_bool() == Some(true))
                    && match r["result"].get("lastReviewedCommit") {
                        None | Some(Value::Null) => true,
                        Some(Value::String(s)) => s == &self.source,
                        _ => false,
                    }
                    && r["revision_verified"]
                        == (r["result"]["lastReviewedCommit"].as_str() == Some(&self.source)),
                "Radar write receipt is ambiguous; reconcile in Bitbucket"
            );
        }
        Ok(())
    }
}

fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
#[derive(Debug, Serialize)]
pub struct Preview {
    pub identity: Identity,
    pub validation: Value,
    pub eligible: bool,
    pub already_approved: bool,
    pub revision_verified: bool,
    pub expected: String,
    /// Explanation of the checked outcome, not used as an authorization token.
    pub message: Option<String>,
}
pub async fn preview(
    bridge: &RadarBridge<'_>,
    identity: Identity,
    manual: bool,
) -> Result<Preview> {
    let report = bridge
        .approve_checked(identity.request(manual, true))
        .await?;
    identity.check_report(&report, manual, true)?;
    let validation = report["validation"].clone();
    let eligible = report["eligible"] == true;
    let already_approved = report["approved"] == true;
    let revision_verified = report["revision_verified"] == true;
    let expected = digest(
        &json!({"version":1,"identity":identity,"manual":manual,"validation":validation,"eligible":eligible,"already":already_approved,"revision_verified":revision_verified}),
    )?;
    Ok(Preview {
        identity,
        validation,
        eligible,
        already_approved,
        revision_verified,
        expected,
        message: report["message"].as_str().map(str::to_owned),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveRequest {
    pub expected: String,
    pub confirmed: bool,
}

pub(crate) fn regular_or_missing(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => ensure!(m.is_file(), "Invalid approval state file"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
pub struct GateClaim {
    _lock: FileLock,
    state_dir: PathBuf,
}

pub fn claim(state_dir: &Path) -> Result<GateClaim> {
    let lock = state_dir.join("pr-gate.lock");
    regular_or_missing(&lock)?;
    Ok(GateClaim {
        _lock: FileLock::try_acquire(&lock)?
            .context("PR approval gate busy; retry after current check")?,
        state_dir: state_dir.to_owned(),
    })
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Attempted,
    Confirmed,
    NotDispatched,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    identity: Identity,
    manual: bool,
    status: Status,
}
#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Records {
    receipts: BTreeMap<String, Receipt>,
}

struct Ledger {
    path: PathBuf,
    records: Records,
}
impl Ledger {
    fn load(state_dir: &Path) -> Result<Self> {
        let path = state_dir.join("pr-approval-receipts.json");
        regular_or_missing(&path)?;
        let records = if path.exists() {
            ensure!(
                path.metadata()?.len() <= MAX_BYTES,
                "Approval receipt ledger too large"
            );
            serde_json::from_slice::<Records>(&std::fs::read(&path)?)?
        } else {
            Records::default()
        };
        ensure!(
            records.receipts.len() <= MAX_RECEIPTS,
            "Approval receipt ledger full"
        );
        for (key, receipt) in &records.receipts {
            ensure!(
                *key == digest(&receipt.identity)?,
                "Approval receipt identity corrupted"
            );
        }
        Ok(Self { path, records })
    }
    fn permit(&self, identity: &Identity) -> Result<()> {
        for receipt in self
            .records
            .receipts
            .values()
            .filter(|r| r.identity.same_pr_actor(identity))
        {
            ensure!(
                receipt.status != Status::Attempted,
                "Previous approval dispatch is uncertain; reconcile in Bitbucket, no replay even after head change"
            );
            ensure!(
                receipt.status != Status::Confirmed
                    || !receipt
                        .identity
                        .source
                        .eq_ignore_ascii_case(&identity.source),
                "TED already dispatched an approval for this source; no replay"
            );
        }
        Ok(())
    }
    fn record(&mut self, identity: &Identity, manual: bool, status: Status) -> Result<()> {
        let key = digest(identity)?;
        ensure!(
            self.records.receipts.len() < MAX_RECEIPTS || self.records.receipts.contains_key(&key),
            "Approval receipt ledger full"
        );
        self.records.receipts.insert(
            key,
            Receipt {
                identity: identity.clone(),
                manual,
                status,
            },
        );
        let bytes = serde_json::to_vec(&self.records)?;
        ensure!(
            (bytes.len() as u64) <= MAX_BYTES,
            "Approval receipt ledger too large"
        );
        let tmp = self.path.with_extension("tmp");
        regular_or_missing(&tmp)?;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &self.path)?;
        // On Unix sync the containing directory as well. On Windows atomic
        // rename plus file sync protects process crashes; no broader power-loss
        // guarantee is claimed.
        #[cfg(unix)]
        std::fs::File::open(self.path.parent().context("Missing receipt directory")?)?
            .sync_all()?;
        Ok(())
    }
}
pub(crate) fn permit_locked(claim: &GateClaim, identity: &Identity) -> Result<()> {
    Ledger::load(&claim.state_dir)?.permit(identity)
}

/// Caller owns the common gate claim: no manual/auto overlap, including CLI.
pub(crate) async fn apply_locked(
    bridge: &RadarBridge<'_>,
    claim: &GateClaim,
    identity: &Identity,
    manual: bool,
    auto_window: Option<&crate::pr_gate::PrGateConfig>,
) -> Result<Value> {
    let mut ledger = Ledger::load(&claim.state_dir)?;
    ledger.permit(identity)?;
    if !manual {
        auto_window
            .context("Automatic approval requires a time window")?
            .require_allowed_now()?;
    }
    ledger.record(identity, manual, Status::Attempted)?;
    // Ledger I/O may cross midnight. Recheck immediately before dispatch,
    // record an explicit no-dispatch receipt, and never interrupt an in-flight write.
    if !manual
        && let Err(err) = auto_window
            .context("Automatic approval requires a time window")?
            .require_allowed_now()
    {
        ledger.record(identity, manual, Status::NotDispatched)?;
        return Err(err);
    }
    let report = bridge
        .approve_checked(identity.request(manual, false))
        .await
        .context("Approval dispatch may have occurred; reconcile in Bitbucket, do not retry")?;
    identity
        .check_report(&report, manual, false)
        .context("Approval dispatch may have occurred; reconcile in Bitbucket, do not retry")?;
    let status = if report["dispatched"] == true {
        Status::Confirmed
    } else {
        Status::NotDispatched
    };
    ledger
        .record(identity, manual, status)
        .context("Approval receipt save failed; attempt remains blocked, reconcile in Bitbucket")?;
    Ok(report)
}
/// Read-only preflight, and early report of durable replay blockers.
pub async fn manual_preview(
    bridge: &RadarBridge<'_>,
    state_dir: &Path,
    p: &str,
    r: &str,
    id: u64,
    actor: &str,
) -> Result<Preview> {
    let _claim = claim(state_dir)?;
    let identity = Identity::fresh(bridge, p, r, id, actor).await?;
    Ledger::load(state_dir)?.permit(&identity)?;
    preview(bridge, identity, true).await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id() -> Identity {
        Identity {
            project: "DEMO".into(),
            repo: "svc".into(),
            pr: 42,
            actor: "me".into(),
            source: "a".repeat(40),
            target: "b".repeat(40),
            from: "feature/x".into(),
            to: "main".into(),
        }
    }
    #[test]
    fn contradictory_no_dispatch_receipt_denied_and_uncertainty_is_not_replayed() {
        let identity = id();
        let mut report = json!({"exact_contract":1,"project":"DEMO","repo":"svc","pr":42,"user_slug":"me","source_commit":identity.source,"target_commit":identity.target,"from":identity.from,"to":identity.to,"mode":"manual","dry_run":false,"eligible":true,"approved":false,"dispatched":false,"revision_verified":false,"validation":{"already_approved":false,"checks":[]}});
        identity.check_report(&report, true, false).unwrap();
        report["result"] = json!({"status":"APPROVED","user":{"slug":"me"}});
        assert!(identity.check_report(&report, true, false).is_err());
        report["dispatched"] = json!(true);
        report["approved"] = json!(true);
        identity.check_report(&report, true, false).unwrap();
        assert_eq!(report["revision_verified"], false);
        let root = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::load(root.path()).unwrap();
        ledger.record(&identity, true, Status::Attempted).unwrap();
        drop(ledger);
        let ledger = Ledger::load(root.path()).unwrap();
        let mut alias = identity.clone();
        alias.project = "demo".into();
        alias.source = "c".repeat(40);
        assert!(ledger.permit(&alias).is_err());
    }
}
