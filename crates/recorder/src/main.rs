//! Reportofonul: records the microphone and plays it back, in Arke's design.
#![windows_subsystem = "windows"]

mod sound;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, IconButton};
use arke_ui::keynav;
use arke_ui::motion;
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use comun::menu;
use gpui::{AnyElement, App, Bounds, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent, MouseButton, MouseDownEvent, SharedString, Window, WindowControlArea, canvas, div, prelude::*, px, size};
use smooth_platform::util;

use comun::disk::free;
use sound::{Busy, Do, Now, Sound};

const TITLE: &str = "Recorder";
const ID: &str = "Reportofon";
const KINDS: [&str; 5] = ["m4a", "mp3", "wav", "wma", "flac"];
const MONTHS: [&str; 12] = ["ian.", "feb.", "mar.", "apr.", "mai", "iun.", "iul.", "aug.", "sept.", "oct.", "nov.", "dec."];

#[derive(Clone, PartialEq)]
struct Take {
    path: PathBuf,
    name: String,
    /// Local time.
    at: i64,
    length: Option<f64>,
}

struct Recorder {
    menu: Option<menu::Menu<Self>>,
    focus: FocusHandle,
    sound: Sound,
    now: Now,
    takes: Vec<Take>,
    naming: Option<PathBuf>,
    name: Entity<TextInput>,
    note: Option<SharedString>,
    note_at: usize,
}

/// Where Windows' own recorder kept them, if it was ever used: the old ones are then here too.
fn dir() -> PathBuf {
    if let Some(d) = std::env::var_os("REPORTOFON_FOLDER") {
        return PathBuf::from(d);
    }
    let (old, new) = (comun::disk::documents().join("Sound Recordings"), comun::disk::ours(&comun::disk::documents(), "Înregistrări"));
    if old.is_dir() && !new.is_dir() { old } else { new }
}

/// Day, month, year and the time of day, from local seconds.
fn date(local: i64) -> (i64, usize, i64, i64, i64, i64) {
    let (y, m, d) = comun::day::civil(local.div_euclid(86_400));
    let s = local.rem_euclid(86_400);
    (d, usize::try_from(m).unwrap_or(1), y, s / 3600, s / 60 % 60, s % 60)
}

fn said(local: i64, today: i64) -> String {
    let (d, m, y, h, min, _) = date(local);
    let at = format!("{h:02}:{min:02}");
    match today.div_euclid(86_400) - local.div_euclid(86_400) {
        0 => comun::f("Azi, {}", &[&at]),
        1 => comun::f("Ieri, {}", &[&at]),
        _ if date(today).2 == y => format!("{d} {}, {at}", comun::t(MONTHS[m - 1])),
        _ => format!("{d} {} {y}", comun::t(MONTHS[m - 1])),
    }
}

fn counted(seconds: f64) -> String {
    #[expect(clippy::cast_possible_truncation, reason = "seconds for people")]
    let s = seconds.max(0.) as i64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

/// What Windows does not take in a name becomes a space.
fn clean(name: &str) -> String {
    name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).collect::<String>().trim_start().trim_end_matches([' ', '.']).to_owned()
}

fn look(dir: &Path, known: &[Take]) -> Vec<Take> {
    let mut all: Vec<Take> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| KINDS.iter().any(|k| x.eq_ignore_ascii_case(k))))
        .filter_map(|path| {
            let m = path.metadata().ok().filter(|m| m.is_file() && m.len() > 0)?;
            let utc = m.modified().ok().and_then(|t: SystemTime| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
            let length = known.iter().find(|t| t.path == path).and_then(|t| t.length).or_else(|| sound::length(&path));
            Some(Take { name: path.file_stem()?.to_string_lossy().into_owned(), at: util::to_local(utc), length, path })
        })
        .collect();
    all.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.name.cmp(&a.name)));
    all
}

impl Recorder {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| TextInput::new(comun::t("Nume"), cx).key_stop());
        name.update(cx, |n, _| n.set_max_len(120));
        cx.subscribe_in(&name, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.rename(window, cx),
            InputEvent::Cancel => {
                this.naming = None;
                this.focus.focus(window, cx);
                cx.notify();
            }
            InputEvent::Changed => {}
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        let me = cx.weak_entity();
        // Closing in the middle of a recording keeps it.
        window.on_window_should_close(cx, move |_, cx| {
            let _ = me.update(cx, |this, _| this.sound.finish());
            true
        });
        cx.spawn(async move |this, cx| {
            let mut busy = false;
            loop {
                cx.background_executor().timer(Duration::from_millis(if busy { 50 } else { 120 })).await;
                let Ok(b) = this.update(cx, |this, cx| {
                    let before = (this.now.busy, this.now.made);
                    this.now = this.sound.now();
                    if let Some(e) = this.sound.take_error() {
                        this.say(e, cx);
                    }
                    if this.now.made != before.1 {
                        this.refresh(cx);
                    }
                    if this.now.busy != Busy::No || this.now.busy != before.0 {
                        cx.notify();
                    }
                    this.now.busy != Busy::No
                }) else {
                    return;
                };
                busy = b;
            }
        })
        .detach();
        // Files may have come or gone while another window was used.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh(cx);
            }
        })
        .detach();
        let this = Self { focus: cx.focus_handle(), sound: Sound::start(), now: Now::default(), takes: vec![], naming: None, name, note: None, note_at: 0, menu: None };
        this.focus.focus(window, cx);
        this.refresh(cx);
        this
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        let known = self.takes.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        util::thread("look", move || drop(tx.send(look(&dir(), &known))));
        cx.spawn(async move |this, cx| {
            let found = loop {
                match rx.try_recv() {
                    Ok(v) => break v,
                    Err(std::sync::mpsc::TryRecvError::Empty) => cx.background_executor().timer(Duration::from_millis(15)).await,
                    Err(_) => return,
                }
            };
            let _ = this.update(cx, |this, cx| {
                if this.takes != found {
                    this.takes = found;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        self.note_at += 1;
        let turn = self.note_at;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |this, cx| {
                if this.note_at == turn {
                    this.note = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn record(&mut self, cx: &mut Context<Self>) {
        if self.now.busy == Busy::Records {
            return self.sound.ask(Do::Stop);
        }
        let to = dir();
        let file = free(&to, &comun::f("Înregistrare {}", &[&comun::day::stamp(util::local_now())]), "m4a");
        if std::fs::create_dir_all(&to).and_then(|()| std::fs::write(&file, [])).is_err() {
            return self.say(comun::t("Nu pot scrie în folderul de înregistrări."), cx);
        }
        self.sound.ask(Do::Record(file));
    }

    fn press(&mut self, path: &Path, cx: &mut Context<Self>) {
        match self.now.busy {
            Busy::Records => self.say(comun::t("Oprește întâi înregistrarea."), cx),
            Busy::Plays if self.now.file == path => self.sound.ask(Do::Hold),
            _ => self.sound.ask(Do::Play(path.to_owned())),
        }
    }

    fn ask_name(&mut self, path: PathBuf, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |n, cx| {
            n.set_text(name.to_owned(), cx);
            n.select_all_text(cx);
        });
        self.name.focus_handle(cx).focus(window, cx);
        self.naming = Some(path);
        cx.notify();
    }

    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        cx.notify();
        let Some(old) = self.naming.take() else { return };
        let name = clean(self.name.read(cx).text());
        if name.is_empty() || old.file_stem().is_some_and(|s| s.to_string_lossy() == name) {
            return;
        }
        if self.now.file == old {
            self.sound.finish();
        }
        let ext = old.extension().unwrap_or_default().to_string_lossy().into_owned();
        let to = free(&old.parent().map_or_else(dir, Path::to_owned), &name, &ext);
        if std::fs::rename(&old, &to).is_err() {
            self.say(comun::t("Nu am putut schimba numele."), cx);
        }
        self.refresh(cx);
    }

    fn remove(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.now.file == path {
            self.sound.finish();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        // Its own thread: the Recycle Bin starts COM its own way.
        std::thread::spawn(move || tx.send(comun::disk::recycle(&path).is_ok()));
        cx.spawn(async move |this, cx| {
            let ok = loop {
                match rx.try_recv() {
                    Ok(v) => break v,
                    Err(std::sync::mpsc::TryRecvError::Empty) => cx.background_executor().timer(Duration::from_millis(30)).await,
                    Err(_) => break false,
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.say(if ok { comun::t("Mutată în Coșul de reciclare") } else { comun::t("Nu am putut-o șterge.") }, cx);
                this.refresh(cx);
            });
        })
        .detach();
    }

    /// The menu of a recording, or of the empty place around them.
    fn items(&self, of: Option<&Take>) -> Vec<menu::Item<Self>> {
        use menu::Item;
        let mut all = vec![];
        if let Some(take) = of {
            let runs = self.now.busy == Busy::Plays && self.now.file == take.path && !self.now.held;
            let (play, own, gone) = (take.path.clone(), take.clone(), take.path.clone());
            all.push(Item::new(if runs { comun::t("Pauză") } else { comun::t("Ascultă") }, move |this: &mut Self, _, cx| this.press(&play, cx)).icon(if runs { Icon::Pause } else { Icon::PlayBadge }));
            all.push(Item::new(comun::t("Schimbă numele"), move |this: &mut Self, window, cx| this.ask_name(own.path.clone(), &own.name, window, cx)).icon(Icon::Rename));
            all.push(Item::line());
            all.extend(menu::file_items(&take.path, |this: &mut Self, text, cx| this.say(text, cx)));
            all.push(Item::line());
            all.push(Item::new(comun::t("Mută în Coș"), move |this: &mut Self, _, cx| this.remove(gone.clone(), cx)).icon(Icon::Trash).danger());
            all.push(Item::line());
        }
        let records = self.now.busy == Busy::Records;
        all.push(Item::new(if records { comun::t("Oprește înregistrarea") } else { comun::t("Înregistrează") }, |this: &mut Self, _, cx| this.record(cx)).icon(Icon::Volume).keys("Ctrl+R"));
        all.push(
            Item::new(comun::t("Deschide folderul"), |_: &mut Self, _, _| {
                let d = dir();
                let _ = std::fs::create_dir_all(&d);
                util::open(&d.to_string_lossy());
            })
            .icon(Icon::Folder),
        );
        all
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        match key {
            "tab" if m.shift => keynav::prev(window, cx),
            "tab" => keynav::next(window, cx),
            "r" if m.control => self.record(cx),
            "space" if self.focus.is_focused(window) && self.now.busy != Busy::No => self.sound.ask(Do::Hold),
            "escape" if self.now.busy == Busy::Plays => self.sound.ask(Do::Stop),
            _ => {}
        }
    }

    fn row(&self, i: usize, t: &Take, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let plays = self.now.busy == Busy::Plays && self.now.file == t.path;
        let runs = plays && !self.now.held;
        let naming = self.naming.as_ref() == Some(&t.path);
        let (p1, p2, p3, p4) = (t.path.clone(), t.path.clone(), t.path.clone(), t.path.clone());
        let name = t.name.clone();
        let tools = div()
            .flex()
            .child(IconButton::new(("rename", i), Icon::Rename, comun::t("Schimbă numele")).tooltip(|_, cx| cx.new(|_| comun::Hint("Schimbă numele".into())).into()).on_click(cx.listener(move |this, _, window, cx| this.ask_name(p2.clone(), &name, window, cx))))
            .child(IconButton::new(("folder", i), Icon::Folder, comun::t("Arată în folder")).tooltip(|_, cx| cx.new(|_| comun::Hint("Arată în folder".into())).into()).on_click(move |_, _, _| util::reveal(&p3.to_string_lossy())))
            .child(IconButton::new(("remove", i), Icon::Trash, comun::t("Șterge")).tooltip(|_, cx| cx.new(|_| comun::Hint("Șterge".into())).into()).on_click(cx.listener(move |this, _, _, cx| this.remove(p4.clone(), cx))));
        #[expect(clippy::cast_possible_truncation, reason = "a part of a line")]
        let part = if self.now.length > 0. { (self.now.at / self.now.length).clamp(0., 1.) as f32 } else { 0. };
        let length = self.now.length;
        let me = cx.entity();
        let own = t.clone();
        div()
            .id(("take", i))
            .on_mouse_down(menu::BUTTON, menu::opens(cx, |t| &mut t.menu, move |this, _, _| this.items(Some(&own))))
            .w_full()
            .px(theme::s_12())
            .py(theme::s_8())
            .rounded(theme::r_12())
            .when(plays, |d| d.bg(theme::card()).shadow(theme::elev_1()))
            .when(!plays, |d| d.hover(|s| s.bg(theme::wash())))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_12())
                    .child(IconButton::new(("play", i), if runs { Icon::Pause } else { Icon::PlayBadge }, if runs { comun::t("Pauză") } else { comun::t("Ascultă") }).on_click(cx.listener(move |this, _, _, cx| this.press(&p1, cx))))
                    .child(if naming {
                        div().flex_1().child(components::field(&self.name, window, cx)).into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(t.name.clone()))
                            .child(div().text_size(theme::fs_12()).text_color(theme::text_muted()).child(said(t.at, util::local_now())))
                            .into_any_element()
                    })
                    .child(div().text_color(theme::text_muted()).child(if plays { format!("{} / {}", counted(self.now.at), counted(length)) } else { t.length.map(counted).unwrap_or_default() }))
                    .child(tools),
            )
            .when(plays, |d| {
                d.child(
                    div()
                        .id("line")
                        .h(px(24.))
                        .w_full()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .relative()
                        .child(div().w_full().h(px(4.)).rounded(theme::R_FULL).bg(theme::wash_strong()).child(div().h_full().rounded(theme::R_FULL).bg(theme::signal()).w(gpui::relative(part))))
                        .child(
                            canvas(|b, _, _| b, move |_, b: Bounds<gpui::Pixels>, window, _| {
                                window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                                    if phase.bubble() && e.button == MouseButton::Left && b.contains(&e.position) {
                                        let to = f64::from((e.position.x - b.left()) / b.size.width) * length;
                                        me.update(cx, |this, _| this.sound.ask(Do::Seek(to)));
                                    }
                                });
                            })
                            .absolute()
                            .inset_0()
                            .size_full(),
                        ),
                )
            })
            .into_any_element()
    }

    /// The button and, while it records, how loud it is.
    fn panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let records = self.now.busy == Busy::Records;
        let red = theme::danger();
        let bars = records.then(|| {
            let l = &self.now.levels;
            let blank = sound::LEVELS - l.len().min(sound::LEVELS);
            let held = self.now.held;
            div().h(px(56.)).flex().items_center().justify_center().gap(px(2.)).children((0..sound::LEVELS).map(|i| {
                let v = i.checked_sub(blank).and_then(|j| l.get(j)).copied().unwrap_or(0.);
                div().w(px(3.)).h(px(3. + 50. * v)).rounded(theme::R_FULL).bg(if held || v == 0. { theme::line_strong() } else { red })
            }))
        });
        div()
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::s_12())
            .py(theme::s_16())
            .border_t_1()
            .border_color(theme::line())
            .children(bars)
            .when(records, |d| d.child(div().text_size(px(28.)).font_weight(gpui::FontWeight::LIGHT).child(counted(self.now.at))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_16())
                    .when(records, |d| d.child(div().w(px(96.)).flex().justify_end().child(Button::new("hold", if self.now.held { comun::t("Continuă") } else { comun::t("Pauză") }).on_click(cx.listener(|this, _, _, _| this.sound.ask(Do::Hold))))))
                    .child(
                        div()
                            .id("record")
                            .a11y_button(if records { comun::t("Oprește înregistrarea") } else { comun::t("Înregistrează") })
                            .size(px(64.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme::R_FULL)
                            .border_2()
                            .border_color(theme::line_strong())
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::wash()))
                            .child(if records { div().size(px(24.)).rounded(px(6.)).bg(red) } else { div().size(px(48.)).rounded(theme::R_FULL).bg(red) })
                            .on_click(cx.listener(|this, _, _, cx| this.record(cx))),
                    )
                    .when(records, |d| d.child(div().w(px(96.)).child(Button::new("done", comun::t("Gata")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, _, _| this.sound.ask(Do::Stop)))))),
            )
    }
}

impl Render for Recorder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let making = (self.now.busy == Busy::Records).then(|| self.now.file.clone());
        let mut rows = vec![];
        for (i, t) in self.takes.iter().enumerate().filter(|(_, t)| Some(&t.path) != making.as_ref()) {
            rows.push(self.row(i, t, window, cx));
        }
        let list = if rows.is_empty() {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(theme::s_4())
                .child(theme::type_page_section(div()).child(if making.is_some() { comun::t("Te ascult") } else { comun::t("Nicio înregistrare") }))
                .child(div().text_color(theme::text_muted()).child(if making.is_some() { comun::t("Se salvează singură când apeși Gata.") } else { comun::t("Apasă butonul roșu și vorbește.") }))
                .into_any_element()
        } else {
            div().id("takes").flex_1().min_h_0().overflow_y_scroll().p(theme::s_8()).flex().flex_col().gap(theme::s_2()).children(rows).into_any_element()
        };
        let panel = self.panel(cx).into_any_element();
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
            .on_mouse_down(menu::BUTTON, menu::opens(cx, |t| &mut t.menu, |this, _, _| this.items(None)))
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
                    .child(list)
                    .child(panel),
            )
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(px(130.)).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).mx(theme::s_16()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("note", self.note_at),
                    0.,
                    motion::SLIDE,
                ))
            }))
            .children(menu::draw(self.menu.as_ref(), |t| &mut t.menu, window, cx))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Ecou - Reportofon", "Ecou", "Reportofon"], folder: "Reportofon", file: "reportofon.exe", about: "Înregistrează ce spui la microfon", opens: None };
    if me.started_for_setup() || comun::show_running(TITLE) {
        return;
    }
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(560.), px(680.)), size(px(460.), px(480.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Recorder::new(window, cx))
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
    fn dates_are_the_right_ones() {
        // 30 December 2026, 16:04:09; 29 February 2028; 1 January 2027.
        assert_eq!(date(20_817 * 86_400 + 57_849), (30, 12, 2026, 16, 4, 9));
        assert_eq!(date(21_243 * 86_400), (29, 2, 2028, 0, 0, 0));
        assert_eq!(date(20_819 * 86_400), (1, 1, 2027, 0, 0, 0));
        let now = 20_817 * 86_400 + 57_849;
        assert_eq!(said(now - 60, now), "Azi, 16:03");
        assert_eq!(said(now - 86_400, now), "Ieri, 16:04");
        assert_eq!(said(now - 5 * 86_400, now), "25 dec., 16:04");
    }

    #[test]
    fn names_become_ones_windows_takes() {
        assert_eq!(clean(" Ședință: marți/joi?. "), "Ședință  marți joi");
        assert_eq!(clean("..."), "");
        assert_eq!((counted(65.9), counted(3661.)), ("01:05".into(), "1:01:01".into()));
    }
}
