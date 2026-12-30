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
    Adopt,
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
    let fill: gpui::Hsla = if p.bg.l < 0.5 {
        gpui::rgb(0x99C8FF).into()
    } else {
        p.accent
    };
    div()
        .id(id.into())
        .role(gpui::Role::CheckBox)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .w(px(13.))
        .h(px(13.))
        .flex_none()
        .rounded(px(2.))
        .border_1()
        .border_color(if on { fill } else { p.muted })
        .bg(if on { fill } else { p.bg.opacity(0.0) })
        .text_color(gpui::rgb(0x3B3B3B))
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
        .child(if on { "✓" } else { "" })
}

impl PistApp {
    fn scrollable_dialog(&self) -> bool {
        f32::from(self.dialog_scroll.max_offset().y) > 1.0
    }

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
        if let Some(f) = &focus
            && let Some(at) = names.iter().position(|n| n == f)
        {
            let n = names.remove(at);
            names.insert(0, n);
        }
        let queue = Arc::new(Mutex::new(names.into_iter().collect::<VecDeque<_>>()));
        for _ in 0..VERSION_WORKERS {
            let queue = queue.clone();
            cx.spawn(async move |this, cx| {
                while let Some(name) = queue.lock().ok().and_then(|mut q| q.pop_front()) {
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
                            if let Ok(list) = &result
                                && list.is_empty()
                            {
                                t.vers.notes.insert(
                                    name.clone(),
                                    format!("{name}: filtreye uyan tag/branch yok"),
                                );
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
        self.adopt_req = None;
        self.free_req = None;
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
                .pl(px(16.))
                .pr(px(10.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .when(!disabled, |d| {
                    d.cursor_pointer()
                        .tab_index(0)
                        .focus_visible(|s| s.border_1().border_color(crate::theme::FOCUS_RING))
                })
                .when(disabled, |d| d.opacity(0.5))
                .child(div().truncate().child(label))
                .child(div().flex_none().text_size(px(12.)).child("˅"))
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
        if open && let Some(Ok(list)) = &loaded {
            let mut all = vec![String::new()];
            if !saved.is_empty() && !list.contains(&saved) {
                all.push(saved.clone());
            }
            all.extend(list.iter().cloned());
            let svc = name.clone();
            select = select.child(
                gpui::deferred(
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
                )
                .with_priority(1),
            );
        }
        div()
            .flex()
            .gap(px(8.))
            .items_center()
            .mb(px(6.))
            .child(
                div()
                    .flex_basis(px(0.))
                    .flex_grow(1.0)
                    .min_w(px(0.))
                    .child(note),
            )
            .child(
                div()
                    .flex_basis(px(0.))
                    .flex_grow(1.7)
                    .min_w(px(0.))
                    .child(select),
            )
            .into_any_element()
    }

    /// Onay verilince: seçim hâlâ aynıysa yalnız incelenen kayıt yazılır.
    pub(crate) fn confirm_adoption(&mut self, cx: &mut Context<Self>) {
        if !self.adopt_still_valid() {
            self.close_dialog(cx);
            return;
        }
        let Some(r) = self.adopt_req.take() else {
            return;
        };
        self.dialog = Dialog::None;
        self.run_bg(cx, move || {
            ui_api::adopt_selected_worktree(r.profile, r.service, r.branch, r.path, r.repository)
                .map(|_| ())
        });
        cx.notify();
    }

    // ---- Gruplar ve gizlenenler ----
    pub(crate) fn open_layout(&mut self, cx: &mut Context<Self>) {
        self.dialog = Dialog::Layout;
        self.focus_pending = true; // <dialog> ilk denetimi (yeni grup adı) odaklar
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
        let cell = |grow: f32| {
            div()
                .flex_basis(px(0.))
                .flex_grow(grow)
                .min_w(px(0.))
                .flex()
                .items_center()
                .justify_center()
                .py(px(3.))
                .px(px(8.))
                .border_b_1()
                .border_color(p.line)
        };
        let mut header = div()
            .flex()
            .child(
                div()
                    .flex_basis(px(0.))
                    .flex_grow(1.0)
                    .min_w(px(0.))
                    .py(px(3.))
                    .px(px(8.))
                    .border_b_1()
                    .border_color(p.line)
                    .font_weight(FontWeight::BOLD)
                    .child("Servis"),
            )
            .child(cell(0.9).font_weight(FontWeight::BOLD).child("Göster"));
        for group in &groups {
            let armed = self
                .armed_group
                .as_ref()
                .is_some_and(|(g, t)| g == group && t.elapsed() < Duration::from_secs(3));
            let g = group.clone();
            header = header.child(
                cell(1.3)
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
                        .flex_basis(px(0.))
                        .flex_grow(1.0)
                        .min_w(px(0.))
                        .px(px(8.))
                        .py(px(3.))
                        .border_b_1()
                        .border_color(p.line)
                        .child(name.clone()),
                )
                .child(cell(0.9).min_h(px(28.5)).child(
                    checkbox(p, format!("show:{name}"), !hidden).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let hide_now = !this.is_hidden(&n1);
                            let next = toggled(&this.data.hidden, &n1, hide_now);
                            this.save_layout(this.data.groups.clone(), next, cx);
                        },
                    )),
                ));
            for group in &groups {
                let on = show_groups.get(group).is_some_and(|l| l.contains(&name));
                let (g, n) = (group.clone(), name.clone());
                row = row.child(cell(1.3).min_h(px(28.5)).child(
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
            .child(header)
            .children(rows)
            .into_any_element()
    }

    pub(crate) fn dialog_overlay(
        &mut self,
        p: &Palette,
        view: (f32, f32),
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
                if let Some(f) = self.vers.focus.clone()
                    && let Some(at) = names.iter().position(|n| *n == f)
                {
                    let n = names.remove(at);
                    names.insert(0, n);
                }
                let rows: Vec<AnyElement> = names
                    .into_iter()
                    .map(|n| self.version_row(n, p, cx))
                    .collect();
                let empty = rows.is_empty();
                let fetching = self.vers.fetching;
                div()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child("Canlı sürümler"))
                    .child(div().mt(px(14.)).mb(px(12.)).text_size(px(12.)).text_color(p.muted).child("Seçmezsen repo diskte nasılsa o çalışır. Canlıdaki tag'i seçersen o commit'ten bir kez build edilir."))
                    .child(
                        div().id("version-rows").children(rows).when(empty, |d| d.child("Henüz servis yok.")),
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
                    .child(div().mt(px(14.)).mb(px(12.)).text_size(px(12.)).text_color(p.muted).child("Gruplar Canlı listesinde birlikte başlatılır; bir servis birden çok grupta olabilir. \"Göster\" işaretini kaldırdığın servis listede görünmez ve toplu başlatmaya katılmaz."))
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
                            .flat_map(|o| {
                                std::iter::once(format!("{} ({})", o.name, o.pid)).chain(
                                    o.children.iter().map(|c| {
                                        format!("    alt süreç, dokunulmaz: {} ({})", c.name, c.pid)
                                    }),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let title = req.as_ref().map_or(String::new(), |r| {
                    format!("{} portunu tutan süreç kapatılsın mı?", r.port)
                });
                div()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child(title))
                    .child(div().my(px(8.)).flex().flex_col().gap(px(3.)).children(lines))
                    .child(div().text_size(px(12.)).text_color(p.muted).child("Yalnız üstteki süreçler (pid, ad ve başlangıç zamanı aynıysa) kapatılır; alt süreçlere dokunulmaz. Liste değiştiyse işlem yapılmaz ve port gerçekten boşalmazsa servis başlatılmaz."))
                    .child(
                        div().flex().justify_end().gap(px(8.)).mt(px(10.)).child(
                            pill(p, "Vazgeç").on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                        ).child(
                            pill(p, "Kapat ve başlat").text_color(p.bad).on_click(cx.listener(|this, _, _, cx| {
                                let Some(r) = this.free_req.take() else { return };
                                this.dialog = Dialog::None;
                                let runner = this.runner.clone();
                                this.run_state(cx, || Ok(()), Some(Box::new(move || ui_api::free_confirmed_and_start(&runner, r.profile, r.service, r.port, r.who))));
                                cx.notify();
                            })),
                        ),
                    )
            }
            Dialog::Adopt => {
                let req = self.adopt_req.clone();
                let title = req
                    .as_ref()
                    .map_or(String::new(), |r| format!("{} / {}", r.profile, r.service));
                let line = |k: &str, v: String| {
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(div().text_color(p.muted).child(k.to_owned()))
                        .child(div().child(v))
                };
                let branch = req.as_ref().map(|r| r.branch.clone()).unwrap_or_default();
                let path = req.as_ref().map(|r| r.path.clone()).unwrap_or_default();
                let repo = req
                    .as_ref()
                    .and_then(|r| r.repository.clone())
                    .unwrap_or_else(|| "bilinmiyor".to_owned());
                div()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child(title))
                    .child(
                        div()
                            .my(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(line("Branch:", branch))
                            .child(line("Yol:", path))
                            .child(line("Repo:", repo)),
                    )
                    .child(div().text_size(px(12.)).text_color(p.muted).child("Bu mevcut worktree kaydedilsin mi? Kod veya branch değişmez; canlı tabanı kanıtlanmış sayılmaz."))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .mt(px(10.))
                            .child(pill(p, "Vazgeç").on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))))
                            .child(
                                pill(p, "Kaydet")
                                    .bg(p.accent)
                                    .border_color(p.accent)
                                    .text_color(p.on_accent)
                                    .on_click(cx.listener(|this, _, _, cx| this.confirm_adoption(cx))),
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
                .child({
                    let scrolls = self.scrollable_dialog();
                    div()
                        .relative()
                        .w(px((view.0 * 0.92).min(880.)))
                        .max_h(px(view.1 * 0.9))
                        .border_1()
                        .border_color(p.line)
                        .rounded(px(14.))
                        .bg(p.bg)
                        .overflow_hidden()
                        .text_color(p.text)
                        .font_family(SANS)
                        .text_size(px(14.))
                        .child(
                            div()
                                .id("dialog")
                                .track_scroll(&self.dialog_scroll)
                                .overflow_y_scroll()
                                .max_h(px(view.1 * 0.9 - 2.))
                                .pl(px(18.))
                                .pt(px(18.))
                                .pb(px(18.))
                                .pr(px(if scrolls { 33. } else { 18. }))
                                .child(body)
                                .when(kind != Dialog::Adopt, |d| {
                                    d.child(div().flex().justify_end().mt(px(10.)).child(close))
                                }),
                        )
                        .children(self.scrollbar(crate::ui::Sb::Dialog, p, cx))
                })
                .into_any_element(),
        )
    }
}
