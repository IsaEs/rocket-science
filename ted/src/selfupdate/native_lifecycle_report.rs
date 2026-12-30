//! Ignored, explicitly invoked two-tag laboratory report. The unit-test
//! module is never present in a shipping executable. Only paths inside a
//! newly created disposable fixture are passed to replace/install_gated.
//! The active-swap laboratory intentionally does NOT authorize product
//! installation: the real UpdateGuard must refuse while that PTY is live.
use super::*;
use crate::{
    agent_live::{Probe, probe},
    terminal_host::{Client, HostStatus, SpawnError, SpawnSpec, UpdateGuard, status},
};
use anyhow::{Context, Result as AResult, anyhow, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn required(name: &str) -> AResult<String> {
    std::env::var(name).with_context(|| format!("Missing explicit report input {name}"))
}

fn plain(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}

fn digest_file(path: &Path) -> AResult<String> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && plain(&meta) && meta.len() <= MAX_ASSET as u64,
        "Report binary is not a bounded regular file"
    );
    let mut file = fs::File::open(path)?.take(MAX_ASSET as u64 + 1);
    let mut hash = Sha256::new();
    let count = std::io::copy(&mut file, &mut hash)?;
    ensure!(count == meta.len(), "Report binary changed while hashing");
    Ok(format!("{:x}", hash.finalize()))
}

#[derive(Debug, Serialize)]
struct Binary {
    #[serde(skip)]
    path: PathBuf,
    commit: String,
    tag: String,
    sha256: String,
    version: String,
    protocol: u32,
}
impl Binary {
    fn read(label: &str) -> AResult<Self> {
        let get = |suffix: &str| required(&format!("TED_NATIVE_UPGRADE_{label}_{suffix}"));
        let raw = PathBuf::from(get("EXE")?);
        ensure!(raw.is_absolute(), "Input executable must be absolute");
        ensure!(
            fs::symlink_metadata(&raw)?.is_file() && plain(&fs::symlink_metadata(&raw)?),
            "Input executable must not be linked"
        );
        let path = fs::canonicalize(raw)?;
        let commit = get("COMMIT")?;
        ensure!(
            commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "Exact commit SHA required"
        );
        let tag = get("TAG")?;
        ensure!(crate::update::valid_tag(&tag), "Invalid fixture tag");
        let sha256 = get("SHA256")?;
        ensure!(
            crate::update::valid_digest(&sha256) && digest_file(&path)? == sha256,
            "Input binary SHA256 mismatch"
        );
        let version = version_output(&path).context("Input executable did not report version")?;
        ensure!(
            version.starts_with("ted ") && version.ends_with(&format!("({tag})")),
            "Input executable did not report exact tag"
        );
        let protocol = output(&path, &["terminal-host", "protocol"])?
            .trim()
            .parse()?;
        ensure!(
            digest_file(&path)? == sha256,
            "Input binary changed after version/protocol probe"
        );
        Ok(Self {
            path,
            commit,
            tag,
            sha256,
            version,
            protocol,
        })
    }

    fn verify_installed(&self, target: &Path) -> AResult<()> {
        ensure!(
            digest_file(target)? == self.sha256,
            "Installed fixture fingerprint mismatch"
        );
        ensure!(
            version_output(target).as_deref() == Some(&self.version),
            "Installed fixture tag mismatch"
        );
        Ok(())
    }
}

fn output(exe: &Path, args: &[&str]) -> AResult<String> {
    let mut cmd = crate::background_process::command(exe);
    cmd.args(args).stdin(Stdio::null());
    let (ok, stdout, _) =
        run_limited(cmd, 16 * 1024, Duration::from_secs(20)).map_err(|e| anyhow!("{e}"))?;
    ensure!(ok, "Fixture CLI probe failed");
    Ok(String::from_utf8(stdout)?)
}

fn cli_status(exe: &Path, state: &Path, live: usize, host: &HostWitness) -> AResult<Value> {
    let state = state.to_str().context("Non-UTF8 fixture state path")?;
    let v: Value = serde_json::from_str(&output(
        exe,
        &["terminal-host", "status", "--state-dir", state],
    )?)?;
    ensure!(
        v["state"] == "compatible"
            && v["live_known"] == true
            && v["live_sessions"] == live
            && v["host_version"] == host.version
            && v["host_protocol"] == host.protocol
            && v["spawn_admission_fenced"] == true
            && v["survives_app_exit"] == host.survives_app_exit,
        "Tagged CLI did not authenticate to expected host state"
    );
    Ok(v)
}

fn fingerprint(pid: u32) -> AResult<u64> {
    match probe(pid) {
        Probe::Present(start) => Ok(start),
        _ => Err(anyhow!("Fixture process identity unavailable")),
    }
}

#[cfg(windows)]
fn process_image(pid: u32) -> AResult<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    };
    // SAFETY: handle is checked and closed; the buffer length is supplied to
    // the OS and bounded before converting the returned UTF-16 path.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        ensure!(!handle.is_null(), "Cannot open fixture host process image");
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        ensure!(
            ok != 0 && len > 0 && (len as usize) < buf.len(),
            "Cannot query fixture host process image"
        );
        Ok(PathBuf::from(std::ffi::OsString::from_wide(
            &buf[..len as usize],
        )))
    }
}

#[cfg(target_os = "macos")]
fn process_image(pid: u32) -> AResult<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: bounded writable buffer, valid pid conversion.
    let n = unsafe {
        libc::proc_pidpath(
            pid.try_into()?,
            buf.as_mut_ptr().cast(),
            buf.len().try_into()?,
        )
    };
    ensure!(
        n > 0 && (n as usize) < buf.len(),
        "Cannot query fixture host process image"
    );
    let end = buf
        .iter()
        .position(|b| *b == 0)
        .context("Unterminated process image path")?;
    Ok(PathBuf::from(std::ffi::OsString::from_vec(
        buf[..end].to_vec(),
    )))
}

#[cfg(target_os = "linux")]
fn process_image(pid: u32) -> AResult<PathBuf> {
    Ok(fs::read_link(format!("/proc/{pid}/exe"))?)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn process_image(_pid: u32) -> AResult<PathBuf> {
    Err(anyhow!("Process image evidence unavailable on this target"))
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct HostWitness {
    pid: u32,
    start_fingerprint: u64,
    version: String,
    protocol: u32,
    private_image_sha256: String,
    survives_app_exit: bool,
}
fn host_witness(client: &Client, state: &Path, n: &Binary) -> AResult<HostWitness> {
    let info = client.info();
    let start = fingerprint(info.pid)?;
    let claimed = fs::canonicalize(&info.exe)?;
    let actual = fs::canonicalize(process_image(info.pid)?)?;
    let expected_dir = fs::canonicalize(state.join(crate::terminal_host::DIR))?;
    ensure!(
        actual == claimed && actual.parent() == Some(expected_dir.as_path()),
        "Host process does not run the fixture private image"
    );
    let name = format!(
        "ted-host-{}{}",
        &n.sha256[..16],
        std::env::consts::EXE_SUFFIX
    );
    ensure!(
        actual.file_name().is_some_and(|p| p == name.as_str()),
        "Unexpected private image name"
    );
    let hash = digest_file(&actual)?;
    ensure!(
        hash == n.sha256 && fingerprint(info.pid)? == start,
        "Host private image/process fingerprint changed"
    );
    ensure!(
        info.version.ends_with(&format!("({})", n.tag)) && info.protocol == n.protocol,
        "Host version/protocol mismatch"
    );
    Ok(HostWitness {
        pid: info.pid,
        start_fingerprint: start,
        version: info.version.clone(),
        protocol: info.protocol,
        private_image_sha256: hash,
        survives_app_exit: info.survives_app_exit,
    })
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct ChildWitness {
    pid: u32,
    start_fingerprint: u64,
    launch: String,
}
fn child_witness(client: &Client, id: &str) -> AResult<ChildWitness> {
    let rows = client.list().map_err(|e| anyhow!("{e}"))?;
    let row = rows
        .iter()
        .find(|s| s.id == id)
        .context("Fixture child missing")?;
    ensure!(row.alive, "Fixture child not alive");
    Ok(ChildWitness {
        pid: row.pid,
        start_fingerprint: fingerprint(row.pid)?,
        launch: row.launch.clone(),
    })
}

fn child(id: &str, cwd: &Path) -> SpawnSpec {
    let (program, args) = if cfg!(windows) {
        ("powershell.exe", vec!["-NoProfile".into(), "-Command".into(),
            "Write-Host READY; while($true){$l=[Console]::In.ReadLine(); if($null -eq $l){break}; Write-Host \"GOT:$l\"}".into()])
    } else {
        (
            "/bin/sh",
            vec![
                "-c".into(),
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

#[derive(Default)]
struct Transcript {
    offset: u64,
    bytes: Vec<u8>,
}
impl Transcript {
    fn until(&mut self, client: &Client, id: &str, needle: &str) -> AResult<()> {
        let deadline = Instant::now() + Duration::from_secs(25);
        let launch = format!("launch-{id}");
        while Instant::now() < deadline {
            let out = client
                .read(id, &launch, self.offset)
                .map_err(|e| anyhow!("{e}"))?;
            ensure!(
                out.dropped == 0 && out.next == self.offset + out.bytes.len() as u64,
                "Fixture scrollback gap, duplicate, or non-monotonic cursor"
            );
            self.offset = out.next;
            let before = String::from_utf8_lossy(&self.bytes)
                .matches("\x1b[6n")
                .count();
            self.bytes.extend(out.bytes);
            ensure!(
                self.bytes.len() <= 128 * 1024,
                "Fixture transcript exceeded bound"
            );
            let text = String::from_utf8_lossy(&self.bytes);
            // ConPTY cursor report requests: each is answered exactly once.
            for _ in before..text.matches("\x1b[6n").count() {
                client
                    .write(id, &launch, b"\x1b[1;1R")
                    .map_err(|e| anyhow!("{e}"))?;
            }
            if text.contains(needle) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(30));
        }
        Err(anyhow!("Fixture echo deadline exceeded"))
    }

    fn echo(&mut self, client: &Client, id: &str, value: &str) -> AResult<()> {
        client
            .write(id, &format!("launch-{id}"), format!("{value}\r").as_bytes())
            .map_err(|e| anyhow!("{e}"))?;
        self.until(client, id, &format!("GOT:{value}"))
    }

    /// Replay retained bytes from offset zero without responding to historical
    /// cursor requests. A new client must see the exact already-read prefix.
    fn verify_replay(&self, client: &Client, id: &str) -> AResult<()> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut offset = 0u64;
        let mut bytes = Vec::new();
        while offset < self.offset && Instant::now() < deadline {
            let out = client
                .read(id, &format!("launch-{id}"), offset)
                .map_err(|e| anyhow!("{e}"))?;
            ensure!(
                out.dropped == 0 && out.next == offset + out.bytes.len() as u64,
                "Replay cursor gap or duplicate"
            );
            offset = out.next;
            bytes.extend(out.bytes);
            ensure!(bytes.len() <= 128 * 1024, "Replay exceeded bound");
            if offset < self.offset {
                thread::sleep(Duration::from_millis(25));
            }
        }
        ensure!(
            offset >= self.offset && bytes.starts_with(&self.bytes),
            "Retained transcript prefix changed"
        );
        Ok(())
    }

    fn counts(&self, expected: &[&str]) -> AResult<Value> {
        let text = String::from_utf8_lossy(&self.bytes);
        for token in expected {
            ensure!(
                text.matches(token).count() == 1,
                "Fixture output token was lost or duplicated"
            );
        }
        Ok(json!({"offset":self.offset,"exactly_once_tokens":expected,"dropped_bytes":0}))
    }
}

/// A guard can only connect to this freshly created, isolated state. No
/// process list or installed/user state is scanned or killed. Host requests
/// use the fixture's authenticated IPC; on panic clean up fixture children.
struct Fixture {
    _root: tempfile::TempDir,
    root: PathBuf,
    state: PathBuf,
    cwd: PathBuf,
    installed: PathBuf,
}
impl Fixture {
    fn new() -> AResult<Self> {
        let root = tempfile::tempdir()?;
        let raw = root.path().to_path_buf();
        let state = raw.join("state");
        let cwd = raw.join("cwd");
        let bin = raw.join("bin");
        for p in [&state, &cwd, &bin] {
            fs::create_dir(p)?;
        }
        let installed = bin.join(format!("ted{}", std::env::consts::EXE_SUFFIX));
        Ok(Self {
            _root: root,
            root: raw,
            state,
            cwd,
            installed,
        })
    }

    fn check_paths(&self) -> AResult<()> {
        let root_meta = fs::symlink_metadata(&self.root)?;
        ensure!(
            root_meta.is_dir() && plain(&root_meta),
            "Fixture root is not a plain directory"
        );
        let root = fs::canonicalize(&self.root)?;
        for p in [
            &self.state,
            &self.cwd,
            self.installed.parent().context("Fixture bin missing")?,
        ] {
            ensure!(
                fs::canonicalize(p)?.parent() == Some(root.as_path())
                    && fs::symlink_metadata(p)?.is_dir()
                    && plain(&fs::symlink_metadata(p)?),
                "Fixture directory escaped disposable root"
            );
        }
        ensure!(
            self.installed
                .file_name()
                .is_some_and(|n| n == format!("ted{}", std::env::consts::EXE_SUFFIX).as_str()),
            "Fixture installed basename mismatch"
        );
        Ok(())
    }

    fn lab_swap(&self, next: &Binary) -> AResult<()> {
        self.check_paths()?;
        let staged = self.installed.with_file_name("laboratory-stage");
        ensure!(
            fs::symlink_metadata(&self.installed)?.is_file()
                && plain(&fs::symlink_metadata(&self.installed)?),
            "Fixture installed target is not a plain file"
        );
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)?;
        std::io::copy(
            &mut fs::File::open(&next.path)?.take(MAX_ASSET as u64 + 1),
            &mut file,
        )?;
        file.sync_all()?;
        drop(file);
        copy_permissions(&staged);
        ensure!(
            digest_file(&staged)? == next.sha256,
            "Laboratory stage hash mismatch"
        );
        let _target_lock = UpdateLock::acquire(&self.installed).map_err(|e| anyhow!("{e}"))?;
        // Deliberately test-only physical replace while the *product guard
        // has already refused*. Never use this as authorization to install.
        replace(&self.installed, &staged).map_err(|e| anyhow!("{e}"))?;
        next.verify_installed(&self.installed)?;
        Ok(())
    }

    fn release_source(&self, n: &Binary, n1: &Binary) -> AResult<Source> {
        self.check_paths()?;
        let root = self.root.join("releases-fixture");
        for b in [n, n1] {
            let version_dir = root.join("fixture/repo/releases/download").join(&b.tag);
            fs::create_dir_all(&version_dir)?;
            let name = asset_names("ted").remove(0);
            let dest = version_dir.join(&name);
            fs::copy(&b.path, &dest)?;
            ensure!(
                digest_file(&dest)? == b.sha256,
                "Release fixture bytes changed"
            );
            fs::write(
                version_dir.join("SHA256SUMS"),
                format!("{}  {name}\n", b.sha256),
            )?;
        }
        // cfg(test) only, local file:// asset tree; no network release or
        // external curlrc. Percent-encode spaces and non-ASCII path bytes.
        let path = fs::canonicalize(root)?.to_string_lossy().replace('\\', "/");
        let path = path.strip_prefix("//?/").unwrap_or(&path);
        let path = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        let mut uri = String::from("file://");
        for b in path.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'/' | b':' | b'.' | b'-' | b'_' | b'~') {
                uri.push(b as char);
            } else {
                uri.push_str(&format!("%{b:02X}"));
            }
        }
        Source::resolve(Some("fixture/repo"), Some(&uri), None).map_err(|e| anyhow!("{e}"))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.check_paths().is_err() {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match Client::connect(&self.state) {
                Ok(c) => {
                    let _ = c.shutdown(true);
                }
                Err(crate::terminal_host::ConnectError::NotRunning) => break,
                Err(_) => {}
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

fn backup_set(fixture: &Fixture) -> AResult<std::collections::BTreeMap<String, String>> {
    fixture.check_paths()?;
    let mut files = std::collections::BTreeMap::new();
    for entry in fs::read_dir(fixture.installed.parent().context("Fixture bin missing")?)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains(".old-") {
            let hash = digest_file(&entry.path())?;
            ensure!(
                files.insert(name, hash).is_none(),
                "Duplicate fixture recovery file"
            );
        }
    }
    Ok(files)
}

fn run_report(report: &mut Value) -> AResult<()> {
    let n = Binary::read("N")?;
    let n1 = Binary::read("N1")?;
    ensure!(
        n.tag != n1.tag && n.sha256 != n1.sha256 && n.commit != n1.commit,
        "Two separately tagged exact builds required"
    );
    ensure!(
        current_tag() == Some(n1.tag.as_str()),
        "Compile the report client library with exact N+1 tag"
    );
    ensure!(
        n.protocol == n1.protocol && n.protocol == crate::terminal_host::PROTOCOL,
        "Incompatible protocols: active swap not evaluated"
    );
    report["reference"] = serde_json::to_value(&n)?;
    report["candidate"] = serde_json::to_value(&n1)?;
    let fixture = Fixture::new()?;
    fixture.check_paths()?;
    ensure!(
        !n.path.starts_with(&fixture.root) && !n1.path.starts_with(&fixture.root),
        "Input binary unexpectedly in mutation fixture"
    );
    fs::copy(&n.path, &fixture.installed)?;
    n.verify_installed(&fixture.installed)?;
    let source = fixture.release_source(&n, &n1)?;
    let mut client = Client::connect_or_start(&fixture.state, &fixture.installed)?;
    let host = host_witness(&client, &fixture.state, &n)?;
    report["host"] = serde_json::to_value(&host)?;
    let id = "native-upgrade-active";
    let (initial, existed) = client
        .spawn(child(id, &fixture.cwd))
        .map_err(|e| anyhow!("{e}"))?;
    ensure!(!existed && initial.alive, "Fixture child did not start");
    let child_start = child_witness(&client, id)?;
    let mut transcript = Transcript::default();
    transcript.until(&client, id, "READY")?;
    transcript.echo(&client, id, "before-gate")?;
    report["phases"]["n_cli_status"] = cli_status(&fixture.installed, &fixture.state, 1, &host)?;

    // Product refusal: never enter installer on active PTY. This is the
    // same guard acquisition used by update::run_tag.
    let active_gate_reason = match UpdateGuard::acquire(&fixture.state) {
        Err(error) => error,
        Ok(_) => return Err(anyhow!("Product allowed active terminal installation")),
    };
    ensure!(
        active_gate_reason
            == "ertelendi: terminal hostunda 1 açık oturum var. Terminal koruması doğrulanana kadar önce oturumları kapatın.",
        "Product refusal was not the active-session gate"
    );
    ensure!(
        crate::file_lock::FileLock::try_acquire_desktop(&fixture.state)?.is_some(),
        "Failed active-session guard leaked desktop lease"
    );
    n.verify_installed(&fixture.installed)?;
    ensure!(
        child_witness(&client, id)? == child_start
            && host_witness(&client, &fixture.state, &n)? == host,
        "Product refusal disturbed fixture process"
    );
    transcript.echo(&client, id, "after-refusal")?;
    report["phases"]["product_active_gate"] = json!({"refused":true,"reason":"active_session_gate","installed_sha256":n.sha256,"same_child":true,"same_host":true});

    // Laboratory only: actual binary bytes, direct private replace helper;
    // this does NOT exercise or weaken product live-install authorization.
    drop(client);
    fixture.lab_swap(&n1)?;
    client = Client::connect(&fixture.state)?;
    ensure!(
        host_witness(&client, &fixture.state, &n)? == host
            && child_witness(&client, id)? == child_start,
        "Laboratory N+1 swap changed process identity"
    );
    report["phases"]["lab_n1_cli_status"] =
        cli_status(&fixture.installed, &fixture.state, 1, &host)?;
    transcript.echo(&client, id, "after-lab-n1")?;
    drop(client);
    fixture.lab_swap(&n)?;
    client = Client::connect(&fixture.state)?;
    ensure!(
        host_witness(&client, &fixture.state, &n)? == host
            && child_witness(&client, id)? == child_start,
        "Laboratory N rollback changed process identity"
    );
    transcript.echo(&client, id, "after-lab-rollback")?;
    transcript.verify_replay(&client, id)?;
    report["phases"]["lab_n_rollback_cli_status"] =
        cli_status(&fixture.installed, &fixture.state, 1, &host)?;
    report["phases"]["lab_active_swap_and_rollback"] = json!({
        "lab_only_no_product_authority":true,"same_host":true,"same_child":child_start,"replayed_exact_prefix":true,
        "n1_sha256":n1.sha256,"rollback_sha256":n.sha256,
        "transcript":transcript.counts(&["READY","GOT:before-gate","GOT:after-refusal","GOT:after-lab-n1","GOT:after-lab-rollback"])?,
    });

    // Product-approved closed-session install with actual local manifest and
    // target/desktop/admission OS locks; no release server and no user path.
    client
        .close(id, &initial.launch)
        .map_err(|e| anyhow!("{e}"))?;
    wait_absent(child_start.pid)?;
    let guard = UpdateGuard::acquire(&fixture.state).map_err(|e| anyhow!("{e}"))?;
    let denied = client.spawn(child("during-guard", &fixture.cwd));
    ensure!(
        matches!(denied, Err(SpawnError::Refused(ref e)) if e.contains("update"))
            && client.list().map_err(|e| anyhow!("{e}"))?.is_empty(),
        "Idle host accepted new PTY during update guard"
    );
    let manifest = fetch_manifest(&source, &n1.tag).map_err(|e| anyhow!("{e}"))?;
    let gate = |_: &Path| guard.check();
    ensure!(
        install_gated(
            &source,
            "ted",
            &n1.tag,
            &manifest,
            &fixture.installed,
            &gate
        )
        .map_err(|e| anyhow!("{e}"))?
            == Outcome::Installed,
        "Guarded N+1 fixture install failed"
    );
    n1.verify_installed(&fixture.installed)?;
    guard.check().map_err(|e| anyhow!("{e}"))?;
    ensure!(
        host_witness(&client, &fixture.state, &n)? == host,
        "Idle host identity changed during guarded install"
    );
    report["phases"]["guarded_n1_install"] = json!({"installed_sha256":n1.sha256,"manifest_sha256":manifest.digest,"closed_child_verified":true,"spawn_refused":true,
        "cli_status":cli_status(&fixture.installed, &fixture.state, 0, &host)?});

    // Exercise existing private replacement rollback branch under both
    // locks by removing the staged input before replace. No actual installer
    // sabotage; all files are fresh disposable fixtures.
    let _target_lock = UpdateLock::acquire(&fixture.installed).map_err(|e| anyhow!("{e}"))?;
    let missing = fixture.installed.with_file_name("missing-laboratory-stage");
    ensure!(!missing.exists(), "Unexpected missing-stage fixture");
    n1.verify_installed(&fixture.installed)?;
    let prior_backups = backup_set(&fixture)?;
    let missing_error =
        replace(&fixture.installed, &missing).expect_err("Missing-stage fixture did not refuse");
    ensure!(
        missing_error.starts_with(&format!("{} yerine konamadı:", fixture.installed.display()))
            && !missing_error.contains("geri konamadı"),
        "Missing-stage fixture did not reach successful replacement recovery"
    );
    n1.verify_installed(&fixture.installed)?;
    ensure!(
        backup_set(&fixture)? == prior_backups,
        "Missing-stage recovery altered the prior recovery set"
    );
    guard.check().map_err(|e| anyhow!("{e}"))?;
    drop(_target_lock);
    report["phases"]["failed_replace_recovered"] = json!({"installed_sha256":n1.sha256,"guard_still_held":true,"replacement_recovery_branch":true,"prior_backup_set_unchanged":true});

    let manifest_n = fetch_manifest(&source, &n.tag).map_err(|e| anyhow!("{e}"))?;
    ensure!(
        install_gated(
            &source,
            "ted",
            &n.tag,
            &manifest_n,
            &fixture.installed,
            &gate
        )
        .map_err(|e| anyhow!("{e}"))?
            == Outcome::Installed,
        "Guarded rollback to N failed"
    );
    n.verify_installed(&fixture.installed)?;
    guard.check().map_err(|e| anyhow!("{e}"))?;
    ensure!(
        host_witness(&client, &fixture.state, &n)? == host,
        "Idle host identity changed during guarded rollback"
    );
    report["phases"]["guarded_n_rollback_cli_status"] =
        cli_status(&fixture.installed, &fixture.state, 0, &host)?;
    drop(guard);
    let (new_session, existed) = client
        .spawn(child("after-guard", &fixture.cwd))
        .map_err(|e| anyhow!("{e}"))?;
    ensure!(
        !existed && new_session.alive,
        "Fixture could not spawn after guard release"
    );
    let mut after = Transcript::default();
    after.until(&client, "after-guard", "READY")?;
    after.echo(&client, "after-guard", "usable-after-rollback")?;
    client
        .close("after-guard", &new_session.launch)
        .map_err(|e| anyhow!("{e}"))?;
    wait_absent(new_session.pid)?;
    client.shutdown(false).map_err(|e| anyhow!("{e}"))?;
    wait_absent(host.pid)?;
    report["phases"]["guarded_rollback"] = json!({"installed_sha256":n.sha256,"manifest_sha256":manifest_n.digest,"new_child_after_release":true,
        "transcript":after.counts(&["READY","GOT:usable-after-rollback"])?});

    // Recovery artifacts belong only to this fixture. Every retained old
    // executable must be one exact tagged build; no unowned cleanup.
    let mut old = Vec::new();
    for entry in fs::read_dir(fixture.installed.parent().unwrap())? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        ensure!(
            !name.contains(".new-") && name != "laboratory-stage",
            "Unexpected staging leftover"
        );
        if name.contains(".old-") {
            let hash = digest_file(&entry.path())?;
            ensure!(
                hash == n.sha256 || hash == n1.sha256,
                "Unknown rollback artifact"
            );
            old.push(hash);
        }
    }
    ensure!(
        old.iter().any(|h| h == &n.sha256) && old.iter().any(|h| h == &n1.sha256),
        "Expected tagged recovery artifacts missing"
    );
    old.sort();
    report["phases"]["retained_recovery_hashes"] = json!(old);
    let final_status: HostStatus = status(&fixture.state);
    ensure!(
        final_status.state == "none" && final_status.live_known,
        "Fixture host not proven stopped"
    );
    Ok(())
}

fn wait_absent(pid: u32) -> AResult<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if probe(pid) == Probe::Absent {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err(anyhow!("Fixture process absence not verified"))
}

/// The externally selected log path is not trusted merely because it is
/// set. Create it exclusively inside the report's disposable parent before
/// any executable probe or host spawn, never reuse an existing directory.
fn prepare_report_paths(out: &Path, logs: &Path) -> AResult<()> {
    use std::io::ErrorKind;
    ensure!(out.is_absolute(), "Report path must be absolute");
    let parent = out.parent().context("Report parent missing")?;
    let parent_meta = fs::symlink_metadata(parent)?;
    ensure!(
        parent_meta.is_dir() && plain(&parent_meta),
        "Report parent is linked or invalid"
    );
    let parent = fs::canonicalize(parent)?;
    ensure!(
        fs::symlink_metadata(out).is_err_and(|e| e.kind() == ErrorKind::NotFound),
        "Refuse to overwrite a report or linked leaf"
    );
    ensure!(
        logs.is_absolute()
            && logs
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("terminal-fixture-logs-")),
        "Set an absolute new terminal-fixture-logs-* directory"
    );
    ensure!(
        fs::canonicalize(logs.parent().context("Log parent missing")?)? == parent,
        "Log directory must be a fresh child of the report parent"
    );
    fs::create_dir(logs).context("Refuse pre-existing fixture log directory")?;
    let metadata = fs::symlink_metadata(logs)?;
    ensure!(
        metadata.is_dir()
            && plain(&metadata)
            && fs::canonicalize(logs)?.parent() == Some(parent.as_path())
            && fs::read_dir(logs)?.next().is_none(),
        "Fixture log directory changed or escaped report parent"
    );
    Ok(())
}

#[test]
fn report_log_path_is_exclusive_and_confined() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let out = root.path().join("report.json");
    let existing = root.path().join("terminal-fixture-logs-existing");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("sentinel"), b"untouched").unwrap();
    assert!(prepare_report_paths(&out, &existing).is_err());
    assert_eq!(fs::read(existing.join("sentinel")).unwrap(), b"untouched");
    let outside = other.path().join("terminal-fixture-logs-outside");
    assert!(prepare_report_paths(&out, &outside).is_err());
    assert!(!outside.exists());
    let fresh = root.path().join("terminal-fixture-logs-fresh");
    prepare_report_paths(&out, &fresh).unwrap();
    assert!(fresh.is_dir());
    assert!(prepare_report_paths(&out, &fresh).is_err());
    assert!(!out.exists());
}

#[test]
#[ignore = "Explicit report-only two-tag binary fixture; never run against an installed user binary"]
fn native_terminal_two_version_report_only() {
    let out =
        PathBuf::from(required("TED_NATIVE_UPGRADE_OUT").expect("explicit report output required"));
    let logs = PathBuf::from(
        required("TED_TOOLS_LOG_DIR").expect("explicit new fixture log path required"),
    );
    prepare_report_paths(&out, &logs).expect("fresh disposable report/log directory");
    let mut report = json!({
        "contract":1,"platform":std::env::consts::OS,"arch":std::env::consts::ARCH,
        "scope":"synthetic local file fixture only","phases":{},
        "active_update_authorized":false,"product_guard_unchanged":true,
        "actual_user_install":false,"actual_gui_restart":false,"actual_vdi_policy_verified":false,
        "bundle_transaction_verified":false,"power_loss_recovery_verified":false,
    });
    let result = run_report(&mut report);
    report["result"] = json!(if result.is_ok() {
        "scoped_pass"
    } else {
        "failed"
    });
    if let Err(ref e) = result {
        report["error"] = json!(e.to_string());
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
        .expect("new report file");
    file.write_all(&serde_json::to_vec_pretty(&report).unwrap())
        .unwrap();
    file.sync_all().unwrap();
    result.expect("report-only lifecycle assertions");
}
