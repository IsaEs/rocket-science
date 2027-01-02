#![cfg(feature = "direct-radar-read")]

use std::{path::Path, time::Duration};
use ted::persistent_read_fixture::FixtureProcess;
use tokio::time::Instant;

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

#[tokio::test]
async fn same_binary_two_reads_and_timeout_poison_exact_child() {
    let exe = Path::new(env!("CARGO_BIN_EXE_ted"));
    let mut host = FixtureProcess::start(exe, deadline()).await.unwrap();
    assert_eq!(
        host.issue("DEMO-1", deadline()).await.unwrap(),
        "Synthetic DEMO-1"
    );
    assert_eq!(
        host.issue("DEMO-2", deadline()).await.unwrap(),
        "Synthetic DEMO-2"
    );
    assert!(
        host.issue("DEMO-9", Instant::now() + Duration::from_millis(200))
            .await
            .is_err()
    );
    assert!(host.issue("DEMO-1", deadline()).await.is_err());
    host.close().await.unwrap();
}

#[tokio::test]
async fn dropped_waiter_poisoned_then_explicit_reap() {
    let exe = Path::new(env!("CARGO_BIN_EXE_ted"));
    let mut host = FixtureProcess::start(exe, deadline()).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(200), host.issue("DEMO-9", deadline()))
            .await
            .is_err()
    );
    assert!(host.issue("DEMO-2", deadline()).await.is_err());
    host.close().await.unwrap();
}

#[tokio::test]
async fn oversized_and_mismatched_replies_invalidate_stream() {
    let exe = Path::new(env!("CARGO_BIN_EXE_ted"));
    for key in ["DEMO-7", "DEMO-8"] {
        let mut host = FixtureProcess::start(exe, deadline()).await.unwrap();
        assert!(host.issue(key, deadline()).await.is_err());
        assert!(host.issue("DEMO-1", deadline()).await.is_err());
        host.close().await.unwrap();
    }
}
