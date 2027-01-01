//! Local, read-only operational progress for the dashboard. Never store command
//! arguments, stdout/stderr, URLs, credentials, payloads or arbitrary error text.
use serde::Serialize;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};

const HISTORY: usize = 500;
static SHARED: std::sync::OnceLock<OutputLog> = std::sync::OnceLock::new();
const ACTIVE: usize = 256;
#[derive(Clone, Default)]
pub struct OutputLog(Arc<Mutex<Inner>>);
#[derive(Default)]
struct Inner {
    next: u64,
    active: BTreeMap<u64, Entry>,
    history: VecDeque<Entry>,
}
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Deploy,
    Radar,
    Jira,
    Workflow,
    Jenkins,
    Bitbucket,
    Ted,
    /// Model gateway calls managed by the app itself (not via radar).
    Ai,
}
/// Reliable stage reached by an externally visible call. Unknown is explicit.
#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    LocalPreflight,
    AwaitingPermission,
    CommStarted,
    HttpResult,
    ResponseValidation,
}
/// Static diagnostic classes only. Never built from URLs, bodies or error text.
#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ErrorClass {
    MissingEnv,
    InvalidConfig,
    Tls,
    Dns,
    Connect,
    Timeout,
    Http401,
    Http403,
    Http404,
    Http429,
    Http4xx,
    Http5xx,
    HttpOther,
    Parse,
    Validation,
    TooLarge,
    Transport,
    Unknown,
}
impl ErrorClass {
    pub fn from_http(code: u16) -> Option<Self> {
        Some(match code {
            200..=299 => return None,
            401 => Self::Http401,
            403 => Self::Http403,
            404 => Self::Http404,
            429 => Self::Http429,
            400..=499 => Self::Http4xx,
            500..=599 => Self::Http5xx,
            _ => Self::HttpOther,
        })
    }
    /// curl exit code only (never stderr): the documented failure families.
    pub fn from_curl_exit(code: Option<i32>) -> Self {
        match code {
            Some(6) => Self::Dns,
            Some(7) => Self::Connect,
            Some(28) => Self::Timeout,
            Some(35 | 51 | 53 | 54 | 58 | 59 | 60 | 64 | 66 | 77 | 80 | 82 | 83 | 90 | 91) => {
                Self::Tls
            }
            Some(63) => Self::TooLarge,
            _ => Self::Transport,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::MissingEnv => "Kimlik bilgisi ortam değişkeni eksik",
            Self::InvalidConfig => "Yerel ayar veya girdi geçersiz",
            Self::Tls => "TLS / sertifika hatası",
            Self::Dns => "DNS çözümlenemedi",
            Self::Connect => "Bağlantı kurulamadı",
            Self::Timeout => "Zaman aşımı",
            Self::Http401 => "HTTP 401 yetkisiz",
            Self::Http403 => "HTTP 403 yasak",
            Self::Http404 => "HTTP 404 bulunamadı",
            Self::Http429 => "HTTP 429 istek sınırı",
            Self::Http4xx => "HTTP 4xx istemci hatası",
            Self::Http5xx => "HTTP 5xx sunucu hatası",
            Self::HttpOther => "Beklenmeyen HTTP durumu",
            Self::Parse => "Yanıt biçimi okunamadı",
            Self::Validation => "Yanıt doğrulaması reddetti",
            Self::TooLarge => "Yanıt çok büyük",
            Self::Transport => "İletişim hatası (neden bilinmiyor)",
            Self::Unknown => "Bilinmiyor",
        }
    }
}
/// A failure carrying only a static class; its Display text is chosen by the caller.
#[derive(Debug)]
pub struct Classified {
    pub class: ErrorClass,
    pub stage: Stage,
    /// Only set when a status line was really received.
    pub http_status: Option<u16>,
    pub message: String,
}
impl std::fmt::Display for Classified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Classified {}
/// Safe operational summary of one external call.
#[derive(Clone, Serialize)]
pub struct Net {
    source: &'static str,
    operation: &'static str,
    /// Local correlation only; never sent to the remote service.
    request_id: String,
    stage: Stage,
    /// True only once communication really started; false for local previews.
    sent: bool,
    http_status: Option<u16>,
    error: Option<ErrorClass>,
    error_label: Option<&'static str>,
}
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    Success,
    Error,
    Cancelled,
    Waiting,
}
#[derive(Clone, Serialize)]
pub struct Entry {
    id: u64,
    channel: Channel,
    action: &'static str,
    started_at: String,
    finished_at: Option<String>,
    status: Status,
    detail: Option<&'static str>,
    build: Option<u64>,
    issue: Option<String>,
    environment: Option<String>,
    /// Background ticks are marked so the UI can hide their noise.
    periodic: bool,
    net: Option<Net>,
}
#[derive(Serialize)]
pub struct Snapshot {
    active: Vec<Entry>,
    history: Vec<Entry>,
}
impl OutputLog {
    /// One log per process, so the in-process desktop client and daemon agree.
    pub fn shared() -> Self {
        SHARED.get_or_init(Self::default).clone()
    }
    pub fn start(&self, channel: Channel, action: &'static str, build: Option<u64>) -> Operation {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.active.len() >= ACTIVE {
            return Operation {
                log: self.clone(),
                id: None,
            };
        }
        state.next += 1;
        let id = state.next;
        state.active.insert(
            id,
            Entry {
                id,
                channel,
                action,
                started_at: chrono::Utc::now().to_rfc3339(),
                finished_at: None,
                status: Status::Running,
                detail: None,
                build,
                issue: None,
                environment: None,
                periodic: false,
                net: None,
            },
        );
        Operation {
            log: self.clone(),
            id: Some(id),
        }
    }
    /// Bounded, in-memory only: what the status bar shows without fetching history.
    pub fn active_actions(&self) -> Vec<&'static str> {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.active.values().map(|e| e.action).take(8).collect()
    }
    pub fn snapshot(&self) -> Snapshot {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Snapshot {
            active: state.active.values().cloned().collect(),
            history: state.history.iter().cloned().collect(),
        }
    }
}
/// A cancelled/timed-out future must not leave a permanently running row.
pub struct Operation {
    log: OutputLog,
    id: Option<u64>,
}
impl Operation {
    fn with_entry(&self, f: impl FnOnce(&mut Entry)) {
        if let Some(id) = self.id {
            let mut state = self.log.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = state.active.get_mut(&id) {
                f(entry);
            }
        }
    }
    pub fn periodic(self) -> Self {
        self.with_entry(|e| e.periodic = true);
        self
    }
    /// Marks an external call. Fixed names only; `sent` starts false.
    pub fn network(self, source: &'static str, operation: &'static str) -> Self {
        self.with_entry(|e| {
            e.net = Some(Net {
                source,
                operation,
                request_id: format!("r{:06}", e.id),
                stage: Stage::LocalPreflight,
                sent: false,
                http_status: None,
                error: None,
                error_label: None,
            })
        });
        self
    }
    pub fn http_status(&self, code: u16) {
        self.with_entry(|e| {
            if let Some(n) = e.net.as_mut() {
                n.http_status = Some(code);
            }
        });
    }
    pub fn stage(&self, stage: Stage) {
        self.with_entry(|e| {
            if let Some(n) = e.net.as_mut() {
                n.stage = stage;
                n.sent |= matches!(
                    stage,
                    Stage::CommStarted | Stage::HttpResult | Stage::ResponseValidation
                );
            }
        });
    }
    /// Ends a network operation from its result; unclassified errors stay Unknown.
    pub fn finish_net<T>(self, result: &anyhow::Result<T>) {
        match result {
            Ok(_) => {
                self.with_entry(|e| {
                    if let Some(n) = e.net.as_mut() {
                        // An answer was accepted, so communication really happened.
                        n.stage = Stage::ResponseValidation;
                        n.sent = true;
                    }
                });
                self.finish(Status::Success, None);
            }
            Err(err) => {
                let found = err.downcast_ref::<Classified>();
                let class = found.map_or(ErrorClass::Unknown, |c| c.class);
                self.with_entry(|e| {
                    if let Some(n) = e.net.as_mut() {
                        if let Some(c) = found {
                            n.stage = c.stage;
                            n.sent = c.stage != Stage::LocalPreflight
                                && c.stage != Stage::AwaitingPermission;
                            n.http_status = c.http_status;
                        }
                        n.error = Some(class);
                        n.error_label = Some(class.label());
                    }
                });
                self.finish(Status::Error, Some(class.label()));
            }
        }
    }
    /// Only verified structured diagnostic identifiers, never raw input or logs.
    pub fn for_deploy(self, key: &str, env: &str) -> Self {
        if let Some(id) = self.id {
            let mut state = self.log.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = state.active.get_mut(&id) {
                if key.len() <= 40 && crate::radar_bridge::valid_issue_key(key) {
                    entry.issue = Some(key.to_string());
                }
                if !env.is_empty()
                    && env.len() <= 48
                    && env
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    entry.environment = Some(env.to_string());
                }
            }
        }
        self
    }
    pub fn finish(mut self, status: Status, detail: Option<&'static str>) {
        self.record(status, detail);
    }
    pub fn result<T, E>(self, result: &Result<T, E>) {
        self.finish(
            if result.is_ok() {
                Status::Success
            } else {
                Status::Error
            },
            None,
        );
    }
    fn record(&mut self, status: Status, detail: Option<&'static str>) {
        let Some(id) = self.id.take() else {
            return;
        };
        let mut state = self.log.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut entry) = state.active.remove(&id) {
            entry.finished_at = Some(chrono::Utc::now().to_rfc3339());
            entry.status = status;
            entry.detail = detail;
            state.history.push_back(entry);
            while state.history.len() > HISTORY {
                state.history.pop_front();
            }
        }
    }
}
impl Drop for Operation {
    fn drop(&mut self) {
        self.record(Status::Cancelled, Some("İşlem tamamlanmadan durdu"));
    }
}

/// Fixed source name of an external service reached through radar, or None for
/// local-only commands (capabilities, live versions, endpoint lookup) and unknown ones.
pub fn radar_source(channel: Channel, action: &str) -> Option<&'static str> {
    match (channel, action) {
        (_, "Aktif Jenkins adresi çözülüyor") => None,
        (Channel::Jira, _) => Some("radar.jira"),
        (Channel::Jenkins, _) => Some("radar.jenkins"),
        (Channel::Bitbucket, _) => Some("radar.bitbucket"),
        (Channel::Radar, "Graylog sorgusu") => Some("radar.graylog"),
        (Channel::Radar, "Confluence işlemi") => Some("radar.confluence"),
        _ => None,
    }
}

/// Only recognized fixed command names may be displayed, never dynamic argv.
pub fn radar_action(args: &[String]) -> (Channel, &'static str, Option<u64>) {
    let a = args.first().map(String::as_str).unwrap_or("");
    let b = args.get(1).map(String::as_str).unwrap_or("");
    let build = || {
        args.windows(2)
            .find(|p| p[0] == "--build")
            .and_then(|p| p[1].parse().ok())
    };
    let (channel, action, number) = match (a, b) {
        ("jira", "search") => (Channel::Jira, "Jira kayıtları aranıyor", None),
        ("jira", "view") => (Channel::Jira, "Jira kayıt ayrıntısı", None),
        ("jira", "subtasks") => (Channel::Jira, "Jira alt görevleri", None),
        ("jira", "create") => (Channel::Jira, "Jira kayıt oluşturma", None),
        ("jira", "transition") => (Channel::Jira, "Jira durum geçişi", None),
        ("jira", _) => (Channel::Jira, "Jira işlemi", None),
        ("jenkins", "endpoint") => (Channel::Jenkins, "Aktif Jenkins adresi çözülüyor", None),
        ("jenkins", "build") => (Channel::Jenkins, "Jenkins build özeti", build()),
        ("jenkins", "log") => (Channel::Jenkins, "Jenkins build konsolu okunuyor", build()),
        ("jenkins", _) => (Channel::Jenkins, "Jenkins işlemi", None),
        ("bb", "branches") => (Channel::Bitbucket, "Bitbucket branch listesi", None),
        ("bb", "commits") => (Channel::Bitbucket, "Bitbucket commit/ref geçmişi", None),
        ("bb", _) => (Channel::Bitbucket, "Bitbucket işlemi", None),
        ("graylog", _) => (Channel::Radar, "Graylog sorgusu", None),
        ("confluence", _) => (Channel::Radar, "Confluence işlemi", None),
        ("live", _) => (Channel::Radar, "Canlı sürüm listesi", None),
        ("capabilities", _) => (Channel::Radar, "Radar yetenekleri", None),
        _ => (Channel::Radar, "Radar işlemi", None),
    };
    (channel, action, number)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn network_entry_is_classified_and_leaks_nothing() {
        let log = OutputLog::default();
        let op = log
            .start(Channel::Ai, "Model isteği", None)
            .network("ai_gateway", "prompt_improve");
        op.stage(Stage::AwaitingPermission);
        assert!(
            !serde_json::to_string(&log.snapshot())
                .unwrap()
                .contains("\"sent\":true")
        );
        op.stage(Stage::CommStarted);
        let err: anyhow::Result<()> = Err(anyhow::Error::new(Classified {
            class: ErrorClass::Http403,
            stage: Stage::HttpResult,
            http_status: Some(403),
            message: "https://secret.example/v1?token=abc Bearer xyz".into(),
        }));
        op.finish_net(&err);
        let j = serde_json::to_string(&log.snapshot()).unwrap();
        assert!(
            j.contains("\"http_status\":403") && j.contains("http403") && j.contains("http_result")
        );
        assert!(!j.contains("secret.example") && !j.contains("xyz") && !j.contains("token=abc"));
        // Unclassified failure and a cancelled future never invent a status.
        let op = log
            .start(Channel::Ai, "x", None)
            .network("ai_gateway", "prompt_improve");
        op.stage(Stage::CommStarted);
        op.finish_net::<()>(&Err(anyhow::anyhow!("raw text http://h/?k=v")));
        let op = log
            .start(Channel::Ai, "y", None)
            .network("ai_gateway", "prompt_improve");
        op.stage(Stage::CommStarted);
        drop(op);
        let j = serde_json::to_string(&log.snapshot()).unwrap();
        assert!(!j.contains("raw text") && !j.contains("k=v"));
        assert_eq!(j.matches("\"http_status\":null").count(), 2);
        assert!(j.contains("\"error\":\"unknown\"") && j.contains("cancelled"));
    }
    #[test]
    fn curl_exit_and_http_classes() {
        assert_eq!(ErrorClass::from_curl_exit(Some(6)), ErrorClass::Dns);
        assert_eq!(ErrorClass::from_curl_exit(Some(28)), ErrorClass::Timeout);
        assert_eq!(ErrorClass::from_curl_exit(Some(60)), ErrorClass::Tls);
        assert_eq!(ErrorClass::from_curl_exit(None), ErrorClass::Transport);
        assert_eq!(ErrorClass::from_http(200), None);
        assert_eq!(ErrorClass::from_http(429), Some(ErrorClass::Http429));
        assert_eq!(ErrorClass::from_http(503), Some(ErrorClass::Http5xx));
        assert_eq!(ErrorClass::from_http(418), Some(ErrorClass::Http4xx));
    }
    #[test]
    fn bounded_and_redacted() {
        let log = OutputLog::default();
        let args = vec![
            "jenkins".into(),
            "log".into(),
            "--job".into(),
            "secret-token".into(),
            "--build".into(),
            "42".into(),
        ];
        let (c, a, b) = radar_action(&args);
        let op = log.start(c, a, b);
        let j = serde_json::to_string(&log.snapshot()).unwrap();
        assert!(j.contains("running"));
        assert!(j.contains("42"));
        assert!(!j.contains("secret-token"));
        drop(op);
        assert!(
            serde_json::to_string(&log.snapshot())
                .unwrap()
                .contains("cancelled")
        );
        for _ in 0..600 {
            log.start(Channel::Ted, "test", None)
                .finish(Status::Success, None);
        }
        let s = log.snapshot();
        assert!(s.active.is_empty());
        assert_eq!(s.history.len(), HISTORY);
    }
}
