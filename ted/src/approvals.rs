//! Approval queue: outward actions prepared by a workflow wait here until the
//! person approves or rejects them. `<state_dir>/approvals/<id>.json`.
//!
//! A `bitbucket_review` approval points at the PR's drafts in the existing
//! draft store, so the PR screen can still edit them; approving publishes the
//! unpublished drafts as PR comments.

use crate::{
    prs::{Draft, DraftStore, Drafts},
    radar_bridge::RadarBridge,
    review_memory::Memory,
    review_task::write_atomic,
    workflow_agent::Findings,
    workflow_run::{RunStatus, RunStore},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    /// Claimed by one send; nothing else may edit or send it while the write is in flight.
    Sending,
    Sent,
    Rejected,
    Failed,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Approval {
    pub id: String,
    pub kind: String,
    pub mode: String,
    pub status: Status,
    pub run_id: String,
    pub project: String,
    pub repo: String,
    pub pr: u64,
    pub head: String,
    pub summary: String,
    pub risk_level: String,
    pub suggested_action: String,
    #[serde(default)]
    pub jira_reply_draft: Option<String>,
    pub drafts: usize,
    /// `auto_with_undo`: when the runner sends it unless it is rejected first.
    #[serde(default)]
    pub send_at: Option<String>,
    /// `jira_comment`: the issue and the comment text (editable in the file before sending).
    #[serde(default)]
    pub issue: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    /// Hash of exactly what a send would write (PR head + unpublished drafts, or issue + text).
    /// A send, held or not, refuses when what is stored no longer matches it.
    #[serde(default)]
    pub snapshot: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub error: Option<String>,
}

/// What the person changed before sending.
#[derive(Debug, Default, Deserialize)]
pub struct Edit {
    /// The fingerprint the person saw; a changed approval refuses the edit.
    #[serde(default)]
    pub expected: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub drafts: Vec<DraftEdit>,
}

#[derive(Debug, Deserialize)]
pub struct DraftEdit {
    pub index: usize,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub delete: bool,
}

/// One claim, edit or reject at a time in this process; the `Sending` status covers the write.
static CLAIM: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn claim_lock() -> std::sync::MutexGuard<'static, ()> {
    CLAIM.lock().unwrap_or_else(|e| e.into_inner())
}

/// Fingerprint of what sending `a` would write right now.
fn fingerprint(a: &Approval, drafts: &Drafts) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let mut put = |s: &str| {
        h.update(s.len().to_le_bytes());
        h.update(s.as_bytes());
    };
    put(&a.kind);
    put(&a.project);
    put(&a.repo);
    put(&a.pr.to_string());
    put(&a.head);
    put(a.issue.as_deref().unwrap_or(""));
    put(a.text.as_deref().unwrap_or(""));
    for d in drafts.drafts.iter().filter(|d| !d.published) {
        put(&d.severity);
        put(&d.path);
        put(&d.line.to_string());
        put(&d.text);
    }
    h.finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub const KINDS: [&str; 2] = ["bitbucket_review", "jira_comment"];
pub const MODES: [&str; 2] = ["draft", "auto_with_undo"];
/// `auto_with_undo` holds the send this long; cancel (reject) before then.
pub const DEFAULT_HOLD_SECONDS: u64 = 300;

pub struct Store {
    root: PathBuf,
    state_dir: PathBuf,
}

fn severity(s: &str) -> &'static str {
    match s {
        "error" => "Önemli",
        "warn" => "Öneri",
        _ => "Not",
    }
}

impl Store {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            root: state_dir.join("approvals"),
            state_dir: state_dir.to_path_buf(),
        }
    }

    fn path(&self, id: &str) -> Result<PathBuf> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            bail!("Invalid approval id");
        }
        Ok(self.root.join(format!("{id}.json")))
    }

    fn save(&self, a: &Approval) -> Result<()> {
        write_atomic(&self.path(&a.id)?, &serde_json::to_vec_pretty(a)?)
    }

    pub fn load(&self, id: &str) -> Result<Approval> {
        let path = self.path(id)?;
        let text = fs::read_to_string(&path).with_context(|| format!("Approval {id} not found"))?;
        serde_json::from_str(&text).with_context(|| format!("Invalid {}", path.display()))
    }

    /// Newest first.
    pub fn list(&self) -> Result<Vec<Approval>> {
        let mut all = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.root) {
            for e in entries.flatten() {
                if let Some(id) = e.file_name().to_str().and_then(|n| n.strip_suffix(".json"))
                    && let Ok(a) = self.load(id)
                {
                    all.push(a);
                }
            }
        }
        all.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        Ok(all)
    }

    /// Stores the agent's findings as PR drafts and queues one approval for them.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_pr_review(
        &self,
        run_id: &str,
        project: &str,
        repo: &str,
        pr: u64,
        head: &str,
        findings: &Findings,
        mode: &str,
        hold_seconds: Option<u64>,
    ) -> Result<Approval> {
        if !MODES.contains(&mode) {
            bail!("Unknown approval mode {mode:?} (use draft or auto_with_undo)");
        }
        let hold = hold_seconds.unwrap_or(DEFAULT_HOLD_SECONDS);
        if !(30..=3600).contains(&hold) {
            bail!("hold_seconds must be between 30 and 3600");
        }
        let drafts = DraftStore::new(&self.state_dir);
        let existing = drafts.load(project, repo, pr)?;
        // Same head: keep what was already sent; a new head starts fresh.
        let mut all = if existing.head == head {
            existing
                .drafts
                .into_iter()
                .filter(|d| d.published)
                .collect()
        } else {
            Vec::new()
        };
        let new: Vec<Draft> = findings
            .findings
            .iter()
            .map(|f| Draft {
                severity: severity(&f.severity).into(),
                path: f.file.clone(),
                line: f.line,
                text: f.comment.trim().to_string(),
                published: false,
            })
            .collect();
        if let Err(err) = Memory::new(&self.state_dir).record_originals(project, repo, pr, &new) {
            eprintln!("Review memory not updated: {err:#}");
        }
        let count = new.len();
        all.extend(new);
        drafts.save(
            project,
            repo,
            pr,
            &Drafts {
                head: head.into(),
                drafts: all,
            },
        )?;
        let now = chrono::Local::now().to_rfc3339();
        let mut a = Approval {
            id: format!(
                "{}-{}",
                chrono::Local::now().format("%Y%m%d-%H%M%S"),
                &crate::agent_run::new_uuid()[..8]
            ),
            kind: "bitbucket_review".into(),
            mode: mode.into(),
            status: Status::Pending,
            run_id: run_id.into(),
            project: project.into(),
            repo: repo.into(),
            pr,
            head: head.into(),
            summary: findings.summary.clone(),
            risk_level: findings.risk_level.clone(),
            suggested_action: findings.suggested_action.clone(),
            jira_reply_draft: findings.jira_reply_draft.clone(),
            drafts: count,
            send_at: (mode == "auto_with_undo").then(|| {
                (chrono::Local::now()
                    + chrono::Duration::seconds(i64::try_from(hold).unwrap_or(300)))
                .to_rfc3339()
            }),
            issue: None,
            text: None,
            snapshot: None,
            created_at: now.clone(),
            updated_at: now,
            error: None,
        };
        self.seal(&mut a)?;
        self.save(&a)?;
        Ok(a)
    }

    /// Queues the agent's Jira reply as its own approval; sending it comments on `issue`.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_jira_comment(
        &self,
        run_id: &str,
        issue: &str,
        text: &str,
        findings: &Findings,
        mode: &str,
        hold_seconds: Option<u64>,
    ) -> Result<Approval> {
        if !MODES.contains(&mode) {
            bail!("Unknown approval mode {mode:?} (use draft or auto_with_undo)");
        }
        let hold = hold_seconds.unwrap_or(DEFAULT_HOLD_SECONDS);
        if !(30..=3600).contains(&hold) {
            bail!("hold_seconds must be between 30 and 3600");
        }
        if text.trim().is_empty() {
            bail!("Jira comment text is empty");
        }
        let now = chrono::Local::now().to_rfc3339();
        let mut a = Approval {
            id: format!(
                "{}-{}",
                chrono::Local::now().format("%Y%m%d-%H%M%S"),
                &crate::agent_run::new_uuid()[..8]
            ),
            kind: "jira_comment".into(),
            mode: mode.into(),
            status: Status::Pending,
            run_id: run_id.into(),
            project: String::new(),
            repo: String::new(),
            pr: 0,
            head: String::new(),
            summary: findings.summary.clone(),
            risk_level: findings.risk_level.clone(),
            suggested_action: findings.suggested_action.clone(),
            jira_reply_draft: None,
            drafts: 0,
            send_at: (mode == "auto_with_undo").then(|| {
                (chrono::Local::now()
                    + chrono::Duration::seconds(i64::try_from(hold).unwrap_or(300)))
                .to_rfc3339()
            }),
            issue: Some(issue.into()),
            text: Some(text.trim().into()),
            snapshot: None,
            created_at: now.clone(),
            updated_at: now,
            error: None,
        };
        self.seal(&mut a)?;
        self.save(&a)?;
        Ok(a)
    }

    /// Records the fingerprint of what this approval would send.
    fn seal(&self, a: &mut Approval) -> Result<()> {
        let drafts = self.drafts_for(a)?;
        a.snapshot = Some(fingerprint(a, &drafts));
        Ok(())
    }

    /// Pending `auto_with_undo` approvals whose hold has passed.
    pub fn due(&self, now: chrono::DateTime<chrono::Local>) -> Vec<Approval> {
        self.list()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a.status == Status::Pending)
            .filter(|a| {
                a.send_at
                    .as_deref()
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    .is_some_and(|t| t <= now)
            })
            .collect()
    }

    /// The PR drafts an approval stands for (none for a Jira comment).
    pub fn drafts_for(&self, a: &Approval) -> Result<Drafts> {
        if a.kind == "jira_comment" {
            return Ok(Drafts::default());
        }
        DraftStore::new(&self.state_dir).load(&a.project, &a.repo, a.pr)
    }

    /// Edits what a pending approval will send: the Jira comment text, and/or the unpublished PR
    /// drafts (new text or deletion, by index). Nothing is sent. Published drafts stay as they are.
    pub fn edit(&self, id: &str, edit: &Edit) -> Result<Approval> {
        let _claim = claim_lock();
        let mut a = self.load(id)?;
        if a.status != Status::Pending && a.status != Status::Failed {
            bail!("Approval {id} is already {:?}", a.status);
        }
        if let Some(expected) = &edit.expected
            && a.snapshot.as_deref() != Some(expected.as_str())
        {
            bail!("Approval {id} changed since you opened it; reload and check it again");
        }
        if let Some(text) = &edit.text {
            if a.kind != "jira_comment" {
                bail!("Only a Jira comment has a text; edit the PR drafts instead");
            }
            if text.trim().is_empty() {
                bail!("Jira comment text is empty");
            }
            a.text = Some(text.trim().into());
        }
        if !edit.drafts.is_empty() {
            if a.kind == "jira_comment" {
                bail!("A Jira comment has no PR drafts");
            }
            let store = DraftStore::new(&self.state_dir);
            let mut drafts = store.load(&a.project, &a.repo, a.pr)?;
            let mut remove = Vec::new();
            for e in &edit.drafts {
                let Some(d) = drafts.drafts.get_mut(e.index) else {
                    bail!("Draft {} does not exist", e.index);
                };
                if d.published {
                    bail!("Draft {} is already published", e.index);
                }
                if e.delete {
                    remove.push(e.index);
                } else if let Some(text) = &e.text {
                    if text.trim().is_empty() {
                        bail!("Draft {} is empty; delete it instead", e.index);
                    }
                    d.text = text.trim().into();
                }
            }
            remove.sort_unstable();
            remove.dedup();
            for i in remove.into_iter().rev() {
                drafts.drafts.remove(i);
            }
            if drafts.drafts.iter().all(|d| d.published) {
                bail!("That would delete every draft; reject the approval instead");
            }
            store.save(&a.project, &a.repo, a.pr, &drafts)?;
            a.drafts = drafts.drafts.iter().filter(|d| !d.published).count();
        }
        a.updated_at = chrono::Local::now().to_rfc3339();
        // A new text is a new preview: an older Send (or hold) that saw the old one is refused.
        self.seal(&mut a)?;
        self.save(&a)?;
        Ok(a)
    }

    pub fn reject(&self, id: &str) -> Result<Approval> {
        let _claim = claim_lock();
        let mut a = self.load(id)?;
        if a.status == Status::Sending {
            bail!("Approval {id} is being sent right now");
        }
        if a.status != Status::Pending && a.status != Status::Failed {
            bail!("Approval {id} is already {:?}", a.status);
        }
        a.status = Status::Rejected;
        a.updated_at = chrono::Local::now().to_rfc3339();
        self.save(&a)?;
        self.finish_run(&a, "approval rejected");
        Ok(a)
    }

    /// Sends what the approval stands for (the only outward write): a Jira comment, or the PR's
    /// unpublished drafts as comments.
    pub async fn approve(&self, bridge: &RadarBridge<'_>, id: &str) -> Result<Approval> {
        self.approve_checked(bridge, id, None).await
    }

    /// Like `approve`, but when `expected` is given (the fingerprint the person saw) a changed
    /// approval is refused. The approval is claimed (`Sending`) before anything is written, so a
    /// second send, an edit or a reject cannot interleave; a send that cannot proceed (changed
    /// text, new PR commit, radar error) ends as `Failed` with zero or partial writes recorded.
    pub async fn approve_checked(
        &self,
        bridge: &RadarBridge<'_>,
        id: &str,
        expected: Option<&str>,
    ) -> Result<Approval> {
        let mut a = {
            let _claim = claim_lock();
            let mut a = self.load(id)?;
            if a.status != Status::Pending && a.status != Status::Failed {
                bail!("Approval {id} is already {:?}", a.status);
            }
            if let Some(expected) = expected
                && a.snapshot.as_deref() != Some(expected)
            {
                bail!("Approval {id} changed since you opened it; reload and check it again");
            }
            let drafts = self.drafts_for(&a)?;
            if let Some(stored) = &a.snapshot
                && *stored != fingerprint(&a, &drafts)
            {
                bail!(
                    "Approval {id} changed after it was prepared (drafts edited elsewhere); reload and check it again"
                );
            }
            a.status = Status::Sending;
            a.updated_at = chrono::Local::now().to_rfc3339();
            self.save(&a)?;
            a
        };
        let result = self.send(bridge, &a).await;
        a.updated_at = chrono::Local::now().to_rfc3339();
        match result {
            Ok(()) => {
                a.status = Status::Sent;
                a.error = None;
            }
            Err(e) => {
                a.status = Status::Failed;
                a.error = Some(format!("{e:#}"));
            }
        }
        if a.status == Status::Sent {
            a.drafts = 0;
        } else if a.kind != "jira_comment" {
            a.drafts = self
                .drafts_for(&a)
                .map(|d| d.drafts.iter().filter(|d| !d.published).count())
                .unwrap_or(a.drafts);
        }
        {
            let _claim = claim_lock();
            if a.status == Status::Failed {
                // What is left to send changed (some comments went out); a retry checks it anew.
                let _ = self.seal(&mut a);
            }
            self.save(&a)?;
        }
        self.finish_run(&a, "approval sent");
        Ok(a)
    }

    async fn send(&self, bridge: &RadarBridge<'_>, a: &Approval) -> Result<()> {
        if a.kind == "jira_comment" {
            let (Some(issue), Some(text)) = (a.issue.as_deref(), a.text.as_deref()) else {
                bail!("Approval {} has no issue or text", a.id);
            };
            bridge
                .write(crate::radar_bridge::WriteRequest::JiraComment { key: issue, text })
                .await?;
            return Ok(());
        }
        let drafts = DraftStore::new(&self.state_dir).load(&a.project, &a.repo, a.pr)?;
        let indexes: Vec<usize> = drafts
            .drafts
            .iter()
            .enumerate()
            .filter(|(_, d)| !d.published)
            .map(|(i, _)| i)
            .collect();
        if indexes.is_empty() {
            return Ok(());
        }
        // The drafts were written for one commit; a newer one makes the preview stale.
        if !a.head.is_empty() {
            let pr = bridge
                .read(crate::radar_bridge::ReadRequest::BitbucketPr {
                    project: &a.project,
                    repo: &a.repo,
                    pr: a.pr,
                })
                .await
                .context("Cannot read the PR to check its latest commit; nothing was sent")?;
            let live = pr["pull_request"]["fromRef"]["latestCommit"]
                .as_str()
                .unwrap_or_default();
            if live != a.head {
                bail!(
                    "The PR has a new commit ({}); these drafts were written for {}. Nothing was sent. Reject this and review the new commit.",
                    live.get(..8).unwrap_or(live),
                    a.head.get(..8).unwrap_or(&a.head)
                );
            }
        }
        let out = crate::pr_ops::publish_drafts(
            bridge,
            &self.state_dir,
            &a.project,
            &a.repo,
            a.pr,
            &indexes,
        )
        .await?;
        let errors: Vec<String> = out["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e.as_str().map(String::from))
            .collect();
        if !errors.is_empty() {
            bail!("{}", errors.join("; "));
        }
        Ok(())
    }

    /// A run with several cards ends only when every card is settled: `Done` if any was sent,
    /// `Skipped` if all were rejected. A pending, sending or failed card keeps it open.
    fn finish_run(&self, a: &Approval, note: &str) {
        let cards: Vec<Approval> = self
            .list()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.run_id == a.run_id)
            .collect();
        if cards
            .iter()
            .any(|c| matches!(c.status, Status::Pending | Status::Sending | Status::Failed))
        {
            return;
        }
        let target = if cards.iter().any(|c| c.status == Status::Sent) {
            RunStatus::Done
        } else {
            RunStatus::Skipped
        };
        let _ = RunStore::new(&self.state_dir).advance_through(&a.run_id, target, note);
    }

    pub fn summary(&self) -> Result<Value> {
        let all = self.list()?;
        Ok(
            json!({ "pending": all.iter().filter(|a| a.status == Status::Pending).count(), "approvals": all }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow_agent::Finding;

    #[test]
    fn edit_changes_unsent_text_and_refuses_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path());
        let f = Findings {
            summary: "s".into(),
            risk_level: "low".into(),
            findings: ["a", "b"]
                .iter()
                .map(|c| Finding {
                    file: "a.rs".into(),
                    line: 2,
                    severity: "warn".into(),
                    comment: (*c).into(),
                })
                .collect(),
            suggested_action: "comment_only".into(),
            jira_reply_draft: None,
        };
        let a = store
            .enqueue_pr_review("run", "P", "r", 5, "h1", &f, "draft", None)
            .unwrap();
        let edit = |index, text: Option<&str>, delete| Edit {
            expected: None,
            text: None,
            drafts: vec![DraftEdit {
                index,
                text: text.map(Into::into),
                delete,
            }],
        };
        let after = store
            .edit(&a.id, &edit(0, Some(" better "), false))
            .unwrap();
        assert_eq!(after.drafts, 2);
        let drafts = DraftStore::new(tmp.path()).load("P", "r", 5).unwrap();
        assert_eq!(drafts.drafts[0].text, "better");
        assert!(store.edit(&a.id, &edit(0, Some(" "), false)).is_err());
        assert!(store.edit(&a.id, &edit(9, None, true)).is_err());
        let after = store.edit(&a.id, &edit(1, None, true)).unwrap();
        assert_eq!(after.drafts, 1);
        // The last draft cannot be deleted; rejecting is the way to drop everything.
        assert!(store.edit(&a.id, &edit(0, None, true)).is_err());
        // A PR review has no single text, and a rejected approval cannot be edited.
        let text = Edit {
            expected: None,
            text: Some("x".into()),
            drafts: vec![],
        };
        assert!(store.edit(&a.id, &text).is_err());
        let jira = store
            .enqueue_jira_comment("run", "PROJ-1", "hi", &f, "draft", None)
            .unwrap();
        assert_eq!(
            store.edit(&jira.id, &text).unwrap().text.as_deref(),
            Some("x")
        );
        assert!(
            store
                .edit(
                    &jira.id,
                    &Edit {
                        expected: None,
                        text: Some(" ".into()),
                        drafts: vec![]
                    }
                )
                .is_err()
        );
        store.reject(&a.id).unwrap();
        assert!(store.edit(&a.id, &edit(0, Some("late"), false)).is_err());
    }

    #[test]
    fn enqueue_creates_drafts_and_a_pending_approval() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path());
        let f = Findings {
            summary: "s".into(),
            risk_level: "low".into(),
            findings: vec![Finding {
                file: "a.rs".into(),
                line: 2,
                severity: "warn".into(),
                comment: "c".into(),
            }],
            suggested_action: "comment_only".into(),
            jira_reply_draft: None,
        };
        let a = store
            .enqueue_pr_review("run", "P", "r", 5, "h1", &f, "draft", None)
            .unwrap();
        assert_eq!(a.status, Status::Pending);
        let drafts = DraftStore::new(tmp.path()).load("P", "r", 5).unwrap();
        assert_eq!(drafts.drafts[0].severity, "Öneri");
        assert_eq!(Memory::new(tmp.path()).originals("P", "r", 5).len(), 1);
        assert_eq!(store.list().unwrap().len(), 1);
        assert!(
            store
                .enqueue_pr_review("run", "P", "r", 5, "h1", &f, "auto", None)
                .is_err()
        );
        assert!(
            store
                .enqueue_pr_review("run", "P", "r", 5, "h1", &f, "auto_with_undo", Some(5))
                .is_err()
        );
        // A held approval becomes due only after the hold, and not once cancelled.
        let held = store
            .enqueue_pr_review("run", "P", "r", 6, "h2", &f, "auto_with_undo", Some(60))
            .unwrap();
        assert!(store.due(chrono::Local::now()).is_empty());
        let later = chrono::Local::now() + chrono::Duration::seconds(61);
        assert_eq!(store.due(later).len(), 1);
        store.reject(&held.id).unwrap();
        assert!(store.due(later).is_empty());
        // The Jira reply is its own approval and has no PR drafts.
        let jira = store
            .enqueue_jira_comment("run", "PROJ-1", " Thanks, fixed. ", &f, "draft", None)
            .unwrap();
        assert_eq!(jira.kind, "jira_comment");
        assert_eq!(jira.text.as_deref(), Some("Thanks, fixed."));
        assert!(store.drafts_for(&jira).unwrap().drafts.is_empty());
        assert!(
            store
                .enqueue_jira_comment("run", "PROJ-1", "  ", &f, "draft", None)
                .is_err()
        );
        assert_eq!(store.reject(&a.id).unwrap().status, Status::Rejected);
        assert!(store.reject(&a.id).is_err());
    }
}
