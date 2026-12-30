//! Bir TCP portunu dinleyen süreçleri bulur ve kapatır.

use std::collections::BTreeSet;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Owner {
    pub pid: u32,
    pub name: String,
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

/// Yalnız kullanıcının onayladığı süreçleri kapatır: şu an portu tutanlar (pid ve ad) onaylanan
/// listeyle aynı değilse hiçbir şey kapatılmaz.
pub fn free_exact(port: u16, expected: &[Owner]) -> Result<Vec<Owner>, String> {
    if expected.is_empty() {
        return Err("Onaylanan süreç listesi boş; hiçbir şey kapatılmadı.".to_string());
    }
    let now = owners(port);
    let same = now.len() == expected.len() && expected.iter().all(|e| now.contains(e));
    if !same {
        return Err(format!(
            "{port} portunu tutan süreçler değişti; yeniden kontrol edip onaylayın."
        ));
    }
    // Alt süreçlere dokunulmaz (/T yok): yalnız onaylanan PID'ler kapatılır.
    for owner in &now {
        kill_only(owner.pid);
    }
    for _ in 0..50 {
        if owners(port).is_empty() {
            return Ok(now);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err(format!(
        "{port} portu kapatmadan sonra hâlâ dolu; servis başlatılmadı."
    ))
}

fn kill_only(pid: u32) {
    #[cfg(windows)]
    let mut command = {
        let mut c = Command::new("taskkill");
        c.args(["/F", "/PID", &pid.to_string()]);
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
        }];
        assert!(free_exact(1, &stale).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn finds_and_frees_foreign_listener() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut child = Command::new("python3")
            .args(["-c", "import socket,time;s=socket.socket();s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1);s.bind(('127.0.0.1',int(__import__('sys').argv[1])));s.listen();time.sleep(30)", &port.to_string()])
            .spawn()
            .unwrap();
        let pid = child.id();
        for _ in 0..50 {
            if !owners(port).is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(
            owners(port).iter().map(|o| o.pid).collect::<Vec<_>>(),
            vec![pid]
        );
        free(port);
        child.wait().unwrap();
        assert!(owners(port).is_empty());
    }
}
