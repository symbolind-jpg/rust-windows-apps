//! The page of a Word file: written on with a caret, as on paper.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use arke_ui::scrollbar::{self, ScrollbarDrag};
use arke_ui::theme::{self, UiFont as _};
use comun::menu;
use comun::t;
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable, FontWeight, HighlightStyle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, Point,
    ScrollHandle, ScrollEvent, SharedString, StrikethroughStyle, StyledText, TextLayout, UTF16Selection, UnderlineStyle, Window, canvas, div, fill, img, point, prelude::*, px, rgb, size,
};

use crate::word::{Align, Block, Look, Mark, Par, Picture, Place, Word};

/// Around the paper.
const GAP: f32 = 20.;
/// Above the first line of the paper and under the last.
const EDGE: f32 = 64.;
/// Drawn past what is seen, so that nothing comes in late.
const MORE: f32 = 500.;
/// A tab is this much wider in bytes than what is drawn for it.
const TAB: &str = "\u{2003}\u{2003}\u{2003}";

pub enum PageEvent {
    Changed,
    Say(&'static str),
    Menu(Point<Pixels>),
}

pub struct Page {
    pub word: Word,
    focus: FocusHandle,
    head: Place,
    anchor: Place,
    laid: Rc<RefCell<HashMap<usize, TextLayout>>>,
    heights: Rc<RefCell<Vec<Option<f32>>>>,
    scroll: ScrollHandle,
    bar: ScrollbarDrag,
    pub zoom: f32,
    goal: Option<Pixels>,
    drag: bool,
    reveal: bool,
    marked: Option<Range<usize>>,
    pub find: String,
    /// Among the places found, how many and which.
    pub found: Vec<(usize, Range<usize>)>,
}

impl EventEmitter<PageEvent> for Page {}

impl Focusable for Page {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The text as it is drawn, where tabs take room.
fn seen(p: &Par) -> String {
    let mut out = String::with_capacity(p.text.len());
    for (r, l) in &p.runs {
        for c in p.text[r.clone()].chars() {
            let big = l.caps.then(|| c.to_uppercase().next()).flatten().filter(|b| b.len_utf8() == c.len_utf8()).unwrap_or(c);
            if c == '\t' { out.push_str(TAB) } else { out.push(big) }
        }
    }
    out
}

fn to_seen(text: &str, at: usize) -> usize {
    at + text[..at].matches('\t').count() * (TAB.len() - 1)
}

fn from_seen(text: &str, at: usize) -> usize {
    let mut seen = 0;
    for (i, c) in text.char_indices() {
        let len = if c == '\t' { TAB.len() } else { c.len_utf8() };
        if at < seen + len.div_ceil(2) || (c != '\t' && at < seen + len) {
            return i;
        }
        seen += len;
    }
    text.len()
}

/// What is drawn depends on the room there is, which is known only once it is drawn: when it
/// turns out to be another, it is drawn again.
pub fn again<T: 'static>(me: gpui::WeakEntity<T>, scroll: ScrollHandle, was: gpui::Size<Pixels>) -> impl IntoElement {
    canvas(
        move |_, window, _| {
            if scroll.bounds().size != was {
                window.on_next_frame(move |_, cx| drop(me.update(cx, |_, cx| cx.notify())));
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_0()
}

/// A letter without its signs, small: what is looked for does not have to be written exactly.
pub fn folded(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'ă' | 'â' | 'á' | 'à' => 'a',
        'î' | 'í' => 'i',
        'ș' | 'ş' => 's',
        'ț' | 'ţ' => 't',
        'é' | 'è' | 'ë' => 'e',
        'ö' | 'ó' | 'ő' => 'o',
        'ü' | 'ú' | 'ű' => 'u',
        c => c,
    }
}

pub fn places(text: &str, what: &str) -> Vec<Range<usize>> {
    let what: Vec<char> = what.chars().map(folded).collect();
    let text: Vec<(usize, char)> = text.char_indices().map(|(i, c)| (i, folded(c))).chain([(text.len(), '\0')]).collect();
    let mut out = vec![];
    let mut i = 0;
    while !what.is_empty() && i + what.len() < text.len() {
        if text[i..i + what.len()].iter().map(|t| t.1).eq(what.iter().copied()) {
            out.push(text[i].0..text[i + what.len()].0);
            i += what.len();
        } else {
            i += 1;
        }
    }
    out
}

/// One row of a paragraph: its bytes, where it starts and how high it is.
struct Row {
    from: usize,
    to: usize,
    line: usize,
    line_from: usize,
    x: Pixels,
    y: Pixels,
}

/// Rows with their places, which `TextLayout` does not know for text in the middle.
fn rows(l: &TextLayout, align: Align) -> Vec<Row> {
    let (bounds, height) = (l.bounds(), l.line_height());
    let mut out = vec![];
    let (mut y, mut start) = (bounds.top(), 0);
    for (n, line) in l.line_layouts().iter().enumerate() {
        let mut cuts: Vec<usize> = line.wrap_boundaries.iter().map(|b| line.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index).collect();
        cuts.insert(0, 0);
        cuts.push(line.len());
        for pair in cuts.windows(2) {
            let wide = line.unwrapped_layout.x_for_index(pair[1]) - line.unwrapped_layout.x_for_index(pair[0]);
            let free = (bounds.size.width - wide).max(px(0.));
            let x = bounds.left()
                + match align {
                    Align::Left => px(0.),
                    Align::Center => free / 2.,
                    Align::Right => free,
                };
            out.push(Row { from: start + pair[0], to: start + pair[1], line: n, line_from: start, x, y });
            y += height;
        }
        start += line.len() + 1;
    }
    out
}

fn place_of(l: &TextLayout, align: Align, at: usize) -> Point<Pixels> {
    let all = rows(l, align);
    let lines = l.line_layouts();
    let Some(r) = all.iter().rev().find(|r| r.from <= at) else { return l.bounds().origin };
    let line = &lines[r.line].unwrapped_layout;
    point(r.x + line.x_for_index(at.min(r.to) - r.line_from) - line.x_for_index(r.from - r.line_from), r.y)
}

fn index_at(l: &TextLayout, align: Align, at: Point<Pixels>) -> usize {
    let all = rows(l, align);
    let lines = l.line_layouts();
    let height = l.line_height();
    let Some(r) = all.iter().find(|r| at.y < r.y + height).or_else(|| all.last()) else { return 0 };
    let line = &lines[r.line].unwrapped_layout;
    let x = at.x - r.x + line.x_for_index(r.from - r.line_from);
    (r.line_from + line.closest_index_for_x(x)).clamp(r.from, r.to)
}

impl Page {
    pub fn new(word: Word, cx: &mut Context<Self>) -> Self {
        // The caret starts where something can be written.
        let first = word.pars.iter().position(|p| !p.fixed).unwrap_or(0);
        let n = word.blocks.len();
        Self {
            word,
            focus: cx.focus_handle(),
            head: (first, 0),
            anchor: (first, 0),
            laid: Rc::default(),
            heights: Rc::new(RefCell::new(vec![None; n])),
            scroll: ScrollHandle::new(),
            bar: ScrollbarDrag::default(),
            zoom: 1.,
            goal: None,
            drag: false,
            reveal: false,
            marked: None,
            find: String::new(),
            found: vec![],
        }
    }

    fn chosen(&self) -> (Place, Place) {
        (self.head.min(self.anchor), self.head.max(self.anchor))
    }

    pub fn has_chosen(&self) -> bool {
        self.head != self.anchor
    }

    fn par(&self, n: usize) -> &Par {
        &self.word.pars[n]
    }

    fn go(&mut self, to: Place, select: bool, cx: &mut Context<Self>) {
        self.head = to;
        if !select {
            self.anchor = to;
        }
        self.goal = None;
        self.marked = None;
        self.reveal = true;
        cx.notify();
    }

    fn before(&self, at: Place, word: bool) -> Place {
        if at.1 == 0 {
            return if at.0 == 0 { at } else { (at.0 - 1, self.par(at.0 - 1).text.len()) };
        }
        let text = &self.par(at.0).text;
        (at.0, if word { arke_ui::text_input::previous_word(text, at.1) } else { text[..at.1].char_indices().next_back().map_or(0, |c| c.0) })
    }

    fn after(&self, at: Place, word: bool) -> Place {
        let text = &self.par(at.0).text;
        if at.1 >= text.len() {
            return if at.0 + 1 < self.word.pars.len() { (at.0 + 1, 0) } else { at };
        }
        (at.0, if word { arke_ui::text_input::next_word(text, at.1) } else { at.1 + text[at.1..].chars().next().map_or(0, char::len_utf8) })
    }

    // ---- Changes ----

    fn changed(&mut self, whole: bool, cx: &mut Context<Self>) {
        let mut h = self.heights.borrow_mut();
        if h.len() != self.word.blocks.len() || whole {
            // What is before keeps its height; the rest is measured as it is drawn.
            let at = self.block_of(self.chosen().0.0).saturating_sub(1);
            h.truncate(at);
            h.resize(self.word.blocks.len(), None);
        }
        drop(h);
        if !self.find.is_empty() {
            self.look();
        }
        cx.emit(PageEvent::Changed);
        cx.notify();
    }

    fn replace(&mut self, a: Place, b: Place, text: &str, cx: &mut Context<Self>) {
        if a == b && text.is_empty() {
            return;
        }
        let before = self.word.blocks.len();
        self.head = a;
        self.anchor = a;
        match self.word.put(a, b, text) {
            Some(to) => {
                self.go(to, false, cx);
                self.changed(before != self.word.blocks.len(), cx);
            }
            None => cx.emit(PageEvent::Say(t("Partea asta se schimbă doar în Word."))),
        }
    }

    fn write(&mut self, text: &str, cx: &mut Context<Self>) {
        let (a, b) = self.chosen();
        self.replace(a, b, text, cx);
    }

    pub fn mark(&mut self, mark: Mark, cx: &mut Context<Self>) {
        let (a, b) = self.chosen();
        if a == b {
            return cx.emit(PageEvent::Say(t("Alege întâi textul.")));
        }
        self.word.mark(a, b, mark);
        self.changed(false, cx);
    }

    pub fn is_marked(&self, mark: Mark) -> bool {
        let (a, b) = self.chosen();
        a != b && !self.word.parts(a, b).is_empty() && self.word.is_marked(a, b, mark)
    }

    pub fn undo(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(to) = self.word.undo(forward, self.head) {
            self.go(to, false, cx);
            self.changed(true, cx);
        }
    }

    pub fn copy(&self, cx: &mut Context<Self>) {
        let (a, b) = self.chosen();
        if a != b {
            cx.write_to_clipboard(ClipboardItem::new_string(self.word.text(a, b).replace('\n', "\r\n")));
        }
    }

    pub fn cut(&mut self, cx: &mut Context<Self>) {
        self.copy(cx);
        self.write("", cx);
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            self.write(text.strip_suffix('\n').unwrap_or(&text), cx);
        }
    }

    pub fn all(&mut self, cx: &mut Context<Self>) {
        // Only what can be changed: the letterhead stays out of it.
        let last = self.word.pars.iter().rposition(|p| !p.fixed).unwrap_or(0);
        self.anchor = (self.word.pars.iter().position(|p| !p.fixed).unwrap_or(0), 0);
        self.head = (last, self.word.pars.get(last).map_or(0, |p| p.text.len()));
        cx.notify();
    }

    // ---- Looking for ----

    pub fn look(&mut self) {
        self.found = self.word.pars.iter().enumerate().flat_map(|(n, p)| places(&p.text, &self.find).into_iter().map(move |r| (n, r))).collect();
    }

    /// Goes to the next place found; says which it is.
    pub fn next(&mut self, back: bool, cx: &mut Context<Self>) -> Option<usize> {
        let (a, b) = self.chosen();
        let i = if back { self.found.iter().rposition(|(n, r)| (*n, r.start) < a).or_else(|| self.found.len().checked_sub(1)) } else { self.found.iter().position(|(n, r)| (*n, r.start) >= b).or_else(|| (!self.found.is_empty()).then_some(0)) }?;
        let (n, r) = self.found[i].clone();
        self.go((n, r.end), false, cx);
        self.anchor = (n, r.start);
        Some(i)
    }

    // ---- Places ----

    /// The block at the top that paragraph `n` is in.
    fn block_of(&self, n: usize) -> usize {
        fn first(b: &Block) -> Option<usize> {
            match b {
                Block::Par(n) => Some(*n),
                Block::Table { rows, .. } => rows.iter().flatten().flat_map(|c| &c.blocks).find_map(first),
                Block::NewPage => None,
            }
        }
        self.word.blocks.iter().enumerate().take_while(|(_, b)| first(b).is_none_or(|f| f <= n)).last().map_or(0, |(i, _)| i)
    }

    fn hit(&self, at: Point<Pixels>) -> Option<Place> {
        let laid = self.laid.borrow();
        let far = |b: Bounds<Pixels>| {
            let out = |v: Pixels, a: Pixels, z: Pixels| f32::from((a - v).max(v - z).max(px(0.)));
            // Up and down counts more: a click beside a short line means that line.
            out(at.y, b.top(), b.bottom()) * 100. + out(at.x, b.left(), b.right())
        };
        let (n, l) = laid.iter().min_by(|a, b| far(a.1.bounds()).total_cmp(&far(b.1.bounds())))?;
        let p = self.word.pars.get(*n)?;
        Some((*n, from_seen(&p.text, index_at(l, p.shape.align, at))))
    }

    fn caret(&self) -> Option<Bounds<Pixels>> {
        let laid = self.laid.borrow();
        let (l, p) = (laid.get(&self.head.0)?, self.word.pars.get(self.head.0)?);
        Some(Bounds::new(place_of(l, p.shape.align, to_seen(&p.text, self.head.1)), size(px(1.5), l.line_height())))
    }

    /// A row up or down, or a whole screen.
    fn by_rows(&mut self, down: bool, screen: bool, select: bool, cx: &mut Context<Self>) {
        let Some(c) = self.caret() else { return self.go(self.head, select, cx) };
        let x = self.goal.unwrap_or(c.left());
        if screen {
            let view = self.scroll.bounds().size.height * 0.85;
            let at = point(x, c.center().y);
            let was = self.scroll.offset();
            let max = self.scroll.max_offset().y;
            let y = (was.y + if down { -view } else { view }).clamp(-max, px(0.));
            self.scroll.set_offset(point(was.x, y));
            if y == was.y {
                let to = if down { self.word.pars.len() - 1 } else { 0 };
                self.go((to, if down { self.par(to).text.len() } else { 0 }), select, cx);
                return;
            }
            // Where the caret was on the screen, once the new part is drawn.
            cx.on_next_frame_of(at, select);
            return cx.notify();
        }
        let next = {
            let laid = self.laid.borrow();
            let own = laid.get(&self.head.0).map(|l| (l.bounds(), l.line_height()));
            let y = if down { c.bottom() + c.size.height / 2. } else { c.top() - c.size.height / 2. };
            if own.is_some_and(|(b, _)| y > b.top() && y < b.bottom()) {
                self.hit_in(&laid, self.head.0, point(x, y))
            } else {
                // The nearest paragraph that way: under the caret first, then the closest.
                let away = |b: Bounds<Pixels>| if down { b.top() - c.bottom() } else { c.top() - b.bottom() };
                let side = |b: Bounds<Pixels>| f32::from((b.left() - x).max(x - b.right()).max(px(0.)));
                let to = laid.iter().filter(|(n, l)| **n != self.head.0 && away(l.bounds()) > px(-2.)).min_by(|a, b| (f32::from(away(a.1.bounds())) + side(a.1.bounds()) * 3.).total_cmp(&(f32::from(away(b.1.bounds())) + side(b.1.bounds()) * 3.)));
                to.and_then(|(n, l)| {
                    let b = l.bounds();
                    self.hit_in(&laid, *n, point(x, if down { b.top() + px(1.) } else { b.bottom() - px(1.) }))
                })
            }
        };
        let next = next.unwrap_or(if down { (self.head.0, self.par(self.head.0).text.len()) } else { (self.head.0, 0) });
        self.go(next, select, cx);
        self.goal = Some(x);
    }

    fn hit_in(&self, laid: &HashMap<usize, TextLayout>, n: usize, at: Point<Pixels>) -> Option<Place> {
        let p = self.word.pars.get(n)?;
        Some((n, from_seen(&p.text, index_at(laid.get(&n)?, p.shape.align, at))))
    }

    fn row_edge(&mut self, end: bool, select: bool, cx: &mut Context<Self>) {
        let Some(c) = self.caret() else { return };
        let to = {
            let laid = self.laid.borrow();
            self.hit_in(&laid, self.head.0, point(if end { px(100_000.) } else { px(-100_000.) }, c.center().y))
        };
        if let Some(mut to) = to {
            // The end of a row that goes on is before the space it breaks at.
            let text = &self.par(to.0).text;
            if end && to.1 < text.len() && text[..to.1].ends_with(' ') {
                to.1 -= 1;
            }
            self.go(to, select, cx);
        }
    }

    // ---- Keys and mouse ----

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        // Ctrl with Alt is AltGr, which writes the Romanian letters.
        let (ctrl, shift) = (m.control && !m.alt, m.shift);
        if m.alt || m.platform || self.word.pars.is_empty() {
            return;
        }
        let (a, b) = self.chosen();
        let none = a == b;
        match e.keystroke.key.as_str() {
            "left" => self.go(if none || shift { self.before(self.head, ctrl) } else { a }, shift, cx),
            "right" => self.go(if none || shift { self.after(self.head, ctrl) } else { b }, shift, cx),
            "up" => self.by_rows(false, false, shift, cx),
            "down" => self.by_rows(true, false, shift, cx),
            "pageup" => self.by_rows(false, true, shift, cx),
            "pagedown" => self.by_rows(true, true, shift, cx),
            "home" if ctrl => self.go((0, 0), shift, cx),
            "end" if ctrl => {
                let last = self.word.pars.len() - 1;
                self.go((last, self.par(last).text.len()), shift, cx);
            }
            "home" => self.row_edge(false, shift, cx),
            "end" => self.row_edge(true, shift, cx),
            "backspace" if none => {
                let to = self.before(self.head, ctrl);
                self.join(to, self.head, cx);
            }
            "delete" if none => {
                let to = self.after(self.head, ctrl);
                self.join(self.head, to, cx);
            }
            "backspace" | "delete" => self.write("", cx),
            "enter" if !ctrl => self.write("\n", cx),
            "tab" if !ctrl && !shift => self.write("\t", cx),
            "a" if ctrl => self.all(cx),
            "c" if ctrl => self.copy(cx),
            "x" if ctrl => self.cut(cx),
            "v" if ctrl => self.paste(cx),
            "z" if ctrl => self.undo(shift, cx),
            "y" if ctrl => self.undo(true, cx),
            "b" if ctrl => self.mark(Mark::Bold, cx),
            "i" if ctrl => self.mark(Mark::Italic, cx),
            "u" if ctrl => self.mark(Mark::Underline, cx),
            "+" | "=" if ctrl => self.resize(0.1, cx),
            "-" if ctrl => self.resize(-0.1, cx),
            "0" if ctrl => self.resize(0., cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Takes out what is between two places next to each other; cells do not join.
    fn join(&mut self, a: Place, b: Place, cx: &mut Context<Self>) {
        if a.0 != b.0 && !self.word.beside(a.0, b.0) {
            return;
        }
        self.replace(a, b, "", cx);
    }

    pub fn resize(&mut self, by: f32, cx: &mut Context<Self>) {
        self.zoom = if by == 0. { 1. } else { ((self.zoom + by) * 10.).round().clamp(4., 30.) / 10. };
        self.heights.borrow_mut().fill(None);
        self.reveal = true;
        cx.notify();
    }

    fn press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let Some(at) = self.hit(e.position) else { return };
        match e.click_count {
            2 => {
                let w = arke_ui::text_input::word_at(&self.par(at.0).text, at.1);
                self.go((at.0, w.end), false, cx);
                self.anchor = (at.0, w.start);
            }
            n if n > 2 => {
                self.go((at.0, self.par(at.0).text.len()), false, cx);
                self.anchor = (at.0, 0);
            }
            _ => self.go(at, e.modifiers.shift, cx),
        }
        self.reveal = false;
        self.drag = true;
    }

    fn moved(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.drag {
            return;
        }
        if e.pressed_button != Some(MouseButton::Left) {
            self.drag = false;
            return;
        }
        // Past the edge the page goes on.
        let b = self.scroll.bounds();
        let by = if e.position.y < b.top() { b.top() - e.position.y } else { (b.bottom() - e.position.y).min(px(0.)) };
        if by != px(0.) {
            let o = self.scroll.offset();
            self.scroll.set_offset(point(o.x, (o.y + by / 2.).clamp(-self.scroll.max_offset().y, px(0.))));
        }
        if let Some(at) = self.hit(e.position) {
            self.go(at, true, cx);
            self.reveal = false;
        }
    }

    // ---- Drawing ----

    fn style(l: &Look) -> HighlightStyle {
        HighlightStyle {
            color: l.color.map(|c| rgb(c).into()),
            font_weight: l.bold.then_some(FontWeight::BOLD),
            font_style: l.italic.then_some(gpui::FontStyle::Italic),
            background_color: l.back.map(|c| rgb(c).into()),
            underline: l.underline.then(|| UnderlineStyle { thickness: px(1.), ..UnderlineStyle::default() }),
            strikethrough: l.strike.then(|| StrikethroughStyle { thickness: px(1.), color: None }),
            fade_out: None,
        }
    }

    /// The text with its looks, what is chosen and what was found.
    fn text(&self, n: usize, p: &Par) -> StyledText {
        let shown = seen(p);
        if shown.is_empty() {
            return StyledText::new(" ");
        }
        let (a, b) = self.chosen();
        let chosen = (a != b && a.0 <= n && n <= b.0).then(|| if n == a.0 { a.1 } else { 0 }..if n == b.0 { b.1 } else { p.text.len() });
        let found: Vec<&Range<usize>> = self.found.iter().filter(|f| f.0 == n).map(|f| &f.1).collect();
        let mut cuts: Vec<usize> = p.runs.iter().flat_map(|(r, _)| [r.start, r.end]).chain(chosen.iter().flat_map(|r| [r.start, r.end])).chain(found.iter().flat_map(|r| [r.start, r.end])).collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut looks = vec![];
        for w in cuts.windows(2) {
            let Some((_, l)) = p.runs.iter().find(|(r, _)| r.start <= w[0] && w[1] <= r.end) else { continue };
            let mut s = Self::style(l);
            if chosen.as_ref().is_some_and(|r| r.start <= w[0] && w[1] <= r.end) {
                s.background_color = Some(gpui::Hsla::from(theme::signal()).opacity(0.35));
            } else if found.iter().any(|r| r.start <= w[0] && w[1] <= r.end) {
                s.background_color = Some(rgb(0xFF_E0_7A).into());
            }
            looks.push((to_seen(&p.text, w[0])..to_seen(&p.text, w[1]), s));
        }
        let fonts: Vec<(Range<usize>, SharedString)> = p.runs.iter().filter_map(|(r, l)| Some((to_seen(&p.text, r.start)..to_seen(&p.text, r.end), l.font.clone()?.into()))).collect();
        StyledText::new(shown).with_highlights(looks).with_font_family_overrides(fonts)
    }

    fn picture(p: &Picture, most: f32, z: f32) -> AnyElement {
        let k = (most / (p.width * z)).min(1.) * z;
        let (w, h) = (px(p.width * k), px(p.height * k));
        match &p.image {
            Some(i) => img(std::sync::Arc::clone(i)).w(w).h(h).object_fit(ObjectFit::Fill).into_any_element(),
            None => div().w(w).h(h).border_1().border_color(rgb(0xC8_C8_C8)).flex().items_center().justify_center().text_size(px(12.)).text_color(rgb(0x80_80_80)).overflow_hidden().child(t("Imagine")).into_any_element(),
        }
    }

    fn draw_par(&self, n: usize, wide: f32, z: f32) -> AnyElement {
        let p = self.par(n);
        // A row has one size here: the one most of its letters have.
        let mut sizes: HashMap<u32, usize> = HashMap::new();
        for (r, l) in &p.runs {
            *sizes.entry((l.size * 10.) as u32).or_default() += r.len();
        }
        let of = sizes.into_iter().max_by_key(|s| (s.1, s.0)).map_or(p.look.size, |s| s.0 as f32 / 10.);
        let text = self.text(n, p);
        // A picture alone needs no empty row under it.
        let shown = !p.text.is_empty() || p.pictures.is_empty() || self.head.0 == n;
        if shown {
            self.laid.borrow_mut().insert(n, text.layout().clone());
        }
        let s = &p.shape;
        let first = p.runs.first().map_or(&p.look, |r| &r.1);
        let room = (wide - s.left - s.right).max(40.);
        div()
            .relative()
            .pt(px(s.before * z))
            .pb(px(s.after * z))
            .pl(px(s.left * z))
            .pr(px(s.right * z))
            .text_size(px(of * z))
            .line_height(px((of * 1.22 * s.line * z).round().max(1.)))
            .when_some(p.look.font.clone(), |d, f| d.font_family(f))
            .map(|d| match s.align {
                Align::Left => d,
                Align::Center => d.text_center(),
                Align::Right => d.text_right(),
            })
            .when(!p.pictures.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .map(|d| match s.align {
                            Align::Left => d,
                            Align::Center => d.justify_center(),
                            Align::Right => d.justify_end(),
                        })
                        .children(p.pictures.iter().map(|i| Self::picture(i, room * z, z))),
                )
            })
            .children(p.marker.clone().map(|m| div().absolute().left(px((s.left + s.first).max(0.) * z)).when(first.bold, |d| d.font_weight(FontWeight::BOLD)).when_some(first.color, |d, c| d.text_color(rgb(c))).child(m)))
            .when(shown, |d| d.child(text))
            .into_any_element()
    }

    fn draw(&self, b: &Block, wide: f32, z: f32) -> AnyElement {
        match b {
            Block::Par(n) => self.draw_par(*n, wide, z),
            Block::NewPage => div().into_any_element(),
            Block::Table { rows, lines } => {
                let widest = rows.iter().map(|r| r.iter().map(|c| c.width).sum::<f32>()).fold(1., f32::max);
                let k = (wide / widest).min(1.);
                let edge = if *lines { rgb(0xA0_A0_A0) } else { theme::clear() };
                div()
                    .flex()
                    .flex_col()
                    .w(px(widest * k * z))
                    .border_t_1()
                    .border_l_1()
                    .border_color(edge)
                    .children(rows.iter().map(|r| {
                        div().flex().children(r.iter().map(|c| {
                            div()
                                .flex_none()
                                .w(px(c.width * k * z))
                                .px(px(7. * z))
                                .py(px(1.))
                                .border_r_1()
                                .border_b_1()
                                .border_color(edge)
                                .when_some(c.back, |d, c| d.bg(rgb(c)))
                                .when(!c.under, |d| d.children(c.blocks.iter().map(|b| self.draw(b, (c.width * k - 14.).max(10.), z))))
                        }))
                    }))
                    .into_any_element()
            }
        }
    }

    fn height(&self, i: usize, z: f32) -> f32 {
        self.heights.borrow().get(i).copied().flatten().unwrap_or_else(|| match &self.word.blocks[i] {
            Block::Par(n) => {
                let p = self.par(*n);
                let rows = (p.text.chars().count() as f32 / 85.).ceil().max(1.);
                (rows * p.look.size * 1.22 * p.shape.line + p.shape.before + p.shape.after + p.pictures.iter().map(|i| i.height).sum::<f32>()) * z
            }
            Block::Table { rows, .. } => rows.len() as f32 * 24. * z,
            Block::NewPage => EDGE * z + GAP,
        })
    }
}

impl Page {
    /// Once the new part is drawn, the caret goes where it was on the screen.
    fn settle(&mut self, at: Point<Pixels>, select: bool, cx: &mut Context<Self>) {
        if let Some(to) = self.hit(at) {
            self.go(to, select, cx);
            self.reveal = false;
            self.goal = Some(at.x);
        }
    }
}

trait NextFrame {
    fn on_next_frame_of(&mut self, at: Point<Pixels>, select: bool);
}

impl NextFrame for Context<'_, Page> {
    fn on_next_frame_of(&mut self, at: Point<Pixels>, select: bool) {
        self.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
            let _ = this.update(cx, |this, cx| this.settle(at, select, cx));
        })
        .detach();
    }
}

impl EntityInputHandler for Page {
    fn text_for_range(&mut self, range: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let r = self.range8(&range);
        actual.replace(self.range16(&r));
        Some(self.word.pars.get(self.head.0)?.text[r].to_owned())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let (a, b) = self.chosen();
        let r = if a.0 == b.0 { a.1..b.1 } else { self.head.1..self.head.1 };
        Some(UTF16Selection { range: self.range16(&r), reversed: self.head < self.anchor })
    }
    fn set_selected_text_range(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        let r = self.range8(&range);
        self.go((self.head.0, r.end), false, cx);
        self.anchor = (self.head.0, r.start);
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.word.pars.get(self.head.0)?.text.encode_utf16().count())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range16(r))
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }
    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.word.pars.is_empty() {
            return;
        }
        match range.map(|r| self.range8(&r)).or_else(|| self.marked.take()) {
            Some(r) => self.replace((self.head.0, r.start), (self.head.0, r.end), text, cx),
            None => self.write(text, cx),
        }
    }
    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(range, text, window, cx);
        self.marked = (!text.is_empty() && self.head.1 >= text.len()).then(|| self.head.1 - text.len()..self.head.1);
    }
    fn bounds_for_range(&mut self, _: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        self.caret()
    }
    fn selection_bounds_for_range(&mut self, range: Range<usize>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range, bounds, window, cx).into_iter().collect()
    }
    fn character_index_for_point(&mut self, at: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let to = self.hit(at)?;
        Some(self.range16(&(0..to.1)).end)
    }
}

impl Page {
    fn range16(&self, r: &Range<usize>) -> Range<usize> {
        let text = self.word.pars.get(self.head.0).map_or("", |p| p.text.as_str());
        let of = |at: usize| text.get(..at).unwrap_or(text).encode_utf16().count();
        of(r.start)..of(r.end)
    }

    fn range8(&self, r: &Range<usize>) -> Range<usize> {
        let text = self.word.pars.get(self.head.0).map_or("", |p| p.text.as_str());
        let of = |at: usize| {
            let mut n = 0;
            text.char_indices()
                .find(|(_, c)| {
                    let here = n >= at;
                    n += c.len_utf16();
                    here
                })
                .map_or(text.len(), |(i, _)| i)
        };
        of(r.start)..of(r.end)
    }
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.laid.borrow_mut().clear();
        let view = self.scroll.bounds().size;
        let room = if view.width > px(0.) { f32::from(view.width) } else { f32::from(window.viewport_size().width) };
        let z = self.zoom.min((room - 2. * GAP) / self.word.page).max(0.2);
        let wide = self.word.page - self.word.margins.0 - self.word.margins.1;
        let n = self.word.blocks.len();
        let mut tops = Vec::with_capacity(n + 1);
        let mut y = GAP + EDGE * z;
        for i in 0..n {
            tops.push(y);
            y += self.height(i, z);
        }
        tops.push(y);
        // The caret is brought near first, and to its exact place once it is drawn.
        let seen_height = f32::from(view.height).max(400.);
        let mut top = -f32::from(self.scroll.offset().y);
        let at = self.block_of(self.head.0);
        if self.reveal && n > 0 && (tops[at + 1] < top || tops[at] > top + seen_height) {
            top = (tops[at] - seen_height / 3.).max(0.);
            self.scroll.set_offset(point(px(0.), px(-top)));
        }
        let from = tops.partition_point(|t| *t < top - MORE).saturating_sub(1).min(n);
        let to = tops.partition_point(|t| *t < top + seen_height + MORE).min(n);
        let paper = |d: gpui::Div| d.w(px(self.word.page * z)).bg(rgb(0xFF_FF_FF)).pl(px(self.word.margins.0 * z)).pr(px(self.word.margins.1 * z));
        let mut all: Vec<AnyElement> = vec![];
        all.push(paper(div()).mt(px(GAP)).h(px(EDGE * z + tops.get(from).copied().unwrap_or(0.) - tops[0])).rounded_t(theme::r_8()).into_any_element());
        for i in from..to {
            let heights = Rc::clone(&self.heights);
            let me = cx.entity().downgrade();
            let measure = canvas(
                move |b, window, _| {
                    let h = f32::from(b.size.height);
                    let mut all = heights.borrow_mut();
                    if let Some(old) = all.get_mut(i)
                        && old.is_none_or(|o| (o - h).abs() > 0.5)
                    {
                        *old = Some(h);
                        let me = me.clone();
                        window.on_next_frame(move |_, cx| drop(me.update(cx, |_, cx| cx.notify())));
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .size_full();
            let b = &self.word.blocks[i];
            all.push(if matches!(b, Block::NewPage) {
                div()
                    .relative()
                    .child(measure)
                    .child(paper(div()).h(px(EDGE * z / 2.)).rounded_b(theme::r_8()))
                    .child(div().h(px(GAP)))
                    .child(paper(div()).h(px(EDGE * z / 2.)).rounded_t(theme::r_8()))
                    .into_any_element()
            } else {
                paper(div()).relative().child(measure).child(self.draw(b, wide, z)).into_any_element()
            });
        }
        all.push(paper(div()).h(px(EDGE * z + tops[n] - tops[to])).mb(px(GAP)).rounded_b(theme::r_8()).into_any_element());
        let (paint, me) = (cx.entity(), cx.entity());
        div()
            .id("page")
            .role(gpui::Role::MultilineTextInput)
            .aria_label(t("Pagina"))
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Page")
            .on_key_down(cx.listener(Self::key))
            .child(
                div()
                    .id("paper")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .cursor_text()
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_color(rgb(0x1A_1A_1A))
                    .ui_font()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
                    .on_mouse_move(cx.listener(Self::moved))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = false))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = false))
                    .on_mouse_down(
                        menu::BUTTON,
                        cx.listener(|this, e: &MouseDownEvent, window, cx| {
                            this.focus.focus(window, cx);
                            if !this.has_chosen()
                                && let Some(at) = this.hit(e.position)
                            {
                                this.go(at, false, cx);
                                this.reveal = false;
                            }
                            cx.stop_propagation();
                            cx.emit(PageEvent::Menu(e.position));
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
                    .children(all.into_iter().map(|e| div().flex_none().child(e))),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        let focus = paint.read(cx).focus.clone();
                        window.handle_input(&focus, ElementInputHandler::new(bounds, paint.clone()), cx);
                        let Some(c) = paint.read(cx).caret() else { return };
                        let view = me.read(cx).scroll.bounds();
                        if me.read(cx).reveal {
                            let (scroll, me) = (me.read(cx).scroll.clone(), me.clone());
                            let edge = px(24.);
                            let by = if c.top() < view.top() + edge { view.top() + edge - c.top() } else { (view.bottom() - edge - c.bottom()).min(px(0.)) };
                            window.on_next_frame(move |_, cx| {
                                let o = scroll.offset();
                                let y = (o.y + by).clamp(-scroll.max_offset().y, px(0.));
                                scroll.set_offset(point(o.x, y));
                                me.update(cx, |this, cx| {
                                    this.reveal = false;
                                    cx.notify();
                                });
                            });
                        }
                        if focus.is_focused(window) && view.contains(&c.center()) {
                            window.paint_quad(fill(c, rgb(0x1A_1A_1A)));
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(again(cx.weak_entity(), self.scroll.clone(), view))
            .child(scrollbar::scrollbar(self.scroll.clone(), Rc::clone(&self.bar)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_take_room_only_on_the_screen() {
        let text = "a\tț\tb";
        for at in [0, 1, 2, 4, 5, 6] {
            assert_eq!(from_seen(text, to_seen(text, at)), at);
        }
    }

    #[test]
    fn found_whatever_its_signs() {
        assert_eq!(places("Țara și ȚARĂ, tar", "tara"), [0..5, 10..16]);
        assert!(places("abc", "").is_empty());
    }
}
