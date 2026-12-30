//! Shared error log.
//!
//! radar, ted and pist each carry an identical copy of this module so that a failure in any of
//! them lands in the same place and format, and one folder can be handed to whoever debugs it:
//!
//! * folder: `~/.ted-tools/logs/` (override: `TED_TOOLS_LOG_DIR`)
//! * file: `<tool>-YYYY-MM-DD.jsonl` (UTC day), one JSON object per line
//! * line: `{"time","tool","version","kind","command","error":[outermost..root cause]}`
//! * secrets (tokens, passwords, Authorization/Cookie values, URL credentials) are masked
//!   before anything is written
//! * files older than seven days are deleted on the next write
//!
//! Logging is best effort: it never fails the command it is reporting on.

#![allow(dead_code)]

use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const TOOL: &str = env!("CARGO_PKG_NAME");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Log files older than this many days are removed.
pub const RETENTION_DAYS: i64 = 7;
const KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "authorization",
    "cookie",
    "credential",
    "private_key",
    "private-key",
];

/// The shared log folder, or `None` when there is no home directory.
pub fn log_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("TED_TOOLS_LOG_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|v| !v.is_empty())?;
    Some(PathBuf::from(home).join(".ted-tools").join("logs"))
}

/// Messages of an error and its sources, outermost first.
pub fn chain_of(err: &(dyn std::error::Error + 'static)) -> Vec<String> {
    let mut chain = vec![err.to_string()];
    let mut source = err.source();
    while let Some(e) = source {
        chain.push(e.to_string());
        source = e.source();
    }
    chain
}

/// Records a failed command (best effort).
pub fn record_error(chain: &[String]) {
    record("error", chain);
}

/// Logs panics (in addition to the normal panic message). Call once at start-up.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = match info.payload().downcast_ref::<&str>() {
            Some(s) => (*s).to_string(),
            None => info
                .payload()
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_else(|| "panic".into()),
        };
        let mut chain = vec![message];
        if let Some(loc) = info.location() {
            chain.push(format!("at {}:{}", loc.file(), loc.line()));
        }
        record("panic", &chain);
        previous(info);
    }));
}

fn record(kind: &str, chain: &[String]) {
    let Some(dir) = log_dir() else { return };
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    // Text chat consumes explicit stdin and may have a user-supplied model
    // selection. Do not persist argv or even future diagnostics for this
    // disclosure operation; only the fact of failure is useful to the log.
    if args.first().is_some_and(|a| a == "agent")
        && args
            .get(1)
            .is_some_and(|a| matches!(a.as_str(), "chat" | "prompt"))
    {
        let _ = write_entry(
            &dir,
            now_secs(),
            kind,
            if args.get(1).is_some_and(|a| a == "prompt") {
                "agent prompt [arguments omitted]"
            } else {
                "agent chat [arguments omitted]"
            },
            &[if args.get(1).is_some_and(|a| a == "prompt") {
                "Prompt operation failed; diagnostic omitted".to_owned()
            } else {
                "Text chat failed; diagnostic omitted".to_owned()
            }],
        );
        return;
    }
    let _ = write_entry(&dir, now_secs(), kind, &args.join(" "), chain);
}

/// Appends one entry to the day's file and prunes old files.
pub fn write_entry(
    dir: &Path,
    now: i64,
    kind: &str,
    command: &str,
    chain: &[String],
) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let entry = json!({
        "time": timestamp(now),
        "tool": TOOL,
        "version": VERSION,
        "kind": kind,
        "command": mask(command),
        "error": chain.iter().map(|m| mask(m)).collect::<Vec<_>>(),
    });
    let path = dir.join(format!("{TOOL}-{}.jsonl", &timestamp(now)[..10]));
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    writeln!(options.open(path)?, "{entry}")?;
    prune(dir, now);
    Ok(())
}

/// Deletes `*-YYYY-MM-DD.jsonl` files older than [`RETENTION_DAYS`].
pub fn prune(dir: &Path, now: i64) {
    let today = now.div_euclid(86_400);
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if file_day(&name).is_some_and(|day| today - day > RETENTION_DAYS) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Day number (days since 1970-01-01) encoded in a log file name.
pub fn file_day(name: &str) -> Option<i64> {
    let stem = name.strip_suffix(".jsonl")?;
    let date = stem.get(stem.len().checked_sub(10)?..)?;
    let mut parts = date.split('-');
    let y = parts.next()?.parse::<i64>().ok()?;
    let m = parts.next()?.parse::<i64>().ok()?;
    let d = parts.next()?.parse::<i64>().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `2026-12-18T07:06:46Z`
pub fn timestamp(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        t / 3600,
        t % 3600 / 60,
        t % 60
    )
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Replaces secret values with `***`: `Bearer`/`Basic` credentials, `user:pass@` in URLs and
/// the value after a secret-looking key (`password=x`, `"token": "x"`, `--token x`,
/// `Authorization: Bearer x`).
pub fn mask(text: &str) -> String {
    mask_schemes(&mask_keys(&mask_url_credentials(text)))
}

fn is_delim(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '&' | ',' | ';' | '}' | ')')
}

fn mask_url_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || c == '/')
            .unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(at) => {
                out.push_str("***@");
                rest = &tail[at + 1..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

fn mask_schemes(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let next = ["bearer ", "basic "]
            .iter()
            .filter_map(|s| lower[at..].find(s).map(|i| (at + i, s.len())))
            .min();
        let Some((start, len)) = next else { break };
        let boundary = start == 0
            || !text[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let value = start + len;
        let end = text[value..]
            .find(is_delim)
            .map_or(text.len(), |i| value + i);
        out.push_str(&text[at..value]);
        if boundary && end > value {
            out.push_str("***");
            at = end;
        } else {
            at = value;
        }
    }
    out.push_str(&text[at..]);
    out
}

fn mask_keys(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let hit = KEYWORDS
            .iter()
            .filter_map(|k| lower[at..].find(k).map(|i| (at + i, k.len())))
            .min();
        let Some((start, len)) = hit else { break };
        let mut i = start + len;
        // Rest of the key word (e.g. `tokens`, `password_hash`), closing quote.
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
            i += 1;
        }
        let key_end = i;
        let flag = start > 0 && bytes[start - 1] == b'-';
        while i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        let separator = i < bytes.len() && matches!(bytes[i], b'=' | b':');
        if separator {
            i += 1;
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
        } else if !flag || i == key_end {
            out.push_str(&text[at..key_end]);
            at = key_end;
            continue;
        }
        if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
            i += 1;
        }
        out.push_str(&text[at..i]);
        for scheme in ["bearer ", "basic "] {
            if lower[i..].starts_with(scheme) {
                i += scheme.len();
            }
        }
        let end = text[i..].find(is_delim).map_or(text.len(), |n| i + n);
        if end > i && &text[i..end] != "***" {
            out.push_str("***");
        } else {
            out.push_str(&text[i..end]);
        }
        at = end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_secrets() {
        assert_eq!(mask("Authorization: Bearer abc.def"), "Authorization: ***");
        assert_eq!(
            mask("curl -H 'Authorization: Basic dXNlcjpwdw=='"),
            "curl -H 'Authorization: ***'"
        );
        assert_eq!(mask("https://bob:hunter2@host/x"), "https://***@host/x");
        assert_eq!(mask("jira --token abc123 issue"), "jira --token *** issue");
        assert_eq!(mask("password=hunter2&user=bob"), "password=***&user=bob");
        assert_eq!(
            mask(r#"{"api_key": "k-1", "ok": 1}"#),
            r#"{"api_key": "***", "ok": 1}"#
        );
        assert_eq!(mask("pist run PROJ-1 shop"), "pist run PROJ-1 shop");
        assert_eq!(mask("the token was rejected"), "the token was rejected");
    }

    #[test]
    fn dates_round_trip() {
        assert_eq!(timestamp(1_797_577_606), "2026-12-18T07:06:46Z");
        assert_eq!(
            file_day("radar-2026-12-18.jsonl"),
            Some(1_797_577_606 / 86_400)
        );
        assert_eq!(file_day("notes.txt"), None);
    }

    #[test]
    fn writes_and_prunes() {
        let dir = std::env::temp_dir().join(format!("errlog-test-{}-{TOOL}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let now = 1_797_577_606;
        fs::write(dir.join("other-2026-12-01.jsonl"), "x").unwrap();
        fs::write(dir.join("other-2026-12-15.jsonl"), "x").unwrap();
        write_entry(
            &dir,
            now,
            "error",
            "cmd --password hunter2",
            &["boom".into(), "root".into()],
        )
        .unwrap();
        let text = fs::read_to_string(dir.join(format!("{TOOL}-2026-12-18.jsonl"))).unwrap();
        assert!(!text.contains("hunter2"));
        let v: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(v["error"][1], "root");
        assert_eq!(v["kind"], "error");
        assert!(!dir.join("other-2026-12-01.jsonl").exists());
        assert!(dir.join("other-2026-12-15.jsonl").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
