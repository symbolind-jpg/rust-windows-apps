//! What each page shows.

use std::cell::Cell;
use std::rc::Rc;

use arke_ui::a11y::A11yExt as _;
use arke_ui::assets::Icon;
use arke_ui::components::{self, Button, Card, IconButton, IconButtonSize, Segmented, Switch, segment};
use arke_ui::keynav::KeyStop as _;
use arke_ui::slider::slider;
use arke_ui::theme;
use gpui::{AnyElement, App, Context, Focusable as _, SharedString, Window, div, img, prelude::*, px, svg};
use smooth_platform::{audio, net, power, util};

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

const fn link(name: &'static str, about: &'static str, words: &'static str, icon: Icon, target: &'static str) -> Link {
    Link { name, about, words, icon, target }
}

const LINKS: [(&str, &[Link]); 3] = [
    (
        "Siguranță",
        &[
            link("Actualizări Windows", "Ce urmează să se instaleze", "update", Icon::Update, "ms-settings:windowsupdate"),
            link("Antivirus", "Securitatea Windows", "virus defender firewall", Icon::Lock, "windowsdefender:"),
            link("Contul și parola", "Cum intri în calculator", "pin user login", Icon::KfUser, "ms-settings:signinoptions"),
        ],
    ),
    (
        "Aparate",
        &[
            link("Adaugă o imprimantă", "O caută Windows-ul", "printer scanner", Icon::PageLine, "ms-settings:printers"),
            link("Tastatură și limbă", "Limbi de scris", "romana diacritice layout", Icon::Font, "ms-settings:regionlanguage"),
            link("Așezarea ecranelor", "Mărimea textului, ordinea lor", "monitor scalare", Icon::Dimensions, "ms-settings:display"),
        ],
    ),
    (
        "Restul",
        &[
            link("Cu ce se deschid fișierele", "Programul principal pentru poze, filme, PDF", "implicit default", Icon::OpenWith, "ms-settings:defaultapps"),
            link("Data și ora", "Fusul orar și ceasul", "ceas", Icon::Clock, "ms-settings:dateandtime"),
            link("Lumină de noapte", "Culori mai calde seara", "night light albastru", Icon::Sun, "ms-settings:nightlight"),
            link("Toate setările Windows", "Fereastra veche", "", Icon::Settings, "ms-settings:"),
        ],
    ),
];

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
    let links = LINKS.iter().flat_map(|g| g.1).filter(|l| has(&[l.name, l.about, l.words])).map(|l| Hit::Windows(*l));
    pages.chain(links).collect()
}

/// "3,4 GB", "512 MB".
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
    format!("{} {unit}", s.trim_end_matches(".0").replace('.', ","))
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
        return (screen.to_owned(), "Boxele ecranului", Icon::Monitor);
    }
    let ears = headphones || ["headphone", "headset", "earphone", "blackshark", "airpods", "buds"].iter().any(|w| lower.contains(w));
    let shown = if matches!(first, "Speakers" | "Headphones" | "Headset Earphone") && !device.is_empty() { device } else { first };
    if ears { (shown.to_owned(), "Căști", Icon::Headphones) } else { (shown.to_owned(), "Boxe", Icon::Volume) }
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
            Page::Hands => self.by_hand(cx),
            Page::Notes => self.notifying(cx),
            Page::Senses => self.sensing(cx),
            Page::Printers => self.printing(cx),
            Page::Startup => self.starting(cx),
            Page::Apps => self.programs(window, cx),
            Page::Space => self.space(cx),
            Page::Power => self.energy(cx),
            Page::Calc => self.calculator(window, cx),
            Page::More => LINKS.iter().map(|(title, links)| Card::new().title(*title).children(links.iter().map(|l| self.windows_row(*l, cx))).into_any_element()).collect(),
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
            return vec![Card::new().child(quiet("Nimic cu numele ăsta. Încearcă alt cuvânt.")).into_any_element()];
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
        let speed = |v: f64| format!("{:.1} MB/s", v / 1024. / 1024.).replace('.', ",");
        let feel = match s.cpu {
            c if c < 0.4 => "Se mișcă lejer",
            c if c < 0.8 => "Are de lucru",
            _ => "Trage tare",
        };
        let tiles = div()
            .pt(theme::s_8())
            .flex()
            .gap(theme::s_12())
            .child(tile("Procesor", if ready { percent(s.cpu) } else { "…".into() }, if ready { feel.into() } else { String::new() }, Some(s.cpu)))
            .child(tile("Memorie", if ready { percent(memory) } else { "…".into() }, if ready { format!("{} din {}", amount(s.mem_used), amount(s.mem_total)) } else { String::new() }, Some(memory)))
            .child(tile("Internet", speed(s.down), format!("primește; trimite {}", speed(s.up)), None));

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
            .child(theme::type_page_section(div()).child("Cine mănâncă cel mai mult"))
            .child(Segmented::new().child(order("by-memory", "Memorie", true)).child(order("by-cpu", "Procesor", false)));

        let rows: Vec<AnyElement> = self
            .working
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let (exe, name) = (w.exe.clone(), w.name.clone());
                let end: AnyElement = if w.kept {
                    div().w(theme::h_ctl_sm()).into_any_element()
                } else {
                    IconButton::new(("end", i), Icon::Close, format!("Închide {}", w.name))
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
        let list = if rows.is_empty() { Card::new().child(quiet("Mă uit…")) } else { Card::new().children(rows) };
        vec![tiles.into_any_element(), head.into_any_element(), list.into_any_element()]
    }

    fn sounds(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let s = &self.sound;
        if s.device.is_empty() && s.devices.is_empty() {
            return vec![Card::new().mt(theme::s_8()).child(quiet("Nu văd boxe sau căști legate la calculator.")).into_any_element()];
        }
        let mute = |id: SharedString, muted: bool, say: &'static str| IconButton::new(id, if muted { Icon::VolumeMuted } else { Icon::Volume }, say).size(IconButtonSize::Medium).quiet().key_stop();
        let all = row(
            glyph(Icon::Volume),
            "Volumul general",
            if s.muted { "E pe mut" } else { "" },
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(self.slide("volume", s.volume, cx, |this, v| {
                    this.sound.volume = v;
                    let _ = this.sound_tx.send(audio::Cmd::Volume(v));
                }))
                .child(number(percent(s.volume)).w(theme::scaled_px(48.)))
                .child(mute("mute".into(), s.muted, "Pune sau scoate de pe mut").on_click(cx.listener(|this, _, _, _| {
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
                let name = if p.exe.is_empty() { "Sunetele Windows".to_owned() } else { names::plain(&p.exe).map_or_else(|| win::about(&p.exe).unwrap_or_else(|| util::file_stem(&p.exe)), |n| n.0.to_owned()) };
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
                    .child(mute(format!("mute{i}").into(), muted, "Pune sau scoate programul de pe mut").on_click(cx.listener(move |this, _, _, _| {
                        let _ = this.sound_tx.send(audio::Cmd::SessionMute(toggled.clone(), !muted));
                    })));
                row(icon, name, if p.playing { "Se aude acum" } else { "" }, control).into_any_element()
            })
            .collect();
        let mut out = vec![Card::new().mt(theme::s_8()).child(all).into_any_element(), Card::new().title("Unde se aude").children(outputs).into_any_element()];
        if !sessions.is_empty() {
            out.push(Card::new().title("Fiecare program").children(sessions).into_any_element());
        }
        out
    }

    fn screens(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.displays
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let title = format!("Ecranul {}{}", i + 1, if d.primary { " (principal)" } else { "" });
                let mut card = Card::new().title(title).child(row(glyph(Icon::Monitor), format!("{} × {}", d.w, d.h), format!("Mărimea textului: {:.0}%", d.scale * 100.), Button::new(("place", i), "Mărimea textului").key_stop().on_click(|_, _, _| {
                    util::open("ms-settings:display");
                })));
                // The size it is made for, the few below it of the same shape, and the one it has.
                let shape = |s: &(u32, u32)| d.sizes.first().is_some_and(|f| s.0.abs_diff(s.1 * f.0 / f.1) < 24);
                let mut sizes: Vec<(u32, u32)> = d.sizes.iter().copied().filter(shape).take(4).collect();
                if !sizes.contains(&(d.w, d.h)) {
                    sizes.push((d.w, d.h));
                }
                if sizes.len() > 1 {
                    let track = sizes.into_iter().fold(Segmented::new(), |t, s| {
                        let (device, was, on) = (d.device.clone(), (d.w, d.h, d.hz), s == (d.w, d.h));
                        t.child(pill(format!("size{i}-{}", s.0), format!("{} × {}", s.0, s.1), on).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(hz) = win::rate_at(&device, s, was.2).filter(|_| !on) {
                                this.try_rate(device.clone(), was, (s.0, s.1, hz), cx);
                            }
                        })))
                    });
                    card = card.child(row(glyph(Icon::Dimensions), "Rezoluție", "Prima e cea mai clară", track));
                }
                if let Some(l) = self.light.iter().find(|l| l.monitor == d.id) {
                    let id = d.id;
                    let control = div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .child(self.slide(&format!("light{i}"), l.level, cx, move |this, v| {
                            if let Some(l) = this.light.iter_mut().find(|l| l.monitor == id) {
                                l.level = v;
                            }
                            let _ = this.light_tx.send(power::Cmd::Set(id, v));
                        }))
                        .child(number(percent(l.level)).w(theme::scaled_px(48.)));
                    card = card.child(row(glyph(Icon::Sun), "Luminozitate", "", control));
                }
                // Windows says 59 for the 59.94 that is sold as 60.
                let hz_now = if d.hz % 10 == 9 && d.rates.contains(&(d.hz + 1)) { d.hz + 1 } else { d.hz };
                // The rates people choose from; the odd ones in between (59, 119) are the same to the eye.
                let rates: Vec<u32> = d.rates.iter().copied().filter(|r| *r >= 60 && !d.rates.contains(&(r + 1)) || *r == hz_now).collect();
                let shown = rates.len().saturating_sub(5);
                let rates = rates.iter().enumerate().filter(|(n, r)| *n >= shown || **r == hz_now).map(|(_, r)| *r);
                let track = rates.fold(Segmented::new(), |t, hz| {
                    let (device, was) = (d.device.clone(), (d.w, d.h, d.hz));
                    t.child(
                        segment(div().id(SharedString::from(format!("hz{i}-{hz}"))).a11y_toggle(format!("{hz} Hz"), hz == hz_now).h(theme::h_ctl_sm()).px(theme::s_12()).flex().items_center().cursor_pointer(), hz == hz_now, theme::text_muted()).child(format!("{hz}")).on_click(cx.listener(move |this, _, _, cx| {
                            if hz != hz_now {
                                this.try_rate(device.clone(), was, (was.0, was.1, hz), cx);
                            }
                        })),
                    )
                });
                card.child(row(glyph(Icon::Refresh), "Cât de lin se mișcă", format!("Acum {} de imagini pe secundă (Hz)", hz_now), track)).into_any_element()
            })
            .collect()
    }

    fn network(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let n = &self.net;
        let state = if n.online { "Merge" } else { "Nu merge" };
        let how = if n.wireless { "Prin Wi-Fi" } else { "Prin cablu" };
        let name = if n.name.is_empty() { "Nicio legătură".to_owned() } else { n.name.clone() };
        let mut first = Card::new().mt(theme::s_8()).child(row(glyph(Icon::Globe), name, if n.name.is_empty() { "" } else { how }, div().text_color(if n.online { theme::text_muted() } else { theme::danger() }).child(state)));
        if let Some(on) = n.wifi {
            let e = cx.entity();
            first = first.child(row(
                glyph(Icon::Wifi),
                "Wi-Fi",
                if on { "Pornit" } else { "Oprit" },
                Switch::new("wifi", on).label("Wi-Fi").key_stop().on_toggle(move |on, _, cx| {
                    e.update(cx, |this, _| {
                        let _ = this.net_tx.send(net::Cmd::WifiPower(on));
                    });
                }),
            ));
            if on {
                // The ones it has the password of; the first time, Windows asks for it.
                for (i, w) in n.networks.iter().filter(|w| w.known || w.connected).enumerate() {
                    let (ssid, about) = (w.ssid.clone(), if w.connected { "Legat" } else if n.failed.as_ref() == Some(&w.ssid) { "N-a mers acum" } else { "Știu parola" });
                    let button = if w.connected {
                        div().into_any_element()
                    } else {
                        Button::new(("join", i), "Leagă-te").key_stop().on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.net_tx.send(net::Cmd::Connect(ssid.clone(), None));
                            this.say(format!("Mă leg la {ssid}…"), cx);
                        })).into_any_element()
                    };
                    first = first.child(row(glyph(Icon::Wifi), w.ssid.clone(), about, div().flex().items_center().gap(theme::s_12()).child(number(format!("{}%", w.signal))).child(button)));
                }
                first = first.child(row(glyph(Icon::Lock), "Alege altă rețea", "Se deschide lista Windows", Button::new("wifi-list", "Deschide").key_stop().on_click(|_, _, _| {
                    util::open("ms-availablenetworks:");
                })));
            }
        }
        let mut out = vec![first.into_any_element()];
        if let Some(on) = n.bluetooth {
            let e = cx.entity();
            let switch = Switch::new("bluetooth", on).label("Bluetooth").key_stop().on_toggle(move |on, _, cx| {
                e.update(cx, |this, _| {
                    let _ = this.net_tx.send(net::Cmd::BluetoothPower(on));
                });
            });
            let mut card = Card::new().title("Bluetooth").child(row(glyph(Icon::Bluetooth), "Bluetooth", if on { "Pornit" } else { "Oprit" }, switch));
            for d in &n.devices {
                let battery = d.battery.map(|b| format!("Baterie {b}%")).unwrap_or_default();
                card = card.child(row(glyph(Icon::Phone), d.name.clone(), battery, div().text_color(theme::text_muted()).child(if d.connected { "Legat" } else { "Nu e legat" })));
            }
            if on {
                card = card.child(row(glyph(Icon::Plus), "Leagă un aparat nou", "Căști, mouse, telefon", Button::new("pair", "Adaugă").key_stop().on_click(|_, _, _| {
                    util::open("ms-settings:bluetooth");
                })));
            }
            out.push(card.into_any_element());
        }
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
            .title("Culori")
            .child(row(glyph(Icon::Theme), "Programe întunecate", "Folderele, setările și programele care știu", self.look_switch("Programe întunecate", l.dark_apps, cx, |l, on| l.dark_apps = on)))
            .child(row(glyph(Icon::Window), "Bara întunecată", "Bara de jos și Start", self.look_switch("Bara întunecată", l.dark_windows, cx, |l, on| l.dark_windows = on)));
        let effects = Card::new()
            .title("Efecte")
            .child(row(glyph(Icon::Density), "Efect de sticlă", "Se vede puțin prin ferestre", self.look_switch("Efect de sticlă", l.glass, cx, |l, on| l.glass = on)))
            .child(row(glyph(Icon::Bolt), "Animații", "Ferestrele se mișcă lin când se deschid", self.look_switch("Animații", l.animations, cx, |l, on| l.animations = on)));
        let more = Card::new().title("Imaginea de fundal").child(row(glyph(Icon::Image), "Schimbă fundalul", "Alegi o poză din calculator", Button::new("wallpaper", "Alege").key_stop().on_click(cx.listener(|_, _, window, cx| {
            let asked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Pune-l pe fundal".into()) });
            cx.spawn_in(window, async move |this, cx| {
                if let Ok(Ok(Some(paths))) = asked.await
                    && let Some(p) = paths.into_iter().next()
                {
                    let _ = this.update(cx, |this, _| this.worker("wallpaper", move || Msg::Wallpaper(more::wallpaper(&p))));
                }
            })
            .detach();
        }))));
        vec![colours.into_any_element(), effects.into_any_element(), more.into_any_element()]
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

    fn by_hand(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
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
        let lines = [1u32, 3, 5, 10].into_iter().chain([h.lines].into_iter().filter(|l| ![1, 3, 5, 10].contains(l))).fold(Segmented::new(), |t, l| {
            // Windows says "one page" with the largest number there is.
            let name = if l > 100 { "O pagină".to_owned() } else { l.to_string() };
            t.child(pill(format!("lines{l}"), name, l == h.lines).on_click(cx.listener(move |this, _, _, cx| this.change_hands(|h| h.lines = l, cx))))
        });
        let speed = level(self, "pointer", h.speed.max(1).unsigned_abs() - 1, 19, cx, |h, v| h.speed = v.cast_signed() + 1);
        let repeat = level(self, "repeat", h.repeat, 31, cx, |h, v| h.repeat = v);
        let delay = level(self, "delay", 3 - h.delay.min(3), 3, cx, |h, v| h.delay = 3 - v.min(3));
        let mouse = Card::new()
            .title("Mouse")
            .child(row(glyph(Icon::Bolt), "Cât de repede merge săgeata", "", ends("Încet", speed, "Repede")))
            .child(row(glyph(Icon::ArrowUp), "Câte rânduri sare rotița", "", lines))
            .child(row(glyph(Icon::Dimensions), "Săgeata accelerează singură", "Oprit e mai exact, mai ales în jocuri", switch("Săgeata accelerează singură", h.quick, |h, on| h.quick = on)))
            .child(row(glyph(Icon::Grip), "Pentru stângaci", "Schimbă butoanele între ele", switch("Pentru stângaci", h.left_handed, |h, on| h.left_handed = on)));
        let keys = Card::new()
            .title("Tastatură")
            .description("Ce se întâmplă când ții o tastă apăsată")
            .child(row(glyph(Icon::Font), "Cât de repede se repetă litera", "", ends("Încet", repeat, "Repede")))
            .child(row(glyph(Icon::Clock), "Cât așteaptă până începe", "", ends("Mult", delay, "Puțin")));
        let other = Card::new().title("Limbi de scris").child(self.windows_row(link("Adaugă sau scoate o limbă", "Se deschide pagina Windows", "", Icon::Font, "ms-settings:regionlanguage"), cx));
        vec![mouse.into_any_element(), keys.into_any_element(), other.into_any_element()]
    }

    fn notifying(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let e = cx.entity();
        let all = row(
            glyph(Icon::Feedback),
            "Notificări",
            if self.toasts { "Programele te pot anunța" } else { "Nimeni nu te anunță de nimic" },
            Switch::new("toasts", self.toasts).label("Notificări").key_stop().on_toggle(move |on, _, cx| {
                e.update(cx, |this, cx| {
                    more::set_toasts(on);
                    this.toasts = more::toasts();
                    cx.notify();
                });
            }),
        );
        let mut out = vec![Card::new().mt(theme::s_8()).child(all).into_any_element()];
        let Some(senders) = &self.senders else {
            out.push(Card::new().child(quiet("Mă uit…")).into_any_element());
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
        out.push(Card::new().title("Cine are voie").children(rows).when(empty, |c| c.child(quiet("Niciun program nu te-a anunțat încă."))).into_any_element());
        out
    }

    fn sensing(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(all) = &self.senses else { return vec![Card::new().mt(theme::s_8()).child(quiet("Mă uit…")).into_any_element()] };
        const SAID: [(&str, &str); 3] = [("Microfon", "Cine te aude"), ("Cameră", "Cine te vede"), ("Locație", "Cine știe unde ești")];
        let now = util::local_now();
        all.iter()
            .enumerate()
            .map(|(s, (on, who))| {
                let (which, (title, about)) = (more::SENSES[s], SAID[s]);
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
                        -1 => "Folosit chiar acum".to_owned(),
                        0 => "Nefolosit".to_owned(),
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
                Card::new().title(title).child(row(glyph(icon), about, if *on { "Programele au voie" } else { "Nimeni nu are voie" }, general)).children(rows.collect::<Vec<_>>()).into_any_element()
            })
            .collect()
    }

    fn printing(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(all) = &self.printers else { return vec![Card::new().mt(theme::s_8()).child(quiet("Mă uit…")).into_any_element()] };
        let rows: Vec<AnyElement> = all
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (one, two) = (p.name.clone(), p.name.clone());
                let (name, about) = match p.name.as_str() {
                    "Microsoft Print to PDF" => ("Salvează ca PDF", "Nu e o imprimantă, face un fișier"),
                    "Fax" => ("Fax", ""),
                    n if n.starts_with("OneNote") => (n, "Trimite paginile în OneNote"),
                    n => (n, ""),
                };
                let about = if p.main { "Aici se tipărește de obicei" } else { about };
                let buttons = div()
                    .flex()
                    .gap(theme::s_8())
                    .child(Button::new(("queue", i), "Ce așteaptă").key_stop().on_click(move |_, _, _| more::queue(&one)))
                    .when(!p.main, |d| {
                        d.child(Button::new(("main", i), "Fă-o principală").key_stop().on_click(cx.listener(move |this, _, _, cx| {
                            if more::set_printer(&two) {
                                this.printers = Some(more::printers());
                            } else {
                                this.say("Windows nu m-a lăsat să schimb asta.", cx);
                            }
                            cx.notify();
                        })))
                    });
                row(glyph(Icon::PageLine), name.to_owned(), about, buttons).into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        let list = Card::new().mt(theme::s_8()).children(rows).when(empty, |c| c.child(quiet("Nicio imprimantă.")));
        let add = Card::new().mt(theme::s_12()).child(self.windows_row(link("Adaugă o imprimantă", "O caută Windows-ul", "", Icon::Plus, "ms-settings:printers"), cx));
        vec![list.into_any_element(), add.into_any_element()]
    }

    fn starting(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(all) = &self.startups else { return vec![Card::new().mt(theme::s_8()).child(quiet("Mă uit…")).into_any_element()] };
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
                                this.say("Windows nu m-a lăsat să schimb asta.", cx);
                            }
                            cx.notify();
                        });
                    });
                    let about = if s.locked() { "Se schimbă doar ca administrator, din Task Manager" } else { "" };
                    row(self.program_icon(&s.icon), s.name.clone(), about, switch).into_any_element()
                })
                .collect();
            let empty = rows.is_empty();
            Card::new().title(title).description(about).children(rows).when(empty, |c| c.child(quiet("Niciunul."))).into_any_element()
        };
        vec![card("Pornesc singure cu Windows", "Cu cât sunt mai puține, cu atât pornește mai repede calculatorul", true, cx), card("Oprite", "Le pornești tu când ai nevoie", false, cx)]
    }

    fn programs(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let focused = self.app_search.focus_handle(cx).is_focused(window);
        let search = components::field_frame(focused).mt(theme::s_8()).mb(theme::s_12()).child(self.app_search.clone()).into_any_element();
        let Some(all) = &self.apps else { return vec![search, Card::new().child(quiet("Mă uit…")).into_any_element()] };
        let q = fold(self.app_search.read(cx).text().trim());
        let rows: Vec<AnyElement> = all
            .iter()
            .enumerate()
            .filter(|(_, a)| q.is_empty() || fold(&a.name).contains(&q))
            .map(|(i, a)| {
                let app = a.clone();
                let from_list = a.remove == smooth_core::removal::Remove::List;
                let button = Button::new(("remove", i), if from_list { "Vezi în Windows" } else { "Dezinstalează" }).key_stop().on_click(cx.listener(move |this, _, _, cx| {
                    if from_list {
                        util::open("ms-settings:appsfeatures");
                    } else {
                        this.ask = Some(Ask::Remove(app.clone()));
                        cx.notify();
                    }
                }));
                let game = if a.id.starts_with("steam:") { "Joc din Steam" } else { "" };
                row(self.program_icon(&a.id), a.name.clone(), game, button).into_any_element()
            })
            .collect();
        let list = if rows.is_empty() { Card::new().child(quiet("Niciun program cu numele ăsta.")) } else { Card::new().children(rows) };
        vec![search, list.into_any_element()]
    }

    fn space(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.stats.disks.is_empty() {
            return vec![Card::new().mt(theme::s_8()).child(quiet("Mă uit…")).into_any_element()];
        }
        let disks = self.stats.disks.iter().filter(|d| d.total > 0).map(|d| {
            #[expect(clippy::cast_precision_loss, reason = "a share of the whole")]
            let used = 1. - d.free as f32 / d.total as f32;
            let letter = d.letter;
            let title = if d.label.is_empty() { format!("Discul {letter}:") } else { format!("{} ({letter}:)", d.label) };
            div()
                .child(row(glyph(Icon::Drive), title, format!("Liber {} din {}", amount(d.free), amount(d.total)), Button::new(SharedString::from(format!("open-{letter}")), "Deschide").key_stop().on_click(move |_, _, _| {
                    util::open(&format!("{letter}:\\"));
                })))
                .child(div().pl(theme::scaled_px(56.)).pr(theme::s_16()).pb(theme::s_16()).child(bar(used)))
        });
        let room = self.room;
        let said = |n: u64| room.map_or_else(|| "Mă uit…".to_owned(), |_| if n < 1 << 20 { "Aproape nimic".into() } else { amount(n) });
        let old = room.map_or(0, |r| r.temporary + r.reports);
        let clean = Card::new()
            .title("Fă loc")
            .child(row(
                glyph(Icon::Bolt),
                "Fișiere temporare",
                format!("{} · doar ce nu s-a mai atins de o săptămână", said(old)),
                Button::new("clean", if self.sweeping { "Curăț…" } else { "Curăță" }).disabled(self.sweeping || old == 0).key_stop().on_click(cx.listener(|this, _, _, cx| {
                    this.sweeping = true;
                    this.worker("sweep", || Msg::Swept(crate::clean::sweep()));
                    cx.notify();
                })),
            ))
            .child(row(
                glyph(Icon::Trash),
                "Coșul de reciclare",
                room.map_or_else(|| "Mă uit…".to_owned(), |r| if r.binned == 0 { "Gol".into() } else { format!("{} · {} în el", said(r.bin), r.binned) }),
                Button::new("bin", "Golește").disabled(room.is_none_or(|r| r.binned == 0)).key_stop().on_click(cx.listener(|this, _, _, cx| {
                    this.ask = Some(Ask::Bin);
                    cx.notify();
                })),
            ));
        vec![Card::new().mt(theme::s_8()).children(disks.collect::<Vec<_>>()).into_any_element(), clean.into_any_element()]
    }

    fn energy(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![];
        let plan = |name: &str| match name {
            "Balanced" => ("Echilibrat".to_owned(), "Repede când e nevoie, liniștit în rest"),
            "High performance" => ("Performanță".to_owned(), "Consumă mai mult"),
            "Ultimate Performance" => ("Performanță maximă".to_owned(), "Cel mai rapid, consumă cel mai mult"),
            "Power saver" => ("Economic".to_owned(), "Mai lent, consumă puțin"),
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
        out.push(Card::new().title("Cât de tare lucrează").children(plans.collect::<Vec<_>>()).into_any_element());
        for (battery, title) in [(false, if self.rest[1].is_some() { "Pauză, la priză" } else { "Pauză" }), (true, "Pauză, pe baterie")] {
            let Some(r) = self.rest[usize::from(battery)] else { continue };
            let choices = |now: u32, id: &'static str, cx: &mut Context<Self>, set: fn(&mut more::Rest, u32)| {
                let mut all = vec![5, 15, 30, 60, 0];
                if !all.contains(&now) {
                    all.insert(0, now);
                }
                all.into_iter().fold(Segmented::new(), |t, m| {
                    let name = match m {
                        0 => "Niciodată".to_owned(),
                        60 => "1 oră".to_owned(),
                        m if m > 60 && m % 60 == 0 => format!("{} ore", m / 60),
                        m => format!("{m} min"),
                    };
                    t.child(pill(format!("{id}{battery}{m}"), name, m == now).on_click(cx.listener(move |this, _, _, cx| {
                        let mut next = r;
                        set(&mut next, m);
                        if more::set_rest(battery, next) {
                            this.rest[usize::from(battery)] = more::rest(battery);
                        } else {
                            this.say("Windows nu m-a lăsat să schimb asta.", cx);
                        }
                        cx.notify();
                    })))
                })
            };
            let card = Card::new()
                .title(title)
                .child(row(glyph(Icon::Monitor), "Se stinge ecranul", "Dacă nu atingi nimic", choices(r.screen, "screen", cx, |r, m| r.screen = m)))
                .child(row(glyph(Icon::Clock), "Adoarme calculatorul", "Se oprește și ce lucrează în el", choices(r.sleep, "sleep", cx, |r, m| r.sleep = m)));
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
                let key = *key;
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
            out.push(Card::new().title("Calculele de până acum").children(past.collect::<Vec<_>>()).into_any_element());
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
