//! Where the text is written: only the lines in view are laid out, so a long file is as quick as
//! a short one.

use std::ops::Range;
use std::time::Duration;

use arke_ui::assets::Icon;
use arke_ui::components::MenuRow;
use arke_ui::motion;
use arke_ui::theme;
use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollEvent, SharedString, StrikethroughStyle, TextAlign, TextRun, UTF16Selection, Window, WrappedLine, anchored, canvas, deferred, div, fill, point, prelude::*, px, size,
};

use crate::doc::{self, Doc};

/// Between the edge and the text.
const PAD: f32 = 32.;
/// Under the last line.
const BELOW: f32 = 48.;
const BAR: f32 = 14.;
const BLINK: Duration = Duration::from_millis(530);
/// The caret stops blinking after this many turns, so a window left open costs nothing.
const BLINKS: u32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    Changed,
    /// Ctrl and the wheel, or plus and minus.
    Resized,
}

/// One line of the text, wrapped.
struct Laid {
    line: WrappedLine,
    /// Where each of its rows starts.
    rows: Vec<usize>,
    height: f32,
}

impl Laid {
    fn full(&self) -> f32 {
        self.height * self.rows.len() as f32
    }
    /// The row an index is on: where one ends and the next starts, `lead` says the next.
    fn row(&self, at: usize, lead: bool) -> usize {
        let r = self.rows.partition_point(|s| *s <= at) - 1;
        if r > 0 && self.rows[r] == at && !lead { r - 1 } else { r }
    }
    fn end(&self, row: usize) -> usize {
        self.rows.get(row + 1).copied().unwrap_or(self.line.len())
    }
    fn place(&self, at: usize, lead: bool) -> (f32, f32) {
        let row = self.row(at, lead);
        let x = if self.rows[row] == at { 0. } else { self.line.position_for_index(at, px(self.height)).map_or(0., |p| f32::from(p.x)) };
        (x, row as f32 * self.height)
    }
    /// The index nearest to `x` on a row, and whether it leads that row.
    fn nearest(&self, row: usize, x: f32) -> (usize, bool) {
        let at = self.line.closest_index_for_position(point(px(x.max(0.)), px((row as f32 + 0.5) * self.height)), px(self.height)).unwrap_or_else(|e| e);
        (at, row > 0 && at == self.rows[row])
    }
}

struct Frame {
    lines: Vec<(usize, f32, Laid)>,
    bar: Option<(f32, f32)>,
}

pub struct Editor {
    pub doc: Doc,
    focus: FocusHandle,
    /// A note: its first line is a title, and lists tick and go on by themselves.
    note: bool,
    mono: bool,
    pub size: f32,
    /// Between the edge and the text, when it is not the usual.
    pub pad: f32,
    placeholder: SharedString,
    marked: Option<Range<usize>>,
    /// The caret is before the row's first letter rather than after the last of the one above.
    lead: bool,
    goal: Option<f32>,
    /// The first line in view, and how much of it is above the edge.
    top: usize,
    off: f32,
    bounds: Bounds<Pixels>,
    reveal: bool,
    selecting: Option<Point<Pixels>>,
    bar_grab: Option<f32>,
    bar: Option<(f32, f32)>,
    pub found: Vec<Range<usize>>,
    menu: Option<Point<Pixels>>,
    dark: bool,
    blink: u32,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Editor {
    pub fn new(size: f32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.on_focus(&focus, window, |this, _, cx| this.wake(cx)).detach();
        cx.on_blur(&focus, window, |this, _, cx| {
            this.menu = None;
            cx.notify();
        })
        .detach();
        Self {
            doc: Doc::new(String::new()),
            focus,
            note: true,
            mono: false,
            size,
            pad: PAD,
            placeholder: SharedString::default(),
            marked: None,
            lead: false,
            goal: None,
            top: 0,
            off: 0.,
            bounds: Bounds::default(),
            reveal: false,
            selecting: None,
            bar_grab: None,
            bar: None,
            found: vec![],
            menu: None,
            dark: false,
            blink: 0,
        }
    }

    /// Other text, from its beginning (or, with `keep`, about where it was).
    pub fn open(&mut self, text: String, note: bool, mono: bool, placeholder: &'static str, keep: bool, cx: &mut Context<Self>) {
        let head = if keep { self.doc.head } else { 0 };
        self.doc = Doc::new(text);
        let mut at = head.min(self.doc.text().len());
        while !self.doc.text().is_char_boundary(at) {
            at -= 1;
        }
        self.doc.go(at, false);
        (self.note, self.mono, self.placeholder) = (note, mono, placeholder.into());
        (self.marked, self.goal, self.menu, self.lead) = (None, None, None, false);
        self.found.clear();
        if !keep {
            (self.top, self.off) = (0, 0.);
        }
        cx.notify();
    }

    fn wake(&mut self, cx: &mut Context<Self>) {
        self.dark = false;
        self.blink += 1;
        let turn = self.blink;
        cx.spawn(async move |this, cx| {
            for _ in 0..BLINKS {
                cx.background_executor().timer(BLINK).await;
                let on = this.update(cx, |this, cx| {
                    let ours = this.blink == turn;
                    if ours {
                        this.dark = !this.dark;
                        cx.notify();
                    }
                    ours
                });
                if !on.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.moved(cx);
        cx.emit(EditorEvent::Changed);
    }
    fn moved(&mut self, cx: &mut Context<Self>) {
        self.goal = None;
        self.lead = false;
        self.reveal = true;
        self.menu = None;
        self.wake(cx);
    }

    pub fn list(&mut self, cx: &mut Context<Self>) {
        self.doc.list();
        self.changed(cx);
    }

    /// Selects the next of the places found, after the caret.
    pub fn next_found(&mut self, back: bool, cx: &mut Context<Self>) {
        let sel = self.doc.selection();
        let next = if back { self.found.iter().rev().find(|r| r.end <= sel.start).or(self.found.last()) } else { self.found.iter().find(|r| r.start >= sel.end).or(self.found.first()) };
        if let Some(r) = next.cloned() {
            self.doc.go(r.start, false);
            self.doc.go(r.end, true);
            self.moved(cx);
        }
    }

    pub fn resize(&mut self, by: f32, cx: &mut Context<Self>) {
        self.size = if by == 0. { crate::SIZE } else { (self.size + by).clamp(10., 40.) };
        cx.emit(EditorEvent::Resized);
        cx.notify();
    }

    fn width(&self) -> f32 {
        (f32::from(self.bounds.size.width) - self.pad * 2.).max(80.)
    }

    fn lay(&self, i: usize, window: &Window) -> Laid {
        let range = self.doc.line(i);
        let text = &self.doc.text()[range];
        let is_title = self.note && i == 0;
        let font = |w: FontWeight| {
            let mut f = theme::ui_font_at(w);
            if self.mono {
                f.family = "Consolas".into();
            }
            f
        };
        let run = |len: usize, color: Hsla, struck: bool| TextRun {
            len,
            font: font(if is_title { theme::FW_STRONG } else { FontWeight::NORMAL }),
            color,
            background_color: None,
            underline: None,
            strikethrough: struck.then(|| StrikethroughStyle { thickness: px(1.), color: Some(theme::text_subtle().into()) }),
        };
        let runs = match self.doc.ticked(i).filter(|_| self.note) {
            Some(done) => {
                let mark = text.find(['☐', '☑']).unwrap_or(0) + doc::TODO.len();
                let rest = if done { theme::text_subtle() } else { theme::text() };
                let mut hidden = run(mark, gpui::transparent_black(), false);
                // Both boxes from the one font, so they are as wide; they are drawn by `paint`.
                hidden.font.family = "Segoe UI Symbol".into();
                vec![hidden, run(text.len() - mark, rest.into(), done)]
            }
            None => vec![run(text.len(), theme::text().into(), false)],
        };
        let size = if is_title { (self.size * 1.45).round() } else { self.size };
        let height = (size * 1.55).round();
        // A tab is drawn as wide as a few spaces by the font itself.
        let line = window.text_system().shape_text(SharedString::from(text.to_owned()), px(size), &runs, Some(px(self.width())), None).ok().and_then(|mut l| l.pop()).unwrap_or_default();
        let starts = line.wrap_boundaries().iter().filter_map(|b| Some(line.runs().get(b.run_ix)?.glyphs.get(b.glyph_ix)?.index));
        let rows = std::iter::once(0).chain(starts).collect();
        Laid { line, rows, height }
    }

    fn view(&self) -> f32 {
        f32::from(self.bounds.size.height)
    }

    fn scroll(&mut self, by: f32, window: &Window) {
        self.off += by;
        while self.off < 0. && self.top > 0 {
            self.top -= 1;
            self.off += self.lay(self.top, window).full();
        }
        self.off = self.off.max(0.);
        loop {
            let h = self.lay(self.top, window).full();
            if self.off < h || self.top + 1 >= self.doc.line_count() {
                break;
            }
            self.off -= h;
            self.top += 1;
        }
        self.hold(window);
    }

    /// Not past the end.
    fn hold(&mut self, window: &Window) {
        self.top = self.top.min(self.doc.line_count() - 1);
        let mut left = (self.view() - BELOW).max(20.);
        for i in (0..self.doc.line_count()).rev() {
            let h = self.lay(i, window).full();
            if h >= left {
                if (self.top, self.off) > (i, h - left) {
                    (self.top, self.off) = (i, h - left);
                }
                return;
            }
            left -= h;
            if i < self.top {
                (self.top, self.off) = (i, 0.);
            }
        }
        (self.top, self.off) = (0, 0.);
    }

    fn bring_caret(&mut self, window: &Window) {
        let i = self.doc.line_of(self.doc.head);
        let laid = self.lay(i, window);
        let (_, y) = laid.place(self.doc.head - self.doc.line(i).start, self.lead);
        if (i, y) < (self.top, self.off) {
            (self.top, self.off) = (i, y);
            return;
        }
        // How far below the top edge the caret's row ends; far away is all that matters then.
        let mut below = y + laid.height - self.off;
        for k in self.top..i {
            below += self.lay(k, window).full();
            if below > self.view() * 4. {
                break;
            }
        }
        if below > self.view() * 4. {
            (self.top, self.off) = (i, y);
            self.scroll(-self.view() / 2., window);
        } else if below > self.view() - 8. {
            self.scroll(below - self.view() + 8., window);
        }
    }

    fn hit(&self, at: Point<Pixels>, window: &Window) -> (usize, bool) {
        let x = f32::from(at.x - self.bounds.left()) - self.pad;
        let mut y = f32::from(at.y - self.bounds.top()).max(0.) + self.off;
        for i in self.top..self.doc.line_count() {
            let laid = self.lay(i, window);
            if y < laid.full() {
                let (n, lead) = laid.nearest((y / laid.height) as usize, x);
                return (self.doc.line(i).start + n, lead);
            }
            y -= laid.full();
        }
        (self.doc.text().len(), false)
    }

    /// The caret `rows` up or down, under where it was.
    fn by_rows(&mut self, rows: isize, select: bool, window: &Window, cx: &mut Context<Self>) {
        let mut i = self.doc.line_of(self.doc.head);
        let mut laid = self.lay(i, window);
        let at = self.doc.head - self.doc.line(i).start;
        let x = self.goal.unwrap_or_else(|| laid.place(at, self.lead).0);
        let mut row = laid.row(at, self.lead);
        for _ in 0..rows.abs() {
            if rows < 0 {
                if row > 0 {
                    row -= 1;
                } else if i > 0 {
                    i -= 1;
                    laid = self.lay(i, window);
                    row = laid.rows.len() - 1;
                } else {
                    self.doc.go(0, select);
                    self.moved(cx);
                    return;
                }
            } else if row + 1 < laid.rows.len() {
                row += 1;
            } else if i + 1 < self.doc.line_count() {
                i += 1;
                laid = self.lay(i, window);
                row = 0;
            } else {
                self.doc.go(self.doc.text().len(), select);
                self.moved(cx);
                return;
            }
        }
        let (n, lead) = laid.nearest(row, x);
        self.doc.go(self.doc.line(i).start + n, select);
        self.moved(cx);
        (self.goal, self.lead) = (Some(x), lead);
    }

    fn row_edge(&mut self, end: bool, select: bool, window: &Window, cx: &mut Context<Self>) {
        let i = self.doc.line_of(self.doc.head);
        let laid = self.lay(i, window);
        let start = self.doc.line(i).start;
        let row = laid.row(self.doc.head - start, self.lead);
        let to = if end { laid.end(row) } else { laid.rows[row] };
        self.doc.go(start + to, select);
        self.moved(cx);
        self.lead = !end;
    }

    pub fn copy(&self, cx: &mut Context<Self>) {
        if !self.doc.selection().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.doc.selected().replace('\n', "\r\n")));
        }
    }
    fn cut(&mut self, cx: &mut Context<Self>) {
        if !self.doc.selection().is_empty() {
            self.copy(cx);
            self.doc.insert("");
            self.changed(cx);
        }
    }
    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.doc.insert(&t.replace("\r\n", "\n").replace('\r', "\n"));
            self.changed(cx);
        }
    }
    fn all(&mut self, cx: &mut Context<Self>) {
        self.doc.go(0, false);
        self.doc.go(self.doc.text().len(), true);
        self.moved(cx);
        self.reveal = false;
    }

    fn erase(&mut self, to: usize, cx: &mut Context<Self>) {
        let sel = self.doc.selection();
        let range = if sel.is_empty() { to.min(sel.start)..to.max(sel.start) } else { sel };
        self.doc.replace(range, "");
        self.changed(cx);
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        // Ctrl with Alt is AltGr, which writes the Romanian letters.
        let (ctrl, shift) = (m.control && !m.alt, m.shift);
        if m.alt || m.platform {
            return;
        }
        let head = self.doc.head;
        let sel = self.doc.selection();
        match e.keystroke.key.as_str() {
            "left" if ctrl => self.doc.go(self.doc.word_before(head), shift),
            "right" if ctrl => self.doc.go(self.doc.word_after(head), shift),
            "left" => self.doc.go(if sel.is_empty() || shift { self.doc.before(head) } else { sel.start }, shift),
            "right" => self.doc.go(if sel.is_empty() || shift { self.doc.after(head) } else { sel.end }, shift),
            "home" if ctrl => self.doc.go(0, shift),
            "end" if ctrl => self.doc.go(self.doc.text().len(), shift),
            _ => {
                match e.keystroke.key.as_str() {
                    "up" | "down" if ctrl => {
                        self.scroll(if e.keystroke.key == "up" { -self.size * 1.55 } else { self.size * 1.55 }, window);
                        cx.notify();
                    }
                    "up" => self.by_rows(-1, shift, window, cx),
                    "down" => self.by_rows(1, shift, window, cx),
                    "pageup" | "pagedown" => {
                        let rows = ((self.view() / (self.size * 1.55)) as isize - 1).max(1);
                        self.by_rows(if e.keystroke.key == "pageup" { -rows } else { rows }, shift, window, cx);
                    }
                    "home" => self.row_edge(false, shift, window, cx),
                    "end" => self.row_edge(true, shift, window, cx),
                    "insert" if ctrl => self.copy(cx),
                    "insert" if shift => self.paste(cx),
                    "delete" if shift => self.cut(cx),
                    "backspace" => self.erase(if ctrl { self.doc.word_before(head) } else { self.doc.before(head) }, cx),
                    "delete" => self.erase(if ctrl { self.doc.word_after(head) } else { self.doc.after(head) }, cx),
                    "enter" if !ctrl => {
                        self.doc.enter(self.note);
                        self.changed(cx);
                    }
                    "tab" if !ctrl && !shift => {
                        self.doc.insert("\t");
                        self.changed(cx);
                    }
                    "escape" if self.menu.is_some() => {
                        self.menu = None;
                        cx.notify();
                    }
                    "a" if ctrl => self.all(cx),
                    "c" if ctrl => self.copy(cx),
                    "x" if ctrl => self.cut(cx),
                    "v" if ctrl => self.paste(cx),
                    "z" if ctrl && !shift => {
                        if self.doc.undo() {
                            self.changed(cx);
                        }
                    }
                    "y" | "z" if ctrl => {
                        if self.doc.redo() {
                            self.changed(cx);
                        }
                    }
                    "+" | "=" if ctrl => self.resize(1., cx),
                    "-" if ctrl => self.resize(-1., cx),
                    "0" if ctrl => self.resize(0., cx),
                    _ => return,
                }
                cx.stop_propagation();
                return;
            }
        }
        self.moved(cx);
        cx.stop_propagation();
    }

    fn press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.menu = None;
        let y = f32::from(e.position.y - self.bounds.top());
        if let Some((from, len)) = self.bar
            && e.position.x > self.bounds.right() - px(BAR)
        {
            let on = (from..from + len).contains(&y);
            self.bar_grab = Some(if on { y - from } else { len / 2. });
            self.drag_bar(y, window);
            cx.notify();
            return;
        }
        let (at, lead) = self.hit(e.position, window);
        let i = self.doc.line_of(at);
        // On the little box: tick it.
        if self.note && e.click_count == 1 && self.doc.ticked(i).is_some() {
            let line = self.doc.line(i);
            let mark = self.doc.text()[line.clone()].find(['☐', '☑']).unwrap_or(0) + '☐'.len_utf8();
            let laid = self.lay(i, window);
            let x = f32::from(e.position.x - self.bounds.left()) - self.pad;
            if at <= line.start + mark && x >= 0. && x <= laid.place(mark, false).0 {
                self.doc.tick(i);
                cx.emit(EditorEvent::Changed);
                cx.notify();
                return;
            }
        }
        match e.click_count {
            1 => {
                self.doc.go(at, e.modifiers.shift);
                self.selecting = Some(e.position);
            }
            2 => {
                let w = self.doc.word(at);
                self.doc.go(w.start, false);
                self.doc.go(w.end, true);
            }
            _ => {
                let l = self.doc.line(i);
                self.doc.go(l.start, false);
                self.doc.go(l.end, true);
            }
        }
        self.moved(cx);
        (self.reveal, self.lead) = (false, lead);
    }

    fn right_press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let (at, _) = self.hit(e.position, window);
        if !self.doc.selection().contains(&at) {
            self.doc.go(at, false);
        }
        self.wake(cx);
        self.menu = Some(e.position);
    }

    fn drag_bar(&mut self, y: f32, window: &Window) {
        let (Some(grab), Some((_, len))) = (self.bar_grab, self.bar) else { return };
        let part = ((y - grab) / (self.view() - len).max(1.)).clamp(0., 1.);
        let line = part * (self.doc.line_count() - 1) as f32;
        self.top = line as usize;
        self.off = line.fract() * self.lay(self.top, window).full();
        self.hold(window);
    }

    fn drag(&mut self, e: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        if self.bar_grab.is_some() {
            self.drag_bar(f32::from(e.position.y - self.bounds.top()), window);
        } else if self.selecting.is_some() {
            self.selecting = Some(e.position);
            let (at, lead) = self.hit(e.position, window);
            self.doc.go(at, true);
            self.lead = lead;
        } else {
            return;
        }
        cx.notify();
    }

    fn frame(&mut self, bounds: Bounds<Pixels>, window: &Window) -> Frame {
        self.bounds = bounds;
        // Held outside while selecting: the text goes on under the pointer.
        if let Some(at) = self.selecting {
            let out = f32::from(at.y - bounds.top()).min(0.) + f32::from(at.y - bounds.bottom()).max(0.);
            if out != 0. {
                self.scroll(out * 0.15, window);
                let (to, lead) = self.hit(at, window);
                self.doc.go(to, true);
                self.lead = lead;
                window.request_animation_frame();
            }
        }
        self.hold(window);
        if std::mem::take(&mut self.reveal) {
            self.bring_caret(window);
        }
        let (mut lines, mut y) = (vec![], -self.off);
        for i in self.top..self.doc.line_count() {
            if y > self.view() {
                break;
            }
            let laid = self.lay(i, window);
            let full = laid.full();
            lines.push((i, y, laid));
            y += full;
        }
        let whole = self.top == 0 && self.off == 0. && lines.len() == self.doc.line_count() && y <= self.view();
        self.bar = (!whole).then(|| {
            let count = self.doc.line_count() as f32;
            let len = (self.view() * (lines.len() as f32 / (count + lines.len() as f32))).clamp(28., self.view());
            let first = lines.first().map_or(0., |l| self.off / l.2.full().max(1.));
            // The last place the top can be is the end of the way.
            let mut left = (self.view() - BELOW).max(20.);
            let mut last = 0.;
            for i in (0..self.doc.line_count()).rev() {
                let h = self.lay(i, window).full();
                if h >= left {
                    last = i as f32 + (h - left) / h;
                    break;
                }
                left -= h;
            }
            let part = if last > 0. { ((self.top as f32 + first) / last).min(1.) } else { 0. };
            (part * (self.view() - len), len)
        });
        Frame { lines, bar: self.bar }
    }

    fn paint(&self, f: &Frame, window: &mut Window, cx: &mut App) {
        let (left, top) = (self.bounds.left() + px(self.pad), self.bounds.top());
        let sel = self.doc.selection();
        let focused = self.focus.is_focused(window);
        for (i, y, laid) in &f.lines {
            let line = self.doc.line(*i);
            let mut mark = |range: &Range<usize>, color: Hsla, over_end: bool| {
                if range.start > line.end || range.end < line.start {
                    return;
                }
                let (a, b) = (range.start.max(line.start) - line.start, range.end.min(line.end) - line.start);
                for r in 0..laid.rows.len() {
                    let (s, e) = (laid.rows[r].max(a), laid.end(r).min(b));
                    // The end of a line is selected too: a little past its last letter.
                    let past = over_end && r + 1 == laid.rows.len() && range.end > line.end;
                    if s < e || (past && s == e) {
                        let x = |at: usize, lead: bool| laid.place(at, lead).0;
                        let from = x(s, true);
                        let to = if e == s { from } else { x(e, false) } + if past { 6. } else { 0. };
                        let at = point(left + px(from), top + px(y + r as f32 * laid.height));
                        window.paint_quad(fill(Bounds::new(at, size(px(to - from), px(laid.height))), color));
                    }
                }
            };
            for r in &self.found {
                mark(r, theme::signal_wash().into(), false);
            }
            if !sel.is_empty() {
                mark(&sel, theme::text_selection().into(), true);
            }
            let _ = laid.line.paint(point(left, top + px(*y)), px(laid.height), TextAlign::Left, None, window, cx);
            if let Some(done) = self.doc.ticked(*i).filter(|_| self.note) {
                let mark = self.doc.text()[line.clone()].find(['☐', '☑']).unwrap_or(0);
                let (from, to) = (laid.place(mark, true).0, laid.place(mark + '☐'.len_utf8(), false).0);
                let side = px((self.size * 0.95).round());
                let at = point(left + px(((from + to - f32::from(side)) / 2.).round()), top + px((y + (laid.height - f32::from(side)) / 2.).round()));
                let around = Bounds::new(at, size(side, side));
                let color = if done { theme::signal() } else { theme::text_subtle() };
                let fill_with = if done { theme::signal() } else { gpui::rgba(0) };
                window.paint_quad(gpui::quad(around, px(4.), fill_with, px(1.5), color, gpui::BorderStyle::Solid));
                if done {
                    let inside = Bounds::new(at + point(side * 0.12, side * 0.12), size(side * 0.76, side * 0.76));
                    let _ = window.paint_svg(inside, Icon::Check.path().into(), None, gpui::TransformationMatrix::unit(), theme::on_signal().into(), cx);
                }
            }
            if focused && !self.dark && self.doc.line_of(self.doc.head) == *i {
                let (x, cy) = laid.place(self.doc.head - line.start, self.lead);
                let slim = (laid.height * 0.12).round();
                let at = point(left + px(x), top + px(y + cy + slim));
                window.paint_quad(fill(Bounds::new(at, size(px(1.5), px(laid.height - slim * 2.))), theme::text()));
            }
        }
        if let Some((from, len)) = f.bar {
            let wide = if self.bar_grab.is_some() { 6. } else { 4. };
            let at = point(self.bounds.right() - px(wide + 4.), top + px(from));
            window.paint_quad(fill(Bounds::new(at, size(px(wide), px(len))), theme::wash_strong()).corner_radii(px(wide / 2.)));
        }
    }

    fn menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let at = self.menu?;
        let some = !self.doc.selection().is_empty();
        let row = |id: &'static str, icon: Icon, text: &'static str, keys: &'static str, on: bool, act: fn(&mut Self, &mut Context<Self>), cx: &mut Context<Self>| {
            let e = cx.entity();
            MenuRow::new(id, text).icon(icon).shortcut(keys).disabled(!on).on_click(move |_, _, cx| {
                e.update(cx, |this, cx| {
                    act(this, cx);
                    this.menu = None;
                    cx.notify();
                });
            })
        };
        let rows = [
            row("m-cut", Icon::Cut, comun::t("Taie"), "Ctrl+X", some, Self::cut, cx),
            row("m-copy", Icon::Copy, comun::t("Copiază"), "Ctrl+C", some, |t, cx| t.copy(cx), cx),
            row("m-paste", Icon::Paste, comun::t("Lipește"), "Ctrl+V", true, Self::paste, cx),
            row("m-all", Icon::Check, comun::t("Alege tot"), "Ctrl+A", true, Self::all, cx),
        ];
        let panel = div().id("menu").w(px(220.)).p(theme::s_4()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).occlude().children(rows).on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.menu = None;
            cx.notify();
        }));
        Some(deferred(anchored().position(at).snap_to_window().child(motion::appear(panel, "menu-in", 0., 0.))))
    }

    fn range16(&self, r: &Range<usize>) -> Range<usize> {
        self.doc.to_utf16(r.start)..self.doc.to_utf16(r.end)
    }
    fn range8(&self, r: &Range<usize>) -> Range<usize> {
        let from = self.doc.from_utf16(r.start);
        from..self.doc.from_utf16(r.end).max(from)
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(&mut self, range: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let r = self.range8(&range);
        actual.replace(self.range16(&r));
        Some(self.doc.text()[r].to_owned())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range16(&self.doc.selection()), reversed: self.doc.head < self.doc.anchor })
    }
    fn set_selected_text_range(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        let r = self.range8(&range);
        self.doc.go(r.start, false);
        self.doc.go(r.end, true);
        self.moved(cx);
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.doc.to_utf16(self.doc.text().len()))
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range16(r))
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }
    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let r = range.map(|r| self.range8(&r)).or_else(|| self.marked.take()).unwrap_or_else(|| self.doc.selection());
        self.marked = None;
        self.doc.replace(r, text);
        self.changed(cx);
    }
    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let r = range.map(|r| self.range8(&r)).or_else(|| self.marked.take()).unwrap_or_else(|| self.doc.selection());
        let from = r.start;
        self.doc.replace(r, text);
        self.marked = (!text.is_empty()).then(|| from..from + text.len());
        if let Some(s) = selected {
            let base = self.doc.to_utf16(from);
            let s = self.range8(&(base + s.start..base + s.end));
            self.doc.go(s.start, false);
            self.doc.go(s.end, true);
        }
        self.changed(cx);
    }
    fn bounds_for_range(&mut self, range: Range<usize>, _: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let at = self.range8(&range).start;
        let i = self.doc.line_of(at);
        let mut y = -self.off;
        for k in self.top..i {
            y += self.lay(k, window).full();
            if y > self.view() {
                return None;
            }
        }
        let laid = self.lay(i, window);
        let (x, cy) = laid.place(at - self.doc.line(i).start, false);
        Some(Bounds::new(self.bounds.origin + point(px(self.pad + x), px(y + cy)), size(px(2.), px(laid.height))))
    }
    fn selection_bounds_for_range(&mut self, range: Range<usize>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range, bounds, window, cx).into_iter().collect()
    }
    fn character_index_for_point(&mut self, at: Point<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.doc.to_utf16(self.hit(at, window).0))
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (lay, paint) = (cx.entity(), cx.entity());
        let empty = self.doc.text().is_empty() && !self.placeholder.is_empty();
        let menu = self.menu(cx);
        div()
            .id("editor")
            .role(gpui::Role::MultilineTextInput)
            .aria_label(comun::t("Textul"))
            .when(arke_ui::a11y::active(), |d| d.aria_value(self.doc.text().chars().take(20_000).collect::<String>()))
            .size_full()
            .relative()
            .pt(theme::s_12())
            .track_focus(&self.focus)
            .key_context("Editor")
            .cursor_text()
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_press))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, window, cx| {
                let by = f32::from(e.delta.pixel_delta(px(this.size * 1.55)).y);
                if e.modifiers.control {
                    this.resize(by.signum(), cx);
                } else {
                    this.scroll(-by, window);
                    cx.notify();
                }
            }))
            .when(empty, |d| d.child(div().absolute().top(theme::s_12()).left(px(self.pad)).text_size(px((self.size * 1.45).round())).font_weight(theme::FW_STRONG).text_color(theme::text_disabled()).child(self.placeholder.clone())))
            .child(
                canvas(
                    move |bounds, window, cx| lay.update(cx, |e, _| e.frame(bounds, window)),
                    move |bounds, frame, window, cx| {
                        let focus = paint.read(cx).focus.clone();
                        window.handle_input(&focus, ElementInputHandler::new(bounds, paint.clone()), cx);
                        let moving = paint.read(cx);
                        if moving.selecting.is_some() || moving.bar_grab.is_some() {
                            let (e, end) = (paint.clone(), paint.clone());
                            window.on_mouse_event(move |m: &MouseMoveEvent, phase, window, cx| {
                                if phase == gpui::DispatchPhase::Capture {
                                    e.update(cx, |e, cx| {
                                        if m.pressed_button == Some(MouseButton::Left) {
                                            e.drag(m, window, cx);
                                        } else {
                                            (e.selecting, e.bar_grab) = (None, None);
                                            cx.notify();
                                        }
                                    });
                                }
                            });
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == gpui::DispatchPhase::Capture {
                                    end.update(cx, |e, cx| {
                                        (e.selecting, e.bar_grab) = (None, None);
                                        cx.notify();
                                    });
                                }
                            });
                        }
                        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                            paint.update(cx, |e, cx| e.paint(&frame, window, cx));
                        });
                    },
                )
                .size_full(),
            )
            .children(menu)
    }
}

impl Editor {
    /// Marks every place where `what` is.
    pub fn look_for(&mut self, what: &str, cx: &mut Context<Self>) {
        let what = what.trim();
        self.found = if what.chars().count() < 2 { vec![] } else { doc::find(self.doc.text(), what) };
        cx.notify();
    }
}
