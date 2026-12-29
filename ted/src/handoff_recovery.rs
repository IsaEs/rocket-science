//! Bounded inspection and pinned publication of local handoff recovery records. Inspection
//! deliberately returns neither launch/rollback tokens nor provider IDs,
//! contexts, paths, or raw process evidence. An observation never grants
//! rollback, clear, launch, or workspace ownership authority.
use crate::{
    atomic_file::{self, Staged},
    radar_bridge::valid_issue_key,
    work::{LaunchState, Store, Work},
};
use anyhow::{Context, Result, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, Metadata, OpenOptions},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    io::{ErrorKind, Read, Write},
    path::Path,
};

pub(crate) const MAX_FENCE: u64 = u32::MAX as u64;
const WORK_LIMIT: usize = 4 * 1024 * 1024;
const EPOCH_LIMIT: usize = 64;
const MAX_SESSIONS: usize = 256;

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}
fn no_link(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        !m.file_type().is_symlink() && cap_std::fs::MetadataExt::file_attributes(m) & 0x400 == 0
    }
    #[cfg(not(windows))]
    {
        !m.file_type().is_symlink()
    }
}
fn open_issue(root: &Path, key: &str) -> Result<Dir> {
    ensure!(
        key.len() <= 80 && valid_issue_key(key),
        "Invalid handoff issue key"
    );
    // Same root boundary as agent_live: ancestors are trusted configuration
    // (e.g. /var aliases are usable), but the state root itself and every
    // child directory must be opened nofollow.
    let name = root.file_name().context("Handoff state root has no name")?;
    let parent = root
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut dir = Dir::open_ambient_dir(std::fs::canonicalize(parent)?, ambient_authority())
        .context("Cannot open handoff state parent")?;
    for name in [
        name,
        std::ffi::OsStr::new("work"),
        std::ffi::OsStr::new(key),
    ] {
        let before = dir
            .symlink_metadata(name)
            .context("Handoff record directory unavailable")?;
        ensure!(
            before.is_dir() && no_link(&before),
            "Linked handoff record directory denied"
        );
        let next = dir
            .open_dir_nofollow(name)
            .context("Cannot open handoff record directory without following links")?;
        let after = next.dir_metadata()?;
        ensure!(
            after.is_dir() && no_link(&after) && same_file(&before, &after),
            "Handoff record directory changed"
        );
        dir = next;
    }
    Ok(dir)
}
#[derive(PartialEq, Eq)]
pub(crate) struct FileFact {
    pub bytes: Vec<u8>,
    identity: (u64, u64),
}
fn read(dir: &Dir, name: &str, limit: usize) -> Result<Option<FileFact>> {
    let before = match dir.symlink_metadata(name) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => anyhow::bail!("Handoff state file metadata unavailable"),
    };
    ensure!(
        before.is_file() && no_link(&before) && before.nlink() == 1 && before.len() <= limit as u64,
        "Unsafe or oversized handoff state file"
    );
    let file = dir
        .open_with(
            name,
            OpenOptions::new().read(true).follow(FollowSymlinks::No),
        )
        .context("Cannot safely read handoff state file")?;
    let opened = file.metadata()?;
    ensure!(
        opened.is_file()
            && no_link(&opened)
            && opened.nlink() == 1
            && same_file(&before, &opened)
            && opened.len() <= limit as u64,
        "Handoff state file changed or is unsafe"
    );
    let mut bytes = vec![];
    (&file).take((limit + 1) as u64).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    let named = dir.symlink_metadata(name)?;
    ensure!(
        bytes.len() <= limit
            && after.len() == bytes.len() as u64
            && same_file(&opened, &after)
            && same_file(&opened, &named)
            && named.is_file()
            && no_link(&named)
            && named.nlink() == 1
            && after.modified()? == opened.modified()?,
        "Handoff state file changed while reading"
    );
    Ok(Some(FileFact {
        bytes,
        identity: (opened.dev(), opened.ino()),
    }))
}
fn parse_epoch(file: Option<&FileFact>) -> Result<u64> {
    let Some(file) = file else { return Ok(0) };
    let text = std::str::from_utf8(&file.bytes)
        .context("Invalid handoff epoch")?
        .trim();
    ensure!(
        !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()),
        "Invalid handoff epoch"
    );
    let value = text.parse::<u64>().context("Invalid handoff epoch")?;
    ensure!(value <= MAX_FENCE, "Handoff epoch exceeds fence limit");
    Ok(value)
}
pub(crate) fn next_fence(value: u64) -> Result<u64> {
    ensure!(
        value < MAX_FENCE,
        "Handoff owner generation/epoch exhausted; review manually"
    );
    Ok(value + 1)
}
pub(crate) fn epoch(root: &Path, key: &str) -> Result<u64> {
    let dir = open_issue(root, key)?;
    parse_epoch(read(&dir, "handoff-epoch", EPOCH_LIMIT)?.as_ref())
}
#[derive(PartialEq, Eq)]
pub(crate) struct RecoverySnapshot {
    dir_identity: (u64, u64),
    pub current: FileFact,
    pub backup: Option<FileFact>,
    epoch: Option<FileFact>,
}
impl RecoverySnapshot {
    pub(crate) fn read(root: &Path, key: &str) -> Result<Self> {
        let dir = open_issue(root, key)?;
        Self::read_at(&dir)
    }

    fn read_at(dir: &Dir) -> Result<Self> {
        let m = dir.dir_metadata()?;
        Ok(Self {
            dir_identity: (m.dev(), m.ino()),
            current: read(dir, "work.json", WORK_LIMIT)?
                .context("Handoff work record not found")?,
            backup: read(dir, "work.pre-handoff.json", WORK_LIMIT)?,
            epoch: read(dir, "handoff-epoch", EPOCH_LIMIT)?,
        })
    }
    pub(crate) fn current_work(&self, key: &str) -> Result<Work> {
        let w: Work = serde_json::from_slice(&self.current.bytes)
            .map_err(|_| anyhow::anyhow!("Invalid handoff work record"))?;
        ensure!(
            w.key == key && w.owner_generation <= MAX_FENCE && w.sessions.len() <= MAX_SESSIONS,
            "Handoff work identity/generation or session count invalid"
        );
        Ok(w)
    }
    pub(crate) fn old_work(&self, key: &str) -> Result<Option<Work>> {
        let Some(file) = &self.backup else {
            return Ok(None);
        };
        let w: Work = serde_json::from_slice(&file.bytes)
            .map_err(|_| anyhow::anyhow!("Invalid handoff recovery point"))?;
        ensure!(
            w.key == key
                && w.owner_generation == 0
                && w.sessions.len() <= MAX_SESSIONS
                && w.sessions.iter().all(|s| s.handoff.is_none()),
            "Rollback backup is not a generation-zero non-handoff baseline"
        );
        Ok(Some(w))
    }
    pub(crate) fn epoch(&self) -> Result<u64> {
        parse_epoch(self.epoch.as_ref())
    }
    fn pin(&self, root: &Path, key: &str) -> Result<Dir> {
        let dir = open_issue(root, key)?;
        ensure!(
            *self == Self::read_at(&dir)?,
            "Handoff record, recovery point or epoch changed; inspect again"
        );
        Ok(dir)
    }

    fn check_scope(&self, root: &Path, key: &str) -> Result<()> {
        let dir = open_issue(root, key)?;
        ensure!(
            atomic_file::identity(&dir.dir_metadata()?) == self.dir_identity,
            "Handoff issue directory identity changed; inspect recovery records"
        );
        Ok(())
    }

    /// Create the generation-zero recovery point inside the exact pinned
    /// directory. A partial exclusive write remains a manual recovery/hold
    /// condition, never followed or silently removed.
    pub(crate) fn preserve(&self, root: &Path, key: &str) -> Result<()> {
        let dir = self.pin(root, key)?;
        ensure!(self.backup.is_none(), "Recovery point already exists");
        self.check_scope(root, key)?;
        let identity = atomic_file::write_new(
            &dir,
            OsStr::new("work.pre-handoff.json"),
            &self.current.bytes,
        )
        .context("Cannot preserve recovery point; inspect partial recovery files")?;
        let fact = read(&dir, "work.pre-handoff.json", WORK_LIMIT)?
            .context("Recovery point missing after creation")?;
        ensure!(
            fact.identity == identity && fact.bytes == self.current.bytes,
            "Recovery point could not be verified; inspect manually"
        );
        self.check_scope(root, key)?;
        Ok(())
    }

    /// Single-file replacements inside one pinned directory. This is not a
    /// crash-atomic multi-file transaction: after archival or epoch advance,
    /// a failure is explicitly a recovery condition. Never erase unknown
    /// files or roll the epoch backwards.
    pub(crate) fn restore(
        &self,
        root: &Path,
        key: &str,
        archive: &str,
        next_epoch: u64,
        event: &[u8],
    ) -> Result<()> {
        let dir = self.pin(root, key)?;
        let backup = self.backup.as_ref().context("Recovery point missing")?;
        ensure!(
            next_fence(self.epoch()?)? == next_epoch,
            "Rollback epoch changed"
        );
        ensure!(
            atomic_file::leaf_identity(&dir, OsStr::new(archive))?.is_none(),
            "Existing rollback archive; inspect manually"
        );

        // Stage both complete replacements before touching archive/epoch/work.
        let epoch_bytes = next_epoch.to_string().into_bytes();
        let staged_epoch = Staged::new(&dir, &epoch_bytes)?;
        let staged_work = Staged::new(&dir, &backup.bytes)?;
        self.check_scope(root, key)?;
        ensure!(
            *self == Self::read_at(&dir)?,
            "Rollback record changed while staging"
        );
        let archive_id = atomic_file::write_new(&dir, OsStr::new(archive), &self.current.bytes)
            .context("Rollback archive creation failed; inspect recovery records")?;
        let archived = read(&dir, archive, WORK_LIMIT)?.context("Rollback archive missing")?;
        ensure!(
            archived.identity == archive_id && archived.bytes == self.current.bytes,
            "Rollback archive could not be verified; inspect recovery records"
        );

        self.check_scope(root, key)?;
        ensure!(
            *self == Self::read_at(&dir)?,
            "Rollback record changed after archive; inspect recovery records"
        );
        // Advance epoch first, never undo it after a partial failure.
        let epoch_id = staged_epoch
            .publish(
                OsStr::new("handoff-epoch"),
                self.epoch.as_ref().map(|f| f.identity),
            )
            .context("Rollback epoch publication failed; inspect recovery records")?;
        let epoch_now = FileFact {
            bytes: epoch_bytes,
            identity: epoch_id,
        };
        self.check_scope(root, key)?;
        ensure!(
            read(&dir, "handoff-epoch", EPOCH_LIMIT)?.as_ref() == Some(&epoch_now)
                && read(&dir, "work.json", WORK_LIMIT)?.as_ref() == Some(&self.current)
                && read(&dir, "work.pre-handoff.json", WORK_LIMIT)?.as_ref() == Some(backup)
                && read(&dir, archive, WORK_LIMIT)?.as_ref() == Some(&archived),
            "Rollback state changed after epoch advance; inspect recovery records"
        );
        let work_id = staged_work
            .publish(OsStr::new("work.json"), Some(self.current.identity))
            .context("Rollback restore failed after epoch advance; inspect recovery records")?;
        let work_now = FileFact {
            bytes: backup.bytes.clone(),
            identity: work_id,
        };
        self.check_scope(root, key)?;
        ensure!(
            read(&dir, "work.json", WORK_LIMIT)?.as_ref() == Some(&work_now)
                && read(&dir, "handoff-epoch", EPOCH_LIMIT)?.as_ref() == Some(&epoch_now)
                && read(&dir, "work.pre-handoff.json", WORK_LIMIT)?.as_ref() == Some(backup)
                && read(&dir, archive, WORK_LIMIT)?.as_ref() == Some(&archived),
            "Restored rollback state changed; inspect recovery records"
        );
        dir.remove_file("work.pre-handoff.json")
            .context("Rollback applied; recovery point cleanup failed, inspect manually")?;
        self.check_scope(root, key)?;
        // Timeline is best effort and conveys no authority. Never append via
        // a stale or linked leaf, even when the core restore succeeded.
        let _ = append_event(&dir, event);
        Ok(())
    }

    pub(crate) fn recheck(&self, root: &Path, key: &str) -> Result<()> {
        ensure!(
            *self == Self::read(root, key)?,
            "Handoff record, recovery point or epoch changed; inspect again"
        );
        Ok(())
    }
}
fn append_event(dir: &Dir, bytes: &[u8]) -> Result<()> {
    let name = OsStr::new("events.jsonl");
    let expected = atomic_file::leaf_identity(dir, name)?;
    if let Some(expected) = expected {
        let mut options = OpenOptions::new();
        options.append(true).follow(FollowSymlinks::No);
        let mut file = dir.open_with(name, &options)?;
        ensure!(
            atomic_file::regular_identity(&file.metadata()?)? == expected
                && atomic_file::leaf_identity(dir, name)? == Some(expected),
            "Timeline identity changed"
        );
        file.write_all(bytes)?;
    } else {
        atomic_file::write_new(dir, name, bytes)?;
    }
    Ok(())
}

/// Bounded rollback is only supported for an unchanged ordinary-session
/// baseline plus a single explicitly bound handoff target. Restoring the
/// whole backup otherwise could erase a new ordinary writer or rewind its
/// launch identity while a process on another checkout is still running.
/// No multi-checkout transaction or process-lifetime lease is inferred.
pub(crate) fn rollback_source<'a>(
    current: &'a Work,
    old: &Work,
) -> Result<&'a crate::work::AgentSession> {
    let mut ids = BTreeSet::new();
    ensure!(
        current
            .sessions
            .iter()
            .all(|s| safe_record_id(&s.id) && ids.insert(&s.id)),
        "Ambiguous or invalid current session record ID"
    );
    ids.clear();
    ensure!(
        old.sessions
            .iter()
            .all(|s| safe_record_id(&s.id) && ids.insert(&s.id)),
        "Ambiguous or invalid recovery session record ID"
    );
    let ordinary: Vec<_> = current
        .sessions
        .iter()
        .filter(|s| s.handoff.is_none())
        .collect();
    ensure!(
        ordinary == old.sessions.iter().collect::<Vec<_>>(),
        "Rollback would remove or change an ordinary session; reconcile it explicitly"
    );
    let targets: Vec<_> = current
        .sessions
        .iter()
        .filter(|s| s.handoff.is_some())
        .collect();
    ensure!(
        targets.len() == 1 && current.owner_generation == 1,
        "Rollback of multiple handoffs or a changed generation requires a wider transaction"
    );
    let target = targets[0];
    let h = target.handoff.as_ref().context("Handoff target missing")?;
    let source = ordinary
        .into_iter()
        .find(|s| s.id == h.source_record_id)
        .context("Handoff source missing from recovery baseline")?;
    ensure!(
        h.approved_generation == current.owner_generation
            && h.source_provider == "copilot"
            && source.is_copilot()
            && !source.external_id.is_empty()
            && h.source_external_id == source.external_id
            && crate::workspace::CliProvider::for_session(target)
                == Some(crate::workspace::CliProvider::Claude)
            && target.cwd == source.cwd
            && target.repo == source.repo
            && target.branch == source.branch
            && target.package == source.package,
        "Handoff source, target or owner generation changed"
    );
    Ok(source)
}

fn safe_record_id(s: &str) -> bool {
    s.strip_prefix('s')
        .is_some_and(|d| !d.is_empty() && d.len() <= 10 && d.bytes().all(|b| b.is_ascii_digit()))
}

/// Same typed read for CLI, MCP and authenticated HTTP. No approval/claim
/// token, no mutation digest, no path or UUID, no source summary or transcript.
/// Read checks do not acquire checkout/issue locks; actual native launch and
/// rollback must repeat their guarded admission, and are not offered here.
pub fn inspect(root: &Path, key: &str, expected_generation: Option<u64>) -> Result<Value> {
    let snapshot = RecoverySnapshot::read(root, key)?;
    let work = snapshot.current_work(key)?;
    ensure!(
        expected_generation.is_none_or(|g| g == work.owner_generation),
        "Handoff owner generation changed; inspect again"
    );
    let epoch = snapshot.epoch()?;
    let backup_status = match snapshot.old_work(key) {
        Ok(None) => "missing",
        Ok(Some(_)) if work.owner_generation == 0 => "generation_zero_recovery_point",
        Ok(Some(_)) => "baseline_present",
        Err(_) => "invalid",
    };
    let store = Store::new(root);
    let mut ids = BTreeSet::new();
    let mut rows = vec![];
    let mut process_block = false;
    for row in &work.sessions {
        ensure!(
            safe_record_id(&row.id) && ids.insert(&row.id),
            "Ambiguous or invalid session record ID"
        );
        let Some(h) = &row.handoff else { continue };
        let state = h.state();
        let live = crate::agent_inventory::session_liveness(root, key, row);
        let completed_exit = store.completed_exit_verified(key, row);
        let started = matches!(state, LaunchState::Live | LaunchState::Interrupted);
        let process_gate = if state == LaunchState::Starting {
            "blocked_starting"
        } else if live.state != crate::agent_live::LiveState::Recorded
            || (started && !completed_exit)
            || (!started && live.evidence.is_some())
        {
            "blocked_unverified_exit"
        } else {
            "recorded_evidence_only"
        };
        process_block |= process_gate != "recorded_evidence_only";
        let pending_snapshot = if state == LaunchState::Pending {
            if store.preflight_loaded(&work, key, &row.id).is_ok() {
                "observed"
            } else {
                "refused"
            }
        } else {
            "not_applicable"
        };
        rows.push(json!({"record_id":row.id,"launch_state":state,
            "state_inferred_from_legacy_flag":h.launch_state.is_none(),
            "approved_generation":h.approved_generation,
            "generation_matches":h.approved_generation==work.owner_generation,
            "claim_recorded":!h.claim_token.is_empty(),
            "claim_from":h.claim_from,
            "completed_process_recorded":h.completed_process.is_some(),
            "completed_process_exit_verified":completed_exit,
            "liveness":live.state,"liveness_reason":live.reason,
            "pending_snapshot_observation":pending_snapshot,
            "rollback_process_observation":process_gate}));
    }
    let (ordinary_scope, source_ownership_observation) = match snapshot.old_work(key) {
        Ok(Some(ref old)) if work.owner_generation != 0 => match rollback_source(&work, old) {
            Ok(source) => {
                let ownership = crate::agent_inventory::source_ownership(root, key, source);
                ("unchanged_bound_source", ownership.handoff_basis)
            }
            Err(_) => ("blocked_changed_or_multiple_sessions", "not_applicable"),
        },
        _ => ("not_applicable", "not_applicable"),
    };
    let rollback = if rows.is_empty() || work.owner_generation == 0 {
        "not_applicable"
    } else if backup_status != "baseline_present"
        || epoch == MAX_FENCE
        || process_block
        || ordinary_scope != "unchanged_bound_source"
        || matches!(source_ownership_observation, "live_owner" | "contested")
    {
        "blocked_by_observed_evidence"
    } else {
        "requires_locked_admission_and_human_review"
    };
    snapshot.recheck(root, key)?;
    Ok(
        json!({"contract":1,"issue":key,"owner_generation":work.owner_generation,"epoch":epoch,
        "next_epoch_available":epoch<MAX_FENCE,"backup_status":backup_status,"targets":rows,"ordinary_session_scope":ordinary_scope,
        "source_ownership_observation":source_ownership_observation,
        "rollback_observation":rollback,"checkout_claim_not_verified_here":true,
        "observation_only":true,"write_authorized":false,"launch_authorized":false,
        "notes":["Read-only recovery evidence, not a reservation, native human approval, rollback digest or authority to launch/clear/restore.",
            "Other checkout claims, process exit and exact snapshot may change after inspection; existing native/rollback gates must still refuse uncertainty."]}),
    )
}
