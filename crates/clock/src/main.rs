//! Clock: alarms, a timer and a stopwatch, in Arke's design.
#![windows_subsystem = "windows"]

mod ring;
mod when;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, IconButton, Segmented, Switch};
use arke_ui::keynav;
use arke_ui::motion;
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use comun::{f, t};
use comun::menu;
use gpui::{AnyElement, App, Context, Entity, FocusHandle, KeyDownEvent, PathBuilder, ScrollEvent, SharedString, Window, WindowControlArea, canvas, div, point, prelude::*, px, size};
use smooth_platform::util;

use when::{Alarm, DAYS, Kept};

const TITLE: &str = "Clock";
const ID: &str = "CeasulMeu";
const RING: f32 = 272.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Alarms,
    Timer,
    Watch,
}
impl Page {
    const ALL: [(Self, &str); 3] = [(Self::Alarms, "Alarme"), (Self::Timer, "Numărătoare"), (Self::Watch, "Cronometru")];
}

struct Clock {
    menu: Option<menu::Menu<Self>>,
    focus: FocusHandle,
    page: Page,
    kept: Kept,
    /// The alarm being changed, and whether it is a new one.
    editing: Option<(Alarm, bool)>,
    label: Entity<TextInput>,
    /// The stopwatch: what it showed when it was last stopped, and since when it runs.
    watched: Duration,
    since: Option<Instant>,
    laps: Vec<Duration>,
    /// Windows refused to ring.
    refused: bool,
}

fn file() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(ID).join("ceas.json")
}

fn big(text: impl Into<SharedString>, size: f32) -> gpui::Div {
    div().text_size(px(size)).line_height(px(size * 1.2)).font_weight(gpui::FontWeight::LIGHT).child(text.into())
}

/// A circle, as much of it as is left.
fn ring(part: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, (), window, _| {
            let (c, r) = (b.center(), f32::from(b.size.width) / 2. - 5.);
            let mut arc = |part: f32, color: gpui::Rgba| {
                let n = (part * 120.).ceil().max(1.) as usize;
                let mut p = PathBuilder::stroke(px(8.));
                for i in 0..=n {
                    let a = std::f32::consts::TAU * part * (i as f32 / n as f32) - std::f32::consts::FRAC_PI_2;
                    let q = point(c.x + px(r * a.cos()), c.y + px(r * a.sin()));
                    if i == 0 { p.move_to(q) } else { p.line_to(q) }
                }
                if let Ok(p) = p.build() {
                    window.paint_path(p, color);
                }
            };
            arc(1., theme::wash_strong());
            if part > 0.001 {
                arc(part.min(1.), theme::signal());
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

impl Clock {
    fn new(page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let label = cx.new(|cx| TextInput::new(t("Nume (dacă vrei)"), cx).key_stop());
        label.update(cx, |l, _| l.set_max_len(60));
        cx.subscribe_in(&label, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.keep_edited(window, cx),
            InputEvent::Cancel => this.leave(window, cx),
            InputEvent::Changed => {}
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        // One tick a second while something counts; the stopwatch asks for its own.
        cx.spawn_in(window, async move |this, cx| {
            let mut quick = false;
            loop {
                cx.background_executor().timer(Duration::from_millis(if quick { 31 } else { 250 })).await;
                let Ok(q) = this.update_in(cx, |this, window, cx| {
                    let runs = this.since.is_some() && this.page == Page::Watch;
                    // Put aside, the window is one pixel or none.
                    if window.viewport_size().height < px(50.) {
                        return false;
                    }
                    if runs || this.kept.ends > 0 || this.page == Page::Alarms && util::now() % 5 == 0 {
                        this.over(cx);
                        cx.notify();
                    }
                    runs
                }) else {
                    return;
                };
                quick = q;
            }
        })
        .detach();
        let mut kept = std::fs::read_to_string(file()).map(|t| Kept::read(&t)).unwrap_or_default();
        if kept.length == 0 {
            kept.length = 300;
        }
        let this = Self { focus: cx.focus_handle(), page, kept, editing: None, label, watched: Duration::ZERO, since: None, laps: vec![], refused: false, menu: None };
        this.focus.focus(window, cx);
        // Half a year ahead, counted again from today.
        this.tell(cx);
        this
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let f = file();
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = comun::disk::replace(&f, self.kept.write().as_bytes());
        cx.notify();
    }

    /// Tells Windows when to ring, away from the window's thread.
    fn tell(&self, cx: &mut Context<Self>) {
        let alarms = self.kept.alarms.clone();
        self.ask(move || ring::alarms(ID, &alarms), cx);
    }
    fn tell_timer(&self, cx: &mut Context<Self>) {
        let ends = (self.kept.ends > 0).then(|| (self.kept.ends, f("Au trecut {}", &[&when::far(self.kept.length)])));
        self.ask(move || ring::timer(ID, ends), cx);
    }
    fn ask(&self, what: impl FnOnce() -> windows::core::Result<()> + Send + 'static, cx: &mut Context<Self>) {
        let done = cx.background_executor().spawn(async move { what().is_ok() });
        cx.spawn(async move |this, cx| {
            let ok = done.await;
            let _ = this.update(cx, |this, cx| {
                if this.refused == ok {
                    this.refused = !ok;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The timer that ran out goes back to its start.
    fn over(&mut self, cx: &mut Context<Self>) {
        if self.kept.ends > 0 && util::now() >= self.kept.ends {
            (self.kept.ends, self.kept.left) = (0, 0);
            self.save(cx);
        }
    }

    fn edit(&mut self, a: Option<Alarm>, window: &mut Window, cx: &mut Context<Self>) {
        let new = a.is_none();
        let a = a.unwrap_or_else(|| {
            let id = self.kept.alarms.iter().map(|a| a.id).max().unwrap_or(0) + 1;
            Alarm { id, hour: 7, minute: 0, label: String::new(), days: 0, on: true, once: 0 }
        });
        self.label.update(cx, |l, cx| l.set_text(a.label.clone(), cx));
        self.editing = Some((a, new));
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn keep_edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((mut a, new)) = self.editing.take() {
            self.label.read(cx).text().trim().clone_into(&mut a.label);
            a.arm(util::local_now());
            if new {
                self.kept.alarms.push(a);
            } else if let Some(old) = self.kept.alarms.iter_mut().find(|o| o.id == a.id) {
                *old = a;
            }
            self.kept.alarms.sort_by_key(|a| (a.hour, a.minute, a.id));
            self.save(cx);
            self.tell(cx);
        }
        self.leave(window, cx);
    }

    fn remove(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.kept.alarms.retain(|a| a.id != id);
        self.save(cx);
        self.tell(cx);
        self.leave(window, cx);
    }

    fn turn(&mut self, id: u32, on: bool, cx: &mut Context<Self>) {
        if let Some(a) = self.kept.alarms.iter_mut().find(|a| a.id == id) {
            if on { a.arm(util::local_now()) } else { a.on = false }
            self.save(cx);
            self.tell(cx);
        }
    }

    fn timer_go(&mut self, cx: &mut Context<Self>) {
        let k = &mut self.kept;
        if k.ends > 0 {
            k.left = (k.ends - util::now()).max(0);
            k.ends = 0;
        } else {
            k.ends = util::now() + if k.left > 0 { k.left } else { k.length };
            k.left = 0;
        }
        self.save(cx);
        self.tell_timer(cx);
    }
    fn timer_set(&mut self, seconds: i64, cx: &mut Context<Self>) {
        (self.kept.length, self.kept.ends, self.kept.left) = (seconds.clamp(60, 24 * 3600), 0, 0);
        self.save(cx);
        self.tell_timer(cx);
    }

    fn watch_time(&self) -> Duration {
        self.watched + self.since.map_or(Duration::ZERO, |s| s.elapsed())
    }
    fn watch_go(&mut self, cx: &mut Context<Self>) {
        match self.since {
            Some(_) => (self.watched, self.since) = (self.watch_time(), None),
            None => self.since = Some(Instant::now()),
        }
        cx.notify();
    }

    fn new_alarm() -> menu::Item<Self> {
        menu::Item::new(t("Alarmă nouă"), |this: &mut Self, window, cx| this.edit(None, window, cx)).icon(Icon::Plus).keys("Ctrl+N")
    }

    /// The menu of the page that is open.
    fn items(&self) -> Vec<menu::Item<Self>> {
        use menu::Item;
        match self.page {
            Page::Alarms if self.editing.is_some() => vec![],
            Page::Alarms => vec![Self::new_alarm()],
            Page::Timer => {
                let (runs, length) = (self.kept.ends > 0, self.kept.length);
                let still = !runs && self.kept.left == 0;
                vec![
                    Item::new(if runs { t("Pauză") } else if still { t("Pornește") } else { t("Continuă") }, |this: &mut Self, _, cx| this.timer_go(cx)).icon(if runs { Icon::Pause } else { Icon::PlayBadge }).keys(t("Spațiu")),
                    Item::new(t("De la capăt"), move |this: &mut Self, _, cx| this.timer_set(length, cx)).icon(Icon::Undo).can(!still),
                ]
            }
            Page::Watch => {
                let (runs, some) = (self.since.is_some(), !self.watch_time().is_zero());
                vec![
                    Item::new(if runs { t("Oprește") } else if some { t("Continuă") } else { t("Pornește") }, |this: &mut Self, _, cx| this.watch_go(cx)).icon(if runs { Icon::Pause } else { Icon::PlayBadge }).keys(t("Spațiu")),
                    Item::new(t("Tură"), |this: &mut Self, _, cx| {
                        this.laps.push(this.watch_time());
                        cx.notify();
                    })
                    .icon(Icon::Plus)
                    .can(runs),
                    Item::new(t("La zero"), |this: &mut Self, _, cx| {
                        this.watched = Duration::ZERO;
                        this.laps.clear();
                        cx.notify();
                    })
                    .icon(Icon::Undo)
                    .can(some && !runs),
                ]
            }
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        match key {
            "tab" if m.shift => keynav::prev(window, cx),
            "tab" => keynav::next(window, cx),
            "escape" if self.editing.is_some() => self.leave(window, cx),
            // Only when no button has the keys: it would be pressed too.
            "space" if self.focus.is_focused(window) && self.editing.is_none() => match self.page {
                Page::Timer => self.timer_go(cx),
                Page::Watch => self.watch_go(cx),
                Page::Alarms => {}
            },
            "enter" if self.focus.is_focused(window) && self.editing.is_some() => self.keep_edited(window, cx),
            "n" if m.control && self.page == Page::Alarms => self.edit(None, window, cx),
            _ => {}
        }
    }

    fn icon(id: impl Into<gpui::ElementId>, icon: Icon, label: &'static str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> IconButton {
        IconButton::new(id, icon, label).on_click(cx.listener(move |this, _, _, cx| act(this, cx)))
    }

    /// Hours or minutes: arrows, or the wheel over the number.
    fn wheel(&self, id: &'static str, value: u32, of: u32, cx: &mut Context<Self>, set: fn(&mut Alarm, u32)) -> AnyElement {
        let step = move |this: &mut Self, by: i32, cx: &mut Context<Self>| {
            if let Some((a, _)) = &mut this.editing {
                set(a, (value as i32 + by).rem_euclid(of as i32) as u32);
                cx.notify();
            }
        };
        let small = |id: &'static str, up: bool, cx: &mut Context<Self>| {
            Self::icon(id, Icon::ArrowUp, if up { t("Mai mult") } else { t("Mai puțin") }, cx, move |this, cx| step(this, if up { 1 } else { -1 }, cx)).turn(if up { 0. } else { std::f32::consts::PI })
        };
        let (up, down) = if id == "hour" { ("hour-up", "hour-down") } else { ("minute-up", "minute-down") };
        div()
            .id(id)
            .flex()
            .flex_col()
            .items_center()
            .on_scroll(cx.listener(move |this, e: &ScrollEvent, _, cx| {
                let y = f32::from(e.delta.pixel_delta(px(20.)).y);
                step(this, if y > 0. { 1 } else { -1 }, cx);
            }))
            .child(small(up, true, cx))
            .child(big(format!("{value:02}"), 72.).w(px(104.)).text_center())
            .child(small(down, false, cx))
            .into_any_element()
    }

    fn editor(&self, a: &Alarm, new: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let id = a.id;
        let days = DAYS.iter().enumerate().map(|(i, (_, name))| {
            let on = a.days & (1 << i) != 0;
            div()
                .id(*name)
                .a11y_toggle(when::day(i), on)
                .size(px(40.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::R_FULL)
                .cursor_pointer()
                .map(|d| if on { d.bg(theme::signal()).text_color(theme::on_signal()) } else { d.bg(theme::wash()).hover(|s| s.bg(theme::wash_strong())) })
                .child(when::day_short(i))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some((a, _)) = &mut this.editing {
                        a.days ^= 1 << i;
                        cx.notify();
                    }
                }))
        }).collect::<Vec<_>>();
        let mut then = a.clone();
        let now = util::local_now();
        then.arm(now);
        let next = then.rings(now, 1).first().map(|at| f("Sună peste {}", &[&when::far(at - now)]));
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::s_24())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(self.wheel("hour", a.hour, 24, cx, |a, v| a.hour = v))
                    .child(big(":", 64.))
                    .child(self.wheel("minute", a.minute, 60, cx, |a, v| a.minute = v)),
            )
            .child(div().text_color(theme::text_muted()).children(next))
            .child(div().flex().gap(theme::s_8()).children(days))
            .child(div().w(px(328.)).child(components::field(&self.label, window, cx)))
            .child(
                div()
                    .flex()
                    .gap(theme::s_8())
                    .when(!new, |d| d.child(Button::new("remove", t("Șterge")).variant(ButtonVariant::QuietDanger).on_click(cx.listener(move |this, _, window, cx| this.remove(id, window, cx)))))
                    .child(Button::new("leave", t("Renunț")).on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))))
                    .child(Button::new("keep", t("Salvează")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.keep_edited(window, cx)))),
            )
            .into_any_element()
    }

    fn alarms(&self, cx: &mut Context<Self>) -> AnyElement {
        let now = util::local_now();
        let add = Button::new("add", t("Alarmă nouă")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx)));
        if self.kept.alarms.is_empty() {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(theme::s_4())
                .child(theme::type_page_section(div()).child(t("Nicio alarmă")))
                .child(div().text_color(theme::text_muted()).child(t("Sună și cu programul închis, cât timp PC-ul e pornit.")))
                .child(div().pt(theme::s_12()).child(add))
                .into_any_element();
        }
        let next = self.kept.alarms.iter().filter_map(|a| a.rings(now, 1).first().copied()).min();
        let rows = self.kept.alarms.iter().map(|a| {
            let (id, on, again, asked) = (a.id, a.is_on(now), a.clone(), a.clone());
            let about = if a.label.is_empty() { a.days_said(now) } else { format!("{} · {}", a.label, a.days_said(now)) };
            let me = cx.entity();
            div()
                .id(("alarm", id))
                .on_mouse_down(
                    menu::BUTTON,
                    menu::opens(cx, |t| &mut t.menu, move |_, _, _| {
                        let one = asked.clone();
                        vec![
                            menu::Item::new(if on { t("Oprește alarma") } else { t("Pornește alarma") }, move |this: &mut Self, _, cx| this.turn(id, !on, cx)).icon(Icon::Power),
                            menu::Item::new(t("Schimbă"), move |this: &mut Self, window, cx| this.edit(Some(one.clone()), window, cx)).icon(Icon::Rename),
                            menu::Item::line(),
                            menu::Item::new(t("Șterge"), move |this: &mut Self, window, cx| this.remove(id, window, cx)).icon(Icon::Trash).danger(),
                            menu::Item::line(),
                            Self::new_alarm(),
                        ]
                    }),
                )
                .w_full()
                .px(theme::s_16())
                .py(theme::s_12())
                .flex()
                .items_center()
                .gap(theme::s_12())
                .rounded(theme::r_12())
                .bg(theme::card())
                .shadow(theme::elev_1())
                .cursor_pointer()
                .hover(|s| s.bg(theme::wash()))
                .a11y_button(f("Schimbă alarma de la {}", &[&a.clock()]))
                .on_click(cx.listener(move |this, _, window, cx| this.edit(Some(again.clone()), window, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!on, |d| d.text_color(theme::text_subtle()))
                        .child(big(a.clock(), 36.))
                        .child(div().text_size(theme::fs_12()).text_color(theme::text_muted()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(about)),
                )
                .child(Switch::new(("on", id), on).label(f("Alarma de la {}", &[&a.clock()])).claim(true).on_toggle(move |on, _, cx| me.update(cx, |this, cx| this.turn(id, on, cx))))
        });
        div()
            .id("alarms")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(theme::s_16())
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .child(
                div()
                    .flex()
                    .items_center()
                    .pb(theme::s_4())
                    .child(div().flex_1().text_color(theme::text_muted()).child(next.map_or_else(|| t("Toate sunt oprite").to_owned(), |at| f("Următoarea sună peste {}", &[&when::far(at - now)]))))
                    .child(add),
            )
            .children(rows)
            .into_any_element()
    }

    fn timer(&self, cx: &mut Context<Self>) -> AnyElement {
        let k = &self.kept;
        let runs = k.ends > 0;
        let left = if runs { (k.ends - util::now()).max(0) } else if k.left > 0 { k.left } else { k.length };
        let still = !runs && k.left == 0;
        #[expect(clippy::cast_precision_loss, reason = "a part of a circle")]
        let part = left as f32 / k.length.max(1) as f32;
        let length = k.length;
        let around = |id: &'static str, by: i64, cx: &mut Context<Self>| {
            Button::new(id, if by > 0 { t("+1 min") } else { t("−1 min") }).variant(ButtonVariant::Subtle).disabled(!still).on_click(cx.listener(move |this, _, _, cx| this.timer_set(length + by, cx)))
        };
        let quick = [1i64, 3, 5, 10, 15, 30, 60].map(|m| {
            components::segment(div().id(("quick", m as usize)).a11y_toggle(if m == 1 { t("1 minute").to_owned() } else { f("{} minute", &[&m]) }, length == m * 60), length == m * 60, theme::text_muted())
                .h(theme::h_ctl())
                .px(theme::s_12())
                .flex()
                .items_center()
                .cursor_pointer()
                .child(if m == 60 { t("1 h").to_owned() } else { m.to_string() })
                .on_click(cx.listener(move |this, _, _, cx| this.timer_set(m * 60, cx)))
        });
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::s_24())
            .child(
                div()
                    .relative()
                    .size(px(RING))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(ring(part))
                    .child(big(when::counted(left), 56.))
                    .child(div().h(theme::h_ctl()).flex().items_center().map(|d| {
                        if still { d.child(around("less", -60, cx)).child(around("more", 60, cx)) } else { d.text_color(theme::text_muted()).child(if runs { t("Sună și cu programul închis") } else { t("Pe pauză") }) }
                    })),
            )
            .child(Segmented::new().into_div().children(quick))
            .child(
                div()
                    .flex()
                    .gap(theme::s_8())
                    .child(Button::new("zero", t("De la capăt")).disabled(still).on_click(cx.listener(move |this, _, _, cx| this.timer_set(length, cx))))
                    .child(Button::new("go", if runs { t("Pauză") } else if still { t("Pornește") } else { t("Continuă") }).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, _, cx| this.timer_go(cx)))),
            )
            .into_any_element()
    }

    fn watch(&self, cx: &mut Context<Self>) -> AnyElement {
        let (time, runs) = (self.watch_time(), self.since.is_some());
        let ms = |d: Duration| i64::try_from(d.as_millis()).unwrap_or(0);
        let laps = self.laps.iter().enumerate().rev().map(|(i, t)| {
            let before = if i > 0 { self.laps[i - 1] } else { Duration::ZERO };
            div()
                .w_full()
                .flex()
                .py(theme::s_8())
                .border_b_1()
                .border_color(theme::line())
                .child(div().w(px(72.)).text_color(theme::text_muted()).child(f("Tura {}", &[&(i + 1)])))
                .child(div().flex_1().child(when::exact(ms(t.saturating_sub(before)))))
                .child(div().text_color(theme::text_muted()).child(when::exact(ms(*t))))
        });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::s_24())
            .pt(px(if self.laps.is_empty() { 150. } else { 32. }))
            // A place as wide as the digits need, so they do not shake while they run.
            .child(big(when::exact(ms(time)), 64.).font_family("Segoe UI").w(px(300.)).text_center())
            .child(
                div()
                    .flex()
                    .gap(theme::s_8())
                    .child(if runs {
                        Button::new("lap", t("Tură")).on_click(cx.listener(|this, _, _, cx| {
                            this.laps.push(this.watch_time());
                            cx.notify();
                        }))
                    } else {
                        Button::new("zero", t("La zero")).disabled(time.is_zero()).on_click(cx.listener(|this, _, _, cx| {
                            this.watched = Duration::ZERO;
                            this.laps.clear();
                            cx.notify();
                        }))
                    })
                    .child(Button::new("go", if runs { t("Oprește") } else if time.is_zero() { t("Pornește") } else { t("Continuă") }).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, _, cx| this.watch_go(cx)))),
            )
            .child(div().id("laps").flex_1().min_h_0().w(px(328.)).overflow_y_scroll().children(laps))
            .into_any_element()
    }
}

impl Render for Clock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let mut tabs = Segmented::new().into_div();
        for (p, name) in Page::ALL {
            let on = self.page == p;
            tabs = tabs.child(
                components::segment(div().id(name).a11y_toggle(t(name), on), on, theme::text_muted()).h(theme::h_ctl()).px(theme::s_16()).flex().items_center().cursor_pointer().child(t(name)).on_click(cx.listener(move |this, _, window, cx| {
                    this.page = p;
                    this.leave(window, cx);
                })),
            );
        }
        let body = match (self.page, self.editing.clone()) {
            (Page::Alarms, Some((a, new))) => self.editor(&a, new, window, cx),
            (Page::Alarms, None) => self.alarms(cx),
            (Page::Timer, _) => self.timer(cx),
            (Page::Watch, _) => self.watch(cx),
        };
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
                menu::key(this, |t| &mut t.menu, &e.keystroke.key, window, cx);
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            .on_mouse_down(menu::BUTTON, menu::opens(cx, |t| &mut t.menu, |this, _, _| this.items()))
            .child(
                div()
                    .h(theme::h_bar())
                    .flex_none()
                    .flex()
                    .items_center()
                    .pl(theme::s_16())
                    .pr(theme::s_8())
                    .child(div().id("drag").h_full().flex_1().flex().items_center().caption_area(WindowControlArea::Drag).child(div().font_weight(theme::FW_STRONG).child(TITLE)))
                    .child(comun::caption_buttons(window)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .mx(theme::paper_gap())
                    .mb(theme::paper_gap())
                    .bg(theme::paper())
                    .rounded(theme::r_paper())
                    .shadow(theme::elev_2())
                    .child(div().pt(theme::s_16()).flex().justify_center().child(tabs))
                    .when(self.refused, |d| d.child(div().px(theme::s_16()).pt(theme::s_12()).text_center().text_color(theme::danger()).child(t("Windows nu mă lasă să sun. Verifică dacă notificările sunt pornite."))))
                    .child(body),
            )
            .children(menu::draw(self.menu.as_ref(), |t| &mut t.menu, window, cx))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Cucu - Ceas", "Cucu", "Ceasul meu"], folder: "CeasulMeu", file: "ceas.exe", about: "Alarme, numărătoare și cronometru", opens: None };
    if me.started_for_setup() || comun::show_running(TITLE) {
        return;
    }
    let page = match std::env::args().nth(1).as_deref() {
        Some("--numaratoare") => Page::Timer,
        Some("--cronometru") => Page::Watch,
        _ => Page::Alarms,
    };
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        components::dialog::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(480.), px(640.)), size(px(440.), px(560.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Clock::new(page, window, cx))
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
