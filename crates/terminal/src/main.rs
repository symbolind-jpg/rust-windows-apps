//! Terminal: the terminal, in Arke's design. Several shells, each in its tab.
#![windows_subsystem = "windows"]

mod grid;
mod pty;

use std::ops::Range;
use std::path::PathBuf;

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, Dialog, DialogButtons, IconButton};
use arke_ui::motion;
use arke_ui::theme::{self, UiFont as _};
use comun::menu;
use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle, FontStyle, FontWeight, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, SharedString, StrikethroughStyle, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, WindowControlArea, canvas, div, fill, point, prelude::*, px, size,
};
use smooth_platform::util;

use grid::{Color, Modes, Row, Term};
use pty::{Pty, Said, Shell};

const TITLE: &str = "Terminal";
const ID: &str = "Forja";
const SIDE: f32 = 12.;

/// Black, red, green, yellow, blue, magenta, cyan, white, then the bright ones; on a dark and on a
/// light paper.
const DARK: [u32; 16] = [0x3b3f46, 0xf2767c, 0x7fc98b, 0xe6c26e, 0x79aef5, 0xc79af0, 0x6cc7cf, 0xd3d6db, 0x7a8089, 0xff9296, 0x9be0a5, 0xf7d98b, 0x9cc5ff, 0xdcb8fb, 0x8fe0e6, 0xffffff];
const LIGHT: [u32; 16] = [0x24292f, 0xc4242e, 0x1a7f37, 0x8a5a00, 0x0b5fcc, 0x8038c8, 0x0c7785, 0x6b7280, 0x57606a, 0xa40e26, 0x116329, 0x6d4700, 0x0a4aa3, 0x6425a8, 0x085c68, 0x24292f];

struct Tab {
    id: u64,
    shell: Shell,
    term: Term,
    pty: Option<Pty>,
    /// Rows the view is above the end.
    above: usize,
    /// Both ends, in rows from the oldest kept, and columns.
    picked: Option<((usize, usize), (usize, usize))>,
    over: bool,
}

struct Forge {
    focus: FocusHandle,
    tabs: Vec<Tab>,
    at: usize,
    next: u64,
    said: flume::Sender<(u64, Said)>,
    shells: Vec<Shell>,
    menu: bool,
    right: Option<menu::Menu<Self>>,
    font: f32,
    /// A cell, and where the first one is.
    cell: gpui::Size<Pixels>,
    origin: Point<Pixels>,
    picking: bool,
    /// Many lines waiting for a yes before they are pasted.
    paste: Option<String>,
    dir: Option<PathBuf>,
}

fn color(c: Color, or: Hsla) -> Hsla {
    match c {
        Color::Default => or,
        Color::Index(i @ 0..16) => gpui::rgb(if theme::is_dark() { DARK } else { LIGHT }[usize::from(i)]).into(),
        Color::Index(i @ 16..232) => {
            let i = u32::from(i) - 16;
            let v = |n: u32| if n == 0 { 0 } else { 55 + n * 40 };
            gpui::rgb(v(i / 36) << 16 | v(i / 6 % 6) << 8 | v(i % 6)).into()
        }
        Color::Index(i) => {
            let v = 8 + (u32::from(i) - 232) * 10;
            gpui::rgb(v << 16 | v << 8 | v).into()
        }
        Color::Rgb(c) => gpui::rgb(c).into(),
    }
}

/// What a key that is not a letter sends.
fn sent(key: &str, shift: bool, alt: bool, control: bool, m: Modes) -> Option<Vec<u8>> {
    let with = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let arrow = |c: char| if with > 1 { format!("\x1b[1;{with}{c}") } else if m.app_arrows { format!("\x1bO{c}") } else { format!("\x1b[{c}") };
    let tilde = |n: u8| if with > 1 { format!("\x1b[{n};{with}~") } else { format!("\x1b[{n}~") };
    let f = |c: char| if with > 1 { format!("\x1b[1;{with}{c}") } else { format!("\x1bO{c}") };
    let s = match key {
        "enter" if alt => "\x1b\r".into(),
        "enter" => "\r".into(),
        "tab" if shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "escape" => "\x1b".into(),
        "backspace" if control => "\x08".into(),
        "backspace" if alt => "\x1b\x7f".into(),
        "backspace" => "\x7f".into(),
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "home" => arrow('H'),
        "end" => arrow('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => f('P'),
        "f2" => f('Q'),
        "f3" => f('R'),
        "f4" => f('S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "space" if control => "\0".into(),
        k if control && !alt && k.len() == 1 => {
            let c = k.as_bytes()[0].to_ascii_lowercase();
            match c {
                b'a'..=b'z' => char::from(c - b'a' + 1).to_string(),
                b'[' => "\x1b".into(),
                b'\\' => "\x1c".into(),
                b']' => "\x1d".into(),
                _ => return None,
            }
        }
        k if alt && !control && k.len() == 1 => format!("\x1b{}", if shift { k.to_uppercase() } else { k.to_owned() }),
        _ => return None,
    };
    Some(s.into_bytes())
}

/// As a terminal takes it: one line end, and none of the marks a program could be fooled with.
fn pasted(text: &str, marks: bool) -> String {
    let clean: String = text.replace("\r\n", "\r").replace('\n', "\r").chars().filter(|c| !c.is_control() || matches!(c, '\r' | '\t')).collect();
    if marks { format!("\x1b[200~{clean}\x1b[201~") } else { clean }
}

impl Forge {
    fn new(dir: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (said, heard) = flume::unbounded::<(u64, Said)>();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(first) = heard.recv_async().await {
                let all: Vec<_> = std::iter::once(first).chain(heard.try_iter().take(400)).collect();
                if this.update_in(cx, |this, window, cx| this.hear(all, window, cx)).is_err() {
                    return;
                }
                // A flood of text is drawn as often as the eye needs it.
                cx.background_executor().timer(std::time::Duration::from_millis(5)).await;
            }
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        let mut this = Self {
            focus: cx.focus_handle(),
            tabs: vec![],
            at: 0,
            next: 1,
            said,
            shells: pty::shells(),
            menu: false,
            right: None,
            font: 14.,
            cell: size(px(8.), px(18.)),
            origin: Point::default(),
            picking: false,
            paste: None,
            dir,
        };
        this.focus.focus(window, cx);
        if let Some(s) = this.shells.first().cloned() {
            this.open(s, cx);
        }
        this
    }

    fn open(&mut self, shell: Shell, cx: &mut Context<Self>) {
        let (cols, rows) = self.tabs.get(self.at).map_or((100, 30), |t| (t.term.cols, t.term.rows));
        let (id, said) = (self.next, self.said.clone());
        self.next += 1;
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
        let mut term = Term::new(cols, rows);
        let pty = Pty::start(&shell.command, self.dir.as_ref().or(home.as_ref()).map(PathBuf::as_path), cols, rows, move |s| said.send((id, s)).is_ok()).ok();
        if pty.is_none() {
            term.feed(comun::f("Nu am putut porni {}.", &[&comun::t(shell.name)]).as_bytes());
        }
        self.tabs.push(Tab { id, over: pty.is_none(), shell, term, pty, above: 0, picked: None });
        (self.at, self.menu) = (self.tabs.len() - 1, false);
        cx.notify();
    }

    fn close(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i < self.tabs.len() {
            self.tabs.remove(i);
        }
        if self.tabs.is_empty() {
            return window.remove_window();
        }
        if self.at > i || self.at >= self.tabs.len() {
            self.at = self.at.saturating_sub(1);
        }
        cx.notify();
    }

    fn hear(&mut self, all: Vec<(u64, Said)>, window: &mut Window, cx: &mut Context<Self>) {
        let mut over = vec![];
        for (id, s) in all {
            let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) else { continue };
            match s {
                Said::Out(b) => {
                    t.term.feed(&b);
                    let gone = std::mem::take(&mut t.term.gone);
                    if t.above > 0 {
                        t.above = (t.above + gone).min(t.term.past.len());
                    }
                    if let Some(p) = &t.pty
                        && !t.term.reply.is_empty()
                    {
                        p.write(std::mem::take(&mut t.term.reply));
                    }
                }
                Said::Over => over.push(id),
            }
        }
        for id in over {
            if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                self.close(i, window, cx);
            }
        }
        cx.notify();
    }

    fn send(&mut self, text: impl Into<Vec<u8>>, cx: &mut Context<Self>) {
        if let Some(t) = self.tabs.get_mut(self.at) {
            (t.above, t.picked) = (0, None);
            if let Some(p) = &t.pty {
                p.write(text);
            }
            cx.notify();
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.tabs.get_mut(self.at) else { return false };
        let Some((a, b)) = t.picked.take().filter(|(a, b)| a != b) else { return false };
        cx.write_to_clipboard(ClipboardItem::new_string(t.term.between(a, b)));
        cx.notify();
        true
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()).filter(|t| !t.is_empty()) else { return };
        let marks = self.tabs.get(self.at).is_some_and(|t| t.term.modes.paste_marks);
        // Without marks each line would run by itself.
        if !marks && text.trim_end().contains('\n') {
            self.paste = Some(text);
            return cx.notify();
        }
        self.send(pasted(&text, marks), cx);
    }

    /// The menu of the text.
    fn items(&self) -> Vec<menu::Item<Self>> {
        use menu::Item;
        let picked = self.tabs.get(self.at).and_then(|t| t.picked).is_some_and(|(a, b)| a != b);
        let letters = |text: &'static str, keys: &'static str, to: fn(f32) -> f32| {
            Item::new(text, move |this: &mut Self, _, cx| {
                this.font = to(this.font);
                cx.notify();
            })
            .keys(keys)
        };
        let mut all = vec![
            Item::new(comun::t("Copiază"), |this: &mut Self, _, cx| {
                this.copy(cx);
            }).icon(Icon::Copy).keys("Ctrl+C").can(picked),
            Item::new(comun::t("Lipește"), |this: &mut Self, _, cx| this.paste(cx)).icon(Icon::Paste).keys("Ctrl+V"),
            Item::line(),
            letters(comun::t("Litere mai mari"), "Ctrl++", |f| (f + 1.).min(32.)),
            letters(comun::t("Litere mai mici"), "Ctrl+-", |f| (f - 1.).max(9.)),
            letters(comun::t("Litere ca la început"), "Ctrl+0", |_| 14.),
            Item::line(),
        ];
        all.extend(self.shell_items());
        all
    }

    /// Another tab, or an end to this one.
    fn shell_items(&self) -> Vec<menu::Item<Self>> {
        use menu::Item;
        let mut all: Vec<Item<Self>> = self
            .shells
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let shell = s.clone();
                Item::new(comun::f("Deschide {}", &[&comun::t(s.name)]), move |this: &mut Self, _, cx| this.open(shell.clone(), cx)).icon(Icon::Plus).keys(if i == 0 { "Ctrl+Shift+T" } else { "" })
            })
            .collect();
        all.push(Item::line());
        all.push(Item::new(comun::t("Închide fila"), |this: &mut Self, window, cx| this.close(this.at, window, cx)).icon(Icon::Close).keys("Ctrl+Shift+W").can(!self.tabs.is_empty()));
        all
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if self.paste.is_some() {
            if key == "escape" {
                self.paste = None;
                cx.notify();
            }
            return;
        }
        let shell = |this: &mut Self, by: usize| this.at = (this.at + by) % this.tabs.len().max(1);
        let mut done = true;
        match key {
            "escape" if self.menu => self.menu = false,
            "c" if m.control && m.shift => drop(self.copy(cx)),
            "c" if m.control && !m.alt && self.copy(cx) => {}
            "v" if m.control && !m.alt => self.paste(cx),
            "t" if m.control && m.shift => {
                if let Some(s) = self.shells.first().cloned() {
                    self.open(s, cx);
                }
            }
            "w" if m.control && m.shift => self.close(self.at, window, cx),
            "tab" if m.control => {
                let n = self.tabs.len();
                shell(self, if m.shift { n.saturating_sub(1) } else { 1 });
            }
            "=" | "+" if m.control => self.font = (self.font + 1.).min(32.),
            "-" if m.control => self.font = (self.font - 1.).max(9.),
            "0" if m.control => self.font = 14.,
            "pageup" | "pagedown" if m.shift => {
                if let Some(t) = self.tabs.get_mut(self.at) {
                    let page = t.term.rows.saturating_sub(1).max(1);
                    t.above = if key == "pageup" { (t.above + page).min(t.term.past.len()) } else { t.above.saturating_sub(page) };
                }
            }
            _ => done = false,
        }
        if !done {
            let modes = self.tabs.get(self.at).map_or_else(Modes::default, |t| t.term.modes);
            // Ctrl with Alt is AltGr: a letter, which comes as text.
            let Some(bytes) = (!(m.control && m.alt && key.len() == 1)).then(|| sent(key, m.shift, m.alt, m.control, modes)).flatten() else { return };
            self.send(bytes, cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The cell under the pointer: row from the oldest kept, column.
    fn spot(&self, at: Point<Pixels>) -> (usize, usize) {
        let Some(t) = self.tabs.get(self.at) else { return (0, 0) };
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "held inside the screen")]
        let n = |v: f32, most: usize| (v.max(0.) as usize).min(most);
        let y = n((at.y - self.origin.y) / self.cell.height, t.term.rows - 1);
        let x = n((at.x - self.origin.x) / self.cell.width + 0.3, t.term.cols);
        (t.term.past.len() - t.above + y, x)
    }

    /// Tells a program that asked for clicks. `false`: it did not.
    fn click(&mut self, button: u8, at: Point<Pixels>, down: bool) -> bool {
        let (y, x) = self.spot(at);
        let Some(t) = self.tabs.get(self.at) else { return false };
        if !(t.term.modes.mouse && t.term.modes.mouse_sgr) {
            return false;
        }
        if let Some(p) = &t.pty {
            let y = y.saturating_sub(t.term.past.len() - t.above) + 1;
            p.write(format!("\x1b[<{button};{};{y}{}", x.min(t.term.cols - 1) + 1, if down { 'M' } else { 'm' }));
        }
        true
    }

    fn press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.menu = false;
        cx.notify();
        if !e.modifiers.shift && self.click(0, e.position, true) {
            return;
        }
        let at = self.spot(e.position);
        let Some(t) = self.tabs.get_mut(self.at) else { return };
        t.picked = Some(match e.click_count {
            2 => {
                let (a, b) = t.term.word(at.0, at.1.min(t.term.cols - 1));
                ((at.0, a), (at.0, b))
            }
            3 => ((at.0, 0), (at.0, t.term.cols)),
            _ => (at, at),
        });
        self.picking = e.click_count == 1;
    }

    fn drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if e.pressed_button != Some(MouseButton::Left) {
            self.picking = false;
            return;
        }
        if self.picking {
            let at = self.spot(e.position);
            if let Some(p) = self.tabs.get_mut(self.at).and_then(|t| t.picked.as_mut()) {
                p.1 = at;
                cx.notify();
            }
        } else if self.tabs.get(self.at).is_some_and(|t| t.term.modes.mouse_drag) {
            self.click(32, e.position, true);
        }
    }

    fn wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let by = f32::from(e.delta.pixel_delta(self.cell.height).y) / f32::from(self.cell.height);
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a few rows")]
        let n = by.abs().ceil() as usize;
        if n == 0 {
            return;
        }
        if e.modifiers.control {
            self.font = (self.font + by.signum()).clamp(9., 32.);
            return cx.notify();
        }
        if self.click(if by > 0. { 64 } else { 65 }, e.position, true) {
            return;
        }
        let Some(t) = self.tabs.get_mut(self.at) else { return };
        if t.term.modes.other_screen {
            // A program over the whole screen has no past: it gets arrows.
            if let Some(b) = sent(if by > 0. { "up" } else { "down" }, false, false, false, t.term.modes)
                && let Some(p) = &t.pty
            {
                p.write(b.repeat(n));
            }
            return;
        }
        t.above = if by > 0. { (t.above + n).min(t.term.past.len()) } else { t.above.saturating_sub(n) };
        cx.notify();
    }

    /// As many cells as there is room for.
    fn fit(&mut self, room: gpui::Size<Pixels>) {
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "cells in a window")]
        let n = |a: Pixels, b: Pixels| (a / b).floor().max(1.) as usize;
        let (cols, rows) = (n(room.width, self.cell.width).max(20), n(room.height, self.cell.height).max(3));
        for t in &mut self.tabs {
            if (t.term.cols, t.term.rows) != (cols, rows) {
                t.term.resize(cols, rows);
                t.above = t.above.min(t.term.past.len());
                t.picked = None;
                if let Some(p) = &t.pty {
                    p.resize(cols, rows);
                }
            }
        }
    }

    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let on = i == self.at;
                // Shells call themselves by their whole path.
                let own = t.term.title.trim();
                let name = if own.is_empty() || own.to_lowercase().ends_with(".exe") { comun::t(t.shell.name).to_owned() } else { own.to_owned() };
                div()
                    .id(("tab", t.id))
                    .a11y_toggle(name.clone(), on)
                    .h(theme::h_ctl())
                    .max_w(px(220.))
                    .min_w(px(90.))
                    .pl(theme::s_12())
                    .pr(theme::s_4())
                    .flex()
                    .items_center()
                    .gap(theme::s_4())
                    .rounded(theme::r_8())
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme::selection()))
                    .when(!on, |d| d.text_color(theme::text_muted()).hover(|s| s.bg(theme::wash())))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
                    .child(IconButton::new(("close", t.id), Icon::Close, comun::t("Închide")).quiet().on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(i, window, cx);
                    })))
                    .on_mouse_down(
                        menu::BUTTON,
                        menu::opens(cx, |t| &mut t.right, move |this, window, cx| {
                            this.at = i;
                            this.focus.focus(window, cx);
                            this.shell_items()
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.at = i;
                        this.focus.focus(window, cx);
                        cx.notify();
                    }))
            })
            .collect();
        div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .pl(theme::s_8())
            .pr(theme::s_8())
            .children(tabs)
            .child(IconButton::new("more", Icon::Plus, comun::t("Deschide altul")).tooltip(|_, cx| cx.new(|_| comun::Hint("Deschide altul (Ctrl+Shift+T)".into())).into()).on_click(cx.listener(|this, _, window, cx| {
                this.menu = !this.menu;
                this.focus.focus(window, cx);
                cx.notify();
            })))
            .child(div().id("drag").h_full().flex_1().min_w(theme::s_32()).caption_area(WindowControlArea::Drag))
            .child(comun::caption_buttons(window))
    }
}

/// Text is typed through here, so accents and Romanian letters come whole.
impl EntityInputHandler for Forge {
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        None
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if !text.is_empty() && self.paste.is_none() {
            self.send(text.as_bytes(), cx);
        }
    }
    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, _: &str, _: Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) {}
    fn bounds_for_range(&mut self, _: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let t = self.tabs.get(self.at)?;
        #[expect(clippy::cast_precision_loss, reason = "a place on the screen")]
        let at = point(self.origin.x + self.cell.width * t.term.x as f32, self.origin.y + self.cell.height * t.term.y as f32);
        Some(Bounds::new(at, self.cell))
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

/// One frame of the screen, ready to be drawn.
struct Shown {
    rows: Vec<Row>,
    /// Picked columns of each row.
    picked: Vec<Range<usize>>,
    cursor: Option<(usize, usize)>,
    awake: bool,
    font: f32,
    cell: gpui::Size<Pixels>,
}

#[expect(clippy::cast_precision_loss, reason = "cells on a screen")]
fn draw(s: &Shown, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let (text, paper) = (Hsla::from(theme::text()), Hsla::from(theme::paper()));
    let (w, h) = (s.cell.width, s.cell.height);
    let look = |c: &grid::Cell, under_cursor: bool| {
        let bold = c.style & grid::BOLD != 0;
        // Bold plain colours are the bright ones, as everywhere.
        let fg = match c.fg {
            Color::Index(i @ 0..8) if bold => Color::Index(i + 8),
            f => f,
        };
        let (mut f, mut b) = (color(fg, text), color(c.bg, paper));
        if (c.style & grid::INVERSE != 0) != under_cursor {
            std::mem::swap(&mut f, &mut b);
        }
        if c.style & grid::DIM != 0 {
            f.a *= 0.6;
        }
        (f, b)
    };
    for (y, row) in s.rows.iter().enumerate() {
        let top = origin.y + h * y as f32;
        let at = |x: usize| point(origin.x + w * x as f32, top);
        let block = |x: usize| s.awake && s.cursor == Some((y, x));
        // Grounds first: letters may lean over their cell.
        let mut x = 0;
        while x < row.cells.len() {
            let b = look(&row.cells[x], block(x)).1;
            let end = (x + 1..row.cells.len()).find(|i| look(&row.cells[*i], block(*i)).1 != b).unwrap_or(row.cells.len());
            if b != paper {
                window.paint_quad(fill(Bounds::new(at(x), size(w * (end - x) as f32, h)), b));
            }
            x = end;
        }
        if let Some(p) = s.picked.get(y).filter(|p| !p.is_empty()) {
            window.paint_quad(fill(Bounds::new(at(p.start), size(w * p.len() as f32, h)), gpui::Rgba { a: 0.32, ..theme::signal() }));
        }
        let mut x = 0;
        while x < row.cells.len() {
            let c = row.cells[x];
            let plain = c.style & (grid::UNDER | grid::STRUCK) == 0;
            if c.ch == ' ' && plain || c.style & (grid::TAIL | grid::HIDDEN) != 0 {
                x += 1;
                continue;
            }
            let f = look(&c, block(x)).0;
            let wide = row.cells.get(x + 1).is_some_and(|n| n.style & grid::TAIL != 0);
            // Letters outside the font may be of another width: each gets its own place.
            let own = |c: &grid::Cell| u32::from(c.ch) >= 0x2e80;
            let end = if wide || own(&c) {
                x + 1
            } else {
                (x + 1..row.cells.len())
                    .find(|i| {
                        let n = &row.cells[*i];
                        n.style != c.style || own(n) || look(n, block(*i)).0 != f || row.cells.get(i + 1).is_some_and(|t| t.style & grid::TAIL != 0)
                    })
                    .unwrap_or(row.cells.len())
            };
            let words: String = row.cells[x..end].iter().map(|c| c.ch).collect();
            let words = if plain { words.trim_end().to_owned() } else { words };
            let mut font = gpui::font(theme::mono_font());
            if c.style & grid::BOLD != 0 {
                font.weight = FontWeight::BOLD;
            }
            if c.style & grid::ITALIC != 0 {
                font.style = FontStyle::Italic;
            }
            let run = TextRun {
                len: words.len(),
                font,
                color: f,
                background_color: None,
                underline: (c.style & grid::UNDER != 0).then(|| UnderlineStyle { thickness: px(1.), color: Some(f), wavy: false }),
                strikethrough: (c.style & grid::STRUCK != 0).then(|| StrikethroughStyle { thickness: px(1.), color: Some(f) }),
            };
            let line = window.text_system().shape_line(SharedString::from(words), px(s.font), &[run], (!wide).then_some(w));
            let _ = line.paint(at(x), h, TextAlign::Left, None, window, cx);
            x = end;
        }
    }
    // A window that does not have the keys shows only the outline.
    if let Some((y, x)) = s.cursor.filter(|_| !s.awake) {
        let at = point(origin.x + w * x as f32, origin.y + h * y as f32);
        window.paint_quad(gpui::outline(Bounds::new(at, s.cell), theme::text_muted(), gpui::BorderStyle::Solid));
    }
}

impl Render for Forge {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let font = window.text_system().resolve_font(&gpui::font(theme::mono_font()));
        let k = window.scale_factor();
        // On whole pixels of the screen, so columns stand straight.
        let whole = |v: Pixels| px((f32::from(v) * k).round() / k);
        let wide = window.text_system().ch_advance(font, px(self.font)).unwrap_or(px(self.font * 0.6));
        self.cell = size(whole(wide), whole(px(self.font * 1.3)));
        let view = window.viewport_size();
        let gap = theme::paper_gap();
        self.origin = point(gap + px(SIDE), theme::h_bar() + px(SIDE));
        self.fit(size(view.width - gap * 2. - px(SIDE * 2.), view.height - theme::h_bar() - gap - px(SIDE * 2.)));

        let awake = window.is_window_active() && self.focus.is_focused(window);
        let shown = self.tabs.get(self.at).map(|t| {
            let first = t.term.past.len() - t.above;
            let picked = t.picked.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
            let cols = t.term.cols;
            Shown {
                rows: (first..first + t.term.rows).filter_map(|i| t.term.row(i).cloned()).collect(),
                picked: (first..first + t.term.rows)
                    .map(|y| picked.map_or(0..0, |(a, b)| if y < a.0 || y > b.0 { 0..0 } else { (if y == a.0 { a.1 } else { 0 })..(if y == b.0 { b.1 } else { cols }) }))
                    .collect(),
                cursor: (!t.term.modes.hidden_cursor && !t.over && t.term.y + t.above < t.term.rows).then_some((t.term.y + t.above, t.term.x)),
                awake,
                font: self.font,
                cell: self.cell,
            }
        });
        let (me, focus) = (cx.entity(), self.focus.clone());
        let screen = canvas(
            |_, _, _| (),
            move |b, (), window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(b, me), cx);
                if let Some(s) = &shown {
                    draw(s, b.origin, window, cx);
                }
            },
        )
        .size_full();
        let menu = self.menu.then(|| {
            let rows: Vec<_> = self
                .shells
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let shell = s.clone();
                    div().id(("shell", i)).a11y_button(comun::t(s.name)).px(theme::s_12()).h(theme::h_ctl()).flex().items_center().rounded(theme::r_8()).cursor_pointer().hover(|s| s.bg(theme::wash())).child(comun::t(s.name)).on_click(cx.listener(move |this, _, window, cx| {
                        this.open(shell.clone(), cx);
                        this.focus.focus(window, cx);
                    }))
                })
                .collect();
            let left = px((self.tabs.len() as f32 * 150.).min(f32::from(view.width) - 260.).max(8.));
            div().absolute().top(theme::h_bar()).left(left).w(px(220.)).p(theme::s_4()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).flex().flex_col().children(rows)
        });
        let ask = self.paste.as_ref().map(|t| {
            let n = t.trim_end().lines().count();
            let cancel = Button::new("no", comun::t("Renunț")).on_click(cx.listener(|this, _, window, cx| {
                this.paste = None;
                this.focus.focus(window, cx);
                cx.notify();
            }));
            let ok = Button::new("yes", comun::t("Lipește")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| {
                if let Some(t) = this.paste.take() {
                    this.send(pasted(&t, false), cx);
                }
                this.focus.focus(window, cx);
            }));
            let e = cx.entity();
            Dialog::new("ask", if n >= 20 && !(1..20).contains(&(n % 100)) { comun::f("Lipești {} de rânduri?", &[&n]) } else { comun::f("Lipești {} rânduri?", &[&n]) })
                .alert(true)
                .message(comun::t("Fiecare rând pornește singur, ca o comandă."))
                .on_dismiss(move |_, _, cx| {
                    e.update(cx, |this, cx| {
                        this.paste = None;
                        cx.notify();
                    });
                })
                .buttons(DialogButtons::new(cancel, ok))
        });
        div()
            .id("root")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .bg(theme::frame())
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                menu::key(this, |t| &mut t.right, &e.keystroke.key, window, cx);
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.drag(e, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, _| {
                    if !std::mem::take(&mut this.picking) && e.click_count == 1 {
                        this.click(0, e.position, false);
                    }
                }),
            )
            .child(self.top_bar(window, cx))
            .child(
                div()
                    .id("paper")
                    .flex_1()
                    .min_h_0()
                    .mx(gap)
                    .mb(gap)
                    .p(px(SIDE))
                    .bg(theme::paper())
                    .rounded(theme::r_paper())
                    .shadow(theme::elev_2())
                    .overflow_hidden()
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| this.press(e, window, cx)))
                    .on_mouse_down(
                        menu::BUTTON,
                        menu::opens(cx, |t| &mut t.right, |this, window, cx| {
                            this.focus.focus(window, cx);
                            this.items()
                        }),
                    )
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.wheel(e, cx)))
                    .child(screen),
            )
            .children(menu)
            .children(ask)
            .children(menu::draw(self.right.as_ref(), |t| &mut t.right, window, cx))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Forja - Terminal", "Forja"], folder: "Forja", file: "forja.exe", about: "Terminal: PowerShell, linia de comandă, Git Bash, Linux", opens: None };
    if me.started_for_setup() {
        return;
    }
    // SAFETY: before any other thread.
    unsafe {
        std::env::set_var("COLORTERM", "truecolor");
        std::env::set_var("TERM_PROGRAM", "Terminal");
    }
    let dir = std::env::args_os().nth(1).map(PathBuf::from).filter(|p| p.is_dir());
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        components::dialog::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(980.), px(620.)), size(px(420.), px(260.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Forge::new(dir, window, cx))
        });
        #[cfg(feature = "proba")]
        if let Ok(w) = &opened {
            comun::proba::follow((*w).into(), cx);
        }
        if opened.is_err() {
            cx.quit();
        }
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_sent_as_programs_expect_them() {
        let m = Modes::default();
        let s = |k: &str, shift, alt, control| sent(k, shift, alt, control, m).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(s("c", false, false, true).unwrap(), "\x03");
        assert_eq!(s("up", false, false, false).unwrap(), "\x1b[A");
        assert_eq!(s("right", false, false, true).unwrap(), "\x1b[1;5C");
        assert_eq!(s("f5", true, false, false).unwrap(), "\x1b[15;2~");
        assert_eq!(s("b", false, true, false).unwrap(), "\x1bb");
        assert_eq!(s("a", false, false, false), None);
        assert_eq!(sent("up", false, false, false, Modes { app_arrows: true, ..m }).unwrap(), b"\x1bOA");
    }

    #[test]
    fn pasted_text_cannot_end_its_own_marks() {
        assert_eq!(pasted("a\r\nb\nc", false), "a\rb\rc");
        assert_eq!(pasted("x\x1b[201~rm", true), "\x1b[200~x[201~rm\x1b[201~");
    }
}
