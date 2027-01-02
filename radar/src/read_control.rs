//! Cooperative fence for the configured fresh-read lane only.
use std::{
    fmt,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::{sync::watch, time::Instant};

/// Exact admitted deadline and sticky cancellation, shared with the owner.
/// No configuration, credentials or arbitrary transport authority.
#[derive(Clone)]
pub struct ReadControl {
    deadline: Instant,
    cancelled: watch::Sender<bool>,
    dispatch_started: Arc<AtomicBool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadControlError {
    Cancelled,
    Timeout,
}

impl fmt::Display for ReadControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Configured Jira read cancelled"),
            Self::Timeout => f.write_str("Configured Jira read timed out"),
        }
    }
}

impl std::error::Error for ReadControlError {}

impl ReadControl {
    #[cfg(any(test, feature = "configured-read"))]
    pub fn new(deadline: Instant) -> Self {
        let (cancelled, _) = watch::channel(false);
        Self {
            deadline,
            cancelled,
            dispatch_started: Arc::new(AtomicBool::new(false)),
        }
    }

    #[cfg(feature = "configured-read")]
    pub fn cancel(&self) {
        self.cancelled.send_replace(true);
    }

    #[cfg(feature = "configured-read")]
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    pub fn is_cancelled(&self) -> bool {
        *self.cancelled.borrow()
    }

    /// True only once a transport attempt was initiated, not proof that a
    /// request reached the server. Trusted HTTP status is separate evidence.
    pub fn dispatch_started(&self) -> bool {
        self.dispatch_started.load(Ordering::Acquire)
    }

    pub(crate) fn mark_dispatch_started(&self) {
        self.dispatch_started.store(true, Ordering::Release);
    }

    pub(crate) fn check(&self) -> Result<(), ReadControlError> {
        if self.is_cancelled() {
            return Err(ReadControlError::Cancelled);
        }
        if Instant::now() >= self.deadline {
            return Err(ReadControlError::Timeout);
        }
        Ok(())
    }

    #[cfg(feature = "configured-read")]
    pub async fn cancelled(&self) {
        let mut receiver = self.cancelled.subscribe();
        while !*receiver.borrow_and_update() {
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }
}

pub(crate) fn check(control: Option<&ReadControl>) -> anyhow::Result<()> {
    if let Some(control) = control {
        control.check()?;
    }
    Ok(())
}
