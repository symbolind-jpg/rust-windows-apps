//! Fonts: the fonts of this computer, each shown in itself, and new ones put in from their files.
#![windows_subsystem = "windows"]

mod face;

use std::borrow::Cow;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, Dialog, DialogButtons, IconButton};
use arke_ui::scrollbar::{self, ScrollbarDrag};
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use arke_ui::{keynav, motion};
use comun::files::{self, Ask, Kind};
use comun::{f, menu, t};
use face::File;
use gpui::{AnyElement, App, Context, Entity, ExternalPaths, FocusHandle, Focusable as _, FontWeight, KeyDownEvent, MouseDownEvent, ScrollHandle, SharedString, UniformListScrollHandle, Window, WindowControlArea, div, prelude::*, px, size, uniform_list};
use smooth_platform::util;

const TITLE: &str = "Fonts";
const ID: &str = "Fonturi";
const ENDINGS: &[&str] = &["ttf", "otf", "ttc"];
const ROW: f32 = 76.;

enum Shown {
    All,
    One(SharedString),
    Files(Vec<(File, bool)>),
}

struct Fonts {
    focus: FocusHandle,
    round: FocusHandle,
    shown: Shown,
    names: Vec<SharedString>,
    /// Those that answer the search.
    rows: Vec<SharedString>,
    own: Vec<(String, PathBuf)>,
    search: Entity<TextInput>,
    sample: Entity<TextInput>,
    removing: bool,
    list: UniformListScrollHandle,
    list_bar: ScrollbarDrag,
    page: ScrollHandle,
    page_bar: ScrollbarDrag,
    note: Option<SharedString>,
    note_at: usize,
    menu: Option<menu::Menu<Self>>,
}

impl Fonts {
    fn new(open: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(t("Caută un font"), cx).key_stop());
        let sample = cx.new(|cx| TextInput::new(t("Scrie ceva de probă"), cx).key_stop());
        cx.subscribe(&search, |this, _, _: &InputEvent, cx| this.sift(cx)).detach();
        cx.subscribe(&sample, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        let mut this = Self {
            focus: cx.focus_handle(),
            round: cx.focus_handle(),
            shown: Shown::All,
            names: vec![],
            rows: vec![],
            own: vec![],
            search,
            sample,
            removing: false,
            list: UniformListScrollHandle::new(),
            list_bar: ScrollbarDrag::default(),
            page: ScrollHandle::new(),
            page_bar: ScrollbarDrag::default(),
            note: None,
            note_at: 0,
            menu: None,
        };
        std::thread::spawn(face::sweep);
        this.gather(cx);
        this.focus.focus(window, cx);
        if !open.is_empty() {
            this.open(open, cx);
        }
        this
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

    /// The fonts Windows has now. The ones starting with @ are for writing downwards.
    fn gather(&mut self, cx: &mut Context<Self>) {
        self.names = cx.text_system().all_font_names().into_iter().filter(|n| !n.starts_with(['@', '.'])).map(Into::into).collect();
        self.names.sort_by_cached_key(|n| n.to_lowercase());
        self.own = face::own();
        self.sift(cx);
    }

    fn sift(&mut self, cx: &mut Context<Self>) {
        let what = self.search.read(cx).text().trim().to_lowercase();
        self.rows = self.names.iter().filter(|n| n.to_lowercase().contains(&what)).cloned().collect();
        cx.notify();
    }

    fn open(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let (said, heard) = flume::bounded(1);
        std::thread::spawn(move || {
            let of = |p: PathBuf| if p.is_dir() { std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| ENDINGS.contains(&&*e.to_string_lossy().to_lowercase()))).collect() } else { vec![p] };
            let files: Vec<(File, bool)> = paths.into_iter().flat_map(of).take(300).filter_map(|p| face::open(&p)).map(|f| {
                let there = face::is_installed(&f);
                (f, there)
            }).collect();
            drop(said.send(files));
        });
        cx.spawn(async move |this, cx| {
            let files = heard.recv_async().await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if files.is_empty() {
                    return this.say(t("Asta nu e un fișier de font."), cx);
                }
                // To be drawn, they are lent to this window only.
                let _ = cx.text_system().add_fonts(files.iter().map(|f| Cow::Owned(f.0.bytes.clone())).collect());
                this.shown = Shown::Files(files);
                this.page.set_offset(gpui::Point::default());
                cx.notify();
            });
        })
        .detach();
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        let Shown::Files(files) = &mut self.shown else { return };
        let mut bad = 0;
        for (file, there) in files.iter_mut().filter(|f| !f.1) {
            *there = face::install(file).is_ok();
            bad += usize::from(!*there);
        }
        self.gather(cx);
        self.say(if bad == 0 { t("Gata. Fontul se vede acum în toate programele.") } else { t("Nu am putut instala tot.") }, cx);
    }

    /// The entries of this person's own fonts that belong to a family.
    fn mine(&self, family: &str) -> Vec<(String, PathBuf)> {
        let family = family.to_lowercase();
        // The longest family name an entry starts with is its own: "Arial Black" is not "Arial".
        let of = |entry: &str| {
            let entry = entry.to_lowercase();
            self.names.iter().map(|n| n.to_lowercase()).filter(|n| entry.strip_prefix(n.as_str()).is_some_and(|r| r.is_empty() || r.starts_with(' '))).max_by_key(String::len)
        };
        self.own.iter().filter(|(n, _)| of(n).as_deref() == Some(&family)).cloned().collect()
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.removing = false;
        self.focus.focus(window, cx);
        let Shown::One(name) = &self.shown else { return };
        let done = self.mine(name).iter().map(|(n, p)| face::remove(n, p)).filter(|d| !d).count() == 0;
        self.shown = Shown::All;
        self.gather(cx);
        self.say(if done { t("L-am scos. Fișierul e în coșul de gunoi.") } else { t("L-am scos. Un program îl folosește acum, așa că dispare după ce repornești calculatorul.") }, cx);
    }

    fn ask_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const KINDS: &[Kind] = &[("Fonturi", ENDINGS)];
        let asked = files::open(Ask { kinds: KINDS, many: true, ..Ask::default() }, window, cx);
        cx.spawn(async move |this, cx| {
            let Some(p) = asked.await.filter(|p| !p.is_empty()) else { return };
            let _ = this.update(cx, |this, cx| this.open(p, cx));
        })
        .detach();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = Shown::All;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if self.removing {
            match key {
                "escape" => {
                    self.removing = false;
                    self.focus.focus(window, cx);
                    cx.notify();
                }
                "enter" if self.round.is_focused(window) => self.remove(window, cx),
                "tab" if m.shift => keynav::prev(window, cx),
                "tab" => keynav::next(window, cx),
                _ => {}
            }
            return;
        }
        match key {
            "o" if m.control => self.ask_open(window, cx),
            "f" if m.control => {
                self.back(window, cx);
                self.search.focus_handle(cx).focus(window, cx);
            }
            "escape" | "browserback" => self.back(window, cx),
            "tab" if m.shift => keynav::prev(window, cx),
            "tab" => keynav::next(window, cx),
            _ => {}
        }
    }

    fn items(&self) -> Vec<menu::Item<Self>> {
        use menu::Item;
        let mut all = vec![];
        if let Shown::One(n) = &self.shown {
            let name = n.clone();
            all.push(Item::new(t("Copiază numele"), move |this: &mut Self, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(name.to_string()));
                this.say(t("Am copiat numele."), cx);
            }).icon(Icon::Copy));
        }
        all.push(Item::new(t("Deschide un font…"), |this: &mut Self, window, cx| this.ask_open(window, cx)).icon(Icon::Folder).keys("Ctrl+O"));
        all
    }

    // ---- Drawing ----

    fn words(&self, cx: &App) -> SharedString {
        let own = self.sample.read(cx).text().trim().to_owned();
        if own.is_empty() { t("Vulpea sare peste gard: ăâîșț 123").into() } else { own.into() }
    }

    fn draw_rows(&self, range: Range<usize>, me: &Entity<Self>, cx: &App) -> Vec<AnyElement> {
        let words = self.words(cx);
        self.rows[range.clone()]
            .iter()
            .zip(range)
            .map(|(n, i)| {
                let (me, name) = (me.clone(), n.clone());
                div()
                    .id(("font", i))
                    .a11y_button(n.clone())
                    .h(px(ROW))
                    .px(theme::s_12())
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(theme::s_4())
                    .rounded(theme::r_8())
                    .hover(|s| s.bg(theme::wash()))
                    .on_click(move |_, _, cx| {
                        me.update(cx, |this, cx| {
                            this.shown = Shown::One(name.clone());
                            this.page.set_offset(gpui::Point::default());
                            cx.notify();
                        });
                    })
                    .child(div().text_size(theme::fs_12()).text_color(theme::text_muted()).child(n.clone()))
                    .child(div().font_family(n.clone()).text_size(px(24.)).line_height(px(34.)).truncate().child(words.clone()))
                    .into_any_element()
            })
            .collect()
    }

    /// A font at many sizes.
    fn specimen(&self, family: &SharedString, weight: u16, italic: bool, cx: &App) -> gpui::Div {
        let words = self.words(cx);
        div()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .font_family(family.clone())
            .font_weight(FontWeight(f32::from(weight)))
            .when(italic, Styled::italic)
            .children(["ABCDEFGHIJKLMNOPQRSTUVWXYZ ĂÂÎȘȚ", "abcdefghijklmnopqrstuvwxyz ăâîșț", "0123456789 .,:;!?()[]&@#%€"].map(|l| div().text_size(px(20.)).line_height(px(28.)).child(l)))
            .children([14., 20., 32., 48., 72.].map(|s: f32| {
                div()
                    .flex()
                    .items_baseline()
                    .gap(theme::s_12())
                    .child(div().ui_font().font_weight(FontWeight::NORMAL).not_italic().w(px(24.)).flex_none().text_size(theme::fs_12()).text_color(theme::text_subtle()).child(s.to_string()))
                    .child(div().flex_1().min_w_0().text_size(px(s)).line_height(px((s * 1.35).round())).child(words.clone()))
            }))
    }

    fn body(&self, cx: &Context<Self>) -> AnyElement {
        let page = |inner: gpui::Div| {
            div()
                .relative()
                .size_full()
                .child(div().id("page").size_full().overflow_y_scroll().track_scroll(&self.page).child(inner.p(theme::s_24()).flex().flex_col().gap(theme::s_24())))
                .child(scrollbar::scrollbar(self.page.clone(), Rc::clone(&self.page_bar)))
                .into_any_element()
        };
        match &self.shown {
            Shown::All if self.rows.is_empty() => div().size_full().flex().items_center().justify_center().text_color(theme::text_muted()).child(t("Niciun font cu numele ăsta")).into_any_element(),
            Shown::All => {
                let e = cx.entity();
                let handle = self.list.0.borrow().base_handle.clone();
                div()
                    .relative()
                    .size_full()
                    .child(uniform_list("rows", self.rows.len(), move |range, _, cx| e.read(cx).draw_rows(range, &e, cx)).track_scroll(&self.list).size_full().p(theme::s_8()))
                    .child(scrollbar::scrollbar(handle, Rc::clone(&self.list_bar)))
                    .into_any_element()
            }
            Shown::One(name) => {
                let mine = !self.mine(name).is_empty();
                page(
                    div()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(theme::type_page_section(div()).child(name.clone()))
                                .when(mine, |d| {
                                    d.child(Button::new("remove", t("Scoate fontul")).on_click(cx.listener(|this, _, window, cx| {
                                        this.removing = true;
                                        this.round.focus(window, cx);
                                        cx.notify();
                                    })))
                                }),
                        )
                        .child(self.specimen(name, 400, false, cx))
                        .child(div().text_color(theme::text_muted()).child(t("Îngroșat")))
                        .child(div().font_family(name.clone()).font_weight(FontWeight::BOLD).text_size(px(32.)).line_height(px(44.)).child(self.words(cx)))
                        .child(div().text_color(theme::text_muted()).child(t("Înclinat")))
                        .child(div().font_family(name.clone()).italic().text_size(px(32.)).line_height(px(44.)).child(self.words(cx))),
                )
            }
            Shown::Files(files) => {
                let left = files.iter().filter(|f| !f.1).count();
                let title: SharedString = if files.len() == 1 { files[0].0.faces[0].full.clone().into() } else { f("{} fonturi", &[&files.len()]).into() };
                page(
                    div()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(theme::s_16())
                                .child(theme::type_page_section(div()).child(title))
                                .child(if left == 0 { div().text_color(theme::text_muted()).child(t("E instalat")).into_any_element() } else { Button::new("install", t("Instalează")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, _, cx| this.install(cx))).into_any_element() }),
                        )
                        // Many files are shown shortly, one of them fully.
                        .children(files.iter().flat_map(|(file, _)| &file.faces).take(120).map(|one| {
                            let family: SharedString = one.family.clone().into();
                            if files.len() > 1 {
                                return div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_size(theme::fs_12()).text_color(theme::text_muted()).child(one.full.clone()))
                                    .child(div().font_family(family).font_weight(FontWeight(f32::from(one.weight))).when(one.italic, Styled::italic).text_size(px(28.)).line_height(px(40.)).child(self.words(cx)));
                            }
                            div()
                                .flex()
                                .flex_col()
                                .gap(theme::s_16())
                                .child(div().text_color(theme::text_muted()).child(format!("{} · {}", f("{} semne", &[&one.letters]), if one.romanian { t("are literele românești") } else { t("nu are toate literele românești") })))
                                .child(self.specimen(&family, one.weight, one.italic, cx))
                        })),
                )
            }
        }
    }

    fn tool(id: &'static str, icon: Icon, text: &'static str, cx: &Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> IconButton {
        IconButton::new(id, icon, text).tooltip(move |_, cx| cx.new(|_| comun::Hint(text.into())).into()).on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
    }

    fn top(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let all = matches!(self.shown, Shown::All);
        div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .pl(if all { theme::s_16() } else { theme::s_8() })
            .pr(theme::s_8())
            .gap(theme::s_8())
            .when(!all, |d| d.child(Self::tool("back", Icon::ArrowLeft, t("Toate fonturile (Esc)"), cx, Self::back)))
            .child(div().id("drag").h_full().flex_1().min_w(px(40.)).flex().items_center().caption_area(WindowControlArea::Drag).child(div().font_weight(theme::FW_STRONG).truncate().child(TITLE)))
            .when(all, |d| d.child(div().w(px(200.)).child(components::field(&self.search, window, cx))))
            .child(div().w(px(240.)).child(components::field(&self.sample, window, cx)))
            .child(Self::tool("open", Icon::Folder, t("Deschide un font… (Ctrl+O)"), cx, Self::ask_open))
            .child(comun::caption_buttons(window))
            .into_any_element()
    }

    fn asked(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let Shown::One(name) = &self.shown else { return None };
        if !self.removing {
            return None;
        }
        let leave = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.removing = false;
            this.focus.focus(window, cx);
            cx.notify();
        };
        Some(
            Dialog::new("ask", f("Scoți fontul {}?", &[name]))
                .alert(true)
                .focus_scope(&self.round)
                .message(t("Documentele scrise cu el vor arăta altfel. Fișierul merge în coșul de gunoi."))
                .on_dismiss(cx.listener(move |this, _: &MouseDownEvent, window, cx| leave(this, window, cx)))
                .buttons(DialogButtons::new(Button::new("no", t("Renunță")).key_stop().on_click(cx.listener(move |this, _, window, cx| leave(this, window, cx))), Button::new("yes", t("Scoate fontul")).key_stop().on_click(cx.listener(|this, _, window, cx| this.remove(window, cx)))).danger(true))
                .into_any_element(),
        )
    }
}

impl Render for Fonts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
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
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| this.open(p.paths().to_vec(), cx)))
            .child(self.top(window, cx))
            .child(div().flex_1().min_h_0().overflow_hidden().mx(theme::paper_gap()).mb(theme::paper_gap()).bg(theme::paper()).rounded(theme::r_paper()).shadow(theme::elev_2()).child(self.body(cx)))
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(px(48.)).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).mx(theme::s_16()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("note", self.note_at),
                    0.,
                    motion::SLIDE,
                ))
            }))
            .children(self.asked(cx))
            .children(menu::draw(self.menu.as_ref(), |t| &mut t.menu, window, cx))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &[], folder: "Fonturi", file: "fonturi.exe", about: "Arată fonturile și instalează altele noi", opens: Some(comun::install::Opens { kind: "Font", extensions: ENDINGS }) };
    if me.started_for_setup() {
        return;
    }
    let open: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).map(|p| std::path::absolute(&p).unwrap_or(p)).collect();
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        components::dialog::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(900.), px(720.)), size(px(620.), px(420.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Fonts::new(open, window, cx))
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
