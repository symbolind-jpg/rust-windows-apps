//! Camera: photos and films from the camera, in Arke's design.
#![windows_subsystem = "windows"]

mod eye;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, IconButton, Segmented};
use arke_ui::keynav;
use arke_ui::motion;
use arke_ui::theme::{self, UiFont as _};
use comun::{f, t};
use comun::menu;
use gpui::{App, Context, FocusHandle, KeyDownEvent, ObjectFit, RenderImage, SharedString, Window, WindowControlArea, div, img, prelude::*, px, size};
use smooth_platform::util;

use eye::{Do, Eye};

const TITLE: &str = "Camera";
const ID: &str = "Vizor";

struct Finder {
    menu: Option<menu::Menu<Self>>,
    focus: FocusHandle,
    eye: Eye,
    picture: Option<Arc<RenderImage>>,
    /// What the window last said about the camera.
    told: (bool, Option<&'static str>),
    films: bool,
    /// Three seconds first.
    waits: bool,
    until: Option<Instant>,
    flash: usize,
    last: Option<PathBuf>,
    note: Option<SharedString>,
    note_at: usize,
}

/// Where Windows' own camera kept them, if it was ever used.
fn dir() -> PathBuf {
    let (old, new) = (comun::disk::pictures().join("Camera Roll"), comun::disk::ours(&comun::disk::pictures(), "Cameră"));
    if old.is_dir() && !new.is_dir() { old } else { new }
}

impl Finder {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        let me = cx.weak_entity();
        // Closing in the middle of a film keeps it.
        window.on_window_should_close(cx, move |_, cx| {
            let _ = me.update(cx, |this, _| this.eye.finish());
            true
        });
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                if this.update_in(cx, Self::look).is_err() {
                    return;
                }
            }
        })
        .detach();
        let this = Self { focus: cx.focus_handle(), eye: Eye::start(), picture: None, told: (false, None), films: false, waits: false, until: None, flash: 0, last: None, note: None, note_at: 0, menu: None };
        this.focus.focus(window, cx);
        this
    }

    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut n = self.eye.now();
        let (seen, made, error, films) = (n.seen.take(), n.made.take(), n.error.take(), n.films.is_some());
        let told = (n.looked, n.blind);
        drop(n);
        if let Some(s) = seen
            && let Some(p) = image::RgbaImage::from_raw(s.w, s.h, s.bgra)
        {
            let new = Arc::new(RenderImage::new(vec![image::Frame::new(p)]));
            if let Some(old) = self.picture.replace(new) {
                let _ = window.drop_image(old);
            }
            cx.notify();
        }
        if told != self.told {
            self.told = told;
            if told.1.is_some() {
                self.picture = None;
            }
            cx.notify();
        }
        if films {
            cx.notify();
        }
        if let Some(e) = error {
            self.say(e, cx);
        }
        if let Some(f) = made {
            self.say(if f.extension().is_some_and(|e| e == "mp4") { t("Filmul e gata") } else { t("Poza e gata") }, cx);
            self.last = Some(f);
        }
        if let Some(t) = self.until {
            cx.notify();
            if Instant::now() >= t {
                self.until = None;
                self.take(cx);
            }
        }
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        self.note_at += 1;
        let turn = self.note_at;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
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

    fn press(&mut self, cx: &mut Context<Self>) {
        if self.eye.now().films.is_some() {
            return self.eye.ask(Do::Stop);
        }
        if self.until.take().is_some() || self.picture.is_none() {
            return cx.notify();
        }
        if self.waits {
            self.until = Some(Instant::now() + Duration::from_secs(3));
            return cx.notify();
        }
        self.take(cx);
    }

    /// What the round button does now.
    fn does(&self, films: bool) -> SharedString {
        if films {
            t("Oprește filmul").into()
        } else if self.films {
            f("Filmează{}", &[&""]).into()
        } else {
            t("Fă o poză").into()
        }
    }

    fn take(&mut self, cx: &mut Context<Self>) {
        let to = dir();
        let (name, ext) = if self.films { (t("Film"), "mp4") } else { (t("Poză"), "jpg") };
        let file = comun::disk::free(&to, &format!("{name} {}", comun::day::stamp(util::local_now())), ext);
        if std::fs::create_dir_all(&to).and_then(|()| std::fs::write(&file, [])).is_err() {
            return self.say(t("Nu pot scrie în folderul cu poze."), cx);
        }
        self.eye.ask(if self.films { Do::Film(file) } else { Do::Photo(file) });
        self.flash += usize::from(!self.films);
        cx.notify();
    }

    /// The menu of the right button.
    fn items(&self) -> Vec<menu::Item<Self>> {
        use menu::Item;
        let n = self.eye.now();
        let (films, many, at, blind) = (n.films.is_some(), n.cameras.len() > 1, n.at, n.blind.is_some());
        drop(n);
        let mut all = vec![
            Item::new(self.does(films), |this: &mut Self, _, cx| this.press(cx)).icon(Icon::Camera).keys(t("Spațiu")).can(!blind),
            Item::new(t("După 3 secunde"), |this: &mut Self, _, cx| {
                this.waits = !this.waits;
                cx.notify();
            })
            .icon(Icon::Clock)
            .on(self.waits),
        ];
        if many {
            all.push(Item::new(t("Altă cameră"), move |this: &mut Self, _, _| this.eye.ask(Do::Look(at + 1))).icon(Icon::Refresh));
        }
        if blind {
            all.push(Item::new(t("Mai caută"), |this: &mut Self, _, _| this.eye.ask(Do::Look(0))).icon(Icon::Refresh));
        }
        all.push(Item::line());
        if let Some(last) = &self.last {
            let open = last.clone();
            all.push(
                Item::new(t("Deschide ultima"), move |_: &mut Self, _, _| {
                    util::open(&open.to_string_lossy());
                })
                .icon(Icon::Image),
            );
            all.extend(menu::file_items(last, |this: &mut Self, text, cx| this.say(text, cx)));
            all.push(Item::line());
        }
        all.push(
            Item::new(t("Deschide folderul"), |_: &mut Self, _, _| {
                let d = dir();
                let _ = std::fs::create_dir_all(&d);
                util::open(&d.to_string_lossy());
            })
            .icon(Icon::Folder),
        );
        all
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "tab" if e.keystroke.modifiers.shift => keynav::prev(window, cx),
            "tab" => keynav::next(window, cx),
            "space" | "enter" if self.focus.is_focused(window) && !e.is_held => self.press(cx),
            "escape" => {
                self.until = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let n = self.eye.now();
        let (films, many) = (n.films.map(|t| t.elapsed().as_secs()), n.cameras.len() > 1);
        let (at, blind) = (n.at, n.blind.is_some());
        drop(n);
        let hint = |text: &'static str| move |_: &mut Window, cx: &mut App| gpui::AnyView::from(cx.new(|_| comun::Hint(text.into())));
        let mut kinds = Segmented::new().into_div();
        // The empty places set them apart from the same words of the program that films the screen.
        for (label, on) in [(t("Poză").to_owned(), false), (f("Film{}", &[&""]), true)] {
            kinds = kinds.child(components::segment(div().id(("kind", usize::from(on))).a11y_toggle(label.clone(), self.films == on), self.films == on, theme::text_muted()).h(theme::h_ctl()).px(theme::s_16()).flex().items_center().cursor_pointer().child(label).on_click(cx.listener(move |this, _, _, cx| {
                if this.eye.now().films.is_none() {
                    this.films = on;
                    cx.notify();
                }
            })));
        }
        let red = theme::danger();
        let shutter = div()
            .id("shutter")
            .a11y_button(self.does(films.is_some()))
            .size(px(60.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(theme::R_FULL)
            .border_2()
            .border_color(theme::line_strong())
            .when(blind, |d| d.opacity(0.4))
            .when(!blind, |d| d.cursor_pointer().hover(|s| s.bg(theme::wash())))
            .child(match (films.is_some(), self.films) {
                (true, _) => div().size(px(22.)).rounded(px(6.)).bg(red),
                (_, true) => div().size(px(46.)).rounded(theme::R_FULL).bg(red),
                _ => div().size(px(46.)).rounded(theme::R_FULL).bg(theme::text()),
            })
            .on_click(cx.listener(|this, _, _, cx| this.press(cx)));
        let last = self.last.clone();
        div()
            .flex_none()
            .px(theme::s_16())
            .py(theme::s_12())
            .flex()
            .items_center()
            .child(div().flex_1().flex().items_center().gap(theme::s_12()).child(kinds).children(films.map(|s| div().text_color(red).child(format!("{:02}:{:02}", s / 60, s % 60)))))
            .child(shutter)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .gap(theme::s_4())
                    .child(IconButton::new("waits", Icon::Clock, t("După 3 secunde")).selected(self.waits).tooltip(hint(t("După 3 secunde"))).on_click(cx.listener(|this, _, _, cx| {
                        this.waits = !this.waits;
                        cx.notify();
                    })))
                    .when(many, |d| d.child(IconButton::new("other", Icon::Refresh, t("Altă cameră")).tooltip(hint(t("Altă cameră"))).on_click(cx.listener(move |this, _, _, _| this.eye.ask(Do::Look(at + 1))))))
                    .when(blind, |d| d.child(IconButton::new("again", Icon::Refresh, t("Mai caută")).tooltip(hint(t("Mai caută"))).on_click(cx.listener(|this, _, _, _| this.eye.ask(Do::Look(0))))))
                    .children(last.map(|f| IconButton::new("last", Icon::Image, t("Deschide ultima")).tooltip(hint(t("Deschide ultima"))).on_click(move |_, _, _| {
                        util::open(&f.to_string_lossy());
                    })))
                    .child(IconButton::new("folder", Icon::Folder, t("Toate")).tooltip(hint(t("Toate"))).on_click(|_, _, _| {
                        let d = dir();
                        let _ = std::fs::create_dir_all(&d);
                        util::open(&d.to_string_lossy());
                    })),
            )
    }
}

impl Render for Finder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let n = self.eye.now();
        let (blind, looked) = (n.blind, n.looked);
        drop(n);
        let view = match (&self.picture, blind) {
            (Some(p), None) => img(gpui::ImageSource::Render(Arc::clone(p))).size_full().object_fit(ObjectFit::Contain).into_any_element(),
            _ => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(theme::s_12())
                .child(gpui::svg().path(Icon::Camera.path()).size(px(40.)).text_color(theme::text_disabled()))
                .child(div().px(theme::s_24()).text_center().text_color(theme::text_muted()).child(blind.unwrap_or(if looked { t("Pornesc camera...") } else { t("Caut camera...") })))
                .into_any_element(),
        };
        let left = self.until.map(|t| t.saturating_duration_since(Instant::now()).as_secs() + 1);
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
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .child(view)
                            .children(left.map(|s| div().absolute().inset_0().flex().items_center().justify_center().text_size(px(120.)).font_weight(gpui::FontWeight::LIGHT).text_color(gpui::white()).child(s.to_string()))),
                    )
                    .child(self.bar(cx)),
            )
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(px(110.)).left_0().right_0().flex().justify_center().child(motion::appear(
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
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Vizor - Cameră", "Vizor"], folder: "Vizor", file: "vizor.exe", about: "Camera: poze și filme", opens: None };
    if me.started_for_setup() || comun::show_running(TITLE) {
        return;
    }
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(900.), px(680.)), size(px(520.), px(420.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Finder::new(window, cx))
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
