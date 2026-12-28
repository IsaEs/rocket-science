//! Exception gruplama: log satırlarından exception sınıfını ve normalleştirilmiş
//! mesajı çıkarır, aynı imzalı kayıtları sayar. Graylog ve pod logları ortak kullanır.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq)]
pub struct ExceptionGroup {
    pub class: String,
    pub signature: String,
    pub count: u64,
    pub first: Option<String>,
    pub last: Option<String>,
    pub sources: BTreeSet<String>,
    pub sample: String,
}

#[derive(Default)]
pub struct Grouper {
    groups: BTreeMap<(String, String), ExceptionGroup>,
    grep: Option<String>,
}

/// "15m", "2h", "1d", "90s" veya salt saniye değerini saniyeye çevirir.
pub fn parse_since(text: &str) -> Option<u32> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let (num, mult) = match t.chars().last()? {
        's' => (&t[..t.len() - 1], 1),
        'm' => (&t[..t.len() - 1], 60),
        'h' => (&t[..t.len() - 1], 3600),
        'd' => (&t[..t.len() - 1], 86_400),
        c if c.is_ascii_digit() => (t, 1),
        _ => return None,
    };
    num.trim().parse::<u32>().ok()?.checked_mul(mult)
}

/// Syslog düzeyi: ad (error, warn...) veya 0-7 sayısı. Dönen değer `level:<=N` içindir.
pub fn parse_min_level(text: &str) -> Option<u8> {
    match text.trim().to_ascii_lowercase().as_str() {
        "emerg" | "emergency" => Some(0),
        "alert" => Some(1),
        "crit" | "critical" | "fatal" => Some(2),
        "err" | "error" => Some(3),
        "warn" | "warning" => Some(4),
        "notice" => Some(5),
        "info" => Some(6),
        "debug" => Some(7),
        other => other.parse::<u8>().ok().filter(|n| *n <= 7),
    }
}

/// Sayıları ve uzun id'leri (uuid, hex) yer tutucuyla değiştirip kısaltır.
pub fn normalize(text: &str) -> String {
    let mut out = String::new();
    for (i, tok) in text.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&normalize_token(tok));
        if out.len() > 160 {
            let mut end = 160;
            while !out.is_char_boundary(end) {
                end -= 1;
            }
            out.truncate(end);
            break;
        }
    }
    out
}

fn normalize_token(tok: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = tok.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_hexdigit() {
            let start = i;
            let mut has_digit = false;
            while i < chars.len() && (chars[i].is_ascii_hexdigit() || chars[i] == '-') {
                has_digit |= chars[i].is_ascii_digit();
                i += 1;
            }
            let run = i - start;
            if run >= 8 && has_digit {
                out.push_str("<id>");
            } else if chars[start..i].iter().all(|c| c.is_ascii_digit()) {
                out.push('#');
            } else {
                out.extend(&chars[start..i]);
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn is_class_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '$'
}

/// Satırdaki ilk `...Exception|Error|Throwable` sınıfını ve ardından gelen mesajı döndürür.
pub fn find_exception(line: &str) -> Option<(String, String)> {
    let bytes: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if is_class_char(bytes[i]) {
            let start = i;
            while i < bytes.len() && is_class_char(bytes[i]) {
                i += 1;
            }
            let word: String = bytes[start..i].iter().collect();
            let word = word.trim_matches('.');
            let simple = word.rsplit('.').next().unwrap_or(word);
            let first_upper = simple
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase());
            if first_upper
                && (simple.ends_with("Exception")
                    || simple.ends_with("Error")
                    || simple == "Throwable")
            {
                let rest: String = bytes[i..].iter().collect();
                let msg = rest.trim_start_matches(':').trim().to_string();
                return Some((word.to_string(), msg));
            }
        } else {
            i += 1;
        }
    }
    None
}

impl Grouper {
    pub fn new(grep: Option<&str>) -> Self {
        Self {
            groups: BTreeMap::new(),
            grep: grep
                .map(|g| g.to_lowercase())
                .filter(|g| !g.trim().is_empty()),
        }
    }

    /// Bir kaydı (çok satırlı olabilir) ekler. Exception yoksa ilk satıra göre gruplar
    /// (`fallback_any`: Graylog düzey filtresiyle zaten seçilmiş kayıtlar için).
    pub fn add(&mut self, source: &str, ts: Option<&str>, text: &str, fallback_any: bool) {
        if let Some(g) = &self.grep {
            if !text.to_lowercase().contains(g) {
                return;
            }
        }
        let found = text.lines().find_map(find_exception);
        let (class, msg) = match found {
            Some(v) => v,
            None if fallback_any => {
                let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                ("-".to_string(), first.to_string())
            }
            None => return,
        };
        self.add_parsed(source, ts, class, msg);
    }

    pub(crate) fn add_parsed(
        &mut self,
        source: &str,
        ts: Option<&str>,
        class: String,
        msg: String,
    ) {
        let signature = normalize(&msg);
        let entry = self
            .groups
            .entry((class.clone(), signature.clone()))
            .or_insert_with(|| ExceptionGroup {
                class,
                signature,
                count: 0,
                first: None,
                last: None,
                sources: BTreeSet::new(),
                sample: msg.chars().take(300).collect(),
            });
        entry.count += 1;
        entry.sources.insert(source.to_string());
        if let Some(ts) = ts {
            if entry.first.as_deref().is_none_or(|f| ts < f) {
                entry.first = Some(ts.to_string());
            }
            if entry.last.as_deref().is_none_or(|l| ts > l) {
                entry.last = Some(ts.to_string());
            }
        }
    }

    /// Merge in deterministic source order; existing first sample wins.
    pub(crate) fn merge_from(&mut self, other: Self) {
        for (key, value) in other.groups {
            use std::collections::btree_map::Entry;
            match self.groups.entry(key) {
                Entry::Vacant(entry) => {
                    entry.insert(value);
                }
                Entry::Occupied(mut entry) => {
                    let current = entry.get_mut();
                    current.count += value.count;
                    current.sources.extend(value.sources);
                    if let Some(first) = value.first {
                        if current.first.as_ref().is_none_or(|f| &first < f) {
                            current.first = Some(first);
                        }
                    }
                    if let Some(last) = value.last {
                        if current.last.as_ref().is_none_or(|l| &last > l) {
                            current.last = Some(last);
                        }
                    }
                }
            }
        }
    }

    /// Pod logunu satır satır tarar; `timestamps=true` ile gelen RFC3339 önekini ayırır.
    #[cfg(test)] // Reference for bounded OpenShift grouping parity.
    pub fn add_log_text(&mut self, source: &str, log: &str) {
        for line in log.lines() {
            let (ts, rest) = match line.split_once(' ') {
                Some((t, r)) if t.len() >= 20 && t.as_bytes()[4] == b'-' && t.contains('T') => {
                    (Some(t), r)
                }
                _ => (None, line),
            };
            self.add(source, ts, rest, false);
        }
    }

    pub fn top(&self, n: usize) -> Vec<&ExceptionGroup> {
        let mut v: Vec<&ExceptionGroup> = self.groups.values().collect();
        v.sort_by(|a, b| b.count.cmp(&a.count).then(a.class.cmp(&b.class)));
        v.truncate(n.max(1));
        v
    }

    pub fn total(&self) -> u64 {
        self.groups.values().map(|g| g.count).sum()
    }

    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    pub fn to_json(&self, n: usize) -> Value {
        let groups: Vec<Value> = self
            .top(n)
            .into_iter()
            .map(|g| {
                json!({
                    "class": g.class,
                    "signature": g.signature,
                    "count": g.count,
                    "first": g.first,
                    "last": g.last,
                    "sources": g.sources,
                    "sample": g.sample,
                })
            })
            .collect();
        json!({ "total": self.total(), "groups_total": self.group_count(), "groups": groups })
    }

    pub fn print_text(&self, n: usize) {
        println!("{} kayıt, {} farklı grup", self.total(), self.group_count());
        for g in self.top(n) {
            let sources: Vec<&str> = g.sources.iter().map(String::as_str).collect();
            println!(
                "{:>5}x  {}  [{}]  son: {}",
                g.count,
                g.class,
                sources.join(","),
                g.last.as_deref().unwrap_or("-")
            );
            println!("        {}", g.signature);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn since_and_level() {
        assert_eq!(parse_since("15m"), Some(900));
        assert_eq!(parse_since("2h"), Some(7200));
        assert_eq!(parse_since("1d"), Some(86_400));
        assert_eq!(parse_since("45"), Some(45));
        assert_eq!(parse_since("x"), None);
        assert_eq!(parse_min_level("error"), Some(3));
        assert_eq!(parse_min_level("warn"), Some(4));
        assert_eq!(parse_min_level("5"), Some(5));
        assert_eq!(parse_min_level("9"), None);
    }

    #[test]
    fn normalizes_ids_and_numbers() {
        assert_eq!(
            normalize("order 12345 not found for 3f2a9c1e-77aa-4b12-9c00-aa11bb22cc33"),
            "order # not found for <id>"
        );
    }

    #[test]
    fn normalize_preserves_utf8_boundary() {
        let text = format!("a{}", "ü".repeat(100));
        let result = normalize(&text);
        assert!(result.len() <= 160);
        assert!(text.starts_with(&result));
    }

    #[test]
    fn finds_exception_class() {
        let (c, m) =
            find_exception("2026-01-01 ERROR java.lang.IllegalStateException: bad state 42")
                .unwrap();
        assert_eq!(c, "java.lang.IllegalStateException");
        assert_eq!(m, "bad state 42");
        assert!(find_exception("all good here").is_none());
    }

    #[test]
    fn groups_same_signature_across_sources() {
        let mut g = Grouper::new(None);
        g.add(
            "svc-a",
            Some("2026-01-01T00:00:01Z"),
            "x.FooException: id 1 missing",
            false,
        );
        g.add(
            "svc-b",
            Some("2026-01-01T00:00:09Z"),
            "x.FooException: id 2 missing",
            false,
        );
        g.add("svc-a", None, "plain line", false);
        assert_eq!(g.group_count(), 1);
        let top = g.top(5);
        assert_eq!(top[0].count, 2);
        assert_eq!(top[0].sources.len(), 2);
        assert_eq!(top[0].last.as_deref(), Some("2026-01-01T00:00:09Z"));
    }

    #[test]
    fn fallback_groups_without_exception_and_grep_filters() {
        let mut g = Grouper::new(Some("timeout"));
        g.add("a", None, "request timeout after 30s", true);
        g.add("a", None, "other failure", true);
        assert_eq!(g.group_count(), 1);
        assert_eq!(g.top(1)[0].class, "-");
    }

    #[test]
    fn log_text_extracts_timestamp() {
        let mut g = Grouper::new(None);
        g.add_log_text(
            "pod-1",
            "2026-01-01T10:00:00.123Z java.io.IOException: boom\n\tat x.y(Z.java:1)\n",
        );
        assert_eq!(
            g.top(1)[0].first.as_deref(),
            Some("2026-01-01T10:00:00.123Z")
        );
    }
}
