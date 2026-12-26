//! Bounded, read-only native status model. It contains display fields only:
//! never daemon URL/token, command args, Output details, Jira/PR data or errors.
use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct StatusSnapshot {
    pub connected: bool,
    /// OutputLog action names are static, secret-free labels, capped to 8.
    pub active: Vec<&'static str>,
    pub pending_approvals: Option<u64>,
    pub scheduler_error: bool,
    pub auto_send: bool,
    pub run_at: String,
    pub backend: &'static str,
    pub version: String,
}

/// The publisher owns the display's connectivity lease. Dropping the task
/// (including cancellation or panic unwind) clears the last connected model.
pub(crate) struct StatusPublisher(tokio::sync::watch::Sender<StatusSnapshot>);

impl StatusPublisher {
    pub(crate) fn new(tx: tokio::sync::watch::Sender<StatusSnapshot>) -> Self {
        Self(tx)
    }
    pub(crate) fn send_if_modified(&self, f: impl FnOnce(&mut StatusSnapshot) -> bool) {
        self.0.send_if_modified(f);
    }
}
impl Drop for StatusPublisher {
    fn drop(&mut self) {
        self.0.send_replace(StatusSnapshot::default());
    }
}

impl StatusSnapshot {
    /// A closed sender or finished owned daemon must never leave a stale
    /// connected badge displayed, even if the last delivered value was true.
    pub fn from_watch(rx: &tokio::sync::watch::Receiver<Self>, daemon_done: bool) -> Self {
        if daemon_done || rx.has_changed().is_err() {
            Self::default()
        } else {
            rx.borrow().clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_publisher_disconnects_on_abrupt_drop_even_if_other_sender_lives() {
        let (tx, rx) = tokio::sync::watch::channel(StatusSnapshot::default());
        let publisher = StatusPublisher::new(tx.clone());
        publisher.send_if_modified(|s| {
            s.connected = true;
            true
        });
        assert!(StatusSnapshot::from_watch(&rx, false).connected);
        assert!(!StatusSnapshot::from_watch(&rx, true).connected);
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _lease = publisher;
            panic!("synthetic status publisher panic");
        }));
        assert!(unwind.is_err());
        assert!(!StatusSnapshot::from_watch(&rx, false).connected);
        tx.send_replace(StatusSnapshot {
            connected: true,
            ..Default::default()
        });
        drop(tx);
        assert!(!StatusSnapshot::from_watch(&rx, false).connected);
    }
}
