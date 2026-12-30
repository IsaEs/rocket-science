//! Bir TCP portunu dinleyen süreçleri bulur ve kapatır.

use std::collections::BTreeSet;
use std::process::{Command, Stdio};

/// Portu tutan sürecin alt süreci (yalnız bilgi için; hiçbir zaman kapatılmaz).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Child {
    pub pid: u32,
    pub name: String,
}

/// Portu tutan süreç. Kimliği pid + ad + başlangıç zamanıdır; pid yeniden kullanılsa bile başka bir
/// süreç onaylanmış süreç sayılmaz. `children` yalnız kullanıcıya gösterilir.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Owner {
    pub pid: u32,
    pub name: String,
    /// Süreç oluşturulma zamanı (Windows: FILETIME, Linux: açılıştan beri tik). 0 = okunamadı.
    pub started: u64,
    pub children: Vec<Child>,
}

impl Owner {
    /// Onaylanan süreçle aynı süreç mi? Başlangıç zamanı okunamadıysa asla aynı sayılmaz.
    pub fn same_process(&self, other: &Owner) -> bool {
        self.started != 0
            && self.pid == other.pid
            && self.name == other.name
            && self.started == other.started
    }
}

/// `port`'u dinleyen süreçler (pist'in kendisi hariç).
pub fn owners(port: u16) -> Vec<Owner> {
    let me = std::process::id();
    pids(port)
        .into_iter()
        .filter(|pid| *pid != me)
        .map(|pid| Owner {
            pid,
            name: name(pid),
            started: os::start_time(pid),
            children: os::children(pid),
        })
        .collect()
}

#[cfg(windows)]
fn pids(port: u16) -> Vec<u32> {
    let mut command = Command::new("netstat");
    command.args(["-ano", "-p", "TCP"]);
    hide(&mut command);
    let Ok(out) = command.stderr(Stdio::null()).output() else {
        return vec![];
    };
    parse_netstat(&String::from_utf8_lossy(&out.stdout), port)
}

#[cfg(not(windows))]
fn pids(port: u16) -> Vec<u32> {
    let Ok(out) = Command::new("lsof")
        .args(["-t", "-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
        .stderr(Stdio::null())
        .output()
    else {
        return vec![];
    };
    parse_pids(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(windows)]
fn hide(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn parse_pids(text: &str) -> Vec<u32> {
    let set: BTreeSet<u32> = text.lines().filter_map(|l| l.trim().parse().ok()).collect();
    set.into_iter().collect()
}

/// `netstat -ano` çıktısından `port`'u LISTENING dinleyen PID'ler.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_netstat(text: &str, port: u16) -> Vec<u32> {
    let suffix = format!(":{port}");
    let set: BTreeSet<u32> = text
        .lines()
        .filter_map(|line| {
            let cols: Vec<&str> = line.split_whitespace().collect();
            let local = cols.get(1)?;
            (cols.first() == Some(&"TCP")
                && local.ends_with(&suffix)
                && cols
                    .get(3)
                    .is_some_and(|s| s.eq_ignore_ascii_case("LISTENING")))
            .then(|| cols.get(4)?.parse().ok())
            .flatten()
        })
        .collect();
    set.into_iter().collect()
}

fn name(pid: u32) -> String {
    #[cfg(windows)]
    let mut command = {
        let mut c = Command::new("tasklist");
        c.args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]);
        hide(&mut c);
        c
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut c = Command::new("ps");
        c.args(["-o", "comm=", "-p", &pid.to_string()]);
        c
    };
    let Ok(out) = command.stderr(Stdio::null()).output() else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next().unwrap_or("").trim();
    first
        .trim_start_matches('"')
        .split('"')
        .next()
        .unwrap_or("")
        .to_string()
}

/// Portu dinleyen süreçleri zorla kapatır; portun boşalmasını bekler.
/// Kapatılan süreçleri döndürür.
pub fn free(port: u16) -> Vec<Owner> {
    let found = owners(port);
    for owner in &found {
        kill(owner.pid);
    }
    for _ in 0..50 {
        if owners(port).is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    found
}

/// Yalnız kullanıcının onayladığı süreçleri kapatır. Kapatmadan hemen önce portu tutanlar yeniden
/// okunur; hepsi (pid, ad, başlangıç zamanı) onaylananlarla aynı değilse hiçbir şey kapatılmaz.
/// Alt süreçlere dokunulmaz. Sonunda port gerçekten boşalmadıysa hata döner.
pub fn free_exact(port: u16, expected: &[Owner]) -> Result<Vec<Owner>, String> {
    if expected.is_empty() {
        return Err("Onaylanan süreç listesi boş; hiçbir şey kapatılmadı.".to_string());
    }
    let now = owners(port);
    let same = now.len() == expected.len()
        && now
            .iter()
            .all(|n| expected.iter().any(|e| n.same_process(e)));
    if !same {
        return Err(format!(
            "{port} portunu tutan süreçler değişti; yeniden kontrol edip onaylayın."
        ));
    }
    // Her süreç kendi tutamacıyla (Windows) ya da başlangıç zamanı yeniden okunarak kapatılır.
    let mut errors = Vec::new();
    for owner in &now {
        if let Err(e) = os::terminate(owner) {
            errors.push(format!("{} ({}): {e}", owner.name, owner.pid));
        }
    }
    if !errors.is_empty() {
        return Err(format!(
            "Süreç kapatılamadı: {}. Servis başlatılmadı.",
            errors.join("; ")
        ));
    }
    for _ in 0..50 {
        if owners(port).is_empty() && !crate::runner::port_open(port) {
            return Ok(now);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err(format!(
        "{port} portu kapatmadan sonra hâlâ dolu; servis başlatılmadı."
    ))
}

#[cfg(windows)]
mod os {
    use super::{Child, Owner};
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        lo: u32,
        hi: u32,
    }
    #[repr(C)]
    struct ProcessEntry {
        size: u32,
        usage: u32,
        pid: u32,
        heap: usize,
        module: u32,
        threads: u32,
        parent: u32,
        priority: i32,
        flags: u32,
        exe: [u16; 260],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn CloseHandle(h: *mut c_void) -> i32;
        fn GetProcessTimes(
            h: *mut c_void,
            created: *mut FileTime,
            exited: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn TerminateProcess(h: *mut c_void, code: u32) -> i32;
        fn WaitForSingleObject(h: *mut c_void, ms: u32) -> u32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
        fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
        fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
    }
    const TERMINATE: u32 = 0x0001;
    const QUERY_LIMITED: u32 = 0x1000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const SNAP_PROCESS: u32 = 0x2;

    fn created(h: *mut c_void) -> u64 {
        let mut c = FileTime::default();
        let (mut e, mut k, mut u) = (
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
        );
        // SAFETY: geçerli bir süreç tutamacı ve yığında duran dört FILETIME.
        let ok = unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) };
        if ok == 0 {
            0
        } else {
            (u64::from(c.hi) << 32) | u64::from(c.lo)
        }
    }

    pub fn start_time(pid: u32) -> u64 {
        // SAFETY: tutamaç hemen kapatılır.
        let h = unsafe { OpenProcess(QUERY_LIMITED, 0, pid) };
        if h.is_null() {
            return 0;
        }
        let t = created(h);
        unsafe { CloseHandle(h) };
        t
    }

    pub fn children(pid: u32) -> Vec<Child> {
        let mut out = Vec::new();
        // SAFETY: anlık görüntü tutamacı sonunda kapatılır; ProcessEntry boyutu bildirilir.
        unsafe {
            let snap = CreateToolhelp32Snapshot(SNAP_PROCESS, 0);
            if snap.is_null() || snap as isize == -1 {
                return out;
            }
            let mut entry: ProcessEntry = std::mem::zeroed();
            entry.size = std::mem::size_of::<ProcessEntry>() as u32;
            let mut more = Process32FirstW(snap, &mut entry) != 0;
            while more {
                if entry.parent == pid && entry.pid != pid {
                    let len = entry.exe.iter().position(|c| *c == 0).unwrap_or(260);
                    out.push(Child {
                        pid: entry.pid,
                        name: String::from_utf16_lossy(&entry.exe[..len]),
                    });
                }
                more = Process32NextW(snap, &mut entry) != 0;
            }
            CloseHandle(snap);
        }
        out
    }

    /// Tutamaç açıldıktan sonra başlangıç zamanı yeniden doğrulanır; pid başka sürece geçtiyse
    /// dokunulmaz. Sonlandırma doğrudan o tutamaçla yapılır.
    pub fn terminate(owner: &Owner) -> Result<(), String> {
        // SAFETY: tutamaç her yolda kapatılır.
        unsafe {
            let h = OpenProcess(TERMINATE | QUERY_LIMITED | SYNCHRONIZE, 0, owner.pid);
            if h.is_null() {
                return Err("süreç açılamadı (yetki yok ya da zaten kapandı)".into());
            }
            if created(h) != owner.started {
                CloseHandle(h);
                return Err("pid başka bir sürece geçmiş; dokunulmadı".into());
            }
            let ok = TerminateProcess(h, 1);
            if ok != 0 {
                WaitForSingleObject(h, 5000);
            }
            CloseHandle(h);
            if ok == 0 {
                Err("TerminateProcess başarısız".into())
            } else {
                Ok(())
            }
        }
    }
}

#[cfg(not(windows))]
mod os {
    use super::{Child, Owner};
    use std::process::{Command, Stdio};

    pub fn start_time(pid: u32) -> u64 {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return 0;
        };
        // 2. alan "(ad)" olabilir ve boşluk içerebilir: son ')' sonrasından say; 22. alan = başlangıç.
        let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r) else {
            return 0;
        };
        rest.split_whitespace()
            .nth(19)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    pub fn children(pid: u32) -> Vec<Child> {
        let Ok(out) = Command::new("ps")
            .args(["-A", "-o", "pid=,ppid=,comm="])
            .stderr(Stdio::null())
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                let (p, pp) = (
                    it.next()?.parse::<u32>().ok()?,
                    it.next()?.parse::<u32>().ok()?,
                );
                (pp == pid && p != pid).then(|| Child {
                    pid: p,
                    name: it.collect::<Vec<_>>().join(" "),
                })
            })
            .collect()
    }

    pub fn terminate(owner: &Owner) -> Result<(), String> {
        if start_time(owner.pid) != owner.started {
            return Err("pid başka bir sürece geçmiş; dokunulmadı".into());
        }
        Command::new("kill")
            .args(["-KILL", &owner.pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| e.to_string())
            .and_then(|s| {
                s.success()
                    .then_some(())
                    .ok_or_else(|| "kill başarısız".into())
            })
    }
}

fn kill(pid: u32) {
    #[cfg(windows)]
    let mut command = {
        let mut c = Command::new("taskkill");
        c.args(["/T", "/F", "/PID", &pid.to_string()]);
        hide(&mut c);
        c
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut c = Command::new("kill");
        c.args(["-KILL", &pid.to_string()]);
        c
    };
    let _ = command.stdout(Stdio::null()).stderr(Stdio::null()).status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netstat_picks_only_listening_on_port() {
        let text = "  TCP    0.0.0.0:8080     0.0.0.0:0      LISTENING       4242\n\
                    \x20 TCP    [::]:8080        [::]:0         LISTENING       4242\n\
                    \x20 TCP    127.0.0.1:18080  0.0.0.0:0      LISTENING       1\n\
                    \x20 TCP    10.0.0.1:50000   10.0.0.2:8080  ESTABLISHED     7\n";
        assert_eq!(parse_netstat(text, 8080), vec![4242]);
    }

    #[test]
    fn free_exact_refuses_empty_or_changed_approval() {
        assert!(free_exact(1, &[]).is_err());
        let stale = [Owner {
            pid: u32::MAX,
            name: "gone".into(),
            started: 1,
            children: vec![],
        }];
        assert!(free_exact(1, &stale).is_err());
    }

    /// Geçici, yalnız bu testin açtığı dinleyici süreç (bir de alt süreci var).
    struct Throwaway {
        child: std::process::Child,
        port: u16,
        kids: Vec<u32>,
    }
    impl Throwaway {
        fn start() -> Throwaway {
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            Self::start_on(port)
        }

        fn start_on(port: u16) -> Throwaway {
            #[cfg(unix)]
            let child = Command::new("python3")
                .args(["-c", "import socket,subprocess,sys,time;subprocess.Popen(['sleep','60']);s=socket.socket();s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1);s.bind(('127.0.0.1',int(sys.argv[1])));s.listen();time.sleep(60)", &port.to_string()])
                .spawn()
                .unwrap();
            #[cfg(windows)]
            let child = Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-Command",
                    &format!("Start-Process -WindowStyle Hidden ping -ArgumentList '-n','60','127.0.0.1'; $l=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,{port}); $l.Start(); Start-Sleep 60"),
                ])
                .spawn()
                .unwrap();
            let mut t = Throwaway {
                child,
                port,
                kids: Vec::new(),
            };
            for _ in 0..150 {
                if let Some(o) = owners(port).iter().find(|o| !o.children.is_empty()) {
                    t.kids = o.children.iter().map(|c| c.pid).collect();
                    return t;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            panic!("throwaway listener did not come up");
        }
    }
    impl Drop for Throwaway {
        fn drop(&mut self) {
            for pid in &self.kids {
                kill_by_pid(*pid);
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    fn kill_by_pid(pid: u32) {
        #[cfg(windows)]
        let mut c = {
            let mut c = Command::new("taskkill");
            c.args(["/F", "/PID", &pid.to_string()]);
            c
        };
        #[cfg(not(windows))]
        let mut c = {
            let mut c = Command::new("kill");
            c.args(["-KILL", &pid.to_string()]);
            c
        };
        let _ = c.stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    fn alive(pid: u32) -> bool {
        os::start_time(pid) != 0
    }

    #[test]
    fn frees_only_the_approved_process_and_leaves_children() {
        let t = Throwaway::start();
        let approved = owners(t.port);
        assert_eq!(approved.len(), 1);
        assert_ne!(approved[0].started, 0, "start time must be readable");
        let child = approved[0].children[0].pid;
        let done = free_exact(t.port, &approved).expect("freed");
        assert_eq!(done.len(), 1);
        assert!(owners(t.port).is_empty());
        assert!(!crate::runner::port_open(t.port));
        assert!(alive(child), "child process must be left alone");
    }

    #[test]
    fn a_different_start_time_or_name_is_never_killed() {
        let t = Throwaway::start();
        let mut wrong_time = owners(t.port);
        wrong_time[0].started += 1;
        assert!(free_exact(t.port, &wrong_time).is_err());
        let mut wrong_name = owners(t.port);
        wrong_name[0].name = "another.exe".into();
        assert!(free_exact(t.port, &wrong_name).is_err());
        let mut unknown = owners(t.port);
        unknown[0].started = 0;
        assert!(free_exact(t.port, &unknown).is_err());
        assert_eq!(owners(t.port).len(), 1, "listener must still be running");
    }

    #[test]
    fn a_process_that_changed_after_approval_is_refused() {
        let t = Throwaway::start();
        let approved = owners(t.port);
        // Onaydan sonra süreç gitti, yerine başkası geldi: onay artık geçerli değil.
        free_exact(t.port, &approved).unwrap();
        let second = Throwaway::start_on(t.port);
        assert!(free_exact(t.port, &approved).is_err());
        assert_eq!(owners(t.port).len(), 1);
        drop(second);
    }
}
