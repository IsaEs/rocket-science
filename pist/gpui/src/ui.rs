use gpui::{
    div, prelude::*, px, rgb, size, App, Bounds, Context, Window, WindowBounds, WindowOptions,
};
use gpui_platform::application;
use std::io;

struct Pist;

impl Render for Pist {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x111318))
            .text_color(rgb(0xe8eaf0))
            .p_4()
            .child("pist (GPUI)")
    }
}

pub fn run() -> io::Result<()> {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1240.0), px(800.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(|_| Pist),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}
