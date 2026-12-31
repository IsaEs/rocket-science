//! Approval queue: outward actions prepared by a workflow wait here until the
//! person approves or rejects them. `<state_dir>/approvals/<id>.json`.
//!
//! A `bitbucket_review` approval points at the PR's drafts in the existing
//! draft store. Editing from outside the approval queue invalidates the card;
//! approving publishes only its sealed unpublished drafts as PR comments.

use crate::{
    file_lock::{Busy, FileLock},
    prs::{Draft, DraftStore, Drafts},
    radar_bridge::RadarBridge,
    review_memory::Memory,
    review_task::write_atomic,
    workflow_agent::Findings,
    workflow_run::{RunStatus, RunStore},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Fast-fail text when another claimant holds the approval queue. The daemon answers it with
/// 503 + `Retry-After` (nothing was done), never 502.
pub const APPROVAL_QUEUE_BUSY: Busy = Busy("Approval queue busy; retry");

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
    /// What the running send is writing right now (a draft's place or the Jira issue).
    /// If ted stops during the send, this is what may or may not have gone out.
    #[serde(default)]
    pub in_flight: Option<String>,
    /// This card's comments with a confirmed response and saved published flag.
    #[serde(default)]
    pub confirmed_writes: usize,
    /// A write may already have gone out. Never retry this card on any surface;
    /// reconcile against the remote system, then reject/review again.
    #[serde(default)]
    pub uncertain: bool,
}

/// What the person changed before sending.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    /// Exact expected fingerprint from the reviewed show result; never optional.
    pub expected: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub drafts: Vec<DraftEdit>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftEdit {
    pub index: usize,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub delete: bool,
}

/// Shared manual-send request: the caller has explicitly approved the exact preview.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    pub expected: String,
    pub confirmed: bool,
}

/// Exact, local preview returned identically by the HTTP, CLI and MCP surfaces.
/// A missing expected token is a fail-closed status, never an implicit approval.
#[derive(Debug, Serialize)]
pub struct Preview {
    pub approval: Approval,
    pub drafts: Drafts,
    pub expected: Option<String>,
    pub blocked_reason: Option<String>,
}

/// One claim, edit or reject at a time in this process; the file lock extends that to
/// every ted process (desktop, CLI, MCP) on the same state directory. The `Sending`
/// status, backed by a per-approval lock held for the whole send, covers the write.
static CLAIM: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Claim {
    _file: FileLock,
    _process: std::sync::MutexGuard<'static, ()>,
}

/// Legacy v1 seal (used only to validate a previously persisted approval).
fn legacy_fingerprint(a: &Approval, drafts: &Drafts) -> String {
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

/// Version-2 seal binds the card, destination, head, mode and complete indexed
/// draft list (including published rows). A changed published index cannot
/// make an old edit alter the wrong comment.
fn fingerprint(a: &Approval, drafts: &Drafts) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let mut put = |s: &str| {
        h.update((s.len() as u64).to_le_bytes());
        h.update(s.as_bytes());
    };
    put("ted-approval-preview-v2");
    put(&a.id);
    put(&a.kind);
    put(&a.mode);
    put(a.send_at.as_deref().unwrap_or(""));
    put(&a.project);
    put(&a.repo);
    put(&a.pr.to_string());
    put(&a.head);
    put(a.issue.as_deref().unwrap_or(""));
    put(a.text.as_deref().unwrap_or(""));
    put(&drafts.head);
    for d in &drafts.drafts {
        put(&d.severity);
        put(&d.path);
        put(&d.line.to_string());
        put(&d.text);
        put(if d.published { "published" } else { "draft" });
    }
    format!("{:x}", h.finalize())
}

fn checked_preview(a: &Approval, drafts: &Drafts) -> Result<String> {
    if !matches!(a.status, Status::Pending | Status::Failed) {
        bail!("Approval {} is already {:?}", a.id, a.status);
    }
    if a.uncertain {
        bail!(
            "Approval {} stopped part-way and may have been sent already; reconcile remotely, reject and create a new review. This card cannot be sent again.",
            a.id
        );
    }
    if a.confirmed_writes > 0 {
        bail!(
            "Approval {} already sent {} confirmed comments; reject this card and review the remaining work. This card cannot be sent again.",
            a.id,
            a.confirmed_writes
        );
    }
    match a.kind.as_str() {
        "bitbucket_review" => {
            if !MODES.contains(&a.mode.as_str())
                || a.pr == 0
                || !matches!(a.head.len(), 40 | 64)
                || !a.head.bytes().all(|b| b.is_ascii_hexdigit())
                || drafts.head != a.head
            {
                bail!(
                    "Approval {} has a missing or mismatched PR head; review the current PR again",
                    a.id
                );
            }
            // A genuine empty review is a sealed no-op. Complete it without
            // remote calls; do not confuse a changed/nonempty card with one.
            let count = drafts.drafts.iter().filter(|d| !d.published).count();
            if a.drafts != count
                || drafts
                    .drafts
                    .iter()
                    .filter(|d| !d.published)
                    .any(|d| d.text.trim().is_empty() || d.text.len() > 20_000)
            {
                bail!(
                    "Approval {} has a changed or invalid draft set; review again",
                    a.id
                );
            }
        }
        "jira_comment" => {
            if a.mode != "draft"
                || a.send_at.is_some()
                || a.issue
                    .as_deref()
                    .is_none_or(|key| !crate::radar_bridge::valid_issue_key(key))
                || a.text
                    .as_deref()
                    .is_none_or(|t| t.trim().is_empty() || t.len() > 30_000)
            {
                bail!("Approval {} has no valid manual Jira comment", a.id);
            }
        }
        _ => bail!("Unknown approval kind {}", a.kind),
    }
    let expected = fingerprint(a, drafts);
    let sealed = a
        .snapshot
        .as_deref()
        .context("Approval has no sealed snapshot; reject and create a new review")?;
    if sealed != expected && (sealed.len() != 32 || sealed != legacy_fingerprint(a, drafts)) {
        bail!(
            "Approval {} changed after it was prepared (drafts edited elsewhere); reject this card and review again",
            a.id
        );
    }
    Ok(expected)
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

    fn claim(&self) -> Result<Claim> {
        let process = CLAIM.lock().unwrap_or_else(|e| e.into_inner());
        let file = FileLock::acquire(&self.root.join(".claim.lock"))?;
        Ok(Claim {
            _file: file,
            _process: process,
        })
    }

    /// Nonblocking form for async workflow enqueue. Never retain the process
    /// claim while waiting for another process or the PR draft lock.
    fn try_claim(&self) -> Result<Option<Claim>> {
        let process = match CLAIM.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(err)) => err.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
        };
        let Some(file) = FileLock::try_acquire(&self.root.join(".claim.lock"))? else {
            return Ok(None);
        };
        Ok(Some(Claim {
            _file: file,
            _process: process,
        }))
    }

    /// Held by the process that is sending this approval, from the claim to the last save.
    fn sending_lock(&self, id: &str) -> Result<PathBuf> {
        Ok(self.path(id)?.with_extension("sending.lock"))
    }

    /// An approval left in `Sending` by a ted that stopped mid-send (its lock is free) ends
    /// as `Failed`. If something may have been written, it is marked `uncertain` and says
    /// what, so it is never sent again without the person checking first.
    pub fn recover_stalled(&self, id: &str) -> Result<()> {
        if self.load(id)?.status != Status::Sending {
            return Ok(());
        }
        let Some(_sender_gone) = FileLock::try_acquire(&self.sending_lock(id)?)? else {
            return Ok(()); // still being sent
        };
        let mut a = self.load(id)?;
        if a.status != Status::Sending {
            return Ok(());
        }
        a.status = Status::Failed;
        a.updated_at = chrono::Local::now().to_rfc3339();
        match a.in_flight.take() {
            Some(what) => {
                a.uncertain = true;
                a.error = Some(format!(
                    "ted gönderim sırasında kapandı. {what} gönderilmiş olabilir: önce Bitbucket/Jira'da kontrol et; bu kartı reddet ve gerekiyorsa yeni taslak hazırla. Bu kart tekrar gönderilemez."
                ));
            }
            None if a.confirmed_writes > 0 => {
                a.error = Some(format!(
                    "ted gönderim sırasında kapandı; {} yorumun gönderimi doğrulandı, kalan yorumlar gönderilmedi. Bu kart tekrar gönderilemez; reddet ve kalan işi yeniden incele.",
                    a.confirmed_writes
                ));
            }
            None => {
                a.error = Some(
                    "ted gönderime başlamadan kapandı; hiçbir şey gönderilmedi. Yeniden gönderebilirsin."
                        .into(),
                );
            }
        }
        // Never reseal an unverified changed draft set after interruption.
        self.save(&a)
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
                    && let Ok(mut a) = self.load(id)
                {
                    if a.status == Status::Sending
                        && self.recover_stalled(id).is_ok()
                        && let Ok(fresh) = self.load(id)
                    {
                        a = fresh;
                    }
                    all.push(a);
                }
            }
        }
        all.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        Ok(all)
    }

    /// Fail closed on any linked approval or unreadable approval record.
    /// Hold the same claim as enqueue/approve/edit while the caller marks
    /// a pre-action workflow abandoned. No external write is performed.
    pub(crate) fn without_linked_approval<T>(
        &self,
        run_id: &str,
        action: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let _claim = self.try_claim()?.context(APPROVAL_QUEUE_BUSY)?;
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return action(),
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            if entry.path().extension().is_some_and(|ext| ext == "json") {
                ensure!(entry.file_type()?.is_file(), "Invalid approval record");
                let id = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Unreadable approval identity"))?;
                let id = id
                    .strip_suffix(".json")
                    .context("Invalid approval identity")?;
                let a = self.load(id)?;
                ensure!(a.id == id, "Approval identity mismatch");
                ensure!(
                    a.run_id != run_id,
                    "Run has a linked approval; reconcile manually, do not replay"
                );
            }
        }
        action()
    }

    /// Same claim order as workflow approval/edit: queue claim, then PR
    /// draft claim. Release the queue claim before remote reads/writes.
    /// Legacy uncertain cards may predate the shared per-comment ledger;
    /// direct publication must not use a new preview to bypass them.
    pub(crate) fn claim_direct_drafts(
        &self,
        project: &str,
        repo: &str,
        pr: u64,
    ) -> Result<FileLock> {
        let _claim = self.try_claim()?.context(APPROVAL_QUEUE_BUSY)?;
        let drafts = DraftStore::new(&self.state_dir);
        let lock = drafts
            .try_lock(project, repo, pr)?
            .context(crate::prs::DRAFTS_BUSY)?;
        let current = drafts.load(project, repo, pr)?;
        let ledger = crate::pr_publication::Ledger::load(&drafts, project, repo, pr)?;
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(lock),
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            if entry.path().extension().is_some_and(|ext| ext == "json") {
                ensure!(entry.file_type()?.is_file(), "Invalid approval record");
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Unreadable approval identity"))?;
                let id = name
                    .strip_suffix(".json")
                    .context("Invalid approval identity")?;
                let a = self.load(id)?;
                ensure!(a.id == id, "Approval identity mismatch");
                if a.kind == "bitbucket_review"
                    && a.project.eq_ignore_ascii_case(project)
                    && a.repo.eq_ignore_ascii_case(repo)
                    && a.pr == pr
                {
                    ensure!(
                        a.status != Status::Sending,
                        "Approval queue is sending this PR; retry later"
                    );
                    ensure!(
                        !(a.head == current.head && a.uncertain)
                            || (a.status == Status::Rejected && ledger.covers_approval(&a.id)),
                        "An approval for this PR/head may already have sent a comment; reconcile remotely and reject the card before direct publication (legacy uncertainty remains blocked)"
                    );
                }
            }
        }
        Ok(lock)
    }

    /// Stores the agent's findings as PR drafts and queues one approval for them.
    #[allow(clippy::too_many_arguments)]
    pub async fn enqueue_pr_review(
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
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if let Some(approval) =
                self.try_enqueue_pr_review(run_id, project, repo, pr, head, findings, mode, hold)?
            {
                return Ok(approval);
            }
            if tokio::time::Instant::now() >= until {
                bail!(
                    "{} (enqueue bekleme süresi doldu; yeniden deneyin)",
                    crate::prs::DRAFTS_BUSY
                );
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn try_enqueue_pr_review(
        &self,
        run_id: &str,
        project: &str,
        repo: &str,
        pr: u64,
        head: &str,
        findings: &Findings,
        mode: &str,
        hold: u64,
    ) -> Result<Option<Approval>> {
        // Same lock order as edit/show. Release both claims before async wait.
        let Some(_claim) = self.try_claim()? else {
            return Ok(None);
        };
        let drafts = DraftStore::new(&self.state_dir);
        let Some(_drafts_lock) = drafts.try_lock(project, repo, pr)? else {
            return Ok(None);
        };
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
            in_flight: None,
            confirmed_writes: 0,
            uncertain: false,
        };
        self.seal(&mut a)?;
        self.save(&a)?;
        Ok(Some(a))
    }

    /// Queues the agent's Jira reply as its own approval; sending it comments on `issue`.
    /// A Jira comment cannot be taken back, so it always waits for the person (`draft`).
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_jira_comment(
        &self,
        run_id: &str,
        issue: &str,
        text: &str,
        findings: &Findings,
        mode: &str,
    ) -> Result<Approval> {
        if mode != "draft" {
            bail!(
                "A Jira comment cannot be undone, so it is never sent automatically; queue it as draft"
            );
        }
        if text.trim().is_empty() {
            bail!("Jira comment text is empty");
        }
        let _claim = self.claim()?;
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
            send_at: None,
            issue: Some(issue.into()),
            text: Some(text.trim().into()),
            snapshot: None,
            created_at: now.clone(),
            updated_at: now,
            error: None,
            in_flight: None,
            confirmed_writes: 0,
            uncertain: false,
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
            .filter(|a| {
                a.status == Status::Pending
                    && a.kind == "bitbucket_review"
                    && a.mode == "auto_with_undo"
                    && !a.uncertain
                    && a.snapshot.as_ref().is_some_and(|s| s.len() == 64)
            })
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

    /// Read exact current content under both shared locks. Return an actionable
    /// token only if the persisted seal, destination and draft set all agree.
    pub fn show(&self, id: &str) -> Result<Preview> {
        let _claim = self.claim()?;
        self.recover_stalled(id)?;
        let approval = self.load(id)?;
        let store = DraftStore::new(&self.state_dir);
        let _drafts_lock = if approval.kind == "bitbucket_review" {
            Some(
                store
                    .try_lock(&approval.project, &approval.repo, approval.pr)?
                    .ok_or_else(|| anyhow::anyhow!(crate::prs::DRAFTS_BUSY))?,
            )
        } else {
            None
        };
        let drafts = self.drafts_for(&approval)?;
        let (expected, blocked_reason) = match checked_preview(&approval, &drafts) {
            Ok(expected) => (Some(expected), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        Ok(Preview {
            approval,
            drafts,
            expected,
            blocked_reason,
        })
    }

    /// Edit only the exact preview. Nothing is sent; any edit of a held card
    /// converts it to a manual draft. A stale/prior review cannot be resealed.
    pub fn edit(&self, id: &str, edit: &Edit) -> Result<Approval> {
        let _claim = self.claim()?;
        self.recover_stalled(id)?;
        let mut a = self.load(id)?;
        let store = DraftStore::new(&self.state_dir);
        let _drafts_lock = if a.kind == "bitbucket_review" {
            Some(
                store
                    .try_lock(&a.project, &a.repo, a.pr)?
                    .ok_or_else(|| anyhow::anyhow!(crate::prs::DRAFTS_BUSY))?,
            )
        } else {
            None
        };
        let mut drafts = self.drafts_for(&a)?;
        if edit.expected != checked_preview(&a, &drafts)? {
            bail!("Approval {id} changed since you opened it; reload and check it again");
        }
        if let Some(text) = &edit.text {
            if a.kind != "jira_comment" {
                bail!("Only a Jira comment has a text; edit the PR drafts instead");
            }
            if text.trim().is_empty() || text.trim().len() > 30_000 {
                bail!("Jira comment text must be nonempty and at most 30000 bytes");
            }
            a.text = Some(text.trim().into());
        }
        if !edit.drafts.is_empty() {
            if a.kind == "jira_comment" {
                bail!("A Jira comment has no PR drafts");
            }
            let mut remove = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for e in &edit.drafts {
                if !seen.insert(e.index) || e.delete == e.text.is_some() {
                    bail!("Each draft index needs exactly one edit or deletion");
                }
                let Some(d) = drafts.drafts.get_mut(e.index) else {
                    bail!("Draft {} does not exist", e.index);
                };
                if d.published {
                    bail!("Draft {} is already published", e.index);
                }
                if e.delete {
                    remove.push(e.index);
                } else if let Some(text) = &e.text {
                    if text.trim().is_empty() || text.trim().len() > 20_000 {
                        bail!("Draft {} must be nonempty and at most 20000 bytes", e.index);
                    }
                    d.text = text.trim().into();
                }
            }
            remove.sort_unstable();
            for i in remove.into_iter().rev() {
                drafts.drafts.remove(i);
            }
            if drafts.drafts.iter().all(|d| d.published) {
                bail!("That would delete every draft; reject the approval instead");
            }
            store.save(&a.project, &a.repo, a.pr, &drafts)?;
            a.drafts = drafts.drafts.iter().filter(|d| !d.published).count();
        }
        if edit.text.is_none() && edit.drafts.is_empty() {
            bail!("No approval edit was supplied");
        }
        a.mode = "draft".into();
        a.send_at = None;
        a.updated_at = chrono::Local::now().to_rfc3339();
        a.snapshot = Some(fingerprint(&a, &drafts));
        self.save(&a)?;
        Ok(a)
    }

    pub fn reject(&self, id: &str) -> Result<Approval> {
        let claim = self.claim()?;
        self.recover_stalled(id)?;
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
        drop(claim);
        self.finish_run(&a, "approval rejected");
        Ok(a)
    }

    /// Manual outward send: the caller must supply both explicit confirmation
    /// and the exact expected token from show; no unchecked public send path.
    pub async fn approve(
        &self,
        bridge: &RadarBridge<'_>,
        id: &str,
        request: &Approve,
    ) -> Result<Approval> {
        if !request.confirmed {
            bail!("Explicit confirmation of the reviewed approval is required");
        }
        self.approve_inner(bridge, id, Some(&request.expected), None)
            .await
    }

    /// Automation only: compare the exact due card as observed by the scheduled
    /// runner, then validate its seal. A changed, manually edited, rejected,
    /// failed or Jira card can never be auto-replayed.
    pub async fn approve_due(
        &self,
        bridge: &RadarBridge<'_>,
        due: &Approval,
        now: chrono::DateTime<chrono::Local>,
    ) -> Result<Approval> {
        self.approve_inner(bridge, &due.id, None, Some((due, now)))
            .await
    }

    async fn approve_inner(
        &self,
        bridge: &RadarBridge<'_>,
        id: &str,
        manual: Option<&str>,
        due: Option<(&Approval, chrono::DateTime<chrono::Local>)>,
    ) -> Result<Approval> {
        if manual.is_none() == due.is_none() {
            bail!("Exactly one approval authorization is required");
        }
        let (mut a, _sending) = {
            let _claim = self.claim()?;
            self.recover_stalled(id)?;
            let mut a = self.load(id)?;
            if let Some((previous, now)) = due
                && (a.status != Status::Pending
                    || a.kind != "bitbucket_review"
                    || a.mode != "auto_with_undo"
                    || a.snapshot != previous.snapshot
                    || a.snapshot.as_ref().is_none_or(|s| s.len() != 64)
                    || a.send_at != previous.send_at
                    || a.send_at
                        .as_deref()
                        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                        .is_none_or(|t| t > now))
            {
                bail!("Approval {id} is no longer the exact due held approval");
            }
            let store = DraftStore::new(&self.state_dir);
            let _drafts_lock = if a.kind == "bitbucket_review" {
                Some(
                    store
                        .try_lock(&a.project, &a.repo, a.pr)?
                        .ok_or_else(|| anyhow::anyhow!(crate::prs::DRAFTS_BUSY))?,
                )
            } else {
                None
            };
            let drafts = self.drafts_for(&a)?;
            let expected = checked_preview(&a, &drafts)?;
            if manual.is_some_and(|seen| seen != expected) {
                bail!("Approval {id} changed since you opened it; reload and check it again");
            }
            let sending = FileLock::try_acquire(&self.sending_lock(id)?)?
                .ok_or_else(|| anyhow::anyhow!("Approval {id} is being sent right now"))?;
            // Upgrade a valid legacy seal only after validating it under the lock.
            a.snapshot = Some(expected);
            a.status = Status::Sending;
            a.in_flight = None;
            a.updated_at = chrono::Local::now().to_rfc3339();
            self.save(&a)?;
            (a, sending)
        };
        let result = self.send(bridge, &mut a).await;
        let attempted = a.in_flight.take();
        a.updated_at = chrono::Local::now().to_rfc3339();
        match result {
            Ok(()) => {
                a.status = Status::Sent;
                a.error = None;
                a.uncertain = false;
            }
            Err(e) => {
                a.status = Status::Failed;
                // A remote write can succeed and lose its response. Never treat
                // an HTTP/process/timeout failure as proof that no write happened.
                a.uncertain = attempted.is_some();
                a.error = Some(match attempted {
                    Some(what) => format!(
                        "{what} gönderilmiş olabilir: {e:#}. Uzak sistemi kontrol et; bu kart yeniden gönderilemez."
                    ),
                    None if a.confirmed_writes > 0 => format!(
                        "{} yorumun gönderimi doğrulandı; kalan yorumlar gönderilmedi. {e:#}. Bu kart tekrar gönderilemez.",
                        a.confirmed_writes
                    ),
                    None => format!("{e:#}"),
                });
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
            let _claim = self.claim()?;
            // Preserve the approved seal. A changed/partially sent draft set
            // cannot be legitimized by a failed attempt.
            self.save(&a)?;
        }
        self.finish_run(&a, "approval sent");
        Ok(a)
    }

    /// Records what is about to be written, so a send that stops part-way says what.
    fn mark_in_flight(&self, a: &mut Approval, what: String) -> Result<()> {
        let mut next = a.clone();
        next.in_flight = Some(what);
        next.updated_at = chrono::Local::now().to_rfc3339();
        self.save(&next)?;
        *a = next;
        Ok(())
    }

    /// Clear only this pre-dispatch marker. Called exclusively when
    /// publication ledger save failed before the remote comment call.
    /// If save fails, the old on-disk and in-memory attempt stays uncertain.
    fn clear_not_dispatched(&self, a: &mut Approval) -> Result<()> {
        ensure!(
            a.status == Status::Sending && a.in_flight.is_some(),
            "No current approval attempt to clear"
        );
        let mut next = a.clone();
        next.in_flight = None;
        next.updated_at = chrono::Local::now().to_rfc3339();
        self.save(&next)?;
        *a = next;
        Ok(())
    }

    /// Called only after Radar returned success and the corresponding
    /// published flag was persisted. If the receipt save fails, retain the
    /// attempt marker in memory and on disk: no crash window becomes a retry.
    fn confirm_pr_write(&self, a: &mut Approval, remaining: usize) -> Result<()> {
        let mut next = a.clone();
        next.in_flight = None;
        next.confirmed_writes += 1;
        next.drafts = remaining;
        next.updated_at = chrono::Local::now().to_rfc3339();
        self.save(&next)?;
        *a = next;
        Ok(())
    }

    async fn send(&self, bridge: &RadarBridge<'_>, a: &mut Approval) -> Result<()> {
        if a.kind == "jira_comment" {
            let (Some(issue), Some(text)) = (a.issue.clone(), a.text.clone()) else {
                bail!("Approval {} has no issue or text", a.id);
            };
            self.mark_in_flight(a, format!("{issue} için Jira yorumu"))?;
            bridge
                .write(crate::radar_bridge::WriteRequest::JiraComment {
                    key: &issue,
                    text: &text,
                })
                .await?;
            return Ok(());
        }
        // Under the PR's draft lock, post exactly what was approved: if the drafts changed
        // since the approval (PR screen, CLI, MCP, another send), nothing is posted.
        let approved = a.clone();
        let (project, repo, pr) = (a.project.clone(), a.repo.clone(), a.pr);
        let out = crate::pr_ops::publish_drafts_checked(
            bridge,
            &self.state_dir,
            &project,
            &repo,
            pr,
            Some(&approved.head),
            &approved.id,
            |drafts| {
                if approved.snapshot.as_deref() != Some(fingerprint(&approved, drafts).as_str()) {
                    bail!(
                        "The PR drafts changed after this approval was prepared; nothing was sent. Reload and check them again."
                    );
                }
                Ok(drafts
                    .drafts
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| !d.published)
                    .map(|(i, _)| i)
                    .collect())
            },
            |progress| match progress {
                crate::pr_ops::PublishProgress::Before(d) => {
                    let place = if d.path.is_empty() {
                        "PR geneli".to_string()
                    } else {
                        format!("{}:{}", d.path, d.line)
                    };
                    self.mark_in_flight(a, format!("PR yorumu ({place})"))
                }
                crate::pr_ops::PublishProgress::NotDispatched => self.clear_not_dispatched(a),
                crate::pr_ops::PublishProgress::Confirmed { remaining } => {
                    self.confirm_pr_write(a, remaining)
                }
            },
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
        let target = if cards
            .iter()
            .any(|c| c.status == Status::Sent || c.confirmed_writes > 0)
        {
            RunStatus::Done
        } else {
            RunStatus::Skipped
        };
        let _ = RunStore::new(&self.state_dir).advance_through(&a.run_id, target, note);
    }

    /// Read-only status badge: do not recover or lock cards just to count.
    /// Stalled sends are still recovered through the explicit queue listing
    /// and mutation paths. Never change a card from a status poll.
    pub fn pending_count(&self) -> Result<u64> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(err.into()),
        };
        let mut pending = 0u64;
        for entry in entries.flatten() {
            if let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".json"))
                && self
                    .load(id)
                    .is_ok_and(|approval| approval.status == Status::Pending)
            {
                pending = pending.saturating_add(1);
            }
        }
        Ok(pending)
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

    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    fn confirmed(a: &Approval) -> Approve {
        Approve {
            expected: a.snapshot.clone().unwrap(),
            confirmed: true,
        }
    }
    fn one_finding() -> Findings {
        Findings {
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
        }
    }

    /// A radar that does not exist: any call to it fails, so a test sees if a send reached it.
    fn no_radar(dir: &Path) -> crate::config::TedConfig {
        crate::config::TedConfig::parse(&format!(
            "version = 1\n[radar]\nexecutable = {:?}\n[workflows]\ndirectory = \"w\"\n",
            dir.join("no-such-radar").display().to_string()
        ))
        .unwrap()
    }

    #[tokio::test]
    async fn a_send_never_posts_while_another_writer_holds_the_drafts() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path());
        let a = store
            .enqueue_pr_review("run", "P", "r", 5, HEAD, &one_finding(), "draft", None)
            .await
            .unwrap();
        let drafts = DraftStore::new(tmp.path());
        let held = drafts.try_lock("P", "r", 5).unwrap().unwrap();
        let config = no_radar(tmp.path());
        let bridge = RadarBridge::new(&config.radar, tmp.path());
        let refused = store
            .approve(&bridge, &a.id, &confirmed(&a))
            .await
            .unwrap_err();
        assert!(format!("{refused:#}").contains("başka bir yerden"));
        assert_eq!(store.load(&a.id).unwrap().status, Status::Pending);
        assert!(
            drafts
                .load("P", "r", 5)
                .unwrap()
                .drafts
                .iter()
                .all(|d| !d.published)
        );
        // The PR screen and the CLI take the same lock.
        // Other parallel fixtures can briefly own the process-wide queue
        // claim before this test reaches the held PR draft claim. Every
        // attempt must fail locally, and the expected draft-busy result
        // must still be observed. No remote call (no Radar executable).
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let screen =
                    crate::pr_ops::preview_publication(&bridge, tmp.path(), "P", "r", 5, &[0])
                        .await
                        .unwrap_err();
                if screen.downcast_ref() == Some(&APPROVAL_QUEUE_BUSY) {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    continue;
                }
                assert_eq!(screen.downcast_ref(), Some(&crate::prs::DRAFTS_BUSY));
                break;
            }
        })
        .await
        .expect("must observe the held PR draft claim");
        assert!(
            drafts
                .save_from_screen("P", "r", 5, &Drafts::default())
                .is_err()
        );
        drop(held);
        assert!(drafts.try_lock("P", "r", 5).unwrap().is_some());
    }

    #[test]
    fn a_screen_save_cannot_unpublish_a_sent_draft() {
        let tmp = tempfile::tempdir().unwrap();
        let drafts = DraftStore::new(tmp.path());
        let draft = |published| Draft {
            severity: "Öneri".into(),
            path: "a.rs".into(),
            line: 2,
            text: "c".into(),
            published,
        };
        drafts
            .save(
                "P",
                "r",
                5,
                &Drafts {
                    head: "h".into(),
                    drafts: vec![draft(true)],
                },
            )
            .unwrap();
        // A screen opened before the send still shows it unpublished, plus a new draft.
        let mut stale = Drafts {
            head: "h".into(),
            drafts: vec![draft(false), draft(false)],
        };
        stale.drafts[1].text = "new".into();
        let saved = drafts.save_from_screen("P", "r", 5, &stale).unwrap();
        assert!(saved.drafts[0].published);
        assert!(!saved.drafts[1].published);
        assert!(drafts.load("P", "r", 5).unwrap().drafts[0].published);
    }

    #[test]
    fn a_jira_reply_is_never_sent_automatically() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path());
        let f = one_finding();
        assert!(
            store
                .enqueue_jira_comment("run", "PROJ-1", "hi", &f, "auto_with_undo")
                .is_err()
        );
        let mut jira = store
            .enqueue_jira_comment("run", "PROJ-1", "hi", &f, "draft")
            .unwrap();
        assert_eq!(jira.mode, "draft");
        assert!(jira.send_at.is_none());
        // Even an old file that says auto_with_undo with a past send time is never due.
        jira.mode = "auto_with_undo".into();
        jira.send_at = Some((chrono::Local::now() - chrono::Duration::hours(1)).to_rfc3339());
        store.save(&jira).unwrap();
        assert!(store.due(chrono::Local::now()).is_empty());
    }

    #[tokio::test]
    async fn a_send_that_stopped_part_way_is_never_repeated_silently() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path());
        let f = one_finding();
        let config = no_radar(tmp.path());
        let bridge = RadarBridge::new(&config.radar, tmp.path());

        // ted stopped while posting the Jira comment.
        let mut stuck = store
            .enqueue_jira_comment("run", "PROJ-1", "hi", &f, "draft")
            .unwrap();
        stuck.status = Status::Sending;
        stuck.in_flight = Some("PROJ-1 için Jira yorumu".into());
        store.save(&stuck).unwrap();

        // While its sender is alive (lock held), it stays Sending and cannot be touched.
        let alive = FileLock::try_acquire(&store.sending_lock(&stuck.id).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(store.load(&stuck.id).unwrap().status, Status::Sending);
        assert!(store.reject(&stuck.id).is_err());
        drop(alive);

        // The sender is gone: the list shows it failed, saying what may have gone out.
        let listed = store.list().unwrap();
        let a = listed.iter().find(|a| a.id == stuck.id).unwrap();
        assert_eq!(a.status, Status::Failed);
        assert!(a.uncertain);
        assert!(
            a.error
                .as_deref()
                .unwrap()
                .contains("PROJ-1 için Jira yorumu")
        );
        // Nothing resends it on its own (runner, CLI): only the person, who saw the warning.
        assert!(
            store
                .due(chrono::Local::now() + chrono::Duration::days(1))
                .is_empty()
        );
        let auto = store
            .approve(&bridge, &stuck.id, &confirmed(&stuck))
            .await
            .unwrap_err();
        assert!(auto.to_string().contains("stopped part-way"), "{auto:#}");
        assert_eq!(store.load(&stuck.id).unwrap().status, Status::Failed);
        // The person can still reject it.
        assert_eq!(store.reject(&stuck.id).unwrap().status, Status::Rejected);

        // Stopped before anything was written: plain failure, a normal retry is fine.
        let mut early = store
            .enqueue_jira_comment("run", "PROJ-2", "hi", &f, "draft")
            .unwrap();
        early.status = Status::Sending;
        store.save(&early).unwrap();
        store.recover_stalled(&early.id).unwrap();
        let early = store.load(&early.id).unwrap();
        assert_eq!(early.status, Status::Failed);
        assert!(!early.uncertain);
    }

    #[tokio::test]
    async fn edit_changes_unsent_text_and_refuses_the_rest() {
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
            .enqueue_pr_review("run", "P", "r", 5, HEAD, &f, "draft", None)
            .await
            .unwrap();
        let edit = |index, text: Option<&str>, delete| Edit {
            expected: store.show(&a.id).unwrap().expected.unwrap_or_default(),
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
            expected: store.show(&a.id).unwrap().expected.unwrap(),
            text: Some("x".into()),
            drafts: vec![],
        };
        assert!(store.edit(&a.id, &text).is_err());
        let jira = store
            .enqueue_jira_comment("run", "PROJ-1", "hi", &f, "draft")
            .unwrap();
        assert_eq!(
            store
                .edit(
                    &jira.id,
                    &Edit {
                        expected: store.show(&jira.id).unwrap().expected.unwrap(),
                        ..text
                    }
                )
                .unwrap()
                .text
                .as_deref(),
            Some("x")
        );
        assert!(
            store
                .edit(
                    &jira.id,
                    &Edit {
                        expected: store.show(&jira.id).unwrap().expected.unwrap(),
                        text: Some(" ".into()),
                        drafts: vec![]
                    }
                )
                .is_err()
        );
        store.reject(&a.id).unwrap();
        assert!(store.edit(&a.id, &edit(0, Some("late"), false)).is_err());
    }

    #[tokio::test]
    async fn held_edit_invalidates_exact_due_snapshot_and_legacy_auto_requires_manual_review() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path());
        let mut a = store
            .enqueue_pr_review(
                "run",
                "P",
                "r",
                5,
                HEAD,
                &one_finding(),
                "auto_with_undo",
                Some(30),
            )
            .await
            .unwrap();
        let now = chrono::Local::now() + chrono::Duration::seconds(31);
        let due = store.due(now).pop().unwrap();
        let edit = Edit {
            expected: store.show(&a.id).unwrap().expected.unwrap(),
            drafts: vec![DraftEdit {
                index: 0,
                text: Some("new".into()),
                delete: false,
            }],
            text: None,
        };
        let edited = store.edit(&a.id, &edit).unwrap();
        assert_eq!(edited.mode, "draft");
        assert!(edited.send_at.is_none());
        assert!(store.due(now).is_empty());
        let config = no_radar(tmp.path());
        let bridge = RadarBridge::new(&config.radar, tmp.path());
        assert!(store.approve_due(&bridge, &due, now).await.is_err());
        assert_eq!(store.load(&a.id).unwrap().status, Status::Pending);

        a = store
            .enqueue_pr_review(
                "run2",
                "P",
                "r",
                6,
                HEAD,
                &one_finding(),
                "auto_with_undo",
                Some(30),
            )
            .await
            .unwrap();
        let drafts = store.drafts_for(&a).unwrap();
        a.snapshot = Some(legacy_fingerprint(&a, &drafts));
        store.save(&a).unwrap();
        let preview = store.show(&a.id).unwrap();
        assert_eq!(preview.expected.unwrap().len(), 64);
        assert!(store.due(now).is_empty());
        assert!(store.approve_due(&bridge, &a, now).await.is_err());
    }

    #[tokio::test]
    async fn enqueue_waits_for_local_claims_and_draft_writer_without_partial_cards() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path());
        let drafts = DraftStore::new(tmp.path());
        let f = one_finding();
        // Both cross-process locks are nonblocking for async callers.
        let global = FileLock::try_acquire(&store.root.join(".claim.lock"))
            .unwrap()
            .unwrap();
        let draft = drafts.try_lock("P", "r", 5).unwrap().unwrap();
        let enqueue = store.enqueue_pr_review("run", "P", "r", 5, HEAD, &f, "draft", None);
        tokio::pin!(enqueue);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(75), &mut enqueue)
                .await
                .is_err()
        );
        assert!(store.list().unwrap().is_empty());
        drop(global);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(75), &mut enqueue)
                .await
                .is_err()
        );
        assert!(store.list().unwrap().is_empty());
        assert!(drafts.load("P", "r", 5).unwrap().drafts.is_empty());
        // The enqueue wait cannot retain the global claim while the draft is locked.
        assert!(
            FileLock::try_acquire(&store.root.join(".claim.lock"))
                .unwrap()
                .is_some()
        );
        drop(draft);
        let a = tokio::time::timeout(std::time::Duration::from_secs(1), &mut enqueue)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
        assert_eq!(drafts.load("P", "r", 5).unwrap().drafts.len(), 1);
        assert_eq!(a.status, Status::Pending);

        let original = drafts.load("P", "r", 5).unwrap();
        let draft = drafts.try_lock("P", "r", 5).unwrap().unwrap();
        let err = store
            .enqueue_pr_review("run2", "P", "r", 5, HEAD, &f, "draft", None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("bekleme süresi doldu"));
        drop(draft);
        assert_eq!(store.list().unwrap().len(), 1);
        assert_eq!(
            serde_json::to_value(drafts.load("P", "r", 5).unwrap()).unwrap(),
            serde_json::to_value(original).unwrap()
        );
    }

    #[tokio::test]
    async fn failed_not_dispatched_marker_clear_keeps_uncertainty_evidence() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path());
        let mut a = store
            .enqueue_pr_review("run", "P", "r", 5, HEAD, &one_finding(), "draft", None)
            .await
            .unwrap();
        let seal = a.snapshot.clone();
        a.status = Status::Sending;
        a.confirmed_writes = 1;
        store
            .mark_in_flight(&mut a, "PR yorumu (second:1)".into())
            .unwrap();
        let obstruct = store.path(&a.id).unwrap().with_extension("tmp");
        std::fs::create_dir(&obstruct).unwrap();
        assert!(store.clear_not_dispatched(&mut a).is_err());
        assert!(a.in_flight.is_some());
        assert!(store.load(&a.id).unwrap().in_flight.is_some());
        std::fs::remove_dir(obstruct).unwrap();
        store.clear_not_dispatched(&mut a).unwrap();
        let stored = store.load(&a.id).unwrap();
        assert!(stored.in_flight.is_none());
        assert_eq!(stored.confirmed_writes, 1);
        assert_eq!(stored.snapshot, seal);
    }

    #[tokio::test]
    async fn receipt_without_active_attempt_recovers_without_replay() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path());
        let runs = RunStore::new(tmp.path());
        let (run, _) = runs.start("test", "manual", "idempotency").unwrap();
        runs.advance_through(&run.id, RunStatus::AwaitingApproval, "queued")
            .unwrap();
        let mut a = store
            .enqueue_pr_review(&run.id, "P", "r", 5, HEAD, &one_finding(), "draft", None)
            .await
            .unwrap();
        a.status = Status::Sending;
        store.save(&a).unwrap();
        store
            .mark_in_flight(&mut a, "PR yorumu (a:1)".into())
            .unwrap();
        let drafts = DraftStore::new(tmp.path());
        let mut saved = drafts.load("P", "r", 5).unwrap();
        saved.drafts[0].published = true;
        drafts.save("P", "r", 5, &saved).unwrap();
        store.confirm_pr_write(&mut a, 0).unwrap();
        let saved = store.load(&a.id).unwrap();
        assert!(saved.in_flight.is_none());
        assert_eq!(saved.confirmed_writes, 1);
        store.recover_stalled(&a.id).unwrap();
        let recovered = store.load(&a.id).unwrap();
        assert_eq!(recovered.status, Status::Failed);
        assert!(!recovered.uncertain);
        assert!(
            recovered
                .error
                .unwrap()
                .contains("1 yorumun gönderimi doğrulandı")
        );
        assert!(store.show(&a.id).unwrap().expected.is_none());
        store.reject(&a.id).unwrap();
        assert_eq!(runs.load(&run.id).unwrap().status, RunStatus::Done);

        // Crash between published flag persistence and approval receipt:
        // still uncertain, no replay, even though the draft is published.
        let mut mid = store
            .enqueue_pr_review("mid", "P", "r", 6, HEAD, &one_finding(), "draft", None)
            .await
            .unwrap();
        mid.status = Status::Sending;
        store.save(&mid).unwrap();
        store
            .mark_in_flight(&mut mid, "PR yorumu (a:1)".into())
            .unwrap();
        let mut d = drafts.load("P", "r", 6).unwrap();
        d.drafts[0].published = true;
        drafts.save("P", "r", 6, &d).unwrap();
        store.recover_stalled(&mid.id).unwrap();
        let recovered = store.load(&mid.id).unwrap();
        assert!(recovered.uncertain);
        assert_eq!(recovered.status, Status::Failed);
        assert_eq!(recovered.confirmed_writes, 0);
        assert!(store.show(&mid.id).unwrap().expected.is_none());
        assert!(drafts.load("P", "r", 6).unwrap().drafts[0].published);
    }

    #[tokio::test]
    async fn enqueue_creates_drafts_and_a_pending_approval() {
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
            .enqueue_pr_review("run", "P", "r", 5, HEAD, &f, "draft", None)
            .await
            .unwrap();
        assert_eq!(a.status, Status::Pending);
        let drafts = DraftStore::new(tmp.path()).load("P", "r", 5).unwrap();
        assert_eq!(drafts.drafts[0].severity, "Öneri");
        assert_eq!(Memory::new(tmp.path()).originals("P", "r", 5).len(), 1);
        assert_eq!(store.list().unwrap().len(), 1);
        assert!(
            store
                .enqueue_pr_review("run", "P", "r", 5, "h1", &f, "auto", None)
                .await
                .is_err()
        );
        assert!(
            store
                .enqueue_pr_review("run", "P", "r", 5, "h1", &f, "auto_with_undo", Some(5))
                .await
                .is_err()
        );
        // A held approval becomes due only after the hold, and not once cancelled.
        let held = store
            .enqueue_pr_review("run", "P", "r", 6, "h2", &f, "auto_with_undo", Some(60))
            .await
            .unwrap();
        assert!(store.due(chrono::Local::now()).is_empty());
        let later = chrono::Local::now() + chrono::Duration::seconds(61);
        assert_eq!(store.due(later).len(), 1);
        store.reject(&held.id).unwrap();
        assert!(store.due(later).is_empty());
        // The Jira reply is its own approval and has no PR drafts.
        let jira = store
            .enqueue_jira_comment("run", "PROJ-1", " Thanks, fixed. ", &f, "draft")
            .unwrap();
        assert_eq!(jira.kind, "jira_comment");
        assert_eq!(jira.text.as_deref(), Some("Thanks, fixed."));
        assert!(store.drafts_for(&jira).unwrap().drafts.is_empty());
        assert!(
            store
                .enqueue_jira_comment("run", "PROJ-1", "  ", &f, "draft")
                .is_err()
        );
        assert_eq!(store.reject(&a.id).unwrap().status, Status::Rejected);
        assert!(store.reject(&a.id).is_err());
    }
}
