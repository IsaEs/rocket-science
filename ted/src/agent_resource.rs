//! Read-only resource samples of a single, already-verified TED process instance.
//! No process enumeration, command line, memory contents, children, or provider calls.
use crate::agent_live::{Probe, probe};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Sample {
    pub status: &'static str,
    pub observed_at: Option<String>,
    pub cpu_time_ms: Option<u64>,
    pub resident_bytes: Option<u64>,
}

impl Sample {
    pub(crate) fn unavailable(status: &'static str) -> Self {
        Self {
            status,
            observed_at: None,
            cpu_time_ms: None,
            resident_bytes: None,
        }
    }
}

pub(crate) fn sample(pid: u32, token: u64) -> Sample {
    if probe(pid) != Probe::Present(token) {
        return Sample::unavailable("identity_changed_or_unavailable");
    }
    let (cpu_time_ms, resident_bytes) = counters(pid, token);
    if probe(pid) != Probe::Present(token) {
        return Sample::unavailable("identity_changed_or_unavailable");
    }
    if cpu_time_ms.is_none() && resident_bytes.is_none() {
        return Sample::unavailable("counters_unavailable");
    }
    Sample {
        status: if cpu_time_ms.is_some() && resident_bytes.is_some() {
            "sampled"
        } else {
            "partial"
        },
        observed_at: Some(chrono::Utc::now().to_rfc3339()),
        cpu_time_ms,
        resident_bytes,
    }
}

#[cfg(target_os = "macos")]
fn counters(pid: u32, _token: u64) -> (Option<u64>, Option<u64>) {
    let Ok(pid) = libc::c_int::try_from(pid) else {
        return (None, None);
    };
    // SAFETY: kernel fills a zeroed, fixed-size taskinfo buffer; no process
    // memory or handle granting write access is requested.
    let (written, info) = unsafe {
        let mut info: libc::proc_taskinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        let actual = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            (&mut info as *mut libc::proc_taskinfo).cast(),
            size,
        );
        (actual, info)
    };
    if written as usize != std::mem::size_of::<libc::proc_taskinfo>() {
        return (None, None);
    }
    (
        info.pti_total_user
            .checked_add(info.pti_total_system)
            .and_then(mach_ticks_to_ms),
        Some(info.pti_resident_size),
    )
}

/// XNU fill_taskprocinfo returns Mach absolute-time ticks, not nanoseconds.
/// The timebase is platform-specific (125/3 on the tested ARM64 Mac, often
/// 1/1 on Intel). Query it rather than assuming either.
#[cfg(target_os = "macos")]
// libc deprecates its Rust Mach bindings in favor of a separate crate,
// not the stable macOS API itself. Keep the already-present binding local
// to this function rather than adding a dependency for one FFI call.
#[allow(deprecated)]
fn mach_ticks_to_ms(ticks: u64) -> Option<u64> {
    let mut scale: libc::mach_timebase_info_data_t = unsafe { std::mem::zeroed() };
    // SAFETY: a pointer to a valid, zeroed, fixed-size timebase struct; the
    // kernel query returns success (0) or an error, no process access.
    if unsafe { libc::mach_timebase_info(&mut scale) } != 0 || scale.numer == 0 || scale.denom == 0
    {
        return None;
    }
    // u128 preserves the exact ratio without pre-division truncation or u64
    // overflow. Overflow of the final public counter fails closed.
    u64::try_from(u128::from(ticks) * u128::from(scale.numer) / u128::from(scale.denom) / 1_000_000)
        .ok()
}

#[cfg(windows)]
fn counters(pid: u32, token: u64) -> (Option<u64>, Option<u64>) {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, WAIT_TIMEOUT},
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{
                GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SYNCHRONIZE, WaitForSingleObject,
            },
        },
    };
    let ticks = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
    // SAFETY: limited query + synchronize only; do not request PROCESS_VM_READ.
    // Counters come from the same verified handle, not a second PID lookup.
    unsafe {
        let h = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        );
        if h.is_null() {
            return (None, None);
        }
        let (mut created, mut exited, mut kernel, mut user): (
            FILETIME,
            FILETIME,
            FILETIME,
            FILETIME,
        ) = std::mem::zeroed();
        let verified = GetProcessTimes(h, &mut created, &mut exited, &mut kernel, &mut user) != 0
            && ticks(created) == token
            && WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
        let value = if verified {
            let mut memory: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            memory.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let resident = (K32GetProcessMemoryInfo(
                h,
                &mut memory,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ) != 0)
                .then_some(memory.WorkingSetSize as u64);
            let cpu = ticks(kernel).checked_add(ticks(user)).map(|t| t / 10_000);
            if WaitForSingleObject(h, 0) == WAIT_TIMEOUT {
                (cpu, resident)
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        CloseHandle(h);
        value
    }
}

#[cfg(target_os = "linux")]
fn counters(pid: u32, _token: u64) -> (Option<u64>, Option<u64>) {
    use std::io::Read;
    // Bounded reads of only this PID's kernel counters; never /proc/pid/mem.
    let file = |name| -> Option<String> {
        let mut data = String::new();
        std::fs::File::open(format!("/proc/{pid}/{name}"))
            .ok()?
            .take(64 * 1024 + 1)
            .read_to_string(&mut data)
            .ok()?;
        (data.len() <= 64 * 1024).then_some(data)
    };
    let cpu = file("stat").and_then(|raw| {
        let fields: Vec<_> = raw.rsplit_once(')')?.1.split_whitespace().collect();
        let ticks = fields
            .get(11)?
            .parse::<u64>()
            .ok()?
            .checked_add(fields.get(12)?.parse().ok()?)?;
        // SAFETY: sysconf is a read-only OS query for clock frequency.
        let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
        ticks.checked_mul(1000)?.checked_div(hz)
    });
    let resident = file("status").and_then(|raw| {
        let rss = raw.lines().find_map(|line| line.strip_prefix("VmRSS:"))?;
        let mut words = rss.split_whitespace();
        let kb = words.next()?.parse::<u64>().ok()?;
        (words.next()? == "kB" && words.next().is_none())
            .then(|| kb.checked_mul(1024))
            .flatten()
    });
    (cpu, resident)
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn counters(_pid: u32, _token: u64) -> (Option<u64>, Option<u64>) {
    (None, None)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };

    fn own_cpu_ms() -> u64 {
        // SAFETY: getrusage writes only the supplied valid rusage struct.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) }, 0);
        let ms = |time: libc::timeval| {
            u64::try_from(time.tv_sec).unwrap() * 1000 + u64::try_from(time.tv_usec).unwrap() / 1000
        };
        ms(usage.ru_utime) + ms(usage.ru_stime)
    }

    struct TestChild(Child);
    impl Drop for TestChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn macos_cpu_time_matches_child_getrusage() {
        const TEST_CHILD: &str = "TED_TEST_CPU_RESOURCE_CHILD";
        const MARKER: &str = "TED_CPU_REF_MS:";
        if std::env::var_os(TEST_CHILD).is_some() {
            let baseline = own_cpu_ms();
            let wall = Instant::now();
            let mut value = 1u64;
            loop {
                for n in 0..10_000 {
                    value = std::hint::black_box(value.wrapping_mul(3).wrapping_add(n));
                }
                let reference = own_cpu_ms();
                if reference - baseline >= 350 {
                    println!("{MARKER}{reference}");
                    std::io::stdout().flush().unwrap();
                    // No more busy work while the parent queries the live PID.
                    let _ = std::io::stdin().read_exact(&mut [0u8; 1]);
                    return;
                }
                assert!(
                    wall.elapsed() < Duration::from_secs(20),
                    "synthetic CPU workload timed out"
                );
            }
        }
        let mut child = TestChild(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "agent_resource::tests::macos_cpu_time_matches_child_getrusage",
                    "--nocapture",
                ])
                .env(TEST_CHILD, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stdout = child.0.stdout.take().unwrap();
        let reference_ms = BufReader::new(stdout)
            .lines()
            .find_map(|line| {
                let line = line.ok()?;
                line.split_once(MARKER)?.1.trim().parse::<u64>().ok()
            })
            .expect("child did not report own getrusage CPU time");
        assert!(reference_ms >= 350);
        let pid = child.0.id();
        let Probe::Present(token) = probe(pid) else {
            panic!("synthetic child not verified")
        };
        let sampled = sample(pid, token);
        let observed_ms = sampled.cpu_time_ms.expect("CPU counter missing");
        println!("child getrusage={reference_ms} ms, TED sample={observed_ms} ms");
        // CPU accounting and the two independent reads are not simultaneous.
        // 15% (minimum 50ms) tolerates scheduling/measurement differences,
        // but would catch a ~41.7x ARM64 raw-tick/nanosecond unit error.
        let tolerance = (reference_ms * 15 / 100).max(50);
        assert!(
            observed_ms.abs_diff(reference_ms) <= tolerance,
            "CPU counter magnitude differs: getrusage={reference_ms}ms, TED={observed_ms}ms, tolerance={tolerance}ms"
        );
        assert!(sampled.resident_bytes.is_some_and(|bytes| bytes > 0));
    }
}
