//! PDF: reads PDFs, marks them, signs them, fills them in, prints them.
#![windows_subsystem = "windows"]

mod draw;
mod panels;
mod tools;
mod view;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, IconButton};
use arke_ui::motion;
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use comun::files::Ask as Files;
use comun::{f, t};
use foi::edit::{How, Past, State};
use foi::layout::{Column, GAP};
use foi::pages::{self, Bytes, Desk, Draw, Job, Letters, PRINT, Said, Spot, Want};
use foi::read::{self, Info};
use foi::text::Text;
use foi::write::{self, Added};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, ExternalPaths, FocusHandle, Focusable as _, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, ScrollEvent, SharedString,
    UniformListScrollHandle, Window, WindowControlArea, canvas, div, prelude::*, px, size,
};
use smooth_platform::util;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use panels::{Printing, Signing};
use tools::{Hold, Over, Sign, Tool, Typing, What};
use view::{Chosen, Found, Sharp};

const TITLE: &str = "PDF";
/// Of the files opened and saved.
const PDFS: &[comun::files::Kind] = &[("PDF", &["pdf"])];
/// What pages can be added from.
const ADDED: &[comun::files::Kind] = &[("PDF-uri și poze", &["pdf", "jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "heic", "heif", "avif", "jxl", "jfif"])];
const ID: &str = "PdfurileMele";
const KEY: &str = r"Software\PdfurileMele";
/// The page each file was left at.
const PLACES: &str = r"Software\PdfurileMele\Locuri";
const SMALL: u32 = 220;
/// A page is drawn again this long after the zoom rests.
const REST: Duration = Duration::from_millis(120);
/// The room the tools take at the bottom.
const TOOLS: f32 = 76.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    Width,
    Page,
    Free,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    None,
    Pages,
    Contents,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Sign,
    Print,
    About,
}

#[derive(Clone)]
enum Ask {
    /// There are changes; what is opened next, or nothing when the window closes.
    Leave(Option<PathBuf>),
}

struct Pdfs {
    focus: FocusHandle,
    path: Option<PathBuf>,
    round: u64,
    desk: Option<Arc<Desk<Draw>>>,
    letters: Option<Arc<Desk<Letters>>>,
    jobs: Option<Arc<Desk<Vec<Job>>>>,
    answers: flume::Sender<(u64, Said)>,
    /// The pages of the file itself, then those shown now.
    base: Vec<(f32, f32)>,
    sizes: Vec<(f32, f32)>,
    column: Column,
    fit: Fit,
    zoom: f32,
    x: f32,
    y: f32,
    /// Where the pages are drawn, as measured on the last frame.
    room: Rc<Cell<Bounds<Pixels>>>,
    seen: (f32, f32),
    sharp: HashMap<u32, Sharp>,
    small: HashMap<u32, (u64, Arc<RenderImage>)>,
    small_wanted: Rc<Cell<(usize, usize)>>,
    asked: Vec<Want>,
    zoomed: usize,
    side: Side,
    /// The page the list was last scrolled to.
    listed: Option<usize>,
    list_scroll: UniformListScrollHandle,
    items_scroll: UniformListScrollHandle,

    state: State,
    past: Past,
    /// The change that is in the file on the disk.
    saved: u32,
    written: Option<SystemTime>,
    info: Option<Arc<Info>>,
    /// It can only be read.
    fixed: bool,
    signed_told: bool,
    /// As opened, and as it is now with the changes on.
    bytes: Option<Bytes>,
    now: Option<Bytes>,
    password_used: Option<String>,
    added: Vec<Arc<Added>>,
    last_mark: u32,
    last_leaf: u32,
    /// The changes as numbered for drawing, and what each was made of.
    version: u32,
    versions: HashMap<u32, State>,
    drawn: State,
    drawn_version: u32,

    texts: HashMap<Spot, Arc<Text>>,
    read_asked: Vec<Spot>,
    chosen: Option<Chosen>,
    found: Found,
    finding: bool,

    tool: Tool,
    inks: [usize; 4],
    pen: f64,
    letters_size: f64,
    hold: Option<Hold>,
    pressed: Point<Pixels>,
    pointer: Point<Pixels>,
    over: Over,
    /// The mark that is chosen: one put here, or one found in the file.
    lifted: Option<u32>,
    old: Option<(usize, read::ObjectId)>,
    placing: Option<Sign>,
    pictures: HashMap<usize, Arc<RenderImage>>,
    typing: Option<Typing>,
    typed: Entity<TextInput>,
    /// The pages picked in the panel, and the one picked first.
    picked: Vec<u32>,
    /// The field whose choices are open.
    list: Option<usize>,

    menu: bool,
    /// Where the right button opened it.
    menu_at: Option<Point<Pixels>>,
    panel: Option<Panel>,
    ask: Option<Ask>,
    /// What follows once it is saved.
    after: Option<Option<PathBuf>>,
    signing: Signing,
    printing: Printing,

    number: Entity<TextInput>,
    search: Entity<TextInput>,
    password: Entity<TextInput>,
    locked: Option<bool>,
    failed: bool,
    start: Option<usize>,
    note: Option<SharedString>,
    note_at: usize,
}

fn name(path: &Path) -> String {
    path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn drop_later(images: Vec<Arc<RenderImage>>, cx: &mut App) {
    if !images.is_empty() {
        cx.defer(move |cx| images.into_iter().for_each(|i| cx.drop_image(i, None)));
    }
}

impl Pdfs {
    fn new(open: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (answers, answered) = flume::unbounded::<(u64, Said)>();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(first) = answered.recv_async().await {
                let batch: Vec<_> = std::iter::once(first).chain(answered.try_iter()).collect();
                let done = this.update_in(cx, |this, window, cx| {
                    for (round, s) in batch {
                        if round == this.round {
                            this.answer(s, window, cx);
                        }
                    }
                    cx.notify();
                });
                if done.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        cx.on_release(|this, _| {
            this.keep_place();
            this.close_all();
        })
        .detach();
        let me = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            me.update(cx, |this, cx| {
                this.end_typing(window, cx);
                if this.dirty() {
                    this.ask = Some(Ask::Leave(None));
                    cx.notify();
                    return false;
                }
                true
            })
            .unwrap_or(true)
        });
        let number = cx.new(|cx| TextInput::new("", cx).key_stop());
        cx.subscribe_in(&number, window, |this, n, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => {
                if let Ok(p) = n.read(cx).text().trim().parse::<usize>() {
                    this.go(p.saturating_sub(1), cx);
                }
                this.focus.focus(window, cx);
            }
            InputEvent::Cancel => this.focus.focus(window, cx),
            InputEvent::Changed => {}
        })
        .detach();
        let search = cx.new(|cx| TextInput::new(t("Caută în PDF"), cx).key_stop());
        cx.subscribe_in(&search, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.step_hit(window.modifiers().shift, cx),
            InputEvent::Cancel => this.end_finding(window, cx),
            InputEvent::Changed => this.look_for(cx),
        })
        .detach();
        let typed = cx.new(|cx| TextInput::new("", cx).key_stop());
        cx.subscribe_in(&typed, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.end_typing(window, cx),
            InputEvent::Cancel => {
                this.typing = None;
                this.focus.focus(window, cx);
                cx.notify();
            }
            InputEvent::Changed => cx.notify(),
        })
        .detach();
        let password = cx.new(|cx| {
            let mut p = TextInput::new(t("Parola"), cx).key_stop();
            p.set_masked(true, cx);
            p
        });
        cx.subscribe_in(&password, window, |this, _, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::Confirm) {
                this.unlock(window, cx);
            }
        })
        .detach();
        let signing = Signing::new(window, cx);
        let printing = Printing::new(cx);
        let mut this = Self {
            focus: cx.focus_handle(),
            path: None,
            round: 0,
            desk: None,
            letters: None,
            jobs: None,
            answers,
            base: vec![],
            sizes: vec![],
            column: Column::default(),
            fit: Fit::Width,
            zoom: 1.,
            x: 0.,
            y: 0.,
            room: Rc::default(),
            seen: (0., 0.),
            sharp: HashMap::new(),
            small: HashMap::new(),
            small_wanted: Rc::default(),
            asked: vec![],
            zoomed: 0,
            side: Side::None,
            listed: None,
            list_scroll: UniformListScrollHandle::new(),
            items_scroll: UniformListScrollHandle::new(),
            state: State::default(),
            past: Past::default(),
            saved: 0,
            written: None,
            info: None,
            fixed: false,
            signed_told: false,
            bytes: None,
            now: None,
            password_used: None,
            added: vec![],
            last_mark: 0,
            last_leaf: 0,
            version: 0,
            versions: HashMap::new(),
            drawn: State::default(),
            drawn_version: 0,
            texts: HashMap::new(),
            read_asked: vec![],
            chosen: None,
            found: Found::default(),
            finding: false,
            tool: Tool::Pick,
            // Yellow over the text, red under it, black words, a blue pen.
            inks: [0, 3, 5, 4],
            pen: 2.,
            letters_size: 14.,
            hold: None,
            pressed: Point::default(),
            pointer: Point::default(),
            over: Over::Nothing,
            lifted: None,
            old: None,
            placing: None,
            pictures: HashMap::new(),
            typing: None,
            typed,
            picked: vec![],
            list: None,
            menu: false,
            menu_at: None,
            panel: None,
            ask: None,
            after: None,
            signing,
            printing,
            number,
            search,
            password,
            locked: None,
            failed: false,
            start: None,
            note: None,
            note_at: 0,
        };
        this.focus.focus(window, cx);
        if let Some(p) = open {
            this.open(p, window, cx);
        }
        this
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        self.note_at += 1;
        let at = self.note_at;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |this, cx| {
                if this.note_at == at {
                    this.note = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = comun::files::open(Files { title: t("Alege un PDF").into(), kinds: PDFS, dir: self.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf), ..Files::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(paths) = asked.await
                && let Some(p) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| this.open(p, window, cx));
            }
        })
        .detach();
    }

    fn start_finding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sizes.is_empty() {
            return;
        }
        self.finding = true;
        // What is chosen is most likely what is looked for.
        let chosen = self.chosen_text();
        if !chosen.is_empty() && chosen.len() < 80 && !chosen.contains('\n') {
            self.search.update(cx, |s, cx| s.set_text(chosen, cx));
        }
        self.search.update(cx, |s, cx| s.select_all_text(cx));
        self.search.focus_handle(cx).focus(window, cx);
        self.look_for(cx);
    }
    fn end_finding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = false;
        self.found = Found::default();
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn show_side(&mut self, side: Side, cx: &mut Context<Self>) {
        self.side = if self.side == side { Side::None } else { side };
        self.listed = None;
        cx.notify();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.take().is_some() || self.ask.take().is_some() || self.list.take().is_some() || std::mem::take(&mut self.menu) {
            self.after = None;
        } else if self.tool != Tool::Pick {
            self.tool = Tool::Pick;
            self.placing = None;
        } else if self.lifted.is_some() || self.old.is_some() {
            self.lift(None, cx);
        } else if self.chosen.is_some() {
            self.chosen = None;
        } else if self.stop_printing() {
        } else if self.finding {
            self.end_finding(window, cx);
        } else if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.over = Over::Nothing;
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        let open = !self.sizes.is_empty();
        // These work from inside the boxes as well.
        match key {
            "s" if m.control && m.shift && open => return self.save_as("", Job::Save, window, cx),
            "s" if m.control && open => return self.save(window, cx),
            "f" if m.control && open => return self.start_finding(window, cx),
            "f3" if open => return self.step_hit(m.shift, cx),
            "p" if m.control && open => return self.start_printing(window, cx),
            _ => {}
        }
        if self.panel.is_some() || self.ask.is_some() {
            if key == "escape" {
                self.escape(window, cx);
                self.focus.focus(window, cx);
            }
            return;
        }
        if key == "tab" && self.typing.is_some() {
            cx.stop_propagation();
            return self.next_field(m.shift, window, cx);
        }
        if !self.focus.is_focused(window) {
            return;
        }
        let h = self.view().1;
        let wide = self.column.width > self.view().0;
        match key {
            "o" if m.control => self.choose(window, cx),
            "z" if m.control && m.shift => self.undo(true, cx),
            "z" if m.control => self.undo(false, cx),
            "y" if m.control => self.undo(true, cx),
            "c" if m.control => self.copy(cx),
            "a" if m.control && self.side == Side::Pages && !self.picked.is_empty() => {
                self.picked = self.state.leaves.iter().map(|l| l.id).collect();
                cx.notify();
            }
            "a" if m.control => self.choose_page(cx),
            "+" | "=" if m.control => self.zoom_by(1.2, None, cx),
            "-" if m.control => self.zoom_by(1. / 1.2, None, cx),
            "0" if m.control => self.set_fit(Fit::Width, cx),
            "g" if m.control => {
                self.number.update(cx, |n, cx| n.set_text("", cx));
                self.number.focus_handle(cx).focus(window, cx);
            }
            _ if m.control || m.alt || m.platform => {}
            "delete" | "backspace" if self.lifted.is_some() || self.old.is_some() => self.remove(cx),
            "delete" if self.side == Side::Pages && !self.picked.is_empty() => self.drop_pages(cx),
            "enter" if self.lifted.is_some() => {
                if let Some(m) = self.lifted_mark().cloned() {
                    self.edit_mark(&m, window, cx);
                }
            }
            "down" => self.scroll(0., 60., cx),
            "up" => self.scroll(0., -60., cx),
            "right" if wide => self.scroll(60., 0., cx),
            "left" if wide => self.scroll(-60., 0., cx),
            "right" => self.go(self.page() + 1, cx),
            "left" => self.go(self.page().saturating_sub(1), cx),
            "space" if m.shift => self.scroll(0., -h * 0.9, cx),
            "pagedown" | "space" => self.scroll(0., h * 0.9, cx),
            "pageup" => self.scroll(0., -h * 0.9, cx),
            "home" => self.go(0, cx),
            "end" => self.scroll(0., f32::MAX / 4., cx),
            "f11" => window.toggle_fullscreen(),
            "escape" => self.escape(window, cx),
            "v" => self.choose_tool(Tool::Pick, window, cx),
            "h" => self.choose_tool(Tool::Strip(How::Over), window, cx),
            "u" => self.choose_tool(Tool::Strip(How::Under), window, cx),
            "p" => self.choose_tool(Tool::Pen, window, cx),
            "t" => self.choose_tool(Tool::Words, window, cx),
            "n" => self.choose_tool(Tool::Note, window, cx),
            _ => {}
        }
    }

    fn tool(id: impl Into<gpui::ElementId>, icon: Icon, label: &'static str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> IconButton {
        IconButton::new(id, icon, label).tooltip(move |_, cx| cx.new(|_| comun::Hint(label.into())).into()).on_click(cx.listener(move |this, _, window, cx| {
            this.focus.focus(window, cx);
            act(this, window, cx);
        }))
    }
    fn word(id: &'static str, text: String, label: &'static str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> AnyElement {
        div()
            .id(id)
            .a11y_button(label)
            .flex_none()
            .min_w(px(40.))
            .px(theme::s_4())
            .py(theme::s_4())
            .flex()
            .justify_center()
            .rounded(theme::r_8())
            .cursor_pointer()
            .text_size(theme::fs_12())
            .text_color(theme::text_muted())
            .hover(|s| s.bg(theme::wash()))
            .tooltip(move |_, cx| cx.new(|_| comun::Hint(label.into())).into())
            .on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
            .child(text)
            .into_any_element()
    }
    fn line() -> gpui::Div {
        div().flex_none().w_px().h(theme::s_16()).mx(theme::s_4()).bg(theme::line())
    }

    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self.path.as_ref().map_or_else(|| TITLE.to_owned(), |p| name(p));
        let ready = !self.sizes.is_empty();
        let typing = self.number.focus_handle(cx).is_focused(window);
        let page = format!("{} / {}", self.page() + 1, self.sizes.len());
        let has_items = self.info.as_ref().is_some_and(|i| !i.items.is_empty());
        let bar = div().h(theme::h_bar()).flex_none().flex().items_center().gap(theme::s_2()).pl(theme::s_16()).pr(theme::s_8()).child(
            div()
                .id("drag")
                .h_full()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .caption_area(WindowControlArea::Drag)
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(theme::FW_STRONG).child(title))
                .when(self.dirty(), |d| d.child(div().flex_none().size(px(7.)).rounded_full().bg(theme::signal()))),
        );
        let bar = bar.when(ready, |d| {
            d.child(Self::tool("pages", Icon::Sidebar, t("Paginile"), cx, |t, _, cx| t.show_side(Side::Pages, cx)).selected(self.side == Side::Pages))
                .when(has_items, |d| d.child(Self::tool("items", Icon::ViewList, t("Cuprinsul"), cx, |t, _, cx| t.show_side(Side::Contents, cx)).selected(self.side == Side::Contents)))
                .child(if typing {
                    components::field_frame(true).w(px(72.)).child(self.number.clone()).into_any_element()
                } else {
                    Self::word("page", page, t("Mergi la o pagină (Ctrl+G)"), cx, |this, window, cx| {
                        this.number.update(cx, |n, cx| n.set_text("", cx));
                        this.number.focus_handle(cx).focus(window, cx);
                    })
                })
                .child(Self::line())
                .child(Self::word("less", "−".into(), t("Mai mic (Ctrl+-)"), cx, |t, _, cx| t.zoom_by(1. / 1.2, None, cx)))
                .child(Self::word("zoom", format!("{:.0}%", self.zoom * 100.), t("Pe toată lățimea (Ctrl+0)"), cx, |t, _, cx| t.set_fit(Fit::Width, cx)))
                .child(Self::word("more", "+".into(), t("Mai mare (Ctrl++)"), cx, |t, _, cx| t.zoom_by(1.2, None, cx)))
                .child(Self::tool("whole", Icon::PageLine, t("Pagina întreagă"), cx, |t, _, cx| t.set_fit(Fit::Page, cx)))
                .child(Self::line())
                .child(Self::tool("find", Icon::Search, t("Caută (Ctrl+F)"), cx, Self::start_finding).selected(self.finding))
                .child(Self::tool("print", Icon::Print, t("Printează (Ctrl+P)"), cx, Self::start_printing))
                .child(Self::tool("save", Icon::Save, t("Salvează (Ctrl+S)"), cx, Self::save).disabled(!self.dirty()))
        });
        bar.child(Self::tool("open", Icon::Folder, t("Deschide (Ctrl+O)"), cx, Self::choose))
            .when(ready, |d| {
                d.child(Self::tool("menu", Icon::More, t("Mai multe"), cx, |t, _, cx| {
                    t.menu = !t.menu;
                    t.menu_at = None;
                    cx.notify();
                }))
            })
            .child(Self::line())
            .child(comun::caption_buttons(window))
    }

    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        // What was under the mouse goes away with the page.
        self.over = Over::Nothing;
        let by = e.delta.pixel_delta(px(33.));
        let (dx, dy) = (f32::from(by.x), f32::from(by.y));
        if e.modifiers.control {
            self.zoom_by(if dy > 0. { 1.12 } else { 1. / 1.12 }, Some(e.position), cx);
        } else if e.modifiers.shift && dx == 0. {
            self.scroll(-dy, 0., cx);
        } else {
            self.scroll(-dx, -dy, cx);
        }
    }
}

impl Render for Pdfs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        if !self.sizes.is_empty() && self.view() != self.seen {
            self.lay(cx);
        }
        let page = self.page();
        if self.side == Side::Pages && !self.sizes.is_empty() && self.listed != Some(page) {
            self.listed = Some(page);
            self.list_scroll.scroll_to_item(page, gpui::ScrollStrategy::Nearest);
        }
        self.fetch(window.scale_factor(), cx);
        let full = window.is_fullscreen();
        let ready = !self.sizes.is_empty();
        let paper = self.paper(window, cx);
        let side = (!full && ready)
            .then(|| match self.side {
                Side::None => None,
                Side::Pages => Some(self.pages_side(cx)),
                Side::Contents => Some(self.contents_side(cx)),
            })
            .flatten();
        let (room, e) = (Rc::clone(&self.room), cx.entity());
        let held = self.hold.is_some();
        let cursor = self.cursor();
        div()
            .id("root")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .bg(theme::frame())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if let Some(p) = paths.paths().first() {
                    this.open(p.clone(), window, cx);
                }
            }))
            .when(!full, |d| d.child(self.top_bar(window, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .overflow_hidden()
                    .when(!full, |d| d.mx(theme::paper_gap()).mb(theme::paper_gap()).rounded(theme::r_paper()).shadow(theme::elev_2()))
                    .bg(theme::paper())
                    .children(side)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .child(
                                div()
                                    .id("paper")
                                    .size_full()
                                    .relative()
                                    .overflow_hidden()
                                    .when(ready, |d| {
                                        d.cursor(cursor)
                                            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                                                    this.end_typing(window, cx);
                                                    (this.menu, this.menu_at, this.list) = (true, Some(e.position), None);
                                                    cx.notify();
                                                }),
                                            )
                                            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.hover(e, cx)))
                                            .on_scroll(cx.listener(Self::wheel))
                                    })
                                    .child(
                                        canvas(
                                            {
                                                let e = e.clone();
                                                move |b, _, cx| {
                                                    if room.replace(b).size != b.size {
                                                        cx.defer(move |cx| e.update(cx, |_, cx| cx.notify()));
                                                    }
                                                }
                                            },
                                            move |_, (), window, _| {
                                                if !held {
                                                    return;
                                                }
                                                let end = e.clone();
                                                window.on_mouse_event(move |m: &MouseMoveEvent, phase, _, cx| {
                                                    if phase == gpui::DispatchPhase::Capture {
                                                        e.update(cx, |this, cx| this.drag(m.position, cx));
                                                    }
                                                });
                                                window.on_mouse_event(move |m: &MouseUpEvent, phase, window, cx| {
                                                    if phase == gpui::DispatchPhase::Capture {
                                                        end.update(cx, |this, cx| this.release(m.position, window, cx));
                                                    }
                                                });
                                            },
                                        )
                                        .absolute()
                                        .inset_0(),
                                    )
                                    .child(paper),
                            )
                            .children(ready.then(|| self.over_paper(window, cx))),
                    ),
            )
            .children(self.menu(cx))
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(px(if ready { TOOLS + 16. } else { 28. })).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("say", self.note_at),
                    0.,
                    motion::SLIDE,
                ))
            }))
            .children(self.panel(window, cx))
            .children(self.question(cx))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Fila - PDF", "Fila", "PDF-urile mele"], folder: "PdfurileMele", file: "pdfuri.exe", about: "Citește, semnează și printează PDF-uri", opens: Some(comun::install::Opens { kind: "PDF", extensions: &["pdf"] }) };
    if me.started_for_setup() {
        return;
    }
    let open = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        components::dialog::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(1120.), px(920.)), size(px(700.), px(460.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Pdfs::new(open, window, cx))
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
