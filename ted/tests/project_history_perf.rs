//! Report-only end-to-end committed Explorer diff benchmark via actual
//! persistent TED MCP processes. Every sample opens a fresh process, lists the
//! fixture worktree, then times a first (cold process-local request) and
//! second (different file, warm process) diff, then full history enumeration.
//! This is NOT disk cold or UI
//! frame time. A cache prototype can be included as a third measured build.
//! Optional TED_HISTORY_BASELINE_EXE points to a separately built exact
//! pre-change binary; it is interleaved on the *same* fixture/runner.
//! No speed threshold is asserted. Exact outputs and dirty-file isolation are.
//!
//! cargo test --release --test project_history_perf -- --ignored --nocapture
//! TED_HISTORY_PERF_OUT=report.json writes the report.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Instant,
};

fn git(path: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            cmd.env_remove(key);
        }
    }
    let out = cmd
        .arg("-C")
        .arg(path)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

struct Fixture {
    _tmp: tempfile::TempDir,
    cwd: PathBuf,
    cfg: PathBuf,
    live: PathBuf,
    tree: PathBuf,
    base: String,
    head: String,
    files: usize,
}

impl Fixture {
    fn new(files: usize) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().to_owned();
        let root = cwd.join("workspace");
        let repo = root.join("service");
        let tree = root.join(".worktrees/DEMO-12/service");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.name", "Fixture"]);
        git(&repo, &["config", "user.email", "fixture@example.invalid"]);
        git(&repo, &["config", "core.autocrlf", "false"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        let hooks = cwd.join("empty-hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        git(
            &repo,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://example.invalid/scm/PROJ/service.git",
            ],
        );
        for i in 0..files {
            std::fs::write(
                repo.join(format!("src/F{i:05}.java")),
                format!("class F{i} {{ int n = 0; }}\n"),
            )
            .unwrap();
        }
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "fixture base"]);
        git(&repo, &["tag", "fixture-live"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-qb",
                "feature/DEMO-12",
                tree.to_str().unwrap(),
            ],
        );
        for i in 0..files {
            std::fs::write(
                tree.join(format!("src/F{i:05}.java")),
                format!("class F{i} {{ int n = 1; }}\n"),
            )
            .unwrap();
        }
        git(&tree, &["add", "."]);
        git(&tree, &["commit", "-qm", "fixture head"]);
        let head = git(&tree, &["rev-parse", "HEAD"]);
        std::fs::write(tree.join("src/F00000.java"), "DIRTY_UNCOMMITTED_FIXTURE\n").unwrap();
        let live = cwd.join("live.toml");
        std::fs::write(
            &live,
            "version=1\n[services]\nservice='refs/tags/fixture-live'\n",
        )
        .unwrap();
        let radar = cwd.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
        assert!(
            Command::new("rustc")
                .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
                .arg(&radar)
                .status()
                .unwrap()
                .success()
        );
        let cfg = cwd.join("ted.toml");
        std::fs::write(&cfg, format!(
            "version=1\n[radar]\nexecutable={}\n[workflows]\ndirectory='workflows'\n[daemon]\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[deploy]\nenabled=false\n[pr_gate]\nenabled=false\n[agent]\nsession_root={}\n",
            serde_json::to_string(&radar.to_string_lossy()).unwrap(),
            serde_json::to_string(&root.to_string_lossy()).unwrap()
        )).unwrap();
        Self {
            _tmp: tmp,
            cwd,
            cfg,
            live,
            tree,
            base,
            head,
            files,
        }
    }
}

struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Mcp {
    fn launch(exe: &Path, f: &Fixture) -> Self {
        let mut child = Command::new(exe)
            .args(["mcp", "--config"])
            .arg(&f.cfg)
            .arg("--cwd")
            .arg(&f.cwd)
            .env("LIVE_VERSIONS_FILE", &f.live)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
        }
    }
    fn call(&mut self, id: u64, name: &str, args: Value) -> Value {
        let req = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
        writeln!(self.input, "{req}").unwrap();
        self.input.flush().unwrap();
        let mut line = String::new();
        assert!(
            self.output.read_line(&mut line).unwrap() > 0,
            "fixture MCP stopped"
        );
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        let result = &reply["result"];
        assert_eq!(result["isError"], false, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }
}
impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Sampling the primary MCP process, not its Git/Radar subprocesses. CPU is
/// cumulative process user+system time, RSS is current bytes at response
/// boundaries (not peak). No claims about full-system / VDI consumption.
#[derive(Clone, Copy)]
struct Resource {
    rss_bytes: u64,
    cpu_ms: f64,
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // Existing libc; no new dependency for Mach timebase conversion.
fn resource(child: &Child) -> Option<Resource> {
    // SAFETY: zeroed C structure with its exact size; proc_pidinfo only writes
    // to the supplied buffer for the child process.
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let got = unsafe {
        libc::proc_pidinfo(
            child.id() as libc::c_int,
            libc::PROC_PIDTASKINFO,
            0,
            (&mut info as *mut libc::proc_taskinfo).cast(),
            size,
        )
    };
    // PROC_PIDTASKINFO reports Mach absolute ticks, not nanoseconds on
    // Apple Silicon (xnu fills pti_total_* from recount_task_times).
    let mut timebase: libc::mach_timebase_info = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::mach_timebase_info(&mut timebase) } == 0;
    (got == size && ok && timebase.denom != 0).then_some(Resource {
        rss_bytes: info.pti_resident_size,
        cpu_ms: (info.pti_total_user + info.pti_total_system) as f64 * f64::from(timebase.numer)
            / f64::from(timebase.denom)
            / 1_000_000.0,
    })
}

#[cfg(windows)]
fn resource(child: &Child) -> Option<Resource> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    #[repr(C)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        rest: [usize; 6],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            counters: *mut Counters,
            cb: u32,
        ) -> i32;
    }
    // SAFETY: child handle remains owned by Child, all output structs are
    // correctly sized, neither query closes the handle.
    let mut c = Counters {
        cb: std::mem::size_of::<Counters>() as u32,
        page_faults: 0,
        peak_working_set: 0,
        working_set: 0,
        rest: [0; 6],
    };
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    let ok = unsafe {
        K32GetProcessMemoryInfo(child.as_raw_handle(), &mut c, c.cb) != 0
            && GetProcessTimes(
                child.as_raw_handle(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            ) != 0
    };
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    ok.then_some(Resource {
        rss_bytes: c.working_set as u64,
        cpu_ms: (ticks(kernel) + ticks(user)) as f64 / 10_000.0,
    })
}

#[cfg(not(any(target_os = "macos", windows)))]
fn resource(_child: &Child) -> Option<Resource> {
    None
}

#[derive(Default)]
struct Series {
    elapsed: Vec<f64>,
    cpu_ms: Vec<f64>,
    rss_delta_mib: Vec<f64>,
    rss_after_mib: Vec<f64>,
}
impl Series {
    fn add(&mut self, elapsed: f64, before: Option<Resource>, after: Option<Resource>) {
        self.elapsed.push(elapsed);
        if let (Some(b), Some(a)) = (before, after) {
            self.cpu_ms.push((a.cpu_ms - b.cpu_ms).max(0.0));
            self.rss_delta_mib
                .push((a.rss_bytes as f64 - b.rss_bytes as f64) / 1_048_576.0);
            self.rss_after_mib.push(a.rss_bytes as f64 / 1_048_576.0);
        }
    }
    fn stats(mut values: Vec<f64>) -> Value {
        if values.is_empty() {
            return Value::Null;
        }
        values.sort_by(f64::total_cmp);
        let p = |x: f64| {
            (values[(values.len() as f64 * x).ceil() as usize - 1] * 100.0).round() / 100.0
        };
        json!({"n":values.len(),"p50":p(0.5),"p95":p(0.95),"max":p(1.0)})
    }
    fn report(self) -> Value {
        json!({"latency_ms":Self::stats(self.elapsed),"mcp_cpu_ms":Self::stats(self.cpu_ms),"mcp_rss_delta_mib":Self::stats(self.rss_delta_mib),"mcp_rss_after_mib":Self::stats(self.rss_after_mib)})
    }
}

fn sample(
    exe: &Path,
    f: &Fixture,
    cold: &mut Series,
    warm: &mut Series,
    history: &mut Series,
) -> [Value; 3] {
    let mut mcp = Mcp::launch(exe, f);
    let list = mcp.call(1, "ted_project_list", json!({"key":"DEMO-12"}));
    let tree = list["trees"][0]["id"].as_str().unwrap();
    let mut result = Vec::new();
    for (i, series) in [cold, warm].into_iter().enumerate() {
        let path = format!("src/F{i:05}.java");
        let args = json!({"key":"DEMO-12","tree":tree,"baseline":"service","base_sha":f.base,"head_sha":f.head,"path":path});
        let before = resource(&mcp.child);
        let start = Instant::now();
        let value = mcp.call(i as u64 + 2, "ted_project_history_diff", args);
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        series.add(ms, before, resource(&mcp.child));
        let text = value["text"].as_str().unwrap();
        assert_eq!(value["path"], path);
        assert_eq!(value["kind"], "committed");
        assert!(text.contains("int n = 1;") && !text.contains("DIRTY_UNCOMMITTED_FIXTURE"));
        result.push(value);
    }
    let before = resource(&mcp.child);
    let start = Instant::now();
    let value = mcp.call(
        4,
        "ted_project_history",
        json!({"key":"DEMO-12","tree":tree,"baseline":"service"}),
    );
    history.add(
        start.elapsed().as_secs_f64() * 1000.0,
        before,
        resource(&mcp.child),
    );
    assert_eq!(value["base_sha"], f.base);
    assert_eq!(value["head_sha"], f.head);
    assert_eq!(value["changes"].as_array().unwrap().len(), f.files);
    assert_eq!(value["ancestor"], true);
    result.push(value);
    result.try_into().unwrap()
}

#[test]
#[ignore = "report-only actual MCP performance; builds 2K and 20K committed changes"]
fn live_diff_perf_report_only() {
    let mut variants = vec![("candidate", PathBuf::from(env!("CARGO_BIN_EXE_ted")))];
    if let Some(exe) = std::env::var_os("TED_HISTORY_BASELINE_EXE") {
        variants.push(("baseline", PathBuf::from(exe)));
    }
    if let Some(exe) = std::env::var_os("TED_HISTORY_PROTOTYPE_EXE") {
        variants.push(("prototype", PathBuf::from(exe)));
    }
    let trials = std::env::var("TED_HISTORY_PERF_TRIALS")
        .ok()
        .and_then(|x| x.parse::<usize>().ok())
        .unwrap_or(20)
        .clamp(3, 50);
    let mut reports = Vec::new();
    for files in [2_000, 20_000] {
        let f = Fixture::new(files);
        let mut measurements: Vec<_> = variants
            .iter()
            .map(|_| (Series::default(), Series::default(), Series::default()))
            .collect();
        for i in 0..trials {
            // Rotate order across variants on the same corpus. This avoids
            // systematically favoring any build; no OS cache is dropped.
            let mut exact = None;
            for j in 0..variants.len() {
                let k = (i + j) % variants.len();
                let (cold, warm, history) = &mut measurements[k];
                let result = sample(&variants[k].1, &f, cold, warm, history);
                if let Some(expected) = exact.as_ref() {
                    assert_eq!(expected, &result);
                } else {
                    exact = Some(result);
                }
            }
        }
        assert_eq!(
            std::fs::read_to_string(f.tree.join("src/F00000.java")).unwrap(),
            "DIRTY_UNCOMMITTED_FIXTURE\n"
        );
        let mut row = json!({"changed_files":files});
        for ((name, _), (cold, warm, history)) in variants.iter().zip(measurements) {
            row[*name] =
                json!({"cold":cold.report(),"warm":warm.report(),"history":history.report()});
        }
        reports.push(row);
    }
    let report = json!({"scope":"actual persistent MCP, exact immutable committed diffs; first and second process-local requests (not disk cold); resource sampling primary MCP process only, response boundary not peak; builds rotated on same fixture when supplied", "os":std::env::consts::OS,"arch":std::env::consts::ARCH,"trials_per_build":trials,"results":reports});
    println!(
        "LIVE_DIFF_PERF_REPORT {}",
        serde_json::to_string(&report).unwrap()
    );
    if let Some(out) = std::env::var_os("TED_HISTORY_PERF_OUT") {
        std::fs::write(out, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
}
