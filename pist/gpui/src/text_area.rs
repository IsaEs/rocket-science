//! Çok satırlı metin alanı (Ayarlar › Dosya görünümü, ortam değişkenleri): imleç, seçim, IME,
//! grapheme sınırları, pano, dikey/yatay kaydırma. Yalnız görünen satırlar şekillendirilip çizilir.
//! `text_input.rs` gibi GPUI `examples/input.rs` örneğinden (Apache-2.0) uyarlanmıştır.
use crate::text_input::{
    Backspace, Copy, Cut, Delete, End, Home, Left, Paste, Right, SelectAll, SelectLeft, SelectRight,
};
use crate::theme::Palette;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, GlobalElementId, Hsla,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollDelta, ScrollWheelEvent, ShapedLine, SharedString, Style, TextRun, UTF16Selection,
    UnderlineStyle, Window, actions, div, fill, point, prelude::*, px, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    text_area,
    [
        Up, Down, SelectUp, SelectDown, PageUp, PageDown, DocStart, DocEnd, SelectHome, SelectEnd,
        Newline
    ]
);

pub fn bind_keys(cx: &mut App) {
    let k = Some("TextArea");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, k),
        KeyBinding::new("delete", Delete, k),
        KeyBinding::new("left", Left, k),
        KeyBinding::new("right", Right, k),
        KeyBinding::new("up", Up, k),
        KeyBinding::new("down", Down, k),
        KeyBinding::new("shift-left", SelectLeft, k),
        KeyBinding::new("shift-right", SelectRight, k),
        KeyBinding::new("shift-up", SelectUp, k),
        KeyBinding::new("shift-down", SelectDown, k),
        KeyBinding::new("ctrl-a", SelectAll, k),
        KeyBinding::new("ctrl-v", Paste, k),
        KeyBinding::new("ctrl-c", Copy, k),
        KeyBinding::new("ctrl-x", Cut, k),
        KeyBinding::new("shift-insert", Paste, k),
        KeyBinding::new("ctrl-insert", Copy, k),
        KeyBinding::new("shift-delete", Cut, k),
        KeyBinding::new("home", Home, k),
        KeyBinding::new("end", End, k),
        KeyBinding::new("shift-home", SelectHome, k),
        KeyBinding::new("shift-end", SelectEnd, k),
        KeyBinding::new("ctrl-home", DocStart, k),
        KeyBinding::new("ctrl-end", DocEnd, k),
        KeyBinding::new("pageup", PageUp, k),
        KeyBinding::new("pagedown", PageDown, k),
        KeyBinding::new("enter", Newline, k),
    ]);
}

pub enum TextAreaEvent {
    Changed,
}
impl EventEmitter<TextAreaEvent> for TextArea {}

pub struct TextArea {
    focus_handle: FocusHandle,
    content: String,
    crlf: bool,
    mono: bool,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    /// Satır başlangıç ofsetleri (içerik değişince yeniden hesaplanır).
    starts: Vec<usize>,
    scroll_y: f32,
    scroll_x: f32,
    goal_x: Option<f32>,
    reveal: bool,
    last_bounds: Option<Bounds<Pixels>>,
    last_font: Option<(Font, Pixels, Pixels)>,
    is_selecting: bool,
    disabled: bool,
}

fn line_starts(s: &str) -> Vec<usize> {
    let mut v = vec![0];
    v.extend(s.match_indices('\n').map(|(i, _)| i + 1));
    v
}

impl TextArea {
    pub fn new(cx: &mut Context<Self>, mono: bool) -> Self {
        TextArea {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            crlf: false,
            mono,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            starts: vec![0],
            scroll_y: 0.0,
            scroll_x: 0.0,
            goal_x: None,
            reveal: false,
            last_bounds: None,
            last_font: None,
            is_selecting: false,
            disabled: false,
        }
    }

    /// Dosya baytlarının metni: CRLF ise kaydederken CRLF döner.
    pub fn text(&self) -> String {
        if self.crlf {
            self.content.replace('\n', "\r\n")
        } else {
            self.content.clone()
        }
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.crlf = text.contains("\r\n");
        self.content = text.replace("\r\n", "\n");
        self.starts = line_starts(&self.content);
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.scroll_y = 0.0;
        self.scroll_x = 0.0;
        cx.notify();
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.starts = line_starts(&self.content);
        cx.emit(TextAreaEvent::Changed);
    }

    fn line_of(&self, offset: usize) -> usize {
        self.starts
            .partition_point(|&s| s <= offset)
            .saturating_sub(1)
    }
    fn line_range(&self, line: usize) -> Range<usize> {
        let start = self.starts[line];
        let end = self
            .starts
            .get(line + 1)
            .map_or(self.content.len(), |&e| e - 1);
        start..end
    }
    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn shape(&self, window: &Window, line: usize) -> Option<ShapedLine> {
        let (font, font_size, _) = self.last_font.clone()?;
        let r = self.line_range(line);
        let text: SharedString = self.content[r.clone()].to_owned().into();
        let runs = self.runs(text.len(), r.start, font, window.text_style().color);
        Some(
            window
                .text_system()
                .shape_line(text, font_size, &runs, None),
        )
    }

    fn runs(&self, len: usize, line_start: usize, font: Font, color: Hsla) -> Vec<TextRun> {
        let base = TextRun {
            len,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let Some(m) = &self.marked_range else {
            return vec![base];
        };
        let a = m.start.saturating_sub(line_start).min(len);
        let b = m.end.saturating_sub(line_start).min(len);
        if a >= b {
            return vec![base];
        }
        [
            TextRun {
                len: a,
                ..base.clone()
            },
            TextRun {
                len: b - a,
                underline: Some(UnderlineStyle {
                    color: Some(color),
                    thickness: px(1.),
                    wavy: false,
                }),
                ..base.clone()
            },
            TextRun {
                len: len - b,
                ..base
            },
        ]
        .into_iter()
        .filter(|r| r.len > 0)
        .collect()
    }

    fn x_for(&self, window: &Window, offset: usize) -> f32 {
        let line = self.line_of(offset);
        let start = self.starts[line];
        self.shape(window, line)
            .map_or(0.0, |s| f32::from(s.x_for_index(offset - start)))
    }

    fn index_at(&self, window: &Window, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some((_, _, lh))) = (self.last_bounds, self.last_font.clone()) else {
            return 0;
        };
        let lh = f32::from(lh).max(1.0);
        let y = f32::from(position.y - bounds.top()) + self.scroll_y;
        let line = ((y / lh).floor().max(0.0) as usize).min(self.starts.len() - 1);
        let x = f32::from(position.x - bounds.left()) + self.scroll_x;
        let start = self.starts[line];
        match self.shape(window, line) {
            Some(s) => start + s.closest_index_for_x(px(x.max(0.0))),
            None => start,
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.reveal = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }
    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.reveal = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(i, _)| (i < offset).then_some(i))
            .unwrap_or(0)
    }
    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(i, _)| (i > offset).then_some(i))
            .unwrap_or(self.content.len())
    }

    /// Dikey hareket: hedef x korunur.
    fn vertical(
        &mut self,
        delta: isize,
        select: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur = self.cursor_offset();
        let line = self.line_of(cur);
        let target = line as isize + delta;
        let goal = match self.goal_x {
            Some(g) => g,
            None => self.x_for(window, cur),
        };
        let dest = if target < 0 {
            0
        } else if target as usize >= self.starts.len() {
            self.content.len()
        } else {
            let t = target as usize;
            let start = self.starts[t];
            self.shape(window, t)
                .map_or(start, |s| start + s.closest_index_for_x(px(goal)))
        };
        if select {
            self.select_to(dest, window, cx)
        } else {
            self.move_to(dest, window, cx)
        }
        self.goal_x = Some(goal);
    }

    fn page_lines(&self) -> isize {
        match (self.last_bounds, self.last_font.clone()) {
            (Some(b), Some((_, _, lh))) => {
                ((f32::from(b.size.height) / f32::from(lh)).floor() as isize - 1).max(1)
            }
            _ => 10,
        }
    }

    // ---- eylemler ----
    fn left(&mut self, _: &Left, w: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), w, cx)
        } else {
            self.move_to(self.selected_range.start, w, cx)
        }
    }
    fn right(&mut self, _: &Right, w: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), w, cx)
        } else {
            self.move_to(self.selected_range.end, w, cx)
        }
    }
    fn up(&mut self, _: &Up, w: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, false, w, cx)
    }
    fn down(&mut self, _: &Down, w: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, false, w, cx)
    }
    fn select_up(&mut self, _: &SelectUp, w: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, true, w, cx)
    }
    fn select_down(&mut self, _: &SelectDown, w: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, true, w, cx)
    }
    fn page_up(&mut self, _: &PageUp, w: &mut Window, cx: &mut Context<Self>) {
        let n = self.page_lines();
        self.vertical(-n, false, w, cx)
    }
    fn page_down(&mut self, _: &PageDown, w: &mut Window, cx: &mut Context<Self>) {
        let n = self.page_lines();
        self.vertical(n, false, w, cx)
    }
    fn select_left(&mut self, _: &SelectLeft, w: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.select_to(self.previous_boundary(self.cursor_offset()), w, cx)
    }
    fn select_right(&mut self, _: &SelectRight, w: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.select_to(self.next_boundary(self.cursor_offset()), w, cx)
    }
    fn select_all(&mut self, _: &SelectAll, w: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, w, cx);
        self.select_to(self.content.len(), w, cx)
    }
    fn home(&mut self, _: &Home, w: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        let l = self.line_of(self.cursor_offset());
        self.move_to(self.starts[l], w, cx)
    }
    fn end(&mut self, _: &End, w: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        let l = self.line_of(self.cursor_offset());
        self.move_to(self.line_range(l).end, w, cx)
    }
    fn select_home(&mut self, _: &SelectHome, w: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        let l = self.line_of(self.cursor_offset());
        self.select_to(self.starts[l], w, cx)
    }
    fn select_end(&mut self, _: &SelectEnd, w: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        let l = self.line_of(self.cursor_offset());
        self.select_to(self.line_range(l).end, w, cx)
    }
    fn doc_start(&mut self, _: &DocStart, w: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, w, cx)
    }
    fn doc_end(&mut self, _: &DocEnd, w: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), w, cx)
    }
    fn newline(&mut self, _: &Newline, w: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, "\n", w, cx)
    }

    fn backspace(&mut self, _: &Backspace, w: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                w.play_system_bell();
                return;
            }
            self.select_to(prev, w, cx)
        }
        self.replace_text_in_range(None, "", w, cx)
    }
    fn delete(&mut self, _: &Delete, w: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                w.play_system_bell();
                return;
            }
            self.select_to(next, w, cx)
        }
        self.replace_text_in_range(None, "", w, cx)
    }
    fn paste(&mut self, _: &Paste, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.replace_text_in_range(None, &t.replace("\r\n", "\n").replace('\r', "\n"), w, cx);
        }
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()]
                    .replace('\n', if self.crlf { "\r\n" } else { "\n" }),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, w: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()]
                    .replace('\n', if self.crlf { "\r\n" } else { "\n" }),
            ));
            self.replace_text_in_range(None, "", w, cx)
        }
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = true;
        self.goal_x = None;
        let i = self.index_at(w, e.position);
        if e.modifiers.shift {
            self.select_to(i, w, cx)
        } else {
            self.move_to(i, w, cx)
        }
    }
    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }
    fn on_mouse_move(&mut self, e: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            let i = self.index_at(w, e.position);
            self.select_to(i, w, cx);
        }
    }
    fn on_scroll(&mut self, e: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let lh = self.last_font.as_ref().map_or(px(19.), |f| f.2);
        let d = match e.delta {
            ScrollDelta::Pixels(p) => p,
            ScrollDelta::Lines(l) => point(l.x * lh, l.y * lh),
        };
        self.scroll_y -= f32::from(d.y);
        if e.modifiers.shift {
            self.scroll_x -= f32::from(d.y);
            self.scroll_y += f32::from(d.y);
        }
        self.scroll_x -= f32::from(d.x);
        self.reveal = false;
        cx.notify();
    }

    // ---- UTF-16 ----
    fn offset_from_utf16(&self, offset: usize) -> usize {
        let (mut u8, mut u16) = (0, 0);
        for ch in self.content.chars() {
            if u16 >= offset {
                break;
            }
            u16 += ch.len_utf16();
            u8 += ch.len_utf8();
        }
        u8
    }
    fn offset_to_utf16(&self, offset: usize) -> usize {
        let (mut u16, mut u8) = (0, 0);
        for ch in self.content.chars() {
            if u8 >= offset {
                break;
            }
            u8 += ch.len_utf8();
            u16 += ch.len_utf16();
        }
        u16
    }
    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
    }
    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(r.start)..self.offset_from_utf16(r.end)
    }
}

impl EntityInputHandler for TextArea {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&r);
        actual.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, w: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = self.range_from_utf16(&r);
        self.selection_reversed = false;
        w.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        w.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        new_text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let range = r
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let new_text = new_text.replace("\r\n", "\n").replace('\r', "\n");
        self.content.replace_range(range.clone(), &new_text);
        let at = range.start + new_text.len();
        self.selected_range = at..at;
        self.selection_reversed = false;
        self.marked_range = None;
        self.goal_x = None;
        self.reveal = true;
        w.notify_text_input_changed(&self.focus_handle);
        self.changed(cx);
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        new_text: &str,
        sel: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let range = r
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content.replace_range(range.clone(), new_text);
        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let start16 = self.offset_to_utf16(range.start);
        let len16 = new_text.encode_utf16().count();
        self.starts = line_starts(&self.content);
        self.selected_range = sel
            .map(|s| {
                self.range_from_utf16(&(start16 + s.start.min(len16)..start16 + s.end.min(len16)))
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        self.reveal = true;
        w.notify_text_input_changed(&self.focus_handle);
        self.changed(cx);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        bounds: Bounds<Pixels>,
        w: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (_, _, lh) = self.last_font.clone()?;
        let range = self.range_from_utf16(&r);
        let line = self.line_of(range.start);
        let x0 = self.x_for(w, range.start) - self.scroll_x;
        let x1 = self.x_for(w, range.end.max(range.start)) - self.scroll_x;
        let top = bounds.top() + px(line as f32 * f32::from(lh) - self.scroll_y);
        Some(Bounds::from_corners(
            point(bounds.left() + px(x0), top),
            point(bounds.left() + px(x1.max(x0 + 1.0)), top + lh),
        ))
    }
    fn selection_bounds_for_range(
        &mut self,
        r: Range<usize>,
        bounds: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(r, bounds, w, cx)
            .into_iter()
            .collect()
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        w: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.last_bounds?.localize(&p)?;
        Some(self.offset_to_utf16(self.index_at(w, p)))
    }
}

struct AreaElement {
    area: Entity<TextArea>,
}
struct Prepaint {
    lines: Vec<(f32, ShapedLine)>,
    carets: Vec<gpui::PaintQuad>,
    selection: Vec<gpui::PaintQuad>,
    thumb: Option<gpui::PaintQuad>,
    lh: Pixels,
    font: Font,
    font_size: Pixels,
}

impl Element for AreaElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = gpui::relative(1.).into();
        style.size.height = gpui::relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let palette = Palette::of(window);
        let style = window.text_style();
        let font = style.font();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let lh = window.line_height();
        let lh_f = f32::from(lh);
        let focused = self.area.read(cx).focus_handle.is_focused(window);
        // Kaydırma konumunu ve imleci görünür tutmayı güncelle.
        self.area.update(cx, |a, _| {
            a.last_font = Some((font.clone(), font_size, lh));
            a.last_bounds = Some(bounds);
        });
        let (nlines, cursor, reveal) = {
            let a = self.area.read(cx);
            (a.starts.len(), a.cursor_offset(), a.reveal)
        };
        let view_h = f32::from(bounds.size.height);
        let total_h = nlines as f32 * lh_f;
        let max_y = (total_h - view_h).max(0.0);
        if reveal {
            let (line, cx_x) = {
                let a = self.area.read(cx);
                (a.line_of(cursor), a.x_for(window, cursor))
            };
            self.area.update(cx, |a, _| {
                let top = line as f32 * lh_f;
                if top < a.scroll_y {
                    a.scroll_y = top
                } else if top + lh_f > a.scroll_y + view_h {
                    a.scroll_y = top + lh_f - view_h
                }
                let w = f32::from(bounds.size.width);
                if cx_x < a.scroll_x {
                    a.scroll_x = cx_x
                } else if cx_x + 8.0 > a.scroll_x + w {
                    a.scroll_x = cx_x + 8.0 - w
                }
                a.reveal = false;
            });
        }
        self.area.update(cx, |a, _| {
            a.scroll_y = a.scroll_y.clamp(0.0, max_y);
            a.scroll_x = a.scroll_x.max(0.0);
        });
        let a = self.area.read(cx);
        let (sy, sx) = (a.scroll_y, a.scroll_x);
        let first = (sy / lh_f).floor() as usize;
        let last = (((sy + view_h) / lh_f).ceil() as usize).min(nlines);
        let sel = a.selected_range.clone();
        let focused_caret = focused && sel.is_empty();
        let mut lines = Vec::new();
        let mut selection = Vec::new();
        let mut carets = Vec::new();
        for i in first..last {
            let r = a.line_range(i);
            let text: SharedString = a.content[r.clone()].to_owned().into();
            let runs = a.runs(text.len(), r.start, font.clone(), style.color);
            let shaped = if text.is_empty() {
                window.text_system().shape_line(text, font_size, &[], None)
            } else {
                window
                    .text_system()
                    .shape_line(text, font_size, &runs, None)
            };
            let y = bounds.top() + px(i as f32 * lh_f - sy);
            if !sel.is_empty()
                && sel.start <= r.end
                && sel.end >= r.start
                && (sel.end > r.start || sel.start == r.start)
            {
                let s = sel.start.max(r.start) - r.start;
                let e = sel.end.min(r.end) - r.start;
                let extra = if sel.end > r.end { px(6.) } else { px(0.) };
                selection.push(fill(
                    Bounds::from_corners(
                        point(bounds.left() + shaped.x_for_index(s) - px(sx), y),
                        point(
                            bounds.left() + shaped.x_for_index(e) - px(sx) + extra,
                            y + lh,
                        ),
                    ),
                    palette.selection,
                ));
            }
            if focused_caret && cursor >= r.start && cursor <= r.end && a.line_of(cursor) == i {
                carets.push(fill(
                    Bounds::new(
                        point(
                            bounds.left() + shaped.x_for_index(cursor - r.start) - px(sx),
                            y,
                        ),
                        size(px(2.), lh),
                    ),
                    palette.accent,
                ));
            }
            lines.push((i as f32 * lh_f - sy, shaped));
        }
        let thumb = (total_h > view_h).then(|| {
            let h = (view_h * view_h / total_h).max(24.0);
            let y = if max_y > 0.0 {
                (view_h - h) * sy / max_y
            } else {
                0.0
            };
            fill(
                Bounds::new(
                    point(bounds.right() - px(7.), bounds.top() + px(y)),
                    size(px(5.), px(h)),
                ),
                palette.muted.opacity(0.45),
            )
        });
        Prepaint {
            lines,
            carets,
            selection,
            thumb,
            lh,
            font,
            font_size,
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        pre: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.area.read(cx).focus_handle.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.area.clone()),
            cx,
        );
        let sx = self.area.read(cx).scroll_x;
        for q in pre.selection.drain(..) {
            window.paint_quad(q)
        }
        for (dy, line) in pre.lines.drain(..) {
            let _ = line.paint(
                point(bounds.left() - px(sx), bounds.top() + px(dy)),
                pre.lh,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        for q in pre.carets.drain(..) {
            window.paint_quad(q)
        }
        if let Some(t) = pre.thumb.take() {
            window.paint_quad(t)
        }
        let _ = (&pre.font, pre.font_size);
    }
}

impl Render for TextArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(window);
        let focused = self.focus_handle.is_focused(window);
        div()
            .id("text-area")
            .role(gpui::Role::MultilineTextInput)
            .aria_label("Metin alanı")
            .key_context("TextArea")
            .track_focus(&self.focus_handle(cx).tab_stop(true))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::doc_start))
            .on_action(cx.listener(Self::doc_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .size_full()
            .bg(p.panel)
            .border_1()
            .border_color(if focused { p.accent } else { p.line })
            .rounded(px(8.))
            .px(px(11.))
            .py(px(5.))
            .when(self.disabled, |d| d.opacity(0.6))
            .font_family(if self.mono {
                "Cascadia Mono"
            } else {
                "Segoe UI"
            })
            .text_size(px(12.))
            .line_height(px(18.6))
            .text_color(p.text)
            .overflow_hidden()
            .child(div().size_full().child(AreaElement { area: cx.entity() }))
    }
}

impl Focusable for TextArea {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    fn setup(cx: &mut TestAppContext) -> (Entity<TextArea>, &mut VisualTestContext) {
        cx.update(|cx| bind_keys(cx));
        let window = cx.add_window(|_, cx| TextArea::new(cx, true));
        let area = window.root(cx).unwrap();
        let vcx = VisualTestContext::from_window(window.into(), cx).into_mut();
        vcx.update(|window, cx| window.focus(&area.read(cx).focus_handle.clone(), cx));
        (area, vcx)
    }

    #[gpui::test]
    fn types_turkish_text_with_newlines_and_navigates(cx: &mut TestAppContext) {
        let (area, cx) = setup(cx);
        cx.simulate_input("şğüöçıİ");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("ikinci satır");
        cx.simulate_keystrokes("up");
        cx.simulate_keystrokes("end");
        cx.simulate_input("!");
        assert_eq!(
            area.read_with(cx, |a, _| a.text()),
            "şğüöçıİ!\nikinci satır"
        );
        cx.simulate_keystrokes("ctrl-a backspace");
        assert_eq!(area.read_with(cx, |a, _| a.text()), "");
    }

    #[gpui::test]
    fn backspace_removes_whole_grapheme_and_crlf_round_trips(cx: &mut TestAppContext) {
        let (area, cx) = setup(cx);
        area.update(cx, |a, cx| a.set_text("a\r\nb", cx));
        assert_eq!(area.read_with(cx, |a, _| a.text()), "a\r\nb");
        cx.simulate_keystrokes("ctrl-end");
        cx.simulate_input("e\u{301}");
        assert_eq!(area.read_with(cx, |a, _| a.content.clone()), "a\nbe\u{301}");
        cx.simulate_keystrokes("backspace");
        assert_eq!(area.read_with(cx, |a, _| a.content.clone()), "a\nb");
    }
}
