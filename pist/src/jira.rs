//! Profil adı bir Jira anahtarıysa (PROJ-123) üzerine gelince gösterilen task özeti.
//!
//! Veri `radar --json jira view` ile alınır; pist Jira'ya kendisi bağlanmaz. Sonuç
//! `~/.pist/jira-cache.json` dosyasında kısa süre saklanır, radar yoksa ya da hata verirse
//! eski kayıt gösterilir.

use crate::config::{self, err, write_atomic};
use serde_json::{json, Map, Value};
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const TTL_SECS: u64 = 600;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `RADAR_BIN`, sonra pist'in yanındaki radar, sonra PATH'teki `radar`.
fn radar() -> PathBuf {
    if let Some(path) = std::env::var_os("RADAR_BIN") {
        return PathBuf::from(path);
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
    {
        for name in [
            format!("radar{}", std::env::consts::EXE_SUFFIX),
            "radar-windows-x86_64.exe".to_string(),
        ] {
            let path = dir.join(name);
            if path.is_file() {
                return path;
            }
        }
    }
    PathBuf::from("radar")
}

/// Jira yanıtından tooltip için gereken alanlar.
fn summarize(key: &str, data: &Value) -> Value {
    let f = &data["fields"];
    let name = |v: &Value| v["name"].as_str().map(str::to_string);
    let subtasks: Vec<Value> = f["subtasks"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|s| {
                    json!({
                        "key": s["key"],
                        "summary": s["fields"]["summary"],
                        "status": name(&s["fields"]["status"]),
                        "type": name(&s["fields"]["issuetype"]),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "key": data["key"].as_str().unwrap_or(key),
        "summary": f["summary"],
        "type": name(&f["issuetype"]),
        "status": name(&f["status"]),
        "priority": name(&f["priority"]),
        "assignee": f["assignee"]["displayName"],
        "subtasks": subtasks,
    })
}

fn fetch(key: &str) -> io::Result<Value> {
    let mut command = Command::new(radar());
    command.args(["--json", "jira", "view", key, "--extra-fields", "issuetype"]);
    // Pencereden çalışırken radar için konsol penceresi açılıp kapanmasın.
    crate::runner::hide_window(&mut command);
    let out = command.output().map_err(|e| {
        err(format!(
            "radar çalıştırılamadı ({e}); RADAR_BIN ile yolunu verebilirsin"
        ))
    })?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(err(format!("radar: {}", msg.trim())));
    }
    let data: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| err(format!("radar çıktısı okunamadı: {e}")))?;
    Ok(summarize(key, &data))
}

fn cache_path() -> io::Result<PathBuf> {
    Ok(config::home()?.join("jira-cache.json"))
}

fn load_cache() -> Map<String, Value> {
    cache_path()
        .ok()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Task özetini döner: taze kayıt varsa onu, yoksa radar'dan alır; radar başarısızsa eski
/// kaydı `stale: true` ile döner.
pub fn issue(key: &str) -> io::Result<Value> {
    config::name(key).map_err(err)?;
    let mut cache = load_cache();
    let cached = cache.get(key).cloned();
    let age = |c: &Value| now().saturating_sub(c["at"].as_u64().unwrap_or(0));
    if let Some(c) = cached.as_ref().filter(|c| age(c) < TTL_SECS) {
        return Ok(c["issue"].clone());
    }
    match fetch(key) {
        Ok(issue) => {
            cache.insert(key.to_string(), json!({ "at": now(), "issue": issue }));
            if let Ok(path) = cache_path() {
                let _ = write_atomic(&path, serde_json::to_string(&cache)?.as_bytes());
            }
            Ok(issue)
        }
        Err(e) => match cached {
            Some(mut c) => {
                c["issue"]["stale"] = json!(true);
                Ok(c["issue"].clone())
            }
            None => Err(e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_issue() {
        let data = json!({
            "key": "PROJ-1",
            "fields": {
                "summary": "Başlık",
                "issuetype": {"name": "Story"},
                "status": {"name": "Open"},
                "assignee": {"displayName": "Ali"},
                "subtasks": [{"key": "PROJ-2", "fields": {
                    "summary": "Alt", "status": {"name": "Done"}, "issuetype": {"name": "Sub-task"}}}]
            }
        });
        let s = summarize("PROJ-1", &data);
        assert_eq!(s["type"], "Story");
        assert_eq!(s["assignee"], "Ali");
        assert_eq!(s["priority"], Value::Null);
        assert_eq!(s["subtasks"][0]["status"], "Done");
    }

    #[test]
    fn rejects_flag_like_key() {
        assert!(issue("--help").is_err());
    }
}
