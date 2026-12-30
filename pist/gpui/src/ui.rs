//! pist penceresi (GPUI). Görünüm `pist/ui/style.css`, davranış `pist/ui/app.js` ile birebir hedeflenir;
//! işlevler `pist::ui_api` üzerinden Tauri sürümüyle aynı çekirdeği çağırır.
use crate::data::{
    self, Data, Filter, LIVE, LOG_BUFFER, LOG_RENDER_LIMIT, LogLine, LogRow, busy, state_label,
};
use crate::text_input::{self, TextInput, TextInputEvent};
use crate::theme::Palette;
use gpui::{
    App, Bounds, ClipboardItem, Context, Div, Entity, FollowMode, FontWeight, HighlightStyle, Hsla,
    InteractiveText, ListAlignment, ListState, MouseButton, MouseMoveEvent, SharedString, Stateful,
    StyledText, Subscription, UniformListScrollHandle, Window, WindowBounds, WindowOptions, div,
    list, prelude::*, px, size, uniform_list,
};
use gpui_platform::application;
use pist::config::Source;
use pist::runner::{Line, Runner};
use pist::ui_api;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) use pist::state_queue::{ticket as state_ticket, turn as state_turn};

pub(crate) const ROW_H: f32 = 35.33; // 32 px satır + 3 px boşluk (.row margin-bottom)
pub(crate) const SANS: &str = "Segoe UI";
pub(crate) const MONO: &str = "Cascadia Mono";

/// Kaydırma çubuğu hangi alanın.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Sb {
    Svc,
    Log,
    Dialog,
    Form,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Tree {
    found: bool,
    dir: String,
    branch: Option<String>,
    blocked: Option<String>,
    adoption_available: bool,
}

fn parse_trees(map: BTreeMap<String, Value>) -> BTreeMap<String, Tree> {
    map.into_iter()
        .map(|(k, x)| {
            let text = |key: &str| x.get(key).and_then(Value::as_str).map(str::to_owned);
            let tree = Tree {
                found: x.get("found").and_then(Value::as_bool).unwrap_or(false),
                dir: text("dir").unwrap_or_default(),
                branch: text("branch"),
                blocked: text("blocked"),
                adoption_available: x.get("adoption_available").and_then(Value::as_bool)
                    == Some(true),
            };
            (k, tree)
        })
        .collect()
}

#[derive(Clone)]
pub(crate) enum SvcRow {
    Service(usize),
    Group {
        key: String,
        label: String,
        count: usize,
        open: bool,
        #[allow(dead_code)]
        names: Vec<String>,
        all: Vec<String>,
        running: Vec<String>,
        buttons: bool,
    },
    HiddenNote(usize),
    LibHeader,
    Lib(String),
}

pub struct PistApp {
    pub(crate) runner: Arc<Runner>,
    pub(crate) data: Data,
    pub(crate) rendered: String,
    pub(crate) profile: String,
    pub(crate) trees: BTreeMap<String, Tree>,
    pub(crate) banner: Option<String>,
    pub(crate) refreshing: bool,
    /// Süren kayıt işleri; sürerken yoklama sonucu profil haritasını (iyimser değer) ezmez.
    pub(crate) state_busy: usize,
    /// Her durum değişikliğinde artar; öncesinde başlayan yoklama sonucu atılır.
    pub(crate) snap_gen: u64,
    pub(crate) ticks: u64,
    pub(crate) sections: BTreeMap<String, bool>,
    pub(crate) svc_search: Entity<TextInput>,
    pub(crate) new_profile: Entity<TextInput>,
    pub(crate) log_search: Entity<TextInput>,
    pub(crate) _subs: Vec<Subscription>,
    pub(crate) svc_rows: Vec<SvcRow>,
    pub(crate) svc_scroll: UniformListScrollHandle,
    pub(crate) confirm_delete: Option<Instant>,
    pub(crate) lines: VecDeque<LogLine>,
    pub(crate) last_seq: u64,
    pub(crate) visible: Vec<LogLine>,
    pub(crate) log_rows: Vec<LogRow>,
    pub(crate) expanded: HashSet<u64>,
    pub(crate) log_state: ListState,
    pub(crate) log_keys: Vec<(u8, u64, u64)>,
    pub(crate) log_nested: Vec<bool>,
    pub(crate) service_filter: String,
    pub(crate) errors_only: bool,
    pub(crate) select_open: bool,
    pub(crate) copied_until: Option<Instant>,
    pub(crate) services_h: f32,
    pub(crate) drag: Option<(f32, f32)>,
    pub(crate) tip: Option<Tip>,
    pub(crate) tip_gen: u64,
    pub(crate) issues: std::collections::HashMap<String, Value>,
    pub(crate) root_focus: gpui::FocusHandle,
    pub(crate) focus_pending: bool,
    pub(crate) pop_hover: Option<String>,
    sb_seen: [bool; 4],
    sb_key: (crate::dialogs::Dialog, bool, String, bool),
    sb_settle: u8,
    pub(crate) dialog_scroll: gpui::ScrollHandle,
    pub(crate) form_scroll: gpui::ScrollHandle,
    pub(crate) log_focus: gpui::FocusHandle,
    pub(crate) sel: Option<(u64, u64)>,
    pub(crate) members_cache: BTreeMap<String, String>,
    pub(crate) trees_gen: u64,
    pub(crate) free_req: Option<FreeReq>,
    pub(crate) adopt_req: Option<AdoptReq>,
    adopt_pending: std::collections::HashSet<(String, String)>,
    pub(crate) dialog: crate::dialogs::Dialog,
    pub(crate) settings: crate::settings::SettingsState,
    pub(crate) vers: crate::dialogs::VersionsState,
    pub(crate) group_name: Entity<TextInput>,
    pub(crate) layout_result: String,
    pub(crate) armed_group: Option<(String, Instant)>,
}

/// Jira anahtarına benzeyen profilin üzerine gelince açılan task özeti.
/// Bekleyen "Portu boşalt" onayı.
#[derive(Clone)]
pub(crate) struct FreeReq {
    pub profile: String,
    pub service: String,
    pub port: u64,
    pub who: Vec<pist::ports::Owner>,
}

/// Seçili worktree'yi kaydetmeden önce gösterilen önizleme (kullanıcı onayı bekler).
#[derive(Clone)]
pub(crate) struct AdoptReq {
    pub profile: String,
    pub service: String,
    pub branch: String,
    pub path: String,
    pub repository: Option<String>,
}

pub(crate) struct Tip {
    pub y: f32,
    pub body: Option<Result<Value, String>>,
}

/// WebView2'nin yerel `<select>` açılır listesinin ölçülmüş görünümü (koyu tema): 1 px #616161
/// kenarlık, köşe yuvarlaması yok, 27 px satır, tek vurgulu satır (#C3C3C3 üstünde #101010 yazı).
/// Vurgu fareyi izler; fare listede değilse seçili satırda durur.
pub(crate) struct PopupColors {
    border: gpui::Hsla,
    bg: gpui::Hsla,
    text: gpui::Hsla,
    hl: gpui::Hsla,
    hl_text: gpui::Hsla,
}

fn popup_colors(p: &Palette) -> PopupColors {
    if p.bg.l < 0.5 {
        PopupColors {
            border: gpui::rgb(0x616161).into(),
            bg: p.panel,
            text: p.text,
            hl: gpui::rgb(0xC3C3C3).into(),
            hl_text: gpui::rgb(0x101010).into(),
        }
    } else {
        PopupColors {
            border: gpui::rgb(0x767676).into(),
            bg: p.panel,
            text: p.text,
            hl: gpui::rgb(0xE0E0E0).into(),
            hl_text: gpui::rgb(0x101010).into(),
        }
    }
}

pub(crate) trait NativePopup: Sized {
    fn popup_list(self, p: &Palette) -> Self;
    fn popup_item(
        self,
        p: &Palette,
        app: &PistApp,
        key: String,
        current: bool,
        cx: &mut Context<PistApp>,
    ) -> Self;
}

impl NativePopup for Stateful<Div> {
    fn popup_list(self, p: &Palette) -> Self {
        let c = popup_colors(p);
        self.occlude()
            .bg(c.bg)
            .border_1()
            .border_color(c.border)
            .text_color(c.text)
    }

    fn popup_item(
        self,
        p: &Palette,
        app: &PistApp,
        key: String,
        current: bool,
        cx: &mut Context<PistApp>,
    ) -> Self {
        let c = popup_colors(p);
        // Tek vurgulu satır: fare listedeyse fare altındaki, değilse seçili olan.
        let lit = match &app.pop_hover {
            Some(k) => *k == key,
            None => current,
        };
        self.h(px(27.))
            .flex_none()
            .px(px(14.))
            .flex()
            .items_center()
            .when(lit, |d| d.bg(c.hl).text_color(c.hl_text))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    if this.pop_hover.as_deref() != Some(key.as_str()) {
                        this.pop_hover = Some(key.clone());
                        cx.notify();
                    }
                } else if this.pop_hover.as_deref() == Some(key.as_str()) {
                    this.pop_hover = None;
                    cx.notify();
                }
            }))
    }
}

pub(crate) fn pill(p: &Palette, label: impl Into<SharedString>) -> Stateful<Div> {
    let label: SharedString = label.into();
    div()
        .id(label.clone())
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .px(px(11.))
        .py(px(5.))
        .border_1()
        .border_color(p.line)
        .rounded(px(8.))
        .bg(p.panel)
        .text_color(p.text)
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
        .hover(|d| d.border_color(p.accent))
        .child(label)
}

impl PistApp {
    pub(crate) fn new(runner: Arc<Runner>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let svc_search = cx.new(|cx| TextInput::new(cx, "Servis ara", "Servis ara"));
        let new_profile = cx.new(|cx| TextInput::new(cx, "PROJ-123", "Yeni profil adı"));
        let log_search = cx.new(|cx| TextInput::new(cx, "Ara", "Loglarda ara"));
        let mut subs = Vec::new();
        subs.push(
            cx.subscribe(&svc_search, |this, _, e: &TextInputEvent, cx| {
                if matches!(e, TextInputEvent::Changed) {
                    this.rebuild_services(cx);
                    cx.notify();
                }
            }),
        );
        subs.push(
            cx.subscribe(&log_search, |this, _, e: &TextInputEvent, cx| {
                if matches!(e, TextInputEvent::Changed) {
                    this.rebuild_logs(cx, true);
                }
            }),
        );
        subs.push(cx.subscribe_in(
            &new_profile,
            window,
            |this, input, e: &TextInputEvent, window, cx| {
                if matches!(e, TextInputEvent::Submit) {
                    this.submit_profile(input.clone(), window, cx);
                }
            },
        ));
        let group_name = cx.new(|cx| TextInput::new(cx, "essential", "Yeni grup adı"));
        subs.push(cx.subscribe_in(
            &group_name,
            window,
            |this, input, e: &TextInputEvent, window, cx| {
                if matches!(e, TextInputEvent::Submit) {
                    this.add_group(input.clone(), window, cx);
                }
            },
        ));
        let mut app = PistApp {
            runner,
            data: Data::default(),
            rendered: String::new(),
            profile: LIVE.to_owned(),
            trees: BTreeMap::new(),
            banner: None,
            refreshing: false,
            state_busy: 0,
            snap_gen: 0,
            ticks: 0,
            sections: crate::settings::load_pref("sections")
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default(),
            svc_search,
            new_profile,
            log_search,
            _subs: subs,
            svc_rows: Vec::new(),
            svc_scroll: UniformListScrollHandle::new(),
            confirm_delete: None,
            lines: VecDeque::new(),
            last_seq: 0,
            visible: Vec::new(),
            log_rows: Vec::new(),
            expanded: HashSet::new(),
            log_state: {
                let s = ListState::new(0, ListAlignment::Top, px(400.));
                s.set_follow_mode(FollowMode::Tail);
                s
            },
            log_keys: Vec::new(),
            log_nested: Vec::new(),
            service_filter: String::new(),
            errors_only: false,
            select_open: false,
            copied_until: None,
            services_h: crate::settings::load_pref("split")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            drag: None,
            tip: None,
            tip_gen: 0,
            issues: Default::default(),
            root_focus: cx.focus_handle(),
            focus_pending: false,
            pop_hover: None,
            sb_seen: [false; 4],
            sb_key: (crate::dialogs::Dialog::None, false, String::new(), false),
            sb_settle: 0,
            dialog_scroll: gpui::ScrollHandle::new(),
            form_scroll: gpui::ScrollHandle::new(),
            log_focus: cx.focus_handle(),
            sel: None,
            members_cache: BTreeMap::new(),
            trees_gen: 0,
            free_req: None,
            adopt_req: None,
            adopt_pending: Default::default(),
            dialog: crate::dialogs::Dialog::None,
            settings: crate::settings::SettingsState::new(cx),
            vers: Default::default(),
            group_name,
            layout_result: String::new(),
            armed_group: None,
        };
        window.focus(&app.root_focus, cx);
        app.refresh(cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(600))
                    .await;
                if this.update(cx, |t, cx| t.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        app
    }

    fn submit_profile(
        &mut self,
        input: Entity<TextInput>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = input.read(cx).text().trim().to_owned();
        if name.is_empty() {
            return;
        }
        input.update(cx, |i, cx| i.set_text("", window, cx));
        if self.data.profiles.contains_key(&name) {
            self.select_profile(name, cx);
            return;
        }
        // Profil, kayıt doğrulanınca seçilir; hata olursa seçili profil değişmez.
        let ticket = state_ticket();
        let wanted = name.clone();
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        state_turn(ticket, || ui_api::save_profile(name, BTreeMap::new()))
                    })
                    .await;
            let _ = this.update(cx, |t, cx| {
                match result {
                    Ok(()) => {
                        t.data.profiles.insert(wanted.clone(), BTreeMap::new());
                        t.select_profile(wanted, cx);
                    }
                    Err(e) => t.banner = Some(e),
                }
                t.rendered.clear();
                t.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    // ---- veri ----
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        if self.ticks.is_multiple_of(8) {
            self.load_trees(cx);
        }
        self.ticks += 1;
        if self.copied_until.is_some_and(|t| t <= Instant::now()) {
            self.copied_until = None;
            cx.notify();
        }
        if self
            .confirm_delete
            .is_some_and(|t| t.elapsed() > Duration::from_secs(3))
        {
            self.confirm_delete = None;
            cx.notify();
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        let generation = self.snap_gen;
        let runner = self.runner.clone();
        let after = self.last_seq;
        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move { (ui_api::snapshot(&runner), ui_api::lines(&runner, after)) })
                .await;
            let _ = this.update(cx, |t, cx| t.apply(fetched.0, fetched.1, generation, cx));
        })
        .detach();
    }

    fn apply(
        &mut self,
        snap: Result<Value, String>,
        added: Vec<Line>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        self.refreshing = false;
        let stale = generation != self.snap_gen;
        match snap {
            _ if stale => {
                // Bu yoklama bir durum değişikliğinden önce başladı: sonucu eski olabilir.
                self.rendered.clear();
            }
            Ok(v) => {
                let json = v.to_string();
                if json != self.rendered {
                    let mut next = Data::parse(&v);
                    if self.state_busy > 0 {
                        next.profiles = self.data.profiles.clone();
                    }
                    if next.error != self.data.error {
                        self.banner = next.error.clone();
                    }
                    self.rendered = json;
                    self.data = next;
                    self.rebuild_services(cx);
                    if !self.service_filter.is_empty()
                        && !self
                            .data
                            .services
                            .iter()
                            .any(|s| s.name == self.service_filter && self.shown(&s.name))
                    {
                        self.service_filter.clear();
                        self.rebuild_logs(cx, true);
                    }
                    cx.notify();
                }
            }
            Err(e) => {
                self.banner = Some(e);
                cx.notify();
            }
        }
        if let Some(last) = added.last() {
            self.last_seq = last.seq;
            for l in added {
                self.lines.push_back(LogLine {
                    seq: l.seq,
                    service: l.service,
                    level: l.level,
                    text: l.text,
                });
            }
            while self.lines.len() > LOG_BUFFER {
                self.lines.pop_front();
            }
            self.rebuild_logs(cx, false);
        }
        if stale {
            self.refresh(cx);
        }
    }

    pub(crate) fn load_trees(&mut self, cx: &mut Context<Self>) {
        if self.profile == LIVE {
            return;
        }
        let wanted = self.profile.clone();
        self.trees_gen += 1;
        let generation = self.trees_gen;
        cx.spawn(async move |this, cx| {
            let name = wanted.clone();
            let result = cx
                .background_executor()
                .spawn(async move { ui_api::worktrees(name) })
                .await;
            let _ = this.update(cx, |t, cx| {
                if t.profile != wanted || t.trees_gen != generation {
                    return;
                }
                match result {
                    Ok(map) => {
                        let found = parse_trees(map);
                        if found != t.trees {
                            t.trees = found;
                            t.rebuild_services(cx);
                            cx.notify();
                        }
                    }
                    Err(e) => {
                        t.banner = Some(e);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// İşi arka planda çalıştırır; hata afişe düşer, ardından anlık yenilenir.
    pub(crate) fn run_bg(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        self.run_bg_done(cx, work, false);
    }

    fn run_bg_done(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<(), String> + Send + 'static,
        state_job: bool,
    ) {
        self.snap_gen += 1;
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update(cx, |t, cx| {
                t.snap_gen += 1;
                if state_job {
                    t.state_busy = t.state_busy.saturating_sub(1);
                }
                if let Err(e) = result {
                    t.banner = Some(e);
                    cx.notify();
                }
                t.rendered.clear();
                t.refresh(cx);
                t.load_trees(cx);
            });
        })
        .detach();
    }

    /// Durum değiştiren işi sıraya koyar; `then` yalnız `save` başarılıysa ve aynı sırada
    /// (başka bir kayıt araya girmeden) çalışır.
    pub(crate) fn run_state(
        &mut self,
        cx: &mut Context<Self>,
        save: impl FnOnce() -> Result<(), String> + Send + 'static,
        then: Option<Box<dyn FnOnce() -> Result<(), String> + Send>>,
    ) {
        let ticket = state_ticket();
        self.state_busy += 1;
        self.run_bg_done(
            cx,
            move || {
                state_turn(ticket, move || {
                    save()?;
                    then.map_or(Ok(()), |f| f())
                })
            },
            true,
        );
    }

    // ---- profil mantığı (app.js ile aynı kurallar) ----
    /// "Worktree doğrula": önce yalnız-okuma önizleme; yazma yalnız onaydan sonra.
    fn inspect_adoption(&mut self, profile: String, service: String, cx: &mut Context<Self>) {
        let key = (profile.clone(), service.clone());
        if !self.adopt_pending.insert(key.clone()) {
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (p, s) = (profile.clone(), service.clone());
            let result = cx
                .background_executor()
                .spawn(async move { ui_api::inspect_worktree_adoption(p, s) })
                .await;
            let _ = this.update(cx, |t, cx| {
                t.adopt_pending.remove(&key);
                match result {
                    Ok(c) => {
                        let text = |k: &str| c.get(k).and_then(Value::as_str).map(str::to_owned);
                        let same = text("profile").as_deref() == Some(profile.as_str())
                            && text("service").as_deref() == Some(service.as_str());
                        let skip = c.get("skip").is_some_and(|v| !v.is_null());
                        // Seçim bu arada değiştiyse (profil/kaynak) önizleme açılmaz.
                        let current = t.profile == profile
                            && t.members().get(&service).map(String::as_str) == Some("feature");
                        if let (true, false, true, Some(branch), Some(path)) =
                            (same, skip, current, text("branch"), text("path"))
                            && !branch.is_empty()
                            && !path.is_empty()
                        {
                            t.adopt_req = Some(AdoptReq {
                                profile,
                                service,
                                branch,
                                path,
                                repository: text("repository"),
                            });
                            t.dialog = crate::dialogs::Dialog::Adopt;
                        }
                    }
                    Err(e) => t.banner = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Önizleme açıkken seçim değiştiyse (profil, kaynak) iptal eder.
    pub(crate) fn adopt_still_valid(&self) -> bool {
        self.adopt_req.as_ref().is_some_and(|r| {
            self.profile == r.profile
                && self.members().get(&r.service).map(String::as_str) == Some("feature")
        })
    }

    pub(crate) fn members(&self) -> BTreeMap<String, String> {
        if let Some(m) = self.data.profiles.get(&self.profile) {
            return m.clone();
        }
        if self.profile == LIVE {
            self.data
                .services
                .iter()
                .map(|s| (s.name.clone(), "live".to_owned()))
                .collect()
        } else {
            BTreeMap::new()
        }
    }

    pub(crate) fn in_profile(set: &BTreeMap<String, String>, name: &str) -> bool {
        set.get(name).is_some_and(|s| s != "off")
    }

    pub(crate) fn is_hidden(&self, name: &str) -> bool {
        self.data.hidden.iter().any(|h| h == name)
    }

    pub(crate) fn shown(&self, name: &str) -> bool {
        !self.is_hidden(name) || busy(self.data.status.get(name))
    }

    pub(crate) fn selected(&self) -> Vec<String> {
        let set = self.members();
        self.data
            .services
            .iter()
            .map(|s| s.name.clone())
            .filter(|n| Self::in_profile(&set, n) && !self.is_hidden(n))
            .collect()
    }

    fn save_members(
        &mut self,
        services: BTreeMap<String, String>,
        target: String,
        cx: &mut Context<Self>,
    ) {
        let typed: BTreeMap<String, Source> = services
            .into_iter()
            .map(|(k, v)| {
                let src = match v.as_str() {
                    "feature" => Source::Feature,
                    "off" => Source::Off,
                    _ => Source::Live,
                };
                (k, src)
            })
            .collect();
        self.data.profiles.insert(
            target.clone(),
            typed
                .iter()
                .map(|(k, v)| {
                    let s = match v {
                        Source::Feature => "feature",
                        Source::Off => "off",
                        Source::Live => "live",
                    };
                    (k.clone(), s.to_owned())
                })
                .collect(),
        );
        self.rebuild_services(cx);
        self.run_state(cx, move || ui_api::save_profile(target, typed), None);
    }

    fn matches_selection(
        status: Option<&data::Status>,
        source: &str,
        profile: &str,
        version: Option<&str>,
        branch: Option<&str>,
    ) -> bool {
        let Some(st) = status.filter(|s| busy(Some(s))) else {
            return false;
        };
        if st.source != source {
            return false;
        }
        if source == "live" {
            return st.version.as_deref().unwrap_or("") == version.unwrap_or("");
        }
        st.profile == profile
            && (branch.is_none() || st.branch.is_none() || st.branch.as_deref() == branch)
    }

    fn start_many(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        let runner = self.runner.clone();
        let profile = self.profile.clone();
        let set = self.members();
        let todo: Vec<String> = names
            .into_iter()
            .filter(|n| {
                let source = if set.get(n).is_some_and(|s| s == "feature") {
                    "feature"
                } else {
                    "live"
                };
                let branch = self.trees.get(n).and_then(|t| t.branch.as_deref());
                !Self::matches_selection(
                    self.data.status.get(n),
                    source,
                    &profile,
                    self.data.live.get(n).map(String::as_str),
                    branch,
                )
            })
            .collect();
        self.run_state(
            cx,
            || Ok(()),
            Some(Box::new(move || {
                let mut failed = None;
                for name in todo {
                    if let Err(e) = ui_api::start(&runner, profile.clone(), name) {
                        failed = Some(e);
                    }
                }
                failed.map_or(Ok(()), Err)
            })),
        );
    }

    fn stop_many(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        let runner = self.runner.clone();
        self.run_bg(cx, move || {
            for name in names {
                ui_api::stop(&runner, name);
            }
            Ok(())
        });
    }

    // ---- servis listesi ----
    pub(crate) fn rebuild_services(&mut self, cx: &App) {
        self.members_cache = self.members();
        let query = self.svc_search.read(cx).text().trim().to_lowercase();
        let d = &self.data;
        let mut rows: Vec<SvcRow> = Vec::new();
        let found: Vec<usize> = (0..d.services.len())
            .filter(|&i| {
                self.shown(&d.services[i].name)
                    && d.services[i].name.to_lowercase().contains(&query)
            })
            .collect();
        let hidden = d.services.iter().filter(|s| !self.shown(&s.name)).count();
        let open_for = |key: &str, default: bool| {
            !query.is_empty() || self.sections.get(key).copied().unwrap_or(default)
        };
        let groups: Vec<(&String, &Vec<String>)> = if self.profile == LIVE {
            d.groups.iter().collect()
        } else {
            Vec::new()
        };
        if !groups.is_empty() {
            for (group, names) in &groups {
                let inside: Vec<usize> = found
                    .iter()
                    .copied()
                    .filter(|&i| names.contains(&d.services[i].name))
                    .collect();
                if !query.is_empty() && inside.is_empty() {
                    continue;
                }
                let all: Vec<String> = d
                    .services
                    .iter()
                    .filter(|s| names.contains(&s.name) && !self.is_hidden(&s.name))
                    .map(|s| s.name.clone())
                    .collect();
                let running: Vec<String> = names
                    .iter()
                    .filter(|n| busy(d.status.get(*n)))
                    .cloned()
                    .collect();
                let key = format!("group:{group}");
                let open = open_for(&key, true);
                rows.push(SvcRow::Group {
                    key,
                    label: (*group).clone(),
                    count: inside.len(),
                    open,
                    names: (*names).clone(),
                    all,
                    running,
                    buttons: true,
                });
                if open {
                    rows.extend(inside.into_iter().map(SvcRow::Service));
                }
            }
            let rest: Vec<usize> = found
                .iter()
                .copied()
                .filter(|&i| !groups.iter().any(|(_, n)| n.contains(&d.services[i].name)))
                .collect();
            if !rest.is_empty() {
                let open = open_for("rest", true);
                rows.push(SvcRow::Group {
                    key: "rest".into(),
                    label: "Grupsuz".into(),
                    count: rest.len(),
                    open,
                    names: vec![],
                    all: vec![],
                    running: vec![],
                    buttons: false,
                });
                if open {
                    rows.extend(rest.into_iter().map(SvcRow::Service));
                }
            }
        } else {
            let set = self.members();
            let top = |i: usize| {
                Self::in_profile(&set, &d.services[i].name)
                    || busy(d.status.get(&d.services[i].name))
            };
            let (chosen, others): (Vec<usize>, Vec<usize>) =
                found.iter().copied().partition(|&i| top(i));
            rows.extend(chosen.into_iter().map(SvcRow::Service));
            if self.profile != LIVE {
                let libs: Vec<String> = self
                    .trees
                    .iter()
                    .filter(|(n, t)| {
                        (t.found || t.blocked.is_some())
                            && !d.services.iter().any(|s| &s.name == *n)
                    })
                    .map(|(n, _)| n.clone())
                    .collect();
                if !libs.is_empty() {
                    rows.push(SvcRow::LibHeader);
                    rows.extend(libs.into_iter().map(SvcRow::Lib));
                }
            }
            if !others.is_empty() {
                let open = open_for("others", false);
                rows.push(SvcRow::Group {
                    key: "others".into(),
                    label: "Diğer servisler".into(),
                    count: others.len(),
                    open,
                    names: vec![],
                    all: vec![],
                    running: vec![],
                    buttons: false,
                });
                if open {
                    rows.extend(others.into_iter().map(SvcRow::Service));
                }
            }
        }
        if hidden > 0 {
            rows.push(SvcRow::HiddenNote(hidden));
        }
        self.svc_rows = rows;
    }

    fn select_profile(&mut self, name: String, cx: &mut Context<Self>) {
        self.profile = name;
        self.trees.clear();
        self.confirm_delete = None;
        self.rebuild_services(cx);
        self.load_trees(cx);
        cx.notify();
    }

    // ---- loglar ----
    fn rebuild_logs(&mut self, cx: &mut Context<Self>, reset: bool) {
        let query = self.log_search.read(cx).text().to_lowercase();
        let filter = Filter {
            service: &self.service_filter,
            query_lower: &query,
            errors_only: self.errors_only,
        };
        let mut visible: Vec<LogLine> = self
            .lines
            .iter()
            .filter(|l| data::visible(l, &filter))
            .cloned()
            .collect();
        if visible.len() > LOG_RENDER_LIMIT {
            visible.drain(..visible.len() - LOG_RENDER_LIMIT);
        }
        self.visible = visible;
        let oldest = self.lines.front().map_or(u64::MAX, |l| l.seq);
        self.expanded.retain(|s| *s >= oldest);
        self.relayout_logs(!query.is_empty(), reset, cx);
    }

    /// `visible` satırlarından görünür satırları kurar. Liste yalnız değişen sondaki satırları yeniden
    /// ölçer: kullanıcı yukarıdaysa konum korunur, en alttaysa yeni satırlar izlenir.
    pub(crate) fn relayout_logs(&mut self, searching: bool, reset: bool, cx: &mut Context<Self>) {
        let rows = data::build_rows(&self.visible, searching, &self.expanded);
        let mut keys = Vec::with_capacity(rows.len());
        let mut nested = Vec::with_capacity(rows.len());
        let mut inside = 0usize;
        for r in &rows {
            match r {
                LogRow::Group { start, end, open } => {
                    keys.push((
                        1u8,
                        self.visible[*start].seq,
                        self.visible[*end - 1].seq * 2 + u64::from(*open),
                    ));
                    nested.push(false);
                    inside = if *open { end - start } else { 0 };
                }
                LogRow::Line(i) => {
                    keys.push((0u8, self.visible[*i].seq, 0));
                    nested.push(inside > 0);
                    inside = inside.saturating_sub(1);
                }
            }
        }
        let old = std::mem::replace(&mut self.log_keys, keys);
        let new_len = self.log_keys.len();
        let same_head = !old.is_empty() && old.first() == self.log_keys.first();
        if reset || !same_head {
            self.log_state.reset(new_len);
            self.log_state.set_follow_mode(FollowMode::Tail);
        } else {
            let common = old
                .iter()
                .zip(&self.log_keys)
                .take_while(|(a, b)| a == b)
                .count();
            if common < old.len() || new_len != old.len() {
                self.log_state.splice(common..old.len(), new_len - common);
            }
        }
        self.log_rows = rows;
        self.log_nested = nested;
        cx.notify();
    }

    /// Listenin kaydırılabilir olup olmadığı (çubuk 15 px genişlik ayırır).
    fn scrollable(&self, which: Sb) -> bool {
        match which {
            Sb::Log => f32::from(self.log_state.max_offset_for_scrollbar().y) > 1.0,
            Sb::Svc => f32::from(self.svc_scroll.0.borrow().base_handle.max_offset().y) > 1.0,
            Sb::Dialog => f32::from(self.dialog_scroll.max_offset().y) > 1.0,
            Sb::Form => f32::from(self.form_scroll.max_offset().y) > 1.0,
        }
    }

    /// Sağ kenarda kaydırma çubuğu: sürükleme ve tıklayarak atlama. `log`: log listesi, değilse servis listesi.
    pub(crate) fn scrollbar(
        &self,
        which: Sb,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let handle_metrics = |h: &gpui::ScrollHandle| {
            let b = h.bounds();
            (
                -f32::from(h.offset().y),
                f32::from(h.max_offset().y),
                f32::from(b.size.height),
                f32::from(b.origin.y),
            )
        };
        let (scrolled, max, view_h, top) = match which {
            Sb::Log => {
                let s = &self.log_state;
                let b = s.viewport_bounds();
                (
                    -f32::from(s.scroll_px_offset_for_scrollbar().y),
                    f32::from(s.max_offset_for_scrollbar().y),
                    f32::from(b.size.height),
                    f32::from(b.origin.y),
                )
            }
            Sb::Svc => handle_metrics(&self.svc_scroll.0.borrow().base_handle),
            Sb::Dialog => handle_metrics(&self.dialog_scroll),
            Sb::Form => handle_metrics(&self.form_scroll),
        };
        if max <= 1.0 || view_h <= 0.0 {
            return None;
        }
        // Chromium'un Windows kaydırma çubuğu (15 px, oklu).
        let dark = p.bg.l < 0.5;
        let (track, thumb, arrow): (gpui::Hsla, gpui::Hsla, gpui::Hsla) = if dark {
            (
                gpui::rgb(0x2C2C2C).into(),
                gpui::rgb(0x9F9F9F).into(),
                gpui::rgb(0xA0A0A0).into(),
            )
        } else {
            (
                gpui::rgb(0xF1F1F1).into(),
                gpui::rgb(0xC1C1C1).into(),
                gpui::rgb(0x505050).into(),
            )
        };
        let thumb_h = (view_h / (view_h + max)).clamp(0.08, 1.0);
        let thumb_top = (scrolled / max).clamp(0.0, 1.0) * (1.0 - thumb_h);
        let jump = move |this: &mut PistApp, y: f32| {
            let frac = (((y - top) / view_h) - thumb_h / 2.0) / (1.0 - thumb_h).max(0.01);
            let target = frac.clamp(0.0, 1.0) * max;
            match which {
                Sb::Log => this
                    .log_state
                    .set_offset_from_scrollbar(gpui::point(px(0.), px(-target))),
                Sb::Svc => this
                    .svc_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(gpui::point(px(0.), px(-target))),
                Sb::Dialog => this
                    .dialog_scroll
                    .set_offset(gpui::point(px(0.), px(-target))),
                Sb::Form => this
                    .form_scroll
                    .set_offset(gpui::point(px(0.), px(-target))),
            }
        };
        Some(
            div()
                .id(match which {
                    Sb::Log => "log-scrollbar",
                    Sb::Svc => "svc-scrollbar",
                    Sb::Dialog => "dialog-scrollbar",
                    Sb::Form => "form-scrollbar",
                })
                .absolute()
                .right_0()
                .top_0()
                .bottom_0()
                .w(px(15.))
                .bg(track)
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        jump(this, f32::from(ev.position.y));
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                    if ev.dragging() {
                        jump(this, f32::from(ev.position.y));
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .w_full()
                        .h(px(15.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(7.))
                        .text_color(arrow)
                        .child("▲"),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(0.))
                        .w_full()
                        .h(px(15.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(7.))
                        .text_color(arrow)
                        .child("▼"),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(15.))
                        .bottom(px(15.))
                        .left(px(2.))
                        .w(px(11.))
                        .child(
                            div()
                                .absolute()
                                .w_full()
                                .top(gpui::relative(thumb_top))
                                .h(gpui::relative(thumb_h))
                                .bg(thumb),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Log panelinde klavye: Yukarı/Aşağı (Shift ile genişlet) seçer, Ctrl+A tümünü, Ctrl+C kopyalar,
    /// Esc seçimi kaldırır. Seçim kararlı seq değerleriyle tutulur.
    fn log_key(&mut self, ev: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        let ctrl = ev.keystroke.modifiers.control;
        let shift = ev.keystroke.modifiers.shift;
        if self.visible.is_empty() {
            return;
        }
        match key {
            "a" if ctrl => {
                self.sel = Some((
                    self.visible[0].seq,
                    self.visible[self.visible.len() - 1].seq,
                ));
            }
            "c" if ctrl => {
                if let Some((a, b)) = self.sel {
                    let (lo, hi) = (a.min(b), a.max(b));
                    let picked: Vec<LogLine> = self
                        .visible
                        .iter()
                        .filter(|l| l.seq >= lo && l.seq <= hi)
                        .cloned()
                        .collect();
                    if !picked.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(data::copy_text(&picked)));
                    }
                }
                return;
            }
            "escape" => self.sel = None,
            "up" | "down" | "pageup" | "pagedown" => {
                let step: isize = match key {
                    "up" => -1,
                    "down" => 1,
                    "pageup" => -20,
                    _ => 20,
                };
                let head = self
                    .sel
                    .map_or(self.visible[self.visible.len() - 1].seq, |(_, h)| h);
                let at = self
                    .visible
                    .partition_point(|l| l.seq < head)
                    .min(self.visible.len() - 1);
                let to = (at as isize + step).clamp(0, self.visible.len() as isize - 1) as usize;
                let seq = self.visible[to].seq;
                self.sel = Some(match (shift, self.sel) {
                    (true, Some((a, _))) => (a, seq),
                    _ => (seq, seq),
                });
                // Seçili satırı görünür tut.
                if let Some(row) = self
                    .log_rows
                    .iter()
                    .position(|r| matches!(r, LogRow::Line(i) if self.visible[*i].seq == seq))
                {
                    self.log_state.scroll_to_reveal_item(row);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn hover_issue(&mut self, key: &str, hovered: bool, y: f32, cx: &mut Context<Self>) {
        self.tip_gen += 1;
        if !hovered {
            if self.tip.take().is_some() {
                cx.notify();
            }
            return;
        }
        let bytes = key.as_bytes();
        let valid = key.split_once('-').is_some_and(|(a, n)| {
            !n.is_empty()
                && n.bytes().all(|c| c.is_ascii_digit())
                && a.len() >= 2
                && a.as_bytes()[0].is_ascii_uppercase()
                && a.bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        }) && !bytes.is_empty();
        if !valid {
            return;
        }
        let (generation, key) = (self.tip_gen, key.to_owned());
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let cached = this.update(cx, |t, cx| {
                if t.tip_gen != generation {
                    return None;
                }
                let hit = t.issues.get(&key).cloned();
                t.tip = Some(Tip {
                    y: y - 12.0,
                    body: hit.clone().map(Ok),
                });
                cx.notify();
                Some(hit)
            });
            let Ok(Some(hit)) = cached else { return };
            if hit.is_some() {
                return;
            }
            let k = key.clone();
            let result = cx
                .background_executor()
                .spawn(async move { ui_api::jira_issue(k) })
                .await;
            let _ = this.update(cx, |t, cx| {
                if t.tip_gen != generation {
                    return;
                }
                if let Ok(v) = &result {
                    t.issues.insert(key, v.clone());
                }
                if let Some(tip) = t.tip.as_mut() {
                    tip.body = Some(result);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn tip_view(&self, p: &Palette) -> Option<gpui::AnyElement> {
        let tip = self.tip.as_ref()?;
        let body =
            match &tip.body {
                None => div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child("Yükleniyor…")
                    .into_any_element(),
                Some(Err(e)) => div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(e.clone())
                    .into_any_element(),
                Some(Ok(v)) => {
                    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                    let meta = ["type", "status", "priority", "assignee"]
                        .iter()
                        .map(|k| s(k))
                        .filter(|x| !x.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ");
                    let summary = if s("summary").is_empty() {
                        s("key")
                    } else {
                        s("summary")
                    };
                    let stale = v.get("stale").and_then(Value::as_bool).unwrap_or(false);
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(div().font_weight(FontWeight::BOLD).child(summary))
                        .child(div().text_size(px(12.)).text_color(p.muted).child(
                            if meta.is_empty() {
                                "—".to_owned()
                            } else {
                                meta
                            },
                        ))
                        .when(stale, |d| {
                            d.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.muted)
                                    .child("Eski kayıt: Jira'ya ulaşılamadı."),
                            )
                        })
                        .into_any_element()
                }
            };
        Some(
            div()
                .absolute()
                .left(px(218.))
                .top(px(tip.y))
                .max_w(px(380.))
                .px(px(10.))
                .py(px(8.))
                .bg(p.panel)
                .border_1()
                .border_color(p.line)
                .rounded(px(8.))
                .shadow_md()
                .child(body)
                .into_any_element(),
        )
    }

    fn set_service_filter(&mut self, name: String, cx: &mut Context<Self>) {
        self.service_filter = name;
        self.select_open = false;
        self.rebuild_logs(cx, true);
    }
}

impl Render for PistApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        trace_first_frame(window);
        // Kaydırma çubuğu ölçüsü ilk çizimden sonra bilinir: değişirse bir kare daha çiz.
        let seen = [
            self.scrollable(Sb::Svc),
            self.scrollable(Sb::Log),
            self.scrollable(Sb::Dialog),
            self.scrollable(Sb::Form),
        ];
        if !(self.select_open || self.vers.open.is_some() || self.settings.select_open.is_some()) {
            self.pop_hover = None;
        }
        if self.dialog == crate::dialogs::Dialog::Adopt && !self.adopt_still_valid() {
            self.dialog = crate::dialogs::Dialog::None;
            self.adopt_req = None;
        }
        let key = (
            self.dialog,
            self.settings.form_view,
            self.settings.target.clone(),
            self.settings.form.is_some(),
        );
        if key != self.sb_key {
            self.sb_key = key;
            self.sb_settle = 3;
        }
        if seen != self.sb_seen {
            self.sb_seen = seen;
            cx.notify();
        }
        if self.sb_settle > 0 {
            self.sb_settle -= 1;
            let this = cx.entity();
            window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
        }
        if std::mem::take(&mut self.focus_pending) {
            let input = self.group_name.clone();
            let handle = input.read(cx).focus_handle_clone();
            window.focus(&handle, cx);
        }
        let p = Palette::of(window);
        let profile = self.profile.clone();
        let live = profile == LIVE;
        let count = self.selected().len();
        let names: Vec<String> = {
            let mut v = vec![LIVE.to_owned()];
            v.extend(
                self.data
                    .profiles
                    .keys()
                    .filter(|k| k.as_str() != LIVE)
                    .cloned(),
            );
            if !v.contains(&profile) {
                v.push(profile.clone());
            }
            v
        };
        let can_delete = !live && self.data.profiles.contains_key(&profile);
        let height = f32::from(window.viewport_size().height);
        let services_h = if self.services_h > 0.0 {
            self.services_h
        } else {
            (height * 0.48).max(90.0)
        };
        let services_h = services_h.clamp(90.0, (height - 220.0).max(90.0));

        let sidebar = div()
            .w(px(210.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(10.))
            .py(px(14.))
            .border_r_1()
            .border_color(p.line)
            .bg(p.panel)
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .px(px(8.))
                    .pb(px(12.))
                    .child("pist"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .px(px(8.))
                    .py(px(4.))
                    .mt(px(3.))
                    .child("Profiller"),
            )
            .child(
                div()
                    .id("profile-list")
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .children(names.into_iter().map(|name| {
                        let active = name == profile;
                        let label = if name == LIVE {
                            "Canlı".to_owned()
                        } else {
                            name.clone()
                        };
                        div()
                            .id(SharedString::from(format!("profile:{name}")))
                            .px(px(11.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .tab_index(0)
                            .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                            .when(active, |d| {
                                d.bg(p.accent_soft)
                                    .text_color(p.accent)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .hover(|d| d.border_color(p.accent))
                            .child(label)
                            .on_hover({
                                let key = name.clone();
                                cx.listener(move |this, hovered: &bool, window, cx| {
                                    this.hover_issue(
                                        &key,
                                        *hovered,
                                        f32::from(window.mouse_position().y),
                                        cx,
                                    )
                                })
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_profile(name.clone(), cx)
                            }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .pt(px(7.))
                    .child(div().flex_1().min_w(px(0.)).child(self.new_profile.clone()))
                    .child(pill(&p, "+").on_click(cx.listener(|this, _, window, cx| {
                        let input = this.new_profile.clone();
                        this.submit_profile(input, window, cx);
                    }))),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("open-versions")
                    .mb(px(2.))
                    .px(px(11.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                    .child("Canlı sürümler")
                    .on_click(cx.listener(|this, _, _, cx| this.open_versions(None, cx))),
            )
            .child(
                div()
                    .id("open-settings")
                    .px(px(11.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                    .child("Ayarlar")
                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
            );

        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.line)
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .child(if live {
                        "Canlı".to_owned()
                    } else {
                        profile.clone()
                    }),
            )
            .child(div().w(px(182.)).child(self.svc_search.clone()))
            .child(
                div()
                    .id("open-layout")
                    .px(px(11.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                    .child("Grupla / gizle")
                    .on_click(cx.listener(|this, _, _, cx| this.open_layout(cx))),
            )
            .child(div().flex_1())
            .when(can_delete, |d| {
                let armed = self.confirm_delete.is_some();
                d.child(
                    div()
                        .id("delete-profile")
                        .px(px(11.))
                        .py(px(5.))
                        .text_color(p.bad)
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                        .child(if armed { "Emin misin?" } else { "Profili sil" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.confirm_delete.is_none() {
                                this.confirm_delete = Some(Instant::now());
                                cx.notify();
                                return;
                            }
                            this.confirm_delete = None;
                            let name = this.profile.clone();
                            this.profile = LIVE.to_owned();
                            this.run_state(cx, move || ui_api::delete_profile(name), None);
                        })),
                )
            })
            .child(
                pill(&p, "Hepsini durdur").on_click(cx.listener(|this, _, _, cx| {
                    let all: Vec<String> = this.data.status.keys().cloned().collect();
                    this.stop_many(all, cx);
                })),
            )
            .child(
                div()
                    .id("start-all")
                    .px(px(11.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.accent)
                    .bg(p.accent)
                    .text_color(p.on_accent)
                    .when(count == 0, |d| d.opacity(0.5))
                    .when(count > 0, |d| {
                        d.cursor_pointer()
                            .tab_index(0)
                            .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                    })
                    .child(format!("Seçilenleri başlat ({count})"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let sel = this.selected();
                        if !sel.is_empty() {
                            this.start_many(sel, cx);
                        }
                    })),
            );

        let banner = self.banner.clone().map(|b| {
            div()
                .id("banner")
                .px(px(16.))
                .py(px(8.))
                .bg(p.accent_soft)
                .text_color(p.bad)
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                .child(b)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.banner = None;
                    cx.notify();
                }))
        });

        let svc_count = self.svc_rows.len();
        let empty = self.data.services.is_empty();
        let services = if empty {
            div()
                .px(px(16.))
                .py(px(8.))
                .text_color(p.muted)
                .text_size(px(12.))
                .child("Henüz servis yok. Ayarlar'da repo yolunu yazıp Repoları tara.")
                .into_any_element()
        } else {
            uniform_list(
                "services",
                svc_count,
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    let p = Palette::of(window);
                    range
                        .map(|ix| this.service_row(ix, &p, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.svc_scroll)
            .w_full()
            .h_full()
            .into_any_element()
        };

        let split = div()
            .id("split")
            .flex_none()
            .h(px(7.))
            .border_y_1()
            .border_color(p.line)
            .bg(p.bg)
            .cursor_row_resize()
            .hover(|d| d.bg(p.accent_soft))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, _| {
                    this.drag = Some((f32::from(ev.position.y), services_h));
                }),
            );

        let log_count = self.log_rows.len();
        let view = cx.entity();
        let logs = list(self.log_state.clone(), move |ix, window, cx| {
            let p = Palette::of(window);
            view.update(cx, |this, cx| this.log_row(ix, &p, cx))
        })
        .size_full();
        let log_scroll = self.scrollable(Sb::Log);
        let logs = div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .child(
                div()
                    .size_full()
                    .pl(px(16.))
                    .pr(px(if log_scroll { 31. } else { 16. }))
                    .pt(px(4.))
                    .pb(px(12.))
                    .child(logs),
            )
            .children(self.scrollbar(Sb::Log, &p, cx));

        let at_end = self.log_state.is_following_tail();
        let filter_label = if self.service_filter.is_empty() {
            "Tüm servisler".to_owned()
        } else {
            self.service_filter.clone()
        };
        let copied = self.copied_until.is_some();
        let bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(8.))
            .child(div().font_weight(FontWeight::BOLD).child("Loglar"))
            .child(div().flex_1())
            .child(div().w(px(182.)).child(self.log_search.clone()))
            .child(
                div()
                    .relative()
                    .child(
                        pill(&p, filter_label)
                            .pl(px(16.))
                            .pr(px(8.))
                            .min_w(px(124.))
                            .flex()
                            .justify_between()
                            .items_center()
                            .gap(px(6.))
                            .child(div().text_size(px(12.)).child("˅"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.select_open = !this.select_open;
                                cx.notify();
                            })),
                    )
                    .when(self.select_open, |d| {
                        let mut items = vec![String::new()];
                        items.extend(
                            self.data
                                .services
                                .iter()
                                .filter(|s| self.shown(&s.name))
                                .map(|s| s.name.clone()),
                        );
                        d.child(
                            gpui::deferred(
                                div()
                                    .id("filter-list")
                                    .absolute()
                                    .top_full()
                                    .left_0()
                                    .w_full()
                                    .min_w(px(124.))
                                    .max_h(px((f32::from(window.viewport_size().height)
                                        - (services_h + 128.0))
                                        .clamp(120.0, 320.0)))
                                    .overflow_y_scroll()
                                    .popup_list(&p)
                                    .children(items.into_iter().map(|name| {
                                        let label = if name.is_empty() {
                                            "Tüm servisler".to_owned()
                                        } else {
                                            name.clone()
                                        };
                                        let current = name == self.service_filter;
                                        div()
                                            .id(SharedString::from(format!("filter:{name}")))
                                            .cursor_pointer()
                                            .tab_index(0)
                                            .focus_visible(|s| {
                                                s.border_1().border_color(crate::theme::FOCUS_RING)
                                            })
                                            .popup_item(&p, self, format!("f:{name}"), current, cx)
                                            .child(label)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_service_filter(name.clone(), cx)
                                            }))
                                    })),
                            )
                            .with_priority(1),
                        )
                    }),
            )
            .child(
                pill(&p, "Yalnız hata")
                    .when(self.errors_only, |d| {
                        d.bg(p.accent_soft)
                            .border_color(p.accent)
                            .text_color(p.accent)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.errors_only = !this.errors_only;
                        this.rebuild_logs(cx, true);
                    })),
            )
            .child(
                div()
                    .id("copy-logs")
                    .px(px(11.))
                    .py(px(5.))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                    .child(if copied { "Kopyalandı" } else { "Kopyala" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.visible.is_empty() {
                            return;
                        }
                        cx.write_to_clipboard(ClipboardItem::new_string(data::copy_text(
                            &this.visible,
                        )));
                        this.copied_until = Some(Instant::now() + Duration::from_millis(1500));
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("clear-logs")
                    .px(px(11.))
                    .py(px(5.))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                    .child("Temizle")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.lines.clear();
                        this.rebuild_logs(cx, true);
                    })),
            );

        let log_panel = div()
            .id("log-panel")
            .track_focus(&self.log_focus.clone().tab_stop(true))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| this.log_key(ev, cx)))
            .relative()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .bg(p.panel)
            .font_family(MONO)
            .text_size(px(12.))
            .child(div().font_family(SANS).text_size(px(14.)).child(bar))
            .child(logs)
            .when(!at_end && log_count > 0, |d| {
                d.child(
                    div()
                        .id("to-bottom")
                        .absolute()
                        .right(px(28.))
                        .bottom(px(14.))
                        .px(px(11.))
                        .py(px(5.))
                        .rounded(px(8.))
                        .bg(p.accent)
                        .text_color(p.on_accent)
                        .font_family(SANS)
                        .text_size(px(14.))
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                        .child("En alta ↓")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.log_state.set_follow_mode(FollowMode::Tail);
                            this.log_state.scroll_to_end();
                            cx.notify();
                        })),
                )
            });

        let main = div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if let Some((from, start)) = this.drag {
                    if ev.dragging() {
                        this.services_h = start + f32::from(ev.position.y) - from;
                        cx.notify();
                    } else {
                        this.drag = None;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if this.drag.take().is_some() {
                        crate::settings::save_pref("split", serde_json::json!(this.services_h));
                    }
                }),
            )
            .child(header)
            .children(banner)
            .child(
                div()
                    .relative()
                    .h(px(services_h))
                    .flex_none()
                    .child(
                        div()
                            .size_full()
                            .pl(px(16.))
                            .pr(px(if self.scrollable(Sb::Svc) { 31. } else { 16. }))
                            .py(px(8.))
                            .child(services),
                    )
                    .children(self.scrollbar(Sb::Svc, &p, cx)),
            )
            .child(split)
            .child(log_panel);

        let vs = window.viewport_size();
        let overlay = self.dialog_overlay(&p, (f32::from(vs.width), f32::from(vs.height)), cx);
        div()
            .relative()
            .size_full()
            .flex()
            .track_focus(&self.root_focus)
            .line_height(gpui::relative(1.357))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" && this.dialog != crate::dialogs::Dialog::None {
                    if this.vers.open.is_some() || this.settings.select_open.is_some() {
                        this.vers.open = None;
                        this.settings.select_open = None;
                        cx.notify();
                    } else {
                        this.close_dialog(cx);
                    }
                    window.focus(&this.root_focus, cx);
                }
            }))
            .bg(p.bg)
            .text_color(p.text)
            .font_family(SANS)
            .text_size(px(14.))
            .child(sidebar)
            .child(main)
            .children(self.tip_view(&p))
            .children(overlay)
    }
}

impl PistApp {
    fn service_row(&mut self, ix: usize, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        // CSS'teki .row: 32 px satır + 3 px alt boşluk; liste her öğeyi tam genişlikte ister.
        div()
            .w_full()
            .h(px(ROW_H))
            .child(self.service_row_inner(ix, p, cx))
            .into_any_element()
    }

    fn service_row_inner(
        &mut self,
        ix: usize,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let row = self.svc_rows[ix].clone();
        match row {
            SvcRow::HiddenNote(n) => div()
                .id("hidden-note")
                .h(px(ROW_H))
                .flex()
                .items_center()
                .px(px(10.))
                .text_color(p.muted)
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                .child(format!("{n} servis gizli · göster / düzenle"))
                .on_click(cx.listener(|this, _, _, cx| this.open_layout(cx)))
                .into_any_element(),
            SvcRow::LibHeader => div()
                .h(px(ROW_H))
                .flex()
                .items_center()
                .text_size(px(12.))
                .text_color(p.muted)
                .child("Servislerden önce build edilecek kütüphaneler")
                .into_any_element(),
            SvcRow::Lib(name) => {
                let t = self.trees.get(&name).cloned().unwrap_or_default();
                let note = t
                    .blocked
                    .clone()
                    .unwrap_or_else(|| format!("⎇ {}", t.branch.clone().unwrap_or_default()));
                self.shell(p, 0.0)
                    .child(div().w(px(18.)))
                    .child(div().w(px(9.)).h(px(9.)).rounded_full().bg(p.line))
                    .child(
                        div()
                            .w(px(240.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .truncate()
                            .child(note),
                    )
                    .into_any_element()
            }
            SvcRow::Group {
                key,
                label,
                count,
                open,
                names: _,
                all,
                running,
                buttons,
            } => {
                let toggle_key = key.clone();
                let mut d = div()
                    .id(SharedString::from(format!("grp:{key}")))
                    .h(px(ROW_H))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .id(SharedString::from(format!("tog:{key}")))
                            .px(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .tab_index(0)
                            .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                            .child(format!(
                                "{} {label} ({count})",
                                if open { "▾" } else { "▸" }
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let cur = !this.svc_search.read(cx).text().trim().is_empty()
                                    || this
                                        .sections
                                        .get(&toggle_key)
                                        .copied()
                                        .unwrap_or(toggle_key != "others");
                                this.sections.insert(toggle_key.clone(), !cur);
                                crate::settings::save_pref(
                                    "sections",
                                    serde_json::json!(this.sections),
                                );
                                this.rebuild_services(cx);
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1());
                if buttons {
                    let stop_names = running.clone();
                    let stop_off = running.is_empty();
                    let start_off = all.is_empty();
                    d = d
                        .child(
                            pill(p, "Grubu durdur")
                                .when(stop_off, |d| d.opacity(0.5))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !stop_names.is_empty() {
                                        this.stop_many(stop_names.clone(), cx);
                                    }
                                })),
                        )
                        .child(
                            pill(p, "Grubu başlat")
                                .bg(p.accent)
                                .border_color(p.accent)
                                .text_color(p.on_accent)
                                .when(start_off, |d| d.opacity(0.5))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !all.is_empty() {
                                        this.start_many(all.clone(), cx);
                                    }
                                })),
                        );
                }
                d.into_any_element()
            }
            SvcRow::Service(si) => self.service_line(si, p, cx),
        }
    }

    fn shell(&self, p: &Palette, opacity: f32) -> Div {
        let d = div()
            .w_full()
            .h(px(32.33))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .bg(p.panel)
            .border_1()
            .border_color(p.line)
            .rounded(px(8.));
        if opacity > 0.0 { d.opacity(opacity) } else { d }
    }

    fn service_line(&mut self, si: usize, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let service = self.data.services[si].clone();
        let name = service.name.clone();
        let target = self.profile.clone();
        let included = Self::in_profile(&self.members_cache, &name);
        let source = if included {
            self.members_cache
                .get(&name)
                .cloned()
                .unwrap_or_else(|| "live".into())
        } else {
            "live".to_owned()
        };
        let status = self.data.status.get(&name).cloned();
        let version = self.data.live.get(&name).cloned();
        let is_busy = busy(status.as_ref());
        let feature = included && source == "feature";
        let tree = if feature {
            self.trees.get(&name).cloned()
        } else {
            None
        };
        let runs_feature = is_busy && status.as_ref().is_some_and(|s| s.source == "feature");
        let branch = tree
            .as_ref()
            .filter(|t| t.found)
            .and_then(|t| t.branch.clone());
        let live_label = version.clone().unwrap_or_else(|| "repodaki hal".into());
        let live_view = target == LIVE;
        let pick_label = if live_view {
            live_label.clone()
        } else if source == "feature" {
            branch.clone().unwrap_or_else(|| "Feature".into())
        } else {
            format!("Canlı · {live_label}")
        };
        let blocked = tree.as_ref().and_then(|t| t.blocked.clone());
        let missing = tree.as_ref().is_some_and(|t| !t.found) && !is_busy;
        let other = is_busy
            && !Self::matches_selection(
                status.as_ref(),
                if feature { "feature" } else { "live" },
                &target,
                version.as_deref(),
                branch.as_deref(),
            );
        let mut detail = status
            .as_ref()
            .map(|s| state_label(&s.state).to_owned())
            .unwrap_or_else(|| "kapalı".into());
        if is_busy {
            let st = status.as_ref().unwrap();
            let what = if runs_feature {
                st.branch.clone().unwrap_or_else(|| "feature".into())
            } else {
                st.version.clone().unwrap_or_else(|| "repodaki hal".into())
            };
            detail.push_str(&format!(" · {what}"));
        }
        if let Some(st) = &status
            && !st.detail.is_empty()
        {
            detail.push_str(&format!(" · {}", st.detail));
        }
        if other {
            detail.push_str(" · seçimden farklı (↻ seçimle başlatır)");
        }
        if let Some(b) = &blocked {
            detail = b.clone();
        } else if missing {
            detail = format!(
                "worktree yok: {}",
                tree.as_ref().map(|t| t.dir.clone()).unwrap_or_default()
            );
        }
        let state_name = status.as_ref().map(|s| s.state.clone()).unwrap_or_default();
        let dot = match state_name.as_str() {
            "running" => p.ok,
            "preparing" | "starting" => p.warn,
            "failed" => p.bad,
            _ => p.line,
        };
        let detail_color = if state_name == "failed" {
            p.bad
        } else {
            p.muted
        };
        let dim = !included && !is_busy && !(live_view && !self.data.groups.is_empty());
        let badge: Option<String> = if runs_feature {
            status.as_ref().map(|s| s.profile.clone())
        } else if is_busy {
            Some("Canlı".into())
        } else {
            None
        };
        let free_who: Option<Vec<pist::ports::Owner>> = status
            .as_ref()
            .filter(|s| s.state == "failed" && !s.blocked_by.is_empty())
            .map(|s| s.blocked_by.clone());
        let can_adopt =
            blocked.is_some() && tree.as_ref().is_some_and(|t| t.adoption_available) && !is_busy;
        let adopt_pending = self.adopt_pending.contains(&(target.clone(), name.clone()));
        let action_label = if can_adopt {
            if adopt_pending {
                "doğrulanıyor…"
            } else {
                "Worktree doğrula"
            }
        } else if blocked.is_some() && !is_busy {
            "Doğrulama gerekli"
        } else if missing {
            "Worktree aç"
        } else if is_busy {
            "Durdur"
        } else {
            "Başlat"
        };
        let action_off = adopt_pending || (blocked.is_some() && !can_adopt && !is_busy);

        let check_fill: gpui::Hsla = if p.bg.l < 0.5 {
            gpui::rgb(0x99C8FF).into()
        } else {
            p.accent
        };
        let check_name = name.clone();
        let check_target = target.clone();
        let check = div()
            .id(SharedString::from(format!("chk:{name}")))
            .role(gpui::Role::CheckBox)
            .aria_label(format!("{name} profile dahil"))
            .aria_toggled(if included {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .w(px(18.))
            .h(px(18.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tab_index(0)
            .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
            // Chromium'un 13 px yerel onay kutusu (koyu temada açık mavi dolgu, koyu tik).
            .child(
                div()
                    .w(px(12.))
                    .h(px(12.))
                    .rounded(px(2.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(if included { check_fill } else { p.muted })
                    .bg(if included {
                        check_fill
                    } else {
                        p.bg.opacity(0.0)
                    })
                    .text_color(gpui::rgb(0x3B3B3B))
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .child(if included { "✓" } else { "" }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let mut next = this.members();
                let tree = this.trees.get(&check_name);
                if !included {
                    let src = if check_target != LIVE
                        && tree.is_some_and(|t| t.found || t.blocked.is_some())
                    {
                        "feature"
                    } else {
                        "live"
                    };
                    next.insert(check_name.clone(), src.into());
                } else if check_target == LIVE {
                    next.remove(&check_name);
                } else {
                    next.insert(check_name.clone(), "off".into());
                }
                this.save_members(next, check_target.clone(), cx);
            }));

        let name_btn = {
            let n = name.clone();
            div()
                .id(SharedString::from(format!("nm:{name}")))
                .w(px(240.))
                .flex_shrink(1.)
                .min_w(px(100.))
                .px(px(11.)) // ghost düğme: 1 px kenarlık + 10 px dolgu
                .py(px(1.))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                .child(name.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = if this.service_filter == n {
                        String::new()
                    } else {
                        n.clone()
                    };
                    this.set_service_filter(next, cx);
                }))
        };

        let pick_name = name.clone();
        let pick_target = target.clone();
        let pick_busy = is_busy;
        let pick_src = source.clone();
        let pick = div()
            .id(SharedString::from(format!("pk:{name}")))
            .w_full()
            .px(px(10.))
            .py(px(1.))
            .rounded(px(8.))
            .border_1()
            .border_color(if source == "feature" && !live_view {
                p.accent
            } else {
                p.line
            })
            .when(source == "feature" && !live_view, |d| {
                d.bg(p.accent_soft).text_color(p.accent)
            })
            .truncate()
            .cursor_pointer()
            .tab_index(0)
            .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
            .child(pick_label)
            .on_click(cx.listener(move |this, _, _, cx| {
                if pick_target == LIVE {
                    this.open_versions(Some(pick_name.clone()), cx);
                    return;
                }
                let mut next = this.members();
                next.insert(
                    pick_name.clone(),
                    if pick_src == "feature" {
                        "live".into()
                    } else {
                        "feature".into()
                    },
                );
                if pick_busy {
                    // Önce kaydet, başarılıysa seçilen kaynakla yeniden başlat.
                    let typed: BTreeMap<String, Source> = next
                        .iter()
                        .map(|(k, v)| {
                            let s = match v.as_str() {
                                "feature" => Source::Feature,
                                "off" => Source::Off,
                                _ => Source::Live,
                            };
                            (k.clone(), s)
                        })
                        .collect();
                    this.data.profiles.insert(pick_target.clone(), next);
                    this.rebuild_services(cx);
                    let runner = this.runner.clone();
                    let (profile, service) = (pick_target.clone(), pick_name.clone());
                    let target = pick_target.clone();
                    this.run_state(
                        cx,
                        move || ui_api::save_profile(target, typed),
                        Some(Box::new(move || ui_api::start(&runner, profile, service))),
                    );
                } else {
                    this.save_members(next, pick_target.clone(), cx);
                }
            }));

        let act_name = name.clone();
        let act_target = target.clone();
        let action = pill(p, action_label)
            .id(SharedString::from(format!("act:{name}")))
            .when(action_off, |d| d.opacity(0.5))
            .on_click(cx.listener(move |this, _, _, cx| {
                if action_off {
                    return;
                }
                let runner = this.runner.clone();
                let (profile, service) = (act_target.clone(), act_name.clone());
                if can_adopt {
                    this.inspect_adoption(profile, service, cx);
                } else if missing {
                    this.run_bg(cx, move || {
                        ui_api::prepare_worktree(profile, service).map(|_| ())
                    });
                } else if is_busy {
                    this.run_bg(cx, move || {
                        ui_api::stop(&runner, service);
                        Ok(())
                    });
                } else {
                    this.run_state(
                        cx,
                        || Ok(()),
                        Some(Box::new(move || ui_api::start(&runner, profile, service))),
                    );
                }
            }));
        let restart_name = name.clone();
        let restart_target = target.clone();
        let restart = pill(p, "↻")
            .id(SharedString::from(format!("rs:{name}")))
            .on_click(cx.listener(move |this, _, _, cx| {
                let runner = this.runner.clone();
                let (profile, service) = (restart_target.clone(), restart_name.clone());
                this.run_state(
                    cx,
                    || Ok(()),
                    Some(Box::new(move || ui_api::start(&runner, profile, service))),
                );
            }));
        let free = free_who.map(|who| {
            let (free_target, free_name, port) = (target.clone(), name.clone(), service.port);
            pill(p, "Portu boşalt")
                .id(SharedString::from(format!("fr:{name}")))
                .text_color(p.bad)
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Kapatılacak süreçler (pid ve ad) gösterilir; onay verilince aynıları hâlâ portu
                    // tutuyorsa kapatılır.
                    this.free_req = Some(FreeReq {
                        profile: free_target.clone(),
                        service: free_name.clone(),
                        port,
                        who: who.clone(),
                    });
                    this.dialog = crate::dialogs::Dialog::FreePort;
                    cx.notify();
                }))
        });

        let row = self
            .shell(p, if dim { 0.65 } else { 0.0 })
            .child(check)
            .child(div().w(px(9.)).h(px(9.)).flex_none().rounded_full().bg(dot))
            .child(name_btn)
            // CSS grid `1.6fr`: dolgu/kenarlık dış kutuda olmasın (flex-basis 0 yine de dolguyu sayar).
            .child(
                div()
                    .flex_basis(px(0.))
                    .flex_grow(1.6)
                    .min_w(px(90.))
                    .child(pick),
            )
            .child(
                div()
                    .w(px(48.))
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(service.port.to_string()),
            )
            .child(
                div()
                    .flex_basis(px(0.))
                    .flex_grow(1.0)
                    .min_w(px(50.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .overflow_hidden()
                    .when_some(badge, |d, b| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(6.))
                                .rounded(px(4.))
                                .text_size(px(12.))
                                .bg(p.accent_soft)
                                .text_color(p.accent)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(b),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(detail_color)
                            .truncate()
                            .child(detail),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .min_w(px(132.))
                    .justify_end()
                    .gap(px(4.))
                    .children(free)
                    .when(is_busy, |d| d.child(restart))
                    .child(action),
            )
            .when(other, |d| d.border_l_3().border_color(p.accent));
        row.into_any_element()
    }

    fn log_row(&mut self, ix: usize, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let h = px(19.2);
        let Some(row) = self.log_rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        match row {
            LogRow::Group { start, end, open } => {
                let service = self.visible[start].service.clone();
                let (first_seq, last_seq) = (self.visible[start].seq, self.visible[end - 1].seq);
                let label = format!(
                    "{} ⋯ {} framework satırı · {service}",
                    if open { "▾" } else { "▸" },
                    end - start
                );
                div()
                    .id(("grp", ix))
                    .h(h)
                    .my(px(1.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id(("grp-btn", ix))
                            .px(px(8.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .tab_index(0)
                            .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                            .text_color(if open { p.accent } else { p.muted })
                            .bg(if open { p.accent_soft } else { p.bg })
                            .hover(|d| d.text_color(p.accent))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                // Dizinler yoklama/süzgeçle kayar; grup kararlı seq aralığından bulunur.
                                let start = this.visible.partition_point(|l| l.seq < first_seq);
                                let end = this.visible.partition_point(|l| l.seq <= last_seq);
                                if start >= end {
                                    return;
                                }
                                data::toggle_group(&this.visible, start, end, &mut this.expanded);
                                let searching = !this.log_search.read(cx).text().is_empty();
                                this.relayout_logs(searching, false, cx);
                            })),
                    )
                    .into_any_element()
            }
            LogRow::Line(i) => {
                let l = &self.visible[i];
                let color: Hsla = match l.level.as_str() {
                    "ERROR" | "FATAL" => p.bad,
                    "WARN" => p.warn,
                    _ => p.text,
                };
                let nested = self.log_nested.get(ix).copied().unwrap_or(false);
                let prefix = format!("{} ", l.service);
                let plen = prefix.len();
                let full = SharedString::from(format!("{prefix}{}", l.text));
                let styled = StyledText::new(full).with_highlights([(
                    0..plen,
                    HighlightStyle {
                        color: Some(p.accent),
                        ..Default::default()
                    },
                )]);
                let svc = l.service.clone();
                let view = cx.entity();
                #[allow(clippy::single_range_in_vec_init)]
                let interactive = InteractiveText::new(("logt", ix), styled).on_click(
                    vec![0..plen],
                    move |_, _, cx| {
                        let svc = svc.clone();
                        view.update(cx, |this, cx| {
                            let next = if this.service_filter == svc {
                                String::new()
                            } else {
                                svc
                            };
                            this.set_service_filter(next, cx);
                        });
                    },
                );
                let seq = l.seq;
                let selected = self
                    .sel
                    .is_some_and(|(a, b)| seq >= a.min(b) && seq <= a.max(b));
                div()
                    .id(("log", ix))
                    .min_h(h)
                    .when(selected, |d| d.bg(p.selection))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            window.focus(&this.log_focus, cx);
                            this.sel = match (ev.modifiers.shift, this.sel) {
                                (true, Some((a, _))) => Some((a, seq)),
                                _ => Some((seq, seq)),
                            };
                            cx.notify();
                        }),
                    )
                    .when(nested, |d| {
                        d.ml(px(2.)).pl(px(7.)).border_l_2().border_color(p.line)
                    })
                    .text_color(color)
                    .when(data::is_cause(&l.text), |d| d.font_weight(FontWeight::BOLD))
                    .child(interactive)
                    .into_any_element()
            }
        }
    }
}

/// Ölçüm için: `PIST_UI_TRACE=<dosya>` verilirse ilk çerçeve sunulduğunda (render çağrısından sonraki
/// çerçeve) epoch milisaniyesi dosyaya yazılır. Sadece zaman damgası; veri veya yol yazılmaz.
fn trace_first_frame(window: &mut Window) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    let Some(path) = std::env::var_os("PIST_UI_TRACE") else {
        return;
    };
    if DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    window.on_next_frame(move |_, _| {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let _ = std::fs::write(&path, ms.to_string());
    });
}

pub fn run() -> io::Result<()> {
    let _instance = match crate::instance::acquire() {
        Ok(Some(guard)) => Some(guard),
        Ok(None) => {
            eprintln!("pist: bu PIST_HOME için başka bir pist penceresi açık; ikincisi açılmadı.");
            return Ok(());
        }
        Err(e) => {
            eprintln!("pist: pencere kilidi alınamadı: {e}");
            return Err(e);
        }
    };
    let runner = Arc::new(Runner::default());
    pist::background_update();
    if let Err(e) = pist::control::serve(runner.clone()) {
        eprintln!("pist: komut sunucusu açılamadı: {e}");
    }
    let shared = runner.clone();
    application().run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        crate::text_area::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1240.), px(800.)), cx);
        let runner = shared.clone();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(940.), px(600.))),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("pist".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| PistApp::new(runner, window, cx)),
        )
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
    pist::control::forget();
    runner.close();
    Ok(())
}

#[cfg(test)]
mod adoption_tests {
    use super::parse_trees;
    use serde_json::json;

    #[test]
    fn adoption_flag_only_when_explicitly_true() {
        let mut map = std::collections::BTreeMap::new();
        map.insert(
            "a".to_owned(),
            json!({"found": false, "blocked": "x", "adoption_available": true}),
        );
        map.insert("b".to_owned(), json!({"found": false, "blocked": "x"}));
        map.insert(
            "c".to_owned(),
            json!({"found": false, "blocked": "x", "adoption_available": "true"}),
        );
        let t = parse_trees(map);
        assert!(t["a"].adoption_available);
        assert!(!t["b"].adoption_available);
        assert!(!t["c"].adoption_available);
    }
}

/// Worktree onay penceresi: gerçek masaüstü gerekmeden, GPUI'nin test penceresinde çizilir ve sürülür.
#[cfg(test)]
mod adopt_dialog_tests {
    use super::*;
    use crate::dialogs::Dialog;
    use gpui::{TestAppContext, VisualTestContext};

    fn req() -> AdoptReq {
        AdoptReq {
            profile: "p".into(),
            service: "svc".into(),
            branch: "feature/x".into(),
            path: "does-not-exist".into(),
            repository: None,
        }
    }

    fn open(cx: &mut TestAppContext) -> (Entity<PistApp>, &mut VisualTestContext) {
        // Arka plan işi yalnız geçici bir PIST_HOME'a yazabilir.
        let dir = std::env::temp_dir().join(format!("pist-adopt-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY: bu testler yalnız bu modülde env'e dokunur ve tek iş parçacığında koşar.
        unsafe { std::env::set_var("PIST_HOME", &dir) };
        let window =
            cx.add_window(|window, cx| PistApp::new(Arc::new(Runner::default()), window, cx));
        let app = window.root(cx).unwrap();
        let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
        cx.run_until_parked();
        // İlk yoklama veriyi değiştirebilir; durumu ondan sonra kur.
        app.update(cx, |app, cx| {
            app.profile = "p".into();
            app.data.profiles.insert(
                "p".into(),
                [("svc".to_owned(), "feature".to_owned())].into(),
            );
            app.adopt_req = Some(req());
            app.dialog = Dialog::Adopt;
            cx.notify();
        });
        (app, cx)
    }

    #[gpui::test]
    fn dialog_renders_and_cancel_clears_the_request(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            assert!(a.dialog == Dialog::Adopt);
            assert!(a.adopt_still_valid());
        });
        app.update(cx, |a, cx| a.close_dialog(cx));
        app.read_with(cx, |a, _| {
            assert!(a.dialog == Dialog::None);
            assert!(a.adopt_req.is_none());
        });
    }

    #[gpui::test]
    fn changed_selection_cancels_without_writing(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        app.update(cx, |a, _| a.profile = "other".into());
        app.update(cx, |a, cx| {
            assert!(!a.adopt_still_valid());
            a.confirm_adoption(cx);
        });
        app.read_with(cx, |a, _| {
            assert!(a.dialog == Dialog::None);
            assert!(a.adopt_req.is_none());
            assert_eq!(a.state_busy, 0, "no background save may start");
        });
    }

    #[gpui::test]
    fn approval_takes_the_request_once(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        app.update(cx, |a, cx| a.confirm_adoption(cx));
        app.read_with(cx, |a, _| {
            assert!(a.dialog == Dialog::None);
            assert!(a.adopt_req.is_none());
        });
        // İkinci onay kaydı yeniden yazamaz.
        app.update(cx, |a, cx| a.confirm_adoption(cx));
        app.read_with(cx, |a, _| assert!(a.adopt_req.is_none()));
        cx.run_until_parked();
    }
}
