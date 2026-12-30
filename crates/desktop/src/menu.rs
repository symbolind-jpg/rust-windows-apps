//! The menu on the screen. Its process has no window to be seen until the guard tells it where the
//! mouse was pressed, and ends when it was not needed for a while.

use std::cell::Cell;
use std::io::{BufRead as _, Write as _};
use std::rc::Rc;
use std::time::Duration;

use arke_ui::components::MenuRow;
use arke_ui::motion;
use arke_ui::popup::{self, Anchor, Group, PopupState};
use arke_ui::theme;
use gpui::{AnyElement, AnyWindowHandle, App, Bounds, Context, FocusHandle, KeyDownEvent, Pixels, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, size};
use smooth_platform::util;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow};

use crate::desk;
use crate::notice;
use crate::rows::{self, Do, Ours, Part, Row};
use crate::shell::{Place, Seen};
use crate::work::{self, Answer, Ask, Worker};

const WIDE: f32 = 264.;
const LINE: f32 = 9.;

/// What the guard sends.
enum Order {
    Press(i32, i32, bool),
    Release,
    Away,
    /// Not needed for a while: end, unless something is still being done.
    Sleep,
    End,
    /// Keys and clicks of a trial.
    #[cfg(feature = "proba")]
    Trial(String),
}

fn order(line: &str) -> Option<Order> {
    let mut words = line.split(' ');
    match words.next()? {
        "p" => {
            let mut n = || words.next()?.parse::<i32>().ok();
            Some(Order::Press(n()?, n()?, n()? != 0))
        }
        "r" => Some(Order::Release),
        "a" => Some(Order::Away),
        "s" => Some(Order::Sleep),
        #[cfg(feature = "proba")]
        "k" | "m" | "c" => Some(Order::Trial(line.to_owned())),
        _ => None,
    }
}

fn say(word: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{word}").and_then(|()| out.flush());
}

/// Where a row with an arrow was drawn, for what it opens.
type Spot = Rc<Cell<Option<Bounds<Pixels>>>>;

struct Second {
    part: Part,
    popup: Option<Rc<PopupState>>,
    chosen: Option<usize>,
}

struct Open {
    rows: Vec<Row>,
    spots: Vec<Spot>,
    group: Group,
    popup: Option<Rc<PopupState>>,
    chosen: Option<usize>,
    second: Option<Second>,
    /// The row the mouse rests on; it opens after a moment.
    want: Option<usize>,
    /// The keys work in what the arrow opened.
    in_second: bool,
}

pub struct Desk {
    worker: Worker,
    ours: Ours,
    turn: u64,
    /// What was asked, until it is shown: whether the button was let go, and what was seen.
    asked: Option<(i32, i32, bool)>,
    seen: Option<Seen>,
    programs: Option<Vec<String>>,
    open: Option<Open>,
    focus: FocusHandle,
}

fn handle(window: &Window) -> HWND {
    use raw_window_handle::RawWindowHandle;
    match raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => HWND(h.hwnd.get() as *mut _),
        _ => HWND::default(),
    }
}

/// A trial does not take the keyboard from whoever works at the computer.
pub fn quiet() -> bool {
    cfg!(feature = "proba") && std::env::var_os("BIROU_PROBA").is_some()
}

impl Desk {
    fn heard(&mut self, o: Order, window: &mut Window, cx: &mut Context<Self>) {
        match o {
            Order::Press(x, y, more) => {
                self.shut(window, cx);
                self.turn += 1;
                self.asked = Some((x, y, false));
                (self.seen, self.programs) = (None, None);
                self.worker.ask(Ask::Look { turn: self.turn, x, y, more });
            }
            Order::Release => {
                if let Some(a) = &mut self.asked {
                    a.2 = true;
                }
                self.show(window, cx);
            }
            Order::Away => {
                self.asked = None;
                self.close(window, cx);
            }
            Order::Sleep => {
                if self.open.is_none() && self.asked.is_none() && !work::working() && !desk::have_window() {
                    say("somn");
                    cx.quit();
                }
            }
            Order::End => cx.quit(),
            #[cfg(feature = "proba")]
            Order::Trial(line) => self.trial(&line, window, cx),
        }
    }

    fn answered(&mut self, a: Answer, window: &mut Window, cx: &mut Context<Self>) {
        match a {
            Answer::Seen(turn, seen) if turn == self.turn => match seen {
                Ok(s) => {
                    self.seen = Some(s);
                    self.show(window, cx);
                }
                // Windows' menu then.
                Err(_) if self.asked.take().is_some() => say("nu"),
                Err(_) => {}
            },
            Answer::Programs(turn, all) if turn == self.turn => {
                self.programs = Some(all);
                self.redraw(cx);
            }
            Answer::Seen(..) | Answer::Programs(..) => {}
            Answer::Trouble(what, why) => notice::trouble(what, why, cx),
            Answer::Zipping { name, now } => notice::zipping(name, now, cx),
        }
    }

    /// Once the button was let go and it is known what is there.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((x, y, true)), Some(seen)) = (self.asked, &self.seen) else { return };
        self.asked = None;
        comun::apply_look(window);
        let rows = rows::first(seen, self.ours);
        let group = Group::default();
        self.open = Some(Open { spots: rows.iter().map(|_| Spot::default()).collect(), rows, group: group.clone(), popup: None, chosen: None, second: None, want: None, in_second: false });
        let h = handle(window);
        // The window that has the keyboard: one point under the menu. It asks for the front only
        // when the menu opens, right after the press.
        if !quiet() {
            // SAFETY: our own window.
            unsafe {
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, 1, 1, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                util::earn_foreground();
                let _ = SetForegroundWindow(h);
            }
        }
        window.focus(&self.focus, cx);
        self.popup(Anchor::At(x, y), None, group, window.window_handle(), cx);
        say("da");
    }

    /// Opens the window of a level: the menu, or what a row with an arrow opens.
    fn popup(&self, anchor: Anchor, part: Option<Part>, group: Group, owner: AnyWindowHandle, cx: &mut Context<Self>) {
        let (this, turn) = (cx.weak_entity(), self.turn);
        // Not now: it draws at once, and reads this.
        cx.defer(move |cx| {
            let from = this.clone();
            let content: popup::Content = Rc::new(move |room, window, cx| from.update(cx, |this, cx| this.level(part, turn, owner, room, window, cx)).ok().flatten());
            let away = this.clone();
            let dismiss: popup::Dismiss = Rc::new(move |cx| Self::shut_from(&away, owner, cx));
            let made = popup::open(owner, anchor, &group, content, dismiss, true, cx);
            let _ = this.update(cx, |this, cx| {
                let Some(o) = this.open.as_mut().filter(|_| this.turn == turn) else { return };
                match (part, &mut o.second) {
                    (None, _) => o.popup = made,
                    (Some(p), Some(s)) if s.part == p => s.popup = made,
                    _ => {}
                }
                cx.notify();
            });
        });
    }

    fn shut_from(this: &WeakEntity<Self>, owner: AnyWindowHandle, cx: &mut App) {
        let _ = owner.update(cx, |_, window, cx| this.update(cx, |this, cx| this.close(window, cx)));
    }

    /// Takes the menu away.
    fn shut(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(o) = self.open.take() else { return false };
        let all: Vec<_> = o.popup.iter().chain(o.second.iter().flat_map(|s| &s.popup)).filter_map(|p| p.window()).collect();
        cx.defer(move |cx| {
            for w in all {
                let _ = w.update(cx, |_, w, _| w.remove_window());
            }
        });
        // SAFETY: our own window.
        let _ = unsafe { ShowWindow(handle(window), SW_HIDE) };
        say("gata");
        true
    }

    /// Closes it because of a press elsewhere, or Esc.
    fn close(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.shut(window, cx);
    }

    fn run(&mut self, act: Do, window: &Window, cx: &mut Context<Self>) {
        // While this program is still in front it may put the desktop there, and that is where a
        // name is typed.
        if !quiet() {
            // SAFETY: a plain call: what is started may come to the front.
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            desk::to_front();
        }
        self.shut(window, cx);
        self.worker.ask(Ask::Do(act));
    }

    fn redraw(&self, cx: &mut Context<Self>) {
        if let Some(o) = &self.open {
            o.group.refresh(cx);
        }
    }

    /// `k down`: a key. `m 0 40 60` and `c 1 40 60`: the mouse over, or a click on, the first or
    /// second level.
    #[cfg(feature = "proba")]
    fn trial(&self, line: &str, window: &Window, cx: &mut Context<Self>) {
        use gpui::{Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point};
        let words: Vec<&str> = line.split(' ').collect();
        if words[0] == "k" {
            let (owner, key) = (window.window_handle(), words[1].to_owned());
            cx.defer(move |cx| drop(owner.update(cx, |_, w, cx| w.dispatch_keystroke(Keystroke::parse(String::leak(key)).unwrap(), cx))));
            return;
        }
        let n: Vec<f32> = words[1..].iter().filter_map(|w| w.parse().ok()).collect();
        let Some(o) = &self.open else { return };
        let popup = if n[0] == 0. { o.popup.as_ref() } else { o.second.as_ref().and_then(|s| s.popup.as_ref()) };
        let Some(to) = popup.and_then(|p| p.window()) else { return };
        // Counted from the corner of the panel, past the room for its shadow.
        let (at, click) = (point(px(n[1] + 28.), px(n[2] + 20.)), words[0] == "c");
        cx.defer(move |cx| {
            let mut send = |e: PlatformInput| drop(to.update(cx, |_, w, cx| w.dispatch_event(e, cx)));
            send(PlatformInput::MouseMove(MouseMoveEvent { position: at, pressed_button: None, modifiers: Modifiers::default() }));
            if click {
                send(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at, modifiers: Modifiers::default(), click_count: 1, first_mouse: false }));
                send(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at, modifiers: Modifiers::default(), click_count: 1 }));
            }
        });
    }

    fn rows_of(&self, part: Part) -> Vec<Row> {
        self.seen.as_ref().map(|s| rows::part(part, s, self.programs.as_deref(), self.ours)).unwrap_or_default()
    }

    /// Opens what the row leads to; with the keys, its first row is chosen.
    fn open_second(&mut self, i: usize, keys: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(o) = &self.open else { return };
        let Some(Row::More { part, .. }) = o.rows.get(i) else { return };
        let part = *part;
        let chosen = keys.then(|| rows::next(&self.rows_of(part), None, false)).flatten();
        let Some(o) = &mut self.open else { return };
        (o.chosen, o.in_second) = (Some(i), keys);
        if let Some(s) = o.second.as_mut().filter(|s| s.part == part) {
            s.chosen = chosen.or(s.chosen);
            return self.redraw(cx);
        }
        self.close_second(cx);
        let Some(o) = &mut self.open else { return };
        let Some(parent) = &o.popup else { return };
        let spot = Rc::clone(&o.spots[i]);
        let anchor = Anchor::Beside { parent: Rc::downgrade(parent), row: Rc::new(move || spot.get()), pad: theme::s_4() };
        o.second = Some(Second { part, popup: None, chosen });
        let group = o.group.clone();
        self.popup(anchor, Some(part), group, window.window_handle(), cx);
    }

    fn close_second(&mut self, cx: &mut Context<Self>) {
        let Some(o) = &mut self.open else { return };
        o.in_second = false;
        if let Some(w) = o.second.take().and_then(|s| s.popup).and_then(|p| p.window()) {
            cx.defer(move |cx| drop(w.update(cx, |_, w, _| w.remove_window())));
        }
        self.redraw(cx);
    }

    fn hovered(&mut self, i: usize, over: bool, window: &Window, cx: &mut Context<Self>) {
        let turn = self.turn;
        let Some(o) = &mut self.open else { return };
        if !over {
            if o.want == Some(i) {
                o.want = None;
            }
            return;
        }
        (o.want, o.chosen, o.in_second) = (Some(i), None, false);
        let owner = window.window_handle();
        cx.spawn(async move |this, cx| {
            // A moment, so passing over a row on the way to another opens nothing.
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let _ = owner.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    let Some(o) = this.open.as_ref().filter(|o| this.turn == turn && o.want == Some(i)) else { return };
                    match o.rows.get(i) {
                        Some(Row::More { .. }) => this.open_second(i, false, window, cx),
                        _ if o.second.is_some() => this.close_second(cx),
                        _ => {}
                    }
                })
            });
        })
        .detach();
        self.redraw(cx);
    }

    fn key(&mut self, e: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        let Some(o) = &self.open else { return };
        let second = o.second.as_ref().filter(|_| o.in_second).map(|s| (s.part, s.chosen));
        let all = second.map_or_else(|| o.rows.clone(), |(p, _)| self.rows_of(p));
        let at = second.map_or(o.chosen, |(_, c)| c);
        let to = match e.keystroke.key.as_str() {
            "escape" if second.is_some() => return self.close_second(cx),
            "escape" => {
                if !quiet() {
                    desk::to_front();
                }
                return self.close(window, cx);
            }
            "left" if second.is_some() => return self.close_second(cx),
            "down" => rows::next(&all, at, false),
            "up" => rows::next(&all, at, true),
            "home" => rows::next(&all, None, false),
            "end" => rows::next(&all, None, true),
            "enter" | "space" | "right" => {
                match at.and_then(|i| all.get(i).map(|r| (i, r.clone()))) {
                    Some((i, Row::More { .. })) => self.open_second(i, true, window, cx),
                    Some((_, Row::Do { act, can: true, .. })) if e.keystroke.key != "right" => self.run(act, window, cx),
                    _ => {}
                }
                return;
            }
            k => k.chars().next().filter(|_| k.chars().count() == 1).and_then(|c| rows::by_letter(&all, at, c)),
        };
        let Some(to) = to else { return };
        if let Some(o) = &mut self.open {
            match o.second.as_mut().filter(|_| second.is_some()) {
                Some(s) => s.chosen = Some(to),
                None => o.chosen = Some(to),
            }
        }
        self.redraw(cx);
    }

    fn level(&self, part: Option<Part>, turn: u64, owner: AnyWindowHandle, room: Pixels, _: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let o = self.open.as_ref().filter(|_| self.turn == turn)?;
        let (rows, chosen) = match part {
            None => (o.rows.clone(), o.chosen),
            Some(p) => {
                let s = o.second.as_ref().filter(|s| s.part == p)?;
                (self.rows_of(p), s.chosen)
            }
        };
        let left = o.second.as_ref().and_then(|s| s.popup.as_ref()).is_some_and(|p| p.opens_left());
        let opened = o.second.as_ref().map(|s| s.part);
        // A column for icons and marks only where there is one.
        let marks = rows.iter().any(|r| matches!(r, Row::More { .. } | Row::Do { icon: Some(_), .. } | Row::Do { on: true, .. }));
        let first = part.is_none();
        let body = rows.into_iter().enumerate().map(|(i, r)| {
            let id = (if first { "rand" } else { "rand-doi" }, i);
            let row = match r {
                Row::Line => return div().h(px(LINE)).flex_none().flex().items_center().child(div().w_full().h_px().bg(theme::line())).into_any_element(),
                Row::Do { text, icon, keys, on, can, act } => {
                    let mut m = MenuRow::new(id, text).marks(marks).checked(on).disabled(!can).highlighted(chosen == Some(i)).on_click(popup::listener_in(Some(owner), cx, move |this, _, window, cx| this.run(act, window, cx)));
                    if let Some(icon) = icon {
                        m = m.icon(icon);
                    }
                    if !keys.is_empty() {
                        m = m.shortcut(keys);
                    }
                    m
                }
                Row::More { text, icon, part } => MenuRow::new(id, text).icon(icon).submenu(left && opened == Some(part)).highlighted(chosen == Some(i) || opened == Some(part)).on_click(popup::listener_in(Some(owner), cx, move |this, _, window, cx| this.open_second(i, false, window, cx))),
            };
            if !first {
                return row.into_any_element();
            }
            let spot = Rc::clone(&o.spots[i]);
            let row = row.on_hover(popup::listener_in(Some(owner), cx, move |this, over: &bool, window, cx| this.hovered(i, *over, window, cx)));
            div().flex_none().on_children_prepainted(move |b, _, _| spot.set(b.first().copied())).child(row).into_any_element()
        });
        let panel = div()
            .id(if first { "meniu" } else { "meniu-doi" })
            .min_w(px(if first { WIDE } else { 200. }))
            .max_h(room)
            .py(theme::s_4())
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .shadow(theme::elev_menu())
            .children(body);
        Some(motion::appear(div().child(panel), ("meniu-intra", part.map_or(0, |p| p as usize + 1)), 0., 0.))
    }
}

impl Render for Desk {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().track_focus(&self.focus).on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
    }
}

/// Makes the hidden window and answers the guard until it goes.
pub fn start(place: impl Fn() -> windows::core::Result<Place> + Send + 'static, cx: &mut App) {
    let Some((worker, answers)) = Worker::start(place) else { return cx.quit() };
    let (tx, orders) = flume::unbounded();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            match line {
                Ok(l) => drop(order(&l).map(|o| tx.send(o))),
                Err(_) => break,
            }
        }
        // The guard is gone.
        let _ = tx.send(Order::End);
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: gpui::Point::default(), size: size(px(1.), px(1.)) })),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let made = cx.open_window(options, |window, cx| {
        comun::apply_look(window);
        cx.new(|cx| {
            // Always in this window: the menus draw this too, and closing one would leave it with
            // none by the rule that the last window that drew it is its own.
            let main = window.window_handle();
            cx.spawn(async move |this: WeakEntity<Desk>, cx| {
                while let Ok(o) = orders.recv_async().await {
                    let _ = main.update(cx, |_, window, cx| this.update(cx, |this, cx| this.heard(o, window, cx)));
                }
            })
            .detach();
            cx.spawn(async move |this: WeakEntity<Desk>, cx| {
                while let Ok(a) = answers.recv_async().await {
                    let _ = main.update(cx, |_, window, cx| this.update(cx, |this, cx| this.answered(a, window, cx)));
                }
            })
            .detach();
            // Another window came to the front: a program started, Alt+Tab.
            cx.observe_window_activation(window, |this: &mut Desk, window, cx| {
                if !window.is_window_active() && !quiet() {
                    this.close(window, cx);
                }
            })
            .detach();
            Desk { worker, ours: Ours::here(), turn: 0, asked: None, seen: None, programs: None, open: None, focus: cx.focus_handle() }
        })
    });
    if made.is_err() {
        return cx.quit();
    }
    say("cald");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_are_read_as_they_are_written() {
        assert!(matches!(order("p -1200 40 1"), Some(Order::Press(-1200, 40, true))));
        assert!(matches!(order("r"), Some(Order::Release)));
        assert!(matches!(order("a"), Some(Order::Away)));
        assert!(order("p 3").is_none() && order("").is_none());
    }
}
