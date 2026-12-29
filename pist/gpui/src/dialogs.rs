//! Kipli pencereler: Canlı sürümler ve Gruplar/gizlenenler (`ui/app.js` ile aynı davranış).
use crate::theme::Palette;
use crate::ui::{PistApp, SANS, pill};

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use pist::ui_api;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const VERSION_WORKERS: usize = 3;

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Dialog {
    #[default]
    None,
    Versions,
    Layout,
    Settings,
    FreePort,
}

#[derive(Default)]
pub struct VersionsState {
    generation: u64,
    /// Servis -> sürüm listesi veya hata.
    pub loaded: HashMap<String, Result<Vec<String>, String>>,
    pub notes: HashMap<String, String>,
    pub open: Option<String>,
    pub focus: Option<String>,
    pub fetch_result: String,
    pub fetching: bool,
}

fn toggled(list: &[String], name: &str, on: bool) -> Vec<String> {
    let mut set: BTreeSet<String> = list.iter().cloned().collect();
    if on {
        set.insert(name.to_owned());
    } else {
        set.remove(name);
    }
    set.into_iter().collect()
}

fn checkbox(p: &Palette, id: impl Into<SharedString>, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .role(gpui::Role::CheckBox)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .w(px(18.))
        .h(px(18.))
        .flex_none()
        .rounded(px(4.))
        .border_1()
        .border_color(if on { p.accent } else { p.muted })
        .bg(if on { p.accent } else { p.panel })
        .text_color(p.on_accent)
        .text_size(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
        .child(if on { "✓" } else { "" })
}

impl PistApp {
    // ---- Canlı sürümler ----
    pub(crate) fn open_versions(&mut self, focus: Option<String>, cx: &mut Context<Self>) {
        self.dialog = Dialog::Versions;
        if !self.vers.fetching {
            self.vers.fetch_result.clear();
            self.load_versions(focus, cx);
        }
        cx.notify();
    }

    fn load_versions(&mut self, focus: Option<String>, cx: &mut Context<Self>) {
        self.vers.generation += 1;
        let generation = self.vers.generation;
        self.vers.loaded.clear();
        self.vers.notes.clear();
        self.vers.open = None;
        self.vers.focus = focus.clone();
        let set = self.members();
        let mut names: Vec<String> = self
            .data
            .services
            .iter()
            .filter(|s| self.shown(&s.name))
            .map(|s| s.name.clone())
            .collect();
        names.sort_by_key(|n| !Self::in_profile(&set, n));
        if let Some(f) = &focus {
            if let Some(at) = names.iter().position(|n| n == f) {
                let n = names.remove(at);
                names.insert(0, n);
            }
        }
        let queue = Arc::new(Mutex::new(names.into_iter().collect::<VecDeque<_>>()));
        for _ in 0..VERSION_WORKERS {
            let queue = queue.clone();
            cx.spawn(async move |this, cx| {
                loop {
                    let Some(name) = queue.lock().ok().and_then(|mut q| q.pop_front()) else {
                        break;
                    };
                    let job = name.clone();
                    let result = cx
                        .background_executor()
                        .spawn(async move { ui_api::versions(job) })
                        .await;
                    let alive = this
                        .update(cx, |t, cx| {
                            if t.vers.generation != generation || t.dialog != Dialog::Versions {
                                return false;
                            }
                            if let Ok(list) = &result {
                                if list.is_empty() {
                                    t.vers.notes.insert(
                                        name.clone(),
                                        format!("{name}: filtreye uyan tag/branch yok"),
                                    );
                                }
                            }
                            if let Err(e) = &result {
                                t.vers.notes.insert(name.clone(), format!("{name}: {e}"));
                            }
                            t.vers.loaded.insert(name, result);
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    pub(crate) fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if self.dialog == Dialog::Settings && !self.close_settings(cx) {
            return;
        }
        self.dialog = Dialog::None;
        self.vers.generation += 1;
        self.vers.open = None;
        cx.notify();
    }

    fn fetch_tags(&mut self, cx: &mut Context<Self>) {
        if self.vers.fetching {
            return;
        }
        self.vers.fetching = true;
        self.vers.generation += 1;
        self.vers.fetch_result = "Alınıyor…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ui_api::fetch() })
                .await;
            let _ = this.update(cx, |t, cx| {
                t.vers.fetching = false;
                t.vers.fetch_result = match result {
                    Ok(failed) if failed.is_empty() => "Güncel".into(),
                    Ok(failed) => failed.join(" | "),
                    Err(e) => e,
                };
                if t.dialog == Dialog::Versions {
                    t.load_versions(None, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn version_row(&mut self, name: String, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let saved = self.data.live.get(&name).cloned().unwrap_or_default();
        let loaded = self.vers.loaded.get(&name).cloned();
        let note = self
            .vers
            .notes
            .get(&name)
            .cloned()
            .unwrap_or_else(|| name.clone());
        let disabled = self.vers.fetching;
        let label = if saved.is_empty() {
            match &loaded {
                None => "Yükleniyor…".to_owned(),
                Some(Err(_)) => "Alınamadı".to_owned(),
                Some(Ok(_)) => "Repodaki açık hali".to_owned(),
            }
        } else {
            saved.clone()
        };
        let open = self.vers.open.as_deref() == Some(name.as_str());
        let toggle_name = name.clone();
        let mut select = div().relative().child(
            div()
                .id(SharedString::from(format!("vsel:{name}")))
                .px(px(11.))
                .py(px(5.))
                .border_1()
                .border_color(
                    if open || self.vers.focus.as_deref() == Some(name.as_str()) {
                        p.accent
                    } else {
                        p.line
                    },
                )
                .rounded(px(8.))
                .bg(p.panel)
                .truncate()
                .when(!disabled, |d| {
                    d.cursor_pointer()
                        .tab_index(0)
                        .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                })
                .when(disabled, |d| d.opacity(0.5))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.vers.fetching
                        || !matches!(this.vers.loaded.get(&toggle_name), Some(Ok(_)))
                    {
                        return;
                    }
                    this.vers.open = if this.vers.open.as_deref() == Some(toggle_name.as_str()) {
                        None
                    } else {
                        Some(toggle_name.clone())
                    };
                    cx.notify();
                })),
        );
        if open {
            if let Some(Ok(list)) = &loaded {
                let mut all = vec![String::new()];
                if !saved.is_empty() && !list.contains(&saved) {
                    all.push(saved.clone());
                }
                all.extend(list.iter().cloned());
                let svc = name.clone();
                select = select.child(
                    div()
                        .id(SharedString::from(format!("vlist:{name}")))
                        .absolute()
                        .top(px(34.))
                        .left_0()
                        .w_full()
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .occlude()
                        .bg(p.panel)
                        .border_1()
                        .border_color(p.line)
                        .rounded(px(8.))
                        .py(px(4.))
                        .children(all.into_iter().map(|v| {
                            let current = v == saved;
                            let svc = svc.clone();
                            let value = v.clone();
                            div()
                                .id(SharedString::from(format!("v:{svc}:{v}")))
                                .px(px(11.))
                                .py(px(3.))
                                .cursor_pointer()
                                .tab_index(0)
                                .focus_visible(|s| {
                                    s.border_1().border_color(crate::theme::FOCUS_RING)
                                })
                                .when(current, |d| d.bg(p.accent_soft).text_color(p.accent))
                                .hover(|d| d.bg(p.accent_soft))
                                .child(if v.is_empty() {
                                    "Repodaki açık hali".to_owned()
                                } else {
                                    v.clone()
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.vers.open = None;
                                    let (s, val) = (svc.clone(), value.clone());
                                    this.run_state(cx, move || ui_api::set_live(s, val), None);
                                }))
                        })),
                );
            }
        }
        div()
            .flex()
            .gap(px(8.))
            .items_center()
            .mb(px(6.))
            .child(div().flex_1().min_w(px(0.)).truncate().child(note))
            .child(div().flex_1().min_w(px(0.)).child(select))
            .into_any_element()
    }

    // ---- Gruplar ve gizlenenler ----
    pub(crate) fn open_layout(&mut self, cx: &mut Context<Self>) {
        self.dialog = Dialog::Layout;
        self.layout_result.clear();
        cx.notify();
    }

    pub(crate) fn add_group(
        &mut self,
        input: gpui::Entity<crate::text_input::TextInput>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let name = input.read(cx).text().trim().to_owned();
        if name.is_empty() {
            return;
        }
        input.update(cx, |i, cx| i.set_text("", window, cx));
        if !self.data.groups.contains_key(&name) {
            let mut groups = self.data.groups.clone();
            groups.insert(name, vec![]);
            self.save_layout(groups, self.data.hidden.clone(), cx);
        }
    }

    pub(crate) fn save_layout(
        &mut self,
        groups: BTreeMap<String, Vec<String>>,
        hidden: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let groups: BTreeMap<String, BTreeSet<String>> = groups
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();
        let hidden: BTreeSet<String> = hidden.into_iter().collect();
        self.layout_result.clear();
        self.data.groups = groups
            .iter()
            .map(|(k, v)| (k.clone(), v.iter().cloned().collect()))
            .collect();
        self.data.hidden = hidden.iter().cloned().collect();
        self.rebuild_services(cx);
        let ticket = crate::ui::state_ticket();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::ui::state_turn(ticket, || ui_api::save_layout(groups, hidden))
                })
                .await;
            let _ = this.update(cx, |t, cx| {
                t.layout_result = result.err().unwrap_or_default();
                t.rendered.clear();
                t.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn layout_body(&mut self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let groups: Vec<String> = self.data.groups.keys().cloned().collect();
        let names: Vec<String> = self.data.services.iter().map(|s| s.name.clone()).collect();
        let cell = |w: f32| {
            div()
                .w(px(w))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .py(px(3.))
                .border_b_1()
                .border_color(p.line)
        };
        let mut header = div()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.))
                    .py(px(3.))
                    .px(px(8.))
                    .border_b_1()
                    .border_color(p.line)
                    .font_weight(FontWeight::BOLD)
                    .child("Servis"),
            )
            .child(cell(70.).font_weight(FontWeight::BOLD).child("Göster"));
        for group in &groups {
            let armed = self
                .armed_group
                .as_ref()
                .is_some_and(|(g, t)| g == group && t.elapsed() < Duration::from_secs(3));
            let g = group.clone();
            header = header.child(
                cell(130.)
                    .font_weight(FontWeight::BOLD)
                    .child(group.clone())
                    .child(
                        div()
                            .id(SharedString::from(format!("rmgrp:{group}")))
                            .px(px(8.))
                            .text_color(p.bad)
                            .cursor_pointer()
                            .tab_index(0)
                            .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                            .child(if armed { "Emin misin?" } else { "×" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let armed = this.armed_group.as_ref().is_some_and(|(x, t)| {
                                    x == &g && t.elapsed() < Duration::from_secs(3)
                                });
                                if !armed {
                                    this.armed_group = Some((g.clone(), Instant::now()));
                                    cx.notify();
                                    return;
                                }
                                this.armed_group = None;
                                let mut next = this.data.groups.clone();
                                next.remove(&g);
                                this.save_layout(next, this.data.hidden.clone(), cx);
                            })),
                    ),
            );
        }
        let rows = names.into_iter().map(|name| {
            let hidden = self.is_hidden(&name);
            let (n1, show_groups) = (name.clone(), self.data.groups.clone());
            let mut row = div()
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(120.))
                        .px(px(8.))
                        .py(px(3.))
                        .border_b_1()
                        .border_color(p.line)
                        .child(name.clone()),
                )
                .child(
                    cell(70.).child(checkbox(p, format!("show:{name}"), !hidden).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let hide_now = !this.is_hidden(&n1);
                            let next = toggled(&this.data.hidden, &n1, hide_now);
                            this.save_layout(this.data.groups.clone(), next, cx);
                        }),
                    )),
                );
            for group in &groups {
                let on = show_groups.get(group).is_some_and(|l| l.contains(&name));
                let (g, n) = (group.clone(), name.clone());
                row = row.child(cell(130.).child(
                    checkbox(p, format!("in:{group}:{name}"), on).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let mut next = this.data.groups.clone();
                            let cur = next.get(&g).cloned().unwrap_or_default();
                            let now = !cur.contains(&n);
                            next.insert(g.clone(), toggled(&cur, &n, now));
                            this.save_layout(next, this.data.hidden.clone(), cx);
                        },
                    )),
                ));
            }
            row
        });
        div()
            .id("layout-rows")
            .max_h(px(380.))
            .overflow_y_scroll()
            .child(header)
            .children(rows)
            .into_any_element()
    }

    pub(crate) fn dialog_overlay(
        &mut self,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let kind = self.dialog;
        if kind == Dialog::None {
            return None;
        }
        let close = pill(p, "Kapat").on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)));
        let body = match kind {
            Dialog::Versions => {
                let set = self.members();
                let mut names: Vec<String> = self
                    .data
                    .services
                    .iter()
                    .filter(|s| self.shown(&s.name))
                    .map(|s| s.name.clone())
                    .collect();
                names.sort_by_key(|n| !Self::in_profile(&set, n));
                if let Some(f) = self.vers.focus.clone() {
                    if let Some(at) = names.iter().position(|n| *n == f) {
                        let n = names.remove(at);
                        names.insert(0, n);
                    }
                }
                let rows: Vec<AnyElement> = names
                    .into_iter()
                    .map(|n| self.version_row(n, p, cx))
                    .collect();
                let empty = rows.is_empty();
                let fetching = self.vers.fetching;
                div()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child("Canlı sürümler"))
                    .child(div().my(px(8.)).text_size(px(12.)).text_color(p.muted).child("Seçmezsen repo diskte nasılsa o çalışır. Canlıdaki tag'i seçersen o commit'ten bir kez build edilir."))
                    .child(
                        div().id("version-rows").max_h(px(380.)).overflow_y_scroll().children(rows).when(empty, |d| d.child("Henüz servis yok.")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .mt(px(10.))
                            .child(div().text_size(px(12.)).child(self.vers.fetch_result.clone()))
                            .child(pill(p, "Güncelle (git fetch)").when(fetching, |d| d.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.fetch_tags(cx)))),
                    )
            }
            Dialog::Layout => {
                let table = self.layout_body(p, cx);
                div()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child("Gruplar ve gizlenenler"))
                    .child(div().my(px(8.)).text_size(px(12.)).text_color(p.muted).child("Gruplar Canlı listesinde birlikte başlatılır; bir servis birden çok grupta olabilir. \"Göster\" işaretini kaldırdığın servis listede görünmez ve toplu başlatmaya katılmaz."))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .py(px(8.))
                            .child(div().w(px(200.)).child(self.group_name.clone()))
                            .child(pill(p, "Grup ekle").on_click(cx.listener(|this, _, window, cx| {
                                let input = this.group_name.clone();
                                this.add_group(input, window, cx);
                            })))
                            .child(div().text_size(px(12.)).child(self.layout_result.clone())),
                    )
                    .child(table)
            }
            Dialog::Settings => div().child(self.settings_body(p, cx)),
            Dialog::FreePort => {
                let req = self.free_req.clone();
                let lines: Vec<String> = req
                    .as_ref()
                    .map(|r| {
                        r.who
                            .iter()
                            .map(|(pid, n)| format!("{n} ({pid})"))
                            .collect()
                    })
                    .unwrap_or_default();
                let title = req.as_ref().map_or(String::new(), |r| {
                    format!("{} portunu tutan süreç kapatılsın mı?", r.port)
                });
                div()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child(title))
                    .child(div().my(px(8.)).flex().flex_col().gap(px(3.)).children(lines))
                    .child(div().text_size(px(12.)).text_color(p.muted).child("Yalnız burada görünen süreçler kapatılır; liste değiştiyse işlem yapılmaz."))
                    .child(
                        div().flex().justify_end().gap(px(8.)).mt(px(10.)).child(
                            pill(p, "Kapat ve başlat").text_color(p.bad).on_click(cx.listener(|this, _, _, cx| {
                                let Some(r) = this.free_req.take() else { return };
                                this.dialog = Dialog::None;
                                let runner = this.runner.clone();
                                this.run_bg(cx, move || ui_api::free_confirmed_and_start(&runner, r.profile, r.service, r.who));
                                cx.notify();
                            })),
                        ),
                    )
            }
            Dialog::None => div(),
        };
        Some(
            div()
                .id("backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::hsla(0., 0., 0., 0.45))
                .occlude()
                .child(
                    div()
                        .id("dialog")
                        .w(px(if kind == Dialog::Settings { 880. } else { 820. }))
                        .max_w_full()
                        .max_h_full()
                        .p(px(18.))
                        .border_1()
                        .border_color(p.line)
                        .rounded(px(14.))
                        .bg(p.bg)
                        .text_color(p.text)
                        .font_family(SANS)
                        .text_size(px(14.))
                        .child(body)
                        .child(div().flex().justify_end().mt(px(10.)).child(close)),
                )
                .into_any_element(),
        )
    }
}
