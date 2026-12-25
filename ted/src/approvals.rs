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
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub error: Option<String>,
}

pub const KINDS: [&str; 1] = ["bitbucket_review"];
pub const MODES: [&str; 1] = ["draft"];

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
    ) -> Result<Approval> {
        if !MODES.contains(&mode) {
            bail!("Approval mode {mode:?} is not available yet (supported: draft)");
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
        let a = Approval {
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
            created_at: now.clone(),
            updated_at: now,
            error: None,
        };
        self.save(&a)?;
        Ok(a)
    }

    pub fn reject(&self, id: &str) -> Result<Approval> {
        let mut a = self.load(id)?;
        if a.status != Status::Pending && a.status != Status::Failed {
            bail!("Approval {id} is already {:?}", a.status);
        }
        a.status = Status::Rejected;
        a.updated_at = chrono::Local::now().to_rfc3339();
        self.save(&a)?;
        self.finish_run(&a, "approval rejected", false);
        Ok(a)
    }

    /// Publishes the PR's unpublished drafts as comments (the only outward write).
    pub async fn approve(&self, bridge: &RadarBridge<'_>, id: &str) -> Result<Approval> {
        let mut a = self.load(id)?;
        if a.status != Status::Pending && a.status != Status::Failed {
            bail!("Approval {id} is already {:?}", a.status);
        }
        let drafts = DraftStore::new(&self.state_dir).load(&a.project, &a.repo, a.pr)?;
        let indexes: Vec<usize> = drafts
            .drafts
            .iter()
            .enumerate()
            .filter(|(_, d)| !d.published)
            .map(|(i, _)| i)
            .collect();
        let mut errors = Vec::new();
        if !indexes.is_empty() {
            let out = crate::pr_ops::publish_drafts(
                bridge,
                &self.state_dir,
                &a.project,
                &a.repo,
                a.pr,
                &indexes,
            )
            .await?;
            errors = out["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e.as_str().map(String::from))
                .collect();
        }
        a.updated_at = chrono::Local::now().to_rfc3339();
        if errors.is_empty() {
            a.status = Status::Sent;
            a.error = None;
        } else {
            a.status = Status::Failed;
            a.error = Some(errors.join("; "));
        }
        self.save(&a)?;
        self.finish_run(&a, "approval sent", a.status == Status::Sent);
        Ok(a)
    }

    fn finish_run(&self, a: &Approval, note: &str, sent: bool) {
        let runs = RunStore::new(&self.state_dir);
        let target = if sent {
            RunStatus::Done
        } else {
            RunStatus::Skipped
        };
        if a.status != Status::Failed {
            let _ = runs.advance_through(&a.run_id, target, note);
        }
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
            .enqueue_pr_review("run", "P", "r", 5, "h1", &f, "draft")
            .unwrap();
        assert_eq!(a.status, Status::Pending);
        let drafts = DraftStore::new(tmp.path()).load("P", "r", 5).unwrap();
        assert_eq!(drafts.drafts[0].severity, "Öneri");
        assert_eq!(Memory::new(tmp.path()).originals("P", "r", 5).len(), 1);
        assert_eq!(store.list().unwrap().len(), 1);
        assert!(
            store
                .enqueue_pr_review("run", "P", "r", 5, "h1", &f, "auto_with_undo")
                .is_err()
        );
        assert_eq!(store.reject(&a.id).unwrap().status, Status::Rejected);
        assert!(store.reject(&a.id).is_err());
    }
}
