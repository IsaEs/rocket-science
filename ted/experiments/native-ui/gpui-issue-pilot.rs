#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

// Copied only into the pinned disposable GPUI checkout as an example.
// Not part of TED or a shipping executable.
use gpui::{
    App, Bounds, Context, FocusHandle, KeyDownEvent, ScrollHandle, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, point, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use serde::Deserialize;
use serde_json::json;
use std::{path::PathBuf, time::Instant};

#[derive(Deserialize)]
struct Row {
    key: String,
    summary: String,
    status: String,
    issue_type: String,
}
#[derive(Deserialize)]
struct Fixture {
    tasks: Vec<Row>,
}

struct Pilot {
    rows: Vec<Row>,
    visible: Vec<usize>,
    selected: usize,
    activated: Option<String>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    seq: usize,
    busy: bool,
}

impl Pilot {
    fn report(&self, operation: &str, elapsed: Instant, window: &Window) {
        let selected = self
            .visible
            .get(self.selected)
            .map(|idx| &self.rows[*idx].key);
        println!(
            "PILOT {}",
            json!({
                "seq":self.seq,"operation":operation,"count":self.visible.len(),
                "selected":selected,"activated":self.activated,
                "scroll_px":-f32::from(self.scroll.offset().y),
                "frame_observation_ms":elapsed.elapsed().as_secs_f64()*1000.0,
                "observation":"gpui_next_frame_callback",
                "viewport_width":f32::from(window.viewport_size().width),
                "viewport_height":f32::from(window.viewport_size().height)
            })
        );
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let started = Instant::now();
        let operation = match event.keystroke.key.as_str() {
            "f2" => {
                let last = self.rows.len() - 1;
                self.visible = (0..self.rows.len())
                    .filter(|idx| self.rows[*idx].key == self.rows[last].key)
                    .collect();
                self.selected = 0;
                self.activated = None;
                self.scroll.set_offset(point(px(0.), px(0.)));
                "filter"
            }
            "f3" => {
                self.visible = (0..self.rows.len()).collect();
                self.selected = 0;
                self.activated = None;
                self.scroll.set_offset(point(px(0.), px(0.)));
                "clear"
            }
            "pagedown" => {
                self.selected = (self.selected + 24).min(self.visible.len() - 1);
                // Use the exact same 24-row requested scroll as WebView.
                self.scroll
                    .set_offset(point(px(0.), px(-(self.selected as f32) * 28.)));
                "page_down"
            }
            "down" => {
                self.selected = (self.selected + 1).min(self.visible.len() - 1);
                self.scroll.scroll_to_item(self.selected);
                "down"
            }
            "enter" => {
                self.activated = Some(self.rows[self.visible[self.selected]].key.clone());
                "activate"
            }
            _ => return,
        };
        self.seq += 1;
        self.busy = true;
        cx.notify();
        cx.on_next_frame(window, move |view, window, _| {
            view.report(operation, started, window);
            view.busy = false;
        });
    }
}

impl Render for Pilot {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.rows[self.visible[self.selected]].key.clone();
        // Explicit full materialization in both pilot arms; no GPUI-only
        // virtualization or TED-specific daemon/terminal in this comparison.
        let list = div()
            .id("issues")
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .children(self.visible.iter().enumerate().map(|(i, idx)| {
                let row = &self.rows[*idx];
                div()
                    .h(px(28.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .px_2()
                    .border_b_1()
                    .border_color(rgb(0xe5e7eb))
                    .bg(if i == self.selected {
                        rgb(0xdbeafe)
                    } else {
                        rgb(0xffffff)
                    })
                    .child(div().w(px(140.)).child(row.key.clone()))
                    .child(div().w(px(130.)).child(row.issue_type.clone()))
                    .child(div().flex_1().child(row.summary.clone()))
                    .child(div().w(px(120.)).child(row.status.clone()))
            }));
        div()
            .id("pilot")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x172033))
            .child(
                div()
                    .h(px(64.))
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .p_2()
                    .bg(rgb(0xf1f5f9))
                    .child(format!(
                        "{} issues | selected {selected} | activated {}",
                        self.visible.len(),
                        self.activated.as_deref().unwrap_or("-")
                    ))
                    .child(div().child("F2 filter last | F3 clear | PageDown | Down | Enter")),
            )
            .child(list)
    }
}

fn main() {
    let fixture = PathBuf::from(std::env::args_os().nth(1).expect("fixture path"));
    let bytes = std::fs::read(fixture).expect("read synthetic fixture");
    assert!(bytes.len() <= 1024 * 1024);
    let fixture: Fixture = serde_json::from_slice(&bytes).expect("fixture JSON");
    assert!(matches!(fixture.tasks.len(), 500 | 2000));
    let started = Instant::now();
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("GPUI issue fixture".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    let visible = (0..fixture.tasks.len()).collect();
                    Pilot {
                        rows: fixture.tasks,
                        visible,
                        selected: 0,
                        activated: None,
                        scroll: ScrollHandle::new(),
                        focus,
                        seq: 0,
                        busy: false,
                    }
                });
                let observed = view.clone();
                window.on_next_frame(move |window, cx| {
                    observed.update(cx, |view, _| view.report("ready", started, window))
                });
                view
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
