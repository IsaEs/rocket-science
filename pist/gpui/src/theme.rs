//! `ui/style.css` renkleri (`light-dark(...)`): işletim sistemi koyu/açık görünümünü izler.
use gpui::{Hsla, Window, WindowAppearance, rgb};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub panel: Hsla,
    pub line: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub ok: Hsla,
    pub warn: Hsla,
    pub bad: Hsla,
    /// Birincil düğme yazısı (`light-dark(#fff, #0b1220)`).
    pub on_accent: Hsla,
    pub selection: Hsla,
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

impl Palette {
    pub fn of(window: &Window) -> Palette {
        match window.appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Palette::dark(),
            _ => Palette::light(),
        }
    }

    pub fn light() -> Palette {
        let accent = c(0x2563eb);
        Palette {
            bg: c(0xf6f7f9),
            panel: c(0xffffff),
            line: c(0xe3e6eb),
            text: c(0x171a21),
            muted: c(0x667085),
            accent,
            accent_soft: c(0xe8f0fe),
            ok: c(0x16a34a),
            warn: c(0xb45309),
            bad: c(0xdc2626),
            on_accent: c(0xffffff),
            selection: Hsla { a: 0.25, ..accent },
        }
    }

    pub fn dark() -> Palette {
        let accent = c(0x60a5fa);
        Palette {
            bg: c(0x111318),
            panel: c(0x181b22),
            line: c(0x2a2f3a),
            text: c(0xe8eaf0),
            muted: c(0x8b93a5),
            accent,
            accent_soft: c(0x1c2a45),
            ok: c(0x4ade80),
            warn: c(0xfbbf24),
            bad: c(0xf87171),
            on_accent: c(0x0b1220),
            selection: Hsla { a: 0.3, ..accent },
        }
    }
}

/// Klavye odak halkası (iki temada da okunur mavi).
pub const FOCUS_RING: gpui::Hsla = gpui::Hsla {
    h: 0.6,
    s: 0.8,
    l: 0.55,
    a: 1.0,
};
