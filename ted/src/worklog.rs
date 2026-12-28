//! Daily worklog drafts: collect the day's activity, split the workday across
//! issues, let the user edit the draft, then send it through radar.
//!
//! Explicitly confirmed previews or the configured automatic scheduler share
//! one durable per-day claim. Unknown outcomes are never retried automatically.

use crate::config::{WorklogBackend, WorklogConfig};
use crate::git_diff::git;
use crate::radar_bridge::{RadarBridge, ReadRequest, WriteRequest, valid_date, valid_issue_key};
use anyhow::{Context, Result, bail, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, File, Metadata, OpenOptions},
};
use chrono::{Local, NaiveDate, NaiveTime, TimeZone};
use futures_util::StreamExt;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

mod recovery;
pub(crate) use recovery::PositiveProof;
pub use recovery::{
    CorrectionApply, CorrectionPreview, CorrectionRequest, Inventory, InventoryRow, RecoveryApply,
    RecoveryPreview, RecoveryRequest, WorklogApprovalRequest, correction_apply, correction_preview,
    inventory, recovery_apply, recovery_preview, worklog_approval_prepare,
};

const COMMIT_OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryStatus {
    Draft,
    Sent,
    Failed,
    Blocked,
    Uncertain,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub key: String,
    #[serde(default)]
    pub summary: String,
    pub minutes: u32,
    #[serde(default)]
    pub comment: String,
    /// Number of the user's commits that referenced this issue on the day.
    #[serde(default)]
    pub commits: u32,
    /// Whether the configured Jira query returned this issue.
    #[serde(default)]
    pub from_jira: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub issue_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_summary: Option<String>,
    /// The daily meeting entry.
    #[serde(default)]
    pub meeting: bool,
    pub status: EntryStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Receipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    profile: String,
    site: String,
    actor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Payload {
    backend: String,
    context: Identity,
    issue: String,
    date: String,
    start: String,
    utc_offset: String,
    minutes: u32,
    comment: String,
    attributes: Vec<(String, String)>,
    marker: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Receipt {
    payload: Payload,
    token: String,
    outcome: String,
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blocked_reason: Option<String>,
    /// Prior attempted receipt facts, retained after a positive reconciliation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reconciled_from: Option<ReconciledFrom>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReconciledFrom {
    prior_outcome: String,
    prior_id: Option<String>,
    prior_blocked_reason: Option<String>,
    prior_error: Option<String>,
    prior_note: Option<String>,
    draft_revision: String,
    confirmation: String,
}
#[derive(Debug, Serialize)]
pub struct Preview {
    pub expected: String,
    pub entries: Vec<Payload>,
    pub observe_only: bool,
}
fn digest(data: &impl Serialize) -> Result<String> {
    use sha2::{Digest, Sha256};
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(data)?)))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Draft {
    pub date: String,
    pub prepared_at: String,
    pub target_minutes: u32,
    /// Minutes already in Tempo for the day before this draft was prepared.
    pub already_logged_minutes: u32,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub entries: Vec<Entry>,
    /// Set once the daemon has tried the automatic send for this day.
    #[serde(default)]
    pub auto_send_attempted: bool,
    /// Server-imposed cooldown after an exhausted Tempo 429; unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_not_before: Option<i64>,
    /// At most one deferred automatic retry on the same day.
    #[serde(default)]
    pub auto_rate_retries: u8,
    /// Immutable previous receipts replaced by an explicitly confirmed
    /// correction of a verified no-dispatch attempt. Never deleted on edit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    corrections: Vec<CorrectionRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CorrectionRecord {
    issue: String,
    receipt_before: Receipt,
    prior_error: Option<String>,
    prior_note: Option<String>,
    new_payload: Payload,
    draft_revision: String,
    confirmation: String,
}
const MAX_CORRECTIONS: usize = 64;

impl Draft {
    pub fn total_minutes(&self) -> u32 {
        self.entries.iter().map(|e| e.minutes).sum()
    }

    pub fn has_sent_entries(&self) -> bool {
        !self.corrections.is_empty()
            || self
                .entries
                .iter()
                .any(|e| e.status != EntryStatus::Draft || e.receipt.is_some())
    }
    pub fn revision(&self) -> Result<String> {
        digest(self)
    }

    pub fn manual_recheck_required(&self) -> bool {
        self.entries
            .iter()
            .any(|e| matches!(e.status, EntryStatus::Blocked | EntryStatus::Uncertain))
    }

    pub fn auto_rate_retry_due(&self, now: i64) -> bool {
        self.auto_send_attempted
            && self.auto_rate_retries == 0
            && self.retry_not_before.is_some_and(|t| now >= t)
            && self
                .entries
                .iter()
                .any(|e| e.status != EntryStatus::Sent && e.minutes > 0)
            && self.entries.iter().all(|e| {
                !matches!(e.status, EntryStatus::Uncertain | EntryStatus::Blocked)
                    && (e.status != EntryStatus::Failed
                        || e.receipt
                            .as_ref()
                            .is_some_and(|r| r.outcome == "rate_limited"))
            })
    }
}

/// User edits to a draft: the full list of entries that should remain.
#[derive(Debug, Deserialize)]
pub struct EntryEdit {
    pub key: String,
    pub minutes: u32,
    #[serde(default)]
    pub comment: String,
}

pub struct Store {
    dir: PathBuf,
}
pub struct DayClaim {
    _lock: crate::file_lock::FileLock,
    dir: Dir,
    lock_name: String,
    lock_identity: (u64, u64),
}
fn identity(metadata: &Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}
fn not_link(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        if cap_std::fs::MetadataExt::file_attributes(meta) & 0x400 != 0 {
            return false;
        }
    }
    true
}
fn normal_file(file: &File) -> Result<Metadata> {
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && not_link(&meta) && meta.nlink() == 1,
        "Worklog state must be a single-link regular file"
    );
    Ok(meta)
}
/// Walk from OS root using directory handles; never follow a symlink or junction.
fn open_tree(path: &Path, create: bool) -> Result<Dir> {
    use std::path::Component;
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut root = PathBuf::new();
    let mut names = vec![];
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => root.push(component.as_os_str()),
            Component::Normal(name) => names.push(name.to_owned()),
            Component::CurDir => {}
            Component::ParentDir => bail!("Worklog state path must not contain parent traversal"),
        }
    }
    let mut dir = Dir::open_ambient_dir(root, ambient_authority())?;
    for name in names {
        let component = name.to_string_lossy();
        match dir.symlink_metadata(&name) {
            Ok(meta) => ensure!(
                meta.is_dir() && not_link(&meta),
                "Worklog directory link/reparse point denied: {component}"
            ),
            Err(err) if create && err.kind() == std::io::ErrorKind::NotFound => {
                match dir.create_dir(&name) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(err) => return Err(err.into()),
                }
                let meta = dir.symlink_metadata(&name)?;
                ensure!(
                    meta.is_dir() && not_link(&meta),
                    "Worklog directory link/reparse point denied: {component}"
                );
            }
            Err(err) => return Err(err.into()),
        }
        let next = dir.open_dir_nofollow(&name).with_context(|| {
            format!("Cannot open worklog path component {component} without following links")
        })?;
        let meta = next.dir_metadata()?;
        ensure!(
            meta.is_dir() && not_link(&meta),
            "Worklog opened directory link/reparse point denied: {component}"
        );
        dir = next;
    }
    Ok(dir)
}
fn open_regular(dir: &Dir, name: &str) -> Result<File> {
    let metadata = dir.symlink_metadata(name)?;
    ensure!(
        metadata.is_file() && not_link(&metadata),
        "Worklog state link/non-regular file"
    );
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    let file = dir.open_with(name, &opts)?;
    normal_file(&file)?;
    Ok(file)
}
fn optional_regular(dir: &Dir, name: &str) -> Result<Option<File>> {
    match open_regular(dir, name) {
        Ok(file) => Ok(Some(file)),
        Err(err)
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(err) => Err(err),
    }
}
fn read_regular(dir: &Dir, name: &str) -> Result<Option<String>> {
    let Some(mut file) = optional_regular(dir, name)? else {
        return Ok(None);
    };
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(Some(text))
}
fn atomic_write(dir: &Dir, name: &str, data: &[u8], verify: impl Fn() -> Result<()>) -> Result<()> {
    // Refuse linked destination and never open a predictable temp for truncation.
    optional_regular(dir, name)?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random)
        .map_err(|_| anyhow::anyhow!("Cannot allocate worklog temp name"))?;
    let tmp = format!(".ted-worklog-{:032x}", u128::from_le_bytes(random));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).follow(FollowSymlinks::No);
    let mut file = dir.open_with(&tmp, &opts)?;
    let result = (|| {
        file.write_all(data)?;
        file.sync_all()?;
        let before = normal_file(&file)?;
        drop(file);
        verify()?;
        let current = open_regular(dir, &tmp)?;
        ensure!(
            identity(&before) == identity(&normal_file(&current)?),
            "Worklog temporary file changed"
        );
        drop(current);
        optional_regular(dir, name)?;
        dir.rename(&tmp, dir, name)?;
        #[cfg(unix)]
        {
            dir.try_clone()?.into_std_file().sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = dir.remove_file(&tmp);
    }
    result
}
impl DayClaim {
    fn validate(&self, store: &Store, date: &str) -> Result<()> {
        ensure!(
            self.lock_name == format!("{date}.lock"),
            "Wrong worklog date claim"
        );
        let current = open_tree(&store.dir, false)?;
        ensure!(
            identity(&self.dir.dir_metadata()?) == identity(&current.dir_metadata()?),
            "Worklog state directory moved/replaced"
        );
        let lock = open_regular(&current, &self.lock_name)?;
        ensure!(
            identity(&normal_file(&lock)?) == self.lock_identity,
            "Worklog lock replaced"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedLookup {
    fetched_at: i64,
    data: serde_json::Value,
}

/// Per-day cache of Jira commit lookups (`<state>/worklog/commits-<date>.json`).
pub struct CommitCache {
    dir: PathBuf,
}

impl CommitCache {
    #[cfg(test)]
    fn path(&self, date: &str) -> PathBuf {
        self.dir.join(format!("commits-{date}.json"))
    }

    /// A missing or damaged file is just an empty cache; never follow a link.
    fn load(&self, date: &str) -> std::collections::HashMap<String, CachedLookup> {
        let name = format!("commits-{date}.json");
        open_tree(&self.dir, false)
            .and_then(|dir| read_regular(&dir, &name))
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }
    fn save(
        &self,
        date: &str,
        lookups: &std::collections::HashMap<String, CachedLookup>,
    ) -> Result<()> {
        ensure!(valid_date(date), "Invalid worklog cache date");
        let dir = open_tree(&self.dir, true)?;
        atomic_write(
            &dir,
            &format!("commits-{date}.json"),
            &serde_json::to_vec(lookups)?,
            || {
                ensure!(
                    identity(&dir.dir_metadata()?)
                        == identity(&open_tree(&self.dir, false)?.dir_metadata()?),
                    "Worklog cache directory moved"
                );
                Ok(())
            },
        )
    }
}

const MAX_DRAFT_BYTES: u64 = 16 * 1024 * 1024;

fn bounded_draft_bytes(draft: &Draft) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec_pretty(draft)?;
    ensure!(
        bytes.len() as u64 <= MAX_DRAFT_BYTES,
        "Worklog draft exceeds state size budget"
    );
    Ok(bytes)
}

impl Store {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            dir: state_dir.join("worklog"),
        }
    }

    pub fn commit_cache(&self) -> CommitCache {
        CommitCache {
            dir: self.dir.clone(),
        }
    }

    fn path(&self, date: &str) -> Result<PathBuf> {
        if !valid_date(date) || NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
            bail!("Date must be a valid YYYY-MM-DD day");
        }
        Ok(self.dir.join(format!("{date}.json")))
    }

    pub fn claim(&self, date: &str) -> Result<DayClaim> {
        self.path(date)?;
        let dir = open_tree(&self.dir, true)?;
        let lock_name = format!("{date}.lock");
        match dir.symlink_metadata(&lock_name) {
            Ok(meta) => ensure!(
                meta.is_file() && not_link(&meta),
                "Worklog lock link/reparse point denied"
            ),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        let mut opts = OpenOptions::new();
        opts.read(true)
            .write(true)
            .create(true)
            .follow(FollowSymlinks::No);
        let file = dir.open_with(&lock_name, &opts)?;
        let lock_identity = identity(&normal_file(&file)?);
        let lock = crate::file_lock::FileLock::try_from_file(file.into_std())?
            .context("Worklog day busy; try again after current operation")?;
        let claim = DayClaim {
            _lock: lock,
            dir,
            lock_name,
            lock_identity,
        };
        claim.validate(self, date)?;
        Ok(claim)
    }
    pub fn load(&self, date: &str) -> Result<Option<Draft>> {
        self.path(date)?;
        let dir = match open_tree(&self.dir, false) {
            Ok(dir) => dir,
            Err(err)
                if err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err),
        };
        self.load_from(&dir, date)
    }
    pub fn load_claimed(&self, date: &str, claim: &DayClaim) -> Result<Option<Draft>> {
        claim.validate(self, date)?;
        self.load_from(&claim.dir, date)
    }
    fn load_from(&self, dir: &Dir, date: &str) -> Result<Option<Draft>> {
        let path = self.path(date)?;
        let text = match optional_regular(dir, &format!("{date}.json"))? {
            Some(file) => {
                let mut text = String::new();
                file.take(MAX_DRAFT_BYTES + 1).read_to_string(&mut text)?;
                ensure!(
                    text.len() as u64 <= MAX_DRAFT_BYTES,
                    "Worklog draft exceeds state size budget"
                );
                Some(text)
            }
            None => None,
        };
        match text {
            Some(text) => {
                let mut draft: Draft = serde_json::from_str(&text)
                    .with_context(|| format!("Invalid draft file {}", path.display()))?;
                if draft.date != date {
                    bail!("Worklog draft date mismatch");
                }
                ensure!(
                    draft.corrections.len() <= MAX_CORRECTIONS,
                    "Worklog correction history limit"
                );
                for c in &draft.corrections {
                    ensure!(
                        c.receipt_before.outcome == "not_dispatched"
                            && c.receipt_before.id.is_none()
                            && c.receipt_before.blocked_reason.is_none()
                            && c.receipt_before.reconciled_from.is_none()
                            && c.receipt_before.token == digest(&c.receipt_before.payload)?
                            && valid_issue_key(&c.issue)
                            && c.receipt_before.payload.issue == c.issue
                            && c.receipt_before.payload.date == date
                            && c.new_payload.issue == c.issue
                            && c.new_payload.date == date
                            && c.new_payload.backend == c.receipt_before.payload.backend
                            && c.new_payload.context == c.receipt_before.payload.context
                            && c.draft_revision.len() == 64
                            && c.confirmation
                                == digest(&(
                                    "worklog-no-dispatch-correction-v1",
                                    &c.draft_revision,
                                    &c.receipt_before,
                                    &c.new_payload,
                                ))?
                            && c.confirmation.len() == 64
                            && c.draft_revision
                                .bytes()
                                .chain(c.confirmation.bytes())
                                .all(|b| b.is_ascii_hexdigit()),
                        "Invalid worklog correction history"
                    );
                }
                let mut keys = std::collections::HashSet::new();
                for entry in &mut draft.entries {
                    if !valid_issue_key(&entry.key) || !keys.insert(entry.key.clone()) {
                        bail!("Invalid/duplicate worklog issue");
                    }
                    if let Some(receipt) = &entry.receipt {
                        if receipt.token != digest(&receipt.payload)?
                            || receipt.payload.issue != entry.key
                            || receipt.payload.date != date
                            || receipt.payload.minutes != entry.minutes
                            || receipt.payload.comment != entry.comment.trim()
                        {
                            bail!("Worklog receipt mismatch");
                        }
                        if let Some(history) = &receipt.reconciled_from {
                            ensure!(
                                entry.status == EntryStatus::Sent
                                    && receipt.outcome == "observed"
                                    && history.draft_revision.len() == 64
                                    && history.confirmation.len() == 64
                                    && history
                                        .draft_revision
                                        .bytes()
                                        .chain(history.confirmation.bytes())
                                        .all(|b| b.is_ascii_hexdigit()),
                                "Invalid reconciled worklog history"
                            );
                        }
                        match (entry.status, receipt.outcome.as_str()) {
                            (EntryStatus::Sent, "confirmed" | "observed")
                                if receipt
                                    .id
                                    .as_ref()
                                    .is_some_and(|id| id.parse::<u64>().is_ok_and(|n| n > 0))
                                    && receipt.blocked_reason.is_none() => {}
                            (EntryStatus::Failed, "rate_limited" | "not_dispatched")
                                if receipt.id.is_none() && receipt.blocked_reason.is_none() => {}
                            (EntryStatus::Blocked, "blocked")
                                if receipt.id.is_none()
                                    && receipt.payload.backend == "tempo"
                                    && matches!(
                                        receipt.blocked_reason.as_deref(),
                                        Some("ambiguous_search" | "existing_marker_conflict")
                                    ) => {}
                            (EntryStatus::Uncertain, _) => {}
                            _ => bail!("Inconsistent worklog receipt"),
                        }
                    } else if entry.status == EntryStatus::Blocked {
                        bail!("Blocked worklog has no verified preflight receipt");
                    } else if entry.status == EntryStatus::Failed {
                        entry.status = EntryStatus::Uncertain;
                        entry.error = Some("Legacy failure: remote write may have happened; reconcile before any further submission".into());
                    }
                }
                Ok(Some(draft))
            }
            None => Ok(None),
        }
    }

    /// Atomically writes through the pinned same-directory claim.
    pub fn save_claimed(&self, draft: &Draft, claim: &DayClaim) -> Result<()> {
        claim.validate(self, &draft.date)?;
        atomic_write(
            &claim.dir,
            &format!("{}.json", draft.date),
            &bounded_draft_bytes(draft)?,
            || claim.validate(self, &draft.date),
        )
    }
    /// Persist the result of exactly one already-dispatched attempt. If a
    /// rename succeeded but sync/reporting failed, recognize the same durable
    /// result instead of rewriting or redispatching. Revalidate the pinned
    /// claim and exact attempted revision before every local replacement.
    fn complete_attempt(
        &self,
        draft: &Draft,
        claim: &DayClaim,
        attempted_revision: &str,
    ) -> Result<()> {
        claim.validate(self, &draft.date)?;
        let desired = draft.revision()?;
        let found = self
            .load_claimed(&draft.date, claim)?
            .context("Missing attempted worklog receipt")?
            .revision()?;
        if found == desired {
            #[cfg(unix)]
            claim.dir.try_clone()?.into_std_file().sync_all()?;
            return Ok(());
        }
        ensure!(
            found == attempted_revision,
            "Worklog attempted receipt changed after dispatch; reconcile"
        );
        atomic_write(
            &claim.dir,
            &format!("{}.json", draft.date),
            &bounded_draft_bytes(draft)?,
            || {
                let found = self
                    .load_claimed(&draft.date, claim)?
                    .context("Missing attempted worklog receipt")?
                    .revision()?;
                ensure!(
                    found == attempted_revision,
                    "Worklog attempted receipt changed before result persistence; reconcile"
                );
                Ok(())
            },
        )
    }

    /// For independent local draft initialization. All existing production
    /// lifecycle operations take a claim and use save_claimed instead.
    pub fn save(&self, draft: &Draft) -> Result<()> {
        let claim = self.claim(&draft.date)?;
        self.save_claimed(draft, &claim)
    }
}

/// `90` → `1s 30dk`, `480` → `8s`, `30` → `30dk`.
pub fn format_minutes(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}dk"),
        (h, 0) => format!("{h}s"),
        (h, m) => format!("{h}s {m}dk"),
    }
}

pub fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

/// Whether the daemon should run the day's worklog for `now` (local time).
pub fn is_due(cfg: &WorklogConfig, now: chrono::DateTime<Local>) -> bool {
    use chrono::Datelike;
    let weekday = now.weekday().number_from_monday() as u8;
    let at = NaiveTime::parse_from_str(&cfg.run_at, "%H:%M").ok();
    cfg.workdays.contains(&weekday) && at.is_some_and(|at| now.time() >= at)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Candidate {
    pub key: String,
    pub summary: String,
    pub issue_type: String,
    pub parent: Option<String>,
    pub parent_summary: Option<String>,
    /// Last Jira update, as returned by Jira (ISO 8601).
    pub updated: String,
    pub weight: u32,
    pub commits: u32,
    pub comment: String,
    /// Commit ids already counted, so Bitbucket and local repos never double count.
    pub seen: std::collections::BTreeSet<String>,
}

impl Candidate {
    fn add_commit(&mut self, id: &str, subject: &str, weight: u32) {
        if !id.is_empty() && !self.seen.insert(id.to_string()) {
            return;
        }
        self.commits += 1;
        self.weight += weight;
        let subject = subject.lines().next().unwrap_or("").trim();
        if !subject.is_empty()
            && !self.comment.contains(subject)
            && self.comment.len() + subject.len() < 240
        {
            if !self.comment.is_empty() {
                self.comment.push_str("; ");
            }
            self.comment.push_str(subject);
        }
    }
}

/// Splits `minutes` across candidates in `rounding` steps, weighted by activity.
/// Heavier candidates come first; if there are more candidates than steps the
/// lightest ones get nothing.
pub fn allocate(
    mut candidates: Vec<Candidate>,
    minutes: u32,
    rounding: u32,
) -> Vec<(Candidate, u32)> {
    let rounding = rounding.max(1);
    let units = minutes / rounding;
    if units == 0 || candidates.is_empty() {
        return Vec::new();
    }
    candidates.sort_by(|a, b| b.weight.cmp(&a.weight).then_with(|| a.key.cmp(&b.key)));
    candidates.truncate(units as usize);
    let total_weight: u64 = candidates.iter().map(|c| u64::from(c.weight.max(1))).sum();
    let spare = u64::from(units) - candidates.len() as u64;
    let mut shares: Vec<(u64, u64)> = candidates
        .iter()
        .map(|c| {
            let exact = spare * u64::from(c.weight.max(1));
            (exact / total_weight, exact % total_weight)
        })
        .collect();
    let mut left = spare - shares.iter().map(|(whole, _)| whole).sum::<u64>();
    let mut order: Vec<usize> = (0..shares.len()).collect();
    order.sort_by(|&a, &b| shares[b].1.cmp(&shares[a].1).then(a.cmp(&b)));
    for index in order {
        if left == 0 {
            break;
        }
        shares[index].0 += 1;
        left -= 1;
    }
    candidates
        .into_iter()
        .zip(shares)
        .map(|(c, (extra, _))| (c, ((1 + extra) as u32) * rounding))
        .collect()
}

/// Fetches worklog-able issues (configured types) from Jira, matches them to the
/// day's commits, and fills the workday: meeting first, then the related issues.
pub async fn prepare(
    bridge: &RadarBridge<'_>,
    cfg: &WorklogConfig,
    cache: &CommitCache,
    date: &str,
) -> Result<Draft> {
    let day = NaiveDate::parse_from_str(date, "%Y-%m-%d").context("Date must use YYYY-MM-DD")?;
    let mut warnings = Vec::new();

    let mut candidates = jira_candidates(bridge, cfg, date, &mut warnings).await?;
    let meeting = pick_meeting(cfg, &mut candidates, &mut warnings);
    // Other issues of the meeting type only joined the search for the meeting entry.
    candidates.retain(|c| {
        cfg.issue_types
            .iter()
            .any(|t| t.trim().eq_ignore_ascii_case(c.issue_type.trim()))
    });

    if cfg.bitbucket_commits {
        let mut keys: Vec<String> = candidates.iter().map(|c| c.key.clone()).collect();
        keys.extend(candidates.iter().filter_map(|c| c.parent.clone()));
        keys.sort();
        keys.dedup();
        if keys.len() > MAX_COMMIT_LOOKUPS {
            warnings.push(format!(
                "Only the first {MAX_COMMIT_LOOKUPS} issues were checked for commits"
            ));
            keys.truncate(MAX_COMMIT_LOOKUPS);
        }
        // Lookups are cached per issue and day: a finished day never changes, today's
        // lookups stay valid for a few minutes. Only the misses reach Jira.
        let mut stored = cache.load(date);
        let now = chrono::Utc::now().timestamp();
        let past_day = day < Local::now().date_naive();
        let mut results = Vec::new();
        let mut missing = Vec::new();
        for key in keys {
            match stored.get(&key) {
                Some(hit) if past_day || now - hit.fetched_at < TODAY_CACHE_SECONDS => {
                    results.push((key, hit.data.clone()));
                }
                _ => missing.push(key),
            }
        }
        let rate_limited = std::sync::atomic::AtomicBool::new(false);
        let lookups = futures_util::stream::iter(missing.into_iter().map(|key| {
            let rate_limited = &rate_limited;
            async move {
                // After a rate limit, hammering on only makes it worse; skip the rest.
                if rate_limited.load(std::sync::atomic::Ordering::Relaxed) {
                    return (key, None);
                }
                let result = bridge
                    .read(ReadRequest::JiraCommits {
                        key: &key,
                        from: date,
                        to: date,
                    })
                    .await;
                if let Err(error) = &result
                    && format!("{error:#}").contains("429")
                {
                    rate_limited.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                (key, Some(result))
            }
        }))
        .buffer_unordered(COMMIT_LOOKUP_PARALLELISM)
        .collect::<Vec<_>>()
        .await;
        let mut failed = 0;
        let mut skipped = 0;
        let mut first_error = None;
        for (key, result) in lookups {
            match result {
                Some(Ok(data)) => {
                    stored.insert(
                        key.clone(),
                        CachedLookup {
                            fetched_at: now,
                            data: data.clone(),
                        },
                    );
                    results.push((key, data));
                }
                Some(Err(error)) => {
                    failed += 1;
                    first_error.get_or_insert_with(|| format!("{key}: {error:#}"));
                }
                None => skipped += 1,
            }
        }
        if let Err(error) = cache.save(date, &stored) {
            warnings.push(format!("Commit cache could not be saved: {error:#}"));
        }
        if let Some(error) = first_error {
            warnings.push(format!(
                "Commits could not be read for {failed} issue(s); first error: {error}"
            ));
        }
        if skipped > 0 {
            warnings.push(format!(
                "Jira rate limit hit; {skipped} issue(s) were not checked for commits. Prepare again in a minute: the ones already read are cached"
            ));
        }
        for (key, data) in results {
            let commits: Vec<(String, String)> = data["commits"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| authored_by(c, &cfg.commit_authors))
                .map(|c| {
                    (
                        c["id"].as_str().unwrap_or("").to_string(),
                        c["message"].as_str().unwrap_or("").to_string(),
                    )
                })
                .collect();
            credit(&mut candidates, &key, &commits);
        }
    }

    let pattern = Regex::new(&cfg.key_pattern).context("Invalid worklog.key_pattern")?;
    for repo in &cfg.repos {
        match commits_for_day(repo, day).await {
            Ok(commits) => {
                for (hash, source, subject) in commits {
                    let text = format!("{subject} {source}");
                    let mut keys: Vec<&str> =
                        pattern.find_iter(&text).map(|m| m.as_str()).collect();
                    keys.sort();
                    keys.dedup();
                    for key in keys {
                        credit(&mut candidates, key, &[(hash.clone(), subject.clone())]);
                    }
                }
            }
            Err(error) => warnings.push(format!("{}: {error:#}", repo.display())),
        }
    }

    let mut already = 0u32;
    if cfg.backend == WorklogBackend::Tempo {
        match bridge
            .read(ReadRequest::TempoWorklogs {
                from: date,
                to: date,
            })
            .await
        {
            Ok(data) => {
                already = data["total_seconds"]
                    .as_u64()
                    .unwrap_or(0)
                    .min(u64::from(u32::MAX)) as u32
                    / 60;
            }
            Err(error) => warnings.push(format!("Tempo: {error:#}")),
        }
    }

    let mut remaining = cfg.day_minutes.saturating_sub(already);
    if remaining == 0 {
        warnings.push("The day is already fully logged".into());
    }
    let mut entries = Vec::new();
    if let Some(meeting) = meeting {
        let minutes = cfg.meeting.minutes.min(remaining);
        if minutes > 0 {
            remaining -= minutes;
            let comment = cfg.meeting.comment.clone();
            entries.push(entry(meeting, minutes, comment, true));
        }
    }

    let mut related: Vec<Candidate> = candidates
        .iter()
        .filter(|c| c.commits > 0)
        .cloned()
        .collect();
    if related.is_empty() && remaining > 0 {
        related = fallback(&candidates, date);
        if related.is_empty() {
            warnings.push("No worklog-able issues found for this day".into());
        } else {
            warnings.push(
                "No commits found for this day; time was given to the most recently updated issue(s)"
                    .into(),
            );
        }
    }
    for (c, minutes) in allocate(related, remaining, cfg.rounding_minutes) {
        let comment = if c.comment.is_empty() {
            cfg.default_comment.clone()
        } else {
            c.comment.clone()
        };
        entries.push(entry(c, minutes, comment, false));
    }

    Ok(Draft {
        date: date.to_string(),
        prepared_at: Local::now().to_rfc3339(),
        target_minutes: cfg.day_minutes,
        already_logged_minutes: already,
        warnings,
        entries,
        auto_send_attempted: false,
        retry_not_before: None,
        auto_rate_retries: 0,
        corrections: vec![],
    })
}

const MAX_COMMIT_LOOKUPS: usize = 60;
/// Jira rate-limits bursts, so look commits up two at a time.
const COMMIT_LOOKUP_PARALLELISM: usize = 2;
/// How long today's commit lookups are reused.
const TODAY_CACHE_SECONDS: i64 = 600;

fn entry(c: Candidate, minutes: u32, comment: String, meeting: bool) -> Entry {
    Entry {
        key: c.key,
        summary: c.summary,
        minutes,
        comment,
        commits: c.commits,
        from_jira: true,
        issue_type: c.issue_type,
        parent: c.parent,
        parent_summary: c.parent_summary,
        meeting,
        status: EntryStatus::Draft,
        receipt: None,
        error: None,
        note: None,
    }
}

/// Types to fetch: the worklog types plus the meeting issue type, so the meeting
/// issue is found even when its type is not an ordinary worklog type.
fn fetched_types(cfg: &WorklogConfig) -> Vec<String> {
    let mut types = cfg.issue_types.clone();
    if cfg.meeting.minutes > 0
        && cfg.meeting.issue.is_none()
        && let Some(meeting) = cfg.meeting.issue_type.as_deref()
        && !types
            .iter()
            .any(|t| t.trim().eq_ignore_ascii_case(meeting.trim()))
    {
        types.push(meeting.trim().to_string());
    }
    types
}

/// Builds the candidate JQL from the template.
pub fn candidate_jql(cfg: &WorklogConfig, date: &str) -> String {
    let types = fetched_types(cfg)
        .iter()
        .map(|t| format!("\"{}\"", t.trim()))
        .collect::<Vec<_>>()
        .join(", ");
    cfg.jql
        .replace("{issue_types}", &types)
        .replace("{date}", date)
}

async fn jira_candidates(
    bridge: &RadarBridge<'_>,
    cfg: &WorklogConfig,
    date: &str,
    warnings: &mut Vec<String>,
) -> Result<Vec<Candidate>> {
    let jql = candidate_jql(cfg, date);
    let data = bridge
        .read(ReadRequest::JiraSearch {
            jql: &jql,
            fields: "summary,status,issuetype,parent,updated",
            limit: 100,
        })
        .await
        .context("Cannot load worklog issues from Jira")?;
    if let Some(note) = crate::radar_bridge::incomplete_search(&data) {
        warnings.push(note);
    }
    Ok(parse_candidates(&data, &fetched_types(cfg)))
}

/// Keeps issues whose type is one of `issue_types` (case-insensitive).
pub fn parse_candidates(data: &serde_json::Value, issue_types: &[String]) -> Vec<Candidate> {
    let wanted: Vec<String> = issue_types
        .iter()
        .map(|t| t.trim().to_lowercase())
        .collect();
    data["issues"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|issue| {
            let key = issue["key"].as_str().filter(|k| valid_issue_key(k))?;
            let fields = &issue["fields"];
            let issue_type = fields["issuetype"]["name"]
                .as_str()
                .unwrap_or("")
                .to_string();
            if !wanted.contains(&issue_type.to_lowercase()) {
                return None;
            }
            Some(Candidate {
                key: key.to_string(),
                summary: fields["summary"].as_str().unwrap_or("").to_string(),
                issue_type,
                parent: fields["parent"]["key"]
                    .as_str()
                    .filter(|k| valid_issue_key(k))
                    .map(str::to_string),
                parent_summary: fields["parent"]["fields"]["summary"]
                    .as_str()
                    .map(str::to_string),
                updated: fields["updated"].as_str().unwrap_or("").to_string(),
                ..Candidate::default()
            })
        })
        .collect()
}

/// Removes and returns the meeting issue: the configured key, or the most
/// recently updated candidate of the configured type.
fn pick_meeting(
    cfg: &WorklogConfig,
    candidates: &mut Vec<Candidate>,
    warnings: &mut Vec<String>,
) -> Option<Candidate> {
    if cfg.meeting.minutes == 0 {
        return None;
    }
    if let Some(key) = &cfg.meeting.issue {
        let found = candidates.iter().position(|c| &c.key == key);
        return Some(match found {
            Some(index) => candidates.remove(index),
            None => Candidate {
                key: key.clone(),
                ..Candidate::default()
            },
        });
    }
    let wanted = cfg.meeting.issue_type.as_deref()?.trim().to_lowercase();
    let index = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.issue_type.to_lowercase() == wanted)
        .max_by(|(_, a), (_, b)| a.updated.cmp(&b.updated))
        .map(|(i, _)| i);
    match index {
        Some(index) => Some(candidates.remove(index)),
        None => {
            warnings.push(format!(
                "No open \"{}\" issue found for the meeting entry",
                cfg.meeting.issue_type.as_deref().unwrap_or("")
            ));
            None
        }
    }
}

/// Credits commits on `key` to the candidate with that key, or, when `key` is a
/// parent, to every candidate under it. A commit is counted once per candidate.
fn credit(candidates: &mut [Candidate], key: &str, commits: &[(String, String)]) {
    if commits.is_empty() {
        return;
    }
    let direct = candidates.iter().any(|c| c.key == key);
    for c in candidates.iter_mut() {
        let weight = if c.key == key {
            2
        } else if !direct && c.parent.as_deref() == Some(key) {
            1
        } else {
            continue;
        };
        for (id, subject) in commits {
            c.add_commit(id, subject, weight);
        }
    }
}

fn authored_by(commit: &serde_json::Value, authors: &[String]) -> bool {
    if authors.is_empty() {
        return true;
    }
    let name = commit["author"].as_str().unwrap_or("").to_lowercase();
    let email = commit["author_email"].as_str().unwrap_or("").to_lowercase();
    authors.iter().any(|a| {
        let a = a.trim().to_lowercase();
        !a.is_empty() && (a == name || a == email)
    })
}

/// Issues updated on `date`, or else the single most recently updated issue.
fn fallback(candidates: &[Candidate], date: &str) -> Vec<Candidate> {
    let today: Vec<Candidate> = candidates
        .iter()
        .filter(|c| c.updated.starts_with(date))
        .cloned()
        .collect();
    if !today.is_empty() {
        return today;
    }
    candidates
        .iter()
        .max_by(|a, b| a.updated.cmp(&b.updated))
        .cloned()
        .into_iter()
        .collect()
}

/// `(hash, source ref, subject)` of the configured git user's commits on `day`, across all refs.
async fn commits_for_day(repo: &Path, day: NaiveDate) -> Result<Vec<(String, String, String)>> {
    let email = git(repo, &["config", "user.email"], 1024)
        .await
        .context("git user.email is not set")?;
    let email = email.trim();
    if email.is_empty() {
        bail!("git user.email is not set");
    }
    let next = day.succ_opt().context("Invalid date")?;
    let author = format!("--author={email}");
    let since = format!("--since={day} 00:00:00");
    let until = format!("--until={next} 00:00:00");
    let out = git(
        repo,
        &[
            "log",
            "--all",
            "--source",
            "--no-merges",
            "--fixed-strings",
            &author,
            &since,
            &until,
            "--format=%H%x1f%S%x1f%s",
        ],
        COMMIT_OUTPUT_LIMIT,
    )
    .await?;
    let mut seen = std::collections::HashSet::new();
    Ok(out
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\u{1f}');
            let hash = parts.next()?;
            let source = parts.next()?.to_string();
            let subject = parts.next()?.to_string();
            seen.insert(hash.to_string())
                .then_some((hash.to_string(), source, subject))
        })
        .collect())
}

/// Replaces the draft's unsent entries with the user's edits. Sent entries stay as they are.
pub fn apply_edits(draft: &mut Draft, edits: Vec<EntryEdit>) -> Result<()> {
    let sent: Vec<Entry> = draft
        .entries
        .iter()
        .filter(|e| e.status != EntryStatus::Draft || e.receipt.is_some())
        .cloned()
        .collect();
    let mut entries = Vec::new();
    for edit in edits {
        let key = edit.key.trim().to_string();
        if !valid_issue_key(&key) {
            bail!("Invalid issue key: {key}");
        }
        if edit.minutes > 24 * 60 || edit.comment.len() > 4000 {
            bail!("Entry for {key} is too long");
        }
        if let Some(entry) = sent.iter().find(|e| e.key == key) {
            if !entries.iter().any(|e: &Entry| e.key == key) {
                entries.push(entry.clone());
            }
            continue;
        }
        if entries.iter().any(|e| e.key == key) {
            bail!("Duplicate entry for {key}");
        }
        let previous = draft.entries.iter().find(|e| e.key == key);
        entries.push(Entry {
            key: key.clone(),
            summary: previous.map(|p| p.summary.clone()).unwrap_or_default(),
            minutes: edit.minutes,
            comment: edit.comment.trim().to_string(),
            commits: previous.map_or(0, |p| p.commits),
            from_jira: previous.is_some_and(|p| p.from_jira),
            issue_type: previous.map(|p| p.issue_type.clone()).unwrap_or_default(),
            parent: previous.and_then(|p| p.parent.clone()),
            parent_summary: previous.and_then(|p| p.parent_summary.clone()),
            meeting: previous.is_some_and(|p| p.meeting),
            status: previous
                .filter(|p| p.minutes == edit.minutes && p.comment == edit.comment.trim())
                .map_or(EntryStatus::Draft, |p| p.status),
            receipt: None,
            error: previous
                .filter(|p| p.minutes == edit.minutes && p.comment == edit.comment.trim())
                .and_then(|p| p.error.clone()),
            note: previous
                .filter(|p| p.minutes == edit.minutes && p.comment == edit.comment.trim())
                .and_then(|p| p.note.clone()),
        });
    }
    // Keep sent rows even if the client omitted them. Preserve original positions
    // for retries, and append genuinely new rows in the supplied order.
    let mut ordered = Vec::new();
    for old in &draft.entries {
        if let Some(index) = entries.iter().position(|e| e.key == old.key) {
            ordered.push(entries.remove(index));
        } else if old.status != EntryStatus::Draft || old.receipt.is_some() {
            ordered.push(old.clone());
        }
    }
    ordered.extend(entries);
    let mut previous_starts = std::collections::HashMap::new();
    let mut offset = 0u64;
    for entry in &draft.entries {
        if entry.status != EntryStatus::Draft || entry.receipt.is_some() {
            previous_starts.insert(entry.key.as_str(), offset);
        }
        offset += u64::from(entry.minutes);
    }
    offset = 0;
    for entry in &ordered {
        if let Some(previous) = previous_starts.get(entry.key.as_str()) {
            ensure!(
                *previous == offset,
                "Edit would shift a previously attempted worklog start time: {}",
                entry.key
            );
        }
        offset += u64::from(entry.minutes);
    }
    if (draft.auto_send_attempted || draft.retry_not_before.is_some())
        && digest(&draft.entries)? != digest(&ordered)?
    {
        // An edited plan is not automatically authorized by the earlier scheduler attempt.
        draft.auto_rate_retries = 1;
    }
    draft.entries = ordered;
    Ok(())
}

const WORKLOG_RATE_RETRIES: u32 = 2;
const MAX_INLINE_WAIT_SECONDS: u64 = 30;
const DEFAULT_COOLDOWN_SECONDS: u64 = 60;

/// Only typed verified 429 reports reach this parser.
fn rate_wait(header: Option<&str>, attempt: u32, now: i64) -> u64 {
    if let Some(raw) = header {
        if let Ok(seconds) = raw.parse::<u64>() {
            return seconds.max(1);
        }
        if let Ok(date) = chrono::DateTime::parse_from_rfc2822(raw) {
            return date.timestamp().saturating_sub(now).max(1) as u64;
        }
        return DEFAULT_COOLDOWN_SECONDS;
    }
    5 * (1u64 << attempt.min(2))
}

impl Payload {
    fn request<'a>(
        &'a self,
        context: &'a str,
        token: &'a str,
        observe_only: bool,
    ) -> WriteRequest<'a> {
        if self.backend == "tempo" {
            WriteRequest::TempoWorklogAdd {
                observe_only,
                exact_context: context,
                exact_token: token,
                issue: &self.issue,
                date: &self.date,
                start: &self.start,
                minutes: self.minutes,
                comment: &self.comment,
                attributes: &self.attributes,
                idempotency_key: &self.marker,
            }
        } else {
            WriteRequest::JiraWorklogAdd {
                exact_context: context,
                exact_token: token,
                issue: &self.issue,
                date: &self.date,
                start: &self.start,
                utc_offset: &self.utc_offset,
                minutes: self.minutes,
                comment: &self.comment,
            }
        }
    }
}
pub async fn preview(
    bridge: &RadarBridge<'_>,
    cfg: &WorklogConfig,
    draft: &Draft,
) -> Result<Preview> {
    if draft.entries.iter().any(|e| {
        e.status == EntryStatus::Uncertain
            || (e.status == EntryStatus::Failed && e.receipt.is_none())
    }) {
        bail!("Worklog has an uncertain previous write; reconcile before any further submission");
    }
    let context: Identity = serde_json::from_value(bridge.worklog_context().await?)
        .context("Radar exact worklog identity required")?;
    if [&context.profile, &context.site, &context.actor]
        .iter()
        .any(|s| s.trim().is_empty() || s.chars().any(char::is_control))
    {
        bail!("Invalid Radar worklog identity");
    }
    let day = NaiveDate::parse_from_str(&draft.date, "%Y-%m-%d")?;
    let mut cursor = NaiveTime::parse_from_str(&cfg.start, "%H:%M")?;
    let mut attributes: Vec<_> = cfg.attributes.clone().into_iter().collect();
    attributes.sort();
    if cfg.backend == WorklogBackend::Tempo
        && attributes.iter().any(|(k, v)| {
            k.is_empty()
                || v.is_empty()
                || k.trim() != k
                || v.trim() != v
                || k.contains('=')
                || k.chars().any(char::is_control)
                || v.chars().any(char::is_control)
        })
    {
        bail!("Ambiguous/noncanonical Tempo attributes");
    }
    let blocked = draft
        .entries
        .iter()
        .find(|e| e.status == EntryStatus::Blocked)
        .map(|e| e.key.as_str());
    let observe_only = draft
        .entries
        .iter()
        .find(|e| e.status == EntryStatus::Blocked)
        .and_then(|e| e.receipt.as_ref())
        .is_some_and(|r| r.blocked_reason.as_deref() != Some("ambiguous_search"));
    let mut entries = Vec::new();
    for e in &draft.entries {
        let start = cursor.format("%H:%M").to_string();
        let (next, overflow) =
            cursor.overflowing_add_signed(chrono::TimeDelta::minutes(i64::from(e.minutes)));
        if overflow != 0 {
            bail!("Worklog timeline crosses midnight");
        }
        cursor = next;
        if e.minutes == 0 {
            continue;
        }
        let payload = Payload {
            backend: if cfg.backend == WorklogBackend::Tempo {
                "tempo"
            } else {
                "jira"
            }
            .into(),
            context: context.clone(),
            issue: e.key.clone(),
            date: draft.date.clone(),
            start: start.clone(),
            utc_offset: if cfg.backend == WorklogBackend::Jira {
                local_offset(day, &start)
            } else {
                String::new()
            },
            minutes: e.minutes,
            comment: e.comment.trim().to_owned(),
            attributes: if cfg.backend == WorklogBackend::Tempo {
                attributes.clone()
            } else {
                vec![]
            },
            marker: if cfg.backend == WorklogBackend::Tempo {
                format!("[ted:{}:{}]", draft.date, e.key)
            } else {
                String::new()
            },
        };
        if e.receipt.as_ref().is_some_and(|r| payload != r.payload) {
            bail!(
                "Previously attempted worklog payload changed for {}; reconcile before sending",
                e.key
            );
        }
        if e.status == EntryStatus::Sent || blocked.is_some_and(|key| key != e.key) {
            continue;
        }
        payload
            .request(
                &serde_json::to_string(&context)?,
                &digest(&payload)?,
                observe_only,
            )
            .args()?;
        entries.push(payload);
    }
    Ok(Preview {
        expected: digest(&(draft, &entries, observe_only))?,
        entries,
        observe_only,
    })
}

/// Only local state persistence is retried; the closure cannot run Radar.
async fn retry_local_receipt(mut save: impl FnMut() -> Result<()>) -> Result<()> {
    for delay in [0, 75, 150, 300] {
        if delay > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        }
        match save(){
            Ok(())=>return Ok(()),
            Err(err) if delay==300 => return Err(err).context("Worklog result could not be persisted; durable attempted fence remains where available. Do not retry the remote write"),
            Err(_)=>{}
        }
    }
    unreachable!()
}
async fn persist_attempt_result(
    store: &Store,
    draft: &Draft,
    claim: &DayClaim,
    attempted_revision: &str,
) -> Result<()> {
    retry_local_receipt(|| store.complete_attempt(draft, claim, attempted_revision)).await
}

/// Recomputes identity and immutable preview under caller's cross-process day lock.
/// Before *every* dispatch, persist an uncertain receipt; a crash cannot reopen it.
pub async fn send(
    bridge: &RadarBridge<'_>,
    cfg: &WorklogConfig,
    store: &Store,
    draft: &mut Draft,
    expected: &str,
    claim: &DayClaim,
) -> Result<()> {
    claim.validate(store, &draft.date)?;
    let saved = store
        .load_claimed(&draft.date, claim)?
        .context("No saved worklog draft")?;
    if saved.revision()? != draft.revision()? {
        bail!("Worklog draft changed; reload before sending");
    }
    let now = chrono::Utc::now().timestamp();
    if let Some(until) = draft.retry_not_before.filter(|t| *t > now) {
        bail!(
            "Worklog rate-limit cooldown active; retry after {} (no worklog dispatched)",
            chrono::DateTime::from_timestamp(until, 0)
                .map(|t| t.to_rfc3339())
                .unwrap_or_else(|| until.to_string())
        );
    }
    let plan = preview(bridge, cfg, draft).await?;
    if plan.expected != expected {
        bail!("Worklog preview changed; preview and confirm again");
    }
    if plan.entries.is_empty() {
        if draft.retry_not_before.take().is_some() {
            store.save_claimed(draft, claim)?;
        }
        return Ok(());
    }
    draft.retry_not_before = None;
    for (number, payload) in plan.entries.into_iter().enumerate() {
        let index = draft
            .entries
            .iter()
            .position(|e| e.key == payload.issue)
            .context("Missing worklog entry")?;
        if number > 0 && payload.backend == "tempo" {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        let recheck = draft.entries[index].status == EntryStatus::Blocked;
        let prior_reason = draft.entries[index]
            .receipt
            .as_ref()
            .and_then(|r| r.blocked_reason.clone());
        let observe_only = plan.observe_only;
        let token = digest(&payload)?;
        let context = serde_json::to_string(&payload.context)?;
        let mut attempt = 0;
        loop {
            let entry = &mut draft.entries[index];
            entry.status = EntryStatus::Uncertain;
            entry.error = Some("Dispatch outcome unknown; do not retry".into());
            entry.receipt = Some(Receipt {
                payload: payload.clone(),
                token: token.clone(),
                outcome: "attempted".into(),
                id: None,
                blocked_reason: prior_reason.clone(),
                reconciled_from: None,
            });
            store.save_claimed(draft, claim)?;
            claim.validate(store, &draft.date)?;
            let attempted_revision = draft.revision()?;
            ensure!(
                store
                    .load_claimed(&draft.date, claim)?
                    .context("Missing attempted worklog receipt")?
                    .revision()?
                    == attempted_revision,
                "Worklog attempted receipt changed before dispatch"
            );
            let result = bridge
                .write(payload.request(&context, &token, observe_only))
                .await;
            let entry = &mut draft.entries[index];
            let receipt = entry.receipt.as_mut().unwrap();
            let data = match result {
                Ok(data)
                    if data["exact_worklog"] == 1
                        && data["token"] == token
                        && data["context"] == serde_json::to_value(&payload.context)?
                        && data["backend"] == payload.backend
                        && data["issue"] == payload.issue =>
                {
                    data
                }
                Ok(_) => {
                    entry.error = Some(
                        "Invalid exact worklog receipt; remote write may have happened".into(),
                    );
                    persist_attempt_result(store, draft, claim, &attempted_revision).await?;
                    return Ok(());
                }
                Err(err) => {
                    entry.error = Some(format!("Uncertain worklog outcome: {err:#}"));
                    persist_attempt_result(store, draft, claim, &attempted_revision).await?;
                    return Ok(());
                }
            };
            match data["outcome"].as_str() {
                Some(outcome @ ("confirmed" | "observed"))
                    if (!observe_only || outcome == "observed")
                        && data["receipt_id"]
                            .as_str()
                            .is_some_and(|s| s.parse::<u64>().is_ok_and(|n| n > 0)) =>
                {
                    receipt.outcome = outcome.into();
                    let confirmed_id = data["receipt_id"].as_str().unwrap();
                    receipt.id = Some(confirmed_id.to_owned());
                    receipt.blocked_reason = None;
                    entry.status = EntryStatus::Sent;
                    entry.error = None;
                    entry.note = (outcome == "observed")
                        .then(|| "Verified existing worklog; not written again".into());
                    persist_attempt_result(store, draft, claim, &attempted_revision).await.with_context(||format!("Radar evidence: {} {} remote receipt ID {confirmed_id}; local persistence not confirmed. Do not resend; reconcile",payload.backend,payload.issue))?;
                    break;
                }
                Some("rate_limited")
                    if data["retry_after"].is_null() || data["retry_after"].is_string() =>
                {
                    receipt.outcome = if recheck { "blocked" } else { "rate_limited" }.into();
                    entry.status = if recheck {
                        EntryStatus::Blocked
                    } else {
                        EntryStatus::Failed
                    };
                    entry.error = Some(
                        if recheck {
                            "Previous preflight blocker remains; verified HTTP 429 during recheck"
                        } else {
                            "Verified HTTP 429"
                        }
                        .into(),
                    );
                    let wait = rate_wait(
                        data["retry_after"].as_str(),
                        attempt,
                        chrono::Utc::now().timestamp(),
                    );
                    let retry = !recheck
                        && attempt < WORKLOG_RATE_RETRIES
                        && wait <= MAX_INLINE_WAIT_SECONDS;
                    let wait = if retry {
                        wait
                    } else {
                        wait.max(DEFAULT_COOLDOWN_SECONDS)
                    };
                    draft.retry_not_before = Some(
                        chrono::Utc::now()
                            .timestamp()
                            .saturating_add(i64::try_from(wait).unwrap_or(i64::MAX)),
                    );
                    persist_attempt_result(store, draft, claim, &attempted_revision).await?;
                    if !retry {
                        return Ok(());
                    }
                    attempt += 1;
                    tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                    draft.retry_not_before = None;
                }
                Some("not_dispatched") => {
                    receipt.outcome = if recheck { "blocked" } else { "not_dispatched" }.into();
                    entry.status = if recheck {
                        EntryStatus::Blocked
                    } else {
                        EntryStatus::Failed
                    };
                    entry.error = Some(match data["message"].as_str() {
                        Some(message) => format!(
                            "Verified no dispatch; preview again: {}",
                            message.chars().take(300).collect::<String>()
                        ),
                        None => "Verified no dispatch; preview again".into(),
                    });
                    if recheck {
                        entry.error = Some(format!(
                            "Previous preflight blocker remains; {}",
                            entry.error.as_deref().unwrap_or("no dispatch")
                        ));
                    }
                    persist_attempt_result(store, draft, claim, &attempted_revision).await?;
                    return Ok(());
                }
                Some("blocked") if payload.backend == "tempo" => {
                    receipt.outcome = "blocked".into();
                    // A known conflicting marker cannot be cleared by a later
                    // unreadable/empty search. Unknown reason is conservative.
                    let reason = if observe_only || data["blocked_reason"] != "ambiguous_search" {
                        "existing_marker_conflict"
                    } else {
                        "ambiguous_search"
                    };
                    receipt.blocked_reason = Some(reason.into());
                    entry.status = EntryStatus::Blocked;
                    let reason = data["message"]
                        .as_str()
                        .unwrap_or("Remote search evidence ambiguous");
                    entry.error = Some(format!(
                        "Verified no creation POST; {}. Only the same exact payload may be rechecked; other rows paused",
                        reason.chars().take(300).collect::<String>()
                    ));
                    // Recheck is strictly manual, including remaining rows once resolved.
                    draft.auto_send_attempted = true;
                    draft.auto_rate_retries = 1;
                    persist_attempt_result(store, draft, claim, &attempted_revision).await?;
                    return Ok(());
                }
                _ => {
                    entry.error = Some(
                        "Worklog response does not prove a confirmed write; reconcile manually"
                            .into(),
                    );
                    persist_attempt_result(store, draft, claim, &attempted_revision).await?;
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

fn local_offset(day: NaiveDate, start: &str) -> String {
    let time = NaiveTime::parse_from_str(start, "%H:%M").unwrap_or_default();
    let seconds = Local
        .from_local_datetime(&day.and_time(time))
        .earliest()
        .map_or(0, |dt| dt.offset().local_minus_utc());
    let sign = if seconds < 0 { '-' } else { '+' };
    let seconds = seconds.unsigned_abs();
    format!("{sign}{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60)
}

/// A worklog already entered in Tempo, shown on the day timeline.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Logged {
    pub key: String,
    pub summary: String,
    /// Minutes since midnight when the entry starts, when Tempo reports a time.
    pub start_minute: Option<u32>,
    pub minutes: u32,
    pub comment: String,
}

/// Reads the worklogs already entered for `date`. Only Tempo can list them.
pub async fn logged(
    bridge: &RadarBridge<'_>,
    cfg: &WorklogConfig,
    date: &str,
) -> Result<Vec<Logged>> {
    if cfg.backend != WorklogBackend::Tempo {
        return Ok(Vec::new());
    }
    let data = bridge
        .read(ReadRequest::TempoWorklogs {
            from: date,
            to: date,
        })
        .await?;
    Ok(parse_logged(&data))
}

pub fn parse_logged(data: &serde_json::Value) -> Vec<Logged> {
    let mut list: Vec<Logged> = data["worklogs"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|log| {
            let key = log["issue"]["key"]
                .as_str()
                .or_else(|| log["key"].as_str())?;
            let seconds = log["timeSpentSeconds"].as_u64()?;
            let started = ["started", "dateStarted", "timeStarted"]
                .iter()
                .find_map(|field| log[*field].as_str());
            Some(Logged {
                key: key.to_string(),
                summary: log["issue"]["summary"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                start_minute: started.and_then(start_minute),
                minutes: seconds.div_ceil(60).min(u64::from(u32::MAX)) as u32,
                comment: log["comment"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect();
    list.sort_by_key(|l| l.start_minute.unwrap_or(u32::MAX));
    list
}

/// `2026-12-15T09:30:00.000` / `2026-12-15 09:30:00` / bare `09:30:00` → minutes.
fn start_minute(text: &str) -> Option<u32> {
    let time = text.split(['T', ' ']).next_back()?;
    let mut parts = time.split(':');
    let hour: u32 = parts.next()?.parse().ok()?;
    let minute: u32 = parts.next()?.get(..2)?.parse().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(key: &str, weight: u32) -> Candidate {
        Candidate {
            key: key.into(),
            weight,
            ..Candidate::default()
        }
    }

    #[test]
    fn allocation_fills_the_day_in_rounding_steps_by_weight() {
        let out = allocate(
            vec![
                candidate("A-1", 1),
                candidate("B-1", 4),
                candidate("C-1", 1),
            ],
            480,
            15,
        );
        let minutes: Vec<_> = out.iter().map(|(c, m)| (c.key.as_str(), *m)).collect();
        assert_eq!(minutes.iter().map(|(_, m)| m).sum::<u32>(), 480);
        assert_eq!(minutes[0].0, "B-1");
        assert!(minutes[0].1 > minutes[1].1);
        assert!(minutes.iter().all(|(_, m)| m % 15 == 0));
    }

    #[test]
    fn allocation_drops_light_candidates_when_time_is_short() {
        let out = allocate(vec![candidate("A-1", 1), candidate("B-1", 3)], 15, 15);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0.key, "B-1");
        assert!(allocate(vec![candidate("A-1", 1)], 10, 15).is_empty());
    }

    #[test]
    fn edits_keep_sent_entries_and_reject_bad_keys() {
        let mut draft = Draft {
            date: "2026-12-15".into(),
            prepared_at: String::new(),
            target_minutes: 480,
            already_logged_minutes: 0,
            warnings: Vec::new(),
            auto_send_attempted: false,
            retry_not_before: None,
            auto_rate_retries: 0,
            corrections: vec![],
            entries: vec![
                Entry {
                    key: "A-1".into(),
                    summary: "Sent".into(),
                    minutes: 60,
                    comment: String::new(),
                    commits: 0,
                    from_jira: true,
                    issue_type: String::new(),
                    parent: None,
                    parent_summary: None,
                    meeting: false,
                    status: EntryStatus::Sent,
                    receipt: None,
                    error: None,
                    note: None,
                },
                Entry {
                    key: "B-1".into(),
                    summary: "Draft".into(),
                    minutes: 60,
                    comment: String::new(),
                    commits: 2,
                    from_jira: false,
                    issue_type: String::new(),
                    parent: None,
                    parent_summary: None,
                    meeting: false,
                    status: EntryStatus::Draft,
                    receipt: None,
                    error: None,
                    note: None,
                },
            ],
        };
        apply_edits(
            &mut draft,
            vec![
                EntryEdit {
                    key: "A-1".into(),
                    minutes: 5,
                    comment: String::new(),
                },
                EntryEdit {
                    key: "B-1".into(),
                    minutes: 90,
                    comment: "x".into(),
                },
                EntryEdit {
                    key: "C-1".into(),
                    minutes: 30,
                    comment: String::new(),
                },
            ],
        )
        .unwrap();
        assert_eq!(draft.entries.len(), 3);
        assert_eq!(draft.entries[0].minutes, 60);
        assert_eq!(draft.entries[1].minutes, 90);
        assert_eq!(draft.entries[1].commits, 2);
        assert!(
            apply_edits(
                &mut draft,
                vec![EntryEdit {
                    key: "bad".into(),
                    minutes: 1,
                    comment: String::new()
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn local_offset_is_formatted_with_sign() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let offset = local_offset(day, "09:00");
        assert_eq!(offset.len(), 6);
        assert!(offset.starts_with('+') || offset.starts_with('-'));
    }

    #[test]
    fn jql_lists_configured_types_and_date() {
        let cfg = WorklogConfig {
            issue_types: vec!["Dev Task".into(), "Bugfix Task".into()],
            ..WorklogConfig::default()
        };
        let jql = candidate_jql(&cfg, "2026-12-15");
        assert!(jql.contains(r#"issuetype in ("Dev Task", "Bugfix Task")"#));
        assert!(jql.contains(r#"resolved >= "2026-12-15""#));
    }

    #[test]
    fn jql_also_fetches_the_meeting_issue_type() {
        let mut cfg = WorklogConfig {
            issue_types: vec!["Dev Task".into()],
            ..WorklogConfig::default()
        };
        cfg.meeting.issue_type = Some("Ops Task".into());
        let jql = candidate_jql(&cfg, "2026-12-15");
        assert!(jql.contains(r#"issuetype in ("Dev Task", "Ops Task")"#));
        // Already a worklog type: not added twice (case-insensitive).
        cfg.meeting.issue_type = Some("dev task".into());
        assert!(candidate_jql(&cfg, "2026-12-15").contains(r#"issuetype in ("Dev Task")"#));
        // A fixed meeting issue needs no extra type.
        cfg.meeting.issue_type = Some("Ops Task".into());
        cfg.meeting.issue = Some("OPS-1".into());
        assert!(candidate_jql(&cfg, "2026-12-15").contains(r#"issuetype in ("Dev Task")"#));
    }

    #[test]
    fn commits_credit_sub_tasks_once_and_parents_spread_to_children() {
        let mut list = vec![
            Candidate {
                key: "A-2".into(),
                parent: Some("A-1".into()),
                ..Candidate::default()
            },
            Candidate {
                key: "A-3".into(),
                parent: Some("A-1".into()),
                ..Candidate::default()
            },
        ];
        let commit = vec![("h1".to_string(), "A-2 work".to_string())];
        credit(&mut list, "A-2", &commit);
        credit(&mut list, "A-2", &commit);
        credit(&mut list, "A-1", &[("h2".into(), "A-1 story".into())]);
        assert_eq!((list[0].commits, list[0].weight), (2, 3));
        assert_eq!((list[1].commits, list[1].weight), (1, 1));
        assert_eq!(list[0].comment, "A-2 work; A-1 story");
    }

    #[test]
    fn fallback_prefers_issues_updated_that_day() {
        let c = |key: &str, updated: &str| Candidate {
            key: key.into(),
            updated: updated.into(),
            ..Candidate::default()
        };
        let list = vec![c("A-1", "2026-12-10T10:00"), c("A-2", "2026-12-14T10:00")];
        assert_eq!(fallback(&list, "2026-12-15")[0].key, "A-2");
        let list = vec![c("A-1", "2026-12-15T10:00"), c("A-2", "2026-12-15T11:00")];
        assert_eq!(fallback(&list, "2026-12-15").len(), 2);
        assert_eq!(format_minutes(90), "1s 30dk");
        assert_eq!(format_minutes(480), "8s");
    }

    #[test]
    fn parses_tempo_worklogs_for_the_timeline() {
        let data = serde_json::json!({"worklogs":[
            {"issue":{"key":"A-2","summary":"Later"},"timeSpentSeconds":1800,"started":"2026-12-15 13:00:00.000","comment":"x"},
            {"issue":{"key":"A-1"},"timeSpentSeconds":90,"started":"2026-12-15T09:30:00.000+0300"},
            {"issue":{"key":"A-3"},"timeSpentSeconds":600},
            {"timeSpentSeconds":60}
        ]});
        let list = parse_logged(&data);
        let got: Vec<_> = list
            .iter()
            .map(|l| (l.key.as_str(), l.start_minute, l.minutes))
            .collect();
        assert_eq!(
            got,
            [
                ("A-1", Some(570), 2),
                ("A-2", Some(780), 30),
                ("A-3", None, 10)
            ]
        );
        assert_eq!(list[1].summary, "Later");
    }

    #[test]
    fn commit_cache_roundtrips_and_ignores_damaged_files() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("ted-commit-cache-{}", std::process::id()));
        let cache = Store::new(&dir).commit_cache();
        assert!(cache.load("2026-12-15").is_empty());
        let mut lookups = std::collections::HashMap::new();
        lookups.insert(
            "A-1".to_string(),
            CachedLookup {
                fetched_at: 7,
                data: serde_json::json!({"commits": []}),
            },
        );
        cache.save("2026-12-15", &lookups).unwrap();
        assert_eq!(cache.load("2026-12-15")["A-1"].fetched_at, 7);
        std::fs::write(cache.path("2026-12-16"), "not json").unwrap();
        assert!(cache.load("2026-12-16").is_empty());
        assert!(cache.save("nope", &lookups).is_err());
        std::fs::remove_dir_all(dir).ok();
    }
    #[test]
    fn retry_after_respects_seconds_and_http_date_and_never_retries_other_errors() {
        assert_eq!(rate_wait(Some("120"), 0, 0), 120);
        assert_eq!(rate_wait(Some("Thu, 01 Jan 1970 00:02:00 GMT"), 0, 0), 120);
        assert_eq!(rate_wait(None, 1, 0), 10);
        assert_eq!(rate_wait(Some("invalid"), 0, 0), 60);
    }
    #[test]
    fn worklog_claim_pins_directory_and_refuses_linked_destination() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let store = Store::new(&root.join("state"));
        let draft:Draft=serde_json::from_value(serde_json::json!({"date":"2026-12-15","prepared_at":"","target_minutes":60,"already_logged_minutes":0,"entries":[{"key":"DEMO-1","minutes":60,"status":"draft"}]})).unwrap();
        store.save(&draft).unwrap();
        let sentinel = root.join("sentinel");
        std::fs::write(&sentinel, "untouched").unwrap();
        let old_tmp = store.dir.join("2026-12-15.json.tmp");
        std::fs::hard_link(&sentinel, &old_tmp).unwrap();
        store.save(&draft).unwrap();
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "untouched");
        let date_path = store.path(&draft.date).unwrap();
        std::fs::remove_file(&date_path).unwrap();
        std::fs::hard_link(&sentinel, &date_path).unwrap();
        assert!(store.save(&draft).is_err());
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "untouched");
        std::fs::remove_file(&date_path).unwrap();
        store.save(&draft).unwrap();
        let claim = store.claim(&draft.date).unwrap();
        // On Windows cap directory handles may prevent rename outright; that
        // is equally fail-closed. If rename is possible, replacement must fail.
        let renamed = root.join("old-worklog");
        if std::fs::rename(&store.dir, &renamed).is_ok() {
            std::fs::create_dir(&store.dir).unwrap();
            assert!(store.save_claimed(&draft, &claim).is_err());
            assert!(store.load_claimed(&draft.date, &claim).is_err());
            assert!(!date_path.exists());
        }
    }

    #[test]
    fn worklog_parent_link_rejected_without_creating_external_state() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let real = root.join("real");
        std::fs::create_dir(&real).unwrap();
        let link = root.join("linked");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        #[cfg(windows)]
        {
            let result = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&real)
                .output()
                .unwrap();
            assert!(result.status.success(), "junction fixture creation failed");
        }
        let store = Store::new(&link.join("nested"));
        let err = match store.claim("2026-12-15") {
            Ok(_) => panic!("linked parent accepted"),
            Err(err) => err,
        };
        assert!(format!("{err:#}").contains("linked"));
        assert!(!real.join("nested").exists());
        #[cfg(windows)]
        std::fs::remove_dir(&link).unwrap();
    }
    #[test]
    fn exact_wire_payload_golden_vectors_match_radar_contract() {
        for (backend, token) in [
            (
                "jira",
                "b170c69ddf7ae7d6bc6a7f0bef9452c300bb31e0a37edbb60d24f34bf16c567f",
            ),
            (
                "tempo",
                "99a84bd08f9c8a5e43ebd53e3a6b9c90005dd932ab54df56bc9a9e2be6d44917",
            ),
        ] {
            let payload = Payload {
                backend: backend.into(),
                context: Identity {
                    profile: "fixture".into(),
                    site: "https://jira.example/rest/api/2".into(),
                    actor: "me".into(),
                },
                issue: "DEMO-1".into(),
                date: "2026-12-15".into(),
                start: "09:00".into(),
                utc_offset: if backend == "jira" { "+00:00" } else { "" }.into(),
                minutes: 60,
                comment: "fixture".into(),
                attributes: if backend == "tempo" {
                    vec![("_Account_".into(), "a".into())]
                } else {
                    vec![]
                },
                marker: if backend == "tempo" {
                    "[ted:2026-12-15:DEMO-1]"
                } else {
                    ""
                }
                .into(),
            };
            assert_eq!(digest(&payload).unwrap(), token);
        }
    }
    #[tokio::test]
    async fn worklog_local_result_retry_never_replays_and_identical_durable_is_accepted() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(&root.path().canonicalize().unwrap());
        let mut draft:Draft=serde_json::from_value(serde_json::json!({"date":"2026-12-15","prepared_at":"","target_minutes":60,"already_logged_minutes":0,"entries":[{"key":"DEMO-1","minutes":60,"status":"uncertain"}]})).unwrap();
        let payload = Payload {
            backend: "jira".into(),
            context: Identity {
                profile: "fixture".into(),
                site: "https://jira.example/rest/api/2".into(),
                actor: "me".into(),
            },
            issue: "DEMO-1".into(),
            date: draft.date.clone(),
            start: "09:00".into(),
            utc_offset: "+00:00".into(),
            minutes: 60,
            comment: String::new(),
            attributes: vec![],
            marker: String::new(),
        };
        draft.entries[0].receipt = Some(Receipt {
            token: digest(&payload).unwrap(),
            payload,
            outcome: "attempted".into(),
            id: None,
            blocked_reason: None,
            reconciled_from: None,
        });
        store.save(&draft).unwrap();
        let claim = store.claim(&draft.date).unwrap();
        let attempted = draft.revision().unwrap();
        let mut confirmed = draft.clone();
        confirmed.entries[0].status = EntryStatus::Sent;
        let receipt = confirmed.entries[0].receipt.as_mut().unwrap();
        receipt.outcome = "confirmed".into();
        receipt.id = Some("17".into());
        // Simulated local disk errors after exactly one confirmed external
        // result. Exhaustion keeps the durable attempted revision intact.
        let mut saves = 0;
        let failed = retry_local_receipt(|| {
            saves += 1;
            bail!("synthetic persistence failure")
        })
        .await;
        assert!(failed.is_err());
        assert_eq!(saves, 4);
        assert_eq!(
            store
                .load_claimed(&draft.date, &claim)
                .unwrap()
                .unwrap()
                .revision()
                .unwrap(),
            attempted
        );
        saves = 0;
        retry_local_receipt(|| {
            saves += 1;
            if saves < 3 {
                bail!("synthetic transient persistence failure")
            }
            store.complete_attempt(&confirmed, &claim, &attempted)
        })
        .await
        .unwrap();
        assert_eq!(saves, 3);
        let durable = store.load_claimed(&draft.date, &claim).unwrap().unwrap();
        assert_eq!(durable.entries[0].status, EntryStatus::Sent);
        assert_eq!(
            durable.entries[0].receipt.as_ref().unwrap().id.as_deref(),
            Some("17")
        );
        // Handles a completed rename followed by failed fsync/report without
        // replacing or accepting a different result.
        store
            .complete_attempt(&confirmed, &claim, &attempted)
            .unwrap();
        confirmed.entries[0].receipt.as_mut().unwrap().id = Some("18".into());
        assert!(
            store
                .complete_attempt(&confirmed, &claim, &attempted)
                .is_err()
        );
        assert_eq!(
            store
                .load_claimed(&draft.date, &claim)
                .unwrap()
                .unwrap()
                .entries[0]
                .receipt
                .as_ref()
                .unwrap()
                .id
                .as_deref(),
            Some("17")
        );
    }
}
