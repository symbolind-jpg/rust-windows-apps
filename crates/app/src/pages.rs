//! What each page shows. The larger ones are in `pages/`.

pub mod net;
pub mod rest;
pub mod screens;
pub mod sound;
pub mod time;
pub mod updates;

use std::cell::Cell;
use std::rc::Rc;

use arke_ui::a11y::A11yExt as _;
use arke_ui::assets::Icon;
use arke_ui::components::{self, Button, Card, IconButton, IconButtonSize, Segmented, Switch, segment};
use arke_ui::keynav::KeyStop as _;
use arke_ui::slider::slider;
use arke_ui::theme;
use comun::lang::{self, romanian};
use comun::{f, t};
use gpui::{AnyElement, App, Context, Focusable as _, SharedString, Window, div, img, prelude::*, px, svg};
use smooth_platform::{audio, power, util};

use crate::{Ask, Msg, Page, Settings, calc, more, names, win};

/// A page of Windows that stays as it is, a click away.
#[derive(Clone, Copy)]
pub struct Link {
    pub name: &'static str,
    pub about: &'static str,
    pub words: &'static str,
    pub icon: Icon,
    pub target: &'static str,
}

fn link(name: &'static str, about: &'static str, words: &'static str, icon: Icon, target: &'static str) -> Link {
    Link { name, about, words, icon, target }
}

/// What stays with Windows, and why, is said over the list.
fn links() -> [Link; 5] {
    [
        link(t("Contul și parola"), t("Cum intri în calculator"), "pin user login password sign in", Icon::KfUser, "ms-settings:signinoptions"),
        link(t("Schimbă programul principal"), t("Pentru poze, filme, PDF, internet"), "implicit default browser", Icon::OpenWith, "ms-settings:defaultapps"),
        link(t("Antivirus și firewall"), t("Securitatea Windows"), "virus defender security", Icon::Lock, "windowsdefender:"),
        link(t("Adaugă o imprimantă"), t("O caută și îi pune driverul Windows"), "printer scanner", Icon::PageLine, "ms-settings:printers"),
        link(t("Toate setările Windows"), t("Pentru ce e rar"), "", Icon::Settings, "ms-settings:"),
    ]
}

/// Something the search found.
pub enum Hit {
    Page(Page),
    Windows(Link),
}

/// Lower case and without Romanian letters, so "luminozitate" and "sunét" are found either way.
fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'ă' | 'â' => 'a',
            'î' => 'i',
            'ș' | 'ş' => 's',
            'ț' | 'ţ' => 't',
            c => c,
        })
        .collect()
}

pub fn hits(query: &str) -> Vec<Hit> {
    let q = fold(query.trim());
    if q.is_empty() {
        return vec![];
    }
    let has = |texts: &[&str]| {
        let all = fold(&texts.join(" "));
        q.split_whitespace().all(|w| all.contains(w))
    };
    let pages = Page::ALL.into_iter().filter(|p| has(&[p.name(), p.words()])).map(Hit::Page);
    let links = links().into_iter().filter(|l| has(&[l.name, l.about, l.words])).map(Hit::Windows);
    pages.chain(links).collect()
}

/// "3,4 GB", "512 MB"; "3.4 GB" in English.
pub fn amount(bytes: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "shown with one decimal")]
    let b = bytes as f64;
    let (v, unit) = if b >= 1000. * 1024f64.powi(3) {
        (b / 1024f64.powi(4), "TB")
    } else if b >= 1000. * 1024f64.powi(2) {
        (b / 1024f64.powi(3), "GB")
    } else {
        return format!("{:.0} MB", b / 1024f64.powi(2));
    };
    let s = if v >= 100. { format!("{v:.0}") } else { format!("{v:.1}") };
    format!("{} {unit}", decimals(s.trim_end_matches(".0")))
}

/// With a comma in Romanian.
fn decimals(s: &str) -> String {
    if romanian() { s.replace('.', ",") } else { s.to_owned() }
}

fn percent(v: f32) -> String {
    format!("{:.0}%", v * 100.)
}

fn glyph(icon: Icon) -> AnyElement {
    svg().path(icon.path()).flex_none().size(theme::icon_lg()).text_color(theme::text_muted()).into_any_element()
}

/// One row: icon, title over a second line, control on the right.
fn row(icon: AnyElement, title: impl Into<SharedString>, about: impl Into<SharedString>, control: impl IntoElement) -> gpui::Div {
    let about = about.into();
    div()
        .min_h(theme::scaled_px(60.))
        .px(theme::s_16())
        .py(theme::s_8())
        .flex()
        .items_center()
        .gap(theme::s_16())
        .child(div().flex_none().size(theme::scaled_px(24.)).flex().items_center().justify_center().child(icon))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title.into()))
                .when(!about.is_empty(), |d| d.child(theme::type_detail(div()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(about))),
        )
        .child(div().flex_none().flex().items_center().gap(theme::s_12()).child(control))
}

fn number(text: impl Into<SharedString>) -> gpui::Div {
    div().w(theme::scaled_px(72.)).text_right().text_color(theme::text_muted()).child(text.into())
}

/// A thin bar, `used` 0–1; it turns red when almost full.
fn bar(used: f32) -> gpui::Div {
    let used = used.clamp(0., 1.);
    div().h(px(6.)).w_full().rounded(theme::R_FULL).bg(theme::wash_strong()).child(div().h_full().w(gpui::relative(used)).rounded(theme::R_FULL).bg(theme::usage_fill(used)))
}

/// A row to choose from several: the chosen one has the accent's check.
fn choice(id: impl Into<gpui::ElementId>, icon: Icon, title: impl Into<SharedString>, about: impl Into<SharedString>, on: bool) -> gpui::Stateful<gpui::Div> {
    let check = svg().path(Icon::Check.path()).size(theme::icon()).text_color(if on { theme::signal() } else { theme::clear() });
    let title = title.into();
    row(glyph(icon), title.clone(), about, check).id(id).a11y_toggle(title, on).cursor_pointer().key_stop().hover(|s| s.bg(theme::wash()))
}

/// An output as people know it: "2 - 32M2C3500L (AMD High Definition Audio Device)" is a screen
/// called 32M2C3500L, "Speakers (Razer BlackShark V2 HS USB)" are the Razer headphones.
fn output(name: &str, headphones: bool) -> (String, &'static str, Icon) {
    let (first, device) = name.strip_suffix(')').and_then(|n| n.split_once(" (")).unwrap_or((name, ""));
    let lower = name.to_lowercase();
    if device.contains("High Definition Audio") && first.split_once(" - ").is_some_and(|(n, _)| n.parse::<u8>().is_ok()) {
        let screen = first.split_once(" - ").map_or(first, |s| s.1);
        return (screen.to_owned(), t("Boxele ecranului"), Icon::Monitor);
    }
    let ears = headphones || ["headphone", "headset", "earphone", "blackshark", "airpods", "buds"].iter().any(|w| lower.contains(w));
    let shown = if matches!(first, "Speakers" | "Headphones" | "Headset Earphone") && !device.is_empty() { device } else { first };
    if ears { (shown.to_owned(), t("Căști"), Icon::Headphones) } else { (shown.to_owned(), t("Boxe"), Icon::Volume) }
}

/// One of a few choices next to each other.
fn pill(id: impl Into<SharedString>, name: impl Into<SharedString>, on: bool) -> gpui::Stateful<gpui::Div> {
    let name = name.into();
    segment(div().id(id.into()).a11y_toggle(name.clone(), on).h(theme::h_ctl_sm()).px(theme::s_12()).flex().items_center().cursor_pointer(), on, theme::text_muted()).child(name)
}

fn quiet(text: impl Into<SharedString>) -> AnyElement {
    div().px(theme::s_16()).py(theme::s_16()).text_color(theme::text_muted()).child(text.into()).into_any_element()
}

impl Settings {
    fn drag(&self, key: &str) -> Rc<Cell<bool>> {
        Rc::clone(self.drags.borrow_mut().entry(key.to_owned()).or_default())
    }

    fn slide(&self, key: &str, at: f32, cx: &mut Context<Self>, set: impl Fn(&mut Self, f32) + 'static) -> gpui::Div {
        let e = cx.entity();
        div().w(theme::scaled_px(240.)).child(
            slider(
                at,
                self.drag(key),
                Rc::new(move |v, _, cx: &mut App| {
                    e.update(cx, |this, cx| {
                        set(this, v);
                        cx.notify();
                    });
                }),
            )
            .w_full(),
        )
    }

    fn program_icon(&self, id: &str) -> AnyElement {
        self.icon(id).map_or_else(
            || div().size(theme::scaled_px(24.)).rounded(theme::r_4()).bg(theme::wash()).into_any_element(),
            |i| img(i).size(theme::scaled_px(24.)).into_any_element(),
        )
    }

    pub(crate) fn page_body(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match self.page {
            Page::Now => self.now(cx),
            Page::Sound => self.sounds(cx),
            Page::Screens => self.screens(cx),
            Page::Net => self.network(cx),
            Page::Look => self.looks(cx),
            Page::Hands => self.by_hand(window, cx),
            Page::Time => self.timing(window, cx),
            Page::Updates => self.updating(cx),
            Page::About => self.about(cx),
            Page::Notes => self.notifying(cx),
            Page::Senses => self.sensing(cx),
            Page::Printers => self.printing(cx),
            Page::Startup => self.starting(cx),
            Page::Apps => self.programs(window, cx),
            Page::Space => self.space(cx),
            Page::Power => self.energy(cx),
            Page::Calc => self.calculator(window, cx),
            Page::More => self.others(cx),
        }
    }

    fn windows_row(&self, l: Link, cx: &mut Context<Self>) -> AnyElement {
        let out = svg().path(Icon::External.path()).size(theme::icon()).text_color(theme::text_subtle());
        row(glyph(l.icon), l.name, l.about, out)
            .id(l.name)
            .a11y_button(l.name)
            .cursor_pointer()
            .key_stop()
            .hover(|s| s.bg(theme::wash()))
            .on_click(cx.listener(move |this, _, window, cx| this.go(&Hit::Windows(l), window, cx)))
            .into_any_element()
    }

    pub(crate) fn found(&self, query: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let hits = hits(query);
        if hits.is_empty() {
            return vec![Card::new().child(quiet(t("Nimic cu numele ăsta. Încearcă alt cuvânt."))).into_any_element()];
        }
        let rows = hits.into_iter().map(|h| match h {
            Hit::Windows(l) => self.windows_row(l, cx),
            Hit::Page(p) => choice(p.name(), p.icon(), p.name(), "", false).on_click(cx.listener(move |this, _, window, cx| this.go(&Hit::Page(p), window, cx))).into_any_element(),
        });
        vec![Card::new().mt(theme::s_8()).children(rows.collect::<Vec<_>>()).into_any_element()]
    }

    fn now(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let s = &self.stats;
        #[expect(clippy::cast_precision_loss, reason = "a share of the whole")]
        let memory = if s.mem_total == 0 { 0. } else { s.mem_used as f32 / s.mem_total as f32 };
        let ready = s.mem_total > 0;
        let tile = |name: &'static str, value: String, about: String, used: Option<f32>| {
            div()
                .flex_1()
                .min_w_0()
                .p(theme::s_16())
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .rounded(theme::r_8())
                .bg(theme::card())
                .border_1()
                .border_color(theme::line())
                .child(theme::type_detail(div()).child(name))
                .child(theme::type_window_title(div()).child(value))
                .child(theme::type_caption(div()).child(about))
                .child(div().pt(theme::s_4()).children(used.map(bar)))
        };
        let speed = |v: f64| decimals(&format!("{:.1} MB/s", v / 1024. / 1024.));
        let feel = match s.cpu {
            c if c < 0.4 => t("Se mișcă lejer"),
            c if c < 0.8 => t("Are de lucru"),
            _ => t("Trage tare"),
        };
        let tiles = div()
            .pt(theme::s_8())
            .flex()
            .gap(theme::s_12())
            .child(tile(t("Procesor"), if ready { percent(s.cpu) } else { "…".into() }, if ready { feel.into() } else { String::new() }, Some(s.cpu)))
            .child(tile(t("Memorie"), if ready { percent(memory) } else { "…".into() }, if ready { f("{} din {}", &[&amount(s.mem_used), &amount(s.mem_total)]) } else { String::new() }, Some(memory)))
            .child(tile("Internet", speed(s.down), f("primește; trimite {}", &[&speed(s.up)]), None));

        let order = |id: &'static str, name: &'static str, memory: bool| {
            segment(div().id(id).a11y_toggle(name, self.by_memory == memory).h(theme::h_ctl_sm()).px(theme::s_12()).flex().items_center().cursor_pointer(), self.by_memory == memory, theme::text_muted())
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.by_memory = memory;
                    this.watch_for(Page::Now);
                    cx.notify();
                }))
        };
        let head = div()
            .pt(theme::s_24())
            .pb(theme::s_8())
            .flex()
            .items_center()
            .justify_between()
            .child(theme::type_page_section(div()).child(t("Cine mănâncă cel mai mult")))
            .child(Segmented::new().child(order("by-memory", t("Memorie"), true)).child(order("by-cpu", t("Procesor"), false)));

        let rows: Vec<AnyElement> = self
            .working
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let (exe, name) = (w.exe.clone(), w.name.clone());
                let end: AnyElement = if w.kept {
                    div().w(theme::h_ctl_sm()).into_any_element()
                } else {
                    IconButton::new(("end", i), Icon::Close, f("Închide {}", &[&w.name]))
                        .size(IconButtonSize::Medium)
                        .quiet()
                        .danger(true)
                        .key_stop()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ask = Some(Ask::End { exe: exe.clone(), name: name.clone() });
                            cx.notify();
                        }))
                        .into_any_element()
                };
                let numbers = div().flex().items_center().gap(theme::s_8()).child(number(amount(w.memory))).child(number(percent(w.cpu)).w(theme::scaled_px(48.))).child(end);
                row(self.program_icon(&w.exe), w.name.clone(), w.about.clone(), numbers).into_any_element()
            })
            .collect();
        let list = if rows.is_empty() { Card::new().child(quiet(t("Mă uit…"))) } else { Card::new().children(rows) };
        vec![tiles.into_any_element(), head.into_any_element(), list.into_any_element()]
    }

    fn sounds(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let s = &self.sound;
        if s.device.is_empty() && s.devices.is_empty() {
            let mut out = vec![Card::new().mt(theme::s_8()).child(quiet(t("Nu văd boxe sau căști legate la calculator."))).into_any_element()];
            out.extend(self.hearing(cx));
            return out;
        }
        let mute = |id: SharedString, muted: bool, say: &'static str| IconButton::new(id, if muted { Icon::VolumeMuted } else { Icon::Volume }, say).size(IconButtonSize::Medium).quiet().key_stop();
        let all = row(
            glyph(Icon::Volume),
            t("Volumul general"),
            if s.muted { t("E pe mut") } else { "" },
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(self.slide("volume", s.volume, cx, |this, v| {
                    this.sound.volume = v;
                    let _ = this.sound_tx.send(audio::Cmd::Volume(v));
                }))
                .child(number(percent(s.volume)).w(theme::scaled_px(48.)))
                .child(mute("mute".into(), s.muted, t("Pune sau scoate de pe mut")).on_click(cx.listener(|this, _, _, _| {
                    let _ = this.sound_tx.send(audio::Cmd::ToggleMute);
                }))),
        );
        let outputs = s.devices.iter().enumerate().map(|(i, d)| {
            let id = d.id.clone();
            let (name, kind, icon) = output(&d.name, d.headphones);
            choice(("out", i), icon, name, kind, d.id == s.device).on_click(cx.listener(move |this, _, _, _| {
                let _ = this.sound_tx.send(audio::Cmd::Device(id.clone()));
            }))
        }).collect::<Vec<_>>();
        let sessions: Vec<AnyElement> = s
            .sessions
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let name = if p.exe.is_empty() { t("Sunetele Windows").to_owned() } else { names::plain(&p.exe).map_or_else(|| win::about(&p.exe).unwrap_or_else(|| util::file_stem(&p.exe)), |n| n.0.to_owned()) };
                let icon = if p.exe.is_empty() { glyph(Icon::Settings) } else { self.program_icon(&p.exe) };
                let (exe, toggled, muted) = (p.exe.clone(), p.exe.clone(), p.muted);
                let control = div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(self.slide(&format!("s{}", p.exe), p.volume, cx, move |this, v| {
                        if let Some(p) = this.sound.sessions.iter_mut().find(|p| p.exe == exe) {
                            p.volume = v;
                        }
                        let _ = this.sound_tx.send(audio::Cmd::Session(exe.clone(), v));
                    }))
                    .child(number(percent(p.volume)).w(theme::scaled_px(48.)))
                    .child(mute(format!("mute{i}").into(), muted, t("Pune sau scoate programul de pe mut")).on_click(cx.listener(move |this, _, _, _| {
                        let _ = this.sound_tx.send(audio::Cmd::SessionMute(toggled.clone(), !muted));
                    })));
                row(icon, name, if p.playing { t("Se aude acum") } else { "" }, control).into_any_element()
            })
            .collect();
        let mut out = vec![Card::new().mt(theme::s_8()).child(all).into_any_element(), Card::new().title(t("Unde se aude")).children(outputs).into_any_element()];
        if !sessions.is_empty() {
            out.push(Card::new().title(t("Fiecare program")).children(sessions).into_any_element());
        }
        out.extend(self.hearing(cx));
        out
    }

    fn look_switch(&self, id: &'static str, on: bool, cx: &mut Context<Self>, set: fn(&mut win::Look, bool)) -> Switch {
        let e = cx.entity();
        Switch::new(id, on).label(id).key_stop().on_toggle(move |on, _, cx| {
            e.update(cx, |this, cx| {
                let was = this.look;
                set(&mut this.look, on);
                let now = this.look;
                // Windows tells every window, and some take their time.
                util::thread("look", move || win::set_look(was, now));
                if was.animations != now.animations {
                    arke_ui::motion::set_system_setting(now.animations);
                }
                cx.notify();
            });
        })
    }

    fn looks(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let l = self.look;
        let colours = Card::new()
            .title(t("Culori"))
            .child(row(glyph(Icon::Theme), t("Programe întunecate"), t("Folderele, setările și programele care știu"), self.look_switch(t("Programe întunecate"), l.dark_apps, cx, |l, on| l.dark_apps = on)))
            .child(row(glyph(Icon::Window), t("Bara întunecată"), t("Bara de jos și Start"), self.look_switch(t("Bara întunecată"), l.dark_windows, cx, |l, on| l.dark_windows = on)));
        let effects = Card::new()
            .title(t("Efecte"))
            .child(row(glyph(Icon::Density), t("Efect de sticlă"), t("Se vede puțin prin ferestre"), self.look_switch(t("Efect de sticlă"), l.glass, cx, |l, on| l.glass = on)))
            .child(row(glyph(Icon::Bolt), t("Animații"), t("Ferestrele se mișcă lin când se deschid"), self.look_switch(t("Animații"), l.animations, cx, |l, on| l.animations = on)));
        let more = Card::new().title(t("Imaginea de fundal")).child(row(glyph(Icon::Image), t("Schimbă fundalul"), t("Alegi o poză din calculator"), Button::new("wallpaper", t("Alege")).key_stop().on_click(cx.listener(|_, _, window, cx| {
            let asked = comun::files::open(comun::files::Ask { title: comun::t("Alege o poză pentru fundal").into(), button: comun::t("Pune-l pe fundal").into(), kinds: &[("Poze", &["jpg", "jpeg", "png", "bmp", "webp", "gif", "tif", "tiff", "heic"])], ..Default::default() }, window, cx);
            cx.spawn_in(window, async move |this, cx| {
                if let Some(paths) = asked.await
                    && let Some(p) = paths.into_iter().next()
                {
                    let _ = this.update(cx, |this, _| this.worker("wallpaper", move || Msg::Wallpaper(more::wallpaper(&p))));
                }
            })
            .detach();
        }))))
        .child(row(glyph(Icon::Lock), t("La fel și pe ecranul de blocare"), t("Aceeași poză când pornești și când blochezi calculatorul"), {
            let e = cx.entity();
            Switch::new("lock", self.lock).label(t("La fel și pe ecranul de blocare")).key_stop().on_toggle(move |on, _, cx| {
                e.update(cx, |this, cx| {
                    this.lock = on;
                    this.later("lock", move || more::set_lock(on), move |this, done, cx| {
                        if !done {
                            this.lock = !on;
                            this.say(t("Windows nu a primit imaginea asta."), cx);
                        }
                        cx.notify();
                    });
                    cx.notify();
                });
            })
        }));
        let ours = lang::chosen().unwrap_or_else(romanian);
        let languages = [("Română", true), ("English", false)].into_iter().fold(Segmented::new(), |all, (name, ro)| {
            all.child(pill(name, name, ours == ro).on_click(cx.listener(move |this, _, _, cx| {
                if !lang::choose(ro) {
                    this.say(t("Windows nu m-a lăsat să schimb asta."), cx);
                }
                cx.notify();
            })))
        });
        let language = Card::new().mt(theme::s_12()).child(row(glyph(Icon::Globe), t("Limba programelor"), t("Programele deschise se schimbă după ce le pornești din nou"), languages));
        let files = more::dialogs_here().then(|| {
            let e = cx.entity();
            let on = more::dialogs_are_ours();
            Card::new().title(t("Fișiere")).child(row(
                glyph(Icon::Window),
                t("Fereastra noastră în toate programele"),
                t("Când un program deschide sau salvează un fișier. Cele deschise o văd după ce le pornești din nou"),
                Switch::new("dialogs", on).label(t("Fereastra noastră în toate programele")).key_stop().on_toggle(move |on, _, cx| {
                    e.update(cx, |this, cx| {
                        if !more::set_dialogs(on) {
                            this.say(t("Windows nu m-a lăsat să schimb asta."), cx);
                        }
                        cx.notify();
                    });
                }),
            ))
        });
        let mut all = vec![colours.into_any_element(), effects.into_any_element(), more.into_any_element()];
        all.extend(files.map(IntoElement::into_any_element));
        all.push(language.into_any_element());
        all
    }

    fn change_hands(&mut self, set: impl FnOnce(&mut more::Hands), cx: &mut Context<Self>) {
        let was = self.hands;
        set(&mut self.hands);
        let now = self.hands;
        if was != now {
            more::set_hands(was, now);
            cx.notify();
        }
    }

    fn by_hand(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let h = self.hands;
        let e = cx.entity();
        let switch = |id: &'static str, on: bool, set: fn(&mut more::Hands, bool)| {
            let e = e.clone();
            Switch::new(id, on).label(id).key_stop().on_toggle(move |on, _, cx| e.update(cx, |this, cx| this.change_hands(|h| set(h, on), cx)))
        };
        // A value from 0 to `most`, told to Windows as it is dragged.
        let level = |this: &Self, key: &'static str, now: u32, most: u32, cx: &mut Context<Self>, set: fn(&mut more::Hands, u32)| {
            #[expect(clippy::cast_precision_loss, reason = "small numbers")]
            let (now, most) = (now as f32, most as f32);
            let e = cx.entity();
            div().w(theme::scaled_px(240.)).child(
                slider(now / most, this.drag(key), Rc::new(move |v, _, cx: &mut App| {
                    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "0 to `most`")]
                    let v = (v * most).round() as u32;
                    e.update(cx, |this, cx| this.change_hands(|h| set(h, v), cx));
                }))
                .w_full(),
            )
        };
        let ends = |slow: &'static str, bar: gpui::Div, quick: &'static str| div().flex().items_center().gap(theme::s_12()).child(theme::type_detail(div()).child(slow)).child(bar).child(theme::type_detail(div()).child(quick));
        let lines = [1u32, 3, 5, 10].into_iter().chain([h.lines].into_iter().filter(|l| ![1, 3, 5, 10].contains(l))).fold(Segmented::new(), |all, l| {
            // Windows says "one page" with the largest number there is.
            let name = if l > 100 { t("O pagină").to_owned() } else { l.to_string() };
            all.child(pill(format!("lines{l}"), name, l == h.lines).on_click(cx.listener(move |this, _, _, cx| this.change_hands(|h| h.lines = l, cx))))
        });
        let speed = level(self, "pointer", h.speed.max(1).unsigned_abs() - 1, 19, cx, |h, v| h.speed = v.cast_signed() + 1);
        let repeat = level(self, "repeat", h.repeat, 31, cx, |h, v| h.repeat = v);
        let delay = level(self, "delay", 3 - h.delay.min(3), 3, cx, |h, v| h.delay = 3 - v.min(3));
        let mouse = Card::new()
            .title("Mouse")
            .child(row(glyph(Icon::Bolt), t("Cât de repede merge săgeata"), "", ends(t("Încet"), speed, t("Repede"))))
            .child(row(glyph(Icon::ArrowUp), t("Câte rânduri sare rotița"), "", lines))
            .child(row(glyph(Icon::Dimensions), t("Săgeata accelerează singură"), t("Oprit e mai exact, mai ales în jocuri"), switch(t("Săgeata accelerează singură"), h.quick, |h, on| h.quick = on)))
            .child(row(glyph(Icon::Grip), t("Pentru stângaci"), t("Schimbă butoanele între ele"), switch(t("Pentru stângaci"), h.left_handed, |h, on| h.left_handed = on)));
        let keys = Card::new()
            .title(t("Tastatură"))
            .description(t("Ce se întâmplă când ții o tastă apăsată"))
            .child(row(glyph(Icon::Font), t("Cât de repede se repetă litera"), "", ends(t("Încet"), repeat, t("Repede"))))
            .child(row(glyph(Icon::Clock), t("Cât așteaptă până începe"), "", ends(t("Mult"), delay, t("Puțin"))));
        let mut out = vec![mouse.into_any_element(), keys.into_any_element()];
        out.extend(self.typing(window, cx));
        out
    }

    fn notifying(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let e = cx.entity();
        let all = row(
            glyph(Icon::Feedback),
            t("Notificări"),
            if self.toasts { t("Programele te pot anunța") } else { t("Nimeni nu te anunță de nimic") },
            Switch::new("toasts", self.toasts).label(t("Notificări")).key_stop().on_toggle(move |on, _, cx| {
                e.update(cx, |this, cx| {
                    more::set_toasts(on);
                    this.toasts = more::toasts();
                    cx.notify();
                });
            }),
        );
        let mut out = vec![Card::new().mt(theme::s_8()).child(all).into_any_element()];
        let Some(senders) = &self.senders else {
            out.push(Card::new().child(quiet(t("Mă uit…"))).into_any_element());
            return out;
        };
        let rows: Vec<AnyElement> = senders
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (e, id) = (cx.entity(), s.id.clone());
                let switch = Switch::new(("sender", i), s.on).label(s.name.clone()).disabled(!self.toasts).key_stop().on_toggle(move |on, _, cx| {
                    e.update(cx, |this, cx| {
                        if more::set_sender(&id, on)
                            && let Some(s) = this.senders.iter_mut().flatten().find(|s| s.id == id)
                        {
                            s.on = on;
                        }
                        cx.notify();
                    });
                });
                row(self.program_icon(&s.id), s.name.clone(), "", switch).into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        out.push(Card::new().title(t("Cine are voie")).children(rows).when(empty, |c| c.child(quiet(t("Niciun program nu te-a anunțat încă.")))).into_any_element());
        out
    }

    fn sensing(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(all) = &self.senses else { return vec![Card::new().mt(theme::s_8()).child(quiet(t("Mă uit…"))).into_any_element()] };
        let said = [(t("Microfon"), t("Cine te aude")), (t("Cameră"), t("Cine te vede")), (t("Locație"), t("Cine știe unde ești"))];
        let now = util::local_now();
        all.iter()
            .enumerate()
            .map(|(s, (on, who))| {
                let (which, (title, about)) = (more::SENSES[s], said[s]);
                let e = cx.entity();
                let general = Switch::new(which, *on).label(title).key_stop().on_toggle(move |on, _, cx| {
                    e.update(cx, |this, cx| {
                        if more::set_sense(which, None, on)
                            && let Some(all) = &mut this.senses
                        {
                            all[s].0 = on;
                        }
                        cx.notify();
                    });
                });
                let icon = [Icon::Volume, Icon::Camera, Icon::Globe][s];
                let rows = who.iter().enumerate().map(|(i, a)| {
                    let when = match a.used {
                        -1 => t("Folosit chiar acum").to_owned(),
                        0 => t("Nefolosit").to_owned(),
                        t => more::ago(util::to_local(t), now),
                    };
                    let control = if a.key.is_empty() {
                        div().into_any_element()
                    } else {
                        let (e, key) = (cx.entity(), a.key.clone());
                        Switch::new(SharedString::from(format!("{which}{i}")), a.on)
                            .label(a.name.clone())
                            .disabled(!on)
                            .key_stop()
                            .on_toggle(move |on, _, cx| {
                                e.update(cx, |this, cx| {
                                    if more::set_sense(which, Some(&key), on)
                                        && let Some(a) = this.senses.iter_mut().flatten().nth(s).and_then(|x| x.1.iter_mut().find(|a| a.key == key))
                                    {
                                        a.on = on;
                                    }
                                    cx.notify();
                                });
                            })
                            .into_any_element()
                    };
                    row(self.program_icon(&a.icon), a.name.clone(), when, control).into_any_element()
                });
                Card::new().title(title).child(row(glyph(icon), about, if *on { t("Programele au voie") } else { t("Nimeni nu are voie") }, general)).children(rows.collect::<Vec<_>>()).into_any_element()
            })
            .collect()
    }

    fn printing(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(all) = &self.printers else { return vec![Card::new().mt(theme::s_8()).child(quiet(t("Mă uit…"))).into_any_element()] };
        let rows: Vec<AnyElement> = all
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (one, two) = (p.name.clone(), p.name.clone());
                let (name, about) = match p.name.as_str() {
                    "Microsoft Print to PDF" => (t("Salvează ca PDF"), t("Nu e o imprimantă, face un fișier")),
                    "Fax" => ("Fax", ""),
                    n if n.starts_with("OneNote") => (n, t("Trimite paginile în OneNote")),
                    n => (n, ""),
                };
                let about = if p.main { t("Aici se tipărește de obicei") } else { about };
                let buttons = div()
                    .flex()
                    .gap(theme::s_8())
                    .child(Button::new(("queue", i), t("Ce așteaptă")).key_stop().on_click(move |_, _, _| more::queue(&one)))
                    .when(!p.main, |d| {
                        d.child(Button::new(("main", i), t("Fă-o principală")).key_stop().on_click(cx.listener(move |this, _, _, cx| {
                            if more::set_printer(&two) {
                                this.printers = Some(more::printers());
                            } else {
                                this.say(t("Windows nu m-a lăsat să schimb asta."), cx);
                            }
                            cx.notify();
                        })))
                    });
                row(glyph(Icon::PageLine), name.to_owned(), about, buttons).into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        let list = Card::new().mt(theme::s_8()).children(rows).when(empty, |c| c.child(quiet(t("Nicio imprimantă."))));
        let add = Card::new().mt(theme::s_12()).child(self.windows_row(link(t("Adaugă o imprimantă"), t("O caută Windows-ul"), "", Icon::Plus, "ms-settings:printers"), cx));
        vec![list.into_any_element(), add.into_any_element()]
    }

    fn starting(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(all) = &self.startups else { return vec![Card::new().mt(theme::s_8()).child(quiet(t("Mă uit…"))).into_any_element()] };
        let card = |title: &'static str, about: &'static str, on: bool, cx: &mut Context<Self>| {
            let rows: Vec<AnyElement> = all
                .iter()
                .enumerate()
                .filter(|(_, s)| s.was_on == on)
                .map(|(i, s)| {
                    let (e, kept) = (cx.entity(), s.kept.clone());
                    let switch = Switch::new(("startup", i), s.on).label(s.name.clone()).disabled(s.locked()).key_stop().on_toggle(move |on, _, cx| {
                        e.update(cx, |this, cx| {
                            if win::set_startup(&kept, on) {
                                if let Some(s) = this.startups.iter_mut().flatten().find(|s| s.kept == kept) {
                                    s.on = on;
                                }
                            } else {
                                this.say(t("Windows nu m-a lăsat să schimb asta."), cx);
                            }
                            cx.notify();
                        });
                    });
                    let about = if s.locked() { t("Se schimbă doar ca administrator, din Task Manager") } else { "" };
                    row(self.program_icon(&s.icon), s.name.clone(), about, switch).into_any_element()
                })
                .collect();
            let empty = rows.is_empty();
            Card::new().title(title).description(about).children(rows).when(empty, |c| c.child(quiet(t("Niciunul.")))).into_any_element()
        };
        vec![card(t("Pornesc singure cu Windows"), t("Cu cât sunt mai puține, cu atât pornește mai repede calculatorul"), true, cx), card(t("Oprite"), t("Le pornești tu când ai nevoie"), false, cx)]
    }

    fn programs(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let focused = self.app_search.focus_handle(cx).is_focused(window);
        let search = components::field_frame(focused).mt(theme::s_8()).mb(theme::s_12()).child(self.app_search.clone()).into_any_element();
        let Some(all) = &self.apps else { return vec![search, Card::new().child(quiet(t("Mă uit…"))).into_any_element()] };
        let q = fold(self.app_search.read(cx).text().trim());
        let rows: Vec<AnyElement> = all
            .iter()
            .enumerate()
            .filter(|(_, a)| q.is_empty() || fold(&a.name).contains(&q))
            .map(|(i, a)| {
                let app = a.clone();
                let from_list = a.remove == smooth_core::removal::Remove::List;
                let button = Button::new(("remove", i), if from_list { t("Vezi în Windows") } else { t("Dezinstalează") }).key_stop().on_click(cx.listener(move |this, _, _, cx| {
                    if from_list {
                        util::open("ms-settings:appsfeatures");
                    } else {
                        this.ask = Some(Ask::Remove(app.clone()));
                        cx.notify();
                    }
                }));
                let game = if a.id.starts_with("steam:") { t("Joc din Steam") } else { "" };
                row(self.program_icon(&a.id), a.name.clone(), game, button).into_any_element()
            })
            .collect();
        let list = if rows.is_empty() { Card::new().child(quiet(t("Niciun program cu numele ăsta."))) } else { Card::new().children(rows) };
        vec![search, list.into_any_element()]
    }

    fn space(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.stats.disks.is_empty() {
            return vec![Card::new().mt(theme::s_8()).child(quiet(t("Mă uit…"))).into_any_element()];
        }
        let disks = self.stats.disks.iter().filter(|d| d.total > 0).map(|d| {
            #[expect(clippy::cast_precision_loss, reason = "a share of the whole")]
            let used = 1. - d.free as f32 / d.total as f32;
            let letter = d.letter;
            let title = if d.label.is_empty() { f("Discul {}:", &[&letter]) } else { format!("{} ({letter}:)", d.label) };
            div()
                .child(row(glyph(Icon::Drive), title, f("Liber {} din {}", &[&amount(d.free), &amount(d.total)]), div()
                    .flex()
                    .gap(theme::s_8())
                    .child(Button::new(SharedString::from(format!("weigh-{letter}")), t("Ce ocupă loc")).key_stop().on_click(cx.listener(move |this, _, _, cx| this.weigh(format!("{letter}:\\").into(), cx))))
                    .child(Button::new(SharedString::from(format!("open-{letter}")), t("Deschide")).key_stop().on_click(move |_, _, _| {
                        util::open(&format!("{letter}:\\"));
                    }))))
                .child(div().pl(theme::scaled_px(56.)).pr(theme::s_16()).pb(theme::s_16()).child(bar(used)))
        });
        let room = self.room;
        let said = |n: u64| room.map_or_else(|| t("Mă uit…").to_owned(), |_| if n < 1 << 20 { t("Aproape nimic").into() } else { amount(n) });
        let old = room.map_or(0, |r| r.temporary + r.reports);
        let clean = Card::new()
            .title(t("Fă loc"))
            .child(row(
                glyph(Icon::Bolt),
                t("Fișiere temporare"),
                f("{} · doar ce nu s-a mai atins de o săptămână", &[&said(old)]),
                Button::new("clean", if self.sweeping { t("Curăț…") } else { t("Curăță") }).disabled(self.sweeping || old == 0).key_stop().on_click(cx.listener(|this, _, _, cx| {
                    this.sweeping = true;
                    this.worker("sweep", || Msg::Swept(crate::clean::sweep()));
                    cx.notify();
                })),
            ))
            .child(row(
                glyph(Icon::Trash),
                t("Coșul de reciclare"),
                room.map_or_else(|| t("Mă uit…").to_owned(), |r| if r.binned == 0 { t("Gol").into() } else { f("{} · {} în el", &[&said(r.bin), &r.binned]) }),
                Button::new("bin", t("Golește")).disabled(room.is_none_or(|r| r.binned == 0)).key_stop().on_click(cx.listener(|this, _, _, cx| {
                    this.ask = Some(Ask::Bin);
                    cx.notify();
                })),
            ));
        let mut out = vec![Card::new().mt(theme::s_8()).children(disks.collect::<Vec<_>>()).into_any_element()];
        out.extend(self.heavy(cx));
        out.push(clean.into_any_element());
        out
    }

    fn energy(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![];
        let plan = |name: &str| match name {
            "Balanced" => (t("Echilibrat").to_owned(), t("Repede când e nevoie, liniștit în rest")),
            "High performance" => (t("Performanță").to_owned(), t("Consumă mai mult")),
            "Ultimate Performance" => (t("Performanță maximă").to_owned(), t("Cel mai rapid, consumă cel mai mult")),
            "Power saver" => (t("Economic").to_owned(), t("Mai lent, consumă puțin")),
            other => (other.to_owned(), ""),
        };
        let plans = self.plans.iter().enumerate().map(|(i, p)| {
            let ((name, about), id) = (plan(&p.name), p.id);
            choice(("plan", i), Icon::Power, name, about, p.active).on_click(cx.listener(move |this, _, _, cx| {
                power::set_plan(id);
                this.plans = power::plans();
                this.mode = power::mode();
                cx.notify();
            }))
        });
        out.push(Card::new().title(t("Cât de tare lucrează")).children(plans.collect::<Vec<_>>()).into_any_element());
        for (battery, title) in [(false, if self.rest[1].is_some() { t("Pauză, la priză") } else if romanian() { "Pauză" } else { "Sleep" }), (true, t("Pauză, pe baterie"))] {
            let Some(r) = self.rest[usize::from(battery)] else { continue };
            let choices = |now: u32, id: &'static str, cx: &mut Context<Self>, set: fn(&mut more::Rest, u32)| {
                let mut all = vec![5, 15, 30, 60, 0];
                if !all.contains(&now) {
                    all.insert(0, now);
                }
                all.into_iter().fold(Segmented::new(), |track, m| {
                    let name = match m {
                        0 => t("Niciodată").to_owned(),
                        60 => t("1 oră").to_owned(),
                        m if m > 60 && m % 60 == 0 => f("{} ore", &[&(m / 60)]),
                        m => format!("{m} min"),
                    };
                    track.child(pill(format!("{id}{battery}{m}"), name, m == now).on_click(cx.listener(move |this, _, _, cx| {
                        let mut next = r;
                        set(&mut next, m);
                        if more::set_rest(battery, next) {
                            this.rest[usize::from(battery)] = more::rest(battery);
                        } else {
                            this.say(t("Windows nu m-a lăsat să schimb asta."), cx);
                        }
                        cx.notify();
                    })))
                })
            };
            let card = Card::new()
                .title(title)
                .child(row(glyph(Icon::Monitor), t("Se stinge ecranul"), t("Dacă nu atingi nimic"), choices(r.screen, "screen", cx, |r, m| r.screen = m)))
                .child(row(glyph(Icon::Clock), t("Adoarme calculatorul"), t("Se oprește și ce lucrează în el"), choices(r.sleep, "sleep", cx, |r, m| r.sleep = m)));
            out.push(card.into_any_element());
        }
        out
    }

    fn calculator(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let text = self.calc.read(cx).text().to_owned();
        let result = calc::solve(&text).map(calc::show).unwrap_or_default();
        let focused = self.calc.focus_handle(cx).is_focused(window);
        let screen = div()
            .pt(theme::s_8())
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .child(components::field_frame(focused).child(self.calc.clone()))
            .child(theme::type_page_title(div()).h(theme::scaled_px(40.)).flex().items_center().justify_end().child(result));
        const KEYS: [[&str; 4]; 5] = [["C", "(", ")", "÷"], ["7", "8", "9", "×"], ["4", "5", "6", "-"], ["1", "2", "3", "+"], ["%", "0", ",", "="]];
        let keys = KEYS.iter().fold(div().flex().flex_col().gap(theme::s_8()), |all, line| {
            all.child(line.iter().fold(div().flex().gap(theme::s_8()), |r, key| {
                let key = if *key == "," && !romanian() { "." } else { *key };
                let equals = key == "=";
                r.child(
                    div()
                        .id(key)
                        .a11y_button(key)
                        .flex_1()
                        .h(theme::scaled_px(52.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme::r_8())
                        .cursor_pointer()
                        .text_size(theme::fs_15())
                        .when(equals, |d| d.bg(theme::signal()).text_color(theme::on_signal()).hover(|s| s.bg(theme::accent_hover())).active(|s| s.bg(theme::accent_pressed())))
                        .when(!equals, |d| d.bg(theme::card()).border_1().border_color(theme::line()).hover(|s| s.bg(theme::wash())).active(|s| s.bg(theme::wash_strong())))
                        .child(key)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            match key {
                                "=" => this.equals(cx),
                                "C" => this.calc.update(cx, |i, cx| i.set_text("", cx)),
                                k => this.calc.update(cx, |i, cx| {
                                    let mut t = i.text().to_owned();
                                    let at = i.selection();
                                    t.replace_range(at.clone(), k);
                                    i.set_text(t, cx);
                                    let end = at.start + k.len();
                                    i.select_range(end..end, cx);
                                }),
                            }
                            this.calc.focus_handle(cx).focus(window, cx);
                            cx.notify();
                        })),
                )
            }))
        });
        let past = self.past.iter().enumerate().map(|(i, (sum, v))| {
            let v = *v;
            div()
                .id(("past", i))
                .px(theme::s_16())
                .py(theme::s_8())
                .flex()
                .justify_between()
                .gap(theme::s_16())
                .cursor_pointer()
                .hover(|s| s.bg(theme::wash()))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(theme::text_muted()).child(sum.clone()))
                .child(calc::show(v))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.calc.update(cx, |i, cx| i.set_text(calc::plain(v), cx));
                    cx.notify();
                }))
        });
        let mut out = vec![screen.into_any_element(), keys.into_any_element()];
        if !self.past.is_empty() {
            out.push(Card::new().title(t("Calculele de până acum")).children(past.collect::<Vec<_>>()).into_any_element());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_does_not_mind_romanian_letters() {
        let names = |q: &str| hits(q).into_iter().map(|h| match h { Hit::Page(p) => p.name(), Hit::Windows(l) => l.name }).collect::<Vec<_>>();
        assert_eq!(names("întunecat"), ["Aspect"]);
        assert_eq!(names("CASTI"), ["Sunet", "Internet și Bluetooth"]);
        assert_eq!(names("parola"), ["Contul și parola"]);
        assert!(names("qwerty").is_empty());
        assert!(names(" ").is_empty());
    }

    #[test]
    fn outputs_have_the_names_people_know() {
        let of = |n: &str| { let o = output(n, false); (o.0, o.1) };
        assert_eq!(of("2 - 32M2C3500L (AMD High Definition Audio Device)"), ("32M2C3500L".into(), "Boxele ecranului"));
        assert_eq!(of("Speakers (Razer BlackShark V2 HS USB)"), ("Razer BlackShark V2 HS USB".into(), "Căști"));
        assert_eq!(of("Realtek Digital Output (Realtek USB Audio)"), ("Realtek Digital Output".into(), "Boxe"));
        assert_eq!(of("Boxe"), ("Boxe".into(), "Boxe"));
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!(amount(512 * 1024 * 1024), "512 MB");
        assert_eq!(amount(64 * 1024 * 1024 * 1024), "64 GB");
        assert_eq!(amount(3_650_722_202), "3,4 GB");
        assert_eq!(amount(2_000_000_000_000), "1,8 TB");
    }
}
