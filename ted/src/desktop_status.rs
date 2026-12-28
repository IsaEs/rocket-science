//! Nonprivileged 24-DIP status-only WebView. No Tauri commands, daemon
//! credentials, external navigation, shell, terminal data or generic bridge.
use serde::Serialize;
use tauri::{
    AppHandle, Manager, Url, WebviewUrl,
    webview::{NewWindowResponse, WebviewBuilder},
};
use ted::statusbar::StatusSnapshot;

pub const WINDOW: &str = "ted-statusbar";
pub const HEIGHT: f64 = 24.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Panel {
    #[default]
    None,
    Terminal,
    Output,
    Trace,
    Pods,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Output,
    Approvals,
}

fn asset_origin(url: &Url) -> bool {
    ((url.scheme() == "tauri" && url.host_str() == Some("localhost"))
        || (url.scheme() == "http" && url.host_str() == Some("tauri.localhost")))
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

fn asset_url(url: &Url) -> bool {
    asset_origin(url) && url.path() == "/statusbar.html" && url.query().is_none()
}

/// The only status-child navigation other than its own bundled document is a
/// pair of literal action signals. They never become HTTP or external URLs.
pub fn action_url(url: &Url) -> Option<Action> {
    if !asset_origin(url) || url.path() != "/__ted_status_action" {
        return None;
    }
    match url.query()? {
        "action=output" => Some(Action::Output),
        "action=approvals" => Some(Action::Approvals),
        _ => None,
    }
}

/// Dashboard may report only its selected local panel, no freeform data.
pub fn panel_url(url: &Url, port: u16) -> Option<Panel> {
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port() != Some(port)
        || url.path() != "/__ted_status_panel"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    match url.query()? {
        "panel=none" => Some(Panel::None),
        "panel=terminal" => Some(Panel::Terminal),
        "panel=output" => Some(Panel::Output),
        "panel=trace" => Some(Panel::Trace),
        "panel=pods" => Some(Panel::Pods),
        _ => None,
    }
}

/// Dashboard colour theme, mirrored into the native footer and terminal docks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Light,
    Dark,
    Obsidian,
}

impl Theme {
    fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Obsidian => "obsidian",
        }
    }
}

/// Dashboard may report only one of three literal theme names.
pub fn theme_url(url: &Url, port: u16) -> Option<Theme> {
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port() != Some(port)
        || url.path() != "/__ted_theme"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    match url.query()? {
        "theme=light" => Some(Theme::Light),
        "theme=dark" => Some(Theme::Dark),
        "theme=obsidian" => Some(Theme::Obsidian),
        _ => None,
    }
}

/// Fixed script, fixed attribute: only the enum's static name is ever injected.
pub fn apply_theme(app: &AppHandle, theme: Theme) {
    for label in [WINDOW, crate::desktop_terminal::WINDOW] {
        if let Some(view) = app.get_webview(label) {
            let _ = view.eval(format!(
                "document.documentElement.dataset.theme='{}';window.dispatchEvent(new Event('ted:theme'));",
                theme.name()
            ));
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ViewModel {
    pub status: StatusSnapshot,
    pub panel: Panel,
}

impl ViewModel {
    fn script(&self) -> String {
        // The only data flowing into this local child is the typed, bounded
        // display-only DTO. The script and event names are fixed.
        let json = serde_json::to_string(self).expect("status model serializable");
        format!(
            "window.__TED_STATUS_MODEL__={json};window.dispatchEvent(new Event('ted:status-model'));"
        )
    }
}

pub fn builder(
    initial: &ViewModel,
    act: impl Fn(Action) + Send + 'static,
    ready: impl Fn() + Send + Sync + 'static,
) -> WebviewBuilder<tauri::Wry> {
    WebviewBuilder::new(WINDOW, WebviewUrl::App("statusbar.html".into()))
        .initialization_script(initial.script())
        .on_navigation(move |url| {
            if let Some(action) = action_url(url) {
                // Static enum only; no URL, token or external data in logs.
                println!("TED desktop: status action {action:?} accepted");
                act(action);
                return false;
            }
            asset_url(url)
        })
        .on_page_load(move |_, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                ready();
            }
        })
        .on_new_window(|_, _| NewWindowResponse::Deny)
}

pub fn render(app: &AppHandle, model: &ViewModel) {
    if let Some(view) = app.get_webview(WINDOW) {
        let _ = view.eval(model.script());
    }
}

impl Action {
    /// This is not a generic eval or navigation bridge: only these two
    /// constant local UI events, never data supplied by any web content.
    pub fn dashboard_event(self) -> &'static str {
        match self {
            Self::Output => "window.dispatchEvent(new Event('ted:status-open-output'));",
            Self::Approvals => "window.dispatchEvent(new Event('ted:status-open-approvals'));",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_signals_are_literal_and_site_bound() {
        let u = |s: &str| Url::parse(s).unwrap();
        for origin in ["tauri://localhost", "http://tauri.localhost"] {
            assert!(asset_url(&u(&format!("{origin}/statusbar.html"))));
            assert_eq!(
                action_url(&u(&format!("{origin}/__ted_status_action?action=output"))),
                Some(Action::Output)
            );
            assert_eq!(
                action_url(&u(&format!(
                    "{origin}/__ted_status_action?action=approvals"
                ))),
                Some(Action::Approvals)
            );
        }
        for bad in [
            "http://127.0.0.1:7878/__ted_status_action?action=output",
            "http://evil.local/__ted_status_action?action=output",
            "http://tauri.localhost/__ted_status_action?action=output&cmd=exec",
            "http://tauri.localhost/__ted_status_action?action=terminal",
            "http://tauri.localhost/__ted_status_action?action=%6futput",
            "http://tauri.localhost/__ted_status_action?action=output#token=bad",
            "http://tauri.localhost:8080/__ted_status_action?action=output",
            "http://x@tauri.localhost/__ted_status_action?action=output",
        ] {
            assert_eq!(action_url(&u(bad)), None, "{bad}");
        }
        assert!(!asset_url(&u("http://tauri.localhost/terminal.html")));
        assert_eq!(
            theme_url(&u("http://127.0.0.1:7878/__ted_theme?theme=obsidian"), 7878),
            Some(Theme::Obsidian)
        );
        for bad in [
            "http://127.0.0.1:7878/__ted_theme?theme=red",
            "http://127.0.0.1:7878/__ted_theme?theme=dark&x=1",
            "http://127.0.0.1:7879/__ted_theme?theme=dark",
            "http://evil.local/__ted_theme?theme=dark",
        ] {
            assert_eq!(theme_url(&u(bad), 7878), None, "{bad}");
        }
        assert_eq!(
            panel_url(
                &u("http://127.0.0.1:7878/__ted_status_panel?panel=pods"),
                7878
            ),
            Some(Panel::Pods)
        );
        for bad in [
            "http://tauri.localhost/__ted_status_panel?panel=pods",
            "http://127.0.0.1:7879/__ted_status_panel?panel=pods",
            "http://127.0.0.1:7878/__ted_status_panel?panel=other",
            "http://127.0.0.1:7878/__ted_status_panel?panel=pods&token=bad",
            "http://127.0.0.1:7878/__ted_status_panel?panel=pods#x",
        ] {
            assert_eq!(panel_url(&u(bad), 7878), None);
        }
        let model = ViewModel {
            status: StatusSnapshot::default(),
            panel: Panel::None,
        };
        let script = model.script();
        for forbidden in [
            "token",
            "runtime_id",
            "session_id",
            "cwd",
            "command",
            "url",
            "in_flight",
        ] {
            assert!(!script.contains(forbidden), "{script}");
        }
    }
}
