//! Local, read-only operational progress for the dashboard. Never store command
//! arguments, stdout/stderr, URLs, credentials, payloads or arbitrary error text.
use serde::Serialize;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};

const HISTORY: usize = 500;
const ACTIVE: usize = 256;
#[derive(Clone, Default)]
pub struct OutputLog(Arc<Mutex<Inner>>);
#[derive(Default)]
struct Inner {
    next: u64,
    active: BTreeMap<u64, Entry>,
    history: VecDeque<Entry>,
}
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Deploy,
    Radar,
    Jira,
    Workflow,
    Jenkins,
    Bitbucket,
    Ted,
}
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    Success,
    Error,
    Cancelled,
    Waiting,
}
#[derive(Clone, Serialize)]
pub struct Entry {
    id: u64,
    channel: Channel,
    action: &'static str,
    started_at: String,
    finished_at: Option<String>,
    status: Status,
    detail: Option<&'static str>,
    build: Option<u64>,
    issue: Option<String>,
    environment: Option<String>,
}
#[derive(Serialize)]
pub struct Snapshot {
    active: Vec<Entry>,
    history: Vec<Entry>,
}
impl OutputLog {
    pub fn start(&self, channel: Channel, action: &'static str, build: Option<u64>) -> Operation {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.active.len() >= ACTIVE {
            return Operation {
                log: self.clone(),
                id: None,
            };
        }
        state.next += 1;
        let id = state.next;
        state.active.insert(
            id,
            Entry {
                id,
                channel,
                action,
                started_at: chrono::Utc::now().to_rfc3339(),
                finished_at: None,
                status: Status::Running,
                detail: None,
                build,
                issue: None,
                environment: None,
            },
        );
        Operation {
            log: self.clone(),
            id: Some(id),
        }
    }
    /// Bounded, in-memory only: what the status bar shows without fetching history.
    pub fn active_actions(&self) -> Vec<&'static str> {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.active.values().map(|e| e.action).take(8).collect()
    }
    pub fn snapshot(&self) -> Snapshot {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Snapshot {
            active: state.active.values().cloned().collect(),
            history: state.history.iter().cloned().collect(),
        }
    }
}
/// A cancelled/timed-out future must not leave a permanently running row.
pub struct Operation {
    log: OutputLog,
    id: Option<u64>,
}
impl Operation {
    /// Only verified structured diagnostic identifiers, never raw input or logs.
    pub fn for_deploy(self, key: &str, env: &str) -> Self {
        if let Some(id) = self.id {
            let mut state = self.log.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = state.active.get_mut(&id) {
                if key.len() <= 40 && crate::radar_bridge::valid_issue_key(key) {
                    entry.issue = Some(key.to_string());
                }
                if !env.is_empty()
                    && env.len() <= 48
                    && env
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    entry.environment = Some(env.to_string());
                }
            }
        }
        self
    }
    pub fn finish(mut self, status: Status, detail: Option<&'static str>) {
        self.record(status, detail);
    }
    pub fn result<T, E>(self, result: &Result<T, E>) {
        self.finish(
            if result.is_ok() {
                Status::Success
            } else {
                Status::Error
            },
            None,
        );
    }
    fn record(&mut self, status: Status, detail: Option<&'static str>) {
        let Some(id) = self.id.take() else {
            return;
        };
        let mut state = self.log.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut entry) = state.active.remove(&id) {
            entry.finished_at = Some(chrono::Utc::now().to_rfc3339());
            entry.status = status;
            entry.detail = detail;
            state.history.push_back(entry);
            while state.history.len() > HISTORY {
                state.history.pop_front();
            }
        }
    }
}
impl Drop for Operation {
    fn drop(&mut self) {
        self.record(Status::Cancelled, Some("İşlem tamamlanmadan durdu"));
    }
}

/// Only recognized fixed command names may be displayed, never dynamic argv.
pub fn radar_action(args: &[String]) -> (Channel, &'static str, Option<u64>) {
    let a = args.first().map(String::as_str).unwrap_or("");
    let b = args.get(1).map(String::as_str).unwrap_or("");
    let build = || {
        args.windows(2)
            .find(|p| p[0] == "--build")
            .and_then(|p| p[1].parse().ok())
    };
    let (channel, action, number) = match (a, b) {
        ("jira", "search") => (Channel::Jira, "Jira kayıtları aranıyor", None),
        ("jira", "view") => (Channel::Jira, "Jira kayıt ayrıntısı", None),
        ("jira", "subtasks") => (Channel::Jira, "Jira alt görevleri", None),
        ("jira", "create") => (Channel::Jira, "Jira kayıt oluşturma", None),
        ("jira", "transition") => (Channel::Jira, "Jira durum geçişi", None),
        ("jira", _) => (Channel::Jira, "Jira işlemi", None),
        ("jenkins", "endpoint") => (Channel::Jenkins, "Aktif Jenkins adresi çözülüyor", None),
        ("jenkins", "build") => (Channel::Jenkins, "Jenkins build özeti", build()),
        ("jenkins", "log") => (Channel::Jenkins, "Jenkins build konsolu okunuyor", build()),
        ("jenkins", _) => (Channel::Jenkins, "Jenkins işlemi", None),
        ("bb", "branches") => (Channel::Bitbucket, "Bitbucket branch listesi", None),
        ("bb", "commits") => (Channel::Bitbucket, "Bitbucket commit/ref geçmişi", None),
        ("bb", _) => (Channel::Bitbucket, "Bitbucket işlemi", None),
        ("graylog", _) => (Channel::Radar, "Graylog sorgusu", None),
        ("confluence", _) => (Channel::Radar, "Confluence işlemi", None),
        ("live", _) => (Channel::Radar, "Canlı sürüm listesi", None),
        ("capabilities", _) => (Channel::Radar, "Radar yetenekleri", None),
        _ => (Channel::Radar, "Radar işlemi", None),
    };
    (channel, action, number)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_redacted() {
        let log = OutputLog::default();
        let args = vec![
            "jenkins".into(),
            "log".into(),
            "--job".into(),
            "secret-token".into(),
            "--build".into(),
            "42".into(),
        ];
        let (c, a, b) = radar_action(&args);
        let op = log.start(c, a, b);
        let j = serde_json::to_string(&log.snapshot()).unwrap();
        assert!(j.contains("running"));
        assert!(j.contains("42"));
        assert!(!j.contains("secret-token"));
        drop(op);
        assert!(
            serde_json::to_string(&log.snapshot())
                .unwrap()
                .contains("cancelled")
        );
        for _ in 0..600 {
            log.start(Channel::Ted, "test", None)
                .finish(Status::Success, None);
        }
        let s = log.snapshot();
        assert!(s.active.is_empty());
        assert_eq!(s.history.len(), HISTORY);
    }
}
