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
    // A new owner is admitted only after explicit prior reap.
    let mut replacement = FixtureProcess::start(exe, deadline()).await.unwrap();
    assert_eq!(
        replacement.issue("DEMO-1", deadline()).await.unwrap(),
        "Synthetic DEMO-1"
    );
    replacement.close().await.unwrap();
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

// Windows only: use a separate test-harness process as the parent. The
// harness reports the exact owned child's PID+creation token before it is
// killed; our retained native child handle cannot refer to a reused PID.
#[cfg(windows)]
#[tokio::test]
async fn native_parent_crash_fixture_entry() {
    let Some(path) = std::env::var_os("TED_PERSISTENT_FIXTURE_CRASH_PROOF") else {
        return;
    };
    let mut host = FixtureProcess::start(Path::new(env!("CARGO_BIN_EXE_ted")), deadline())
        .await
        .unwrap();
    let ack = host.issue("DEMO-6", deadline()).await.unwrap();
    assert_eq!(ack, "Synthetic hold acknowledged");
    // The host has acknowledged a state that does not read stdin, so
    // parent pipe EOF cannot be the reason it subsequently exits.
    let (pid, created) = host.native_identity().unwrap();
    std::fs::write(path, serde_json::to_vec(&(pid, created, ack)).unwrap()).unwrap();
    // Keep exact owned child and job alive until the outer harness kills
    // this process. No manual exit/cleanup path masquerading as a crash.
    std::future::pending::<()>().await;
    drop(host);
}

#[cfg(windows)]
#[tokio::test]
async fn native_job_closes_exact_child_after_parent_crash() {
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::Stdio,
    };
    use windows_sys::Win32::{
        Foundation::{FILETIME, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
        },
    };
    let dir = tempfile::tempdir().unwrap();
    let proof = dir.path().join("identity.json");
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command.env_clear();
    for name in ["SystemRoot", "WINDIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut parent = command
        .args([
            "--exact",
            "native_parent_crash_fixture_entry",
            "--nocapture",
        ])
        .env("TED_PERSISTENT_FIXTURE_CRASH_PROOF", &proof)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let observation = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Ok(data) = std::fs::read(&proof)
                && let Ok(value) = serde_json::from_slice::<(u32, u64, String)>(&data)
            {
                break value;
            }
            assert!(
                parent.try_wait().unwrap().is_none(),
                "fixture parent exited before native proof"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fixture parent identity deadline");
    let (pid, expected_created, ack) = observation;
    assert_eq!(ack, "Synthetic hold acknowledged");
    // SAFETY: open only the exact fixture-reported PID and verify creation
    // token before doing anything; the retained handle observes exit, and
    // may clean up only this synthetic child if the proof itself fails.
    let child = unsafe {
        let raw = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
            0,
            pid,
        );
        assert!(!raw.is_null(), "fixture child handle unavailable");
        let owned = OwnedHandle::from_raw_handle(raw.cast());
        let mut created: FILETIME = std::mem::zeroed();
        let mut exited: FILETIME = std::mem::zeroed();
        let mut kernel: FILETIME = std::mem::zeroed();
        let mut user: FILETIME = std::mem::zeroed();
        assert_ne!(
            GetProcessTimes(raw, &mut created, &mut exited, &mut kernel, &mut user),
            0
        );
        assert_eq!(
            (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
            expected_created
        );
        assert_eq!(WaitForSingleObject(raw, 0), WAIT_TIMEOUT);
        owned
    };
    parent.start_kill().unwrap();
    tokio::time::timeout(Duration::from_secs(5), parent.wait())
        .await
        .unwrap()
        .unwrap();
    // SAFETY: exact retained handle verified live before terminating the parent.
    let observed = unsafe { WaitForSingleObject(child.as_raw_handle().cast(), 5000) };
    if observed != WAIT_OBJECT_0 {
        // Cleanup only our exact creation-verified synthetic child if the
        // Job guarantee failed. Never count manual cleanup as crash proof.
        unsafe {
            let _ = TerminateProcess(child.as_raw_handle().cast(), 1);
            let _ = WaitForSingleObject(child.as_raw_handle().cast(), 5000);
        }
    }
    assert_eq!(
        observed, WAIT_OBJECT_0,
        "fixture Job did not terminate exact child"
    );
}
