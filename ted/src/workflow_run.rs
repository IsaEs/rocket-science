//! Durable run store for the workflow engine.
//!
//! Every triggered workflow gets a run folder under `<state_dir>/runs/<id>/`:
//!
//! ```text
//! state.json    current status (TED owns this file)
//! events.jsonl  append-only log of every transition and note
//! ```
//!
//! Status moves only along the edges in [`RunStatus::can_move_to`], so the
//! daemon can restart at any time and resume from `state.json`.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Triggered,
    Collecting,
    Deciding,
    Drafting,
    AwaitingApproval,
    Acting,
    Done,
    Failed,
    Skipped,
    /// Explicitly abandoned before any workflow-controlled outward action.
    Abandoned,
}

impl RunStatus {
    pub fn is_final(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Failed | Self::Skipped | Self::Abandoned
        )
    }

    pub fn can_move_to(self, next: Self) -> bool {
        use RunStatus::*;
        if self.is_final() {
            return false;
        }
        if next == Abandoned {
            return self == Deciding;
        }
        // Any running state may fail or be skipped.
        if matches!(next, Failed | Skipped) {
            return true;
        }
        matches!(
            (self, next),
            (Triggered, Collecting)
                | (Collecting, Deciding)
                | (Deciding, Drafting)
                // A rule may route straight to action (auto) or finish (nothing to do).
                | (Deciding, Acting)
                | (Deciding, Done)
                | (Drafting, AwaitingApproval)
                | (Drafting, Acting)
                | (AwaitingApproval, Acting)
                | (Acting, Done)
        )
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct RunState {
    pub id: String,
    pub workflow: String,
    pub trigger: String,
    /// See [`RunStore::key`]: `(workflow_id, entity_id, source_sha)`.
    pub dedupe_key: String,
    /// Immutable configured workflow definition (including resolved templates).
    /// Older unbound runs can still be inspected but must not auto-resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition_sha256: Option<String>,
    /// All original event inputs, not only fields used by the idempotency key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs_sha256: Option<String>,
    pub status: RunStatus,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub error: Option<String>,
    pub dir: PathBuf,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Event {
    pub at: String,
    pub status: RunStatus,
    pub note: String,
}

#[derive(Debug, Clone)]
pub struct RunStore {
    root: PathBuf,
}

impl RunStore {
    pub fn new(state_dir: &Path) -> Self {
        let root = state_dir.join("runs");
        Self {
            root: std::path::absolute(&root).unwrap_or(root),
        }
    }

    fn dir(&self, id: &str) -> Result<PathBuf> {
        let ok = !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !ok {
            bail!("Invalid run id");
        }
        Ok(self.root.join(id))
    }

    fn save(&self, state: &RunState) -> Result<()> {
        crate::review_task::write_atomic(
            &state.dir.join("state.json"),
            &serde_json::to_vec_pretty(state)?,
        )
    }

    pub fn load(&self, id: &str) -> Result<RunState> {
        let dir = self.dir(id)?;
        let path = dir.join("state.json");
        let text = fs::read_to_string(&path)
            .with_context(|| format!("Run {id} not found ({})", path.display()))?;
        let state: RunState =
            serde_json::from_str(&text).with_context(|| format!("Invalid {}", path.display()))?;
        if state.id != id || state.dir != dir {
            bail!("Stored run identity or directory does not match {id}");
        }
        Ok(state)
    }

    /// Newest first.
    pub fn list(&self) -> Result<Vec<RunState>> {
        let mut runs = Vec::new();
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Ok(runs);
        };
        for entry in entries.flatten() {
            if let Some(id) = entry.file_name().to_str()
                && let Ok(state) = self.load(id)
            {
                runs.push(state);
            }
        }
        runs.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        Ok(runs)
    }

    pub(crate) fn list_strict(&self) -> Result<Vec<RunState>> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut runs = Vec::new();
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                bail!("Unverified run directory link; reconcile state before execution");
            }
            if kind.is_dir() {
                let id = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Invalid run directory"))?;
                runs.push(self.load(&id)?);
            }
        }
        runs.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        Ok(runs)
    }

    /// The run that covers this key. A failed or explicitly abandoned run
    /// may be retried; active, done and skipped runs block a second run.
    pub fn existing_for(&self, dedupe_key: &str) -> Result<Option<RunState>> {
        Ok(self.list_strict()?.into_iter().find(|r| {
            r.dedupe_key == dedupe_key
                && !matches!(r.status, RunStatus::Failed | RunStatus::Abandoned)
        }))
    }

    /// Idempotency key: the same workflow never runs twice for the same entity
    /// and source commit.
    pub fn key(workflow_id: &str, entity_id: &str, source_sha: &str) -> String {
        format!("{workflow_id}|{entity_id}|{source_sha}")
    }

    /// Starts a run, or returns the one that already covers the key (`false` = reused).
    pub fn start(
        &self,
        workflow: &str,
        trigger: &str,
        dedupe_key: &str,
    ) -> Result<(RunState, bool)> {
        self.start_bound(workflow, trigger, dedupe_key, None, None)
    }

    pub(crate) fn start_bound(
        &self,
        workflow: &str,
        trigger: &str,
        dedupe_key: &str,
        definition_sha256: Option<&str>,
        inputs_sha256: Option<&str>,
    ) -> Result<(RunState, bool)> {
        if dedupe_key.is_empty() {
            bail!("dedupe_key must not be empty");
        }
        if let Some(run) = self.existing_for(dedupe_key)? {
            return Ok((run, false));
        }
        fs::create_dir_all(&self.root)?;
        let now = chrono::Local::now();
        let id = format!(
            "{}-{}",
            now.format("%Y%m%d-%H%M%S"),
            &crate::agent_run::new_uuid()[..8]
        );
        let dir = self.dir(&id)?;
        fs::create_dir(&dir)?;
        let state = RunState {
            id,
            workflow: workflow.into(),
            trigger: trigger.into(),
            dedupe_key: dedupe_key.into(),
            definition_sha256: definition_sha256.map(str::to_owned),
            inputs_sha256: inputs_sha256.map(str::to_owned),
            status: RunStatus::Triggered,
            created_at: now.to_rfc3339(),
            updated_at: now.to_rfc3339(),
            error: None,
            dir,
        };
        self.save(&state)?;
        self.log(&state, "run started")?;
        Ok((state, true))
    }

    /// Moves a run along an allowed edge and records why.
    pub fn advance(&self, id: &str, next: RunStatus, note: &str) -> Result<RunState> {
        let mut state = self.load(id)?;
        if !state.status.can_move_to(next) {
            bail!("Run {id}: cannot move from {:?} to {next:?}", state.status);
        }
        state.status = next;
        state.updated_at = chrono::Local::now().to_rfc3339();
        if next == RunStatus::Failed {
            state.error = Some(note.to_owned());
        }
        self.save(&state)?;
        self.log(&state, note)?;
        Ok(state)
    }

    /// Walks forward through the legal states up to `target` (no-op if already there or final).
    pub fn advance_through(&self, id: &str, target: RunStatus, note: &str) -> Result<RunState> {
        const ORDER: [RunStatus; 7] = [
            RunStatus::Triggered,
            RunStatus::Collecting,
            RunStatus::Deciding,
            RunStatus::Drafting,
            RunStatus::AwaitingApproval,
            RunStatus::Acting,
            RunStatus::Done,
        ];
        let mut state = self.load(id)?;
        if state.status.is_final()
            || matches!(
                target,
                RunStatus::Failed | RunStatus::Skipped | RunStatus::Abandoned
            )
        {
            return if state.status.is_final() {
                Ok(state)
            } else {
                self.advance(id, target, note)
            };
        }
        let from = ORDER.iter().position(|s| *s == state.status);
        let to = ORDER.iter().position(|s| *s == target);
        if let (Some(from), Some(to)) = (from, to) {
            for next in &ORDER[from + 1..=to.max(from)] {
                if to > from {
                    state = self.advance(id, *next, note)?;
                }
            }
        }
        Ok(state)
    }

    fn step_path(&self, id: &str, step: &str, ext: &str) -> Result<PathBuf> {
        let ok = |v: &str| {
            !v.is_empty()
                && v.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        if !ok(step) {
            bail!("Invalid step id");
        }
        Ok(self.dir(id)?.join("steps").join(format!("{step}.{ext}")))
    }

    /// Folder of one step (agent input/result files live here).
    pub fn step_dir(&self, id: &str, step: &str) -> Result<PathBuf> {
        let dir = self.step_path(id, step, "d")?;
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Saves a finished step so a resumed run does not repeat it.
    pub fn save_output(&self, id: &str, output: &serde_json::Value) -> Result<()> {
        let step = output["id"].as_str().context("Step output has no id")?;
        crate::review_task::write_atomic(
            &self.step_path(id, step, "json")?,
            &serde_json::to_vec_pretty(output)?,
        )
    }

    pub fn load_output(&self, id: &str, step: &str) -> Result<Option<serde_json::Value>> {
        match fs::read_to_string(self.step_path(id, step, "json")?) {
            Ok(t) => Ok(Some(
                serde_json::from_str(&t).context("Corrupt step output")?,
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save_inputs(&self, id: &str, inputs: &serde_json::Value) -> Result<()> {
        crate::review_task::write_atomic(
            &self.dir(id)?.join("inputs.json"),
            &serde_json::to_vec_pretty(inputs)?,
        )
    }

    pub fn load_inputs(&self, id: &str) -> Result<serde_json::Value> {
        let text = fs::read_to_string(self.dir(id)?.join("inputs.json"))
            .context("Run has no inputs.json")?;
        serde_json::from_str(&text).context("Corrupt inputs.json")
    }

    pub fn fail(&self, id: &str, error: &str) -> Result<RunState> {
        self.advance(id, RunStatus::Failed, error)
    }

    fn log(&self, state: &RunState, note: &str) -> Result<()> {
        let event = Event {
            at: chrono::Local::now().to_rfc3339(),
            status: state.status,
            note: note.to_owned(),
        };
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(state.dir.join("events.jsonl"))?;
        writeln!(file, "{}", serde_json::to_string(&event)?)?;
        Ok(())
    }

    pub fn events(&self, id: &str) -> Result<Vec<Event>> {
        let path = self.dir(id)?.join("events.jsonl");
        let text = fs::read_to_string(&path).unwrap_or_default();
        text.lines()
            .map(|l| serde_json::from_str(l).context("Invalid event line"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RunStatus::*;

    fn store() -> (tempfile::TempDir, RunStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = RunStore::new(dir.path());
        (dir, store)
    }

    #[test]
    fn happy_path_and_events() {
        let (_d, s) = store();
        let (run, fresh) = s.start("pr-review", "cli", "pr:P/r/1@abc").unwrap();
        assert!(fresh);
        for next in [
            Collecting,
            Deciding,
            Drafting,
            AwaitingApproval,
            Acting,
            Done,
        ] {
            s.advance(&run.id, next, "ok").unwrap();
        }
        assert_eq!(s.load(&run.id).unwrap().status, Done);
        assert_eq!(s.events(&run.id).unwrap().len(), 7);
    }

    #[test]
    fn rejects_skipping_and_final_moves() {
        let (_d, s) = store();
        let (run, _) = s.start("w", "cli", "k").unwrap();
        assert!(s.advance(&run.id, Acting, "x").is_err());
        s.fail(&run.id, "boom").unwrap();
        assert_eq!(s.load(&run.id).unwrap().error.as_deref(), Some("boom"));
        assert!(s.advance(&run.id, Collecting, "x").is_err());
    }

    #[test]
    fn same_key_runs_once_unless_failed() {
        let (_d, s) = store();
        let key = RunStore::key("w", "P/r/1", "abc");
        let (a, _) = s.start("w", "cli", &key).unwrap();
        let (b, fresh) = s.start("w", "cli", &key).unwrap();
        assert!(!fresh);
        assert_eq!(a.id, b.id);
        s.advance(&a.id, Skipped, "n/a").unwrap();
        // Skipped (or done) still blocks the same commit.
        assert!(!s.start("w", "cli", &key).unwrap().1);
        // A new commit is a new key.
        assert!(
            s.start("w", "cli", &RunStore::key("w", "P/r/1", "def"))
                .unwrap()
                .1
        );
        // Only a failed run can be retried.
        let other = RunStore::key("w", "P/r/2", "abc");
        let (f, _) = s.start("w", "cli", &other).unwrap();
        s.fail(&f.id, "boom").unwrap();
        let (retry, fresh) = s.start("w", "cli", &other).unwrap();
        assert!(fresh);
        assert_ne!(f.id, retry.id);
    }

    #[test]
    fn invalid_id_is_rejected() {
        let (_d, s) = store();
        assert!(s.load("../x").is_err());
    }

    #[test]
    fn mismatched_run_directory_never_redirects_writes() {
        let (tmp, store) = store();
        let (run, _) = store.start("w", "cli", "k").unwrap();
        let mut state = store.load(&run.id).unwrap();
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        state.dir = outside.clone();
        fs::write(
            run.dir.join("state.json"),
            serde_json::to_vec(&state).unwrap(),
        )
        .unwrap();
        assert!(store.load(&run.id).is_err());
        assert!(store.advance(&run.id, Collecting, "bad").is_err());
        assert!(!outside.join("state.json").exists());
    }
}
