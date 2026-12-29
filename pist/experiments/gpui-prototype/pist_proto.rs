// Read-only GPUI prototype of Pist's service/profile list and log panel (report-only experiment).
// Built as an example of an unmodified official GPUI checkout; never part of the shipped Pist.
// Synthetic TSV fixtures only (see gen-fixture.cjs). No process, git, network or config access.
//
// Env: PIST_PROTO_FIXTURES=<dir> PIST_PROTO_SERVICES=<n> PIST_PROTO_LOGS=<n>
//      PIST_PROTO_AUTOPILOT=<samples per action>  PIST_PROTO_OUT=<result json path>
#![allow(clippy::all)]

use std::collections::HashSet;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    App, Bounds, ClipboardItem, Context, Entity, FocusHandle, KeyDownEvent, Rgba, ScrollStrategy,
    SharedString, UniformListScrollHandle, Window, WindowBounds, WindowOptions, div, prelude::*,
    px, rgb, size, uniform_list,
};
use gpui_platform::application;

const LOG_RENDER_LIMIT: usize = 3000; // same cap as ui/app.js
const ROW_H: f32 = 24.0;

const BG: u32 = 0x111318;
const PANEL: u32 = 0x181b22;
const LINE: u32 = 0x2a2f3a;
const TEXT: u32 = 0xe8eaf0;
const MUTED: u32 = 0x8b93a5;
const ACCENT: u32 = 0x60a5fa;
const ACCENT_SOFT: u32 = 0x1c2a45;
const OK: u32 = 0x4ade80;
const WARN: u32 = 0xfbbf24;
const BAD: u32 = 0xf87171;

#[derive(Clone)]
struct Svc {
    name: String,
    port: u32,
    state: &'static str, // stopped | running | starting | failed
    source: &'static str, // live | feature | off
    version: String,
    branch: String,
}
#[derive(Clone)]
struct LogLine {
    seq: u64,
    service: String,
    level: String,
    text: String,
    frame: bool,
}
#[derive(Clone)]
enum LogRow {
    Line(usize),                 // index into `visible`
    Group { first: usize, n: usize, key: u64, service: String }, // folded header
}
#[derive(Clone)]
enum SvcRow {
    Svc(usize),
    Section(usize), // "Diğer servisler (n)" toggle
}
#[derive(Clone, Copy, PartialEq)]
enum Focus { Logs, Services }

fn is_frame(t: &str) -> bool {
    // Same rule as ui/app.js FRAME
    let s = t.trim_start();
    if s.len() == t.len() { return false; }
    ["at java.", "at javax.", "at jakarta.", "at jdk.", "at sun.", "at org.springframework", "at org.apache", "at org.hibernate"]
        .iter().any(|p| s.starts_with(p)) || (s.starts_with("... ") && s[4..].chars().next().map_or(false, |c| c.is_ascii_digit()))
}

struct PistProto {
    focus: FocusHandle,
    services: Vec<Svc>,
    all_logs: Vec<LogLine>, // last 6000 like the UI buffer
    profile_feature: bool,  // false = "Canlı", true = "PROJ-123"
    svc_query: String,
    others_open: bool,
    log_query: String,
    errors_only: bool,
    focus_on: Focus,
    expanded: HashSet<u64>,
    svc_rows: Vec<SvcRow>,
    visible: Vec<LogLine>,
    log_rows: Vec<LogRow>,
    selected: usize,
    svc_scroll: UniformListScrollHandle,
    log_scroll: UniformListScrollHandle,
    status: String,
    // benchmark
    bench: Option<Bench>,
    started: Instant,
    first_frame_ms: Option<f64>,
    ready_written: bool,
    closure_ns: u128,
}

struct Bench {
    per_action: usize,
    action: usize,
    done: usize,
    t0: Instant,
    samples: Vec<Vec<f64>>,
    sync: Vec<Vec<f64>>,
    closures: Vec<Vec<f64>>,
    sync_ms: f64,
    out: String,
}
const ACTIONS: [&str; 7] = ["svc_search_toggle", "log_search_toggle", "errors_only_toggle", "log_page_down", "log_select_down", "fold_toggle", "profile_switch"];

fn read_tsv(path: &str) -> Vec<Vec<String>> {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}")).lines().map(|l| l.split('\t').map(str::to_string).collect()).collect()
}

impl PistProto {
    fn new(cx: &mut Context<Self>, started: Instant) -> Self {
        let dir = std::env::var("PIST_PROTO_FIXTURES").expect("PIST_PROTO_FIXTURES");
        let ns: usize = std::env::var("PIST_PROTO_SERVICES").ok().and_then(|v| v.parse().ok()).unwrap_or(500);
        let nl: usize = std::env::var("PIST_PROTO_LOGS").ok().and_then(|v| v.parse().ok()).unwrap_or(500);
        let services = read_tsv(&format!("{dir}/services-{ns}.tsv")).into_iter().map(|r| Svc {
            name: r[0].clone(), port: r[1].parse().unwrap(),
            state: match r[2].as_str() { "running" => "running", "starting" => "starting", "failed" => "failed", _ => "stopped" },
            source: match r[3].as_str() { "feature" => "feature", "off" => "off", _ => "live" },
            version: r[4].clone(), branch: r.get(5).cloned().unwrap_or_default(),
        }).collect();
        let mut all_logs: Vec<LogLine> = read_tsv(&format!("{dir}/logs-{nl}.tsv")).into_iter().map(|r| {
            let text = r.get(3).cloned().unwrap_or_default();
            LogLine { seq: r[0].parse().unwrap(), service: r[1].clone(), level: r[2].clone(), frame: is_frame(&text), text }
        }).collect();
        if all_logs.len() > 6000 { all_logs.drain(..all_logs.len() - 6000); }
        let bench = std::env::var("PIST_PROTO_AUTOPILOT").ok().and_then(|v| v.parse::<usize>().ok()).map(|n| Bench {
            per_action: n, action: 0, done: 0, t0: Instant::now(), samples: vec![vec![]; ACTIONS.len()], sync: vec![vec![]; ACTIONS.len()], closures: vec![vec![]; ACTIONS.len()], sync_ms: 0.0,
            out: std::env::var("PIST_PROTO_OUT").unwrap_or_else(|_| "pist-proto-result.json".into()),
        });
        let mut s = PistProto {
            focus: cx.focus_handle(), services, all_logs, profile_feature: false, svc_query: String::new(), others_open: false,
            log_query: String::new(), errors_only: false, focus_on: Focus::Logs, expanded: HashSet::new(),
            svc_rows: vec![], visible: vec![], log_rows: vec![], selected: 0,
            svc_scroll: UniformListScrollHandle::new(), log_scroll: UniformListScrollHandle::new(),
            status: String::new(), bench, started, first_frame_ms: None, ready_written: false, closure_ns: 0,
        };
        s.rebuild_services();
        s.rebuild_logs(true);
        s
    }

    fn included(&self, s: &Svc) -> bool { !self.profile_feature || s.source != "off" }
    fn busy(s: &Svc) -> bool { matches!(s.state, "starting" | "running") }

    fn rebuild_services(&mut self) {
        let q = self.svc_query.trim().to_lowercase();
        let found: Vec<usize> = (0..self.services.len()).filter(|&i| self.services[i].name.to_lowercase().contains(&q)).collect();
        let (chosen, others): (Vec<usize>, Vec<usize>) = found.into_iter().partition(|&i| self.included(&self.services[i]) || Self::busy(&self.services[i]));
        let mut rows: Vec<SvcRow> = chosen.into_iter().map(SvcRow::Svc).collect();
        if !others.is_empty() {
            rows.push(SvcRow::Section(others.len()));
            if self.others_open || !q.is_empty() { rows.extend(others.into_iter().map(SvcRow::Svc)); }
        }
        self.svc_rows = rows;
    }

    fn rebuild_logs(&mut self, _reset: bool) {
        let q = self.log_query.to_lowercase();
        let mut vis: Vec<LogLine> = self.all_logs.iter().filter(|l| {
            (!self.errors_only || l.level == "ERROR" || l.level == "FATAL") && (q.is_empty() || l.text.to_lowercase().contains(&q))
        }).cloned().collect();
        if vis.len() > LOG_RENDER_LIMIT { vis.drain(..vis.len() - LOG_RENDER_LIMIT); }
        let searching = !q.is_empty();
        let mut rows = Vec::with_capacity(vis.len());
        let mut i = 0;
        while i < vis.len() {
            if vis[i].frame && !searching {
                let mut j = i + 1;
                while j < vis.len() && vis[j].frame && vis[j].service == vis[i].service && vis[j].seq == vis[j - 1].seq + 1 { j += 1; }
                let key = vis[i].seq;
                rows.push(LogRow::Group { first: i, n: j - i, key, service: vis[i].service.clone() });
                if self.expanded.contains(&key) { for k in i..j { rows.push(LogRow::Line(k)); } }
                i = j;
            } else { rows.push(LogRow::Line(i)); i += 1; }
        }
        self.visible = vis;
        self.log_rows = rows;
        self.selected = self.selected.min(self.log_rows.len().saturating_sub(1));
        if self.log_rows.is_empty() { self.selected = 0; }
        else { self.log_scroll.scroll_to_item(self.log_rows.len() - 1, ScrollStrategy::Bottom); } // follow tail like the UI
    }

    fn typed(&mut self, ch: &str) {
        match self.focus_on { Focus::Logs => { self.log_query.push_str(ch); self.rebuild_logs(true); } Focus::Services => { self.svc_query.push_str(ch); self.rebuild_services(); } }
    }
    fn backspace(&mut self) {
        match self.focus_on { Focus::Logs => { self.log_query.pop(); self.rebuild_logs(true); } Focus::Services => { self.svc_query.pop(); self.rebuild_services(); } }
    }
    fn select(&mut self, ix: usize) {
        if self.log_rows.is_empty() { return; }
        self.selected = ix.min(self.log_rows.len() - 1);
        self.log_scroll.scroll_to_item(self.selected, ScrollStrategy::Nearest);
    }
    fn toggle_selected_group(&mut self) {
        if let Some(LogRow::Group { key, .. }) = self.log_rows.get(self.selected).cloned() {
            if !self.expanded.remove(&key) { self.expanded.insert(key); }
            let keep = self.selected;
            self.rebuild_logs(false);
            self.selected = keep.min(self.log_rows.len().saturating_sub(1));
            self.log_scroll.scroll_to_item(self.selected, ScrollStrategy::Nearest);
        }
    }
    fn copy_visible(&self, cx: &mut Context<Self>) {
        let text = self.log_rows.iter().filter_map(|r| match r { LogRow::Line(i) => Some(self.visible[*i].text.as_str()), _ => None }).collect::<Vec<_>>().join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let ctrl = k.modifiers.control;
        match (ctrl, k.key.as_str()) {
            (_, "tab") => self.focus_on = if self.focus_on == Focus::Logs { Focus::Services } else { Focus::Logs },
            (true, "e") => { self.errors_only = !self.errors_only; self.rebuild_logs(true); }
            (true, "p") => { self.profile_feature = !self.profile_feature; self.rebuild_services(); }
            (true, "o") => { self.others_open = !self.others_open; self.rebuild_services(); }
            (true, "c") => self.copy_visible(cx),
            (_, "backspace") => self.backspace(),
            (_, "escape") => { match self.focus_on { Focus::Logs => self.log_query.clear(), Focus::Services => self.svc_query.clear() }; self.rebuild_logs(true); self.rebuild_services(); }
            (_, "down") => { let s = self.selected + 1; self.select(s); }
            (_, "up") => { let s = self.selected.saturating_sub(1); self.select(s); }
            (_, "pagedown") => { let s = self.selected + 30; self.select(s); }
            (_, "pageup") => { let s = self.selected.saturating_sub(30); self.select(s); }
            (_, "home") => self.select(0),
            (_, "end") => { let s = self.log_rows.len().saturating_sub(1); self.select(s); }
            (_, "enter") | (_, "space") if self.focus_on == Focus::Logs && matches!(self.log_rows.get(self.selected), Some(LogRow::Group { .. })) => self.toggle_selected_group(),
            _ => {
                if !ctrl && !k.modifiers.alt && !k.modifiers.platform {
                    if let Some(c) = k.key_char.as_ref() { let c = c.clone(); self.typed(&c); }
                }
            }
        }
        cx.notify();
    }

    // ---- benchmark autopilot: apply one action, then time to the frame after the one that drew it ----
    fn bench_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.bench.as_mut() else { return };
        if b.action >= ACTIONS.len() { return; }
        let (a, i) = (b.action, b.done);
        b.t0 = Instant::now();
        self.closure_ns = 0;
        match a {
            0 => { self.svc_query = if i % 2 == 0 { "svc01".into() } else { String::new() }; self.rebuild_services(); }
            1 => { self.log_query = if i % 2 == 0 { "boom".into() } else { String::new() }; self.rebuild_logs(true); }
            2 => { self.errors_only = i % 2 == 0; self.rebuild_logs(true); }
            3 => { let n = self.log_rows.len(); let ix = (i * 30) % n.max(1); self.log_scroll.scroll_to_item_strict(ix, ScrollStrategy::Top); }
            4 => { let s = if i == 0 { 0 } else { self.selected + 1 }; self.select(s); }
            5 => {
                if i == 0 { if let Some(p) = self.log_rows.iter().position(|r| matches!(r, LogRow::Group { .. })) { self.selected = p; } }
                self.toggle_selected_group();
            }
            _ => { self.profile_feature = i % 2 == 0; self.rebuild_services(); }
        }
        self.bench.as_mut().unwrap().sync_ms = self.bench.as_ref().unwrap().t0.elapsed().as_secs_f64() * 1000.0;
        cx.notify();
        let entity: Entity<Self> = cx.entity();
        // First callback runs at the start of the frame that draws the change; the second at the start of the next frame.
        window.on_next_frame(move |window, cx| {
            window.on_next_frame(move |window, cx| {
                entity.update(cx, |this, cx| {
                    let b = this.bench.as_mut().unwrap();
                    let ms = b.t0.elapsed().as_secs_f64() * 1000.0;
                    let (sy, cl) = (b.sync_ms, this.closure_ns as f64 / 1e6);
                    let b = this.bench.as_mut().unwrap();
                    b.samples[b.action].push(ms); b.sync[b.action].push(sy); b.closures[b.action].push(cl);
                    b.done += 1;
                    if b.done >= b.per_action { b.action += 1; b.done = 0; }
                    if b.action >= ACTIONS.len() { this.bench_finish(cx); } else { this.bench_step(window, cx); }
                });
            });
        });
    }
    fn bench_finish(&mut self, cx: &mut Context<Self>) {
        let b = self.bench.as_ref().unwrap();
        let mut j = String::from("{");
        j += &format!("\"first_frame_ms_after_process_main\":{:.3},\"services\":{},\"log_rows\":{},\"actions\":{{", self.first_frame_ms.unwrap_or(-1.0), self.services.len(), self.all_logs.len());
        for (k, name) in ACTIONS.iter().enumerate() {
            if k > 0 { j += ","; }
            let f = |v: &Vec<f64>| v.iter().map(|x| format!("{x:.3}")).collect::<Vec<_>>().join(",");
            j += &format!("\"{name}\":{{\"frame_ms\":[{}],\"sync_ms\":[{}],\"closure_ms\":[{}]}}", f(&b.samples[k]), f(&b.sync[k]), f(&b.closures[k]));
        }
        j += "}}";
        let _ = std::fs::write(&b.out, j);
        cx.quit();
    }
}

fn dot(state: &str) -> Rgba { rgb(match state { "running" => OK, "starting" => WARN, "failed" => BAD, _ => LINE }) }

impl Render for PistProto {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.first_frame_ms.is_none() {
            self.first_frame_ms = Some(self.started.elapsed().as_secs_f64() * 1000.0);
            // Tell the external harness the first fully laid-out frame is being drawn (epoch ms).
            if let Ok(p) = std::env::var("PIST_PROTO_READY") {
                let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
                let _ = std::fs::write(p, ms.to_string());
            }
        }
        if self.bench.is_some() && !self.ready_written && self.first_frame_ms.is_some() {
            self.ready_written = true;
            let entity: Entity<Self> = cx.entity();
            window.on_next_frame(move |window, cx| { entity.update(cx, |this, cx| this.bench_step(window, cx)); });
        }

        let focus = self.focus.clone();
        window.focus(&focus, cx);
        let cl = cx.entity();
        let feature = self.profile_feature;
        let svc_count = self.svc_rows.len();
        let log_count = self.log_rows.len();
        let selected = self.selected;
        let started_count = self.services.iter().filter(|s| self.included(s) && s.source != "off").count();
        let log_focus = self.focus_on == Focus::Logs;

        let list = uniform_list("services", svc_count, cx.processor(|this, range: std::ops::Range<usize>, _w, _cx| {
            let t = Instant::now();
            let v = range.map(|ix| match this.svc_rows[ix].clone() {
                SvcRow::Section(n) => div().id(("sec", ix)).h(px(ROW_H)).px_3().flex().items_center().text_color(rgb(MUTED))
                    .child(format!("{} Diğer servisler ({n})", if this.others_open || !this.svc_query.trim().is_empty() { "▾" } else { "▸" })),
                SvcRow::Svc(i) => {
                    let s = &this.services[i];
                    let inc = this.included(s);
                    let source = if inc { s.source } else { "live" };
                    let is_feature = this.profile_feature && source == "feature";
                    let pick: String = if !this.profile_feature { if s.version.is_empty() { "repodaki hal".into() } else { s.version.clone() } }
                        else if is_feature { if s.branch.is_empty() { "Feature".into() } else { s.branch.clone() } }
                        else { format!("Canlı · {}", if s.version.is_empty() { "repodaki hal" } else { s.version.as_str() }) };
                    let state_tr = match s.state { "running" => "çalışıyor", "starting" => "başlıyor", "failed" => "hata", _ => "kapalı" };
                    let busy = Self::busy(s);
                    div().id(("svc", ix)).h(px(ROW_H)).mx_2().px_2().flex().items_center().gap_2().bg(rgb(PANEL)).border_1().border_color(rgb(LINE)).rounded_md()
                        .opacity(if inc || busy { 1.0 } else { 0.65 })
                        .child(div().w(px(14.0)).child(if inc { "☑" } else { "☐" }))
                        .child(div().w(px(9.0)).h(px(9.0)).rounded_full().bg(dot(s.state)))
                        .child(div().w(px(110.0)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(s.name.clone()))
                        .child(div().w(px(190.0)).px_2().truncate().rounded_md().text_color(rgb(if is_feature { ACCENT } else { TEXT })).bg(rgb(if is_feature { ACCENT_SOFT } else { PANEL })).child(pick))
                        .child(div().w(px(48.0)).text_color(rgb(MUTED)).child(s.port.to_string()))
                        .child(div().flex_1().truncate().text_color(rgb(MUTED)).child(state_tr))
                        .child(div().px_2().border_1().border_color(rgb(LINE)).rounded_md().child(if busy { "Durdur" } else { "Başlat" }))
                }
            }).collect::<Vec<_>>();
            this.closure_ns += t.elapsed().as_nanos();
            v
        })).track_scroll(&self.svc_scroll).h(px(260.0));

        let logs = uniform_list("logs", log_count, cx.processor(|this, range: std::ops::Range<usize>, _w, cx| {
            let t = Instant::now();
            let entity = cx.entity();
            let v = range.map(|ix| {
                let sel = ix == this.selected;
                let base = div().id(("log", ix)).h(px(ROW_H - 4.0)).px_3().flex().items_center().font_family("Consolas").text_size(px(12.5)).whitespace_nowrap()
                    .bg(rgb(if sel { ACCENT_SOFT } else { BG }))
                    .on_click({ let entity = entity.clone(); move |_, _, cx| entity.update(cx, |t, cx| { t.selected = ix; cx.notify(); }) });
                match &this.log_rows[ix] {
                    LogRow::Group { n, service, key, .. } => base.text_color(rgb(MUTED)).child(format!("{} ⋯ {n} framework satırı · {service}", if this.expanded.contains(key) { "▾" } else { "▸" })),
                    LogRow::Line(i) => {
                        let l = &this.visible[*i];
                        let color = match l.level.as_str() { "ERROR" | "FATAL" => BAD, "WARN" => WARN, _ => if l.frame { MUTED } else { TEXT } };
                        base.text_color(rgb(color)).child(div().font_weight(gpui::FontWeight::BOLD).child(format!("{} ", l.service))).child(SharedString::from(l.text.clone()))
                    }
                }
            }).collect::<Vec<_>>();
            this.closure_ns += t.elapsed().as_nanos();
            v
        })).track_scroll(&self.log_scroll).flex_1();

        let sidebar_btn = |label: &str, active: bool| div().px_2().py_1().rounded_md().when(active, |d| d.bg(rgb(ACCENT_SOFT)).text_color(rgb(ACCENT))).child(label.to_string());
        let _ = &cl;
        div().id("root").track_focus(&focus).on_key_down(cx.listener(|this, ev, _w, cx| this.on_key(ev, cx)))
            .size_full().flex().bg(rgb(BG)).text_color(rgb(TEXT)).text_size(px(14.0)).font_family("Segoe UI")
            .child(div().w(px(210.0)).h_full().flex().flex_col().gap_1().p_3().bg(rgb(PANEL)).border_r_1().border_color(rgb(LINE))
                .child(div().text_size(px(20.0)).pb_2().child("pist"))
                .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child("Profiller"))
                .child(sidebar_btn("Canlı", !feature)).child(sidebar_btn("PROJ-123", feature))
                .child(div().flex_1()).child(sidebar_btn("Canlı sürümler", false)).child(sidebar_btn("Ayarlar", false)))
            .child(div().flex_1().h_full().flex().flex_col().min_w(px(0.0))
                .child(div().flex().items_center().gap_2().px_4().py_2().border_b_1().border_color(rgb(LINE))
                    .child(div().text_size(px(16.0)).child(if feature { "PROJ-123" } else { "Canlı" }))
                    .child(div().px_2().border_1().rounded_md().border_color(rgb(if !log_focus { ACCENT } else { LINE })).child(if self.svc_query.is_empty() { "Servis ara".to_string() } else { self.svc_query.clone() }))
                    .child(div().flex_1())
                    .child(div().px_2().border_1().border_color(rgb(LINE)).rounded_md().child("Hepsini durdur"))
                    .child(div().px_2().rounded_md().bg(rgb(ACCENT)).text_color(rgb(0x0b1220)).child(format!("Seçilenleri başlat ({started_count})"))))
                .child(list)
                .child(div().h(px(1.0)).bg(rgb(LINE)))
                .child(div().flex().items_center().gap_2().px_4().py_2()
                    .child(div().font_weight(gpui::FontWeight::BOLD).child("Loglar")).child(div().flex_1())
                    .child(div().px_2().border_1().rounded_md().border_color(rgb(if log_focus { ACCENT } else { LINE })).child(if self.log_query.is_empty() { "Ara".to_string() } else { self.log_query.clone() }))
                    .child(div().px_2().border_1().border_color(rgb(LINE)).rounded_md().child("Tüm servisler"))
                    .child(div().px_2().border_1().rounded_md().border_color(rgb(if self.errors_only { ACCENT } else { LINE })).child("Yalnız hata"))
                    .child(div().text_color(rgb(MUTED)).child(format!("{} satır", self.visible.len()))))
                .child(logs))
    }
}

fn main() {
    let started = Instant::now();
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1240.0), px(800.0)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            move |_, cx| cx.new(|cx| PistProto::new(cx, started)),
        ).detach_and_log_err(cx);
        cx.activate(true);
    });
}
