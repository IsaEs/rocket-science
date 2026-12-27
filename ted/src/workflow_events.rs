//! Durable local event inbox. It is independent of the runner's long claim;
//! accepted events survive daemon restart and are never retried as new runs.
//! The bounded receipt history is retained rather than silently forgetting
//! delivery identities; when full, reject new events explicitly.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_PENDING: usize = 128;
const MAX_RECEIPTS: usize = 8192;
const MAX_EVENT_BYTES: usize = 128 * 1024;
const MAX_TARGETS: usize = 20;

/// Stable even if serde_json's preserve_order feature or a HashMap is
/// introduced later. Arrays intentionally retain their semantic order.
pub(crate) fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, val)| (key.clone(), canonical_json(val)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical_json).collect()),
        other => other.clone(),
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Target {
    pub workflow: String,
    pub key: String,
    pub revision: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Event {
    pub id: String,
    pub trigger: String,
    pub accepted_at: String,
    pub inputs: Value,
    pub targets: Vec<Target>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Receipt {
    pub event: String,
    pub status: String,
    pub results: Vec<Value>,
}

pub(crate) struct Inbox(PathBuf);

impl Inbox {
    pub fn new(state: &Path) -> Self {
        Self(state.join("workflow-events"))
    }
    fn path(&self, group: &str, id: &str) -> PathBuf {
        self.0.join(group).join(format!("{id}.json"))
    }
    fn claim(&self) -> Result<Option<crate::file_lock::FileLock>> {
        crate::file_lock::FileLock::try_acquire(&self.0.join("inbox.lock"))
    }
    fn files(&self, group: &str) -> Result<Vec<PathBuf>> {
        let entries = match fs::read_dir(self.0.join(group)) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut files = Vec::new();
        for e in entries {
            let e = e?;
            if e.path().extension().is_some_and(|x| x == "json") {
                ensure!(e.file_type()?.is_file(), "Invalid workflow event record");
                files.push(e.path());
            }
        }
        files.sort();
        Ok(files)
    }
    fn read<T: serde::de::DeserializeOwned>(&self, path: &Path) -> Result<Option<T>> {
        use std::io::Read;
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut text = Vec::new();
        file.take((MAX_EVENT_BYTES + 1) as u64)
            .read_to_end(&mut text)?;
        ensure!(
            text.len() <= MAX_EVENT_BYTES,
            "Workflow event record is too large"
        );
        Ok(Some(
            serde_json::from_slice(&text).context("Invalid workflow event record")?,
        ))
    }
    fn id(trigger: &str, inputs: &Value) -> Result<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&canonical_json(&json!([
                trigger, inputs
            ])))?)
        ))
    }
    fn ensure_capacity(pending: usize, receipts: usize) -> Result<()> {
        ensure!(
            pending < MAX_PENDING,
            "Workflow event inbox full; event not accepted"
        );
        ensure!(
            pending.saturating_add(receipts) < MAX_RECEIPTS,
            "Workflow event receipt history full; event not accepted"
        );
        Ok(())
    }
    pub async fn accept(
        &self,
        trigger: &str,
        inputs: &Value,
        targets: Vec<Target>,
    ) -> Result<Option<Value>> {
        ensure!(
            inputs.is_object() && trigger.len() <= 256,
            "Invalid workflow event"
        );
        let id = Self::id(trigger, inputs)?;
        let event = Event {
            id: id.clone(),
            trigger: trigger.into(),
            accepted_at: chrono::Utc::now().to_rfc3339(),
            inputs: inputs.clone(),
            targets,
        };
        let bytes = serde_json::to_vec(&event)?;
        ensure!(
            bytes.len() <= MAX_EVENT_BYTES && event.targets.len() <= MAX_TARGETS,
            "Workflow event is too large"
        );
        // An independent short disk claim, never wait for Radar or the workflow runner.
        let until = tokio::time::Instant::now() + Duration::from_secs(2);
        let _claim = loop {
            if let Some(c) = self.claim()? {
                break c;
            }
            ensure!(
                tokio::time::Instant::now() < until,
                "Workflow event inbox busy; event not accepted"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        if let Some(receipt) = self.read::<Receipt>(&self.path("receipts", &id))? {
            ensure!(
                receipt.event == id,
                "Workflow event receipt identity mismatch"
            );
            return Ok(Some(
                json!({"event":id,"status":receipt.status,"duplicate":true,"results":receipt.results}),
            ));
        }
        if let Some(saved) = self.read::<Event>(&self.path("pending", &id))? {
            ensure!(
                saved.id == id && Self::id(&saved.trigger, &saved.inputs)? == id,
                "Workflow event identity mismatch"
            );
            return Ok(Some(json!({"event":id,"status":"queued","duplicate":true})));
        }
        if event.targets.is_empty() {
            return Ok(None);
        }
        let pending = self.files("pending")?.len();
        Self::ensure_capacity(pending, self.files("receipts")?.len())?;
        crate::review_task::write_atomic(&self.path("pending", &id), &bytes)?;
        Ok(Some(
            json!({"event":id,"status":"queued","duplicate":false}),
        ))
    }

    pub fn pending(&self) -> Result<Vec<Event>> {
        let mut out = Vec::new();
        for path in self.files("pending")? {
            let Some(event) = self.read::<Event>(&path)? else {
                continue;
            };
            ensure!(
                Self::id(&event.trigger, &event.inputs)? == event.id
                    && path == self.path("pending", &event.id)
                    && event.targets.len() <= MAX_TARGETS,
                "Workflow event identity mismatch"
            );
            if let Some(receipt) = self.read::<Receipt>(&self.path("receipts", &event.id))? {
                ensure!(
                    receipt.event == event.id,
                    "Workflow event receipt identity mismatch"
                );
                // Receipt was atomically persisted before a crash; finish cleanup.
                if let Some(_claim) = self.claim()? {
                    fs::remove_file(path)?;
                }
                continue;
            }
            out.push(event);
        }
        out.sort_by(|a, b| a.accepted_at.cmp(&b.accepted_at).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    pub fn complete(&self, event: &Event, receipt: &Receipt) -> Result<()> {
        let _claim = self
            .claim()?
            .context("Workflow event inbox busy; completion deferred")?;
        ensure!(
            receipt.event == event.id,
            "Workflow event receipt identity mismatch"
        );
        let bytes = serde_json::to_vec(receipt)?;
        ensure!(
            bytes.len() <= MAX_EVENT_BYTES,
            "Workflow event receipt is too large"
        );
        crate::review_task::write_atomic(&self.path("receipts", &event.id), &bytes)?;
        fs::remove_file(self.path("pending", &event.id))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_identity_sorts_nested_objects_but_not_arrays() {
        let a: Value = serde_json::from_str(r#"{"z":{"b":1,"a":2},"a":[1,2]}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"a":[1,2],"z":{"a":2,"b":1}}"#).unwrap();
        let c: Value = serde_json::from_str(r#"{"a":[2,1],"z":{"a":2,"b":1}}"#).unwrap();
        assert_eq!(
            Inbox::id("event", &a).unwrap(),
            Inbox::id("event", &b).unwrap()
        );
        assert_ne!(
            Inbox::id("event", &a).unwrap(),
            Inbox::id("event", &c).unwrap()
        );
        assert_eq!(
            serde_json::to_string(&canonical_json(&a)).unwrap(),
            r#"{"a":[1,2],"z":{"a":2,"b":1}}"#
        );
    }
    #[test]
    fn receipt_history_cap_is_fail_closed_without_eviction() {
        assert!(Inbox::ensure_capacity(0, MAX_RECEIPTS).is_err());
        assert!(Inbox::ensure_capacity(1, MAX_RECEIPTS - 1).is_err());
        assert!(Inbox::ensure_capacity(0, MAX_RECEIPTS - 1).is_ok());
    }

    #[tokio::test]
    async fn receipt_persisted_before_cleanup_is_never_redelivered() {
        let root = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(root.path());
        let target = Target {
            workflow: "w".into(),
            key: "k".into(),
            revision: "r".into(),
        };
        let input = json!({"a":1});
        let accepted = inbox
            .accept("event", &input, vec![target])
            .await
            .unwrap()
            .unwrap();
        let event = inbox.pending().unwrap().pop().unwrap();
        // Model a crash precisely between receipt rename and pending removal.
        let receipt = Receipt {
            event: event.id.clone(),
            status: "delivered".into(),
            results: vec![],
        };
        crate::review_task::write_atomic(
            &inbox.path("receipts", &event.id),
            &serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        assert!(inbox.path("pending", &event.id).exists());
        let reopened = Inbox::new(root.path());
        let duplicated = reopened
            .accept("event", &input, vec![])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(duplicated["event"], accepted["event"]);
        assert_eq!(duplicated["status"], "delivered");
        assert!(reopened.pending().unwrap().is_empty());
        assert!(!inbox.path("pending", &event.id).exists());
        assert!(inbox.path("receipts", &event.id).exists());
    }
    #[tokio::test]
    async fn inbox_bound_and_duplicate_identity_survive_restart() {
        let root = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(root.path());
        let targets = vec![Target {
            workflow: "w".into(),
            key: "k".into(),
            revision: "rev".into(),
        }];
        for i in 0..MAX_PENDING {
            assert_eq!(
                inbox
                    .accept("event", &json!({"i":i}), targets.clone())
                    .await
                    .unwrap()
                    .unwrap()["duplicate"],
                false
            );
        }
        assert!(
            inbox
                .accept("event", &json!({"i":MAX_PENDING}), targets.clone())
                .await
                .unwrap_err()
                .to_string()
                .contains("full")
        );
        let reopened = Inbox::new(root.path());
        assert_eq!(reopened.pending().unwrap().len(), MAX_PENDING);
        assert_eq!(
            reopened
                .accept("event", &json!({"i":0}), targets.clone())
                .await
                .unwrap()
                .unwrap()["duplicate"],
            true
        );
        let e = reopened.pending().unwrap().pop().unwrap();
        reopened
            .complete(
                &e,
                &Receipt {
                    event: e.id.clone(),
                    status: "blocked".into(),
                    results: vec![],
                },
            )
            .unwrap();
        assert_eq!(
            reopened
                .accept(&e.trigger, &e.inputs, vec![])
                .await
                .unwrap()
                .unwrap()["status"],
            "blocked"
        );
        assert_eq!(reopened.pending().unwrap().len(), MAX_PENDING - 1);
        assert!(
            reopened
                .accept("event", &json!({"i":MAX_PENDING}), targets.clone())
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            reopened
                .accept(
                    "event",
                    &json!({"large":"x".repeat(MAX_EVENT_BYTES)}),
                    targets
                )
                .await
                .is_err()
        );
    }
}
