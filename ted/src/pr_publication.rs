//! Exact direct-publication preview and durable shared comment receipts.
//! All ledger operations are under the existing per-PR DraftStore claim.
use crate::{
    prs::{self, CommentPayload, Draft, DraftStore, Drafts, FileDiff},
    radar_bridge::{RadarBridge, ReadRequest, WriteRequest},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

const MAX_RECEIPTS: usize = 10_000;
const MAX_LEDGER_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Revision {
    pub head: String,
    pub target: String,
}
pub(crate) async fn revision(
    bridge: &RadarBridge<'_>,
    project: &str,
    repo: &str,
    pr: u64,
) -> Result<Revision> {
    let raw = bridge
        .read(ReadRequest::BitbucketPr { project, repo, pr })
        .await?;
    let pr_data = &raw["pull_request"];
    ensure!(
        pr_data["state"] == "OPEN"
            && pr_data["id"].as_u64() == Some(pr)
            && pr_data["toRef"]["repository"]["project"]["key"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(project))
            && pr_data["toRef"]["repository"]["slug"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(repo)),
        "PR target or open state could not be verified"
    );
    let head = pr_data["fromRef"]["latestCommit"]
        .as_str()
        .context("PR head is missing")?;
    let target = pr_data["toRef"]["latestCommit"]
        .as_str()
        .context("PR target commit is missing")?;
    let valid = |s: &str| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit());
    ensure!(
        valid(head) && valid(target),
        "PR revision is not a full commit hash"
    );
    Ok(Revision {
        head: head.into(),
        target: target.into(),
    })
}

fn digest(value: &serde_json::Value) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

#[derive(Debug, Serialize)]
pub struct PreparedComment {
    pub index: usize,
    #[serde(flatten)]
    pub payload: CommentPayload,
}

#[derive(Debug, Serialize)]
pub struct Preview {
    pub project: String,
    pub repo: String,
    pub pr: u64,
    pub head: String,
    pub target: String,
    pub indexes: Vec<usize>,
    pub comments: Vec<PreparedComment>,
    pub expected: String,
}

/// Legacy confirmed draft flags still carry useful no-replay evidence even
/// before a shared ledger existed. Match both raw and rendered identity.
pub(crate) fn published_keys(
    project: &str,
    repo: &str,
    pr: u64,
    head: &str,
    drafts: &Drafts,
    files: &[FileDiff],
) -> Result<BTreeSet<String>> {
    let mut keys = BTreeSet::new();
    for d in drafts.drafts.iter().filter(|d| d.published) {
        let identity =
            comment_identity(project, repo, pr, head, d, &prs::comment_payload(d, files))?;
        keys.extend(identity.keys().into_iter().map(str::to_owned));
    }
    Ok(keys)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare(
    project: &str,
    repo: &str,
    pr: u64,
    rev: &Revision,
    drafts: &Drafts,
    indexes: &[usize],
    files: &[FileDiff],
    ledger: &Ledger,
) -> Result<Preview> {
    ensure!(
        drafts.head == rev.head,
        "PR draft head changed; review the new commit before publishing"
    );
    ensure!(
        !indexes.is_empty() && indexes.len() <= 100,
        "Select between 1 and 100 drafts"
    );
    let mut canonical = indexes.to_vec();
    canonical.sort_unstable();
    canonical.dedup();
    ensure!(canonical.len() == indexes.len(), "Duplicate draft indexes");
    let mut comments = Vec::with_capacity(canonical.len());
    let mut distinct = BTreeSet::new();
    let published = published_keys(project, repo, pr, &rev.head, drafts, files)?;
    for &index in &canonical {
        let d = drafts
            .drafts
            .get(index)
            .context("Selected draft index is missing")?;
        ensure!(!d.published, "Selected draft is already published");
        let payload = prs::comment_payload(d, files);
        WriteRequest::BitbucketComment {
            project,
            repo,
            pr,
            text: &payload.text,
            path: &payload.path,
            line: payload.line,
            line_type: &payload.line_type,
        }
        .validate()?;
        let identity = comment_identity(project, repo, pr, &rev.head, d, &payload)?;
        for key in identity.keys() {
            ensure!(
                !published.contains(key),
                "An identical comment is already published"
            );
            ensure!(
                distinct.insert(key.to_owned()),
                "Identical selected comments cannot be sent twice"
            );
        }
        ledger.ensure_unattempted(&identity)?;
        comments.push(PreparedComment { index, payload });
    }
    ledger.ensure_capacity(distinct.len())?;
    // Full ordered draft set (including published rows), canonical selection,
    // actual rendered bodies/anchors, exact source AND target commit.
    let expected = digest(&json!([
        "ted-direct-publication-v1",
        project,
        repo,
        pr,
        rev,
        drafts,
        canonical,
        comments
    ]))?;
    Ok(Preview {
        project: project.into(),
        repo: repo.into(),
        pr,
        head: rev.head.clone(),
        target: rev.target.clone(),
        indexes: canonical,
        comments,
        expected,
    })
}

/// Two identities: the original draft (ignoring mutable index), and the
/// actual remote payload. Distinct drafts may downgrade to the same general
/// PR comment; either match must block a previous attempted send.
pub(crate) struct CommentIdentity {
    draft: String,
    payload: String,
}
impl CommentIdentity {
    pub fn keys(&self) -> [&str; 2] {
        [&self.draft, &self.payload]
    }
}
pub(crate) fn comment_identity(
    project: &str,
    repo: &str,
    pr: u64,
    head: &str,
    d: &Draft,
    payload: &CommentPayload,
) -> Result<CommentIdentity> {
    let p = project.to_ascii_lowercase();
    let r = repo.to_ascii_lowercase();
    Ok(CommentIdentity {
        draft: digest(&json!([
            "ted-comment-draft-v1",
            p,
            r,
            pr,
            head,
            d.severity,
            d.path,
            d.line,
            d.text
        ]))?,
        payload: digest(&json!(["ted-comment-payload-v1", p, r, pr, head, payload]))?,
    })
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Attempted,
    Confirmed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    status: Status,
    approval: Option<String>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    receipts: BTreeMap<String, Receipt>,
}

pub(crate) struct Ledger {
    path: PathBuf,
    record: Record,
}

impl Ledger {
    pub fn load(store: &DraftStore, project: &str, repo: &str, pr: u64) -> Result<Self> {
        let path = store.publication_ledger_path(project, repo, pr)?;
        let record = match std::fs::symlink_metadata(&path) {
            Ok(meta) => {
                ensure!(
                    meta.is_file() && meta.len() <= MAX_LEDGER_BYTES,
                    "Invalid/oversized publication receipt ledger"
                );
                serde_json::from_slice::<Record>(&std::fs::read(&path)?)
                    .context("Publication receipt ledger invalid; reconcile before sending")?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Record::default(),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            record.receipts.len() <= MAX_RECEIPTS
                && record
                    .receipts
                    .keys()
                    .all(|k| k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit())),
            "Publication receipt ledger identity invalid; reconcile before sending"
        );
        Ok(Self { path, record })
    }
    fn save(&self) -> Result<()> {
        let bytes = serde_json::to_vec(&self.record)?;
        ensure!(
            bytes.len() as u64 <= MAX_LEDGER_BYTES,
            "Publication receipt ledger full"
        );
        let tmp = self.path.with_extension("tmp");
        match std::fs::symlink_metadata(&tmp) {
            Ok(meta) if !meta.is_file() => {
                anyhow::bail!("Invalid publication receipt temporary file")
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        crate::review_task::write_atomic(&self.path, &bytes)
    }
    pub fn ensure_capacity(&self, count: usize) -> Result<()> {
        ensure!(
            self.record.receipts.len().saturating_add(count) <= MAX_RECEIPTS,
            "Publication receipt ledger full; do not discard send evidence"
        );
        Ok(())
    }
    pub fn ensure_unattempted(&self, identity: &CommentIdentity) -> Result<()> {
        for key in identity.keys() {
            match self.record.receipts.get(key).map(|r| r.status) {
                Some(Status::Attempted) => anyhow::bail!(
                    "Comment may already have been sent; reconcile in Bitbucket, do not retry this exact draft"
                ),
                Some(Status::Confirmed) => anyhow::bail!(
                    "This exact PR/head comment was already confirmed; do not send again"
                ),
                None => {}
            }
        }
        Ok(())
    }
    /// Only new ledger-backed queue attempts can be distinguished from
    /// legacy uncertain cards after the user reconciles/rejects the card.
    pub fn covers_approval(&self, id: &str) -> bool {
        self.record
            .receipts
            .values()
            .any(|r| r.approval.as_deref() == Some(id))
    }
    pub fn mark_attempt(
        &mut self,
        identity: &CommentIdentity,
        approval: Option<&str>,
    ) -> Result<()> {
        self.ensure_unattempted(identity)?;
        self.ensure_capacity(identity.keys().len())?;
        for key in identity.keys() {
            self.record.receipts.insert(
                key.into(),
                Receipt {
                    status: Status::Attempted,
                    approval: approval.map(str::to_owned),
                },
            );
        }
        self.save()
    }
    pub fn mark_confirmed(&mut self, identity: &CommentIdentity) -> Result<()> {
        for key in identity.keys() {
            ensure!(
                self.record.receipts.get(key).map(|r| r.status) == Some(Status::Attempted),
                "Missing publication attempt receipt"
            );
        }
        for key in identity.keys() {
            self.record
                .receipts
                .get_mut(key)
                .context("Missing comment attempt")?
                .status = Status::Confirmed;
        }
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn draft(path: &str) -> Draft {
        Draft {
            severity: "Öneri".into(),
            path: path.into(),
            line: 2,
            text: "same body".into(),
            published: false,
        }
    }
    #[test]
    fn attempt_is_durable_and_identical_downgraded_payload_blocks_other_draft() {
        let tmp = tempfile::tempdir().unwrap();
        let store = DraftStore::new(tmp.path());
        let _claim = store.try_lock("P", "r", 1).unwrap().unwrap();
        let head = "a".repeat(40);
        let a = draft("absent/a");
        let b = draft("absent/b");
        let ia = comment_identity("P", "r", 1, &head, &a, &prs::comment_payload(&a, &[])).unwrap();
        let ib = comment_identity("p", "R", 1, &head, &b, &prs::comment_payload(&b, &[])).unwrap();
        assert_ne!(ia.draft, ib.draft);
        assert_eq!(ia.payload, ib.payload);
        let mut ledger = Ledger::load(&store, "P", "r", 1).unwrap();
        ledger.mark_attempt(&ia, Some("queue-card")).unwrap();
        drop(ledger);
        let mut reopened = Ledger::load(&store, "p", "R", 1).unwrap();
        assert!(reopened.covers_approval("queue-card"));
        assert!(
            reopened
                .ensure_unattempted(&ib)
                .unwrap_err()
                .to_string()
                .contains("may already")
        );
        reopened.mark_confirmed(&ia).unwrap();
        assert!(
            Ledger::load(&store, "P", "r", 1)
                .unwrap()
                .ensure_unattempted(&ib)
                .unwrap_err()
                .to_string()
                .contains("already confirmed")
        );
        // Corrupt ledger fails closed rather than treating as a fresh store.
        std::fs::write(
            store.publication_ledger_path("P", "r", 1).unwrap(),
            "not-json",
        )
        .unwrap();
        assert!(Ledger::load(&store, "P", "r", 1).is_err());
    }
    #[test]
    fn legacy_confirmed_draft_evidence_survives_same_head_edit_and_blocks_duplicate() {
        let tmp = tempfile::tempdir().unwrap();
        let store = DraftStore::new(tmp.path());
        let head = "a".repeat(40);
        let mut confirmed = draft("old/path");
        confirmed.published = true;
        let mut duplicate = confirmed.clone();
        duplicate.published = false;
        let old = Drafts {
            head: head.clone(),
            drafts: vec![confirmed.clone(), duplicate],
        };
        store.save("P", "r", 1, &old).unwrap();
        let ledger = Ledger::load(&store, "P", "r", 1).unwrap();
        let rev = Revision {
            head: head.clone(),
            target: "b".repeat(40),
        };
        assert!(
            prepare("P", "r", 1, &rev, &old, &[1], &[], &ledger)
                .unwrap_err()
                .to_string()
                .contains("already published")
        );
        let different = draft("new/path");
        let incoming = Drafts {
            head,
            drafts: vec![different],
        };
        let saved = store.save_from_screen("P", "r", 1, &incoming).unwrap();
        assert!(
            saved
                .drafts
                .iter()
                .any(|d| d.published && d.path == confirmed.path)
        );
        assert_eq!(saved.drafts.len(), 2);
    }
    #[cfg(unix)]
    #[test]
    fn symlinked_draft_or_ledger_is_refused() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let store = DraftStore::new(tmp.path());
        let _claim = store.try_lock("P", "r", 1).unwrap().unwrap();
        let outside = tmp.path().join("outside.json");
        std::fs::write(&outside, r#"{"receipts":{}}"#).unwrap();
        symlink(
            &outside,
            store.publication_ledger_path("P", "r", 1).unwrap(),
        )
        .unwrap();
        assert!(Ledger::load(&store, "P", "r", 1).is_err());
        let drafts = tmp.path().join("reviews/P__r__1.json");
        symlink(&outside, &drafts).unwrap();
        assert!(store.load("P", "r", 1).is_err());
        assert!(store.save("P", "r", 1, &Drafts::default()).is_err());
        let bad_lock = tmp.path().join("reviews/p__r__2.lock");
        symlink(&outside, bad_lock).unwrap();
        assert!(store.try_lock("P", "r", 2).is_err());
        let bad_tmp = tmp.path().join("reviews/P__r__3.tmp");
        symlink(&outside, bad_tmp).unwrap();
        assert!(store.save("P", "r", 3, &Drafts::default()).is_err());
        assert_eq!(
            std::fs::read_to_string(outside).unwrap(),
            r#"{"receipts":{}}"#
        );
    }
}
