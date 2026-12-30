//! The cells of an Excel or CSV file.

use std::ops::Range;
use std::rc::Rc;

use arke_formats::office::{self, CellLook, HAlign, LineKind, Merge, VAlign};
use arke_ui::a11y::A11yExt as _;
use arke_ui::scrollbar::{self, ScrollbarDrag};
use arke_ui::text_input::{InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use comun::{f, menu, t};
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollHandle, ScrollEvent, SharedString, Window, div,
    point, prelude::*, px, rgb,
};

use crate::calc::{At, plain};
use crate::sheet::{Book, name_of};

const LEFT: f32 = 52.;
const TOP: f32 = 24.;

pub enum GridEvent {
    Changed,
    Say(&'static str),
    Menu(Point<Pixels>),
}

#[derive(Clone, Copy, PartialEq)]
enum Editing {
    No,
    Cell,
    Bar,
}

pub struct Grid {
    pub book: Book,
    pub page: usize,
    focus: FocusHandle,
    input: Entity<TextInput>,
    editing: Editing,
    head: At,
    anchor: At,
    drag: bool,
    scroll: ScrollHandle,
    bar: ScrollbarDrag,
    across: ScrollbarDrag,
    pub zoom: f32,
    /// Where each column and row starts, at 100%; one more than there are.
    cols: Vec<f32>,
    rows: Vec<f32>,
    pub find: String,
    pub found: Vec<At>,
}

impl EventEmitter<GridEvent> for Grid {}

impl Focusable for Grid {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn starts(sizes: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut at = 0.;
    std::iter::once(0.)
        .chain(sizes.map(|s| {
            at += s;
            at
        }))
        .collect()
}

impl Grid {
    pub fn new(book: Book, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("", cx).key_stop());
        cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => {
                if this.done(window, cx) {
                    this.step(1, 0, false, cx);
                }
            }
            InputEvent::Cancel => this.leave(window, cx),
            InputEvent::Changed => cx.notify(),
        })
        .detach();
        let page = book.tabs().next().map_or(0, |t| t.0);
        let mut me = Self {
            book,
            page,
            focus: cx.focus_handle(),
            input,
            editing: Editing::No,
            head: (0, 0),
            anchor: (0, 0),
            drag: false,
            scroll: ScrollHandle::new(),
            bar: ScrollbarDrag::default(),
            across: ScrollbarDrag::default(),
            zoom: 1.,
            cols: vec![],
            rows: vec![],
            find: String::new(),
            found: vec![],
        };
        me.measure();
        me
    }

    /// Sizes as the sheet sets them; where it does not, columns fit their text.
    fn measure(&mut self) {
        let view = &self.book.pages[self.page].view;
        let cols = (view.columns() + 6).clamp(16, office::SHEET_COLS as usize);
        let rows = if self.book.is_csv() { view.rows.len() + 40 } else { (view.rows.len() + 40).min(office::SHEET_ROWS as usize) };
        self.cols = starts((0..cols).map(|c| {
            view.col_width(c).map_or_else(
                || {
                    let longest = view.rows.iter().take(300).filter_map(|r| r.get(c)).map(|c| c.text.chars().count()).max().unwrap_or(0);
                    (longest as f32 * 7.2 + 14.).clamp(72., 320.)
                },
                |w| w as f32 / 100. * 7. + 5.,
            )
        }));
        self.rows = starts((0..rows).map(|r| {
            view.row_height(r).map_or_else(
                || {
                    // Rows no one set a height for grow with their letters.
                    let most = view.rows.get(r).into_iter().flatten().map(|c| (view.look(c).size, if view.look(c).wrap { c.text.matches('\n').count() + 1 } else { 1 })).fold(20., |h: f32, (s, n)| h.max(f32::from(s) / 100. * 20. * n as f32));
                    most.min(400.)
                },
                |h| h as f32 / 100. * 4. / 3.,
            )
        }));
    }

    fn chosen(&self) -> (At, At) {
        ((self.head.0.min(self.anchor.0), self.head.1.min(self.anchor.1)), (self.head.0.max(self.anchor.0), self.head.1.max(self.anchor.1)))
    }

    pub fn show_page(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing != Editing::No && !self.done(window, cx) {
            return;
        }
        self.page = page;
        self.measure();
        self.scroll.set_offset(point(px(0.), px(0.)));
        (self.head, self.anchor) = ((0, 0), (0, 0));
        self.look();
        cx.notify();
    }

    fn go(&mut self, to: At, select: bool, cx: &mut Context<Self>) {
        self.head = if select { to } else { self.book.pages[self.page].whole(to) };
        if !select {
            self.anchor = self.head;
        }
        // Into view, with the row and column it is in.
        let view = self.scroll.bounds().size;
        let o = self.scroll.offset();
        let near = |at: &[f32], n: u32, view: Pixels, now: Pixels| {
            let n = (n as usize).min(at.len() - 2);
            let (a, b) = (px(at[n] * self.zoom), px(at[n + 1] * self.zoom));
            if a < -now { -a } else if b > -now + view { (view - b).min(-a + view - (b - a)) } else { now }
        };
        if view.width > px(0.) {
            self.scroll.set_offset(point(near(&self.cols, to.1, view.width, o.x), near(&self.rows, to.0, view.height, o.y)));
        }
        cx.notify();
    }

    fn step(&mut self, down: i64, right: i64, select: bool, cx: &mut Context<Self>) {
        let from = self.head;
        // From merged cells the step is past all of them.
        let m = self.book.pages[self.page].view.merges.iter().find(|m| (m.row, m.col) == from).filter(|_| !select);
        let (h, w) = m.map_or((1, 1), |m| (i64::from(m.rows), i64::from(m.cols)));
        let go = |n: u32, by: i64, size: i64, last: usize| u32::try_from((i64::from(n) + if by == 1 { size } else { by }).clamp(0, last as i64)).unwrap_or(0);
        self.go((go(from.0, down, h, self.rows.len() - 2), go(from.1, right, w, self.cols.len() - 2)), select, cx);
    }

    /// To the end of what is written that way, as Ctrl and an arrow do.
    fn jump(&self, down: i64, right: i64) -> At {
        let full = |at: At| !self.book.shown(self.page, at).is_empty();
        let next = |at: At| {
            let r = u32::try_from(i64::from(at.0) + down).ok().filter(|r| (*r as usize) < self.rows.len() - 1)?;
            let c = u32::try_from(i64::from(at.1) + right).ok().filter(|c| (*c as usize) < self.cols.len() - 1)?;
            Some((r, c))
        };
        let mut at = self.head;
        let run = full(at) && next(at).is_some_and(full);
        while let Some(n) = next(at) {
            if run && !full(n) {
                break;
            }
            at = n;
            if !run && full(n) {
                break;
            }
        }
        // Past the last one there is only empty room.
        if !run && !full(at) { self.head } else { at }
    }

    // ---- Changes ----

    fn edit(&mut self, place: Editing, text: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.book.written(self.page, self.head);
        let text = text.map_or(now, str::to_owned);
        self.anchor = self.head;
        self.editing = place;
        self.input.update(cx, |i, cx| {
            let end = text.len();
            i.set_text(text, cx);
            i.select_range(end..end, cx);
        });
        self.input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = Editing::No;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Writes what was typed. `false`: it could not be, and is still there to change.
    pub fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editing == Editing::No {
            return true;
        }
        let text = self.input.read(cx).text().to_owned();
        self.leave(window, cx);
        self.put(&[(self.head, text)], cx)
    }

    fn put(&mut self, all: &[(At, String)], cx: &mut Context<Self>) -> bool {
        match self.book.set(self.page, all) {
            Ok(()) => {
                let was = (self.book.pages[self.page].view.rows.len() + 20 > self.rows.len(), self.book.pages[self.page].view.columns() + 2 > self.cols.len());
                if was.0 || was.1 {
                    self.measure();
                }
                self.look();
                cx.emit(GridEvent::Changed);
                cx.notify();
                true
            }
            Err(why) => {
                cx.emit(GridEvent::Say(why));
                false
            }
        }
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let (a, b) = self.chosen();
        let b = (b.0.min(u32::try_from(self.rows.len()).unwrap_or(u32::MAX)), b.1);
        let all: Vec<(At, String)> = (a.0..=b.0).flat_map(|r| (a.1..=b.1).map(move |c| (r, c))).filter(|at| !self.book.written(self.page, *at).is_empty()).map(|at| (at, String::new())).collect();
        self.put(&all, cx);
    }

    pub fn copy(&self, cx: &mut Context<Self>) {
        let (a, b) = self.chosen();
        let last = u32::try_from(self.book.pages[self.page].view.rows.len()).unwrap_or(u32::MAX).max(a.0 + 1) - 1;
        let row = |r: u32| (a.1..=b.1).map(|c| self.quoted((r, c))).collect::<Vec<_>>().join("\t");
        cx.write_to_clipboard(ClipboardItem::new_string((a.0..=b.0.min(last)).map(row).collect::<Vec<_>>().join("\r\n")));
    }

    fn quoted(&self, at: At) -> String {
        let s = self.book.shown(self.page, at);
        if s.contains(['\t', '\n', '"']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_owned() }
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        let text = text.replace("\r\n", "\n");
        let from = self.chosen().0;
        let mut all = vec![];
        let (mut r, mut c, mut cell, mut quoted) = (0, 0, String::new(), false);
        let mut chars = text.strip_suffix('\n').unwrap_or(&text).chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '"' if quoted && chars.next_if_eq(&'"').is_some() => cell.push('"'),
                '"' if quoted => quoted = false,
                '"' if cell.is_empty() => quoted = true,
                '\t' | '\n' if !quoted => {
                    all.push(((from.0 + r, from.1 + c), std::mem::take(&mut cell)));
                    (r, c) = if ch == '\n' { (r + 1, 0) } else { (r, c + 1) };
                }
                ch => cell.push(ch),
            }
        }
        all.push(((from.0 + r, from.1 + c), cell));
        if self.put(&all, cx)
            && let Some(last) = all.last()
        {
            self.anchor = from;
            self.head = last.0;
        }
    }

    pub fn undo(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some((page, at)) = self.book.undo(forward) {
            if page != self.page {
                self.page = page;
                self.measure();
            }
            self.go(at, false, cx);
            self.look();
            cx.emit(GridEvent::Changed);
        }
    }

    pub fn resize(&mut self, by: f32, cx: &mut Context<Self>) {
        self.zoom = if by == 0. { 1. } else { ((self.zoom + by) * 10.).round().clamp(4., 30.) / 10. };
        cx.notify();
    }

    // ---- Looking for ----

    pub fn look(&mut self) {
        self.found = if self.find.is_empty() {
            vec![]
        } else {
            let rows = &self.book.pages[self.page].view.rows;
            rows.iter().enumerate().flat_map(|(r, row)| row.iter().enumerate().filter(|(_, c)| !crate::page::places(&c.text, &self.find).is_empty()).map(move |(c, _)| (r as u32, c as u32))).collect()
        };
    }

    pub fn next(&mut self, back: bool, cx: &mut Context<Self>) -> Option<usize> {
        let at = self.head;
        let i = if back { self.found.iter().rposition(|f| *f < at).or_else(|| self.found.len().checked_sub(1)) } else { self.found.iter().position(|f| *f > at).or_else(|| (!self.found.is_empty()).then_some(0)) }?;
        self.go(self.found[i], false, cx);
        Some(i)
    }

    /// Of the numbers chosen: their sum, average and how many they are.
    pub fn sums(&self) -> Option<SharedString> {
        let (a, b) = self.chosen();
        if a == b {
            return None;
        }
        let last = u32::try_from(self.book.pages[self.page].view.rows.len()).unwrap_or(u32::MAX);
        let all: Vec<f64> = (a.0..=b.0.min(last)).flat_map(|r| (a.1..=b.1).map(move |c| (r, c))).filter_map(|at| self.book.number(self.page, at)).collect();
        if all.len() < 2 {
            return None;
        }
        let sum: f64 = all.iter().sum();
        let say = |n: f64| {
            let n = plain((n * 100.).round() / 100.);
            if comun::lang::romanian() { n.replace('.', ",") } else { n }
        };
        Some(f("Suma: {}   Media: {}   Numere: {}", &[&say(sum), &say(sum / all.len() as f64), &all.len()]).into())
    }

    // ---- Keys and mouse ----

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        let (ctrl, shift) = (m.control && !m.alt, m.shift);
        let key = e.keystroke.key.as_str();
        if self.editing != Editing::No {
            if key == "tab" && self.done(window, cx) {
                self.step(0, if shift { -1 } else { 1 }, false, cx);
                cx.stop_propagation();
            }
            return;
        }
        if m.platform || (m.alt && !m.control) {
            return;
        }
        let screen = ((f32::from(self.scroll.bounds().size.height) / 20. / self.zoom) as i64 - 1).max(1);
        match key {
            "left" | "right" | "up" | "down" => {
                let (d, r) = match key {
                    "left" => (0, -1),
                    "right" => (0, 1),
                    "up" => (-1, 0),
                    _ => (1, 0),
                };
                if ctrl { self.go(self.jump(d, r), shift, cx) } else { self.step(d, r, shift, cx) }
            }
            "tab" => self.step(0, if shift { -1 } else { 1 }, false, cx),
            "pageup" => self.step(-screen, 0, shift, cx),
            "pagedown" => self.step(screen, 0, shift, cx),
            "home" => self.go((if ctrl { 0 } else { self.head.0 }, 0), shift, cx),
            "end" if ctrl => {
                let v = &self.book.pages[self.page].view;
                self.go((v.rows.len().saturating_sub(1) as u32, v.columns().saturating_sub(1) as u32), shift, cx);
            }
            "enter" | "f2" => self.edit(Editing::Cell, None, window, cx),
            "delete" | "backspace" => self.clear(cx),
            "a" if ctrl => {
                let v = &self.book.pages[self.page].view;
                self.head = (v.rows.len().saturating_sub(1) as u32, v.columns().saturating_sub(1) as u32);
                self.anchor = (0, 0);
                cx.notify();
            }
            "c" if ctrl => self.copy(cx),
            "x" if ctrl => {
                self.copy(cx);
                self.clear(cx);
            }
            "v" if ctrl => self.paste(cx),
            "z" if ctrl => self.undo(shift, cx),
            "y" if ctrl => self.undo(true, cx),
            "+" | "=" if ctrl => self.resize(0.1, cx),
            "-" if ctrl => self.resize(-0.1, cx),
            "0" if ctrl => self.resize(0., cx),
            _ => {
                // Letters start writing over what is there.
                let Some(text) = e.keystroke.key_char.as_deref().filter(|c| !ctrl && !c.is_empty() && !c.chars().any(char::is_control)) else { return };
                self.edit(Editing::Cell, Some(text), window, cx);
            }
        }
        cx.stop_propagation();
    }

    fn hit(&self, at: Point<Pixels>) -> At {
        let b = self.scroll.bounds();
        let o = self.scroll.offset();
        let find = |starts: &[f32], v: Pixels| (starts.partition_point(|s| *s <= f32::from(v) / self.zoom).saturating_sub(1)).min(starts.len() - 2) as u32;
        (find(&self.rows, at.y - b.top() - o.y), find(&self.cols, at.x - b.left() - o.x))
    }

    fn press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.hit(e.position);
        if self.editing != Editing::No && !self.done(window, cx) {
            return;
        }
        self.focus.focus(window, cx);
        self.go(at, e.modifiers.shift, cx);
        if e.click_count == 2 {
            self.edit(Editing::Cell, None, window, cx);
        } else {
            self.drag = true;
        }
    }

    fn moved(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag && e.pressed_button == Some(MouseButton::Left) {
            let at = self.hit(e.position);
            if at != self.head {
                self.go(at, true, cx);
            }
        } else {
            self.drag = false;
        }
    }

    /// A whole row or column, from its name.
    fn whole(&mut self, row: Option<u32>, col: Option<u32>, m: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing != Editing::No && !self.done(window, cx) {
            return;
        }
        self.focus.focus(window, cx);
        let last = (self.rows.len() as u32 - 2, self.cols.len() as u32 - 2);
        if !m.shift {
            self.anchor = (row.unwrap_or(0), col.unwrap_or(0));
        }
        self.head = (row.unwrap_or(last.0), col.unwrap_or(last.1));
        cx.notify();
    }

    // ---- Drawing ----

    fn rect(&self, at: At, rows: u32, cols: u32) -> (f32, f32, f32, f32) {
        let of = |s: &[f32], a: u32, n: u32| {
            let last = s.len() - 1;
            let (a, b) = (s[(a as usize).min(last)], s[((a + n) as usize).min(last)]);
            ((a * self.zoom).round(), (b * self.zoom).round())
        };
        let ((x, x2), (y, y2)) = (of(&self.cols, at.1, cols), of(&self.rows, at.0, rows));
        (x, y, x2 - x, y2 - y)
    }

    fn draw_cell(&self, at: At, m: Option<&Merge>, out: &mut Vec<AnyElement>, texts: &mut Vec<AnyElement>) {
        let view = &self.book.pages[self.page].view;
        let Some(cell) = view.rows.get(at.0 as usize).and_then(|r| r.get(at.1 as usize)) else { return };
        let look: &CellLook = view.look(cell);
        let (rows, cols) = m.map_or((1, 1), |m| (m.rows, m.cols));
        let (x, y, w, h) = self.rect(at, rows, cols);
        let part = |x: f32, y: f32, w: f32, h: f32| div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h));
        if look.fill.is_some() || m.is_some() {
            out.push(part(x, y, w - 1., h - 1.).bg(rgb(look.fill.unwrap_or(0xFF_FF_FF))).into_any_element());
        }
        let b = &look.borders;
        for (line, side) in [(b.left, 0), (b.right, 1), (b.top, 2), (b.bottom, 3)] {
            let Some(l) = line else { continue };
            let t = f32::from(l.width);
            let color = rgb(l.color.unwrap_or(0x30_30_30));
            let line = match side {
                0 => part(x - 1., y - 1., t, h + 1.),
                1 => part(x + w - 1., y - 1., t, h + 1.),
                2 => part(x - 1., y - 1., w + 1., t),
                _ => part(x - 1., y + h - 1., w + 1., t),
            };
            texts.push(if matches!(l.kind, LineKind::Dashed | LineKind::Dotted) { line.bg(gpui::Hsla::from(color).opacity(0.5)) } else { line.bg(color) }.into_any_element());
        }
        if cell.text.is_empty() {
            return;
        }
        let align = match look.horizontal {
            HAlign::Center => 1,
            HAlign::Right => 2,
            HAlign::Left => 0,
            _ if cell.numeric => 2,
            _ => 0,
        };
        // Long text goes on over the empty cells after it.
        let mut wide = w;
        if align == 0 && !look.wrap && !cell.numeric && m.is_none() {
            let row = &view.rows[at.0 as usize];
            for c in at.1 + 1..(at.1 + 24).min(self.cols.len() as u32 - 1) {
                if row.get(c as usize).is_some_and(|c| !c.text.is_empty()) {
                    break;
                }
                wide += self.rect((at.0, c), 1, 1).2;
            }
        }
        let size = 14.7 * f32::from(look.size) / 100. * self.zoom;
        texts.push(
            part(x, y, wide - 1., h - 1.)
                .px(px(3. * self.zoom))
                .overflow_hidden()
                .flex()
                .map(|d| match align {
                    1 => d.justify_center(),
                    2 => d.justify_end(),
                    _ => d,
                })
                .map(|d| match look.vertical {
                    Some(VAlign::Top) => d.items_start(),
                    None | Some(VAlign::Bottom) => d.items_end(),
                    Some(_) => d.items_center(),
                })
                .text_size(px(size))
                .line_height(px((size * 1.3).round()))
                .when(look.bold, |d| d.font_weight(FontWeight::BOLD))
                .when(look.italic, gpui::Styled::italic)
                .when(look.underline, gpui::Styled::underline)
                .when(look.strike, gpui::Styled::line_through)
                .when_some(look.color, |d, c| d.text_color(rgb(c)))
                .child(div().when(!look.wrap, |d| d.flex_none().whitespace_nowrap()).when(look.wrap, |d| d.w_full()).when(align == 1, gpui::Styled::text_center).when(align == 2, gpui::Styled::text_right).child(cell.text.clone()))
                .into_any_element(),
        );
    }

    fn seen(&self, starts: &[f32], offset: Pixels, view: Pixels) -> Range<u32> {
        let a = f32::from(-offset) / self.zoom;
        let b = a + f32::from(view).max(200.) / self.zoom;
        let from = starts.partition_point(|s| *s <= a).saturating_sub(1);
        let to = starts.partition_point(|s| *s < b).min(starts.len() - 1);
        from as u32..to as u32
    }

    fn formula_bar(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let text: SharedString = if self.editing == Editing::Cell { self.input.read(cx).text().to_owned() } else { self.book.written(self.page, self.head).replace('\n', " ") }.into();
        div()
            .flex_none()
            .h(px(36.))
            .px(theme::s_12())
            .flex()
            .items_center()
            .gap(theme::s_12())
            .border_b_1()
            .border_color(theme::line())
            .child(div().w(px(52.)).flex_none().text_color(theme::text_muted()).child(name_of(self.head)))
            .child(if self.editing == Editing::Bar {
                div().flex_1().min_w_0().child(self.input.clone()).into_any_element()
            } else {
                div().id("bar").a11y_button(t("Ce scrie în celulă")).flex_1().min_w_0().h_full().flex().items_center().cursor_text().on_click(cx.listener(|this, _, window, cx| if this.editing == Editing::No { this.edit(Editing::Bar, None, window, cx) })).child(div().truncate().child(text)).into_any_element()
            })
            .when(self.editing != Editing::No && window.is_window_active(), |d| d.child(div().text_size(theme::fs_12()).text_color(theme::text_subtle()).child(t("Enter scrie, Esc renunță"))))
            .into_any_element()
    }
}

impl Render for Grid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (view, o) = (self.scroll.bounds().size, self.scroll.offset());
        let rows = self.seen(&self.rows, o.y, view.height);
        let cols = self.seen(&self.cols, o.x, view.width);
        let page = &self.book.pages[self.page];
        let (mut fills, mut texts) = (vec![], vec![]);
        let part = |(x, y, w, h): (f32, f32, f32, f32)| div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h));
        if !page.view.no_gridlines {
            let grid = rgb(0xE1_E1_E1);
            let (left, top, ..) = self.rect((rows.start, cols.start), 1, 1);
            let (right, bottom, ..) = self.rect((rows.end, cols.end), 1, 1);
            fills.extend(cols.clone().map(|c| part((self.rect((0, c), 1, 1).0 + self.rect((0, c), 1, 1).2 - 1., top, 1., bottom - top)).bg(grid).into_any_element()));
            fills.extend(rows.clone().map(|r| part((left, self.rect((r, 0), 1, 1).1 + self.rect((r, 0), 1, 1).3 - 1., right - left, 1.)).bg(grid).into_any_element()));
        }
        let merges: Vec<Merge> = page.view.merges.iter().filter(|m| m.row < rows.end && rows.start < m.row + m.rows && m.col < cols.end && cols.start < m.col + m.cols).copied().collect();
        // Text may come in from a cell to the left of what is seen.
        for r in rows.clone() {
            for c in cols.start.saturating_sub(12)..cols.end {
                if !merges.iter().any(|m| (m.row..m.row + m.rows).contains(&r) && (m.col..m.col + m.cols).contains(&c)) {
                    self.draw_cell((r, c), None, &mut fills, &mut texts);
                }
            }
        }
        for m in &merges {
            self.draw_cell((m.row, m.col), Some(m), &mut fills, &mut texts);
        }
        for at in self.found.iter().filter(|at| rows.contains(&at.0) && cols.contains(&at.1)) {
            fills.push(part(self.rect(*at, 1, 1)).bg(rgb(0xFF_E0_7A)).into_any_element());
        }
        let (a, b) = self.chosen();
        let mut frame = self.rect(a, b.0 - a.0 + 1, b.1 - a.1 + 1);
        if a == b
            && let Some(m) = merges.iter().find(|m| (m.row, m.col) == a)
        {
            frame = self.rect(a, m.rows, m.cols);
        }
        let mark = part((frame.0 - 1., frame.1 - 1., frame.2 + 1., frame.3 + 1.)).border_2().border_color(theme::signal()).when(a != b, |d| d.bg(theme::signal().opacity(0.12)));
        let editor = (self.editing == Editing::Cell).then(|| {
            div()
                .absolute()
                .left(px(frame.0 - 1.))
                .top(px(frame.1 - 1.))
                .min_w(px(frame.2.max(160.)))
                .h(px(frame.3.max(24.) + 1.))
                .px(px(4.))
                .flex()
                .items_center()
                .bg(theme::overlay())
                .border_2()
                .border_color(theme::signal())
                .text_color(theme::text())
                .shadow(theme::elev_2())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(div().w_full().child(self.input.clone()))
        });
        let wide = self.cols.last().copied().unwrap_or(0.) * self.zoom;
        let high = self.rows.last().copied().unwrap_or(0.) * self.zoom;
        let name = |on: bool| div().absolute().flex().items_center().justify_center().text_size(theme::fs_12()).text_color(if on { theme::text() } else { theme::text_muted() }).border_color(theme::line()).when(on, |d| d.bg(theme::wash_strong()).font_weight(theme::FW_STRONG));
        let tabs: Vec<(usize, String)> = self.book.tabs().map(|(i, n)| (i, n.to_owned())).collect();
        let bar = self.formula_bar(window, cx);
        div()
            .id("grid")
            .size_full()
            .flex()
            .flex_col()
            .ui_font()
            .track_focus(&self.focus)
            .key_context("Grid")
            .on_key_down(cx.listener(Self::key))
            .child(bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div().absolute().top_0().left(px(LEFT)).right_0().h(px(TOP)).overflow_hidden().border_b_1().border_color(theme::line()).children(cols.clone().map(|c| {
                            let (x, _, w, _) = self.rect((0, c), 1, 1);
                            name((a.1..=b.1).contains(&c)).id(("col", c as usize)).left(px(x) + o.x).top_0().w(px(w)).h_full().border_r_1().child(office::column_name(c)).on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| this.whole(None, Some(c), e.modifiers, window, cx)))
                        })),
                    )
                    .child(
                        div().absolute().top(px(TOP)).left_0().bottom_0().w(px(LEFT)).overflow_hidden().border_r_1().border_color(theme::line()).children(rows.clone().map(|r| {
                            let (_, y, _, h) = self.rect((r, 0), 1, 1);
                            name((a.0..=b.0).contains(&r)).id(("row", r as usize)).top(px(y) + o.y).left_0().h(px(h)).w_full().border_b_1().child((r + 1).to_string()).on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| this.whole(Some(r), None, e.modifiers, window, cx)))
                        })),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(TOP))
                            .left(px(LEFT))
                            .right_0()
                            .bottom_0()
                            .child(
                                div()
                                    .id("cells")
                                    .size_full()
                                    .overflow_scroll()
                                    .track_scroll(&self.scroll)
                                    .bg(rgb(0xFF_FF_FF))
                                    .text_color(rgb(0x1A_1A_1A))
                                    .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
                                    .on_mouse_move(cx.listener(Self::moved))
                                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = false))
                                    .on_mouse_down(
                                        menu::BUTTON,
                                        cx.listener(|this, e: &MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            let at = this.hit(e.position);
                                            let (a, b) = this.chosen();
                                            if this.editing != Editing::No && !this.done(window, cx) {
                                                return;
                                            }
                                            this.focus.focus(window, cx);
                                            if !((a.0..=b.0).contains(&at.0) && (a.1..=b.1).contains(&at.1)) {
                                                this.go(at, false, cx);
                                            }
                                            cx.emit(GridEvent::Menu(e.position));
                                        }),
                                    )
                                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                                        if e.modifiers.control {
                                            cx.stop_propagation();
                                            let by = f32::from(e.delta.pixel_delta(px(20.)).y);
                                            if by != 0. {
                                                this.resize(0.1 * by.signum(), cx);
                                            }
                                        } else {
                                            cx.notify();
                                        }
                                    }))
                                    .child(div().relative().w(px(wide)).h(px(high)).children(fills).children(texts).child(mark).children(editor)),
                            )
                            .child(crate::page::again(cx.weak_entity(), self.scroll.clone(), view))
                            .child(scrollbar::scrollbar(self.scroll.clone(), Rc::clone(&self.bar)))
                            .child(scrollbar::hscrollbar(self.scroll.clone(), Rc::clone(&self.across))),
                    ),
            )
            .when(tabs.len() > 1, |d| {
                d.child(div().id("tabs").flex_none().h(px(36.)).px(theme::s_12()).flex().items_center().gap(theme::s_4()).overflow_x_scroll().border_t_1().border_color(theme::line()).children(tabs.into_iter().map(|(i, name)| {
                    let on = i == self.page;
                    div()
                        .id(("tab", i))
                        .a11y_toggle(name.clone(), on)
                        .flex_none()
                        .px(theme::s_12())
                        .py(theme::s_4())
                        .rounded(theme::r_8())
                        .cursor_pointer()
                        .when(on, |d| d.bg(theme::wash_strong()).font_weight(theme::FW_STRONG))
                        .when(!on, |d| d.text_color(theme::text_muted()).hover(|s| s.bg(theme::wash())))
                        .on_click(cx.listener(move |this, _, window, cx| this.show_page(i, window, cx)))
                        .child(name)
                })))
            })
    }
}
