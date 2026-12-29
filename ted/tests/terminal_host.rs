//! Real PTY children under a real host: reconnecting keeps pid and output,
//! explicit close ends the child, mismatched protocol/token are refused.
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};
use ted::terminal_host::{Client, ConnectError, SpawnSpec, serve, serve_with};

fn child(id: &str, cwd: &Path) -> SpawnSpec {
    let (program, args) = if cfg!(windows) {
        (
            "powershell.exe",
            vec![
                "-NoProfile".to_string(),
                "-Command".into(),
                "Write-Host READY; while($true){$l=[Console]::In.ReadLine(); if($null -eq $l){break}; Write-Host \"GOT:$l\"}".into(),
            ],
        )
    } else {
        (
            "/bin/sh",
            vec![
                "-c".to_string(),
                r#"echo READY; while read x; do echo "GOT:$x"; done"#.into(),
            ],
        )
    };
    SpawnSpec {
        id: id.into(),
        launch: format!("launch-{id}"),
        program: program.into(),
        args,
        cwd: cwd.display().to_string(),
        env: vec![("TERM".into(), "xterm-256color".into())],
        cols: 80,
        rows: 24,
        live: None,
    }
}

/// Reads until `needle` shows up. ConPTY asks for the cursor position before
/// releasing output; a raw fixture must answer like a terminal does.
fn read_until(client: &Client, id: &str, from: &mut u64, all: &mut Vec<u8>, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        let out = client.read(id, &format!("launch-{id}"), *from).unwrap();
        *from = out.next;
        // Answer each cursor request exactly once, even across several calls on the
        // same buffer: a repeated reply would be typed into the child as input.
        let before = String::from_utf8_lossy(all).matches("\x1b[6n").count();
        all.extend(out.bytes);
        let text = String::from_utf8_lossy(all).into_owned();
        for _ in before..text.matches("\x1b[6n").count() {
            client
                .write(id, &format!("launch-{id}"), b"\x1b[1;1R")
                .unwrap();
        }
        if text.contains(needle) {
            return;
        }
        thread::sleep(Duration::from_millis(30));
    }
    panic!("never saw {needle:?} in {:?}", String::from_utf8_lossy(all));
}

fn host(state: &Path, idle: Duration) -> thread::JoinHandle<()> {
    let state = state.to_path_buf();
    thread::spawn(move || {
        assert!(serve(&state, idle).unwrap());
    })
}

fn wait_for_host(state: &Path) -> Client {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match Client::connect(state) {
            Ok(c) => return c,
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            Err(e) => panic!("host did not start: {e}"),
        }
    }
}

#[test]
fn sessions_survive_a_reconnect_and_explicit_close_ends_them() {
    let state = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let server = host(state.path(), Duration::from_secs(600));
    let first = wait_for_host(state.path());

    let (a, existed) = first.spawn(child("sess-a", cwd.path())).unwrap();
    assert!(!existed);
    let (b, _) = first.spawn(child("sess-b", cwd.path())).unwrap();
    assert_ne!(a.pid, b.pid);
    let (mut from_a, mut out_a) = (0u64, Vec::new());
    let (mut from_b, mut out_b) = (0u64, Vec::new());
    read_until(&first, "sess-a", &mut from_a, &mut out_a, "READY");
    read_until(&first, "sess-b", &mut from_b, &mut out_b, "READY");
    first.write("sess-a", "launch-sess-a", b"one\r").unwrap();
    read_until(&first, "sess-a", &mut from_a, &mut out_a, "GOT:one");

    // The window goes away: only the connection is dropped.
    drop(first);
    let second = Client::connect(state.path()).unwrap();
    let sessions = second.list().unwrap();
    assert_eq!(sessions.len(), 2);
    let again_a = sessions.iter().find(|s| s.id == "sess-a").unwrap();
    assert_eq!(again_a.pid, a.pid, "same child process after reconnect");
    assert!(again_a.alive);
    // A conflicting request for a live id is refused, not silently reused.
    let mut other = child("sess-a", state.path());
    other.cwd = state.path().display().to_string();
    assert!(second.spawn(other).is_err());
    // Another program under the same id and directory is not adopted either.
    let mut different = child("sess-a", cwd.path());
    different.program = if cfg!(windows) { "cmd.exe" } else { "/bin/cat" }.into();
    assert!(second.spawn(different).is_err());
    // A second spawn for a live id never starts another process.
    let (same, existed) = second.spawn(child("sess-a", cwd.path())).unwrap();
    assert!(existed);
    assert_eq!(same.pid, a.pid);

    // Continuing from the old offset: no loss, no duplicate.
    second.write("sess-a", "launch-sess-a", b"two\r").unwrap();
    read_until(&second, "sess-a", &mut from_a, &mut out_a, "GOT:two");
    let text = String::from_utf8_lossy(&out_a);
    assert_eq!(text.matches("GOT:one").count(), 1);
    assert_eq!(text.matches("GOT:two").count(), 1);
    assert_eq!(text.matches("READY").count(), 1);
    // A brand new window replays the retained scrollback from the start.
    let (mut replay_from, mut replay) = (again_a.seq_start, Vec::new());
    read_until(&second, "sess-a", &mut replay_from, &mut replay, "GOT:two");
    assert!(String::from_utf8_lossy(&replay).contains("READY"));

    second.resize("sess-b", "launch-sess-b", 100, 30).unwrap();
    // Explicit close ends exactly that child; the other keeps running.
    second.close("sess-a", "launch-sess-a").unwrap();
    let left = second.list().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, "sess-b");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !matches!(
        ted::agent_live::probe(a.pid),
        ted::agent_live::Probe::Absent
    ) {
        assert!(Instant::now() < deadline, "closed child still running");
        thread::sleep(Duration::from_millis(50));
    }
    assert!(second.list().unwrap()[0].alive);

    // Shutdown is refused while a terminal runs, and ends everything when forced.
    assert!(second.shutdown(false).is_err());
    second.shutdown(true).unwrap();
    server.join().unwrap();
    assert!(matches!(
        Client::connect(state.path()),
        Err(ConnectError::NotRunning)
    ));
}

#[cfg(unix)]
#[test]
fn wrong_token_and_protocol_are_refused() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    let state = tempfile::tempdir().unwrap();
    let server = host(state.path(), Duration::from_secs(600));
    let client = wait_for_host(state.path());
    let info = client.info().clone();

    let ask = |line: String| -> serde_json::Value {
        let mut s = UnixStream::connect(&info.endpoint).unwrap();
        s.write_all(line.as_bytes()).unwrap();
        s.write_all(b"\n").unwrap();
        let mut reply = String::new();
        BufReader::new(s).read_line(&mut reply).unwrap();
        serde_json::from_str(&reply).unwrap()
    };
    let bad_token =
        ask(r#"{"op":"hello","token":"nope","protocol":1,"client_version":"x"}"#.into());
    assert_eq!(bad_token["code"], "auth");
    let bad_protocol = ask(format!(
        r#"{{"op":"hello","token":"{}","protocol":99,"client_version":"x"}}"#,
        info.token
    ));
    assert_eq!(bad_protocol["code"], "protocol_mismatch");
    assert_eq!(bad_protocol["host_protocol"], ted::terminal_host::PROTOCOL);
    // Requests before authentication are dropped without an answer.
    let mut s = UnixStream::connect(&info.endpoint).unwrap();
    s.write_all(b"{\"op\":\"list\"}\n").unwrap();
    let mut reply = String::new();
    assert_eq!(BufReader::new(s).read_line(&mut reply).unwrap(), 0);

    // The endpoint is private to this user: socket 0600 in a 0700 directory.
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(Path::new(&info.endpoint)), 0o600);
        assert_eq!(mode(Path::new(&info.endpoint).parent().unwrap()), 0o700);
    }

    // A host of another protocol is reported, not driven.
    let mut forged = info.clone();
    forged.protocol = 99;
    let dir = state.path().join(ted::terminal_host::DIR);
    std::fs::write(dir.join("host.json"), serde_json::to_vec(&forged).unwrap()).unwrap();
    assert!(matches!(
        Client::connect(state.path()),
        Err(ConnectError::Incompatible {
            host_protocol: 99,
            ..
        })
    ));
    assert_eq!(
        ted::terminal_host::status(state.path()).state,
        "incompatible"
    );
    std::fs::write(dir.join("host.json"), serde_json::to_vec(&info).unwrap()).unwrap();
    assert_eq!(ted::terminal_host::status(state.path()).state, "compatible");
    client.shutdown(false).unwrap();
    server.join().unwrap();
}

#[test]
fn an_idle_host_exits_and_a_second_host_is_refused() {
    let state = tempfile::tempdir().unwrap();
    let server = host(state.path(), Duration::from_millis(300));
    let client = wait_for_host(state.path());
    assert!(!serve(state.path(), Duration::from_secs(1)).unwrap());
    drop(client);
    server.join().unwrap();
    assert_eq!(ted::terminal_host::status(state.path()).state, "none");
}

#[test]
fn the_ted_binary_starts_its_own_detached_host_from_a_private_copy() {
    let state = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let exe = Path::new(env!("CARGO_BIN_EXE_ted"));
    let client = Client::connect_or_start(state.path(), exe).unwrap();
    // The host runs the copy, never the installed executable itself.
    assert!(
        client
            .info()
            .exe
            .contains(&format!("{}ted-host-", std::path::MAIN_SEPARATOR))
    );
    let (info, _) = client.spawn(child("sess-bin", cwd.path())).unwrap();
    let (mut from, mut all) = (0, Vec::new());
    read_until(&client, "sess-bin", &mut from, &mut all, "READY");
    drop(client);
    let again = Client::connect_or_start(state.path(), exe).unwrap();
    assert_eq!(again.list().unwrap()[0].pid, info.pid);
    again.shutdown(true).unwrap();
}

#[test]
fn a_stale_launch_id_never_acts_on_a_newer_process() {
    let state = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let server = host(state.path(), Duration::from_secs(600));
    let client = wait_for_host(state.path());
    let (info, _) = client.spawn(child("sess-g", cwd.path())).unwrap();
    assert!(client.read("sess-g", "launch-old", 0).is_err());
    assert!(client.write("sess-g", "launch-old", b"x\r").is_err());
    assert!(client.resize("sess-g", "launch-old", 90, 30).is_err());
    // A close aimed at an older launch is a no-op: the running child survives.
    assert!(client.close("sess-g", "launch-old").is_err());
    let list = client.list().unwrap();
    assert!(list[0].alive && list[0].pid == info.pid);
    // The same id with another directory is a conflict, never a second process.
    let mut other = child("sess-g", state.path());
    other.launch = "launch-new".into();
    assert!(matches!(
        client.spawn(other),
        Err(ted::terminal_host::SpawnError::Conflict(_))
    ));
    // The same request again adopts the running process and its launch id.
    let (again, existed) = client.spawn(child("sess-g", cwd.path())).unwrap();
    assert!(existed && again.pid == info.pid && again.launch == "launch-sess-g");
    client.shutdown(true).unwrap();
    server.join().unwrap();
}

/// N -> N+1 and back: replacing the installed TED never touches the running
/// host (it runs a content-named private copy), and either GUI build reattaches
/// to the same child process.
#[test]
fn replacing_the_installed_binary_keeps_the_host_and_its_child() {
    let state = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let installed = bin
        .path()
        .join(format!("ted{}", std::env::consts::EXE_SUFFIX));
    let original = std::fs::read(env!("CARGO_BIN_EXE_ted")).unwrap();
    std::fs::write(&installed, &original).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // GUI N starts the host and a child.
    let n = Client::connect_or_start(state.path(), &installed).unwrap();
    let host_exe = n.info().exe.clone();
    let host_pid = n.info().pid;
    let (info, _) = n.spawn(child("sess-u", cwd.path())).unwrap();
    let (mut from, mut all) = (0, Vec::new());
    read_until(&n, "sess-u", &mut from, &mut all, "READY");
    drop(n);

    // The update replaces the installed file (N+1 differs in content).
    let mut next = original.clone();
    next.extend_from_slice(b"\0n+1");
    std::fs::write(&installed, &next).unwrap();
    let n1 = Client::connect_or_start(state.path(), &installed).unwrap();
    assert_eq!(n1.info().pid, host_pid, "the same host serves N+1");
    assert_eq!(n1.info().exe, host_exe, "the host still runs its own copy");
    assert_eq!(n1.list().unwrap()[0].pid, info.pid);
    n1.write("sess-u", "launch-sess-u", b"after-update\r")
        .unwrap();
    read_until(&n1, "sess-u", &mut from, &mut all, "GOT:after-update");
    drop(n1);

    // Rollback to N: same host, same child, output continues without a repeat.
    std::fs::write(&installed, &original).unwrap();
    let back = Client::connect_or_start(state.path(), &installed).unwrap();
    assert_eq!(back.info().pid, host_pid);
    assert_eq!(back.list().unwrap()[0].pid, info.pid);
    back.write("sess-u", "launch-sess-u", b"rolled-back\r")
        .unwrap();
    read_until(&back, "sess-u", &mut from, &mut all, "GOT:rolled-back");
    let text = String::from_utf8_lossy(&all);
    for needle in ["READY", "GOT:after-update", "GOT:rolled-back"] {
        assert_eq!(text.matches(needle).count(), 1, "{needle} in {text:?}");
    }
    back.shutdown(true).unwrap();
}

#[test]
fn a_tampered_host_copy_is_replaced_before_it_is_run() {
    let state = tempfile::tempdir().unwrap();
    let exe = Path::new(env!("CARGO_BIN_EXE_ted"));
    let client = Client::connect_or_start(state.path(), exe).unwrap();
    let copy = std::path::PathBuf::from(&client.info().exe);
    client.shutdown(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Client::connect(state.path()).is_ok() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(50));
    }
    // The old host process may still be winding down; wait until the file is free.
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::write(&copy, b"not a program").is_err() {
        assert!(Instant::now() < deadline, "host copy stayed busy");
        thread::sleep(Duration::from_millis(100));
    }
    let again = Client::connect_or_start(state.path(), exe).unwrap();
    assert_eq!(
        std::fs::read(&copy).unwrap(),
        std::fs::read(exe).unwrap(),
        "the tampered copy was replaced by the verified one"
    );
    again.shutdown(true).unwrap();
}

#[test]
fn a_host_started_inside_the_callers_job_says_it_does_not_survive_the_app() {
    let state = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let path = state.path().to_path_buf();
    let server = thread::spawn(move || {
        assert!(serve_with(&path, Duration::from_secs(600), false).unwrap());
    });
    let client = wait_for_host(state.path());
    assert!(!client.info().survives_app_exit, "recorded in host.json");
    client.spawn(child("job-a", cwd.path())).unwrap();
    let status = ted::terminal_host::status(state.path());
    assert_eq!(status.survives_app_exit, Some(false));
    assert_eq!(status.live_sessions, 1);
    // Actual synthetic host with an open PTY and an absent desktop still
    // defers. A failed guard must release its desktop lease rather than
    // obstructing a later manually closed install.
    assert!(ted::terminal_host::UpdateGuard::acquire(state.path()).is_err());
    assert!(
        ted::file_lock::FileLock::try_acquire_desktop(state.path())
            .unwrap()
            .is_some()
    );
    client.shutdown(true).unwrap();
    server.join().unwrap();
    assert!(ted::terminal_host::UpdateGuard::acquire(state.path()).is_ok());

    // The normal host records that it survives (own state dir: a pipe name of a
    // host that just ended can stay reserved for a moment on Windows).
    let other = tempfile::tempdir().unwrap();
    let server = host(other.path(), Duration::from_secs(600));
    let client = wait_for_host(other.path());
    assert!(client.info().survives_app_exit);
    client.shutdown(true).unwrap();
    server.join().unwrap();
}

#[test]
fn an_idle_real_host_cannot_admit_a_session_during_the_update_lease() {
    use ted::terminal_host::{SpawnError, UpdateGuard};
    let state = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let exe = Path::new(env!("CARGO_BIN_EXE_ted"));
    // Actual independent executable host. Starting this fixture directly
    // avoids a second expensive debug-binary copy under shared runner load;
    // the other process tests still exercise real verified private copies.
    // On panic we only shut down this isolated fixture, never another host.
    struct ProcessFixture {
        process: std::process::Child,
        state: std::path::PathBuf,
    }
    impl Drop for ProcessFixture {
        fn drop(&mut self) {
            if let Ok(Some(_)) = self.process.try_wait() {
                return;
            }
            if let Ok(client) = Client::connect(&self.state) {
                let _ = client.shutdown(true);
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = self.process.try_wait() {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
    let process = ted::background_process::command(exe)
        .args(["terminal-host", "run", "--in-caller-job", "--state-dir"])
        .arg(state.path())
        .env("TED_TOOLS_LOG_DIR", state.path().join("fixture-logs"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let fixture = ProcessFixture {
        process,
        state: state.path().to_path_buf(),
    };
    let client = wait_for_host(state.path());
    let pid = client.info().pid;
    assert_eq!(pid, fixture.process.id());
    assert_ne!(pid, std::process::id());
    let before = ted::terminal_host::status(state.path());
    assert!(before.live_known && before.spawn_admission_fenced);
    assert_eq!(before.live_sessions, 0);
    let guard = UpdateGuard::acquire(state.path()).unwrap();
    // Unlike desktop.lock, the admission lease governs requests sent to the
    // *already running private host executable* via authenticated IPC.
    let denied = client.spawn(child("during-update", cwd.path()));
    assert!(matches!(denied, Err(SpawnError::Refused(ref e)) if e.contains("update")));
    assert!(client.list().unwrap().is_empty());
    guard.check().unwrap();
    let output = ted::background_process::command(exe)
        .args(["terminal-host", "status", "--state-dir"])
        .arg(state.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["spawn_admission_fenced"], true);
    assert_eq!(report["live_sessions"], 0);
    // The host and the installation lease are still independent of one
    // another's PID, and the guard has not ended a single process.
    assert_eq!(client.info().pid, pid);
    drop(guard);

    let (session, _) = client.spawn(child("after-update", cwd.path())).unwrap();
    assert!(session.alive);
    assert!(UpdateGuard::acquire(state.path()).is_err());
    assert!(
        client
            .list()
            .unwrap()
            .iter()
            .any(|s| s.pid == session.pid && s.alive)
    );
    client.close("after-update", "launch-after-update").unwrap();
    assert!(UpdateGuard::acquire(state.path()).is_ok());
    client.shutdown(false).unwrap();
}

#[test]
fn a_new_host_cannot_start_or_publish_while_the_update_lease_is_held() {
    use ted::terminal_host::{UpdateGuard, start_host};
    let state = tempfile::tempdir().unwrap();
    let exe = Path::new(env!("CARGO_BIN_EXE_ted"));
    let guard = UpdateGuard::acquire(state.path()).unwrap();
    assert!(start_host(state.path(), exe).is_err());
    assert!(!state.path().join("terminal-host").exists());
    // The hidden command entry point also refuses before publishing identity.
    let output = ted::background_process::command(exe)
        .args(["terminal-host", "run", "--state-dir"])
        .arg(state.path())
        .env("TED_TOOLS_LOG_DIR", state.path().join("fixture-logs"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("terminal host launch deferred"));
    assert!(!state.path().join("terminal-host").exists());
    guard.check().unwrap();
    drop(guard);
    // Reuse the same state after refusal. Existing private-executable
    // regressions cover successful copy/start; this fixture exercises actual
    // listener publication without another debug-binary copy.
    let server = host(state.path(), Duration::from_secs(600));
    let client = wait_for_host(state.path());
    assert!(ted::terminal_host::status(state.path()).spawn_admission_fenced);
    client.shutdown(false).unwrap();
    server.join().unwrap();
}
