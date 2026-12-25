//! A small in-memory cache for the daemon's read endpoints.
//!
//! Every radar call starts a process and talks to the network, so the same list
//! must not be fetched again each time a tab opens. Entries live for a fixed time;
//! the UI's refresh button bypasses them. Requests for the same key that arrive
//! while a fetch is running wait for that fetch instead of starting another one.
//! Failures are never cached.

use anyhow::Result;
use serde_json::Value;
use std::{
    collections::HashMap,
    future::Future,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

type Slot = Arc<Mutex<Option<(Instant, Value)>>>;

pub struct ReadCache {
    ttl: Duration,
    slots: std::sync::Mutex<HashMap<String, Slot>>,
}

impl ReadCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            slots: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn slot(&self, key: &str) -> Slot {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(slots.entry(key.to_string()).or_default())
    }

    /// Returns the cached value for `key`, or runs `load` once and keeps its result.
    /// `refresh` skips a cached value, but still joins a fetch already in progress
    /// that started after the refresh was asked for.
    pub async fn get<F, Fut>(&self, key: &str, refresh: bool, load: F) -> Result<Value>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Value>>,
    {
        let asked = Instant::now();
        let slot = self.slot(key);
        let mut entry = slot.lock().await;
        if let Some((at, value)) = entry.as_ref() {
            let fresh = at.elapsed() < self.ttl;
            // Someone else fetched while this request waited for the lock.
            let fetched_meanwhile = *at >= asked;
            if (fresh && !refresh) || fetched_meanwhile {
                return Ok(value.clone());
            }
        }
        let value = load().await?;
        *entry = Some((Instant::now(), value.clone()));
        Ok(value)
    }

    /// Only already-cached, fresh evidence. Never starts a remote lookup.
    pub fn peek_fresh(&self, key: &str) -> Option<Value> {
        let slot = self.slot(key);
        let entry = slot.try_lock().ok()?;
        entry
            .as_ref()
            .filter(|(at, _)| at.elapsed() < self.ttl)
            .map(|(_, value)| value.clone())
    }

    /// Forgets every entry whose key starts with `prefix` (after a write).
    pub fn invalidate(&self, prefix: &str) {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.retain(|key, _| !key.starts_with(prefix));
    }

    /// Age of the cached value, if any (for the UI's "updated N s ago").
    pub fn age(&self, key: &str) -> Option<Duration> {
        let slot = self.slot(key);
        let entry = slot.try_lock().ok()?;
        entry.as_ref().map(|(at, _)| at.elapsed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn caches_until_refresh() {
        let cache = ReadCache::new(Duration::from_secs(60));
        let calls = AtomicUsize::new(0);
        let load = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Value::from(calls.load(Ordering::SeqCst)))
        };
        assert_eq!(cache.get("k", false, load).await.unwrap(), 1);
        assert_eq!(cache.get("k", false, load).await.unwrap(), 1);
        assert_eq!(cache.get("k", true, load).await.unwrap(), 2);
        cache.invalidate("k");
        assert_eq!(cache.get("k", false, load).await.unwrap(), 3);
    }

    #[tokio::test]
    async fn concurrent_requests_share_one_fetch() {
        let cache = Arc::new(ReadCache::new(Duration::from_secs(60)));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..5 {
            let cache = Arc::clone(&cache);
            let calls = Arc::clone(&calls);
            handles.push(tokio::spawn(async move {
                cache
                    .get("list", true, || async {
                        calls.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        Ok(Value::from("x"))
                    })
                    .await
                    .unwrap()
            }));
        }
        for handle in handles {
            handle.await.unwrap();
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn errors_are_not_cached() {
        let cache = ReadCache::new(Duration::from_secs(60));
        let failed = cache
            .get("e", false, || async { anyhow::bail!("down") })
            .await;
        assert!(failed.is_err());
        let ok = cache.get("e", false, || async { Ok(Value::from(1)) }).await;
        assert_eq!(ok.unwrap(), 1);
    }
}
