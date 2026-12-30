//! Capture: a picture of the screen, or any picture, with something drawn on it.
//!
//! `--acum` goes straight to choosing a part of the screen, `--text` to choosing words to copy,
//! `--film` to choosing what to film; `--paza` waits for the keys.
#![windows_subsystem = "windows"]

mod bar;
mod draw;
mod film;
mod keep;
mod keys;
mod pick;
mod screen;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, Dialog, DialogButtons, IconButton, Segmented};
use arke_ui::keynav;
use arke_ui::motion;
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use comun::files::Ask;
use comun::menu;
use gpui::{
    AnyElement, App, Context, Entity, ExternalPaths, FocusHandle, Focusable as _, Global, KeyDownEvent, MouseButton, MouseMoveEvent, ObjectFit, Point, RenderImage, SharedString, Size, StyledImage as _, Window,
    WindowControlArea, WindowHandle, canvas, div, img, point, prelude::*, px, size,
};
use smooth_platform::{
    image::{self as picture, Pixels},
    util,
};

use draw::{Mark, Shape, Spot};
use pick::{Chosen, Want};
use screen::Area;

const TITLE: &str = "Capture";
const ID: &str = "CapturileMele";
const TOOLS: f32 = 60.;
const COLORS: [(u32, &str); 6] = [(0xe5_2b32, "Roșu"), (0xff_9f0a, "Portocaliu"), (0xff_d60a, "Galben"), (0x2f_b350, "Verde"), (0x0a_7cff, "Albastru"), (0x16_1616, "Negru")];
/// Line widths for a picture 1000 pixels wide.
const WIDTHS: [(f32, &str); 3] = [(2.5, "Subțire"), (4.5, "Mediu"), (8., "Gros")];
const LONGEST: u32 = 8000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Pen,
    Marker,
    Arrow,
    Frame,
    Words,
    Cover,
    Crop,
}

impl Tool {
    const ALL: [Self; 7] = [Self::Pen, Self::Marker, Self::Arrow, Self::Frame, Self::Words, Self::Cover, Self::Crop];
    fn name(self) -> &'static str {
        match self {
            Self::Pen => comun::t("Creion"),
            Self::Marker => comun::t("Marker"),
            Self::Arrow => comun::t("Săgeată"),
            Self::Frame => comun::t("Cadru"),
            Self::Words => comun::t("Text"),
            Self::Cover => comun::t("Ascunde"),
            Self::Crop => comun::t("Decupează"),
        }
    }
}

/// The picture under what is drawn, and its copy on the graphics card.
struct Base {
    pixels: Pixels,
    shown: Arc<RenderImage>,
}

#[derive(Clone)]
struct Page {
    base: Arc<Base>,
    marks: Vec<Mark>,
}

struct Editor {
    menu: Option<menu::Menu<Self>>,
    focus: FocusHandle,
    page: Option<Page>,
    undo: Vec<Page>,
    redo: Vec<Page>,
    tool: Tool,
    color: u32,
    width: usize,
    /// What is being drawn now.
    live: Option<Shape>,
    words: Entity<TextInput>,
    words_at: Option<Spot>,
    /// Where the picture is in the window, and how large.
    origin: Point<gpui::Pixels>,
    scale: f32,
    /// The file it came from, kept as it is: a drawing is saved beside it.
    file: Option<PathBuf>,
    dirty: bool,
    leaving: bool,
    note: Option<SharedString>,
    note_at: usize,
}

/// The name under which a running film hears the key.
const FILMING: &str = "CapturileMele.Film";

#[derive(Default)]
struct Hub {
    editor: Option<WindowHandle<Editor>>,
}
impl Global for Hub {}

fn hwnd(window: &Window) -> isize {
    match raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(raw_window_handle::RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

fn base(pixels: Pixels) -> Option<Arc<Base>> {
    let shown = pick::texture(&pixels)?;
    Some(Arc::new(Base { pixels, shown }))
}

impl Editor {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let words = cx.new(|cx| TextInput::new(comun::t("Scrie textul, apoi Enter"), cx).key_stop());
        cx.subscribe_in(&words, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.write(window, cx),
            InputEvent::Cancel => {
                this.words_at = None;
                this.focus.focus(window, cx);
                cx.notify();
            }
            InputEvent::Changed => cx.notify(),
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        let me = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            me.update(cx, |this, cx| {
                this.leaving = this.dirty;
                cx.notify();
                !this.dirty
            })
            .unwrap_or(true)
        });
        let this = Self {
            focus: cx.focus_handle(),
            page: None,
            undo: vec![],
            redo: vec![],
            tool: Tool::Pen,
            color: COLORS[0].0,
            width: 1,
            live: None,
            words,
            words_at: None,
            origin: point(px(0.), px(0.)),
            scale: 1.,
            file: None,
            dirty: false,
            leaving: false,
            note: None,
            note_at: 0,
            menu: None,
        };
        this.focus.focus(window, cx);
        this
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        self.note_at += 1;
        let turn = self.note_at;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(2600)).await;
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

    /// Lets go of the pictures on the graphics card that no step needs any more.
    fn free(&self, gone: Vec<Page>, cx: &mut Context<Self>) {
        let kept: Vec<usize> = self.undo.iter().chain(&self.redo).chain(&self.page).map(|p| Arc::as_ptr(&p.base) as usize).collect();
        let mut free: Vec<Arc<Base>> = vec![];
        for p in gone {
            if !kept.contains(&(Arc::as_ptr(&p.base) as usize)) && !free.iter().any(|f| Arc::ptr_eq(f, &p.base)) {
                free.push(p.base);
            }
        }
        cx.defer(move |cx| {
            for b in free {
                cx.drop_image(Arc::clone(&b.shown), None);
            }
        });
    }

    fn show(&mut self, pixels: Pixels, file: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(base) = base(pixels) else { return };
        let mut gone: Vec<Page> = self.undo.drain(..).chain(self.redo.drain(..)).collect();
        gone.extend(self.page.replace(Page { base, marks: vec![] }));
        self.free(gone, cx);
        (self.live, self.words_at, self.dirty, self.leaving, self.file) = (None, None, false, false, file);
        cx.notify();
    }

    /// A white page to draw on; what was there can be brought back.
    fn blank(&mut self, cx: &mut Context<Self>) {
        const W: u32 = 1600;
        const H: u32 = 1000;
        let Some(base) = base(Pixels { w: W, h: H, bgra: vec![255; (W * H * 4) as usize] }) else { return };
        let next = Page { base, marks: vec![] };
        (self.live, self.words_at, self.file) = (None, None, None);
        if self.page.is_some() {
            return self.change(next, cx);
        }
        self.page = Some(next);
        cx.notify();
    }

    /// A step that can be taken back.
    fn change(&mut self, next: Page, cx: &mut Context<Self>) {
        let mut gone = std::mem::take(&mut self.redo);
        if let Some(p) = self.page.replace(next) {
            self.undo.push(p);
        }
        if self.undo.len() > 60 {
            gone.push(self.undo.remove(0));
        }
        self.free(gone, cx);
        self.dirty = true;
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.undo.pop() {
            self.redo.extend(self.page.replace(p));
            self.dirty = !self.undo.is_empty();
            cx.notify();
        }
    }
    fn again(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.redo.pop() {
            self.undo.extend(self.page.replace(p));
            self.dirty = true;
            cx.notify();
        }
    }

    /// The chosen width, for a picture of this size.
    fn stroke(&self) -> f32 {
        let side = self.page.as_ref().map_or(1000., |p| (p.base.pixels.w.max(p.base.pixels.h)) as f32);
        WIDTHS[self.width].0 * (side / 1000.).max(0.6)
    }

    fn mark(&self, shape: Shape) -> Mark {
        Mark { shape, color: self.color, width: self.stroke() }
    }

    fn add(&mut self, shape: Shape, cx: &mut Context<Self>) {
        if let (false, Some(page)) = (shape.is_nothing(), &self.page) {
            let mut next = page.clone();
            next.marks.push(self.mark(shape));
            self.change(next, cx);
        }
    }

    fn letters(&self) -> f32 {
        self.stroke() * 7.
    }

    /// Puts the words written on the picture.
    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.words_at.take() {
            let text = self.words.read(cx).text().trim().to_owned();
            self.add(Shape::Words(at, text, self.letters()), cx);
        }
        self.words.update(cx, |w, cx| w.set_text("", cx));
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// The pointer, in the picture's own pixels; held inside it.
    fn spot(&self, at: Point<gpui::Pixels>) -> Spot {
        let (w, h) = self.page.as_ref().map_or((0., 0.), |p| (p.base.pixels.w as f32, p.base.pixels.h as f32));
        ((f32::from(at.x - self.origin.x) / self.scale).clamp(0., w), (f32::from(at.y - self.origin.y) / self.scale).clamp(0., h))
    }

    fn press(&mut self, at: Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.words_at.is_some() {
            self.write(window, cx);
        }
        self.focus.focus(window, cx);
        let s = self.spot(at);
        self.live = match self.tool {
            Tool::Pen => Some(Shape::Pen(vec![s])),
            Tool::Marker => Some(Shape::Marker(vec![s])),
            Tool::Arrow => Some(Shape::Arrow(s, s)),
            Tool::Frame | Tool::Cover | Tool::Crop => Some(Shape::Frame(s, s)),
            Tool::Words => {
                self.words_at = Some(s);
                self.words.focus_handle(cx).focus(window, cx);
                None
            }
        };
        cx.notify();
    }

    fn drag(&mut self, at: Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let s = self.spot(at);
        let near = 1.5 / self.scale;
        match &mut self.live {
            Some(Shape::Pen(p) | Shape::Marker(p)) => {
                if p.last().is_none_or(|l| (l.0 - s.0).hypot(l.1 - s.1) >= near) {
                    p.push(s);
                }
            }
            Some(Shape::Arrow(_, b) | Shape::Frame(_, b)) => *b = s,
            _ => return,
        }
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        let Some(shape) = self.live.take() else { return };
        cx.notify();
        let (Tool::Cover | Tool::Crop, Shape::Frame(a, b)) = (self.tool, &shape) else { return self.add(shape, cx) };
        let round = |s: &Spot| (s.0.round() as i32, s.1.round() as i32);
        let area = Area::of(round(a), round(b));
        let Some(page) = self.page.clone().filter(|_| area.w() > 4 && area.h() > 4) else { return };
        let (pixels, marks) = if self.tool == Tool::Cover {
            (Some(screen::covered(&page.base.pixels, area)), page.marks)
        } else {
            let marks = page.marks.iter().map(|m| Mark { shape: m.shape.moved(area.l as f32, area.t as f32), ..m.clone() }).collect();
            (screen::cut(&page.base.pixels, area), marks)
        };
        if let Some(base) = pixels.and_then(base) {
            self.change(Page { base, marks }, cx);
        }
    }

    /// Does `with` the finished picture on a thread of its own, then tells how it went.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>, with: impl FnOnce(&Pixels) -> Result<SharedString, SharedString> + Send + 'static) {
        self.write(window, cx);
        let Some(page) = self.page.clone() else { return };
        let (send, done) = std::sync::mpsc::channel::<Result<SharedString, SharedString>>();
        let svg = cx.svg_renderer();
        util::thread("finish", move || {
            let r = draw::together(&page.base.pixels, &page.marks, &svg).map_or_else(|| Err(comun::t("Nu am putut pune desenul pe imagine.").into()), |p| with(&p));
            let _ = send.send(r);
        });
        cx.spawn_in(window, async move |this, cx| {
            let r = loop {
                match done.try_recv() {
                    Ok(r) => break r,
                    Err(std::sync::mpsc::TryRecvError::Empty) => cx.background_executor().timer(Duration::from_millis(15)).await,
                    Err(_) => return,
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match r {
                    Ok(t) => {
                        this.dirty = false;
                        this.say(t, cx);
                        if this.leaving {
                            window.remove_window();
                        }
                    }
                    Err(t) => {
                        this.leaving = false;
                        this.say(t, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A drawing on a file of yours goes beside it; a capture into its own folder.
        let (dir, name) = match &self.file {
            Some(f) => (f.parent().map(Path::to_owned), comun::f("{} (desenat)", &[&f.file_stem().unwrap_or_default().to_string_lossy()])),
            None => (None, keep::new_name()),
        };
        self.finish(window, cx, move |p| match keep::save(p, dir, &name) {
            Ok(path) => Ok(comun::f("Salvat: {}", &[&path.file_name().unwrap_or_default().to_string_lossy()]).into()),
            Err(_) => Err(comun::t("Nu am putut salva în folderul acela.").into()),
        });
    }

    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let owner = hwnd(window);
        self.finish(window, cx, move |p| keep::copy(owner, p).map(|()| comun::t("Copiat. Apasă Ctrl+V unde vrei.").into()).map_err(|_| comun::t("Alt program ține ocupată copierea. Mai încearcă.").into()));
    }

    fn read_words(&self, cx: &mut Context<Self>) {
        let Some(base) = self.page.as_ref().map(|p| Arc::clone(&p.base)) else { return };
        cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move { comun::words::read(&base.pixels) }).await;
            let _ = this.update(cx, |this, cx| this.say(told(read), cx));
        })
        .detach();
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = comun::files::open(Ask { title: comun::t("Alege o poză").into(), kinds: &[("Poze", comun::files::PICTURES)], ..Ask::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(paths) = asked.await
                && let Some(p) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.open(p, cx));
            }
        })
        .detach();
    }

    fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match picture::load(&path.to_string_lossy(), LONGEST) {
            Ok(p) => self.show(p, Some(path), cx),
            Err(_) => self.say(comun::t("Fișierul ăsta nu e o imagine pe care o știu."), cx),
        }
    }

    /// The menu of the right button.
    fn items(&self) -> Vec<menu::Item<Self>> {
        use menu::Item;
        if self.leaving {
            return vec![];
        }
        let new = Item::new(comun::t("Captură nouă"), |_: &mut Self, _, cx| grab_for(Want::Picture, Duration::ZERO, cx)).icon(Icon::Camera).keys("Ctrl+N");
        let open = Item::new(comun::t("Deschide o imagine"), |this: &mut Self, window, cx| this.choose(window, cx)).icon(Icon::Open).keys("Ctrl+O");
        let paste = Item::new(comun::t("Lipește imaginea copiată"), |this: &mut Self, window, cx| this.paste(window, cx)).icon(Icon::Paste).keys("Ctrl+V");
        let blank = Item::new(comun::t("Pagină goală"), |this: &mut Self, _, cx| this.blank(cx)).icon(Icon::Note).keys("Ctrl+P");
        if self.page.is_none() {
            return vec![new, open, paste, blank];
        }
        let mut all = vec![
            Item::new(comun::t("Copiază imaginea"), |this: &mut Self, window, cx| this.copy(window, cx)).icon(Icon::Image).keys("Ctrl+C"),
            Item::new(comun::t("Salvează"), |this: &mut Self, window, cx| this.save(window, cx)).icon(Icon::Save).keys("Ctrl+S"),
            Item::new(comun::t("Copiază textul din imagine"), |this: &mut Self, _, cx| this.read_words(cx)).icon(Icon::Font).keys("Ctrl+T"),
            Item::line(),
            Item::new(comun::t("Înapoi un pas"), |this: &mut Self, _, cx| this.back(cx)).icon(Icon::Undo).keys("Ctrl+Z").can(!self.undo.is_empty()),
            Item::new(comun::t("Înainte un pas"), |this: &mut Self, _, cx| this.again(cx)).icon(Icon::Redo).keys("Ctrl+Y").can(!self.redo.is_empty()),
            Item::line(),
        ];
        if let Some(file) = &self.file {
            all.extend(menu::file_items(file, |this: &mut Self, text, cx| this.say(text, cx)));
            all.push(Item::line());
        }
        all.extend([new, open, paste, blank]);
        all
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if self.leaving {
            match key {
                "escape" => self.leaving = false,
                "tab" if m.shift => keynav::prev(window, cx),
                "tab" => keynav::next(window, cx),
                _ => {}
            }
            cx.notify();
            return;
        }
        // While words are written, the keys are theirs.
        if self.words_at.is_some() && !(m.control && key == "s") {
            return;
        }
        match key {
            "z" if m.control && m.shift => self.again(cx),
            "z" if m.control => self.back(cx),
            "y" if m.control => self.again(cx),
            "c" if m.control => self.copy(window, cx),
            "s" if m.control => self.save(window, cx),
            "o" if m.control => self.choose(window, cx),
            "n" if m.control => grab_for(Want::Picture, Duration::ZERO, cx),
            "t" if m.control => self.read_words(cx),
            "p" if m.control => self.blank(cx),
            "v" if m.control => self.paste(window, cx),
            "escape" if self.live.is_some() => {
                self.live = None;
                cx.notify();
            }
            _ if m.control || m.alt || m.platform => {}
            _ => {
                if let Some(t) = key.parse::<usize>().ok().and_then(|n| Tool::ALL.get(n.wrapping_sub(1))) {
                    self.tool = *t;
                    cx.notify();
                }
            }
        }
    }

    fn paste(&mut self, window: &Window, cx: &mut Context<Self>) {
        use smooth_platform::clipboard::{self, Clip};
        match clipboard::read(hwnd(window)) {
            Some(Clip::Image(p)) => self.show(p, None, cx),
            Some(Clip::Png(b)) if picture::decode(&b, LONGEST).is_ok() => {
                if let Ok(p) = picture::decode(&b, LONGEST) {
                    self.show(p, None, cx);
                }
            }
            Some(Clip::Files(f)) if f.len() == 1 => self.open(PathBuf::from(&f[0]), cx),
            _ => self.say(comun::t("Nu ai nicio imagine copiată."), cx),
        }
    }

    fn button(id: &'static str, icon: Icon, label: &'static str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> IconButton {
        IconButton::new(id, icon, label).tooltip(move |_, cx| cx.new(|_| comun::Hint(label.into())).into()).on_click(cx.listener(move |this, _, window, cx| {
            this.focus.focus(window, cx);
            act(this, window, cx);
        }))
    }

    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let there = self.page.is_some();
        let title = self.file.as_ref().and_then(|f| f.file_name()).map_or_else(|| TITLE.to_owned(), |n| n.to_string_lossy().into_owned());
        div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .pl(theme::s_16())
            .pr(theme::s_8())
            .child(
                div()
                    .id("drag")
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .caption_area(WindowControlArea::Drag)
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(theme::FW_STRONG).child(title)),
            )
            .when(there, |d| {
                d.child(Self::button("back", Icon::Undo, comun::t("Înapoi (Ctrl+Z)"), cx, |this, _, cx| this.back(cx)).disabled(self.undo.is_empty()))
                    .child(Self::button("again", Icon::Redo, comun::t("Din nou (Ctrl+Y)"), cx, |this, _, cx| this.again(cx)).disabled(self.redo.is_empty()))
                    .child(Self::button("copy", Icon::Copy, comun::t("Copiază (Ctrl+C)"), cx, |this, window, cx| this.copy(window, cx)))
                    .child(Self::button("words", Icon::Font, comun::t("Copiază textul din imagine (Ctrl+T)"), cx, |this, _, cx| this.read_words(cx)))
                    .child(Self::button("open", Icon::Folder, comun::t("Deschide o imagine (Ctrl+O)"), cx, |this, window, cx| this.choose(window, cx)))
                    .child(Self::button("blank", Icon::PageLine, comun::t("Pagină goală (Ctrl+P)"), cx, |this, _, cx| this.blank(cx)))
                    .child(Self::button("later", Icon::Clock, comun::t("Captură peste 3 secunde"), cx, |_, _, cx| grab_for(Want::Picture, Duration::from_secs(3), cx)))
                    .child(Button::new("new", comun::t("Captură nouă")).on_click(cx.listener(|_, _, _, cx| grab_for(Want::Picture, Duration::ZERO, cx))))
                    .child(Button::new("save", comun::t("Salvează")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.save(window, cx))))
                    .child(div().flex_none().w_px().h(theme::s_16()).mx(theme::s_8()).bg(theme::line()))
            })
            .child(comun::caption_buttons(window))
    }

    fn tools(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut kinds = Segmented::new().into_div();
        for t in Tool::ALL {
            kinds = kinds.child(
                components::segment(div().id(t.name()).a11y_toggle(t.name(), self.tool == t), self.tool == t, theme::text_muted())
                    .h(theme::h_ctl())
                    .px(theme::s_12())
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(t.name())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.write(window, cx);
                        this.tool = t;
                    })),
            );
        }
        let colors = COLORS.map(|(c, name)| {
            let on = self.color == c;
            div()
                .id(name)
                .a11y_toggle(comun::t(name), on)
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::R_FULL)
                .border_2()
                .border_color(if on { theme::signal() } else { theme::clear() })
                .cursor_pointer()
                .child(div().size(px(18.)).rounded(theme::R_FULL).border_1().border_color(theme::line_strong()).bg(gpui::rgb(c)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.color = c;
                    cx.notify();
                }))
        });
        let widths = [0usize, 1, 2].map(|i| {
            let on = self.width == i;
            div()
                .id(WIDTHS[i].1)
                .a11y_toggle(comun::t(WIDTHS[i].1), on)
                .size(px(30.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::r_8())
                .when(on, |d| d.bg(theme::wash_strong()))
                .hover(|s| s.bg(theme::wash()))
                .cursor_pointer()
                .child(div().w(px(16.)).h(px([2., 4., 7.][i])).rounded(theme::R_FULL).bg(theme::text()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.width = i;
                    cx.notify();
                }))
        });
        let plain = matches!(self.tool, Tool::Cover | Tool::Crop);
        let hint = match self.tool {
            Tool::Cover => comun::t("Trage peste ce vrei să nu se vadă"),
            Tool::Crop => comun::t("Trage peste partea pe care o păstrezi"),
            _ => "",
        };
        div()
            .h(px(TOOLS))
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(theme::s_16())
            .border_t_1()
            .border_color(theme::line())
            .child(kinds)
            // The same room for both, so the tools stay where they are.
            .child(
                div()
                    .w(px(320.))
                    .flex()
                    .items_center()
                    .gap(theme::s_16())
                    .when(plain, |d| d.child(div().text_color(theme::text_muted()).child(hint)))
                    .when(!plain, |d| d.child(div().flex().gap(theme::s_2()).children(colors)).child(div().flex().gap(theme::s_2()).children(widths))),
            )
    }

    fn stage(&mut self, view: Size<f32>, top: f32, left: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(page) = self.page.clone() else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(theme::s_4())
                .child(theme::type_page_section(div()).child(comun::t("Nicio captură încă")))
                .child(div().text_color(theme::text_muted()).child(comun::t("Alege o parte din ecran, desenează pe o pagină goală, sau trage aici o imagine.")))
                .child(
                    div()
                        .pt(theme::s_12())
                        .flex()
                        .gap(theme::s_8())
                        .child(Button::new("first", comun::t("Captură nouă")).variant(ButtonVariant::Primary).on_click(cx.listener(|_, _, _, cx| grab_for(Want::Picture, Duration::ZERO, cx))))
                        .child(Button::new("film", comun::t("Filmează")).on_click(cx.listener(|_, _, _, cx| grab_for(Want::Film, Duration::ZERO, cx))))
                        .child(Button::new("later", comun::t("Peste 3 secunde")).on_click(cx.listener(|_, _, _, cx| grab_for(Want::Picture, Duration::from_secs(3), cx))))
                        .child(Button::new("blank", comun::t("Pagină goală")).on_click(cx.listener(|this, _, _, cx| this.blank(cx))))
                        .child(Button::new("choose", comun::t("Deschide o imagine")).on_click(cx.listener(|this, _, window, cx| this.choose(window, cx)))),
                )
                .into_any_element();
        };
        let (pw, ph) = (page.base.pixels.w as f32, page.base.pixels.h as f32);
        // Whole, and never larger than it is on the screen.
        let scale = ((view.width - 32.) / pw).min((view.height - 32.) / ph).min(1. / window.scale_factor()).max(0.01);
        let (w, h) = (pw * scale, ph * scale);
        // On whole pixels, so letters in the picture stay sharp.
        let whole = |v: f32| (v * window.scale_factor()).round() / window.scale_factor();
        let (x, y) = (whole((view.width - w) / 2.), whole((view.height - h) / 2.));
        self.origin = point(px(left + x), px(top + y));
        self.scale = scale;
        let mut marks = page.marks.clone();
        let plain = matches!(self.tool, Tool::Cover | Tool::Crop);
        let choice = self.live.as_ref().filter(|_| plain).cloned();
        marks.extend(self.live.clone().filter(|_| !plain).map(|s| self.mark(s)));
        if let Some(at) = self.words_at {
            marks.push(self.mark(Shape::Words(at, format!("{}|", self.words.read(cx).text()), self.letters())));
        }
        let words: Vec<_> = marks
            .iter()
            .filter_map(|m| match &m.shape {
                Shape::Words(at, t, s) => Some(
                    div()
                        .absolute()
                        .left(px(at.0 * scale))
                        .top(px(at.1 * scale))
                        .whitespace_nowrap()
                        .font_family(draw::FONT)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_size(px(s * scale))
                        .line_height(px(s * scale * draw::LINE))
                        .text_color(gpui::rgb(m.color))
                        .child(t.clone()),
                ),
                _ => None,
            })
            .collect();
        let frame = choice.and_then(|c| match c {
            Shape::Frame(a, b) => Some(
                div()
                    .absolute()
                    .left(px(a.0.min(b.0) * scale))
                    .top(px(a.1.min(b.1) * scale))
                    .w(px((a.0 - b.0).abs() * scale))
                    .h(px((a.1 - b.1).abs() * scale))
                    .border_2()
                    .border_color(theme::signal())
                    .bg(theme::signal_wash()),
            ),
            _ => None,
        });
        div()
            .id("stage")
            .relative()
            .size_full()
            .overflow_hidden()
            .map(|d| if self.tool == Tool::Words { d.cursor_text() } else { d.cursor_crosshair() })
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| this.press(e.position, window, cx)))
            .child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .h(px(h))
                    .overflow_hidden()
                    .shadow(theme::elev_2())
                    .child(img(Arc::clone(&page.base.shown)).absolute().inset_0().size_full().object_fit(ObjectFit::Fill))
                    .child(canvas(|_, _, _| (), move |b, (), window, _| marks.iter().for_each(|m| m.paint(b.origin, scale, window))).absolute().inset_0().size_full())
                    .children(words)
                    .children(frame),
            )
            .into_any_element()
    }

    fn question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.leaving.then(|| {
            let cancel = Button::new("stay", comun::t("Rămân")).key_stop().on_click(cx.listener(|this, _, window, cx| {
                this.leaving = false;
                this.focus.focus(window, cx);
                cx.notify();
            }));
            let leave = Button::new("leave", comun::t("Închide fără să salvezi")).key_stop().on_click(cx.listener(|_, _, window, _| window.remove_window()));
            let ok = Button::new("keep", comun::t("Salvează")).key_stop().on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
            let e = cx.entity();
            Dialog::new("ask", comun::t("Salvezi desenul?"))
                .alert(true)
                .message(comun::t("Altfel se pierde când închizi."))
                .on_dismiss(move |_, _, cx| {
                    e.update(cx, |this, cx| {
                        this.leaving = false;
                        cx.notify();
                    });
                })
                .buttons(DialogButtons::new(cancel, ok).between(leave))
                .into_any_element()
        })
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let view = window.viewport_size();
        let (top, gap) = (f32::from(theme::h_bar()), f32::from(theme::paper_gap()));
        let there = self.page.is_some();
        let tools = if there { TOOLS } else { 0. };
        let room = size((f32::from(view.width) - gap * 2.).max(1.), (f32::from(view.height) - top - gap - tools).max(1.));
        let bar = self.top_bar(window, cx).into_any_element();
        let stage = self.stage(room, top, gap, window, cx);
        let writing = self.words_at.map(|_| {
            div().absolute().bottom(px(TOOLS + 24.)).left_0().right_0().flex().justify_center().child(
                div().p(theme::s_8()).w(px(420.)).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(components::field(&self.words, window, cx)),
            )
        });
        let tools = there.then(|| self.tools(cx).into_any_element());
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
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(p) = paths.paths().first() {
                    this.open(p.clone(), cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.live.is_some() {
                    if e.pressed_button == Some(MouseButton::Left) { this.drag(e.position, cx) } else { this.release(cx) }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &gpui::MouseUpEvent, _, cx| {
                    if this.live.is_some() {
                        this.drag(e.position, cx);
                        this.release(cx);
                    }
                }),
            )
            .child(bar)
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
                    .child(div().flex_1().min_h_0().w_full().child(stage))
                    .children(tools),
            )
            .children(writing)
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(px(TOOLS + 28.)).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("note", self.note_at),
                    0.,
                    motion::SLIDE,
                ))
            }))
            .children(self.question(cx))
            .children(menu::draw(self.menu.as_ref(), |t| &mut t.menu, window, cx))
            .children(chrome::resize_frame(window))
    }
}

/// Lets a part of the screen be chosen, for this.
fn grab_for(want: Want, after: Duration, cx: &mut App) {
    pick::want(want, cx);
    grab(after, cx);
}

/// Puts our window aside and lets a part of the screen be chosen.
fn grab(after: Duration, cx: &mut App) {
    if let Some(e) = cx.default_global::<Hub>().editor {
        let _ = e.update(cx, |_, window, _| window.minimize_window());
    }
    cx.spawn(async move |cx| {
        // Until Windows has drawn the screen without us.
        cx.background_executor().timer(after + Duration::from_millis(260)).await;
        let screens = cx.background_executor().spawn(async { screen::all() }).await;
        cx.update(|cx| {
            if !pick::start(screens, cx) {
                chosen(None, cx);
            }
        });
    })
    .detach();
}

/// The editor, while it is still open.
fn editor(cx: &mut App) -> Option<WindowHandle<Editor>> {
    let e = cx.default_global::<Hub>().editor?;
    e.update(cx, |_, _, _| ()).ok().map(|()| e)
}

fn editor_there(cx: &mut App) -> bool {
    editor(cx).is_some()
}

/// A part of the screen was chosen, or the choice was given up.
fn chosen(c: Option<Chosen>, cx: &mut App) {
    let known = editor(cx);
    let Some(c) = c else {
        match known {
            Some(e) => drop(e.update(cx, |_, window, _| window.activate_window())),
            None => cx.quit(),
        }
        return;
    };
    match c.want {
        Want::Film => {
            let what = film::What { monitor: c.monitor, size: (c.on.w(), c.on.h()), area: c.area, sound: c.sound, voice: c.voice };
            hear_the_key(cx);
            return bar::film(what, c.on, cx);
        }
        Want::Words => return copy_words(c, cx),
        Want::Picture => {}
    }
    let p = c.pixels;
    // Asked for with a key: the picture is ready to paste, and nothing opens in the way.
    if known.is_none() && keep::copy_alone(&p).is_ok() {
        cx.quit();
        return;
    }
    let show = |e: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
        let copied = keep::copy(hwnd(window), &p).is_ok();
        e.show(p, None, cx);
        window.activate_window();
        e.focus.focus(window, cx);
        if copied {
            e.say(comun::t("Copiat. Apasă Ctrl+V unde vrei."), cx);
        }
    };
    let editor = known.or_else(|| open_editor(cx));
    if let Some(e) = editor {
        let _ = e.update(cx, show);
    }
}

/// What became of the words in a picture.
fn told(read: windows::core::Result<String>) -> &'static str {
    match read {
        Ok(t) if t.trim().is_empty() => comun::t("Nu văd niciun text aici."),
        Ok(t) if keep::copy_words(&t) => comun::t("Textul e copiat. Ctrl+V"),
        Ok(_) => comun::t("Alt program ține ocupată copierea. Mai încearcă."),
        Err(_) => comun::t("Nu am putut citi textul."),
    }
}

fn copy_words(c: Chosen, cx: &mut App) {
    let on_screen = Area { l: c.area.l + c.on.l, t: c.area.t + c.on.t, r: c.area.r + c.on.l, b: c.area.b + c.on.t };
    // At once: it also keeps the program open once the choosing is over.
    bar::say(comun::t("Citesc textul…"), on_screen, c.on, c.monitor, cx);
    cx.spawn(async move |cx| {
        let read = cx.background_executor().spawn(async move { comun::words::read(&c.pixels) }).await;
        cx.update(|cx| bar::tell(told(read), cx));
    })
    .detach();
}

/// From the first film on, the key for filming comes here.
fn hear_the_key(cx: &mut App) {
    struct Heard;
    impl Global for Heard {}
    if cx.has_global::<Heard>() {
        return;
    }
    cx.set_global(Heard);
    let (tx, rx) = flume::unbounded();
    comun::one::listen(FILMING, move |_| {
        let _ = tx.send(());
    });
    cx.spawn(async move |cx| {
        while rx.recv_async().await.is_ok() {
            cx.update(|cx| {
                if !bar::stop(cx) && !pick::going(cx) {
                    grab_for(Want::Film, Duration::ZERO, cx);
                }
            });
        }
    })
    .detach();
}

fn open_editor(cx: &mut App) -> Option<WindowHandle<Editor>> {
    let e = cx
        .open_window(comun::options(TITLE, ID, size(px(1180.), px(800.)), size(px(900.), px(420.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Editor::new(window, cx))
        })
        .ok()?;
    cx.default_global::<Hub>().editor = Some(e);
    #[cfg(feature = "proba")]
    comun::proba::follow(e.into(), cx);
    cx.activate(true);
    Some(e)
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Blitz - Capturi și desen", "Blitz", "Capturile mele"], folder: "CapturileMele", file: "capturi.exe", about: "Fotografiază și filmează ecranul, desenează pe imagini", opens: None };
    let asked = std::env::args_os().nth(1);
    if asked.as_deref() == Some("--paza".as_ref()) {
        return keys::guard();
    }
    if me.started_for_setup() {
        return;
    }
    // SAFETY: said once, before anything is measured or shown.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    #[cfg(feature = "proba")]
    if asked.as_deref() == Some("--proba-film".as_ref()) {
        return film::trial(&std::env::args().nth(2).unwrap_or_default());
    }
    // Before our own start: what was on the screen when the key was pressed.
    let want = match asked.as_deref().and_then(|a| a.to_str()) {
        Some("--acum") => Some(Want::Picture),
        Some("--text") => Some(Want::Words),
        Some("--film") => Some(Want::Film),
        _ => None,
    };
    // The same key ends a film that is running.
    if want == Some(Want::Film) && comun::one::hand_over(FILMING, None) {
        return;
    }
    let now = want.map(|_| screen::all());
    let blank = asked.as_deref() == Some("--pagina".as_ref());
    let open = asked.map(PathBuf::from).filter(|p| p.is_file());
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        components::dialog::bind_keys(cx);
        text_input::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        pick::want(want.unwrap_or_default(), cx);
        match now {
            Some(screens) => {
                arke_ui::theme::set_dark(true);
                if !pick::start(screens, cx) {
                    cx.quit();
                }
                cx.activate(true);
            }
            None => match (open_editor(cx), open) {
                (Some(e), Some(p)) => drop(e.update(cx, |e, _, cx| e.open(p, cx))),
                (Some(e), None) if blank => drop(e.update(cx, |e, _, cx| e.blank(cx))),
                (Some(_), None) => {}
                (None, _) => cx.quit(),
            },
        }
    });
}
