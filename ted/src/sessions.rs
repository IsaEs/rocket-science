//! Timer sessions (pomodoro / stopwatch) recorded against a Jira issue.
//!
//! A session is only a time record. It reaches Jira solely when the user adds it
//! to the day's worklog draft and sends that draft, so the worklog rules
//! (target hours, allowed issue types) stay in one place.

use crate::radar_bridge::{valid_date, valid_issue_key};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_SESSION_SEC: u32 = 12 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Pomodoro,
    Stopwatch,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub key: String,
    pub kind: Kind,
    /// RFC 3339 start time.
    pub started_at: String,
    pub duration_sec: u32,
    /// True once the minutes were added to the day's worklog draft.
    #[serde(default)]
    pub applied: bool,
}

#[derive(Debug, Deserialize)]
pub struct NewSession {
    pub key: String,
    pub kind: Kind,
    pub started_at: String,
    pub duration_sec: u32,
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            dir: state_dir.join("sessions"),
        }
    }

    fn path(&self, date: &str) -> Result<PathBuf> {
        if !valid_date(date) || NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
            bail!("Date must be a valid YYYY-MM-DD day");
        }
        Ok(self.dir.join(format!("{date}.json")))
    }

    pub fn load(&self, date: &str) -> Result<Vec<Session>> {
        let path = self.path(date)?;
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("Invalid sessions file {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error).with_context(|| format!("Cannot read {}", path.display())),
        }
    }

    fn save(&self, date: &str, sessions: &[Session]) -> Result<()> {
        let path = self.path(date)?;
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("Cannot create {}", self.dir.display()))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(sessions)?)
            .with_context(|| format!("Cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &path).with_context(|| format!("Cannot write {}", path.display()))
    }

    pub fn add(&self, date: &str, new: NewSession) -> Result<Vec<Session>> {
        let key = new.key.trim().to_uppercase();
        if !valid_issue_key(&key) {
            bail!("Invalid Jira key");
        }
        if new.duration_sec == 0 || new.duration_sec > MAX_SESSION_SEC {
            bail!("Session length must be between 1 second and 12 hours");
        }
        let started = DateTime::parse_from_rfc3339(&new.started_at)
            .context("started_at must be an RFC 3339 time")?;
        let mut sessions = self.load(date)?;
        let id = format!("{:x}", started.timestamp_millis());
        let id = if sessions.iter().any(|s| s.id == id) {
            format!("{id}-{}", sessions.len())
        } else {
            id
        };
        sessions.push(Session {
            id,
            key,
            kind: new.kind,
            started_at: started.with_timezone(&Local).to_rfc3339(),
            duration_sec: new.duration_sec,
            applied: false,
        });
        sessions.sort_by(|a, b| a.started_at.cmp(&b.started_at));
        self.save(date, &sessions)?;
        Ok(sessions)
    }

    pub fn mark_applied(&self, date: &str, id: &str) -> Result<Vec<Session>> {
        let mut sessions = self.load(date)?;
        match sessions.iter_mut().find(|s| s.id == id) {
            Some(session) => session.applied = true,
            None => bail!("No such session"),
        }
        self.save(date, &sessions)?;
        Ok(sessions)
    }

    pub fn remove(&self, date: &str, id: &str) -> Result<Vec<Session>> {
        let mut sessions = self.load(date)?;
        let before = sessions.len();
        sessions.retain(|s| s.id != id);
        if sessions.len() == before {
            bail!("No such session");
        }
        self.save(date, &sessions)?;
        Ok(sessions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(key: &str, secs: u32) -> NewSession {
        NewSession {
            key: key.into(),
            kind: Kind::Pomodoro,
            started_at: "2026-12-18T09:00:00+03:00".into(),
            duration_sec: secs,
        }
    }

    #[test]
    fn add_apply_remove_roundtrip() {
        let dir = std::env::temp_dir().join(format!("ted-sessions-{}", std::process::id()));
        let store = Store::new(&dir);
        let list = store.add("2026-12-18", new("proj-1", 1500)).unwrap();
        assert_eq!(list[0].key, "PROJ-1");
        let id = list[0].id.clone();
        assert!(store.mark_applied("2026-12-18", &id).unwrap()[0].applied);
        assert!(store.remove("2026-12-18", &id).unwrap().is_empty());
        assert!(store.remove("2026-12-18", &id).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rejects_bad_input() {
        let dir = std::env::temp_dir().join(format!("ted-sessions-bad-{}", std::process::id()));
        let store = Store::new(&dir);
        assert!(store.add("2026-12-18", new("nope", 60)).is_err());
        assert!(store.add("2026-12-18", new("PROJ-1", 0)).is_err());
        assert!(store.add("2026-12-18", new("PROJ-1", 13 * 3600)).is_err());
        assert!(store.add("2026-13-40", new("PROJ-1", 60)).is_err());
        std::fs::remove_dir_all(dir).ok();
    }
}
