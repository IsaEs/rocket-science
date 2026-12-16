//! Ham log satırlarını olaylara böler, hataları gruplar ve sırları maskeler.

use regex::Regex;
use serde::Serialize;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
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

/// Zaman damgasıyla başlamayan satırlar (stack trace) önceki olaya eklenir.
pub fn parse(lines: impl IntoIterator<Item = String>) -> Vec<Event> {
    let mut events: Vec<Event> = Vec::new();
    for raw in lines {
        let line = ANSI.replace_all(&raw, "").into_owned();
        let time = TIMESTAMP.find(&line).map(|m| m.as_str().to_string());
        let vite = line.contains("[vite]");
        let uncaught = line.starts_with("Exception in thread");
        // Maven derleme hataları zaman damgasızdır; ardışık [ERROR] satırları tek olaydır.
        if line.starts_with("[ERROR]") {
            match events.last_mut() {
                Some(last) if last.lines[0].starts_with("[ERROR]") => last.lines.push(line),
                last => {
                    let time = last.map(|e| e.time.clone()).unwrap_or_default();
                    events.push(Event {
                        time,
                        level: "ERROR".to_string(),
                        lines: vec![line],
                    });
                }
            }
            continue;
        }
        if time.is_none() && !vite && !uncaught {
            if let Some(last) = events.last_mut() {
                last.lines.push(line);
                continue;
            }
        }
        let level = if uncaught || (vite && line.to_lowercase().contains("error")) {
            "ERROR"
        } else if time.is_some() {
            LEVEL.find(&line).map_or("INFO", |m| m.as_str())
        } else if vite {
            "INFO"
        } else {
            // İlk zaman damgasından önceki satırlar (banner, JVM uyarıları).
            ""
        };
        events.push(Event {
            time: time.unwrap_or_default(),
            level: level.to_string(),
            lines: vec![line],
        });
    }
    events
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

fn summarize(service: &str, event: &Event) -> Group {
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
        stack: event.lines.clone(),
    }
}

/// ERROR/FATAL olayları ve stack trace taşıyan her olay; `warn` ise WARN'lar da.
pub fn add_errors(groups: &mut Vec<Group>, service: &str, events: &[Event], warn: bool) {
    for event in events {
        let wanted = matches!(event.level.as_str(), "ERROR" | "FATAL")
            || (warn && event.level == "WARN")
            || event.lines.iter().skip(1).any(|l| frame(l).is_some());
        if !wanted {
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
        add_errors(&mut out, "shopping", &events, warn);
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
            &parse(log.lines().map(str::to_string)),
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
