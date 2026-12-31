//! Synthetic two-service local Git/Pist control fixture. Never launches Pist,
//! executes a service, or contacts Jira/remote Git. Actual TED CLI/MCP/auth HTTP.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

fn git(path: &Path, args: &[&str]) -> String {
    let mut c = Command::new("git");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            c.env_remove(k);
        }
    }
    let o = c
        .arg("-C")
        .arg(path)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "fixture git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().into()
}
fn save(p: &Path, b: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, b).unwrap();
}
fn hash(domain: &[u8], path: &Path) -> String {
    let mut h = Sha256::new();
    h.update(domain);
    h.update(path.canonicalize().unwrap().to_str().unwrap().as_bytes());
    format!("{:x}", h.finalize())
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}
struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    state: PathBuf,
    pist: PathBuf,
    config: PathBuf,
    work: PathBuf,
    request: Value,
    services: Vec<(PathBuf, PathBuf)>,
    response: Value,
}
impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        let state = tmp.path().join("state");
        let pist = tmp.path().join("pist");
        let config = tmp.path().join("ted.toml");
        let mut packages = Vec::new();
        let mut response = json!({"pist":true,"result":{}});
        let mut services = Vec::new();
        let mut ted_repos = String::new();
        let mut pist_services = String::new();
        for (id, service) in ["alpha", "beta"].into_iter().enumerate() {
            let child = format!("DEMO-{}", id + 10);
            let branch = format!("feature/{child}-{service}");
            let clone = root.join("repos").join(service);
            std::fs::create_dir_all(&clone).unwrap();
            git(&clone, &["init"]);
            git(&clone, &["config", "user.name", "Synthetic"]);
            git(
                &clone,
                &["config", "user.email", "synthetic@example.invalid"],
            );
            git(
                &clone,
                &["remote", "add", "origin", clone.to_str().unwrap()],
            );
            save(&clone.join("baseline.txt"), b"fixture");
            git(&clone, &["add", "baseline.txt"]);
            git(&clone, &["commit", "-m", "fixture"]);
            let tree = root.join(".worktrees/DEMO-1").join(service);
            std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
            git(
                &clone,
                &["worktree", "add", "-b", &branch, tree.to_str().unwrap()],
            );
            let sha = git(&tree, &["rev-parse", "HEAD"]);
            response["result"][service] = json!({"profile":"DEMO-1","log_profile":"DEMO-999","source":"feature","state":"running","detail":"SECRET-DETAIL-DO-NOT-RETURN","identity":{"kind":"feature","branch":branch,"reference":null,"commit":sha,"dirty":false,"observed_unix_ms":now(),"checkout_path_sha256":hash(b"pist.checkout.path.v1\0",&tree),"git_common_path_sha256":hash(b"pist.checkout.common.v1\0",&clone.join(".git"))}});
            packages.push(json!({"id":format!("p{id}"),"title":"SECRET-PACKAGE-NOTE","repo":service,"branch":branch,"subtask":child,"status":"doing"}));
            ted_repos += &format!(
                "\n[agent.repos.{service}]\npath={:?}\norigin_url={:?}\n",
                clone.to_string_lossy(),
                clone.to_string_lossy()
            );
            pist_services += &format!("\n[services.{service}]\nport={}\n", 8081 + id);
            services.push((clone, tree));
        }
        // Unrequested status row must never be returned, even if valid.
        response["result"]["gamma"] = json!({"profile":"DEMO-999","source":"feature","state":"running","detail":"SECRET-GAMMA"});
        response["result"]["beta"]["identity"]["branch"] = json!("feature/DEMO-99-wrong");
        let work = state.join("work/DEMO-1/work.json");
        let record = json!({"key":"DEMO-1","packages":packages,"sessions":[]});
        save(&work, &serde_json::to_vec(&record).unwrap());
        let w: ted::work::Work = serde_json::from_value(record).unwrap();
        let request = json!({"action":"pist_context","key":"DEMO-1","expected_binding":w.package_binding_digest()});
        save(
            &pist.join("pist.toml"),
            format!("workspace={:?}\n{pist_services}", root.to_string_lossy()).as_bytes(),
        );
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        save(&config,format!("version=1\n[radar]\nexecutable='nonexistent-fixture-radar-for-pist-context'\n[workflows]\ndirectory='workflows'\nrunner=false\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[deploy]\nenabled=false\n[jenkins]\nenabled=false\n[pr_gate]\nenabled=false\n[daemon]\nport={port}\nstate_dir={:?}\n[agent]\nsession_root={:?}\n{ted_repos}",state.to_string_lossy(),root.to_string_lossy()).as_bytes());
        Self {
            _tmp: tmp,
            root,
            state,
            pist,
            config,
            work,
            request,
            services,
            response,
        }
    }
    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ted"));
        c.current_dir(self.config.parent().unwrap())
            .env("PIST_HOME", &self.pist)
            .env(
                "TED_TOOLS_LOG_DIR",
                self.config.parent().unwrap().join("logs"),
            );
        c
    }
    fn cli(&self, req: &Value) -> std::process::Output {
        let reqpath = self.root.join("request.json");
        save(&reqpath, &serde_json::to_vec(req).unwrap());
        self.cmd()
            .args(["workspace", "--config"])
            .arg(&self.config)
            .arg("--request")
            .arg(reqpath)
            .output()
            .unwrap()
    }
    fn cli_ok(&self) -> Value {
        let out = self.cli(&self.request);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn mcp(&self) -> Value {
        let mut p = self
            .cmd()
            .args(["mcp", "--config"])
            .arg(&self.config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(p.stdin.take().unwrap(),"{}",json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ted_workspace_pist_context","arguments":{"key":"DEMO-1","expected_binding":self.request["expected_binding"]}}})).unwrap();
        let out = p.wait_with_output().unwrap();
        assert!(out.status.success());
        let r: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_ne!(r["result"]["isError"], true, "{r}");
        serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }
    fn http(&self) -> Value {
        let mut daemon = Daemon(
            self.cmd()
                .args(["daemon", "--config"])
                .arg(&self.config)
                .arg("--cwd")
                .arg(&self.root)
                .arg("--no-open")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        let url = loop {
            assert!(daemon.0.try_wait().unwrap().is_none());
            if let Ok(v) = std::fs::read_to_string(self.state.join("daemon.url")) {
                break v;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(50));
        };
        let (address, token) = url.trim().split_once("/#token=").unwrap();
        let address = address.strip_prefix("http://").unwrap();
        let call = |auth: &str| {
            let mut s = TcpStream::connect(address).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(25))).unwrap();
            let b = self.request.to_string();
            write!(s,"POST /api/workspace HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Ted-Token: {auth}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",b.len()).unwrap();
            let mut r = String::new();
            s.read_to_string(&mut r).unwrap();
            r
        };
        assert!(call("wrong").starts_with("HTTP/1.1 401"));
        let r = call(token);
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap()
    }
    fn snapshot(&self) -> Vec<Vec<u8>> {
        let mut v = vec![
            std::fs::read(&self.work).unwrap(),
            std::fs::read(self.pist.join("pist.toml")).unwrap(),
            std::fs::read(self.pist.join("control.json")).unwrap(),
        ];
        for (repo, tree) in &self.services {
            v.push(std::fs::read(repo.join(".git/config")).unwrap());
            v.push(git(repo, &["for-each-ref", "--format=%(refname) %(objectname)"]).into_bytes());
            let index = git(
                tree,
                &["rev-parse", "--path-format=absolute", "--git-path", "index"],
            );
            v.push(std::fs::read(index).unwrap());
        }
        v
    }
}
struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
// On BSD an accepted socket can inherit a nonblocking listener's mode.
// Explicitly normalize it and keep partial frames across transient read
// timeouts. A malformed, closed, or still incomplete frame remains a failure.
fn read_status_frame(stream: &mut TcpStream) -> Value {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let deadline = Instant::now() + Duration::from_millis(2800);
    let mut frame = Vec::new();
    let mut chunk = [0_u8; 512];
    loop {
        assert!(
            Instant::now() < deadline,
            "fixture status frame deadline exceeded"
        );
        match stream.read(&mut chunk) {
            Ok(0) => panic!("fixture status frame closed before newline"),
            Ok(n) => {
                frame.extend_from_slice(&chunk[..n]);
                assert!(frame.len() <= 4096, "fixture status frame exceeded bound");
                if let Some(newline) = frame.iter().position(|b| *b == b'\n') {
                    assert_eq!(
                        newline + 1,
                        frame.len(),
                        "fixture received trailing request bytes"
                    );
                    return serde_json::from_slice(&frame).expect("fixture status request JSON");
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(e) => panic!("fixture status read: {e}"),
        }
    }
}

struct Server {
    stop: Arc<AtomicBool>,
    reply: Arc<Mutex<Value>>,
    calls: Arc<Mutex<Vec<Value>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Server {
    fn new(f: &Fixture) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = "a".repeat(64);
        save(
            &f.pist.join("control.json"),
            &serde_json::to_vec(&json!({"port":port,"token":token,"pid":std::process::id()}))
                .unwrap(),
        );
        let stop = Arc::new(AtomicBool::new(false));
        let reply = Arc::new(Mutex::new(f.response.clone()));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (done, response, seen) = (stop.clone(), reply.clone(), calls.clone());
        let thread = std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut s, _)) => {
                        let req = read_status_frame(&mut s);
                        assert_eq!(req, json!({"op":"status","token":token}));
                        seen.lock().unwrap().push(req);
                        writeln!(s, "{}", response.lock().unwrap()).unwrap();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => panic!("fixture listener: {e}"),
                }
            }
        });
        Self {
            stop,
            reply,
            calls,
            thread: Some(thread),
        }
    }
    fn set(&self, v: Value) {
        *self.reply.lock().unwrap() = v;
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take()
            && let Err(failure) = thread.join()
        {
            if std::thread::panicking() {
                // The fixture thread's panic hook already records its failure.
                // Do not abort the test process while reporting the first assertion.
                eprintln!("Pist fixture thread also failed during cleanup");
            } else {
                std::panic::resume_unwind(failure);
            }
        }
    }
}
fn stable(mut v: Value) -> Value {
    assert!(v["checked_unix_ms"].is_number());
    v.as_object_mut().unwrap().remove("checked_unix_ms");
    v
}
#[test]
fn two_service_scope_read_only_cli_mcp_http_parity_and_refusals() {
    let f = Fixture::new();
    let s = Server::new(&f);
    let before = f.snapshot();
    let v = f.cli_ok();
    assert_eq!(v["rows"][0]["status"], "matched", "{v}");
    assert_eq!(v["rows"][1]["status"], "mismatch", "{v}");
    assert_eq!(v["rows"][1]["reason"], "running_branch_mismatch");
    assert_eq!(v["rows"].as_array().unwrap().len(), 2);
    assert_eq!(v["write_authorized"], false);
    assert_eq!(v["deploy_proven"], false);
    assert!(!v.to_string().contains("SECRET"));
    assert!(!v.to_string().contains("gamma"));
    assert!(!v.to_string().contains("checkout_path_sha256"));
    assert_eq!(stable(v.clone()), stable(f.mcp()));
    assert_eq!(stable(v), stable(f.http()));
    assert_eq!(before, f.snapshot());
    assert_eq!(s.calls.lock().unwrap().len(), 6);
    let mut wrong = f.request.clone();
    wrong["expected_binding"] = json!("a".repeat(64));
    assert!(!f.cli(&wrong).status.success());
    assert_eq!(s.calls.lock().unwrap().len(), 6);
    let mut reply = f.response.clone();
    reply["result"]["alpha"]["identity"]["observed_unix_ms"] = json!(1);
    s.set(reply);
    let v = f.cli_ok();
    assert_eq!(v["rows"][0]["reason"], "launch_identity_stale");
    assert_eq!(v["rows"][0]["status"], "unknown");
    let mut reply = f.response.clone();
    reply["result"]["alpha"]["identity"]["checkout_path_sha256"] = json!("f".repeat(64));
    s.set(reply);
    assert_eq!(f.cli_ok()["rows"][0]["reason"], "running_checkout_mismatch");
    let mut reply = f.response.clone();
    reply["result"]["alpha"]["identity"]["git_common_path_sha256"] = json!("f".repeat(64));
    s.set(reply);
    assert_eq!(f.cli_ok()["rows"][0]["reason"], "running_checkout_mismatch");
    let mut reply = f.response.clone();
    reply["result"]["alpha"]["identity"]["commit"] = json!("f".repeat(40));
    s.set(reply);
    assert_eq!(f.cli_ok()["rows"][0]["reason"], "running_commit_mismatch");
    let mut reply = f.response.clone();
    reply["result"]["alpha"]["profile"] = json!("DEMO-99");
    s.set(reply);
    assert_eq!(f.cli_ok()["rows"][0]["reason"], "running_scope_mismatch");
    let mut reply = f.response.clone();
    reply["result"]["alpha"]
        .as_object_mut()
        .unwrap()
        .remove("identity");
    s.set(reply);
    assert_eq!(f.cli_ok()["rows"][0]["reason"], "launch_identity_missing");
    s.set(f.response.clone());
    save(&f.services[0].1.join("dirty.txt"), b"local edit");
    assert_eq!(
        f.cli_ok()["rows"][0]["reason"],
        "dirty_or_unverified_source"
    );
    std::fs::remove_file(f.services[0].1.join("dirty.txt")).unwrap();
    git(
        &f.services[0].0,
        &["worktree", "remove", f.services[0].1.to_str().unwrap()],
    );
    assert_eq!(f.cli_ok()["rows"][0]["reason"], "worktree_missing");
    assert_ne!(f.cli_ok()["rows"][0]["status"], "matched");
}

#[test]
fn fixture_accepts_fragmented_request_after_transient_timeout() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut server = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("fixture listener: {e}"),
        }
    };
    let reader = std::thread::spawn(move || read_status_frame(&mut server));
    client.write_all(b"{\"op\":\"stat").unwrap();
    std::thread::sleep(Duration::from_millis(250));
    client.write_all(b"us\"}\n").unwrap();
    assert_eq!(reader.join().unwrap(), json!({"op":"status"}));
}
