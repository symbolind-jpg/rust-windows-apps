//! Backup: keeps a copy of the folders that matter on another disk.
#![windows_subsystem = "windows"]

mod copy;
mod keep;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, IconButton, Segmented, segment};
use arke_ui::scrollbar::{self, ScrollbarDrag};
use arke_ui::theme::{self, UiFont as _};
use arke_ui::{keynav, motion};
use comun::files::{self, Ask, size_words};
use comun::{disk, f, t};
use copy::Meter;
use gpui::{AnyElement, App, Context, ExternalPaths, FocusHandle, KeyDownEvent, ScrollHandle, SharedString, Window, WindowControlArea, div, prelude::*, px, size, svg};
use keep::{Ended, Every, Lock, State};
use smooth_platform::util;

const TITLE: &str = "Backup";
const ID: &str = if cfg!(feature = "proba") { "CopiiProba" } else { "Copii" };

struct Backup {
    focus: FocusHandle,
    state: State,
    /// Where the copies are now, and the room left there.
    place: Option<PathBuf>,
    free: Option<u64>,
    /// The copy this window makes.
    meter: Option<Arc<Meter>>,
    /// The one made without a window.
    other: bool,
    failed: bool,
    scroll: ScrollHandle,
    bar: ScrollbarDrag,
    note: Option<SharedString>,
    note_at: usize,
}

impl Backup {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        let mut this = Self { focus: cx.focus_handle(), state: State::read(), place: None, free: None, meter: None, other: false, failed: false, scroll: ScrollHandle::new(), bar: ScrollbarDrag::default(), note: None, note_at: 0 };
        this.focus.focus(window, cx);
        this.look(cx);
        // The part without a window may copy meanwhile, and a disk may be put in.
        cx.spawn(async move |this, cx| {
            for n in 0_u32.. {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                let went = this.update(cx, |this, cx| {
                    if this.meter.is_some() {
                        cx.notify();
                    } else if n % 6 == 0 {
                        this.look(cx);
                    }
                });
                if went.is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    /// Asks the disks, away from the window: one that sleeps takes seconds to answer.
    fn look(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (state, place, free, other) = cx
                .background_executor()
                .spawn(async {
                    let s = State::read();
                    let place = s.place();
                    let free = place.as_deref().and_then(keep::free);
                    (s, place, free, Lock::is_taken("Lucru"))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if (&this.state, &this.place, this.free, this.other) != (&state, &place, free, other) {
                    (this.state, this.place, this.free, this.other) = (state, place, free, other);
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
            cx.background_executor().timer(Duration::from_secs(5)).await;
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

    fn change(&mut self, how: impl FnOnce(&mut State), cx: &mut Context<Self>) {
        match State::change(how) {
            Ok(s) => {
                self.state = s;
                self.look(cx);
            }
            Err(_) => self.say(t("Nu am putut ține minte alegerea."), cx),
        }
        cx.notify();
    }

    fn is_busy(&self) -> bool {
        self.meter.is_some() || self.other
    }

    fn add(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let to = self.state.to.as_deref().map(keep::home);
        let mut bad = false;
        let good: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| p.is_dir())
            .filter(|p| {
                let inside = to.as_ref().is_some_and(|t| copy::overlap(p, t));
                bad |= inside;
                !inside
            })
            .collect();
        if bad {
            self.say(t("Copiile nu pot sta în folderul care se copiază."), cx);
        }
        self.change(
            |s| {
                for p in good {
                    if !s.folders.contains(&p) {
                        s.folders.push(p);
                    }
                }
            },
            cx,
        );
    }

    fn ask_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = files::open(Ask { title: t("Ce folder copiez?").into(), folders: true, ..Ask::default() }, window, cx);
        cx.spawn(async move |this, cx| {
            let Some(p) = asked.await else { return };
            let _ = this.update(cx, |this, cx| this.add(p, cx));
        })
        .detach();
    }

    fn ask_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = files::open(Ask { title: t("Unde pun copiile?").into(), folders: true, ..Ask::default() }, window, cx);
        cx.spawn(async move |this, cx| {
            let Some(p) = asked.await.and_then(|p| p.into_iter().next()) else { return };
            let _ = this.update(cx, |this, cx| {
                if this.state.folders.iter().any(|f| copy::overlap(f, &keep::home(&p))) {
                    return this.say(t("Copiile nu pot sta în folderul care se copiază."), cx);
                }
                let volume = keep::volume(&p);
                this.change(
                    |s| {
                        if s.to.as_ref() != Some(&p) || s.volume != volume {
                            // Nothing was copied to this place yet.
                            (s.last, s.tried, s.full, s.failed) = (0, 0, false, 0);
                            s.names.clear();
                        }
                        (s.to, s.volume) = (Some(p), volume);
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    fn every(&mut self, every: Every, cx: &mut Context<Self>) {
        self.change(
            |s| {
                s.every = every;
                s.since = util::now();
            },
            cx,
        );
        keep::schedule(every != Every::Never);
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let meter = Arc::new(Meter::default());
        self.meter = Some(Arc::clone(&meter));
        self.failed = false;
        let (said, heard) = flume::bounded(1);
        // Folders inside folders inside folders need room.
        let _ = std::thread::Builder::new().stack_size(64 << 20).spawn(move || drop(said.send(keep::copy_now(&meter))));
        cx.spawn(async move |this, cx| {
            let ended = heard.recv_async().await.unwrap_or(Ended::Failed);
            let _ = this.update(cx, |this, cx| {
                this.meter = None;
                this.failed = matches!(ended, Ended::Failed);
                this.look(cx);
                let text = match ended {
                    Ended::Done(d) if d.stopped => t("Am oprit. Ce s-a copiat rămâne.").into(),
                    Ended::Done(d) if d.full => t("Pe discul de copii nu mai e loc.").into(),
                    Ended::Done(d) if d.copied == 0 && d.aside == 0 => t("Totul era deja copiat.").into(),
                    Ended::Done(d) => f("Gata: {} fișiere noi, {}.", &[&d.copied, &size_words(d.bytes)]),
                    Ended::NoDisk => t("Discul de copii nu e legat la calculator.").into(),
                    Ended::Busy => t("Se face deja o copie.").into(),
                    Ended::Failed => t("Nu am putut scrie pe discul de copii.").into(),
                };
                this.say(text, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "tab" if e.keystroke.modifiers.shift => keynav::prev(window, cx),
            "tab" => keynav::next(window, cx),
            _ => {}
        }
    }

    // ---- Drawing ----

    fn part(title: &'static str) -> gpui::Div {
        div().flex().flex_col().gap(theme::s_8()).child(div().text_color(theme::text_muted()).font_weight(theme::FW_STRONG).child(title))
    }

    fn row() -> gpui::Div {
        div().min_h(px(52.)).px(theme::s_16()).py(theme::s_8()).flex().items_center().gap(theme::s_12()).rounded(theme::r_12()).bg(theme::wash())
    }

    fn head(&self, cx: &Context<Self>) -> gpui::Div {
        let s = &self.state;
        let ready = !s.folders.is_empty() && s.to.is_some();
        let small = |text: SharedString| div().text_color(theme::text_muted()).child(text).into_any_element();
        let (title, mut lines): (SharedString, Vec<AnyElement>) = if let Some(m) = &self.meter {
            let now = m.now.lock().map(|n| n.clone()).unwrap_or_default();
            (t("Se face copia…").into(), vec![small(f("{} fișiere verificate, {} copiate, {}", &[&m.seen.load(Relaxed), &m.copied.load(Relaxed), &size_words(m.bytes.load(Relaxed))]).into()), div().text_size(theme::fs_12()).text_color(theme::text_subtle()).truncate().child(now).into_any_element()])
        } else if self.other {
            (t("Se face copia…").into(), vec![small(t("Lucrează singur, în fundal.").into())])
        } else if !ready {
            (t("Nicio copie încă").into(), vec![small(t("Alege ce se copiază și unde.").into())])
        } else if s.last == 0 {
            (t("Nicio copie încă").into(), vec![small(t("Totul e ales. Prima copie durează cel mai mult.").into())])
        } else {
            (f("Ultima copie: {}", &[&files::date(util::to_local(s.last))]).into(), vec![small(f("{} fișiere, din care {} noi atunci", &[&s.seen, &s.copied]).into())])
        };
        let warn = |text: SharedString| div().flex().items_center().gap(theme::s_8()).child(svg().path(Icon::Warning.path()).size(px(16.)).flex_none().text_color(theme::signal())).child(text).into_any_element();
        if !self.is_busy() && ready {
            if self.place.is_none() {
                lines.push(warn(t("Discul de copii nu e legat la calculator.").into()));
            } else if s.full {
                lines.push(warn(t("Pe discul de copii nu mai e loc.").into()));
            } else if self.failed {
                lines.push(warn(t("Nu am putut scrie pe discul de copii.").into()));
            }
            if s.failed > 0 && s.last > 0 {
                lines.push(warn(f("Nu am putut copia {}. Mai încerc data viitoare:", &[&s.failed]).into()));
                lines.extend(s.names.iter().take(5).map(|n| div().pl(theme::s_24()).text_size(theme::fs_12()).text_color(theme::text_muted()).truncate().child(n.display().to_string()).into_any_element()));
            }
        }
        let button = match &self.meter {
            Some(m) => {
                let m = Arc::clone(m);
                Button::new("stop", t("Oprește")).on_click(move |_, _, _| m.stop.store(true, Relaxed)).into_any_element()
            }
            None => Button::new("now", t("Fă copia acum")).variant(ButtonVariant::Primary).disabled(!ready || self.other || self.place.is_none()).on_click(cx.listener(|this, _, _, cx| this.start(cx))).into_any_element(),
        };
        div().flex().items_start().gap(theme::s_16()).child(div().flex_1().min_w_0().flex().flex_col().gap(theme::s_4()).child(theme::type_page_section(div()).child(title)).children(lines)).child(div().flex_none().child(button))
    }

    fn folders(&self, cx: &Context<Self>) -> gpui::Div {
        let ours = [disk::documents(), disk::desktop(), disk::pictures()];
        Self::part(t("Ce se copiază"))
            .children(self.state.folders.iter().enumerate().map(|(i, p)| {
                let gone = !p.is_dir();
                Self::row()
                    .child(files::art(&p.to_string_lossy(), true, false))
                    .child(div().flex_1().min_w_0().truncate().child(p.display().to_string()))
                    .when(gone, |d| d.child(div().text_color(theme::text_muted()).child(t("nu e aici acum"))))
                    .child(IconButton::new(("out", i), Icon::Close, t("Nu mai copia")).disabled(self.is_busy()).on_click(cx.listener(move |this, _, _, cx| {
                        this.change(|s| drop((i < s.folders.len()).then(|| s.folders.remove(i))), cx);
                        this.say(t("Nu se mai copiază. Copia de până acum rămâne."), cx);
                    })))
            }))
            .child(
                div()
                    .flex()
                    .gap(theme::s_8())
                    .child(Button::new("add", t("Adaugă un folder")).disabled(self.is_busy()).on_click(cx.listener(|this, _, window, cx| this.ask_folders(window, cx))))
                    .when(ours.iter().any(|o| !self.state.folders.contains(o)), |d| d.child(Button::new("ours", t("Documente, Desktop și Poze")).disabled(self.is_busy()).on_click(cx.listener(move |this, _, _, cx| this.add(ours.to_vec(), cx))))),
            )
    }

    fn place_part(&self, cx: &Context<Self>) -> gpui::Div {
        let same = |to: &Path| self.state.folders.iter().any(|f| f.components().next() == to.components().next());
        let choose = |text| Button::new("where", text).disabled(self.is_busy()).on_click(cx.listener(|this, _, window, cx| this.ask_place(window, cx)));
        let Some(to) = &self.state.to else {
            return Self::part(t("Unde")).child(div().flex().child(choose(t("Alege unde")))).child(div().text_color(theme::text_muted()).child(t("Cel mai bine pe alt disc: unul din calculator sau unul pe USB.")));
        };
        let here = self.place.clone().unwrap_or_else(|| to.clone());
        let home = keep::home(&here);
        Self::part(t("Unde"))
            .child(
                Self::row()
                    .child(svg().path(Icon::Drive.path()).size(px(20.)).flex_none().text_color(theme::text_muted()))
                    .child(div().flex_1().min_w_0().truncate().child(home.display().to_string()))
                    .children(self.free.map(|n| div().flex_none().text_color(theme::text_muted()).child(f("{} liberi", &[&size_words(n)]))))
                    .child(choose(t("Schimbă")))
                    .child(Button::new("see", t("Vezi copiile")).disabled(!home.exists()).on_click(move |_, _, _| {
                        util::open(&home.to_string_lossy());
                    })),
            )
            .when(same(&here), |d| d.child(div().text_color(theme::text_muted()).child(t("Unele foldere sunt pe același disc cu copiile. Dacă se strică discul, se pierd amândouă."))))
    }

    fn when_part(&self, cx: &Context<Self>) -> gpui::Div {
        let one = |id: &'static str, name: &'static str, every: Every| {
            let on = self.state.every == every;
            segment(div().id(id).a11y_toggle(name, on).h(theme::h_ctl_sm()).px(theme::s_12()).flex().items_center().cursor_pointer(), on, theme::text_muted()).child(name).on_click(cx.listener(move |this, _, _, cx| this.every(every, cx)))
        };
        Self::part(t("Când"))
            .child(div().flex().child(Segmented::new().child(one("day", t("În fiecare zi"), Every::Day)).child(one("week", t("O dată pe săptămână"), Every::Week)).child(one("never", t("Doar când apăs eu"), Every::Never))))
            .child(div().text_color(theme::text_muted()).child(t("Se copiază doar ce e nou. Ce schimbi sau ștergi rămâne în „Older versions”, pe zile: de aici nu se șterge nimic.")))
            .child(div().text_color(theme::text_muted()).child(t("Nu se copiază ce e doar în cloud, scurtăturile către alte foldere și ce își fac programele singure (node_modules, cache).")))
    }
}

impl Render for Backup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let page = div().p(theme::s_24()).flex().flex_col().gap(theme::s_24()).child(self.head(cx)).child(self.folders(cx)).child(self.place_part(cx)).child(self.when_part(cx));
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
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| {
                if !this.is_busy() {
                    this.add(p.paths().to_vec(), cx);
                }
            }))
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
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .mx(theme::paper_gap())
                    .mb(theme::paper_gap())
                    .bg(theme::paper())
                    .rounded(theme::r_paper())
                    .shadow(theme::elev_2())
                    .child(div().id("page").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(page))
                    .child(scrollbar::scrollbar(self.scroll.clone(), Rc::clone(&self.bar))),
            )
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(px(32.)).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).mx(theme::s_16()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("note", self.note_at),
                    0.,
                    motion::SLIDE,
                ))
            }))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--paza") {
        // As in the window: folders inside folders need room.
        let _ = std::thread::Builder::new().stack_size(64 << 20).spawn(keep::guard).map(std::thread::JoinHandle::join);
        return;
    }
    let me = comun::install::Program { id: ID, title: TITLE, was: &[], folder: "Copii", file: "copii.exe", about: "Ține o copie a folderelor importante pe alt disc", opens: None };
    if me.started_for_setup() {
        return;
    }
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        components::dialog::bind_keys(cx);
        arke_ui::text_input::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(820.), px(760.)), size(px(620.), px(420.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Backup::new(window, cx))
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
