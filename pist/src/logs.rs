//! Ham log satırlarını olaylara böler, hataları gruplar ve sırları maskeler.

use regex::Regex;
use serde::Serialize;
use std::collections::{hash_map::DefaultHasher, HashMap};
use std::hash::{Hash, Hasher};
use std::io::{self, BufRead};
use std::sync::LazyLock;

macro_rules! re {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
    };
}

re!(ANSI, r"\x1b\[[0-9;]*m");
re!(TIMESTAMP, r"^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}[^\s]*");
re!(LEVEL, r"\b(TRACE|DEBUG|INFO|WARN|ERROR|FATAL)\b");
re!(EXCEPTION, r"^(?:[a-z_][\w]*\.)+[A-Z][\w$]*(?::\s.*)?$");
re!(BEARER, r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}");
re!(JWT, r"eyJ[\w-]+\.[\w-]+\.[\w-]+");
re!(
    KEY_VALUE,
    r#"(?i)((?:password|passwd|pwd|secret|token|api[-_]?key|authorization)(?:\\?["'])?\s*[=:]\s*(?:\\?["'])?)(?:\\[^"']|[^\s"',;&}\\])+"#
);
re!(URL_CREDENTIALS, r"://[^/\s:@]+:[^/\s@]+@");
re!(DIGITS, r"\d+");

const FRAMEWORK: &[&str] = &[
    "java.",
    "javax.",
    "jakarta.",
    "jdk.",
    "sun.",
    "org.springframework.",
    "org.apache.",
    "org.hibernate.",
    "org.postgresql.",
    "org.slf4j.",
    "ch.qos.",
    "com.zaxxer.",
    "com.couchbase.",
    "com.fasterxml.",
    "tools.jackson.",
    "io.netty.",
    "io.micrometer.",
    "reactor.",
    "feign.",
];

#[derive(Debug)]
pub struct Event {
    pub time: String,
    pub level: String,
    pub lines: Vec<String>,
}

// Caps apply to a whole command; a failed scan cannot be mistaken for a
// complete report. Count line metadata too, not just text (empty lines matter).
const MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;
const MAX_EVENT_LINES: usize = 32_768;
const MAX_GROUPS: usize = 10_000;
const MAX_GROUP_BYTES: usize = 32 * 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
struct Parser {
    current: Option<Event>,
    bytes: usize,
}

impl Parser {
    // Returns only the preceding completed event, retaining one active event.
    fn push(&mut self, raw: String, bounded: bool) -> io::Result<Option<Event>> {
        let line = ANSI.replace_all(&raw, "").into_owned();
        let time = TIMESTAMP.find(&line).map(|m| m.as_str().to_string());
        let vite = line.contains("[vite]");
        let uncaught = line.starts_with("Exception in thread");
        let maven = line.starts_with("[ERROR]");
        let continuation = if maven {
            self.current
                .as_ref()
                .is_some_and(|e| e.lines[0].starts_with("[ERROR]"))
        } else {
            self.current.is_some() && time.is_none() && !vite && !uncaught
        };
        if continuation {
            let active = self.current.as_mut().expect("continuation");
            self.bytes = self.bytes.saturating_add(line.len());
            if bounded && self.bytes > MAX_EVENT_BYTES {
                return Err(io::Error::other(
                    "Log olayı 4 MiB içerik sınırını aştı; eksik rapor döndürülmedi",
                ));
            }
            if bounded && active.lines.len() >= MAX_EVENT_LINES {
                return Err(io::Error::other(
                    "Log olayı 32768 satır sınırını aştı; eksik rapor döndürülmedi",
                ));
            }
            active.lines.push(line);
            return Ok(None);
        }
        let level = if maven || uncaught || (vite && line.to_lowercase().contains("error")) {
            "ERROR"
        } else if time.is_some() {
            LEVEL.find(&line).map_or("INFO", |m| m.as_str())
        } else if vite {
            "INFO"
        } else {
            ""
        };
        let time = if maven {
            self.current
                .as_ref()
                .map(|e| e.time.clone())
                .unwrap_or_default()
        } else {
            time.unwrap_or_default()
        };
        self.bytes = line.len();
        if bounded && self.bytes > MAX_EVENT_BYTES {
            return Err(io::Error::other(
                "Log olayı 4 MiB sınırını aştı; eksik rapor döndürülmedi",
            ));
        }
        Ok(self.current.replace(Event {
            time,
            level: level.to_string(),
            lines: vec![line],
        }))
    }
}

/// Runner's existing single-line classification and parser tests use the same
/// state machine as the recorded-file report.
pub fn parse(lines: impl IntoIterator<Item = String>) -> Vec<Event> {
    let mut parser = Parser::default();
    let mut events = Vec::new();
    for line in lines {
        if let Some(event) = parser.push(line, false).expect("unbounded parser") {
            events.push(event);
        }
    }
    events.extend(parser.current);
    events
}

/// Bounded forward reader: never read_until into an arbitrarily large Vec.
/// Snapshot EOF at the caller to avoid following an actively growing file.
fn next_line(reader: &mut impl BufRead, bytes: &mut Vec<u8>) -> io::Result<bool> {
    bytes.clear();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(!bytes.is_empty());
        }
        let newline = available.iter().position(|&b| b == b'\n');
        let len = newline.unwrap_or(available.len());
        if bytes.len().saturating_add(len) > crate::log_tail::MAX_LINE_BYTES {
            return Err(io::Error::other(
                "Log satırı 1 MiB sınırını aştı; eksik rapor döndürülmedi",
            ));
        }
        bytes.extend_from_slice(&available[..len]);
        reader.consume(len + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(true);
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Group {
    pub id: String,
    pub service: String,
    pub level: String,
    pub count: usize,
    pub first: String,
    pub last: String,
    pub message: String,
    pub exception: Option<String>,
    pub root_cause: Option<String>,
    pub location: Option<String>,
    /// İlk görülen olayın tamamı; yalnız `show` basar.
    #[serde(skip)]
    pub stack: Vec<String>,
}

impl Group {
    /// Serileştirmeden önce alan alan maskelenir; JSON metni üzerinde yapmak onu bozabilir.
    pub fn redact(&mut self) {
        self.message = redact(&self.message);
        for field in [
            &mut self.exception,
            &mut self.root_cause,
            &mut self.location,
        ] {
            *field = field.as_deref().map(redact);
        }
    }
}

fn frame(line: &str) -> Option<&str> {
    line.trim_start().strip_prefix("at ")
}

fn summarize(service: &str, event: Event) -> Group {
    let header = &event.lines[0];
    let message = if header.starts_with("[ERROR]") {
        let first = event.lines.iter().filter(|l| l.starts_with("[ERROR]"));
        first.take(5).cloned().collect::<Vec<_>>().join("\n    ")
    } else {
        // "... --- [app] [thread] logger : mesaj" -> "mesaj"
        let found = header.split_once(" : ");
        found.map_or(header.as_str(), |(_, m)| m).trim().to_string()
    };
    let rest = &event.lines[1..];
    let exception = rest
        .iter()
        .find(|l| EXCEPTION.is_match(l))
        .cloned()
        .or_else(|| {
            header
                .strip_prefix("Exception in thread ")
                .and_then(|h| h.split_once("\" "))
                .map(|(_, e)| e.to_string())
        });
    let cause_at = rest.iter().rposition(|l| l.starts_with("Caused by: "));
    let root_cause = cause_at.map(|i| rest[i]["Caused by: ".len()..].to_string());
    let own = |lines: &[String]| {
        lines
            .iter()
            .filter_map(|l| frame(l))
            .find(|f| !FRAMEWORK.iter().any(|p| f.starts_with(p)))
            .map(str::to_string)
    };
    // Kök nedenin altındaki kendi kodumuz; orada yoksa trace'in herhangi bir yeri.
    let location = cause_at.and_then(|i| own(&rest[i..])).or_else(|| own(rest));

    let mut hasher = DefaultHasher::new();
    service.hash(&mut hasher);
    match &exception {
        Some(e) => (e.split(':').next(), &location).hash(&mut hasher),
        None => DIGITS.replace_all(&message, "#").hash(&mut hasher),
    }
    Group {
        id: format!("{:08x}", hasher.finish() as u32),
        service: service.to_string(),
        level: event.level.clone(),
        count: 1,
        first: event.time.clone(),
        last: event.time.clone(),
        message,
        exception,
        root_cause,
        location,
        stack: event.lines,
    }
}

/// ERROR/FATAL olayları ve stack trace taşıyan her olay; `warn` ise WARN'lar da.
fn wanted(event: &Event, warn: bool) -> bool {
    matches!(event.level.as_str(), "ERROR" | "FATAL")
        || (warn && event.level == "WARN")
        || event.lines.iter().skip(1).any(|l| frame(l).is_some())
}

#[derive(Default)]
pub struct Aggregator {
    groups: Vec<Group>,
    indexes: HashMap<String, usize>,
    retained_bytes: usize,
}

impl Aggregator {
    fn add(
        &mut self,
        service: &str,
        event: Event,
        warn: bool,
        stack_id: Option<&str>,
    ) -> io::Result<()> {
        if !wanted(&event, warn) {
            return Ok(());
        }
        let mut group = summarize(service, event);
        if let Some(&index) = self.indexes.get(&group.id) {
            let old = &mut self.groups[index];
            old.count = old
                .count
                .checked_add(1)
                .ok_or_else(|| io::Error::other("Log hata sayısı taşması"))?;
            // Keep the original traversal-order semantics, including timestamps
            // out of chronological order; first stack and message never change.
            self.retained_bytes = self
                .retained_bytes
                .saturating_sub(old.last.len())
                .saturating_add(group.last.len());
            old.last = group.last;
        } else {
            if self.groups.len() >= MAX_GROUPS {
                return Err(io::Error::other(
                    "10000 farklı hata grubu sınırı aşıldı; servis veya çalışma seçimini daraltın",
                ));
            }
            if stack_id != Some(&group.id) {
                group.stack = Vec::new();
            }
            let bytes = [
                Some(group.id.as_str()),
                Some(group.service.as_str()),
                Some(group.level.as_str()),
                Some(group.first.as_str()),
                Some(group.last.as_str()),
                Some(group.message.as_str()),
                group.exception.as_deref(),
                group.root_cause.as_deref(),
                group.location.as_deref(),
            ]
            .into_iter()
            .flatten()
            .map(str::len)
            .sum::<usize>()
                + group
                    .stack
                    .iter()
                    .map(|l| l.len() + std::mem::size_of::<String>())
                    .sum::<usize>();
            self.retained_bytes = self.retained_bytes.saturating_add(bytes);
            self.indexes.insert(group.id.clone(), self.groups.len());
            self.groups.push(group);
        }
        if self.retained_bytes > MAX_GROUP_BYTES {
            return Err(io::Error::other(
                "Hata grup belleği 32 MiB sınırını aştı; servis veya çalışma seçimini daraltın",
            ));
        }
        Ok(())
    }

    /// Returns whether any raw line occurred and whether any event was recognized.
    pub fn read(
        &mut self,
        mut reader: impl BufRead,
        service: &str,
        warn: bool,
        stack_id: Option<&str>,
    ) -> io::Result<(bool, bool)> {
        let mut bytes = Vec::new();
        let mut parser = Parser::default();
        let mut line = 1u64;
        let mut event_start = 1u64;
        let mut recognized = false;
        // Enrich only errors. The current line is one-based; on an event
        // limit, event_start identifies the first line of the oversized event.
        let at = |error: io::Error, line: u64| {
            io::Error::new(error.kind(), format!("{error} (satır {line})"))
        };
        loop {
            if !next_line(&mut reader, &mut bytes).map_err(|e| at(e, line))? {
                break;
            }
            let text = String::from_utf8_lossy(&bytes)
                .trim_end_matches('\r')
                .to_string();
            if let Some(event) = parser.push(text, true).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("{e} (satır {line}; olay başlangıcı {event_start})"),
                )
            })? {
                recognized |= !event.level.is_empty();
                self.add(service, event, warn, stack_id)
                    .map_err(|e| at(e, event_start))?;
                event_start = line;
            }
            line = line.saturating_add(1);
        }
        if let Some(event) = parser.current {
            recognized |= !event.level.is_empty();
            self.add(service, event, warn, stack_id)
                .map_err(|e| at(e, event_start))?;
        }
        Ok((line > 1, recognized))
    }

    pub fn finish(mut self) -> Vec<Group> {
        // Stable sort keeps insertion order for equal last timestamps.
        self.groups.sort_by(|a, b| b.last.cmp(&a.last));
        self.groups
    }
}

// Account for serialized bytes including escaped control characters, without
// building another large serialization. Limit is applied before emitting output.
pub fn check_output(value: &impl Serialize) -> io::Result<()> {
    struct Counter(usize);
    impl io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self.0.saturating_add(bytes.len());
            if self.0 > MAX_OUTPUT_BYTES {
                return Err(io::Error::other(
                    "Hata sonuç sınırı aşıldı (4 MiB); servis veya limit seçimini daraltın",
                ));
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Counter(0), value).map_err(io::Error::other)
}

#[cfg(test)]
fn add_errors(groups: &mut Vec<Group>, service: &str, events: Vec<Event>, warn: bool) {
    for event in events {
        if !wanted(&event, warn) {
            continue;
        }
        let new = summarize(service, event);
        match groups.iter_mut().find(|g| g.id == new.id) {
            Some(group) => {
                group.count += 1;
                group.last = new.last;
            }
            None => groups.push(new),
        }
    }
}

/// Bilinen kalıpları maskeler. Her sırrı yakalayamaz.
pub fn redact(text: &str) -> String {
    let text = URL_CREDENTIALS.replace_all(text, "://***@");
    let text = JWT.replace_all(&text, "***");
    let text = BEARER.replace_all(&text, "$1 ***");
    KEY_VALUE.replace_all(&text, "${1}***").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
  :: Spring Boot ::
2026-12-13T10:02:14.000+03:00  INFO 1 --- [shopping] [main] c.a.App : Started
2026-12-13T10:02:19.000+03:00 ERROR 1 --- [shopping] [exec-1] c.a.CartController : Checkout failed for 41
com.acme.cart.CheckoutException: could not pay
\tat org.springframework.web.Filter.doFilter(Filter.java:1)
\tat com.acme.cart.CartService.checkout(CartService.java:42)
Caused by: java.net.ConnectException: Connection refused
\tat java.base/sun.nio.ch.Net.connect(Net.java)
\tat com.acme.cart.PayClient.pay(PayClient.java:7)
2026-12-13T10:03:00.000+03:00 ERROR 1 --- [shopping] [exec-2] c.a.CartController : Checkout failed for 57
com.acme.cart.CheckoutException: could not pay
\tat com.acme.cart.CartService.checkout(CartService.java:42)
Caused by: java.net.ConnectException: Connection refused
\tat com.acme.cart.PayClient.pay(PayClient.java:7)
2026-12-13T10:03:01.000+03:00  WARN 1 --- [shopping] [exec-2] c.a.Cache : slow";

    fn groups(warn: bool) -> Vec<Group> {
        let mut out = Vec::new();
        let events = parse(SAMPLE.lines().map(str::to_string));
        add_errors(&mut out, "shopping", events, warn);
        out
    }

    #[test]
    fn groups_repeated_exceptions_and_finds_cause_and_own_frame() {
        let found = groups(false);
        assert_eq!(found.len(), 1);
        let g = &found[0];
        assert_eq!(g.count, 2);
        assert_eq!(g.message, "Checkout failed for 41");
        assert_eq!(
            g.exception.as_deref(),
            Some("com.acme.cart.CheckoutException: could not pay")
        );
        assert_eq!(
            g.root_cause.as_deref(),
            Some("java.net.ConnectException: Connection refused")
        );
        assert_eq!(
            g.location.as_deref(),
            Some("com.acme.cart.PayClient.pay(PayClient.java:7)")
        );
        assert!(g.last.starts_with("2026-12-13T10:03:00"));
    }

    #[test]
    fn maven_compile_errors_are_one_error_with_details() {
        let log = "2026-12-13T10:00:00Z INFO --- [pist] : /w > mvn package\n\
                   [ERROR] COMPILATION ERROR : \n[INFO] ----\n\
                   [ERROR] /w/Cart.java:[10,5] cannot find symbol";
        let mut found = Vec::new();
        add_errors(
            &mut found,
            "shop",
            parse(log.lines().map(str::to_string)),
            false,
        );
        assert_eq!(found.len(), 1);
        assert!(found[0].message.contains("cannot find symbol"));
        assert_eq!(found[0].first, "2026-12-13T10:00:00Z");
    }

    #[test]
    fn warnings_only_on_request() {
        assert_eq!(groups(true).len(), 2);
    }

    #[test]
    fn aggregate_and_output_budgets_are_explicit() {
        // Model retained bytes near the limit without allocating a giant log.
        let mut agg = Aggregator {
            retained_bytes: MAX_GROUP_BYTES - 1,
            ..Aggregator::default()
        };
        let event = parse(["2026-01-01T00:00:00Z ERROR app : failure".to_string()])
            .pop()
            .unwrap();
        assert!(agg
            .add("svc", event, false, None)
            .unwrap_err()
            .to_string()
            .contains("32 MiB"));
        // Escaping is included in the actual serialized-output budget.
        assert!(check_output(&vec!["\0".repeat(MAX_OUTPUT_BYTES / 6)]).is_ok());
        assert!(check_output(&vec!["\0".repeat(MAX_OUTPUT_BYTES / 6 + 1)])
            .unwrap_err()
            .to_string()
            .contains("4 MiB"));
    }

    #[test]
    fn redacts_known_secret_shapes() {
        for secret in [
            "Authorization: Bearer abcdefgh12345678",
            "spring.datasource.password=hunter2hunter2",
            "jdbc://user:hunter2hunter2@db/x",
            r#"{"token":"abcdefgh12345678"}"#,
            r#"body={\"password\":\"hunter2hunter2\"}"#,
            r"password=hunter2\hunter2",
        ] {
            let out = redact(secret);
            assert!(!out.contains("hunter2"), "{out}");
            assert!(!out.contains("abcdefgh"), "{out}");
        }
    }
}
