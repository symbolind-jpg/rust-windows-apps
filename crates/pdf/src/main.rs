//! PDF: reads PDFs.
#![windows_subsystem = "windows"]

mod layout;
mod pages;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, IconButton};
use arke_ui::motion;
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, ExternalPaths, FocusHandle, Focusable as _, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, RenderImage, ScrollEvent, SharedString,
    UniformListScrollHandle, Window, WindowControlArea, canvas, div, img, prelude::*, px, size, svg, uniform_list,
};
use smooth_platform::util;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use layout::{Column, GAP};
use pages::{Desk, Said, Want};

const TITLE: &str = "PDF";
const ID: &str = "PdfurileMele";
/// The page each file was left at.
const PLACES: &str = r"Software\PdfurileMele\Locuri";
const SIDE: f32 = 170.;
const SMALL: u32 = 220;
/// A page is drawn again this long after the zoom rests.
const REST: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    Width,
    Page,
    Free,
}

#[derive(Clone, Copy, PartialEq)]
enum Hold {
    /// The paper itself: where the pointer and the paper were.
    Paper(Point<Pixels>, (f32, f32)),
    Bar(f32),
}

struct Pdfs {
    focus: FocusHandle,
    path: Option<PathBuf>,
    round: u64,
    desk: Option<Arc<Desk>>,
    answers: flume::Sender<(u64, Said)>,
    sizes: Vec<(f32, f32)>,
    column: Column,
    fit: Fit,
    zoom: f32,
    x: f32,
    y: f32,
    /// Where the pages are drawn, as measured on the last frame.
    room: Rc<Cell<Bounds<Pixels>>>,
    seen: (f32, f32),
    sharp: HashMap<usize, (u32, Arc<RenderImage>)>,
    small: HashMap<usize, Arc<RenderImage>>,
    small_wanted: Rc<Cell<(usize, usize)>>,
    asked: Vec<Want>,
    zoomed: usize,
    list: bool,
    /// The page the list was last scrolled to.
    listed: Option<usize>,
    list_scroll: UniformListScrollHandle,
    hold: Option<Hold>,
    number: Entity<TextInput>,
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
        cx.on_release(|this, _| this.keep_place()).detach();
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
        let password = cx.new(|cx| {
            let mut p = TextInput::new("Parola", cx).key_stop();
            p.set_masked(true, cx);
            p
        });
        cx.subscribe_in(&password, window, |this, _, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::Confirm) {
                this.unlock(window, cx);
            }
        })
        .detach();
        let mut this = Self {
            focus: cx.focus_handle(),
            path: None,
            round: 0,
            desk: None,
            answers,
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
            list: false,
            listed: None,
            list_scroll: UniformListScrollHandle::new(),
            hold: None,
            number,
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

    fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_place();
        if let Some(d) = self.desk.take() {
            d.close();
        }
        let path = std::path::absolute(&path).unwrap_or(path);
        self.round += 1;
        let (round, a) = (self.round, self.answers.clone());
        self.desk = Some(pages::open(path.clone(), move |s| a.send((round, s)).is_ok()));
        let old = self.sharp.drain().map(|s| s.1.1).chain(self.small.drain().map(|s| s.1)).collect();
        drop_later(old, cx);
        self.start = util::reg_u32(HKEY_CURRENT_USER, PLACES, &path.to_string_lossy()).map(|p| p as usize);
        self.sizes.clear();
        self.asked.clear();
        self.column = Column::default();
        (self.x, self.y, self.fit, self.locked, self.failed) = (0., 0., Fit::Width, None, false);
        window.set_window_title(&format!("{} · {TITLE}", name(&path)));
        self.path = Some(path);
        cx.notify();
    }

    fn keep_place(&self) {
        let Some(p) = self.path.as_ref().filter(|_| !self.sizes.is_empty()) else { return };
        let p = p.to_string_lossy();
        if self.page() > 0 {
            let _ = util::reg_set_u32(HKEY_CURRENT_USER, PLACES, &p, self.page() as u32);
        } else if util::reg_u32(HKEY_CURRENT_USER, PLACES, &p).is_some() {
            util::reg_delete(HKEY_CURRENT_USER, PLACES, &p);
        }
    }

    fn answer(&mut self, s: Said, window: &mut Window, cx: &mut Context<Self>) {
        match s {
            Said::Open(sizes) => {
                self.sizes = sizes;
                self.locked = None;
                self.password.update(cx, |p, cx| p.set_text("", cx));
                self.focus.focus(window, cx);
                self.seen = (0., 0.);
                self.lay(cx);
                if let Some(p) = self.start.take() {
                    self.go(p, cx);
                }
            }
            Said::Locked(wrong) => {
                self.locked = Some(wrong);
                self.password.focus_handle(cx).focus(window, cx);
            }
            Said::Failed => self.failed = true,
            Said::Page((i, w), Some(p)) => {
                let old = if w == SMALL { self.small.insert(i, p) } else { self.sharp.insert(i, (w, p)).map(|s| s.1) };
                drop_later(old.into_iter().collect(), cx);
            }
            Said::Page(_, None) => {}
        }
    }

    fn unlock(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let p = self.password.read(cx).text().to_owned();
        if let Some(d) = self.desk.as_ref().filter(|_| !p.is_empty()) {
            d.unlock(p);
            self.password.update(cx, |p, cx| p.set_text("", cx));
        }
    }

    fn view(&self) -> (f32, f32) {
        let r = self.room.get().size;
        (f32::from(r.width).max(50.), f32::from(r.height).max(50.))
    }
    /// The page looked at: the one a third of the way down.
    fn page(&self) -> usize {
        self.column.at(self.y + self.view().1 / 3.)
    }

    fn hold_in(&mut self) {
        let (w, h) = self.view();
        self.x = self.x.clamp(0., (self.column.width - w).max(0.));
        self.y = self.y.clamp(0., (self.column.height - h).max(0.));
    }

    /// Lays the pages for the room there is, keeping the place in the text.
    fn lay(&mut self, cx: &mut Context<Self>) {
        let (w, h) = self.view();
        let zoom = match self.fit {
            Fit::Free => self.zoom,
            Fit::Width => {
                let widest = self.sizes.iter().map(|s| s.0).fold(1., f32::max);
                ((w - GAP * 2. - 10.) / widest).clamp(0.1, 2.)
            }
            Fit::Page => {
                let s = self.sizes.get(self.page()).copied().unwrap_or((794., 1123.));
                ((w - GAP * 2. - 10.) / s.0).min((h - GAP * 2.) / s.1).clamp(0.05, 5.)
            }
        };
        self.zoom_at(zoom, (w / 2., 0.), cx);
        self.seen = (w, h);
    }

    /// Another zoom, with the paper under `at` staying there.
    fn zoom_at(&mut self, zoom: f32, at: (f32, f32), cx: &mut Context<Self>) {
        let (w, _) = self.view();
        let i = self.column.at(self.y + at.1);
        let old = self.column.pages.get(i).copied();
        let left = |c: &Column, x: f32, pw: f32| if c.width <= w { (w - pw) / 2. } else { (c.width - pw) / 2. - x };
        // Where on the page the point is, as a part of it.
        let part = old.map(|(top, pw, ph)| ((at.0 - left(&self.column, self.x, pw)) / pw, (self.y + at.1 - top) / ph));
        self.zoom = zoom;
        self.column = Column::new(&self.sizes, zoom);
        if let (Some((px_, py)), Some(&(top, pw, ph))) = (part, self.column.pages.get(i)) {
            self.y = top + py * ph - at.1;
            self.x = if self.column.width <= w { 0. } else { (self.column.width - pw) / 2. + px_ * pw - at.0 };
        }
        self.hold_in();
        self.zoomed += 1;
        let turn = self.zoomed;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |this, cx| {
                if this.zoomed == turn {
                    this.zoomed = 0;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn zoom_by(&mut self, k: f32, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.sizes.is_empty() {
            return;
        }
        let (w, h) = self.view();
        let at = at.map_or((w / 2., h / 2.), |p| (f32::from(p.x - self.room.get().left()), f32::from(p.y - self.room.get().top())));
        self.fit = Fit::Free;
        self.zoom_at((self.zoom * k).clamp(0.1, 5.), at, cx);
    }
    fn set_fit(&mut self, fit: Fit, cx: &mut Context<Self>) {
        let page = self.page();
        self.fit = fit;
        self.lay(cx);
        if fit == Fit::Page {
            self.go(page, cx);
        }
    }

    fn go(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(p) = self.column.pages.get(page.min(self.column.pages.len().saturating_sub(1))) {
            self.y = p.0 - GAP;
            self.hold_in();
            cx.notify();
        }
    }
    fn scroll(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        self.x += dx;
        self.y += dy;
        self.hold_in();
        cx.notify();
    }

    /// Asks for the pages in view as sharp as the screen, then their neighbours and the small ones.
    fn fetch(&mut self, scale: f32, cx: &mut Context<Self>) {
        let Some(desk) = self.desk.clone().filter(|_| !self.sizes.is_empty()) else { return };
        let (_, h) = self.view();
        let seen = self.column.between(self.y, self.y + h);
        let wide = |i: usize| ((self.column.pages[i].1 * scale).round() as u32).max(1);
        let near = seen.start.saturating_sub(2)..(seen.end + 2).min(self.sizes.len());
        let mut list: Vec<Want> = vec![];
        if self.zoomed == 0 {
            list.extend(seen.clone().chain(near.clone().filter(|i| !seen.contains(i))).map(|i| (i, wide(i))).filter(|(i, w)| self.sharp.get(i).is_none_or(|s| s.0 != *w)));
        }
        if self.list {
            let (a, b) = self.small_wanted.get();
            list.extend((a..b.min(self.sizes.len())).filter(|i| !self.small.contains_key(i)).map(|i| (i, SMALL)));
        }
        let gone: Vec<usize> = self.sharp.keys().filter(|i| !near.contains(i)).copied().collect();
        let gone = gone.into_iter().filter_map(|i| self.sharp.remove(&i)).map(|s| s.1).collect();
        drop_later(gone, cx);
        if list != self.asked {
            self.asked.clone_from(&list);
            desk.want(list);
        }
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
        let asked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Deschide".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = asked.await
                && let Some(p) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| this.open(p, window, cx));
            }
        })
        .detach();
    }

    /// Edge prints, searches and copies text, which the reader of Windows cannot.
    fn in_edge(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &self.path
            && !util::run("msedge.exe", &format!("\"{}\"", p.display()), false)
        {
            self.say("N-am putut deschide Edge.", cx);
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        let h = self.view().1;
        match key {
            "o" if m.control => self.choose(window, cx),
            "p" | "f" if m.control => self.in_edge(cx),
            "+" | "=" if m.control => self.zoom_by(1.2, None, cx),
            "-" if m.control => self.zoom_by(1. / 1.2, None, cx),
            "0" if m.control => self.set_fit(Fit::Width, cx),
            "g" if m.control => {
                self.number.update(cx, |n, cx| n.set_text("", cx));
                self.number.focus_handle(cx).focus(window, cx);
            }
            _ if m.control || m.alt || m.platform => {}
            "down" => self.scroll(0., 60., cx),
            "up" => self.scroll(0., -60., cx),
            "right" if self.column.width > self.view().0 => self.scroll(60., 0., cx),
            "left" if self.column.width > self.view().0 => self.scroll(-60., 0., cx),
            "right" => self.go(self.page() + 1, cx),
            "left" => self.go(self.page().saturating_sub(1), cx),
            "space" if m.shift => self.scroll(0., -h * 0.9, cx),
            "pagedown" | "space" => self.scroll(0., h * 0.9, cx),
            "pageup" => self.scroll(0., -h * 0.9, cx),
            "home" => self.go(0, cx),
            "end" => self.scroll(0., f32::MAX / 4., cx),
            "f11" => window.toggle_fullscreen(),
            "escape" if window.is_fullscreen() => window.toggle_fullscreen(),
            _ => {}
        }
    }

    fn tool(id: &'static str, icon: Icon, label: &'static str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> IconButton {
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
            .min_w(px(48.))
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

    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self.path.as_ref().map_or_else(|| TITLE.to_owned(), |p| name(p));
        let ready = !self.sizes.is_empty();
        let typing = self.number.focus_handle(cx).is_focused(window);
        let page = format!("{} / {}", self.page() + 1, self.sizes.len());
        let bar = div().h(theme::h_bar()).flex_none().flex().items_center().gap(theme::s_2()).pl(theme::s_16()).pr(theme::s_8()).child(
            div()
                .id("drag")
                .h_full()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .caption_area(WindowControlArea::Drag)
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(theme::FW_STRONG).child(title)),
        );
        let bar = bar.when(ready, |d| {
            d.child(if typing {
                components::field_frame(true).w(px(72.)).child(self.number.clone()).into_any_element()
            } else {
                Self::word("page", page, "Mergi la o pagină (Ctrl+G)", cx, |this, window, cx| {
                    this.number.update(cx, |n, cx| n.set_text("", cx));
                    this.number.focus_handle(cx).focus(window, cx);
                })
            })
            .child(div().flex_none().w_px().h(theme::s_16()).mx(theme::s_8()).bg(theme::line()))
            .child(Self::word("less", "−".into(), "Mai mic (Ctrl+-)", cx, |t, _, cx| t.zoom_by(1. / 1.2, None, cx)))
            .child(Self::word("zoom", format!("{:.0}%", self.zoom * 100.), "Pe toată lățimea (Ctrl+0)", cx, |t, _, cx| t.set_fit(Fit::Width, cx)))
            .child(Self::word("more", "+".into(), "Mai mare (Ctrl++)", cx, |t, _, cx| t.zoom_by(1.2, None, cx)))
            .child(Self::tool("whole", Icon::PageLine, "Pagina întreagă", cx, |t, _, cx| t.set_fit(Fit::Page, cx)))
            .child(Self::tool("list", Icon::Sidebar, "Paginile", cx, |t, _, cx| {
                t.list = !t.list;
                t.listed = None;
                cx.notify();
            }))
            .child(Self::tool("edge", Icon::External, "Tipărește sau caută, în Edge (Ctrl+P)", cx, |t, _, cx| t.in_edge(cx)))
        });
        bar.child(Self::tool("open", Icon::Folder, "Deschide (Ctrl+O)", cx, Self::choose)).child(div().flex_none().w_px().h(theme::s_16()).mx(theme::s_8()).bg(theme::line())).child(comun::caption_buttons(window))
    }

    fn side(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let e = cx.entity();
        let wanted = Rc::clone(&self.small_wanted);
        div().w(px(SIDE)).flex_none().h_full().border_r_1().border_color(theme::line()).child(
            uniform_list("small", self.sizes.len(), move |range, _, cx| {
                if wanted.replace((range.start, range.end)) != (range.start, range.end) {
                    let e = e.clone();
                    cx.defer(move |cx| e.update(cx, |_, cx| cx.notify()));
                }
                let this = e.read(cx);
                let now = this.page();
                range
                    .map(|i| {
                        let (w, h) = this.sizes[i];
                        let k = (110. / w).min(140. / h);
                        let go = e.clone();
                        div()
                            .id(("small", i))
                            .a11y_toggle(format!("Pagina {}", i + 1), i == now)
                            .h(px(180.))
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(theme::s_4())
                            .cursor_pointer()
                            .on_click(move |_, _, cx| go.update(cx, |t, cx| t.go(i, cx)))
                            .child(
                                div()
                                    .w(px(w * k))
                                    .h(px(h * k))
                                    .bg(gpui::white())
                                    .border_2()
                                    .border_color(if i == now { theme::signal() } else { gpui::rgba(0) })
                                    .children(this.small.get(&i).map(|p| img(Arc::clone(p)).size_full())),
                            )
                            .child(theme::type_detail(div()).child(format!("{}", i + 1)))
                    })
                    .collect()
            })
            .track_scroll(&self.list_scroll)
            .size_full(),
        )
    }

    fn paper(&self, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let middle = || div().size_full().flex().flex_col().items_center().justify_center().gap(theme::s_16());
        if self.failed {
            return middle().child(div().text_color(theme::text_muted()).child("Nu pot citi fișierul ăsta: nu e PDF sau e stricat.")).into_any_element();
        }
        if let Some(wrong) = self.locked {
            return middle()
                .child(svg().path(Icon::Lock.path()).size(px(40.)).text_color(theme::text_subtle()))
                .child(div().text_color(theme::text_muted()).child(if wrong { "Parola nu e bună. Mai încearcă." } else { "PDF-ul ăsta are parolă." }))
                .child(components::field_frame(true).w(px(260.)).child(self.password.clone()))
                .child(Button::new("unlock", "Deschide").variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.unlock(window, cx))))
                .into_any_element();
        }
        if self.path.is_none() {
            return middle()
                .child(svg().path(Icon::KfDocuments.path()).size(px(64.)).text_color(theme::text_subtle()))
                .child(div().text_color(theme::text_muted()).child("Trage aici un PDF."))
                .child(Button::new("choose", "Alege un PDF").variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))))
                .into_any_element();
        }
        let (w, h) = self.view();
        let snap = |v: f32| px((v * scale).round() / scale);
        let all = self.column.between(self.y, self.y + h).map(|i| {
            let (top, pw, ph) = self.column.pages[i];
            let left = if self.column.width <= w { (w - pw) / 2. } else { (self.column.width - pw) / 2. - self.x };
            let picture = self.sharp.get(&i).map(|s| Arc::clone(&s.1)).or_else(|| self.small.get(&i).cloned());
            div().absolute().left(snap(left)).top(snap(top - self.y)).w(snap(pw)).h(snap(ph)).bg(gpui::white()).shadow(theme::elev_2()).children(picture.map(|p| img(p).size_full().object_fit(gpui::ObjectFit::Fill)))
        });
        div().relative().size_full().children(all).children(self.bar().map(|(at, len)| div().absolute().right(px(4.)).top(px(at)).w(px(5.)).h(px(len)).rounded_full().bg(gpui::rgba(0x8080_80a0)))).into_any_element()
    }

    fn bar(&self) -> Option<(f32, f32)> {
        let h = self.view().1;
        let more = self.column.height - h;
        (more > 1.).then(|| {
            let len = (h * h / self.column.height).max(32.);
            (self.y / more * (h - len), len)
        })
    }

    fn press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let y = f32::from(e.position.y - self.room.get().top());
        self.hold = match self.bar() {
            Some((at, len)) if e.position.x > self.room.get().right() - px(14.) => Some(Hold::Bar(if (at..at + len).contains(&y) { y - at } else { len / 2. })),
            _ => Some(Hold::Paper(e.position, (self.x, self.y))),
        };
        self.drag(e.position, cx);
    }
    fn drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        match self.hold {
            Some(Hold::Paper(from, (x, y))) => {
                (self.x, self.y) = (x - f32::from(at.x - from.x), y - f32::from(at.y - from.y));
            }
            Some(Hold::Bar(grab)) => {
                let (h, Some((_, len))) = (self.view().1, self.bar()) else { return };
                self.y = (f32::from(at.y - self.room.get().top()) - grab) / (h - len).max(1.) * (self.column.height - h);
            }
            None => return,
        }
        self.hold_in();
        cx.notify();
    }
}

impl Render for Pdfs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        if !self.sizes.is_empty() && self.view() != self.seen {
            self.lay(cx);
        }
        let page = self.page();
        if self.list && !self.sizes.is_empty() && self.listed != Some(page) {
            self.listed = Some(page);
            self.list_scroll.scroll_to_item(page, gpui::ScrollStrategy::Center);
        }
        self.fetch(window.scale_factor(), cx);
        let full = window.is_fullscreen();
        let paper = self.paper(window.scale_factor(), cx);
        let side = (self.list && !full && !self.sizes.is_empty()).then(|| self.side(cx).into_any_element());
        let (room, e) = (Rc::clone(&self.room), cx.entity());
        let held = self.hold.is_some();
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
                            .id("paper")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .when(!self.sizes.is_empty(), |d| {
                                d.on_mouse_down(MouseButton::Left, cx.listener(Self::press)).on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                                    let by = e.delta.pixel_delta(px(33.));
                                    let (dx, dy) = (f32::from(by.x), f32::from(by.y));
                                    if e.modifiers.control {
                                        this.zoom_by(if dy > 0. { 1.12 } else { 1. / 1.12 }, Some(e.position), cx);
                                    } else if e.modifiers.shift && dx == 0. {
                                        this.scroll(-dy, 0., cx);
                                    } else {
                                        this.scroll(-dx, -dy, cx);
                                    }
                                }))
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
                                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                            if phase == gpui::DispatchPhase::Capture {
                                                end.update(cx, |this, cx| {
                                                    this.hold = None;
                                                    cx.notify();
                                                });
                                            }
                                        });
                                    },
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .child(paper),
                    ),
            )
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(px(28.)).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("say", self.note_at),
                    0.,
                    motion::SLIDE,
                ))
            }))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Fila - PDF", "Fila", "PDF-urile mele"], folder: "PdfurileMele", file: "pdfuri.exe", about: "Citește PDF-uri", opens: Some(comun::install::Opens { kind: "PDF", extensions: &["pdf"] }) };
    if me.started_for_setup() {
        return;
    }
    let open = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        components::dialog::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(1080.), px(900.)), size(px(620.), px(420.)), cx), |window, cx| {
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
