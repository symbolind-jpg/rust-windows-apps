//! Photos: one picture, its neighbours a key away, in Arke's design.
//!
//! Pictures are read on two threads, the one shown first, then the next and the one before.
//! Zooming and panning glide to where they are asked to go; everything else is still.
#![windows_subsystem = "windows"]

mod disk;
mod file;

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, Dialog, DialogButtons, IconButton};
use arke_ui::keynav;
use arke_ui::motion;
use arke_ui::theme::{self, UiFont as _};
use comun::files::Ask;
use comun::menu;
use gpui::{
    AnyElement, App, Context, ExternalPaths, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Point, RenderImage, ScrollEvent, SharedString, Size,
    StyledImage as _, Window, WindowControlArea, div, img, point, prelude::*, px, size, svg,
};
use smooth_platform::{image::Pixels, util};

use file::{Picture, Read};

const TITLE: &str = "Photos";
const ID: &str = "PozeleMele";
const STRIP: f32 = 76.;
const THUMB: f32 = 56.;
const PANEL: f32 = 300.;
/// The closest a picture is looked at: this many screen pixels for one of its own.
const CLOSEST: f32 = 16.;

/// Work for threads: the newest wish replaces the older ones not started yet.
struct Queue<T>(Mutex<(Vec<T>, HashSet<T>)>, Condvar);

impl<T: Clone + Eq + Hash> Queue<T> {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new((vec![], HashSet::new())), Condvar::new()))
    }
    fn want(&self, list: Vec<T>) {
        if let Ok(mut s) = self.0.lock() {
            s.0 = list;
            self.1.notify_all();
        }
    }
    /// The first wish nobody is on; waits for one.
    fn next(&self) -> Option<T> {
        let mut s = self.0.lock().ok()?;
        loop {
            if let Some(i) = s.0.iter().position(|t| !s.1.contains(t)) {
                let t = s.0.remove(i);
                s.1.insert(t.clone());
                return Some(t);
            }
            s = self.1.wait(s).ok()?;
        }
    }
    fn done(&self, t: &T) {
        if let Ok(mut s) = self.0.lock() {
            s.1.remove(t);
        }
    }
}

enum Msg {
    Folder(PathBuf, Vec<PathBuf>),
    Picture(PathBuf, Read),
    Thumb(PathBuf, Option<Pixels>),
    Turned(PathBuf, u64, Option<Box<Picture>>),
    Kept(PathBuf, std::io::Result<Option<PathBuf>>),
    Recycled(PathBuf, bool),
}

enum Shot {
    Ready(Box<Picture>),
    TooLarge,
    Failed,
}

/// Where the picture is drawn: its size on screen for one of its pixels, and how far its middle
/// is from the middle of the stage.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Pose {
    scale: f32,
    x: f32,
    y: f32,
}

/// The pose asked for, held so that no edge comes further in than it must.
fn held(p: Pose, stage: Size<f32>, w: f32, h: f32) -> Pose {
    let room = |shown: f32, stage: f32| ((shown - stage) / 2.).max(0.);
    let (rx, ry) = (room(w * p.scale, stage.width), room(h * p.scale, stage.height));
    Pose { scale: p.scale, x: p.x.clamp(-rx, rx), y: p.y.clamp(-ry, ry) }
}

/// The same picture `to` the new scale, with what is under `at` (from the stage's middle) staying
/// under it.
fn zoomed(p: Pose, to: f32, at: Point<f32>) -> Pose {
    let k = to / p.scale;
    Pose { scale: to, x: at.x - (at.x - p.x) * k, y: at.y - (at.y - p.y) * k }
}

struct Photos {
    menu: Option<menu::Menu<Self>>,
    focus: FocusHandle,
    files: Vec<PathBuf>,
    at: usize,
    shots: HashMap<PathBuf, Shot>,
    thumbs: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    pictures: Arc<Queue<PathBuf>>,
    small: Arc<Queue<PathBuf>>,
    current: Arc<Mutex<Option<PathBuf>>>,
    answers: flume::Sender<Msg>,
    /// The picture on the stage: the one before stays until the next can be drawn.
    shown: Option<PathBuf>,
    /// The picture as turned here, not kept yet.
    turned: Option<(PathBuf, Box<Picture>)>,
    turns: u64,
    /// `None`: as large as fits.
    asked: Option<Pose>,
    pose: Pose,
    stage: Size<f32>,
    snap: bool,
    last_frame: Option<Instant>,
    grabbed: Option<(Point<gpui::Pixels>, Pose)>,
    info: bool,
    strip: bool,
    deleting: bool,
    note: Option<SharedString>,
    note_at: usize,
}

fn thumb(p: Pixels) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(p.w, p.h, p.bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

fn drop_later(images: Vec<Arc<RenderImage>>, cx: &mut App) {
    // Dropping the reference alone would leave the texture on the graphics card.
    cx.defer(move |cx| {
        for i in images {
            cx.drop_image(i, None);
        }
    });
}

/// Windows asks with which program.
fn open_elsewhere(path: &Path) {
    util::run("rundll32.exe", &format!("shell32.dll,OpenAs_RunDLL {}", path.display()), false);
}

fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The pictures of a folder, in the order File Explorer has them by name.
fn folder(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| file::is_picture(&e.path()) && e.file_type().is_ok_and(|t| !t.is_dir()))
        .map(|e| (e.file_name().to_string_lossy().to_lowercase(), e.path()))
        .collect();
    all.sort_by(|a, b| arke_core::sort::natural_cmp(&a.0, &b.0));
    all.into_iter().map(|a| a.1).collect()
}

fn megabytes(b: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "shown with one decimal")]
    let mb = b as f64 / 1024. / 1024.;
    if mb < 1. { format!("{} KB", b.div_ceil(1024)) } else { format!("{mb:.1} MB").replace('.', if comun::lang::romanian() { "," } else { "." }) }
}

impl Photos {
    fn new(open: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (answers, answered) = flume::unbounded::<Msg>();
        let (pictures, small) = (Queue::<PathBuf>::new(), Queue::<PathBuf>::new());
        let current = Arc::new(Mutex::new(None));
        for _ in 0..2 {
            let (q, a, now, svg) = (Arc::clone(&pictures), answers.clone(), Arc::clone(&current), cx.svg_renderer());
            util::thread("picture", move || {
                while let Some(path) = q.next() {
                    let ahead = now.lock().map_or(true, |n| n.as_ref() != Some(&path));
                    let read = file::read(&path, &svg, ahead);
                    q.done(&path);
                    if a.send(Msg::Picture(path, read)).is_err() {
                        return;
                    }
                }
            });
            let (q, a, svg) = (Arc::clone(&small), answers.clone(), cx.svg_renderer());
            util::thread("thumb", move || {
                while let Some(path) = q.next() {
                    let t = file::small(&path, &svg);
                    q.done(&path);
                    if a.send(Msg::Thumb(path, t)).is_err() {
                        return;
                    }
                }
            });
        }
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(first) = answered.recv_async().await {
                let batch: Vec<Msg> = std::iter::once(first).chain(answered.try_iter()).collect();
                let done = this.update_in(cx, |this, window, cx| {
                    for m in batch {
                        this.answer(m, window, cx);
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
        let mut this = Self {
            focus: cx.focus_handle(),
            files: vec![],
            at: 0,
            shots: HashMap::new(),
            thumbs: HashMap::new(),
            pictures,
            small,
            current,
            answers,
            shown: None,
            turned: None,
            turns: 0,
            asked: None,
            pose: Pose::default(),
            stage: size(0., 0.),
            snap: true,
            last_frame: None,
            grabbed: None,
            info: false,
            strip: true,
            deleting: false,
            note: None,
            note_at: 0,
            menu: None,
        };
        this.focus.focus(window, cx);
        if let Some(p) = open {
            this.open(p, window, cx);
        }
        this
    }

    /// Shows a picture and learns what else is in its folder; or the first picture of a folder.
    fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        let is_dir = path.is_dir();
        let dir = if is_dir { path.clone() } else { path.parent().map(Path::to_owned).unwrap_or_default() };
        self.files = if is_dir { vec![] } else { vec![path.clone()] };
        self.go(0, window, cx);
        let a = self.answers.clone();
        util::thread("folder", move || {
            let all = folder(&dir);
            let _ = a.send(Msg::Folder(path, all));
        });
    }

    fn path(&self) -> Option<&PathBuf> {
        self.files.get(self.at)
    }

    fn go(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.at = to.min(self.files.len().saturating_sub(1));
        self.turned = None;
        self.turns += 1;
        self.asked = None;
        self.grabbed = None;
        let title = self.path().map_or_else(|| TITLE.to_owned(), |p| format!("{} · {TITLE}", name(p)));
        window.set_window_title(&title);
        self.fetch(cx);
        self.settle();
        cx.notify();
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(to) = self.at.checked_add_signed(by).filter(|t| *t < self.files.len()) {
            self.go(to, window, cx);
        }
    }

    /// Asks for the picture and its neighbours, and lets go of the others.
    fn fetch(&mut self, cx: &mut Context<Self>) {
        let around = [Some(self.at), self.at.checked_add(1), self.at.checked_sub(1)];
        let near: Vec<PathBuf> = around.into_iter().flatten().filter_map(|i| self.files.get(i).cloned()).collect();
        if let Ok(mut c) = self.current.lock() {
            c.clone_from(&near.first().cloned());
        }
        let gone: Vec<PathBuf> = self.shots.keys().filter(|p| !near.contains(p) && Some(*p) != self.shown.as_ref()).cloned().collect();
        let mut free = vec![];
        for p in gone {
            if let Some(Shot::Ready(p)) = self.shots.remove(&p) {
                free.extend(p.levels);
            }
        }
        drop_later(free, cx);
        // A neighbour that was too large to read ahead is read now that it is looked at.
        if let Some(first) = near.first()
            && matches!(self.shots.get(first), Some(Shot::TooLarge))
        {
            self.shots.remove(first);
        }
        self.pictures.want(near.into_iter().filter(|p| !self.shots.contains_key(p)).collect());
    }

    /// Puts the picture asked for on the stage once it is there.
    fn settle(&mut self) {
        let Some(p) = self.path().cloned() else {
            self.shown = None;
            return;
        };
        if self.shown.as_ref() != Some(&p) && matches!(self.shots.get(&p), Some(Shot::Ready(_) | Shot::Failed)) {
            self.shown = Some(p);
            self.snap = true;
        }
    }

    fn answer(&mut self, m: Msg, window: &mut Window, cx: &mut Context<Self>) {
        match m {
            Msg::Folder(asked, all) => {
                let now = self.path().cloned();
                if now.is_none() && asked.is_dir() {
                    self.files = all;
                    if self.files.is_empty() {
                        self.say(comun::t("În folderul ăsta nu sunt poze."), cx);
                    }
                    self.go(0, window, cx);
                } else if now.as_ref() == Some(&asked) {
                    // A file of a kind the folder's list leaves out is still shown, alone at the front.
                    let same = |p: &PathBuf| p.as_os_str().eq_ignore_ascii_case(asked.as_os_str());
                    self.files = all;
                    match self.files.iter().position(same) {
                        Some(i) => {
                            self.at = i;
                            self.files[i] = asked;
                        }
                        None => {
                            self.files.insert(0, asked);
                            self.at = 0;
                        }
                    }
                    self.fetch(cx);
                }
            }
            Msg::Picture(path, read) => {
                let near = self.files.iter().position(|p| *p == path).is_some_and(|i| i.abs_diff(self.at) <= 1);
                let is_current = self.path() == Some(&path);
                match read {
                    Read::Picture(p) if near => {
                        if let Some(Shot::Ready(old)) = self.shots.insert(path, Shot::Ready(p)) {
                            drop_later(old.levels, cx);
                        }
                    }
                    Read::TooLarge if near => {
                        self.shots.insert(path, Shot::TooLarge);
                        if is_current {
                            self.fetch(cx);
                        }
                    }
                    Read::Failed if near => {
                        self.shots.insert(path, Shot::Failed);
                    }
                    _ => {}
                }
                self.settle();
                // The one that was held while the next was read can go now.
                self.fetch(cx);
            }
            Msg::Thumb(path, t) => {
                self.thumbs.insert(path, t.and_then(thumb));
            }
            Msg::Turned(path, turn, p) => {
                if turn == self.turns
                    && self.path() == Some(&path)
                    && let Some(p) = p
                {
                    if let Some((_, old)) = self.turned.replace((path, p)) {
                        drop_later(old.levels, cx);
                    }
                    self.asked = None;
                    self.snap = true;
                }
            }
            Msg::Kept(path, Ok(copy)) => {
                self.say(copy.as_ref().map_or_else(|| comun::t("Am salvat rotirea.").to_owned(), |c| comun::f("Am salvat o copie: {}", &[&name(c)])), cx);
                if let Some(copy) = copy {
                    // On to the copy, where nothing is left to save.
                    if let Some(i) = self.files.iter().position(|p| *p == path) {
                        self.files.insert(i + 1, copy);
                        if i == self.at {
                            self.go(i + 1, window, cx);
                        } else if i < self.at {
                            self.at += 1;
                        }
                    }
                } else if let Some((p, kept)) = self.turned.take() {
                    // What is on the stage is now what the file holds.
                    if let Some(Shot::Ready(old)) = self.shots.insert(p.clone(), Shot::Ready(kept)) {
                        drop_later(old.levels, cx);
                    }
                    if let Some(Some(t)) = self.thumbs.remove(&p) {
                        drop_later(vec![t], cx);
                    }
                }
            }
            Msg::Kept(_, Err(_)) => self.say(comun::t("Nu pot scrie în folderul ăsta, deci n-am salvat."), cx),
            Msg::Recycled(path, true) => {
                if let Some(i) = self.files.iter().position(|p| *p == path) {
                    self.files.remove(i);
                    let to = if i < self.at { self.at - 1 } else { self.at };
                    self.go(to, window, cx);
                }
                self.say(comun::t("Am mutat poza în Coș."), cx);
            }
            Msg::Recycled(_, false) => self.say(comun::t("Poza a rămas la locul ei."), cx),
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

    /// What is on the stage.
    fn picture(&self) -> Option<&Picture> {
        let shown = self.shown.as_ref()?;
        if let Some((p, t)) = &self.turned
            && p == shown
        {
            return Some(t);
        }
        match self.shots.get(shown)? {
            Shot::Ready(p) => Some(p),
            _ => None,
        }
    }

    /// The picture as large as fits, never larger than it is (a drawing has no size of its own).
    fn fit(&self, window: &Window) -> Pose {
        let Some(p) = self.picture() else { return Pose { scale: 1., x: 0., y: 0. } };
        #[expect(clippy::cast_precision_loss, reason = "pixels on a screen")]
        let whole = (self.stage.width / p.w as f32).min(self.stage.height / p.h as f32);
        Pose { scale: if p.drawing { whole } else { whole.min(1. / window.scale_factor()) }.max(0.0001), x: 0., y: 0. }
    }

    fn goal(&self, window: &Window) -> Pose {
        self.asked.unwrap_or_else(|| self.fit(window))
    }

    fn zoom_to(&mut self, scale: f32, at: Point<f32>, window: &Window, cx: &mut Context<Self>) {
        let Some((w, h)) = self.picture().map(|p| (p.w as f32, p.h as f32)) else { return };
        let fit = self.fit(window);
        let scale = scale.min((CLOSEST / window.scale_factor()).max(fit.scale));
        self.asked = (scale > fit.scale * 1.001).then(|| held(zoomed(self.goal(window), scale, at), self.stage, w, h));
        cx.notify();
    }

    fn zoom_by(&mut self, k: f32, at: Point<f32>, window: &Window, cx: &mut Context<Self>) {
        self.zoom_to(self.goal(window).scale * k, at, window, cx);
    }

    /// Between as large as fits and its own size.
    fn toggle_zoom(&mut self, at: Point<f32>, window: &Window, cx: &mut Context<Self>) {
        if self.asked.is_some() {
            self.asked = None;
            cx.notify();
        } else {
            let (real, fit) = (1. / window.scale_factor(), self.fit(window).scale);
            self.zoom_to(if real > fit * 1.05 { real } else { fit * 2.5 }, at, window, cx);
        }
    }

    fn turn(&mut self, right: bool, cx: &mut Context<Self>) {
        let (Some(path), Some(p)) = (self.shown.clone(), self.picture().cloned()) else { return };
        if self.path() != Some(&path) {
            return;
        }
        self.turns += 1;
        let (turn, a) = (self.turns, self.answers.clone());
        util::thread("turn", move || {
            let t = file::turned(&p, right).map(Box::new);
            let _ = a.send(Msg::Turned(path, turn, t));
        });
        cx.notify();
    }

    fn keep(&mut self, _: &mut Context<Self>) {
        let Some((path, p)) = self.turned.clone() else { return };
        let a = self.answers.clone();
        util::thread("keep", move || {
            let done = if file::is_jpeg(&path) { disk::keep_turn(&path, p.orientation) } else { Ok(false) };
            let done = done.and_then(|kept| if kept { Ok(None) } else { disk::save_copy(&path, &p).map(Some) });
            let _ = a.send(Msg::Kept(path, done));
        });
    }

    fn recycle(&mut self, cx: &mut Context<Self>) {
        self.deleting = false;
        if let Some(path) = self.path().cloned() {
            let a = self.answers.clone();
            // Its own kind of COM thread, which the shell's file work asks for.
            std::thread::spawn(move || {
                let done = comun::disk::recycle(&path).is_ok();
                let _ = a.send(Msg::Recycled(path, done));
            });
        }
        cx.notify();
    }

    fn copy(&mut self, window: &Window, cx: &mut Context<Self>) {
        use raw_window_handle::RawWindowHandle;
        let (Some(path), Some(p)) = (&self.shown, self.picture()) else { return };
        let owner = match raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
            _ => return,
        };
        let done = disk::copy(owner, path, p).is_ok();
        self.say(if done { comun::t("Am copiat poza.") } else { comun::t("N-am putut copia poza.") }, cx);
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = comun::files::open(Ask { title: comun::t("Alege o poză").into(), kinds: &[("Poze", file::EXTENSIONS)], dir: self.path().and_then(|p| p.parent()).map(Path::to_owned), ..Ask::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(paths) = asked.await
                && let Some(p) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| this.open(p, window, cx));
            }
        })
        .detach();
    }

    /// The menu of the right button.
    fn items(&self, window: &Window, _: &Context<Self>) -> Vec<menu::Item<Self>> {
        use menu::Item;
        if self.deleting {
            return vec![];
        }
        let other = Item::new(comun::t("Deschide altă poză…"), |this: &mut Self, window, cx| this.choose(window, cx)).icon(Icon::Open).keys("Ctrl+O");
        let full = Item::new(comun::t("Pe tot ecranul"), |_: &mut Self, window, _| window.toggle_fullscreen()).icon(Icon::Fullscreen).keys("F").on(window.is_fullscreen());
        let Some(path) = self.path() else { return vec![other, full] };
        let there = self.picture().is_some();
        let real = (self.goal(window).scale - 1. / window.scale_factor()).abs() < 0.001;
        let mut all = vec![Item::new(comun::t("Copiază poza"), |this: &mut Self, window, cx| this.copy(window, cx)).icon(Icon::Image).keys("Ctrl+C").can(there)];
        all.extend(menu::file_items(path, |this: &mut Self, text, cx| this.say(text, cx)));
        all.extend([
            Item::line(),
            Item::new(comun::t("Rotește la dreapta"), |this: &mut Self, _, cx| this.turn(true, cx)).icon(Icon::Redo).keys("R").can(there),
            Item::new(comun::t("Rotește la stânga"), |this: &mut Self, _, cx| this.turn(false, cx)).icon(Icon::Undo).keys("Shift+R").can(there),
        ]);
        if self.turned.as_ref().is_some_and(|t| Some(&t.0) == self.path()) {
            all.push(Item::new(if file::is_jpeg(path) { comun::t("Salvează rotirea") } else { comun::t("Salvează o copie rotită") }, |this: &mut Self, _, cx| this.keep(cx)).icon(Icon::Save).keys("Ctrl+S"));
        }
        let open_with = path.clone();
        all.extend([
            Item::line(),
            Item::new(comun::t("Cât încape în fereastră"), |this: &mut Self, _, cx| {
                this.asked = None;
                cx.notify();
            })
            .keys("0")
            .on(self.asked.is_none())
            .can(there),
            Item::new(comun::t("La mărimea ei"), |this: &mut Self, window, cx| this.zoom_to(1. / window.scale_factor(), point(0., 0.), window, cx)).keys("1").on(self.asked.is_some() && real).can(there),
            full,
            Item::new(comun::t("Informații"), |this: &mut Self, _, cx| {
                this.info = !this.info;
                cx.notify();
            })
            .icon(Icon::Info)
            .keys("I")
            .on(self.info),
            Item::line(),
            other,
            Item::new(comun::t("Deschide cu alt program…"), move |_: &mut Self, _, _| open_elsewhere(&open_with)).icon(Icon::OpenWith),
            Item::line(),
            Item::new(comun::t("Mută în Coș"), |this: &mut Self, _, cx| {
                this.deleting = true;
                cx.notify();
            })
            .icon(Icon::Trash)
            .keys("Delete")
            .danger(),
        ]);
        all
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if self.deleting {
            match key {
                "escape" => self.deleting = false,
                "tab" if m.shift => keynav::prev(window, cx),
                "tab" => keynav::next(window, cx),
                _ => {}
            }
            cx.notify();
            return;
        }
        let middle = point(0., 0.);
        match key {
            "c" if m.control => self.copy(window, cx),
            "o" if m.control => self.choose(window, cx),
            "s" if m.control => self.keep(cx),
            _ if m.control || m.alt || m.platform => {}
            "left" | "pageup" | "up" => self.step(-1, window, cx),
            "right" | "pagedown" | "down" | "space" => self.step(1, window, cx),
            "home" => self.go(0, window, cx),
            "end" => self.go(usize::MAX, window, cx),
            "+" | "=" => self.zoom_by(1.4, middle, window, cx),
            "-" => self.zoom_by(1. / 1.4, middle, window, cx),
            "0" => {
                self.asked = None;
                cx.notify();
            }
            "1" => self.zoom_to(1. / window.scale_factor(), middle, window, cx),
            "r" => self.turn(!m.shift, cx),
            "i" => {
                self.info = !self.info;
                cx.notify();
            }
            "f" | "f11" | "enter" => window.toggle_fullscreen(),
            "delete" if self.path().is_some() => {
                self.deleting = true;
                cx.notify();
            }
            "escape" if window.is_fullscreen() => window.toggle_fullscreen(),
            "escape" if self.asked.is_some() => {
                self.asked = None;
                cx.notify();
            }
            "escape" => window.remove_window(),
            _ => {}
        }
    }

    /// Moves the drawn pose towards the one asked for, and asks for the next frame until it is there.
    fn glide(&mut self, window: &Window) {
        let goal = self.goal(window);
        let now = Instant::now();
        let dt = self.last_frame.map_or(1. / 120., |l| now.duration_since(l).as_secs_f32().min(0.05));
        if std::mem::take(&mut self.snap) || self.grabbed.is_some() || !motion::enabled() || self.pose.scale <= 0. {
            self.pose = goal;
        } else {
            let k = 1. - (-dt * 20.).exp();
            let near = |a: f32, b: f32, by: f32| (a - b).abs() < by;
            // Scale by steps of the same proportion, so in and out feel alike.
            self.pose.scale *= (goal.scale / self.pose.scale).powf(k);
            self.pose.x += (goal.x - self.pose.x) * k;
            self.pose.y += (goal.y - self.pose.y) * k;
            if near(self.pose.scale / goal.scale, 1., 0.0008) && near(self.pose.x, goal.x, 0.3) && near(self.pose.y, goal.y, 0.3) {
                self.pose = goal;
            }
        }
        if self.pose == goal {
            self.last_frame = None;
        } else {
            self.last_frame = Some(now);
            window.request_animation_frame();
        }
    }

    fn tool(id: &'static str, icon: Icon, label: &'static str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> IconButton {
        IconButton::new(id, icon, label)
            .tooltip(move |_, cx| cx.new(|_| comun::Hint(label.into())).into())
            .on_click(cx.listener(move |this, _, window, cx| {
                act(this, window, cx);
                this.focus.focus(window, cx);
            }))
    }

    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let there = self.path().is_some();
        let title = self.path().map_or_else(|| TITLE.to_owned(), |p| name(p));
        let place = (self.files.len() > 1).then(|| comun::f("{} din {}", &[&(self.at + 1), &self.files.len()]));
        let zoom = self.picture().filter(|p| !p.drawing).map(|_| format!("{:.0}%", self.goal(window).scale * window.scale_factor() * 100.));
        let quiet = |t: String| div().flex_none().text_color(theme::text_subtle()).text_size(theme::fs_12()).child(t);
        div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_2())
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
                    .gap(theme::s_12())
                    .caption_area(WindowControlArea::Drag)
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(theme::FW_STRONG).child(title))
                    .children(place.map(quiet))
                    .children(zoom.map(quiet)),
            )
            .when(there, |d| {
                d.child(Self::tool("turn", Icon::Redo, comun::t("Rotește (R)"), cx, |this, _, cx| this.turn(true, cx)))
                    .child(Self::tool("copy", Icon::Copy, comun::t("Copiază (Ctrl+C)"), cx, |this, window, cx| this.copy(window, cx)))
                    .child(Self::tool("info", Icon::Info, comun::t("Informații (I)"), cx, |this, _, cx| {
                        this.info = !this.info;
                        cx.notify();
                    }))
                    .child(Self::tool("full", Icon::Fullscreen, comun::t("Pe tot ecranul (F)"), cx, |_, window, _| window.toggle_fullscreen()))
                    .child(Self::tool("delete", Icon::Trash, comun::t("Mută în Coș (Delete)"), cx, |this, _, cx| {
                        this.deleting = true;
                        cx.notify();
                    }))
                    .child(div().flex_none().w_px().h(theme::s_16()).mx(theme::s_8()).bg(theme::line()))
            })
            .child(comun::caption_buttons(window))
    }

    /// From the stage's middle, in the stage's own measure.
    fn from_middle(&self, at: Point<gpui::Pixels>, top: f32) -> Point<f32> {
        point(f32::from(at.x) - self.stage.width / 2., f32::from(at.y) - top - self.stage.height / 2.)
    }

    fn side(&self, id: &'static str, next: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let there = if next { self.at + 1 < self.files.len() } else { self.at > 0 };
        there.then(|| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(72.))
                .when(next, |d| d.right_0())
                .when(!next, |d| d.left_0())
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.)
                .hover(|s| s.opacity(1.))
                .child(
                    div()
                        .id(id)
                        .a11y_button(if next { comun::t("Poza următoare") } else { comun::t("Poza dinainte") })
                        .size(px(44.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme::R_FULL)
                        .bg(theme::overlay())
                        .shadow(theme::elev_float())
                        .cursor_pointer()
                        .child(svg().path(if next { Icon::ArrowRight } else { Icon::ArrowLeft }.path()).size(theme::icon_lg()).text_color(theme::text()))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.step(if next { 1 } else { -1 }, window, cx);
                            this.focus.focus(window, cx);
                        })),
                )
                .into_any_element()
        })
    }

    fn stage(&self, top: f32, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut middle: Vec<AnyElement> = vec![];
        if let Some(p) = self.picture() {
            #[expect(clippy::cast_precision_loss, reason = "pixels on a screen")]
            let (w, h) = (p.w as f32 * self.pose.scale, p.h as f32 * self.pose.scale);
            let wide = w * window.scale_factor();
            let level = p.levels.iter().rev().find(|l| l.size(0).width.0 as f32 >= wide * 0.98).or(p.levels.first());
            // A black logo on black, or a white one on white, gets something to be seen on.
            let behind = p.ink.and_then(|ink| match theme::is_dark() {
                true if ink < 0.35 => Some(gpui::rgb(0xd6d6d6)),
                false if ink > 0.8 => Some(gpui::rgb(0x3a3a3a)),
                _ => None,
            });
            if let Some(level) = level {
                middle.push(
                    div()
                        .absolute()
                        .left(px((self.stage.width - w) / 2. + self.pose.x))
                        .top(px((self.stage.height - h) / 2. + self.pose.y))
                        .w(px(w))
                        .h(px(h))
                        .when_some(behind, |d, c| d.bg(c))
                        // The name is what makes a moving picture move; its own, so each starts from its beginning.
                        .child(img(Arc::clone(level)).id(("picture", level.id.0)).size_full().object_fit(ObjectFit::Fill))
                        .into_any_element(),
                );
            }
        } else {
            let failed = self.shown.is_some() && self.shown.as_ref() == self.path();
            let words = |t: &'static str, s: &'static str| {
                div().flex().flex_col().items_center().gap(theme::s_4()).child(theme::type_page_section(div()).child(t)).child(div().text_color(theme::text_muted()).child(s))
            };
            let content = if failed {
                let path = self.shown.clone().unwrap_or_default();
                words(comun::t("Poza asta nu se deschide"), comun::t("Fișierul e stricat sau e de un fel pe care Windows nu-l știe."))
                    .child(div().pt(theme::s_12()).child(Button::new("other", comun::t("Deschide cu alt program")).on_click(move |_, _, _| open_elsewhere(&path))))
            } else if self.path().is_none() {
                words(comun::t("Nicio poză deschisă"), comun::t("Trage una aici sau alege-o."))
                    .child(div().pt(theme::s_12()).child(Button::new("choose", comun::t("Alege o poză")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.choose(window, cx)))))
            } else {
                div()
            };
            middle.push(div().size_full().flex().items_center().justify_center().child(content).into_any_element());
        }
        let zoomed = self.asked.is_some();
        div()
            .id("stage")
            .relative()
            .flex_none()
            .w(px(self.stage.width))
            .h(px(self.stage.height))
            .overflow_hidden()
            // The question is read over it.
            .when(self.deleting, |d| d.opacity(0.35))
            .when(zoomed && self.grabbed.is_none(), |d| d.cursor_grab())
            .when(self.grabbed.is_some(), |d| d.cursor_grabbing())
            .on_scroll(cx.listener(move |this, e: &ScrollEvent, window, cx| {
                let turned = f32::from(e.delta.pixel_delta(px(40.)).y);
                let at = this.from_middle(e.position, top);
                this.zoom_by((turned * 0.0024).exp(), at, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    if e.click_count == 2 {
                        let at = this.from_middle(e.position, top);
                        this.toggle_zoom(at, window, cx);
                    } else if this.asked.is_some() {
                        this.grabbed = Some((e.position, this.goal(window)));
                        cx.notify();
                    }
                }),
            )
            .children(middle)
            .children(self.side("before", false, cx))
            .children(self.side("next", true, cx))
    }

    fn film(&mut self, width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a small count")]
        let fits = ((width - 24.) / (THUMB + 6.)).max(1.) as usize;
        let first = self.at.saturating_sub(fits / 2).min(self.files.len().saturating_sub(fits));
        let seen: Vec<(usize, PathBuf)> = self.files.iter().cloned().enumerate().skip(first).take(fits).collect();
        let mut wanted: Vec<(usize, PathBuf)> = seen.iter().filter(|(_, p)| !self.thumbs.contains_key(p)).cloned().collect();
        wanted.sort_by_key(|(i, _)| i.abs_diff(self.at));
        self.small.want(wanted.into_iter().map(|w| w.1).collect());
        if self.thumbs.len() > 400 {
            let mut free = vec![];
            self.thumbs.retain(|p, t| {
                let keep = seen.iter().any(|s| s.1 == *p);
                if !keep {
                    free.extend(t.take());
                }
                keep
            });
            drop_later(free, cx);
        }
        let tiles = seen.into_iter().map(|(i, p)| {
            let on = i == self.at;
            let picture = self.thumbs.get(&p).cloned().flatten();
            div()
                .id(("thumb", i))
                .a11y_toggle(name(&p), on)
                .size(px(THUMB))
                .flex_none()
                .rounded(theme::r_8())
                .overflow_hidden()
                .bg(theme::wash())
                .cursor_pointer()
                .border_2()
                .border_color(if on { theme::signal() } else { theme::clear() })
                .when(!on, |d| d.opacity(0.65).hover(|s| s.opacity(1.)))
                .children(picture.map(|t| img(t).size_full().rounded(theme::r_4()).object_fit(ObjectFit::Cover)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.go(i, window, cx);
                    this.focus.focus(window, cx);
                }))
        });
        div().h(px(STRIP)).flex_none().w_full().flex().items_center().justify_center().gap(px(6.)).border_t_1().border_color(theme::line()).children(tiles.collect::<Vec<_>>())
    }

    fn panel(&self) -> impl IntoElement + use<> {
        let line = |what: &'static str, value: String| div().flex().flex_col().child(theme::type_detail(div()).child(what)).child(div().child(value));
        let path = self.shown.clone().unwrap_or_default();
        let mut all = div().id("info-panel").w(px(PANEL)).h_full().flex_none().overflow_y_scroll().p(theme::s_16()).flex().flex_col().gap(theme::s_16()).border_l_1().border_color(theme::line());
        all = all.child(theme::type_page_section(div()).child(comun::t("Informații"))).child(line(comun::t("Nume"), name(&path)));
        if let Some(p) = self.picture() {
            if !p.drawing {
                let mp = f64::from(p.w) * f64::from(p.h) / 1e6;
                all = all.child(line(comun::t("Mărime"), if mp >= 1. { comun::f("{} × {} ({} megapixeli)", &[&p.w, &p.h, &format!("{mp:.0}")]) } else { format!("{} × {}", p.w, p.h) }));
            }
            all = all.child(line(comun::t("Cât ocupă"), megabytes(p.facts.bytes)));
            all = all.children(p.facts.taken.clone().map(|t| line(comun::t("Făcută"), t)));
            all = all.children(p.facts.changed.clone().map(|t| line(comun::t("Modificată"), t)));
            all = all.children(p.facts.camera.clone().map(|t| line(comun::t("Cu"), t)));
        }
        all.child(line(comun::t("Folder"), path.parent().map(name).unwrap_or_default()))
            .child(div().child(Button::new("reveal", comun::t("Arată în folder")).on_click(move |_, _, _| util::reveal(&path.to_string_lossy()))))
    }

    fn question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let title = comun::f("Muți „{}” în Coș?", &[&name(self.path()?)]);
        self.deleting.then(|| {
            let cancel = Button::new("no", comun::t("Las-o")).key_stop().on_click(cx.listener(|this, _, window, cx| {
                this.deleting = false;
                this.focus.focus(window, cx);
                cx.notify();
            }));
            let ok = Button::new("yes", comun::t("Mută în Coș")).key_stop().on_click(cx.listener(|this, _, window, cx| {
                this.recycle(cx);
                this.focus.focus(window, cx);
            }));
            let e = cx.entity();
            Dialog::new("ask", title)
                .alert(true)
                .message(comun::t("O poți lua înapoi din Coș."))
                .on_dismiss(move |_, _, cx| {
                    e.update(cx, |this, cx| {
                        this.deleting = false;
                        cx.notify();
                    });
                })
                .buttons(DialogButtons::new(cancel, ok).danger(true))
                .into_any_element()
        })
    }
}

impl Render for Photos {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let full = window.is_fullscreen();
        let view = window.viewport_size();
        let (top, gap) = if full { (0., 0.) } else { (f32::from(theme::h_bar()), f32::from(theme::paper_gap())) };
        let film = self.strip && !full && self.files.len() > 1;
        let info = self.info && !full && self.path().is_some();
        let wide = f32::from(view.width) - gap * 2.;
        let stage = size((wide - if info { PANEL } else { 0. }).max(1.), (f32::from(view.height) - top - gap - if film { STRIP } else { 0. }).max(1.));
        if stage != self.stage {
            // The window's size changes at once, so the picture does too.
            self.stage = stage;
            self.snap = true;
            if let (Some(a), Some((w, h))) = (self.asked, self.picture().map(|p| (p.w as f32, p.h as f32))) {
                self.asked = Some(held(a, stage, w, h));
            }
        }
        self.glide(window);
        let bar = (!full).then(|| self.top_bar(window, cx).into_any_element());
        let stage = self.stage(top, window, cx).into_any_element();
        let film = film.then(|| self.film(wide, cx).into_any_element());
        let keep = self.turned.as_ref().filter(|t| Some(&t.0) == self.path()).map(|(p, _)| {
            let text = if file::is_jpeg(p) { comun::t("Salvează rotirea") } else { comun::t("Salvează o copie rotită") };
            div().absolute().bottom(px(STRIP + 24.)).left_0().right_0().flex().justify_center().child(motion::appear(
                div().p(theme::s_4()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(Button::new("keep", text).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| {
                    this.keep(cx);
                    this.focus.focus(window, cx);
                }))),
                "keep-in",
                0.,
                motion::SLIDE,
            ))
        });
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
            .bg(if full { gpui::black() } else { theme::frame().into() })
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                menu::key(this, |t| &mut t.menu, &e.keystroke.key, window, cx);
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            .on_mouse_down(menu::BUTTON, menu::opens(cx, |t| &mut t.menu, |this, window, cx| this.items(window, cx)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if let Some(p) = paths.paths().first() {
                    this.open(p.clone(), window, cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let Some((from, pose)) = this.grabbed else { return };
                if e.pressed_button != Some(MouseButton::Left) {
                    this.grabbed = None;
                } else if let Some((w, h)) = this.picture().map(|p| (p.w as f32, p.h as f32)) {
                    let (dx, dy) = (f32::from(e.position.x - from.x), f32::from(e.position.y - from.y));
                    this.asked = Some(held(Pose { scale: pose.scale, x: pose.x + dx, y: pose.y + dy }, this.stage, w, h));
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.grabbed.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .children(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .when(!full, |d| d.mx(theme::paper_gap()).mb(theme::paper_gap()).bg(theme::paper()).rounded(theme::r_paper()).shadow(theme::elev_2()))
                    .child(div().flex_1().min_h_0().flex().child(stage).when(info, |d| d.child(self.panel())))
                    .children(film),
            )
            .children(keep)
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(px(STRIP + 76.)).left_0().right_0().flex().justify_center().child(motion::appear(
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

fn main() {
    let me = comun::install::Program {
        id: ID,
        title: TITLE,
        was: &["Clipa - Poze", "Clipa", "Pozele mele"],
        folder: "PozeleMele",
        file: "poze.exe",
        about: "Uită-te la poze",
        opens: Some(comun::install::Opens { kind: "Poză", extensions: file::EXTENSIONS }),
    };
    if me.started_for_setup() {
        return;
    }
    let open = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        components::dialog::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(1280.), px(860.)), size(px(560.), px(400.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Photos::new(open, window, cx))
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
    fn what_is_under_the_pointer_stays_there() {
        let p = Pose { scale: 0.5, x: 10., y: -20. };
        let at = point(120., 80.);
        let q = zoomed(p, 1.7, at);
        // The picture's own point under the pointer, before and after.
        let under = |p: Pose| ((at.x - p.x) / p.scale, (at.y - p.y) / p.scale);
        let (a, b) = (under(p), under(q));
        assert!((a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3, "{a:?} {b:?}");
    }

    /// How long each picture of `POZE_PROBA` takes: `cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore = "measures, on pictures of one's own"]
    fn how_long_reading_takes() {
        let svg = gpui::SvgRenderer::new(Arc::new(Assets));
        let dir = std::env::var("POZE_PROBA").unwrap();
        let (send, done) = std::sync::mpsc::channel();
        util::thread("measure", move || {
            for p in folder(Path::new(&dir)) {
                let start = Instant::now();
                let r = file::read(&p, &svg, false);
                let what = match r {
                    Read::Picture(p) => format!("{}x{} levels {} frames {}", p.w, p.h, p.levels.len(), p.levels[0].frame_count()),
                    Read::TooLarge => "too large".into(),
                    Read::Failed => "failed".into(),
                };
                println!("{:>6} ms  {what}  {}", start.elapsed().as_millis(), name(&p));
            }
            let _ = send.send(());
        });
        let _ = done.recv();
    }

    #[test]
    fn a_picture_cannot_be_dragged_off_the_stage() {
        let p = held(Pose { scale: 1., x: 999., y: 999. }, size(400., 400.), 1000., 300.);
        assert_eq!((p.x, p.y), (300., 0.));
    }

    #[test]
    fn a_folder_is_in_the_order_people_count() {
        let dir = std::env::temp_dir().join(format!("poze-proba-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["10.png", "2.JPG", "1.png", "note.txt"] {
            std::fs::write(dir.join(n), b"").unwrap();
        }
        let names: Vec<String> = folder(&dir).iter().map(|p| name(p)).collect();
        for n in ["10.png", "2.JPG", "1.png", "note.txt"] {
            let _ = std::fs::remove_file(dir.join(n));
        }
        let _ = std::fs::remove_dir(&dir);
        assert_eq!(names, ["1.png", "2.JPG", "10.png"]);
    }
}
