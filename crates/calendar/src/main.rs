//! Calendar: the calendar, in Arke's design.
#![windows_subsystem = "windows"]

mod plan;

use std::path::PathBuf;
use std::time::Duration;

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, IconButton};
use arke_ui::keynav;
use arke_ui::motion;
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use comun::day::{DAY, MONTHS, WEEK, civil, days, in_month, weekday};
use comun::{f, t, toast};
use comun::menu;
use gpui::{AnyElement, App, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent, ScrollEvent, SharedString, Window, WindowControlArea, div, prelude::*, px, size};
use smooth_platform::util;

use plan::{Again, BEFORE, Event};

const TITLE: &str = "Calendar";
const ID: &str = "Zile";
/// How far ahead Windows is told about notices; each start tells it again.
const AHEAD: i64 = 400;

struct Calendar {
    menu: Option<menu::Menu<Self>>,
    focus: FocusHandle,
    all: Vec<Event>,
    /// The file could not be read: nothing is written over it.
    broken: bool,
    day: i64,
    /// First day of the month in view.
    month: i64,
    /// The one being written: `id` 0 is new.
    draft: Event,
    words: Entity<TextInput>,
    trouble: Option<SharedString>,
}

fn file() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(ID).join("calendar.json")
}
fn today() -> i64 {
    util::local_now().div_euclid(DAY)
}
const fn first(day: i64) -> i64 {
    let (y, m, _) = civil(day);
    days(y, m, 1)
}
/// The same day of another month, or its last.
fn moved(day: i64, by: i64) -> i64 {
    let (y, m, d) = civil(day);
    let n = y * 12 + m - 1 + by;
    let (y, m) = (n.div_euclid(12), n.rem_euclid(12) + 1);
    days(y, m, d.min(in_month(y, m)))
}
fn month(m: i64) -> &'static str {
    usize::try_from(m - 1).ok().and_then(|i| MONTHS.get(i)).map_or("", |m| t(m))
}
fn big_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Tells Windows about all notices, in place of what it knew.
fn tell(all: &[Event]) -> windows::core::Result<()> {
    let n = toast::notifier(ID)?;
    toast::forget(&n, |_| true)?;
    let now = util::local_now();
    let mut list: Vec<_> = all.iter().flat_map(|e| e.notices(now, AHEAD).into_iter().map(move |t| (t, e))).collect();
    list.sort_by_key(|l| l.0);
    // Windows takes some thousands; the nearest matter.
    for (i, (at, e)) in list.into_iter().take(500).enumerate() {
        let when = match (e.at, e.before) {
            (Some(_), Some(1440)) => f("Mâine, la {}", &[&e.clock()]),
            (None, Some(1440)) => t("Mâine").into(),
            (Some(_), _) => f("Azi, la {}", &[&e.clock()]),
            _ => t("Azi").into(),
        };
        let xml = format!(r#"<toast scenario="reminder"><visual><binding template="ToastGeneric"><text>{}</text><text>{when}</text></binding></visual><actions><action activationType="system" arguments="dismiss" content="{}"/></actions></toast>"#, toast::safe(&e.name), t("Bine"));
        toast::add(&n, &format!("z{i}"), toast::to_utc(at), &xml)?;
    }
    Ok(())
}

impl Calendar {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let words = cx.new(|cx| TextInput::new(t("14:30 Dentist"), cx).key_stop());
        words.update(cx, |w, _| w.set_max_len(120));
        cx.subscribe_in(&words, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.keep(window, cx),
            InputEvent::Cancel => this.leave(window, cx),
            InputEvent::Changed => cx.notify(),
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        // Past midnight, today is another day.
        cx.spawn(async move |this, cx| {
            let mut was = today();
            loop {
                cx.background_executor().timer(Duration::from_secs(30)).await;
                if today() != was {
                    was = today();
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }
        })
        .detach();
        let text = std::fs::read_to_string(file());
        let (all, broken) = match text.as_deref().map(plan::read) {
            Ok(Some(a)) => (a, false),
            Ok(None) => (vec![], true),
            Err(e) => (vec![], e.kind() != std::io::ErrorKind::NotFound),
        };
        let day = today();
        let trouble = broken.then(|| t("Nu pot citi fișierul calendarului, așa că nu scriu peste el.").into());
        let this = Self { focus: cx.focus_handle(), all, broken, day, month: first(day), draft: Event::default(), words, trouble, menu: None };
        this.focus.focus(window, cx);
        this.tell(cx);
        this
    }

    fn tell(&self, cx: &mut Context<Self>) {
        if self.broken {
            return;
        }
        let all = self.all.clone();
        let done = cx.background_executor().spawn(async move { tell(&all).is_ok() });
        cx.spawn(async move |this, cx| {
            let ok = done.await;
            let _ = this.update(cx, |this, cx| {
                if !ok && this.all.iter().any(|e| e.before.is_some()) {
                    this.trouble = Some(t("Windows nu mă lasă să te anunț. Vezi notificările în Settings.").into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.broken {
            return;
        }
        let f = file();
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        self.trouble = comun::disk::replace(&f, plan::write(&self.all).as_bytes()).is_err().then(|| t("Nu am putut salva calendarul.").into());
        self.tell(cx);
        cx.notify();
    }

    fn go(&mut self, day: i64, window: &mut Window, cx: &mut Context<Self>) {
        // Years a person has use for; the counting of Easter holds here too.
        self.day = day.clamp(days(1900, 1, 1), days(2099, 12, 31));
        self.month = first(self.day);
        if self.draft.id != 0 {
            self.leave(window, cx);
        }
        cx.notify();
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = Event::default();
        self.words.update(cx, |w, cx| w.set_text("", cx));
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (at, name) = plan::heard(self.words.read(cx).text());
        if name.is_empty() || self.broken {
            return;
        }
        let mut e = std::mem::take(&mut self.draft);
        (e.at, e.name) = (at, name);
        if e.id == 0 {
            e.id = self.all.iter().map(|e| e.id).max().unwrap_or(0) + 1;
            e.day = self.day;
            self.all.push(e);
        } else if let Some(old) = self.all.iter_mut().find(|o| o.id == e.id) {
            // Its own first day stays, also when it was opened on a later one.
            *old = e;
        }
        self.save(cx);
        self.leave(window, cx);
    }

    fn change(&mut self, e: &Event, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = e.clone();
        let text = e.at.map_or_else(|| e.name.clone(), |a| format!("{} {}", plan::clock(a), e.name));
        self.words.update(cx, |w, cx| w.set_text(text, cx));
        self.words.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn remove(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.all.retain(|e| e.id != id);
        self.save(cx);
        self.leave(window, cx);
    }

    fn new_here(&self, day: i64) -> menu::Item<Self> {
        menu::Item::new(t("Eveniment nou"), move |this: &mut Self, window, cx| {
            this.go(day, window, cx);
            this.words.focus_handle(cx).focus(window, cx);
        })
        .icon(Icon::Plus)
        .can(!self.broken)
    }
    fn today_item() -> menu::Item<Self> {
        menu::Item::new(t("Mergi la ziua de azi"), |this: &mut Self, window, cx| this.go(today(), window, cx)).icon(Icon::Calendar)
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        let own = self.focus.is_focused(window);
        match key {
            "tab" if m.shift => keynav::prev(window, cx),
            "tab" => keynav::next(window, cx),
            "left" if own => self.go(self.day - 1, window, cx),
            "right" if own => self.go(self.day + 1, window, cx),
            "up" if own => self.go(self.day - 7, window, cx),
            "down" if own => self.go(self.day + 7, window, cx),
            "pageup" => self.go(moved(self.day, -1), window, cx),
            "pagedown" => self.go(moved(self.day, 1), window, cx),
            "home" if own => self.go(today(), window, cx),
            "escape" if own => self.leave(window, cx),
            // After one of the choices was clicked the field no longer has the keys.
            "enter" if own && !self.words.read(cx).text().trim().is_empty() => self.keep(window, cx),
            "enter" | "n" if own => {
                self.words.focus_handle(cx).focus(window, cx);
                cx.notify();
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn cell(&self, day: i64, room: usize, cx: &mut Context<Self>) -> AnyElement {
        let (_, m, d) = civil(day);
        let (here, now, picked) = (civil(self.month).1 == m, day == today(), day == self.day);
        let free = plan::holiday(day);
        let list = plan::of(&self.all, day);
        let rest = free.is_some() || weekday(day) == 6;
        let room = room.saturating_sub(usize::from(free.is_some()));
        let fits = if list.len() > room { room.saturating_sub(1) } else { room };
        let line = || div().w_full().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(theme::fs_12());
        div()
            .id(("day", usize::try_from(day + 100_000).unwrap_or(0)))
            .a11y_toggle(format!("{d} {}{}", month(m), free.map(|f| format!(", {f}")).unwrap_or_default()), picked)
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .p(theme::s_4())
            .flex()
            .flex_col()
            .gap(px(1.))
            .rounded(theme::r_8())
            .cursor_pointer()
            .when(!here, |d| d.opacity(0.4))
            .map(|d| if picked { d.bg(theme::signal_wash()) } else { d.hover(|s| s.bg(theme::wash())) })
            .child(
                div()
                    .size(px(26.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::R_FULL)
                    .when(rest, |d| d.text_color(theme::danger()))
                    .when(now, |d| d.bg(theme::signal()).text_color(theme::on_signal()).font_weight(theme::FW_STRONG))
                    .child(d.to_string()),
            )
            .children(free.map(|f| line().px(theme::s_4()).text_color(theme::danger()).child(f)))
            .children(list.iter().take(fits).map(|e| line().px(theme::s_4()).rounded(px(4.)).bg(theme::wash()).child(e.at.map_or_else(|| e.name.clone(), |a| format!("{} {}", plan::clock(a), e.name)))))
            .when(list.len() > fits, |d| d.child(line().px(theme::s_4()).text_color(theme::text_muted()).child(f("încă {}", &[&(list.len() - fits)]))))
            .on_mouse_down(
                menu::BUTTON,
                menu::opens(cx, |t| &mut t.menu, move |this, window, cx| {
                    this.go(day, window, cx);
                    vec![this.new_here(day), Self::today_item()]
                }),
            )
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                this.go(day, window, cx);
                if e.click_count() == 2 {
                    this.words.focus_handle(cx).focus(window, cx);
                }
            }))
            .into_any_element()
    }

    fn chips(&self, id: &'static str, names: impl Iterator<Item = (&'static str, bool)>, cx: &mut Context<Self>, set: fn(&mut Event, usize)) -> AnyElement {
        div()
            .flex()
            .flex_wrap()
            .gap(theme::s_4())
            .children(names.enumerate().map(|(i, (name, on))| {
                div()
                    .id((id, i))
                    .a11y_toggle(name, on)
                    .px(theme::s_8())
                    .py(px(3.))
                    .rounded(theme::R_FULL)
                    .text_size(theme::fs_12())
                    .cursor_pointer()
                    .map(|d| if on { d.bg(theme::signal()).text_color(theme::on_signal()) } else { d.bg(theme::wash()).hover(|s| s.bg(theme::wash_strong())) })
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        set(&mut this.draft, i);
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    fn side(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (_, m, d) = civil(self.day);
        let name = usize::try_from(weekday(self.day)).ok().and_then(|i| WEEK.get(i)).map_or("", |w| t(w));
        let list: Vec<_> = plan::of(&self.all, self.day).into_iter().cloned().collect();
        let away = self.day - today();
        let far = match away {
            0 => t("Azi").to_owned(),
            1 => t("Mâine").into(),
            -1 => t("Ieri").into(),
            n => {
                let k = n.abs();
                match (n > 0, k % 100 == 0 || k % 100 >= 20) {
                    (true, false) => f("Peste {} zile", &[&k]),
                    (true, true) => f("Peste {} de zile", &[&k]),
                    (false, false) => f("Acum {} zile", &[&k]),
                    (false, true) => f("Acum {} de zile", &[&k]),
                }
            }
        };
        let rows: Vec<_> = list
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let (id, own, asked) = (e.id, e.clone(), e.clone());
                let mut more = vec![e.clock()];
                if e.again != Again::Never {
                    more.extend(Again::ALL.iter().find(|a| a.0 == e.again).map(|a| t(a.1).to_lowercase()));
                }
                if e.before.is_some() {
                    more.push(t("te anunț").into());
                }
                div()
                    .id(("event", i))
                    .a11y_button(e.name.clone())
                    .w_full()
                    .pl(theme::s_12())
                    .pr(theme::s_4())
                    .py(theme::s_8())
                    .flex()
                    .items_center()
                    .rounded(theme::r_8())
                    .cursor_pointer()
                    .map(|d| if self.draft.id == id { d.bg(theme::signal_wash()) } else { d.hover(|s| s.bg(theme::wash())) })
                    .child(div().flex_1().min_w_0().child(div().child(e.name.clone())).child(div().text_size(theme::fs_12()).text_color(theme::text_muted()).child(more.join(" · "))))
                    .child(IconButton::new(("remove", i), Icon::Trash, t("Șterge")).quiet().tooltip(|_, cx| cx.new(|_| comun::Hint(t("Șterge").into())).into()).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.remove(id, window, cx);
                    })))
                    .on_mouse_down(
                        menu::BUTTON,
                        menu::opens(cx, |t| &mut t.menu, move |_, _, _| {
                            let (one, words) = (asked.clone(), asked.name.clone());
                            vec![
                                menu::Item::new(t("Schimbă"), move |this: &mut Self, window, cx| this.change(&one, window, cx)).icon(Icon::Rename),
                                menu::Item::new(t("Copiază textul"), move |_: &mut Self, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(words.clone()))).icon(Icon::Copy),
                                menu::Item::line(),
                                menu::Item::new(t("Șterge"), move |this: &mut Self, window, cx| this.remove(id, window, cx)).icon(Icon::Trash).danger(),
                            ]
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.change(&own, window, cx)))
            })
            .collect();
        let writes = self.draft.id != 0 || !self.words.read(cx).text().trim().is_empty();
        let head = |text: &'static str| div().text_size(theme::fs_12()).text_color(theme::text_muted()).child(text);
        div()
            .w(px(290.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme::line())
            .child(
                div().p(theme::s_16()).child(theme::type_page_section(div()).child(format!("{}, {d} {}", big_first(name), month(m)))).child(
                    div().text_color(theme::text_muted()).child(plan::holiday(self.day).map_or_else(|| far.clone(), |h| format!("{far} · {h}"))),
                ),
            )
            .child(div().id("events").flex_1().min_h_0().overflow_y_scroll().px(theme::s_8()).children(rows).when(list.is_empty(), |d| d.child(div().px(theme::s_8()).text_color(theme::text_disabled()).child(t("Nimic în ziua asta")))))
            .children(self.trouble.clone().map(|t| div().px(theme::s_16()).text_size(theme::fs_12()).text_color(theme::danger()).child(t)))
            .child(
                div()
                    .p(theme::s_16())
                    .flex()
                    .flex_col()
                    .gap(theme::s_8())
                    .child(components::field(&self.words, window, cx))
                    .when(writes, |d| {
                        d.child(head(t("Te anunț înainte")))
                            .child(self.chips("before", BEFORE.iter().map(|b| (t(b.1), self.draft.before == b.0)), cx, |e, i| e.before = BEFORE[i].0))
                            .child(head(t("Se repetă")))
                            .child(self.chips("again", Again::ALL.iter().map(|a| (t(a.1), self.draft.again == a.0)), cx, |e, i| e.again = Again::ALL[i].0))
                            .child(
                                div()
                                    .flex()
                                    .gap(theme::s_8())
                                    .pt(theme::s_4())
                                    .child(Button::new("keep", if self.draft.id == 0 { t("Adaugă") } else { t("Salvează") }).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.keep(window, cx))))
                                    .child(Button::new("leave", t("Renunță")).on_click(cx.listener(|this, _, window, cx| this.leave(window, cx)))),
                            )
                    }),
            )
    }
}

impl Render for Calendar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let (y, m, _) = civil(self.month);
        let start = self.month - weekday(self.month);
        let weeks = (weekday(self.month) + in_month(y, m) + 6) / 7;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss, reason = "a few lines")]
        let room = ((((f32::from(window.viewport_size().height) - 150.) / weeks as f32) - 36.) / 18.).max(1.) as usize;
        let grid: Vec<_> = (0..weeks).map(|w| div().flex_1().min_h_0().w_full().flex().gap(px(2.)).children((0..7).map(|d| self.cell(start + w * 7 + d, room, cx)).collect::<Vec<_>>())).collect();
        let turn = |id: &'static str, icon: Icon, label: &'static str, by: i64, cx: &mut Context<Self>| {
            IconButton::new(id, icon, label).tooltip(move |_, cx| cx.new(|_| comun::Hint(label.into())).into()).on_click(cx.listener(move |this, _, window, cx| this.go(moved(this.day, by), window, cx)))
        };
        let head = div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .pl(theme::s_16())
            .pr(theme::s_8())
            .child(div().id("drag").h_full().flex_1().flex().items_center().caption_area(WindowControlArea::Drag).child(div().font_weight(theme::FW_STRONG).child(TITLE)))
            .child(comun::caption_buttons(window));
        let title = div()
            .flex_none()
            .pl(theme::s_8())
            .pb(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_4())
            .child(theme::type_page_section(div()).flex_1().child(format!("{} {y}", big_first(month(m)))))
            .child(Button::new("today", t("Azi")).on_click(cx.listener(|this, _, window, cx| this.go(today(), window, cx))))
            .child(turn("before", Icon::ArrowLeft, t("Luna trecută"), -1, cx))
            .child(turn("after", Icon::ArrowRight, t("Luna viitoare"), 1, cx));
        let names = div().flex_none().flex().pb(theme::s_4()).children(WEEK.iter().map(|w| div().flex_1().min_w_0().px(theme::s_8()).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(theme::fs_12()).text_color(theme::text_muted()).child(t(w))));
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
            .on_mouse_down(menu::BUTTON, menu::opens(cx, |t| &mut t.menu, |this, _, _| vec![this.new_here(this.day), Self::today_item()]))
            .child(head)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .overflow_hidden()
                    .mx(theme::paper_gap())
                    .mb(theme::paper_gap())
                    .bg(theme::paper())
                    .rounded(theme::r_paper())
                    .shadow(theme::elev_2())
                    .child(
                        div()
                            .id("month")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .p(theme::s_12())
                            .flex()
                            .flex_col()
                            .on_scroll(cx.listener(|this, e: &ScrollEvent, window, cx| {
                                let y = f32::from(e.delta.pixel_delta(px(20.)).y);
                                if y != 0. {
                                    this.go(moved(this.day, if y > 0. { -1 } else { 1 }), window, cx);
                                }
                            }))
                            .child(title)
                            .child(names)
                            .child(div().flex_1().min_h_0().flex().flex_col().gap(px(2.)).children(grid)),
                    )
                    .child(self.side(window, cx)),
            )
            .children(menu::draw(self.menu.as_ref(), |t| &mut t.menu, window, cx))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Zile - Calendar", "Zile"], folder: "Zile", file: "zile.exe", about: "Calendar cu sărbători și anunțuri", opens: None };
    if me.started_for_setup() || comun::show_running(TITLE) {
        return;
    }
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(1080.), px(720.)), size(px(760.), px(520.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Calendar::new(window, cx))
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
    fn a_month_further_stays_in_the_month() {
        assert_eq!(moved(days(2027, 1, 31), 1), days(2027, 2, 28));
        assert_eq!(moved(days(2026, 12, 30), 1), days(2027, 1, 30));
        assert_eq!(moved(days(2027, 1, 15), -1), days(2026, 12, 15));
        assert_eq!(big_first("șase"), "Șase");
    }
}
