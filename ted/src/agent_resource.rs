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
            .map(|ns| ns / 1_000_000),
        Some(info.pti_resident_size),
    )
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
