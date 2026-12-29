//! Arayüz verisi ve saf mantık: `pist::ui_api::snapshot` çıktısının ayrıştırılması, log süzgeci,
//! stack trace katlama. `ui/app.js` ile aynı kurallar; testler bu kuralları sabitler.
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub const LIVE: &str = "canli";
pub const LOG_RENDER_LIMIT: usize = 3000;
pub const LOG_BUFFER: usize = 6000;

#[derive(Clone, Debug, Default)]
pub struct Service {
    pub name: String,
    pub port: u64,
    pub jar: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub profile: String,
    #[allow(dead_code)] // JSON alanı korunur (Tauri ile aynı veri)
    pub log_profile: String,
    pub source: String,
    pub version: Option<String>,
    pub branch: Option<String>,
    pub state: String,
    pub detail: String,
    pub blocked_by: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub error: Option<String>,
    pub services: Vec<Service>,
    pub live: BTreeMap<String, String>,
    pub profiles: BTreeMap<String, BTreeMap<String, String>>,
    pub groups: BTreeMap<String, Vec<String>>,
    pub hidden: Vec<String>,
    pub status: BTreeMap<String, Status>,
}

fn s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

impl Data {
    pub fn parse(v: &Value) -> Data {
        let map = |key: &str| {
            v.get(key)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default()
        };
        Data {
            error: s(v, "error"),
            services: v
                .get("services")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|x| Service {
                            name: s(x, "name").unwrap_or_default(),
                            port: x.get("port").and_then(Value::as_u64).unwrap_or(0),
                            jar: x.get("jar").and_then(Value::as_bool).unwrap_or(false),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            live: map("live")
                .into_iter()
                .filter_map(|(k, v)| v.as_str().map(|x| (k, x.to_owned())))
                .collect(),
            profiles: map("profiles")
                .into_iter()
                .map(|(k, v)| {
                    let members = v
                        .as_object()
                        .map(|o| {
                            o.iter()
                                .filter_map(|(k, v)| v.as_str().map(|x| (k.clone(), x.to_owned())))
                                .collect()
                        })
                        .unwrap_or_default();
                    (k, members)
                })
                .collect(),
            groups: map("groups")
                .into_iter()
                .map(|(k, v)| {
                    let names = v
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    (k, names)
                })
                .collect(),
            hidden: v
                .get("hidden")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            status: map("status")
                .into_iter()
                .map(|(k, x)| {
                    let st = Status {
                        profile: s(&x, "profile").unwrap_or_default(),
                        log_profile: s(&x, "log_profile").unwrap_or_default(),
                        source: s(&x, "source").unwrap_or_default(),
                        version: s(&x, "version"),
                        branch: s(&x, "branch"),
                        state: s(&x, "state").unwrap_or_default(),
                        detail: s(&x, "detail").unwrap_or_default(),
                        blocked_by: x
                            .get("blocked_by")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .map(|o| {
                                        (
                                            s(o, "name").unwrap_or_default(),
                                            o.get("pid").and_then(Value::as_u64).unwrap_or(0),
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    };
                    (k, st)
                })
                .collect(),
        }
    }
}

pub fn busy(status: Option<&Status>) -> bool {
    status.is_some_and(|s| matches!(s.state.as_str(), "preparing" | "starting" | "running"))
}

pub fn state_label(state: &str) -> &'static str {
    match state {
        "preparing" => "hazırlanıyor",
        "starting" => "başlıyor",
        "running" => "çalışıyor",
        "stopped" => "durdu",
        "failed" => "hata",
        _ => "kapalı",
    }
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub seq: u64,
    pub service: String,
    pub level: String,
    pub text: String,
}

/// `FRAME = /^\s+(at (java\.|javax\.|jakarta\.|jdk\.|sun\.|org\.springframework|org\.apache|org\.hibernate)|\.\.\. \d+ )/`
pub fn is_frame(text: &str) -> bool {
    let rest = text.trim_start_matches(char::is_whitespace);
    if rest.len() == text.len() {
        return false;
    }
    if let Some(after) = rest.strip_prefix("at ") {
        return [
            "java.",
            "javax.",
            "jakarta.",
            "jdk.",
            "sun.",
            "org.springframework",
            "org.apache",
            "org.hibernate",
        ]
        .iter()
        .any(|p| after.starts_with(p));
    }
    if let Some(after) = rest.strip_prefix("... ") {
        let digits = after.chars().take_while(char::is_ascii_digit).count();
        return digits > 0 && after[digits..].starts_with(' ');
    }
    false
}

pub fn is_cause(text: &str) -> bool {
    text.starts_with("Caused by")
}

pub struct Filter<'a> {
    pub service: &'a str,
    pub query_lower: &'a str,
    pub errors_only: bool,
}

pub fn visible(line: &LogLine, f: &Filter) -> bool {
    if !f.service.is_empty() && line.service != f.service {
        return false;
    }
    if f.errors_only && !matches!(line.level.as_str(), "ERROR" | "FATAL") {
        return false;
    }
    f.query_lower.is_empty() || line.text.to_lowercase().contains(f.query_lower)
}

#[derive(Clone, Debug, PartialEq)]
pub enum LogRow {
    /// `visible` içindeki satır.
    Line(usize),
    /// Katlanmış framework satırları `visible[start..end]`.
    Group {
        start: usize,
        end: usize,
        open: bool,
    },
}

/// Süzülmüş satırlardan görünür satırlar: son `LOG_RENDER_LIMIT` ham satır, ardışık framework satırları
/// (aynı servis, ardışık seq) gruplanır; arama varken katlama yoktur. Grup, üyelerinden herhangi biri
/// açıldıysa açıktır (`expandedFrames`).
pub fn build_rows(visible: &[LogLine], searching: bool, expanded: &HashSet<u64>) -> Vec<LogRow> {
    let mut rows = Vec::with_capacity(visible.len());
    let mut i = 0;
    while i < visible.len() {
        if !searching && is_frame(&visible[i].text) {
            let mut j = i + 1;
            while j < visible.len()
                && is_frame(&visible[j].text)
                && visible[j].service == visible[i].service
                && visible[j].seq == visible[j - 1].seq + 1
            {
                j += 1;
            }
            let open = visible[i..j].iter().any(|l| expanded.contains(&l.seq));
            rows.push(LogRow::Group {
                start: i,
                end: j,
                open,
            });
            if open {
                rows.extend((i..j).map(LogRow::Line));
            }
            i = j;
        } else {
            rows.push(LogRow::Line(i));
            i += 1;
        }
    }
    rows
}

/// Grubun açık/kapalı durumunu tüm üyelerin seq'i üzerinden değiştirir.
pub fn toggle_group(visible: &[LogLine], start: usize, end: usize, expanded: &mut HashSet<u64>) {
    let open = visible[start..end]
        .iter()
        .any(|l| expanded.contains(&l.seq));
    for l in &visible[start..end] {
        if open {
            expanded.remove(&l.seq);
        } else {
            expanded.insert(l.seq);
        }
    }
}

/// "Kopyala": ekrandaki (katlanmış dahil) süzgece uyan satırlar, `<servis> <metin>` (DOM textContent).
pub fn copy_text(visible: &[LogLine]) -> String {
    visible
        .iter()
        .map(|l| format!("{} {}", l.service, l.text))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(seq: u64, service: &str, level: &str, text: &str) -> LogLine {
        LogLine {
            seq,
            service: service.into(),
            level: level.into(),
            text: text.into(),
        }
    }

    #[test]
    fn frame_rule_matches_the_ui_regex() {
        assert!(is_frame("    at org.springframework.web.X(Y.java:1)"));
        assert!(is_frame("\tat java.base/java.util.concurrent.X"));
        assert!(
            !is_frame("at org.springframework.web.X"),
            "needs leading whitespace"
        );
        assert!(!is_frame("    at com.acme.Handler.run(Handler.java:1)"));
        assert!(is_frame("    ... 12 more"));
        assert!(
            !is_frame("    ... 12"),
            "digits must be followed by a space"
        );
        assert!(!is_frame("    ... more"));
        assert!(!is_frame("Caused by: java.io.IOException"));
        assert!(is_cause("Caused by: x"));
    }

    fn trace() -> Vec<LogLine> {
        vec![
            line(1, "a", "ERROR", "boom"),
            line(2, "a", "", "    at com.acme.X.run(X.java:1)"),
            line(3, "a", "", "    at org.apache.Y.z(Y.java:2)"),
            line(4, "a", "", "    at org.hibernate.Z.z(Z.java:3)"),
            line(5, "a", "", "Caused by: io"),
            line(6, "a", "", "    ... 12 more"),
            line(7, "b", "", "    at org.apache.Y.z(Y.java:2)"),
        ]
    }

    #[test]
    fn frames_fold_per_service_and_consecutive_seq() {
        let v = trace();
        let rows = build_rows(&v, false, &HashSet::new());
        assert_eq!(
            rows,
            vec![
                LogRow::Line(0),
                LogRow::Line(1),
                LogRow::Group {
                    start: 2,
                    end: 4,
                    open: false
                },
                LogRow::Line(4),
                LogRow::Group {
                    start: 5,
                    end: 6,
                    open: false
                },
                LogRow::Group {
                    start: 6,
                    end: 7,
                    open: false
                },
            ]
        );
    }

    #[test]
    fn searching_never_folds() {
        let v = trace();
        assert_eq!(build_rows(&v, true, &HashSet::new()).len(), v.len());
    }

    #[test]
    fn group_opens_when_any_member_was_expanded() {
        let v = trace();
        let mut expanded = HashSet::new();
        expanded.insert(4); // not the first seq of its group
        let rows = build_rows(&v, false, &expanded);
        assert!(rows.contains(&LogRow::Group {
            start: 2,
            end: 4,
            open: true
        }));
        assert!(rows.contains(&LogRow::Line(2)) && rows.contains(&LogRow::Line(3)));
        toggle_group(&v, 2, 4, &mut expanded);
        assert!(expanded.is_empty(), "closing removes every member seq");
        toggle_group(&v, 2, 4, &mut expanded);
        assert!(expanded.contains(&3) && expanded.contains(&4));
    }

    #[test]
    fn copy_keeps_the_service_prefix() {
        let v = trace();
        let text = copy_text(&v[..2]);
        assert_eq!(text, "a boom\na     at com.acme.X.run(X.java:1)");
    }

    #[test]
    fn filters() {
        let v = trace();
        let f = Filter {
            service: "",
            query_lower: "",
            errors_only: true,
        };
        assert_eq!(v.iter().filter(|l| visible(l, &f)).count(), 1);
        let f = Filter {
            service: "b",
            query_lower: "apache",
            errors_only: false,
        };
        assert_eq!(v.iter().filter(|l| visible(l, &f)).count(), 1);
    }
}
