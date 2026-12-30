//! The window itself: places on the left, the folder on the right, what is chosen below.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arke_core::file_look::Look;
use arke_core::filetype::kind_for_extension;
use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::Icon;
use arke_ui::chrome::ChromeExt as _;
use arke_ui::components::dropdown::dropdown_button;
use arke_ui::components::{Button, ButtonVariant, Dialog, DialogButtons, IconButton, field, field_frame};
use arke_ui::scrollbar::{self, ScrollbarDrag};
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use arke_ui::{chrome, components, file_art, keynav, place_art};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable as _, Image, ImageFormat, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, ObjectFit, Pixels, Point, RenderImage,
    ScrollStrategy, SharedString, UniformListScrollHandle, Window, WindowControlArea, div, img, prelude::*, px, svg, uniform_list,
};
use smooth_platform::util;

use super::folder::{self, By, Disk, Item, Order, Read};
use super::{Ask, PICTURES};
use crate::menu::{self, Menu};
use crate::{Hint, disk, f, t};

const SIDE: f32 = 184.;
const CELL: f32 = 128.;
const CELL_HIGH: f32 = 134.;
const CHANGED: f32 = 128.;
const SIZE: f32 = 80.;
/// How many small pictures are read at once.
const HANDS: usize = 4;
/// Larger files are not worth reading for a small picture.
const HEAVY: u64 = 80 << 20;

struct KeysBound;
impl gpui::Global for KeysBound {}

/// The keys of text boxes and questions, for programs that have none of their own.
pub fn keys(cx: &mut App) {
    if !cx.has_global::<KeysBound>() {
        cx.set_global(KeysBound);
        text_input::bind_keys(cx);
        components::dialog::bind_keys(cx);
    }
}

/// A window that waits for a dialog takes no clicks; this gives them back.
pub fn wake(window: &Window) {
    use raw_window_handle::RawWindowHandle;
    if let Ok(RawWindowHandle::Win32(h)) = raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        // SAFETY: our own window.
        let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(windows::Win32::Foundation::HWND(h.hwnd.get() as *mut _), true) };
    }
}

/// What is chosen, by place in the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Picks {
    set: BTreeSet<usize>,
    at: Option<usize>,
    from: usize,
}
impl Picks {
    fn one(i: usize) -> Self {
        Self { set: BTreeSet::from([i]), at: Some(i), from: i }
    }
    /// A click or a move of the arrows to `i`.
    fn to(&mut self, i: usize, m: Modifiers, many: bool) {
        if many && m.shift && self.at.is_some() {
            self.set = (self.from.min(i)..=self.from.max(i)).collect();
            self.at = Some(i);
        } else if many && m.control {
            if !self.set.remove(&i) {
                self.set.insert(i);
            }
            self.at = Some(i);
            self.from = i;
        } else {
            *self = Self::one(i);
        }
    }
}

enum Found {
    Folder(PathBuf),
    File(PathBuf),
    Free(PathBuf),
    /// Not even the folder is there.
    Nowhere,
}

struct Coming {
    turn: u64,
    stop: Arc<AtomicBool>,
    dir: PathBuf,
    slow: bool,
    trail: Trail,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Trail {
    Add,
    Back,
    Ahead,
    Keep,
}

struct Place {
    name: SharedString,
    icon: Icon,
    dir: PathBuf,
}

pub struct Files {
    focus: FocusHandle,
    /// Tab goes round the open question and does not leave it.
    round: FocusHandle,
    ask: Ask,
    title: SharedString,
    saving: bool,
    answer: flume::Sender<Vec<PathBuf>>,
    dir: PathBuf,
    back: Vec<PathBuf>,
    ahead: Vec<PathBuf>,
    /// Where to begin, the best last; the next is tried when one is not there.
    starts: Vec<PathBuf>,
    all: Vec<Item>,
    shown: Rc<Vec<Item>>,
    picks: Picks,
    /// The one to be on once the folder is read.
    seek: Option<String>,
    order: Order,
    kind: usize,
    hidden: bool,
    grid: bool,
    coming: Option<Coming>,
    turn: u64,
    known: Vec<Place>,
    drives: Vec<Place>,
    recent: Vec<PathBuf>,
    path: Entity<TextInput>,
    writing: bool,
    find: Entity<TextInput>,
    name: Entity<TextInput>,
    /// Asking for the name of a new folder.
    making: Option<Entity<TextInput>>,
    replacing: Option<PathBuf>,
    note: Option<SharedString>,
    menu: Option<Menu<Self>>,
    scroll: UniformListScrollHandle,
    bar: ScrollbarDrag,
    columns: usize,
    art: RefCell<HashMap<(Look, bool), Arc<Image>>>,
    small: HashMap<String, Option<Arc<RenderImage>>>,
    reading: usize,
    seen: Rc<Cell<(usize, usize)>>,
}

impl Files {
    pub fn new(ask: Ask, title: SharedString, saving: bool, answer: flume::Sender<Vec<PathBuf>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = cx.new(|cx| TextInput::new(t("Caută în folder"), cx));
        let name = cx.new(|cx| TextInput::new(t("Numele fișierului"), cx).key_stop());
        let path = cx.new(|cx| TextInput::new(t("Scrie sau lipește o cale"), cx));
        cx.subscribe_in(&find, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Changed => this.sift(cx),
            InputEvent::Confirm => this.enter(window, cx),
            InputEvent::Cancel => {
                this.clear_find(cx);
                this.focus.focus(window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&name, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.accept(window, cx),
            InputEvent::Cancel => window.remove_window(),
            InputEvent::Changed => {
                this.note = None;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&path, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.go_typed(window, cx),
            InputEvent::Cancel => {
                this.writing = false;
                this.stop(cx);
                this.focus.focus(window, cx);
                cx.notify();
            }
            InputEvent::Changed => {
                this.note = None;
                cx.notify();
            }
        })
        .detach();
        let pictures = ask.kinds.first().and_then(|k| k.1.first()).is_some_and(|e| PICTURES.contains(e));
        let mut starts = vec![PathBuf::from(r"C:\"), PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()), if pictures { disk::pictures() } else { disk::documents() }];
        starts.extend(folder::last());
        starts.extend(ask.dir.clone());
        let mut this = Self {
            focus: cx.focus_handle(),
            round: cx.focus_handle(),
            title,
            saving,
            answer,
            dir: PathBuf::new(),
            back: vec![],
            ahead: vec![],
            starts,
            all: vec![],
            shown: Rc::default(),
            picks: Picks::default(),
            seek: None,
            order: Order { by: By::Name, down: false },
            kind: 0,
            hidden: false,
            grid: pictures && !saving,
            coming: None,
            turn: 0,
            known: vec![],
            drives: vec![],
            recent: vec![],
            path,
            writing: false,
            find,
            name,
            making: None,
            replacing: None,
            note: None,
            menu: None,
            scroll: UniformListScrollHandle::new(),
            bar: ScrollbarDrag::default(),
            columns: 1,
            art: RefCell::default(),
            small: HashMap::new(),
            reading: 0,
            seen: Rc::default(),
            ask,
        };
        this.places(cx);
        if let Some(first) = this.starts.pop() {
            this.go(first, Trail::Keep, cx);
        }
        if saving {
            let start = this.ask.name.clone();
            let stem = start.len() - if start.starts_with('.') { 0 } else { folder::ending_len(&start) };
            this.name.update(cx, |n, cx| {
                n.set_text(start, cx);
                n.select_range(0..stem, cx);
            });
            this.name.focus_handle(cx).focus(window, cx);
        } else {
            this.focus.focus(window, cx);
        }
        this
    }

    // ---- Places ----

    fn places(&self, cx: &mut Context<Self>) {
        enum Msg {
            Known(Vec<Place>, Vec<(char, Disk)>, Vec<PathBuf>),
            Label(char, String),
        }
        let (said, heard) = flume::unbounded();
        util::thread("places", move || {
            let place = |name: &'static str, icon, dir| Place { name: t(name).into(), icon, dir };
            let known = vec![
                place("Desktop", Icon::KfDesktop, disk::desktop()),
                place("Descărcări", Icon::KfDownload, disk::downloads()),
                place("Documente", Icon::KfDocuments, disk::documents()),
                place("Imagini", Icon::KfPictures, disk::pictures()),
                place("Videoclipuri", Icon::KfVideos, disk::videos()),
                place("Muzică", Icon::KfMusic, disk::music()),
            ];
            let letters = folder::letters();
            let _ = said.send(Msg::Known(known, letters.clone(), folder::recent()));
            for (l, _) in letters {
                if let Some(name) = folder::label(l) {
                    let _ = said.send(Msg::Label(l, name));
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(m) = heard.recv_async().await {
                let more = this.update(cx, |this, cx| {
                    match m {
                        Msg::Known(known, letters, recent) => {
                            // The same folder is not shown twice.
                            this.recent = recent.into_iter().filter(|r| known.iter().all(|k| k.dir != *r)).take(4).collect();
                            this.known = known;
                            this.drives = letters
                                .into_iter()
                                .map(|(l, kind)| {
                                    let (name, icon) = match kind {
                                        Disk::Inside => (f("Disc {}", &[&l]), Icon::Drive),
                                        Disk::Stick => (f("Stick {}", &[&l]), Icon::DriveUsb),
                                        Disk::Net => (f("Rețea {}", &[&l]), Icon::NetDrive),
                                        Disk::Disc => (f("CD sau DVD {}", &[&l]), Icon::Disc),
                                    };
                                    Place { name: name.into(), icon, dir: PathBuf::from(format!("{l}:\\")) }
                                })
                                .collect();
                        }
                        Msg::Label(l, name) => {
                            let root = PathBuf::from(format!("{l}:\\"));
                            if let Some(p) = this.drives.iter_mut().find(|p| p.dir == root) {
                                p.name = format!("{name} ({l}:)").into();
                            }
                        }
                    }
                    cx.notify();
                });
                if more.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    // ---- Going round ----

    fn go(&mut self, dir: PathBuf, trail: Trail, cx: &mut Context<Self>) {
        if let Some(c) = self.coming.take() {
            c.stop.store(true, Ordering::Relaxed);
        }
        self.turn += 1;
        let (turn, stop, hidden) = (self.turn, Arc::new(AtomicBool::new(false)), self.hidden);
        self.coming = Some(Coming { turn, stop: Arc::clone(&stop), dir: dir.clone(), slow: false, trail });
        self.note = None;
        let (said, heard) = flume::bounded(1);
        util::thread("folder", move || {
            let _ = said.send(folder::read(&dir, hidden, &stop));
        });
        cx.spawn(async move |this, cx| {
            if let Ok(read) = heard.recv_async().await {
                let _ = this.update(cx, |this, cx| this.arrived(turn, read, cx));
            }
        })
        .detach();
        Self::say_when_slow(turn, cx);
        cx.notify();
    }

    /// Only a place that takes its time gets words about it.
    fn say_when_slow(turn: u64, cx: &Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(c) = this.coming.as_mut().filter(|c| c.turn == turn) {
                    c.slow = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn arrived(&mut self, turn: u64, read: Read, cx: &mut Context<Self>) {
        if self.coming.as_ref().is_none_or(|c| c.turn != turn) {
            return;
        }
        let Some(c) = self.coming.take() else { return };
        let all = match read {
            Read::Here(all) => all,
            _ if self.dir.as_os_str().is_empty() && !self.starts.is_empty() => {
                if let Some(next) = self.starts.pop() {
                    self.go(next, Trail::Keep, cx);
                }
                return;
            }
            Read::Closed => return self.say(t("Windows nu te lasă în folderul ăsta."), cx),
            Read::Missing => return self.say(t("Nu găsesc folderul ăsta."), cx),
        };
        let elsewhere = c.dir != self.dir;
        let was = std::mem::replace(&mut self.dir, c.dir);
        match c.trail {
            Trail::Add if elsewhere => {
                self.back.push(was.clone());
                self.ahead.clear();
            }
            Trail::Back => {
                self.back.pop();
                self.ahead.push(was.clone());
            }
            Trail::Ahead => {
                self.ahead.pop();
                self.back.push(was.clone());
            }
            _ => {}
        }
        if elsewhere {
            // Back up: on the folder just left.
            if self.seek.is_none() && was.parent() == Some(&self.dir) {
                self.seek = was.file_name().map(|n| n.to_string_lossy().into_owned());
            }
            for i in self.small.drain().filter_map(|(_, i)| i) {
                cx.drop_image(i, None);
            }
            self.find.update(cx, |f, cx| f.set_text("", cx));
        } else if self.seek.is_none() {
            self.seek = self.picks.at.and_then(|i| self.shown.get(i)).map(|i| i.name.clone());
        }
        self.all = all;
        self.sift(cx);
        if elsewhere && self.picks.at.is_none() {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.coming.take() {
            c.stop.store(true, Ordering::Relaxed);
        }
        if self.dir.as_os_str().is_empty()
            && let Some(next) = self.starts.pop()
        {
            self.go(next, Trail::Keep, cx);
        }
        cx.notify();
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.back.last().cloned() {
            self.go(d, Trail::Back, cx);
        }
    }
    fn go_ahead(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.ahead.last().cloned() {
            self.go(d, Trail::Ahead, cx);
        }
    }
    fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.dir.parent().map(Path::to_path_buf) {
            self.go(d, Trail::Add, cx);
        }
    }
    fn again(&mut self, cx: &mut Context<Self>) {
        self.go(self.dir.clone(), Trail::Keep, cx);
    }

    fn endings(&self) -> &'static [&'static str] {
        self.ask.kinds.get(self.kind).map_or(&[], |k| k.1)
    }

    /// What of the folder is shown: the kind, the words searched, the order.
    fn sift(&mut self, cx: &mut Context<Self>) {
        let words = folder::plain(self.find.read(cx).text().trim());
        let endings = self.endings();
        let folders = self.ask.folders;
        let mut shown: Vec<Item> = self.all.iter().filter(|i| (i.folder || !folders && folder::fits(&i.name, endings)) && words.split(' ').all(|w| i.plain.contains(w))).cloned().collect();
        folder::sort(&mut shown, self.order);
        self.picks = match self.seek.take().and_then(|s| shown.iter().position(|i| i.name == s)) {
            Some(i) => {
                self.scroll.scroll_to_item(i / self.columns.max(1), ScrollStrategy::Nearest);
                Picks::one(i)
            }
            // While searching, Enter opens the first one found.
            None if !words.is_empty() && !shown.is_empty() => Picks::one(0),
            None => Picks::default(),
        };
        self.shown = Rc::new(shown);
        self.seen.set((0, 0));
        self.note = None;
        cx.notify();
    }

    fn clear_find(&mut self, cx: &mut Context<Self>) {
        self.find.update(cx, |f, cx| f.set_text("", cx));
        self.seek = self.picks.at.and_then(|i| self.shown.get(i)).map(|i| i.name.clone());
        self.sift(cx);
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        cx.notify();
    }
    fn told(this: &mut Self, text: &'static str, cx: &mut Context<Self>) {
        this.say(text, cx);
    }

    // ---- Choosing ----

    fn pick(&mut self, i: usize, m: Modifiers, cx: &mut Context<Self>) {
        self.picks.to(i, m, self.ask.many && !self.saving);
        self.note = None;
        if self.saving
            && let Some(it) = self.shown.get(i).filter(|i| !i.folder)
        {
            let name = it.name.clone();
            self.name.update(cx, |n, cx| n.set_text(name, cx));
        }
        cx.notify();
    }

    fn picked(&self) -> impl Iterator<Item = &Item> {
        self.picks.set.iter().filter_map(|i| self.shown.get(*i))
    }

    /// Enter or a double click: into the folder, or the file is the one.
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut all = self.picked();
        let inside = match (all.next(), all.next()) {
            (Some(i), None) if i.folder => Some(self.dir.join(&i.name)),
            _ => None,
        };
        drop(all);
        if let Some(dir) = inside {
            self.focus.focus(window, cx);
            return self.go(dir, Trail::Add, cx);
        }
        if !self.ask.folders {
            self.accept(window, cx);
        }
    }

    /// The button at the bottom.
    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return self.accept_name(window, cx);
        }
        let chosen: Vec<PathBuf> = self.picked().filter(|i| i.folder == self.ask.folders).map(|i| self.dir.join(&i.name)).collect();
        if !chosen.is_empty() {
            self.done(chosen, window);
        } else if self.ask.folders {
            if !self.dir.as_os_str().is_empty() {
                self.done(vec![self.dir.clone()], window);
            }
        } else if self.picks.set.len() == 1 {
            self.enter(window, cx);
        }
    }

    fn accept_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.name.read(cx).text().trim().to_owned();
        if text.is_empty() {
            return self.say(t("Scrie un nume pentru fișier."), cx);
        }
        let endings = self.endings();
        let (plain, target) = match folder::typed(&text, &self.dir) {
            Some(p) => {
                let name = p.file_name().map(|n| folder::with_ending(&n.to_string_lossy(), endings));
                let target = name.map_or_else(|| p.clone(), |n| p.with_file_name(n));
                (p, target)
            }
            None if !folder::can_be_named(&text) => return self.say(t(r#"Un nume de fișier nu poate avea < > : " / \ | ? * și nu se termină cu punct."#), cx),
            None => (self.dir.join(&text), self.dir.join(folder::with_ending(&text, endings))),
        };
        self.look(self.dir.clone(), window, cx, move || {
            if plain.is_dir() {
                Found::Folder(plain)
            } else if target.is_file() {
                Found::File(target)
            } else if target.parent().is_some_and(Path::is_dir) {
                Found::Free(target)
            } else {
                Found::Nowhere
            }
        });
    }

    /// The path that was typed or pasted.
    fn go_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.path.read(cx).text().to_owned();
        let Some(p) = folder::typed(&text, &self.dir).or_else(|| (!text.trim().is_empty()).then(|| self.dir.join(text.trim()))) else {
            self.writing = false;
            return cx.notify();
        };
        self.look(p.clone(), window, cx, move || match std::fs::metadata(&p) {
            Ok(m) if m.is_dir() => Found::Folder(p),
            Ok(_) => Found::File(p),
            Err(_) => Found::Nowhere,
        });
    }

    /// Looks on the disk away from the window, then does what was found to be right.
    fn look(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>, at: impl FnOnce() -> Found + Send + 'static) {
        if let Some(c) = self.coming.take() {
            c.stop.store(true, Ordering::Relaxed);
        }
        self.turn += 1;
        let turn = self.turn;
        self.coming = Some(Coming { turn, stop: Arc::default(), dir, slow: false, trail: Trail::Keep });
        Self::say_when_slow(turn, cx);
        let (said, heard) = flume::bounded(1);
        util::thread("look", move || {
            let _ = said.send(at());
        });
        let written = self.writing;
        cx.spawn_in(window, async move |this, cx| {
            let Ok(found) = heard.recv_async().await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                // Given up, or something else was asked in the meantime.
                if this.coming.take_if(|c| c.turn == turn).is_some() {
                    this.found(found, written, window, cx);
                }
            });
        })
        .detach();
    }

    fn found(&mut self, found: Found, written: bool, window: &mut Window, cx: &mut Context<Self>) {
        match found {
            Found::Folder(d) => {
                self.writing = false;
                self.focus.focus(window, cx);
                self.go(d, Trail::Add, cx);
            }
            // Typed in the path box while saving: there, under that name.
            Found::File(p) if written && (self.saving || self.ask.folders) => {
                self.writing = false;
                self.focus.focus(window, cx);
                if let (Some(d), Some(n)) = (p.parent(), p.file_name()) {
                    let n = n.to_string_lossy().into_owned();
                    if self.saving {
                        self.name.update(cx, |i, cx| i.set_text(n.clone(), cx));
                    }
                    self.seek = Some(n);
                    self.go(d.to_path_buf(), Trail::Add, cx);
                }
            }
            Found::File(p) if self.saving => {
                self.replacing = Some(p);
                // The keys belong to the question now, not to the box with the name.
                self.round.focus(window, cx);
                cx.notify();
            }
            Found::File(p) | Found::Free(p) => self.done(vec![p], window),
            Found::Nowhere => self.say(if written { t("Nu e nimic la calea asta.") } else { t("Folderul acela nu există.") }, cx),
        }
    }

    fn done(&self, chosen: Vec<PathBuf>, window: &mut Window) {
        let dir = if self.ask.folders { chosen.first().cloned() } else { chosen.first().and_then(|p| p.parent()).map(Path::to_path_buf) };
        if let Some(d) = dir {
            folder::remember(&d);
        }
        let _ = self.answer.send(chosen);
        window.remove_window();
    }

    // ---- A new folder ----

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInput::new(t("Numele folderului"), cx).key_stop());
        input.update(cx, |i, cx| {
            i.set_text(t("Folder nou"), cx);
            i.select_all_text(cx);
        });
        cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.make_it(window, cx),
            InputEvent::Cancel => this.leave_question(window, cx),
            InputEvent::Changed => {
                this.note = None;
                cx.notify();
            }
        })
        .detach();
        input.focus_handle(cx).focus(window, cx);
        self.note = None;
        self.making = Some(input);
        cx.notify();
    }

    fn make_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.making.as_ref().map(|i| i.read(cx).text().trim().to_owned()) else { return };
        if !folder::can_be_named(&name) {
            return self.say(t("Windows nu primește numele ăsta."), cx);
        }
        let dir = self.dir.join(name);
        match std::fs::create_dir(&dir) {
            Ok(()) => {
                self.leave_question(window, cx);
                self.go(dir, Trail::Add, cx);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => self.say(t("Există deja ceva cu numele ăsta."), cx),
            Err(_) => self.say(t("Nu se poate face un folder aici."), cx),
        }
    }

    fn leave_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.making = None;
        self.replacing = None;
        self.note = None;
        if self.saving { self.name.focus_handle(cx).focus(window, cx) } else { self.focus.focus(window, cx) }
        cx.notify();
    }

    // ---- Keys and menus ----

    fn write_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.writing = true;
        let dir = self.dir.to_string_lossy().into_owned();
        self.path.update(cx, |p, cx| {
            p.set_text(dir, cx);
            p.select_all_text(cx);
        });
        self.path.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if self.making.is_some() || self.replacing.is_some() {
            if key == "escape" {
                self.leave_question(window, cx);
            }
            return;
        }
        let find = self.find.focus_handle(cx).is_focused(window);
        let list = self.focus.is_focused(window);
        match key {
            "tab" if m.shift => return keynav::prev(window, cx),
            "tab" => return keynav::next(window, cx),
            "escape" if self.coming.is_some() => return self.stop(cx),
            "escape" => return window.remove_window(),
            "f5" => return self.again(cx),
            "f4" => return self.write_path(window, cx),
            "l" if m.control => return self.write_path(window, cx),
            "d" if m.alt => return self.write_path(window, cx),
            "f" if m.control => return self.find.focus_handle(cx).focus(window, cx),
            "n" if m.control && m.shift => return self.make(window, cx),
            "h" if m.control => return self.turn_hidden(cx),
            "up" if m.alt => return self.go_up(cx),
            "left" if m.alt => return self.go_back(cx),
            "right" if m.alt => return self.go_ahead(cx),
            _ => {}
        }
        if m.alt || m.platform || !list && !(find && matches!(key, "up" | "down" | "pageup" | "pagedown")) {
            return;
        }
        let n = self.shown.len();
        let across = if self.grid { self.columns.max(1).cast_signed() } else { 1 };
        let page = self.page();
        let by = match key {
            "down" => across,
            "up" => -across,
            "right" if self.grid => 1,
            "left" if self.grid => -1,
            "pagedown" => page,
            "pageup" => -page,
            "home" => isize::MIN / 2,
            "end" => isize::MAX / 2,
            "a" if m.control && self.ask.many && !self.saving => {
                let folders = self.ask.folders;
                self.picks.set = (0..n).filter(|i| self.shown[*i].folder == folders).collect();
                return cx.notify();
            }
            "enter" => return self.enter(window, cx),
            "backspace" => return if self.back.is_empty() { self.go_up(cx) } else { self.go_back(cx) },
            _ => {
                // A letter starts the search.
                let typed = e.keystroke.key_char.as_deref().filter(|c| !m.control && !c.trim().is_empty() && !c.contains(char::is_control));
                if let Some(c) = typed {
                    let c = c.to_owned();
                    self.find.update(cx, |f, cx| f.set_text(c, cx));
                    self.find.focus_handle(cx).focus(window, cx);
                    self.sift(cx);
                    cx.stop_propagation();
                }
                return;
            }
        };
        if n == 0 {
            return;
        }
        let to = match self.picks.at {
            None if by > 0 && by < isize::MAX / 2 => 0,
            None => (if by > 0 { n } else { 1 }) - 1,
            Some(at) => at.saturating_add_signed(by).min(n - 1),
        };
        self.pick(to, Modifiers { control: false, ..m }, cx);
        self.scroll.scroll_to_item(if self.grid { to / self.columns.max(1) } else { to }, ScrollStrategy::Nearest);
    }

    /// How many items a page of the list has.
    fn page(&self) -> isize {
        let high = f32::from(self.scroll.0.borrow().base_handle.bounds().size.height);
        let (one, across) = if self.grid { (CELL_HIGH, self.columns.max(1)) } else { (f32::from(theme::h_ctl_md()), 1) };
        #[expect(clippy::cast_possible_truncation, reason = "a few rows")]
        let rows = (high / one).floor().max(1.) as isize;
        rows * across.cast_signed()
    }

    fn turn_hidden(&mut self, cx: &mut Context<Self>) {
        self.hidden = !self.hidden;
        self.again(cx);
    }

    fn open_menu(&mut self, i: Option<usize>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        window.prevent_default();
        cx.stop_propagation();
        if let Some(i) = i
            && !self.picks.set.contains(&i)
        {
            self.pick(i, Modifiers::default(), cx);
        }
        let mut all: Vec<menu::Item<Self>> = vec![];
        if let Some(it) = i.and_then(|i| self.shown.get(i)) {
            all.push(menu::Item::new(t("Deschide"), |this: &mut Self, window, cx| this.enter(window, cx)).icon(Icon::Open).keys("Enter"));
            all.extend(menu::file_items(&self.dir.join(&it.name), Self::told));
            all.push(menu::Item::line());
        }
        all.push(menu::Item::new(t("Folder nou"), |this: &mut Self, window, cx| this.make(window, cx)).icon(Icon::FolderPlus).keys("Ctrl+Shift+N"));
        all.push(menu::Item::new(t("Citește din nou"), |this: &mut Self, _, cx| this.again(cx)).icon(Icon::Refresh).keys("F5"));
        all.push(menu::Item::line());
        all.push(menu::Item::new(t("Arată și ce e ascuns"), |this: &mut Self, _, cx| this.turn_hidden(cx)).keys("Ctrl+H").on(self.hidden));
        self.menu = Some(Menu::new(at, all));
        cx.notify();
    }

    fn open_kinds(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let n = self.ask.kinds.len();
        let mut all: Vec<menu::Item<Self>> = (0..n).map(|i| menu::Item::new(self.kind_name(i), move |this: &mut Self, _, cx| this.set_kind(i, cx)).on(self.kind == i)).collect();
        if !self.saving {
            all.push(menu::Item::new(t("Toate fișierele"), move |this: &mut Self, _, cx| this.set_kind(n, cx)).on(self.kind == n));
        }
        self.menu = Some(Menu::new(at, all));
        cx.notify();
    }

    fn kind_name(&self, i: usize) -> SharedString {
        let Some((name, endings)) = self.ask.kinds.get(i) else { return t("Toate fișierele").into() };
        if endings.is_empty() || endings.len() > 3 {
            return t(name).into();
        }
        let all: Vec<String> = endings.iter().map(|e| format!(".{e}")).collect();
        format!("{} ({})", t(name), all.join(", ")).into()
    }

    fn set_kind(&mut self, i: usize, cx: &mut Context<Self>) {
        let was = self.endings();
        self.kind = i;
        if self.saving {
            let now = self.endings();
            let name = self.name.read(cx).text().to_owned();
            if !name.trim().is_empty() {
                self.name.update(cx, |n, cx| n.set_text(folder::change_ending(&name, was, now), cx));
            }
        }
        self.sift(cx);
    }

    // ---- Small pictures ----

    /// Reads the small pictures of what is on the screen, a few at a time.
    fn fetch(&mut self, cx: &mut Context<Self>) {
        let (from, to) = self.seen.get();
        for i in from..to.min(self.shown.len()) {
            if self.reading >= HANDS {
                return;
            }
            let it = &self.shown[i];
            if it.folder || it.away || it.size > HEAVY || self.small.contains_key(&it.name) || !folder::fits(&it.name, PICTURES) {
                continue;
            }
            let (name, path, turn) = (it.name.clone(), self.dir.join(&it.name), self.dir.clone());
            self.small.insert(name.clone(), None);
            self.reading += 1;
            let (said, heard) = flume::bounded(1);
            util::thread("small", move || {
                let _ = said.send(super::small(&path));
            });
            cx.spawn(async move |this, cx| {
                let picture = heard.recv_async().await.ok().flatten();
                let _ = this.update(cx, |this, cx| {
                    this.reading = this.reading.saturating_sub(1);
                    if this.dir == turn && picture.is_some() {
                        this.small.insert(name, picture);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    // ---- Drawing ----

    fn art(&self, it: &Item, large: bool) -> AnyElement {
        let side = if large { px(56.) } else { theme::icon() };
        if it.folder {
            let (behind, front) = theme::folder_colors();
            let part = |i: Icon, c| svg().absolute().inset_0().size(side).path(i.path()).text_color(c);
            return div().relative().flex_none().size(side).child(part(Icon::FolderBack, behind)).child(part(Icon::FolderFront, front)).into_any_element();
        }
        if let Some(Some(p)) = self.small.get(&it.name) {
            let (w, h) = if large { (px(CELL - 24.), px(84.)) } else { (px(22.), px(22.)) };
            return img(Arc::clone(p)).flex_none().w(w).h(h).rounded(px(if large { 6. } else { 3. })).object_fit(if large { ObjectFit::Contain } else { ObjectFit::Cover }).into_any_element();
        }
        let ending = folder::ending(&it.name);
        let look = Look::of(kind_for_extension(&ending), &ending);
        let picture = Arc::clone(self.art.borrow_mut().entry((look, !large)).or_insert_with(|| Arc::new(Image::from_bytes(ImageFormat::Svg, file_art::svg(&look, !large).into_bytes()))));
        img(picture).flex_none().size(side).into_any_element()
    }

    fn tool(id: &'static str, icon: Icon, label: &'static str, cx: &Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> IconButton {
        IconButton::new(id, icon, label).tooltip(move |_, cx| cx.new(|_| Hint(label.into())).into()).on_click(cx.listener(move |this, _, window, cx| {
            act(this, window, cx);
            cx.stop_propagation();
        }))
    }

    fn top(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .pl(theme::s_16())
            .pr(theme::s_8())
            .child(div().id("drag").h_full().flex_1().min_w_0().flex().items_center().caption_area(WindowControlArea::Drag).child(div().truncate().font_weight(theme::FW_STRONG).child(self.title.clone())))
            .child(Self::tool("close", Icon::WinClose, t("Închide fereastra"), cx, |_, window, _| window.remove_window()))
    }

    fn path_bar(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        if self.writing {
            return field(&self.path, window, cx).flex_1().min_w_0().into_any_element();
        }
        let all = folder::parts(&self.dir);
        // The last ones matter most; the first are behind the dots.
        let skip = all.len().saturating_sub(5);
        let parts = all.into_iter().enumerate().skip(skip).map(|(n, (name, dir))| {
            let here = dir == self.dir;
            div()
                .flex()
                .items_center()
                .flex_none()
                .max_w(px(220.))
                .when(n > 0, |d| d.child(svg().path(Icon::ChevronRight.path()).flex_none().size(theme::icon_sm()).text_color(theme::text_subtle())))
                .child(
                    div()
                        .id(("part", n))
                        .a11y_button(name.clone())
                        .px(theme::s_6())
                        .py(theme::s_2())
                        .rounded(theme::r_4())
                        .truncate()
                        .when(here, |d| d.font_weight(theme::FW_STRONG))
                        .hover(|s| s.bg(theme::wash_strong()))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus.focus(window, cx);
                            this.go(dir.clone(), Trail::Add, cx);
                        }))
                        .child(name),
                )
        });
        div()
            .id("path")
            .h(theme::h_ctl())
            .flex_1()
            .min_w_0()
            .px(theme::s_6())
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded(theme::r_8())
            .bg(theme::wash())
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.write_path(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            )
            .children((skip > 0).then(|| div().px(theme::s_4()).text_color(theme::text_subtle()).child("…")))
            .children(parts)
            .into_any_element()
    }

    fn ways(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let typed = !self.find.read(cx).text().is_empty();
        let searching = self.find.focus_handle(cx).is_focused(window);
        let grid = self.grid;
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .px(theme::s_12())
            .pb(theme::s_8())
            .child(Self::tool("back", Icon::ArrowLeft, t("Înapoi (Alt+←)"), cx, |this, _, cx| this.go_back(cx)).disabled(self.back.is_empty()))
            .child(Self::tool("ahead", Icon::ArrowRight, t("Înainte (Alt+→)"), cx, |this, _, cx| this.go_ahead(cx)).disabled(self.ahead.is_empty()))
            .child(Self::tool("up", Icon::ArrowUp, t("Un folder mai sus (Alt+↑)"), cx, |this, _, cx| this.go_up(cx)).disabled(self.dir.parent().is_none()))
            .child(self.path_bar(window, cx))
            .child(
                components::field::search_frame(searching, typed)
                    .w(px(180.))
                    .flex_none()
                    .child(svg().path(Icon::Search.path()).flex_none().size(theme::icon()).text_color(theme::text_subtle()))
                    .child(div().flex_1().min_w_0().child(self.find.clone()))
                    .children(typed.then(|| {
                        Self::tool("find-clear", Icon::Close, t("Șterge ce ai căutat"), cx, |this, window, cx| {
                            this.clear_find(cx);
                            this.focus.focus(window, cx);
                        })
                        .size(components::icon_button::IconButtonSize::Small)
                    })),
            )
            .child(Self::tool("new", Icon::FolderPlus, t("Folder nou (Ctrl+Shift+N)"), cx, Self::make))
            .child(Self::tool("look", if grid { Icon::ViewList } else { Icon::ViewGrid }, if grid { t("Arată ca listă") } else { t("Arată cu poze mari") }, cx, |this, window, cx| {
                this.grid = !this.grid;
                this.focus.focus(window, cx);
                cx.notify();
            }))
    }

    fn place(&self, id: (&'static str, usize), name: SharedString, icon: AnyElement, dir: PathBuf, cx: &Context<Self>) -> AnyElement {
        let on = self.coming.as_ref().map_or(&self.dir, |c| &c.dir) == &dir;
        div()
            .id(id)
            .a11y_toggle(name.clone(), on)
            .h(theme::h_row_side())
            .flex_none()
            .px(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .when(on, |d| d.bg(theme::wash_strong()).font_weight(theme::FW_STRONG))
            .hover(|s| s.bg(theme::wash_strong()))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.saving { this.name.focus_handle(cx).focus(window, cx) } else { this.focus.focus(window, cx) }
                this.go(dir.clone(), Trail::Add, cx);
            }))
            .child(icon)
            .child(div().flex_1().min_w_0().truncate().child(name))
            .into_any_element()
    }

    fn side(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let picture = |icon: Icon| match place_art::colors(icon).and_then(|c| place_art::svg(icon, c)) {
            Some(s) => img(Arc::new(Image::from_bytes(ImageFormat::Svg, s.into_bytes()))).flex_none().size(theme::icon()).into_any_element(),
            None => svg().path(icon.path()).flex_none().size(theme::icon()).text_color(theme::text_muted()).into_any_element(),
        };
        let head = |text: &'static str| theme::type_nav_group(div()).px(theme::s_8()).pt(theme::s_12()).pb(theme::s_4()).flex_none().text_color(theme::text_subtle()).child(text);
        let known = self.known.iter().enumerate().map(|(n, p)| self.place(("known", n), p.name.clone(), picture(p.icon), p.dir.clone(), cx));
        let drives = self.drives.iter().enumerate().map(|(n, p)| self.place(("drive", n), p.name.clone(), picture(p.icon), p.dir.clone(), cx));
        let folder = Item { name: String::new(), plain: String::new(), folder: true, size: 0, changed: 0, away: false };
        let recent = self.recent.iter().enumerate().map(|(n, d)| {
            let name = folder::parts(d).pop().map(|p| p.0).unwrap_or_default();
            self.place(("recent", n), name.into(), self.art(&folder, false), d.clone(), cx)
        });
        div()
            .id("places")
            .w(px(SIDE))
            .flex_none()
            .pl(theme::s_8())
            .pr(theme::s_4())
            .pb(theme::s_8())
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .children(known)
            .children((!self.drives.is_empty()).then(|| head(t("Discuri"))))
            .children(drives)
            .children((!self.recent.is_empty()).then(|| head(t("Recente"))))
            .children(recent)
    }

    fn head(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let one = |id: &'static str, name: &'static str, by: By| {
            let on = self.order.by == by;
            let down = self.order.down;
            div()
                .id(id)
                .a11y_column_header(name, on.then_some(!down))
                .h_full()
                .px(theme::s_8())
                .flex()
                .items_center()
                .gap(theme::s_4())
                .rounded(theme::r_4())
                .hover(|s| s.bg(theme::wash()))
                .when(on, |d| d.text_color(theme::text()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // The newest and the largest are what one looks for first.
                    let down = if this.order.by == by { !this.order.down } else { by != By::Name };
                    this.order = Order { by, down };
                    this.seek = this.picks.at.and_then(|i| this.shown.get(i)).map(|i| i.name.clone());
                    this.sift(cx);
                }))
                .child(name)
                .children(on.then(|| {
                    let turn = if down { std::f32::consts::FRAC_PI_2 } else { -std::f32::consts::FRAC_PI_2 };
                    svg().path(Icon::ChevronRight.path()).size(theme::icon_sm()).text_color(theme::text_subtle()).with_transformation(gpui::Transformation::rotate(gpui::radians(turn)))
                }))
        };
        div()
            .h(theme::h_ctl())
            .flex_none()
            .px(theme::s_16())
            .py(theme::s_2())
            .flex()
            .items_center()
            .border_b_1()
            .border_color(theme::line())
            .text_size(theme::fs_12())
            .text_color(theme::text_muted())
            .child(one("by-name", t("Nume"), By::Name).flex_1())
            .child(one("by-date", t("Modificat"), By::Changed).w(px(CHANGED)))
            .child(one("by-size", t("Mărime"), By::Size).w(px(SIZE)).justify_end())
    }

    /// What a row and a cell have in common: being chosen, opened and asked about.
    fn live(e: &Entity<Self>, i: usize, it: &Item, on: bool, here: bool) -> gpui::Stateful<gpui::Div> {
        let (pick, ask) = (e.clone(), e.clone());
        div()
            .id(("item", i))
            .a11y_toggle(it.name.clone(), on)
            .rounded(theme::r_8())
            .when(on, |d| d.bg(theme::list_selection(true)))
            .when(!on, |d| d.hover(|s| s.bg(theme::wash())))
            .border_1()
            .border_color(if here && !on { theme::line_strong() } else { theme::clear() })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |c: &ClickEvent, window, cx| {
                pick.update(cx, |this, cx| {
                    this.focus.focus(window, cx);
                    this.pick(i, c.modifiers(), cx);
                    if c.click_count() == 2 {
                        this.enter(window, cx);
                    }
                });
            })
            .on_mouse_down(menu::BUTTON, move |m: &MouseDownEvent, window, cx| {
                ask.update(cx, |this, cx| this.open_menu(Some(i), m.position, window, cx));
            })
    }

    fn rows(&self, range: Range<usize>, e: &Entity<Self>) -> Vec<AnyElement> {
        let quiet = |w: f32, text: String| div().w(px(w)).flex_none().px(theme::s_8()).text_size(theme::fs_12()).text_color(theme::text_muted()).child(text);
        range
            .filter_map(|i| Some((i, self.shown.get(i)?)))
            .map(|(i, it)| {
                Self::live(e, i, it, self.picks.set.contains(&i), self.picks.at == Some(i))
                    .h(theme::h_ctl_md())
                    .w_full()
                    .px(theme::s_8())
                    .flex()
                    .items_center()
                    .child(div().w(px(24.)).flex_none().flex().justify_center().child(self.art(it, false)))
                    .child(div().flex_1().min_w_0().px(theme::s_6()).truncate().child(it.name.clone()))
                    .child(quiet(CHANGED, folder::date(it.changed)))
                    .child(quiet(SIZE, if it.folder { String::new() } else { folder::size(it.size) }).text_right())
                    .into_any_element()
            })
            .collect()
    }

    fn cells(&self, rows: Range<usize>, e: &Entity<Self>) -> Vec<AnyElement> {
        rows.map(|r| {
            let cells = (r * self.columns..(r + 1) * self.columns).filter_map(|i| Some((i, self.shown.get(i)?))).map(|(i, it)| {
                Self::live(e, i, it, self.picks.set.contains(&i), self.picks.at == Some(i))
                    .w(px(CELL))
                    .h(px(CELL_HIGH - 4.))
                    .p(theme::s_6())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(theme::s_4())
                    .child(div().h(px(86.)).w_full().flex_none().flex().items_center().justify_center().child(self.art(it, true)))
                    .child(div().w_full().text_center().text_size(theme::fs_12()).line_clamp(2).text_ellipsis().child(it.name.clone()))
            });
            div().h(px(CELL_HIGH)).flex().gap(theme::s_4()).children(cells).into_any_element()
        })
        .collect()
    }

    fn list(&mut self, wide: f32, cx: &mut Context<Self>) -> AnyElement {
        let words = |a: SharedString, b: Option<AnyElement>| div().size_full().flex().flex_col().items_center().justify_center().gap(theme::s_12()).text_color(theme::text_muted()).child(a).children(b).into_any_element();
        if let Some(c) = self.coming.as_ref().filter(|c| c.slow) {
            let name = folder::parts(&c.dir).pop().map(|p| p.0).unwrap_or_default();
            let stop = Button::new("stop", t("Oprește")).on_click(cx.listener(|this, _, window, cx| {
                this.focus.focus(window, cx);
                this.stop(cx);
            }));
            return words(f("Se citește „{}”…", &[&name]).into(), Some(stop.into_any_element()));
        }
        if self.shown.is_empty() {
            if self.dir.as_os_str().is_empty() {
                return div().size_full().into_any_element();
            }
            let text = if !self.find.read(cx).text().trim().is_empty() {
                t("Nu e nimic cu numele ăsta aici.")
            } else if self.all.iter().any(|i| !i.folder) && !self.ask.folders {
                t("Aici nu e niciun fișier de felul ales.")
            } else if self.ask.folders {
                t("Niciun folder înăuntru.")
            } else {
                t("Folderul e gol.")
            };
            return words(text.into(), None);
        }
        let grid = self.grid;
        let gap = f32::from(theme::s_4());
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a few columns")]
        let columns = if grid { ((wide - 16. + gap) / (CELL + gap)).floor().max(1.) as usize } else { 1 };
        self.columns = columns;
        let (e, seen) = (cx.entity(), Rc::clone(&self.seen));
        uniform_list("files", self.shown.len().div_ceil(columns), move |range, _, cx| {
            let on = (range.start * columns, range.end * columns);
            if seen.replace(on) != on {
                let e = e.clone();
                cx.defer(move |cx| e.update(cx, |_, cx| cx.notify()));
            }
            let this = e.read(cx);
            if grid { this.cells(range, &e) } else { this.rows(range, &e) }
        })
        .track_scroll(&self.scroll)
        .size_full()
        .p(theme::s_8())
        .into_any_element()
    }

    fn foot(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let n = self.picks.set.len();
        let files = self.picked().filter(|i| i.folder == self.ask.folders).count();
        let words: SharedString = match () {
            () if self.saving => SharedString::default(),
            () if self.ask.folders => self.picked().next().map_or_else(|| self.dir.to_string_lossy().into_owned(), |i| self.dir.join(&i.name).to_string_lossy().into_owned()).into(),
            () if n > 1 => f("{} alese", &[&n]).into(),
            () => self.picked().next().map(|i| i.name.clone()).unwrap_or_default().into(),
        };
        let ok: SharedString = if !self.ask.button.is_empty() {
            self.ask.button.clone()
        } else if self.saving {
            t("Salvează").into()
        } else if self.ask.folders {
            t("Alege folderul").into()
        } else {
            t("Deschide").into()
        };
        let can = if self.saving { !self.name.read(cx).text().trim().is_empty() } else { self.ask.folders || files > 0 || n == 1 };
        let kinds = !self.ask.folders && (self.ask.kinds.len() > 1 || !self.saving && !self.ask.kinds.is_empty());
        let note = self.note.clone().filter(|_| self.making.is_none());
        div()
            .flex_none()
            .px(theme::s_12())
            .pb(theme::s_12())
            .flex()
            .flex_col()
            .gap(theme::s_6())
            .children(note.map(|n| div().text_size(theme::fs_13()).text_color(theme::danger()).child(n)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .map(|d| if self.saving { d.child(field(&self.name, window, cx).flex_1().min_w_0()) } else { d.child(div().flex_1().min_w_0().truncate().pl(theme::s_8()).text_color(theme::text_muted()).child(words)) })
                    .children(kinds.then(|| {
                        dropdown_button("kinds", self.kind_name(self.kind), None, false)
                            .max_w(px(240.))
                            .on_click(cx.listener(|this, c: &ClickEvent, _, cx| {
                                this.open_kinds(c.position(), cx);
                                cx.stop_propagation();
                            }))
                    }))
                    .child(Button::new("cancel", t("Renunță")).key_stop().on_click(|_, window, _| window.remove_window()))
                    .child(Button::new("ok", ok).variant(ButtonVariant::Primary).key_stop().disabled(!can).on_click(cx.listener(|this, _, window, cx| this.accept(window, cx)))),
            )
    }

    fn question(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let e = cx.entity();
        let leave = move |_: &MouseDownEvent, window: &mut Window, cx: &mut App| e.update(cx, |this, cx| this.leave_question(window, cx));
        let no = |text: &'static str| Button::new("no", text).key_stop().on_click(cx.listener(|this, _, window, cx| this.leave_question(window, cx)));
        if let Some(input) = &self.making {
            let ok = Button::new("yes", t("Fă folderul")).key_stop().on_click(cx.listener(|this, _, window, cx| this.make_it(window, cx)));
            return Some(
                Dialog::new("making", t("Folder nou"))
                    .focus_scope(&self.round)
                    .child(field_frame(true).child(div().flex_1().min_w_0().child(input.clone())))
                    .children(self.note.clone().map(components::dialog::error_line))
                    .on_dismiss(leave)
                    .buttons(DialogButtons::new(no(t("Renunță")), ok))
                    .into_any_element(),
            );
        }
        let path = self.replacing.clone()?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let ok = Button::new("yes", t("Înlocuiește")).key_stop().on_click(cx.listener(move |this, _, window, _| this.done(vec![path.clone()], window)));
        Some(
            Dialog::new("replacing", f("„{}” există deja. Îl înlocuiești?", &[&name]))
                .alert(true)
                .focus_scope(&self.round)
                .message(t("Ce e acum în el se pierde."))
                .on_dismiss(leave)
                .buttons(DialogButtons::new(no(t("Nu")), ok).danger(true))
                .into_any_element(),
        )
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        if let Some(c) = &self.coming {
            c.stop.store(true, Ordering::Relaxed);
        }
    }
}

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        if self.writing && !self.path.focus_handle(cx).is_focused(window) {
            self.writing = false;
        }
        self.fetch(cx);
        let gap = f32::from(theme::paper_gap());
        let wide = f32::from(window.viewport_size().width) - SIDE - gap;
        let list = self.list(wide, cx);
        let head = (!self.grid && !self.shown.is_empty()).then(|| self.head(cx));
        let handle = self.scroll.0.borrow().base_handle.clone();
        div()
            .id("files-root")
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
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Back), cx.listener(|this, _, _, cx| this.go_back(cx)))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Forward), cx.listener(|this, _, _, cx| this.go_ahead(cx)))
            .child(self.top(cx))
            .child(self.ways(window, cx))
            .child(
                div().flex_1().min_h_0().flex().child(self.side(cx)).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .mr(theme::paper_gap())
                        .flex()
                        .flex_col()
                        .bg(theme::paper())
                        .rounded(theme::r_paper())
                        .shadow(theme::elev_2())
                        .overflow_hidden()
                        .children(head)
                        .child(
                            div()
                                .id("room")
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.picks = Picks::default();
                                        cx.notify();
                                    }),
                                )
                                .on_mouse_down(menu::BUTTON, cx.listener(|this, m: &MouseDownEvent, window, cx| this.open_menu(None, m.position, window, cx)))
                                .child(list)
                                .child(scrollbar::scrollbar(handle, Rc::clone(&self.bar))),
                        ),
                ),
            )
            .child(div().h(theme::s_12()).flex_none())
            .child(self.foot(window, cx))
            .children(self.question(cx))
            .children(menu::draw(self.menu.as_ref(), |t| &mut t.menu, window, cx))
            .children(chrome::resize_frame(window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(shift: bool, control: bool) -> Modifiers {
        Modifiers { shift, control, ..Modifiers::default() }
    }
    fn set(p: &Picks) -> Vec<usize> {
        p.set.iter().copied().collect()
    }

    #[test]
    fn several_are_chosen_as_everywhere() {
        let mut p = Picks::default();
        p.to(3, held(false, false), true);
        p.to(6, held(true, false), true);
        assert_eq!(set(&p), [3, 4, 5, 6]);
        p.to(1, held(true, false), true);
        assert_eq!(set(&p), [1, 2, 3]);
        p.to(8, held(false, true), true);
        p.to(2, held(false, true), true);
        assert_eq!(set(&p), [1, 3, 8]);
        p.to(5, held(false, false), true);
        assert_eq!(set(&p), [5]);
    }

    #[test]
    fn only_one_is_chosen_when_one_is_asked_for() {
        let mut p = Picks::one(2);
        p.to(5, held(true, false), false);
        p.to(7, held(false, true), false);
        assert_eq!(set(&p), [7]);
    }
}
