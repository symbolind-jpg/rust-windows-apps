//! Player: plays films and music. A song brings the others of its folder along.
#![windows_subsystem = "windows"]

mod asks;
mod container;
mod engine;
mod list;
mod media;
mod menu;
mod photo;
mod picture;
mod player;
mod sound;
mod subs;
mod veiled;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, IconButton};
use arke_ui::motion;
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use comun::files::Ask;
use comun::{f, t};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, ExternalPaths, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, ScrollEvent, SharedString,
    SharedTexture, Window, WindowControlArea, canvas, div, img, prelude::*, px, size, svg, uniform_list,
};
use smooth_platform::util;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, HWND_NOTOPMOST, HWND_TOPMOST, IsZoomed, SET_WINDOW_POS_FLAGS, SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPlacement, SetWindowPos, ShowWindow, WINDOWPLACEMENT};

use asks::Asked;
use container::{Chapter, Inside, Kind};
use list::{List, Repeat};
use media::{Controls, Key, Tags};
use player::{Do, Said};

const TITLE: &str = "Player";
// Tests have a window and places of their own.
#[cfg(not(feature = "proba"))]
const ID: &str = "FilmeleMele";
#[cfg(feature = "proba")]
const ID: &str = "FilmeleMeleProba";
#[cfg(not(feature = "proba"))]
const KEY: &str = r"Software\FilmeleMele";
#[cfg(feature = "proba")]
const KEY: &str = r"Software\FilmeleMeleProba";
/// Where each film was left.
#[cfg(not(feature = "proba"))]
const PLACES: &str = r"Software\FilmeleMele\Locuri";
#[cfg(feature = "proba")]
const PLACES: &str = r"Software\FilmeleMeleProba\Locuri";
/// How much later, in thousandths of a second, the subtitles of each film come.
#[cfg(not(feature = "proba"))]
const LATER: &str = r"Software\FilmeleMele\Intarzieri";
#[cfg(feature = "proba")]
const LATER: &str = r"Software\FilmeleMeleProba\Intarzieri";
/// The same for the sound.
#[cfg(not(feature = "proba"))]
const SOUND_LATER: &str = r"Software\FilmeleMele\IntarzieriSunet";
#[cfg(feature = "proba")]
const SOUND_LATER: &str = r"Software\FilmeleMeleProba\IntarzieriSunet";
/// Twice as far as the end of the bar.
const LOUDEST: f64 = 2.;
/// The controls go away this long after the mouse rests on a film.
const REST: Duration = Duration::from_millis(2500);
/// Films at least this long are taken up where they were left.
const LONG: f64 = 600.;
/// What a click on the speed goes through.
const RATES: [f64; 6] = [0.5, 0.75, 1., 1.25, 1.5, 2.];
const SLOWEST: f64 = 0.25;
const FASTEST: f64 = 4.;
/// The small window, as wide as this.
const SMALL: f32 = 480.;
/// No list from a folder is longer.
const MOST: usize = 5000;
const LIST: f32 = 300.;

pub(crate) fn stem(path: &Path) -> String {
    path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// A number with the comma or the point its reader is used to.
fn point(number: String) -> String {
    if comun::lang::romanian() { number.replace('.', ",") } else { number }
}

/// `1,25×`
fn times(rate: f64) -> String {
    point(format!("{}×", (rate * 100.).round() / 100.))
}

/// Everything that can be asked of the player, from a key, a button or the menu.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Toggle,
    Jump(f64),
    Frame,
    Rate(f64),
    Normal,
    Mark,
    AskTime,
    AskAddress,
    About,
    Keys,
    Next,
    Previous,
    NextChapter,
    PreviousChapter,
    Chapter(usize),
    Shuffle,
    NextRepeat,
    Repeat(Repeat),
    Sound(u32),
    NextSound,
    Volume(f64),
    Mute,
    ToggleWords,
    Words(Option<usize>),
    NextWords,
    WordsFile,
    Later(f64),
    OnTime,
    SoundLater(f64),
    SoundOnTime,
    Letters(i32),
    Shape(usize),
    Cut(usize),
    NextShape,
    NextCut,
    Zoom(f32),
    ZoomNormal,
    Turn,
    Photo,
    Top,
    Mini,
    Full,
    ShowList,
    Add,
    Clear,
    SaveList,
    Open,
    OpenFolder,
}

/// Where subtitles come from.
#[derive(Clone, Debug, PartialEq)]
enum From {
    File(PathBuf),
    Inside(u64),
}

/// Subtitles that can be shown.
#[derive(Clone, Debug)]
struct Choice {
    from: From,
    name: String,
    /// Letters; the others are pictures of letters.
    readable: bool,
    romanian: bool,
    language: String,
    default: bool,
}

/// A file taken from its place in the list.
struct Carried(usize, SharedString);
struct CarriedLook(SharedString);
impl Render for CarriedLook {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().ui_font().max_w(px(LIST)).px(theme::s_12()).py(theme::s_8()).rounded(theme::r_8()).bg(theme::overlay()).shadow(theme::elev_float()).text_size(theme::fs_14()).text_color(theme::text()).child(self.0.clone())
    }
}

enum Msg {
    Player(u64, Said),
    /// What is asked, and what was found. `true`: added to the list instead of replacing it.
    Found(Vec<PathBuf>, bool),
    /// What a film has inside, and the subtitles beside it.
    Inside(u64, Option<Inside>, Vec<PathBuf>),
    /// Lines of the subtitles asked for.
    Lines(u64, Vec<subs::Line>),
    /// Whether it was kept.
    Photo(bool),
    Folder(PathBuf, Vec<PathBuf>),
    Tags(PathBuf, Box<Tags>),
    Key(Key),
    /// The program was started again, maybe with a file.
    Asked(Option<PathBuf>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Track {
    Place,
    Volume,
}

#[derive(Default)]
struct Now {
    ready: bool,
    playing: bool,
    ended: bool,
    failed: bool,
    at: f64,
    length: Option<f64>,
    texture: Option<SharedTexture>,
    /// It has no sound that can be heard.
    silent: bool,
    seen: bool,
}

struct Films {
    focus: FocusHandle,
    hwnd: Option<HWND>,
    list: List,
    path: Option<PathBuf>,
    id: u64,
    now: Now,
    ask: flume::Sender<Do>,
    answers: flume::Sender<Msg>,
    controls: Option<Controls>,
    tags: Option<(PathBuf, Box<Tags>, Option<Arc<RenderImage>>)>,
    inside: Option<Inside>,
    sounds: Vec<engine::Sound>,
    words: Vec<Choice>,
    word: Option<usize>,
    subs: Vec<subs::Line>,
    subs_on: bool,
    /// Which reading of subtitles is wanted; the ones before stop.
    reading: Arc<AtomicU64>,
    delay: f64,
    /// How much later than the picture the sound comes, in seconds.
    sound_delay: f64,
    /// Of the usual size of the letters, out of a hundred.
    letters: u32,
    marks: (Option<f64>, Option<f64>),
    shape: usize,
    cut: usize,
    zoom: f32,
    turned: u16,
    top: bool,
    /// The place the window had before it was made small.
    mini: Option<Box<WINDOWPLACEMENT>>,
    pressed: Option<Point<Pixels>>,
    menu: Option<menu::Menu>,
    asked: Option<Asked>,
    typed: Entity<TextInput>,
    wrong: bool,
    volume: f64,
    muted: bool,
    rate: f64,
    side: bool,
    drag: Option<Track>,
    bars: [Rc<Cell<Bounds<Pixels>>>; 2],
    mouse: Point<Pixels>,
    woke: Instant,
    awake: bool,
    woke_waits: bool,
    over_bar: bool,
    note: Option<SharedString>,
    note_at: usize,
}

impl Films {
    fn new(open: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (answers, answered) = flume::unbounded::<Msg>();
        let (ask, asked) = flume::unbounded::<Do>();
        let say = answers.clone();
        std::thread::spawn(move || player::run(&asked, &move |id, s| say.send(Msg::Player(id, s)).is_ok()));
        let again = answers.clone();
        comun::one::listen(ID, move |p| {
            let _ = again.send(Msg::Asked(p));
        });
        let handle = raw_window_handle::HasWindowHandle::window_handle(window).ok().and_then(|h| match h.as_raw() {
            raw_window_handle::RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        });
        let keys = answers.clone();
        let controls = handle.and_then(|h| {
            Controls::new(h, move |k| {
                let _ = keys.send(Msg::Key(k));
            })
            .ok()
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(first) = answered.recv_async().await {
                let batch: Vec<Msg> = std::iter::once(first).chain(answered.try_iter()).collect();
                let done = this.update_in(cx, |this, window, cx| {
                    for m in batch {
                        this.answer(m, window, cx);
                    }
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
            this.reading.fetch_add(1, Ordering::Relaxed);
        })
        .detach();
        let typed = cx.new(|cx| TextInput::new("", cx).key_stop());
        cx.subscribe_in(&typed, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.confirm(window, cx),
            InputEvent::Cancel => this.dismiss(window, cx),
            InputEvent::Changed => {
                this.wrong = false;
                cx.notify();
            }
        })
        .detach();
        let mut this = Self {
            focus: cx.focus_handle(),
            hwnd: handle,
            list: List::default(),
            path: None,
            id: 0,
            now: Now::default(),
            ask,
            answers,
            controls,
            tags: None,
            inside: None,
            sounds: vec![],
            words: vec![],
            word: None,
            reading: Arc::default(),
            delay: 0.,
            sound_delay: 0.,
            letters: util::reg_u32(HKEY_CURRENT_USER, KEY, "Litere").unwrap_or(100).clamp(50, 300),
            marks: (None, None),
            shape: 0,
            cut: 0,
            zoom: 1.,
            turned: 0,
            top: false,
            mini: None,
            pressed: None,
            menu: None,
            asked: None,
            typed,
            wrong: false,
            subs: vec![],
            subs_on: util::reg_u32(HKEY_CURRENT_USER, KEY, "Subtitrare") != Some(0),
            volume: f64::from(util::reg_u32(HKEY_CURRENT_USER, KEY, "Volum").unwrap_or(100).min(100)) / 100.,
            muted: false,
            rate: 1.,
            side: false,
            drag: None,
            bars: Default::default(),
            mouse: Point::default(),
            woke: Instant::now(),
            awake: true,
            woke_waits: false,
            over_bar: false,
            note: None,
            note_at: 0,
        };
        this.focus.focus(window, cx);
        if let Some(p) = open {
            this.open(p, window, cx);
        }
        this
    }

    fn send(&self, d: Do) {
        let _ = self.ask.send(d);
    }
    fn song(&self) -> bool {
        self.path.as_deref().is_some_and(media::is_song)
    }
    fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !subs::is_subs(&path) {
            // The next ones of a list keep how the picture was set; another film starts afresh.
            (self.shape, self.cut, self.zoom) = (0, 0, 1.);
            (self.asked, self.menu) = (None, None);
        }
        if list::is_address(&path) {
            self.list.set(vec![path.clone()], Some(&path));
            self.list.own = true;
            self.go(path, window, cx);
            return;
        }
        let path = std::path::absolute(&path).unwrap_or(path);
        if subs::is_subs(&path) {
            if self.path.is_some() && !self.song() {
                self.take_words(path, cx);
            } else {
                self.say(t("Deschide întâi filmul, apoi subtitrarea."), cx);
            }
            return;
        }
        if path.is_dir() || list::is_list(&path) {
            self.gather(vec![path], false);
            return;
        }
        self.side = media::is_song(&path);
        self.list.set(vec![path.clone()], Some(&path));
        self.list.own = false;
        self.go(path.clone(), window, cx);
        let a = self.answers.clone();
        std::thread::spawn(move || {
            let all = path.parent().map(|d| media::folder(d, media::is_song(&path))).unwrap_or_default();
            let _ = a.send(Msg::Folder(path, all));
        });
    }

    /// Looks for what can be played in files, folders and lists.
    fn gather(&self, from: Vec<PathBuf>, add: bool) {
        let a = self.answers.clone();
        std::thread::spawn(move || {
            let _ = a.send(Msg::Found(gathered(from), add));
        });
    }

    /// What was dropped on the window: on the list it is added, elsewhere it is opened.
    fn dropped(&mut self, paths: &[PathBuf], add: bool, window: &mut Window, cx: &mut Context<Self>) {
        let good: Vec<PathBuf> = paths.iter().filter(|p| p.is_dir() || media::is_media(p) || list::is_list(p)).cloned().collect();
        match good.as_slice() {
            [] => match paths.iter().find(|p| subs::is_subs(p)) {
                Some(p) => self.open(p.clone(), window, cx),
                None => self.say(t("Fișierul ăsta nu e nici film, nici muzică, nici subtitrare."), cx),
            },
            [one] if !add => self.open(one.clone(), window, cx),
            _ => self.gather(good, add),
        }
    }

    fn go(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_place();
        self.let_go();
        self.id += 1;
        self.now = Now::default();
        self.reading.fetch_add(1, Ordering::Relaxed);
        (self.inside, self.word) = (None, None);
        self.sounds.clear();
        self.words.clear();
        self.subs.clear();
        self.marks = (None, None);
        // What was said about the film before.
        self.note = None;
        self.turned = 0;
        self.delay = util::reg_u32(HKEY_CURRENT_USER, LATER, &path.to_string_lossy()).map_or(0., |n| f64::from(n.cast_signed()) / 1000.);
        self.sound_delay = util::reg_u32(HKEY_CURRENT_USER, SOUND_LATER, &path.to_string_lossy()).map_or(0., |n| f64::from(n.cast_signed()) / 1000.);
        let from = util::reg_u32(HKEY_CURRENT_USER, PLACES, &path.to_string_lossy()).map_or(0., f64::from);
        if !media::is_song(&path) {
            self.rate = 1.;
        }
        self.send(Do::Open { id: self.id, path: path.clone(), from, volume: self.loud(), rate: self.rate, delay: (self.sound_delay * 1000.) as i32 });
        if from > 0. {
            self.say(f("Continuă de la {}", &[&clock(from)]), cx);
        }
        window.set_window_title(&format!("{} · {TITLE}", stem(&path)));
        let (a, controls, p, id) = (self.answers.clone(), self.controls.clone(), path.clone(), self.id);
        std::thread::spawn(move || {
            if list::is_address(&p) {
                return;
            }
            let _ = a.send(Msg::Inside(id, container::look(&p), if media::is_song(&p) { vec![] } else { subs::beside(&p) }));
            if media::is_song(&p) {
                let _ = a.send(Msg::Tags(p.clone(), Box::new(media::tags(&p))));
            }
            if let Some(c) = controls {
                c.show(&p);
            }
        });
        self.path = Some(path);
        self.wake(cx);
    }

    /// Closes what the film before was drawn from.
    fn let_go(&mut self) {
        if let Some(t) = self.now.texture.take() {
            // The renderer opened its own; these are only the names it knew them by.
            t.handles.iter().for_each(|h| engine::close_shared_handle(*h));
        }
    }

    fn keep_place(&self) {
        let (Some(p), Some(length)) = (&self.path, self.now.length) else { return };
        let p = p.to_string_lossy();
        if length < LONG || self.song() {
            return;
        }
        if self.now.at > 30. && self.now.at < length * 0.96 {
            let _ = util::reg_set_u32(HKEY_CURRENT_USER, PLACES, &p, self.now.at as u32);
        } else if util::reg_u32(HKEY_CURRENT_USER, PLACES, &p).is_some() {
            util::reg_delete(HKEY_CURRENT_USER, PLACES, &p);
        }
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.list.after().and_then(|i| self.list.go(i)) {
            self.go(p, window, cx);
        }
    }
    fn previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.list.back() {
            self.go(p, window, cx);
        }
    }

    /// Adds subtitles chosen by hand and shows them.
    fn take_words(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let i = self.words.iter().position(|w| w.from == From::File(file.clone())).unwrap_or_else(|| {
            self.words.push(beside(&file));
            self.words.len() - 1
        });
        self.set_subs_on(true);
        self.choose_words(Some(i), cx);
    }

    fn choose_words(&mut self, to: Option<usize>, cx: &mut Context<Self>) {
        let mine = self.reading.fetch_add(1, Ordering::Relaxed) + 1;
        self.word = to.filter(|i| self.words.get(*i).is_some_and(|w| w.readable));
        self.subs.clear();
        cx.notify();
        let (Some(w), Some(film)) = (self.word.and_then(|i| self.words.get(i)), self.path.clone()) else { return };
        let (a, wanted, from, at) = (self.answers.clone(), Arc::clone(&self.reading), w.from.clone(), self.now.at);
        let frames = self.inside.as_ref().and_then(|i| i.frames);
        std::thread::spawn(move || match from {
            From::File(f) => {
                let _ = a.send(Msg::Lines(mine, std::fs::read(f).map(|b| subs::parse(&b, frames)).unwrap_or_default()));
            }
            From::Inside(track) => container::words(&film, track, at, &mut |lines| wanted.load(Ordering::Relaxed) == mine && a.send(Msg::Lines(mine, lines)).is_ok()),
        });
    }

    /// The subtitles a film starts with: the ones beside it, else Romanian ones inside it, else
    /// the ones it says are for everybody.
    fn first_words(&self) -> Option<usize> {
        let last = util::reg_text(HKEY_CURRENT_USER, KEY, "LimbaSubtitrare").filter(|l| !l.is_empty());
        let find = |f: &dyn Fn(&Choice) -> bool| self.words.iter().position(|w| w.readable && f(w));
        find(&|w| matches!(w.from, From::File(_)) && w.romanian)
            .or_else(|| find(&|w| matches!(w.from, From::File(_))))
            .or_else(|| last.and_then(|l| find(&|w| w.language == l)))
            .or_else(|| find(&|w| w.romanian))
            .or_else(|| find(&|w| w.default))
    }

    fn chapters(&self) -> &[Chapter] {
        self.inside.as_ref().map_or(&[], |i| &i.chapters)
    }
    /// The chapter being watched.
    fn chapter(&self) -> Option<usize> {
        self.chapters().iter().rposition(|c| c.at <= self.now.at + 0.05)
    }
    fn chapter_name(&self, i: usize) -> String {
        self.chapters().get(i).map(|c| c.name.trim()).filter(|n| !n.is_empty()).map_or_else(|| f("Capitolul {}", &[&(i + 1)]), str::to_owned)
    }

    /// Why nothing is seen, as plainly as it can be said.
    fn why(&self) -> String {
        let Some(p) = &self.path else { return String::new() };
        if list::is_address(p) {
            return t("Adresa nu răspunde, sau acolo nu e un film pe care Windows știe să-l redea.").into();
        }
        if !p.exists() {
            return t("Fișierul nu mai este acolo.").into();
        }
        let kind = if self.song() { Kind::Sound } else { Kind::Picture };
        match self.inside.as_ref().and_then(|i| i.of(kind).next()).map(|t| t.said()) {
            Some(c) if kind == Kind::Picture && !matches!(c.as_str(), "H.264" | "VP8" | "VP9" | "MPEG-4 (DivX, Xvid)") => cannot_show(&c),
            Some(_) if kind == Kind::Picture => t("Fișierul nu se poate reda. Cel mai probabil e stricat sau nu s-a copiat până la capăt.").into(),
            Some(c) => f("Windows nu știe să redea sunet în formatul {}, sau fișierul e stricat.", &[&c]),
            None => t("Windows nu știe să redea fișierul ăsta, sau fișierul e stricat.").into(),
        }
    }

    fn answer(&mut self, m: Msg, window: &mut Window, cx: &mut Context<Self>) {
        match m {
            Msg::Player(id, s) if id == self.id => return self.played(s, window, cx),
            // About a film that is no longer open: what it was drawn from is closed.
            Msg::Player(_, Said::Opened(engine::Opened { handles, .. }) | Said::Resized { handles, .. }) => handles.into_iter().for_each(engine::close_shared_handle),
            Msg::Player(..) => return,
            Msg::Folder(asked, all) => {
                if self.path.as_ref() == Some(&asked) && !self.list.own && all.contains(&asked) {
                    self.list.set(all, Some(&asked));
                }
            }
            Msg::Found(all, _) if all.is_empty() => self.say(t("Aici nu sunt filme sau muzică."), cx),
            Msg::Found(mut all, add) => {
                if !add && all.len() == 1 && list::is_list(&all[0]) {
                    // Not a list of films but one film cut in pieces.
                    let p = all.remove(0);
                    self.list.set(vec![p.clone()], Some(&p));
                    self.go(p, window, cx);
                    return;
                }
                self.side = true;
                let empty = self.path.is_none();
                if add {
                    self.list.add(all);
                } else {
                    self.list.set(all, None);
                    self.list.own = true;
                }
                if !add || empty {
                    self.next(window, cx);
                }
            }
            Msg::Inside(id, ..) if id != self.id => return,
            Msg::Inside(_, inside, files) => {
                self.words = files.iter().map(|f| beside(f)).collect();
                for t in inside.iter().flat_map(|i| i.of(Kind::Words)) {
                    let name = menu::named(&t.language, &t.name, "").unwrap_or_else(|| f("Subtitrarea {}", &[&(self.words.len() + 1)]));
                    let name = if t.forced { f("{} (doar ce e în altă limbă)", &[&name]) } else { name };
                    self.words.push(Choice { from: From::Inside(t.id), name, readable: t.is_text(), romanian: container::is_romanian(&t.language) && !t.forced, language: t.language.clone(), default: t.default || t.forced });
                }
                self.inside = inside;
                self.no_sound(cx);
                self.choose_words(self.first_words(), cx);
            }
            Msg::Lines(mine, lines) => {
                if self.reading.load(Ordering::Relaxed) != mine {
                    return;
                }
                self.subs.extend(lines);
                self.subs.sort_by(|a, b| a.from.total_cmp(&b.from));
            }
            Msg::Photo(kept) => match kept {
                true => self.say(t("Fotografia e în folderul Capturi din Imagini și se poate lipi oriunde."), cx),
                false => self.say(t("Fotografia nu s-a putut salva."), cx),
            },
            Msg::Tags(p, mut t) => {
                let cover = t.cover.take().and_then(|c| {
                    let b = image::RgbaImage::from_raw(c.w, c.h, c.bgra)?;
                    Some(Arc::new(RenderImage::new([image::Frame::new(b)])))
                });
                if let Some((_, _, Some(old))) = self.tags.replace((p, t, cover)) {
                    cx.defer(move |cx| cx.drop_image(old, None));
                }
            }
            Msg::Key(k) => match k {
                Key::Play if !self.now.playing => self.toggle(cx),
                Key::Pause if self.now.playing => self.toggle(cx),
                Key::Next => self.next(window, cx),
                Key::Previous => self.previous(window, cx),
                _ => {}
            },
            Msg::Asked(p) => {
                window.activate_window();
                if let Some(p) = p {
                    self.open(p, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn played(&mut self, s: Said, window: &mut Window, cx: &mut Context<Self>) {
        match s {
            Said::Frame(i) => {
                if let Some(t) = &self.now.texture {
                    t.current.store(i, Ordering::Release);
                    window.request_present();
                }
                if self.now.seen {
                    return;
                }
                self.now.seen = true;
            }
            Said::At(t) => {
                let lines = |this: &Self| this.lines().map(|l| l.from.to_bits()).collect::<Vec<_>>();
                let before = lines(self);
                if self.drag != Some(Track::Place) {
                    self.now.at = t;
                }
                // Nothing on the screen says the time: only a new line of subtitles is drawn.
                if !self.shows_bar() && before == lines(self) {
                    return;
                }
            }
            Said::Opened(o) => {
                self.now.length = o.duration;
                self.now.ready = true;
                self.now.playing = true;
                self.now.silent = !o.has_audio;
                self.sounds = o.sounds;
                if o.width > 0 {
                    self.now.texture = Some(self.ring(o.handles, o.width, o.height));
                }
                self.no_sound(cx);
                // The language chosen last time, if this film has it too.
                if let Some(l) = util::reg_text(HKEY_CURRENT_USER, KEY, "LimbaSunet").filter(|l| !l.is_empty())
                    && let Some(s) = self.sounds.iter().find(|s| container::language(&s.language).is_some_and(|n| n == l)).filter(|s| !s.on)
                {
                    self.set_sound(s.stream);
                }
                self.told_playing();
            }
            Said::Resized { width, height, handles } => {
                self.let_go();
                self.now.texture = Some(self.ring(handles, width, height));
            }
            Said::Playing(on) => {
                self.now.playing = on;
                self.now.ended &= !on;
                self.told_playing();
                self.wake(cx);
            }
            Said::Ended => {
                self.now.playing = false;
                self.now.ended = true;
                self.now.at = self.now.length.unwrap_or(self.now.at);
                self.keep_place();
                self.told_playing();
                if self.list.repeat == Repeat::One {
                    self.seek(0., cx);
                    self.send(Do::Play);
                } else if self.song() || self.list.own || self.list.shuffle() || self.list.repeat == Repeat::All {
                    self.next(window, cx);
                }
                self.wake(cx);
            }
            Said::Photo(p) => {
                let Some(p) = p else {
                    self.say(t("Fotografia nu s-a putut salva."), cx);
                    return;
                };
                let (a, name) = (self.answers.clone(), format!("{} {}", self.path.as_deref().map(stem).unwrap_or_default(), clock(self.now.at).replace(':', ".")));
                std::thread::spawn(move || {
                    let _ = a.send(Msg::Photo(photo::keep(&p, &name).inspect_err(|e| log::warn!("photo: {e}")).is_ok()));
                });
                return;
            }
            Said::Failed(why) => {
                log::warn!("{why}");
                self.now.playing = false;
                self.now.failed = true;
                self.told_playing();
            }
        }
        cx.notify();
    }

    fn told_playing(&self) {
        if let Some(c) = &self.controls {
            c.playing(self.now.playing);
        }
    }

    fn ring(&self, handles: Vec<u64>, width: u32, height: u32) -> SharedTexture {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        SharedTexture { id: NEXT.fetch_add(1, Ordering::Relaxed) as u64, handles: handles.into(), current: Arc::new(AtomicUsize::new(0)), width, height }
    }

    fn lines(&self) -> impl Iterator<Item = &subs::Line> {
        subs::at(&self.subs, self.now.at - self.delay).filter(|_| self.subs_on)
    }

    /// Says what is missing, once both the engine and the file have told what they know.
    fn no_sound(&mut self, cx: &mut Context<Self>) {
        if !self.now.ready || self.song() {
            return;
        }
        let codec = |kind| self.inside.as_ref().and_then(|i| i.of(kind).next()).map(|t| t.said());
        if self.now.texture.is_none() {
            // The room of the picture says it.
            cx.notify();
        } else if self.now.silent
            && let Some(c) = codec(Kind::Sound)
        {
            self.say(f("Filmul merge fără sunet: Windows nu știe formatul {}.", &[&c]), cx);
        }
    }

    fn set_sound(&mut self, stream: u32) {
        self.send(Do::Sound(stream));
        self.sounds.iter_mut().for_each(|s| s.on = s.stream == stream);
    }

    fn set_subs_on(&mut self, on: bool) {
        self.subs_on = on;
        let _ = util::reg_set_u32(HKEY_CURRENT_USER, KEY, "Subtitrare", u32::from(on));
    }

    fn set_rate(&mut self, rate: f64, cx: &mut Context<Self>) {
        self.rate = (rate.clamp(SLOWEST, FASTEST) * 100.).round() / 100.;
        self.send(Do::Rate(self.rate));
        self.say(f("Viteza: {}", &[&times(self.rate)]), cx);
        self.wake(cx);
    }

    fn set_top(&mut self, on: bool, cx: &mut Context<Self>) {
        self.top = on;
        self.place(None, cx);
    }

    /// Puts the window over the others or among them, and at a place if there is one.
    fn place(&self, at: Option<RECT>, cx: &mut Context<Self>) {
        let Some(h) = self.hwnd else { return };
        let over = if self.top || self.mini.is_some() { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let r = at.unwrap_or_default();
        let how = if at.is_some() { SET_WINDOW_POS_FLAGS(0) } else { SWP_NOMOVE | SWP_NOSIZE };
        // Not from in here: the window answers at once, and it is in use now.
        cx.spawn(async move |_, _| {
            // SAFETY: our own window, which this program ends with.
            let _ = unsafe { SetWindowPos(h, Some(over), r.left, r.top, r.right - r.left, r.bottom - r.top, how | SWP_NOACTIVATE) };
        })
        .detach();
    }

    /// A small window without a bar in the corner of the screen, over the others; and back.
    fn toggle_mini(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.hwnd else { return };
        if let Some(before) = self.mini.take() {
            self.place(None, cx);
            cx.spawn(async move |_, _| {
                // SAFETY: as in `place`; the place was filled in by Windows.
                let _ = unsafe { SetWindowPlacement(h, &raw const *before) };
            })
            .detach();
            cx.notify();
            return;
        }
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        let shape = picture::SHAPES[self.shape].1.or_else(|| self.now.texture.as_ref().map(|t| t.width as f32 / t.height.max(1) as f32)).unwrap_or(16. / 9.).clamp(0.6, 2.6);
        let scale = window.scale_factor();
        let mut before = Box::new(WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() });
        let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: our own window; both structures say their size.
        unsafe {
            if GetWindowPlacement(h, &raw mut *before).is_err() || !GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &raw mut screen).as_bool() {
                return;
            }
        }
        let area = screen.rcWork;
        let (wide, high, gap) = ((SMALL * scale) as i32, (SMALL * scale / shape) as i32, (16. * scale) as i32);
        self.mini = Some(before);
        self.menu = None;
        cx.spawn(async move |_, _| {
            // SAFETY: as above.
            unsafe {
                if IsZoomed(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), area.right - wide - gap, area.bottom - high - gap, wide, high, SWP_NOACTIVATE);
            }
        })
        .detach();
        cx.notify();
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        if !self.now.ready || self.now.failed {
            return;
        }
        if self.now.playing {
            self.send(Do::Pause);
        } else {
            if self.now.ended {
                self.send(Do::Seek(self.marks.0.unwrap_or(0.)));
            }
            self.send(Do::Play);
        }
        self.wake(cx);
    }

    fn seek(&mut self, to: f64, cx: &mut Context<Self>) {
        if !self.now.ready {
            return;
        }
        self.now.at = to.clamp(0., self.now.length.unwrap_or(f64::MAX));
        self.now.ended = false;
        self.send(Do::Seek(self.now.at));
        self.wake(cx);
    }

    fn loud(&self) -> f64 {
        // Ears hear steps of sound this way; the middle of the bar is half as loud.
        if self.muted { 0. } else { self.volume.powf(1.7) }
    }
    fn set_volume(&mut self, v: f64, cx: &mut Context<Self>) {
        let before = self.volume;
        self.volume = ((v * 100.).round() / 100.).clamp(0., LOUDEST);
        self.muted = false;
        self.send(Do::Volume(self.loud()));
        // Louder than the file is for now only: the next start is not a shock.
        let _ = util::reg_set_u32(HKEY_CURRENT_USER, KEY, "Volum", (self.volume.min(1.) * 100.).round() as u32);
        // Past the end of the bar only the number tells.
        if self.volume > 1. || before > 1. {
            self.say(f("Volum: {}%", &[&(self.volume * 100.).round()]), cx);
        }
        self.wake(cx);
    }
    fn mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        self.send(Do::Volume(self.loud()));
        self.wake(cx);
    }
    fn shows_bar(&self) -> bool {
        self.awake || self.song() || self.now.texture.is_none() || !self.now.playing || self.over_bar || self.drag.is_some() || self.menu.is_some()
    }

    /// Shows the controls, and hides them again once the mouse rests.
    fn wake(&mut self, cx: &mut Context<Self>) {
        self.woke = Instant::now();
        cx.notify();
        if self.awake && self.woke_waits {
            return;
        }
        self.awake = true;
        self.woke_waits = true;
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(left) = this.update(cx, |this, _| REST.saturating_sub(this.woke.elapsed())) else { return };
                if left.is_zero() {
                    break;
                }
                cx.background_executor().timer(left).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.awake = false;
                this.woke_waits = false;
                if !this.shows_bar() {
                    cx.hide_cursor_until_mouse_moves();
                }
                cx.notify();
            });
        })
        .detach();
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

    /// Asks for files or a folder, then does something with them.
    fn choose(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>, then: impl Fn(&mut Self, Vec<PathBuf>, &mut Window, &mut Context<Self>) + 'static) {
        let asked = comun::files::open(ask, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(paths) = asked.await {
                let _ = this.update_in(cx, |this, window, cx| then(this, paths, window, cx));
            }
        })
        .detach();
    }

    fn save_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.list.files().iter().find(|f| !list::is_address(f)).and_then(|f| f.parent()).map_or_else(comun::disk::videos, Path::to_owned);
        let asked = comun::files::save(Ask { title: t("Salvează lista").into(), kinds: &[("Liste", &["m3u8"])], dir: Some(dir), name: t("Lista mea.m3u8").into(), ..Ask::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(p) = asked.await {
                let _ = this.update_in(cx, |this, _, cx| this.write_list(p, cx));
            }
        })
        .detach();
    }

    fn write_list(&mut self, mut p: PathBuf, cx: &mut Context<Self>) {
        if !list::is_list(&p) {
            let mut n = p.into_os_string();
            n.push(".m3u8");
            p = n.into();
        }
        let text = list::write(self.list.files(), p.parent().unwrap_or(Path::new("")));
        match comun::disk::replace(&p, text.as_bytes()) {
            Ok(()) => self.say(t("Lista a fost salvată."), cx),
            Err(e) => {
                log::warn!("list: {e}");
                self.say(t("Lista nu s-a putut salva acolo."), cx);
            }
        }
    }

    fn act(&mut self, a: Act, window: &mut Window, cx: &mut Context<Self>) {
        let film = self.path.is_some() && !self.song();
        match a {
            Act::Toggle => self.toggle(cx),
            Act::Jump(by) => self.seek(self.now.at + by, cx),
            Act::Frame if film && self.now.ready => {
                self.send(Do::Step);
                self.wake(cx);
            }
            Act::Rate(by) => self.set_rate(self.rate + by, cx),
            Act::Normal => self.set_rate(1., cx),
            Act::Mark if self.now.ready => {
                let at = self.now.at;
                self.marks = match self.marks {
                    (None, _) => {
                        self.say(f("Se repetă de la {}. Apasă iar X la capăt.", &[&clock(at)]), cx);
                        (Some(at), None)
                    }
                    (Some(from), None) if at > from + 0.2 => {
                        self.say(f("Se repetă de la {} la {}.", &[&clock(from), &clock(at)]), cx);
                        (Some(from), Some(at))
                    }
                    (Some(from), None) => {
                        self.say(t("Capătul trebuie să fie după început."), cx);
                        (Some(from), None)
                    }
                    _ => {
                        self.say(t("Partea nu se mai repetă."), cx);
                        (None, None)
                    }
                };
                let part = self.marks.0.zip(self.marks.1);
                self.send(Do::Loop(part));
                if let Some((from, _)) = part {
                    self.seek(from, cx);
                }
            }
            Act::AskTime if self.now.ready => self.ask(Asked::Time, window, cx),
            Act::AskAddress => self.ask(Asked::Address, window, cx),
            Act::About if self.path.is_some() => self.ask(Asked::About, window, cx),
            Act::Keys => self.ask(Asked::Keys, window, cx),
            Act::Next => self.next(window, cx),
            Act::Previous => self.previous(window, cx),
            Act::NextChapter => {
                let to = self.chapter().map_or(0, |i| i + 1);
                self.act(Act::Chapter(to), window, cx);
            }
            Act::PreviousChapter => {
                if let Some(i) = self.chapter() {
                    // As with songs: first back to its start, then to the one before.
                    let late = self.now.at > self.chapters()[i].at + 3.;
                    self.act(Act::Chapter(if late { i } else { i.saturating_sub(1) }), window, cx);
                }
            }
            Act::Chapter(i) => {
                if let Some(at) = self.chapters().get(i).map(|c| c.at) {
                    self.say(self.chapter_name(i), cx);
                    self.seek(at, cx);
                }
            }
            Act::Shuffle => {
                let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
                self.list.set_shuffle(!self.list.shuffle(), seed);
                self.say(if self.list.shuffle() { t("Lista se redă amestecat.") } else { t("Lista se redă în ordine.") }, cx);
            }
            Act::NextRepeat => self.set_repeat(self.list.repeat.next(), cx),
            Act::Repeat(r) => self.set_repeat(if self.list.repeat == r { Repeat::Off } else { r }, cx),
            Act::Sound(stream) => {
                self.set_sound(stream);
                if let Some(i) = self.sounds.iter().position(|s| s.stream == stream) {
                    let language = container::language(&self.sounds[i].language).unwrap_or_default();
                    let _ = util::reg_set_text(HKEY_CURRENT_USER, KEY, "LimbaSunet", language);
                    self.say(f("Sunet: {}", &[&self.sound_name(i)]), cx);
                }
            }
            Act::NextSound if self.sounds.len() > 1 => {
                let to = self.sounds.iter().position(|s| s.on).map_or(0, |i| (i + 1) % self.sounds.len());
                self.act(Act::Sound(self.sounds[to].stream), window, cx);
            }
            Act::Volume(by) => self.set_volume(self.volume + by, cx),
            Act::Mute => self.mute(cx),
            Act::ToggleWords if film => {
                self.set_subs_on(!self.subs_on || self.word.is_none());
                if self.subs_on && self.word.is_none() {
                    self.choose_words(self.words.iter().position(|w| w.readable), cx);
                }
                self.say_words(cx);
            }
            Act::Words(None) => {
                self.set_subs_on(false);
                self.say_words(cx);
            }
            Act::Words(to) => {
                self.set_subs_on(true);
                self.choose_words(to, cx);
                if let Some(w) = self.word.and_then(|i| self.words.get(i)).filter(|w| matches!(w.from, From::Inside(_))) {
                    let _ = util::reg_set_text(HKEY_CURRENT_USER, KEY, "LimbaSubtitrare", &w.language);
                }
                self.say_words(cx);
            }
            Act::NextWords if film => {
                let good: Vec<usize> = (0..self.words.len()).filter(|i| self.words[*i].readable).collect();
                // After the last one: none, then the first again.
                let to = match self.word.filter(|_| self.subs_on) {
                    None => good.first().copied(),
                    Some(now) => good.into_iter().find(|i| *i > now),
                };
                self.act(Act::Words(to), window, cx);
            }
            Act::WordsFile => self.choose(Ask { title: t("Alege subtitrarea").into(), kinds: &[("Subtitrări", subs::FILES)], dir: self.path.as_deref().filter(|p| !list::is_address(p)).and_then(Path::parent).map(Path::to_owned), ..Ask::default() }, window, cx, |this, paths, _, cx| match paths.into_iter().find(|p| subs::is_subs(p)) {
                Some(p) => this.take_words(p, cx),
                None => this.say(t("Subtitrările sunt fișiere .srt, .vtt, .ass sau .sub."), cx),
            }),
            Act::Later(by) if self.word.is_some() => self.set_delay(self.delay + by, cx),
            Act::OnTime => self.set_delay(0., cx),
            Act::SoundLater(by) if film && !self.sounds.is_empty() => self.set_sound_delay(self.sound_delay + by, cx),
            Act::SoundOnTime => self.set_sound_delay(0., cx),
            Act::Letters(by) => {
                self.letters = self.letters.saturating_add_signed(by).clamp(50, 300);
                let _ = util::reg_set_u32(HKEY_CURRENT_USER, KEY, "Litere", self.letters);
                self.say(f("Literele subtitrării: {}%", &[&self.letters]), cx);
            }
            Act::Shape(i) => {
                self.shape = i;
                self.say(f("Proporții: {}", &[&t(picture::SHAPES[i].0)]), cx);
            }
            Act::Cut(i) => {
                self.cut = i;
                self.say(f("Decupare: {}", &[&t(picture::CUTS[i].0)]), cx);
            }
            Act::NextShape if film => self.act(Act::Shape((self.shape + 1) % picture::SHAPES.len()), window, cx),
            Act::NextCut if film => self.act(Act::Cut((self.cut + 1) % picture::CUTS.len()), window, cx),
            Act::Zoom(by) if film => self.set_zoom(self.zoom * by, cx),
            Act::ZoomNormal => self.set_zoom(1., cx),
            Act::Turn if film => {
                self.turned = (self.turned + 90) % 360;
                self.send(Do::Turn(self.turned));
            }
            Act::Photo if self.now.seen => self.send(Do::Photo),
            Act::Top => {
                self.set_top(!self.top, cx);
                self.say(if self.top { t("Fereastra stă deasupra celorlalte.") } else { t("Fereastra nu mai stă deasupra.") }, cx);
            }
            Act::Mini if self.path.is_some() => self.toggle_mini(window, cx),
            Act::Full if self.mini.is_none() => window.toggle_fullscreen(),
            Act::ShowList => {
                self.side = !self.side;
                cx.notify();
            }
            Act::Add => self.choose(Ask { title: t("Adaugă la listă").into(), kinds: media::OPENS, many: true, ..Ask::default() }, window, cx, |this, paths, window, cx| this.dropped(&paths, true, window, cx)),
            Act::Clear => {
                self.list.set(vec![], None);
                self.list.own = true;
                cx.notify();
            }
            Act::SaveList => self.save_list(window, cx),
            Act::Open => self.choose(Ask { kinds: media::OPENS, many: true, ..Ask::default() }, window, cx, |this, paths, window, cx| this.dropped(&paths, false, window, cx)),
            Act::OpenFolder => self.choose(Ask { title: t("Deschide un folder").into(), folders: true, ..Ask::default() }, window, cx, |this, paths, window, cx| this.dropped(&paths, false, window, cx)),
            _ => {}
        }
    }

    fn set_repeat(&mut self, r: Repeat, cx: &mut Context<Self>) {
        self.list.repeat = r;
        self.say(
            match r {
                Repeat::Off => t("Nu se repetă nimic."),
                Repeat::One => t("Se repetă fișierul ăsta."),
                Repeat::All => t("Se repetă toată lista."),
            },
            cx,
        );
    }

    fn set_zoom(&mut self, z: f32, cx: &mut Context<Self>) {
        // Steps in and out don't meet exactly at the usual size.
        let z = if (z - 1.).abs() < 0.02 { 1. } else { z };
        self.zoom = z.clamp(picture::FARTHEST, picture::CLOSEST);
        self.say(f("Mărimea imaginii: {}%", &[&(self.zoom * 100.).round()]), cx);
    }

    fn set_delay(&mut self, to: f64, cx: &mut Context<Self>) {
        self.delay = (to * 1000.).round() / 1000.;
        let ms = (self.delay * 1000.) as i32;
        if let Some(p) = &self.path {
            let p = p.to_string_lossy();
            if ms == 0 { util::reg_delete(HKEY_CURRENT_USER, LATER, &p) } else { drop(util::reg_set_u32(HKEY_CURRENT_USER, LATER, &p, ms.cast_unsigned())) }
        }
        let text = match ms {
            0 => t("Subtitrarea vine la timpul din fișier.").to_owned(),
            1.. => f("Subtitrarea vine cu {} ms mai târziu.", &[&ms]),
            _ => f("Subtitrarea vine cu {} ms mai devreme.", &[&-ms]),
        };
        self.say(text, cx);
    }

    fn set_sound_delay(&mut self, to: f64, cx: &mut Context<Self>) {
        let ms = ((to * 1000.).round() as i32).clamp(-sound::FAR, sound::FAR);
        self.sound_delay = f64::from(ms) / 1000.;
        self.send(Do::SoundDelay(ms));
        if let Some(p) = &self.path {
            let p = p.to_string_lossy();
            if ms == 0 { util::reg_delete(HKEY_CURRENT_USER, SOUND_LATER, &p) } else { drop(util::reg_set_u32(HKEY_CURRENT_USER, SOUND_LATER, &p, ms.cast_unsigned())) }
        }
        let text = match ms {
            0 => t("Sunetul vine odată cu imaginea.").to_owned(),
            1.. => f("Sunetul vine cu {} ms mai târziu.", &[&ms]),
            _ => f("Sunetul vine cu {} ms mai devreme.", &[&-ms]),
        };
        self.say(text, cx);
    }

    fn say_words(&mut self, cx: &mut Context<Self>) {
        let text = match self.word.and_then(|i| self.words.get(i)).filter(|_| self.subs_on) {
            Some(w) => f("Subtitrare: {}", &[&w.name]),
            None if self.words.iter().any(|w| w.readable) => t("Fără subtitrare").to_owned(),
            None => t("Filmul nu are subtitrare. Trage una peste fereastră.").to_owned(),
        };
        self.say(text, cx);
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if self.asked.is_some() {
            if key == "escape" || key == "f1" || key == "enter" && matches!(self.asked, Some(Asked::Keys | Asked::About)) {
                self.dismiss(window, cx);
            }
            return;
        }
        if self.menu.is_some() {
            if key == "escape" {
                self.menu = None;
                cx.notify();
            }
            return;
        }
        if m.platform {
            return;
        }
        let act = match (key, m.control, m.alt, m.shift) {
            ("right", false, false, false) => Act::Jump(5.),
            ("left", false, false, false) => Act::Jump(-5.),
            ("right", false, false, true) => Act::Jump(3.),
            ("left", false, false, true) => Act::Jump(-3.),
            ("right", false, true, false) => Act::Jump(10.),
            ("left", false, true, false) => Act::Jump(-10.),
            ("right", true, false, false) => Act::Jump(60.),
            ("left", true, false, false) => Act::Jump(-60.),
            ("right", true, true, false) => Act::Jump(300.),
            ("left", true, true, false) => Act::Jump(-300.),
            ("up", false, false, true) => Act::Letters(10),
            ("down", false, false, true) => Act::Letters(-10),
            ("up", _, false, false) => Act::Volume(0.05),
            ("down", _, false, false) => Act::Volume(-0.05),
            (_, _, true, _) => return,
            ("o", true, ..) => Act::Open,
            ("f", true, ..) => Act::OpenFolder,
            ("n", true, ..) => Act::AskAddress,
            ("t", true, ..) => Act::AskTime,
            ("y", true, ..) => Act::SaveList,
            ("i", true, ..) => Act::About,
            (_, true, ..) => return,
            // These are for one press: held, they would go back and forth.
            ("space" | "k", ..) if !e.is_held => Act::Toggle,
            ("n", .., true) if !e.is_held => Act::NextChapter,
            ("p", .., true) if !e.is_held => Act::PreviousChapter,
            ("pagedown" | "n", ..) if !e.is_held => Act::Next,
            ("pageup" | "p", ..) if !e.is_held => Act::Previous,
            ("m", ..) if !e.is_held => Act::Mute,
            ("s", .., true) if !e.is_held => Act::Photo,
            ("s", ..) if !e.is_held => Act::ToggleWords,
            ("r", .., true) if !e.is_held => Act::NextRepeat,
            ("r", ..) if !e.is_held => Act::Shuffle,
            ("l", ..) if !e.is_held => Act::ShowList,
            ("x", ..) if !e.is_held => Act::Mark,
            ("i", ..) if !e.is_held => Act::Mini,
            ("o", ..) if !e.is_held => Act::Top,
            ("f" | "f11" | "enter", ..) if !e.is_held => Act::Full,
            ("f1", ..) => Act::Keys,
            ("b", ..) => Act::NextSound,
            ("v", ..) => Act::NextWords,
            ("g", .., true) => Act::SoundLater(-0.05),
            ("h", .., true) => Act::SoundLater(0.05),
            ("g", ..) => Act::Later(-0.05),
            ("h", ..) => Act::Later(0.05),
            ("e", ..) => Act::Frame,
            ("]" | "}", ..) => Act::Rate(0.1),
            ("[" | "{", ..) => Act::Rate(-0.1),
            ("=", ..) => Act::Normal,
            ("a", ..) => Act::NextShape,
            ("c", ..) => Act::NextCut,
            ("z", .., true) => Act::Zoom(0.8),
            ("z", ..) => Act::Zoom(1.25),
            ("t", ..) => Act::Turn,
            ("home", ..) => return self.seek(0., cx),
            ("escape", ..) if window.is_fullscreen() => Act::Full,
            ("escape", ..) if self.mini.is_some() => Act::Mini,
            _ => return,
        };
        self.act(act, window, cx);
    }

    fn drag_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(t) = self.drag else { return };
        let b = self.bars[t as usize].get();
        let part = (f64::from(f32::from(x - b.left())) / f64::from(f32::from(b.size.width).max(1.))).clamp(0., 1.);
        match t {
            Track::Place => {
                if let Some(l) = self.now.length {
                    self.seek(part * l, cx);
                }
            }
            Track::Volume => self.set_volume(part, cx),
        }
    }

    fn track(&self, t: Track, part: f64, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let part = part.clamp(0., 1.) as f32;
        let place = Rc::clone(&self.bars[t as usize]);
        let held = self.drag == Some(t);
        // Drawn on the thin line, counted from its top.
        let marks: Vec<gpui::Div> = if t == Track::Place { self.on_the_bar().collect() } else { vec![] };
        let (id, label) = match t {
            Track::Place => ("place", comun::t("Locul din film")),
            Track::Volume => ("volume", comun::t("Volum")),
        };
        div()
            .id(id)
            .role(gpui::Role::Slider)
            .aria_label(label)
            .group("track")
            .relative()
            .h(px(24.))
            .flex()
            .items_center()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.drag = Some(t);
                    this.drag_to(e.position.x, cx);
                    cx.stop_propagation();
                }),
            )
            .child(canvas(move |b, _, _| place.set(b), |_, (), _, _| {}).absolute().inset_0())
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme::wash_strong())
                    .child(div().h_full().w(gpui::relative(part)).rounded_full().bg(theme::signal()))
                    .children(marks)
                    .child(div().absolute().top(px(-4.)).left(gpui::relative(part)).ml(px(-6.)).size(px(12.)).rounded_full().bg(theme::text()).when(!held, |d| d.opacity(0.).group_hover("track", |s| s.opacity(1.)))),
            )
    }

    fn tool(id: &'static str, icon: Icon, label: &'static str, act: Act, cx: &mut Context<Self>) -> IconButton {
        IconButton::new(id, icon, label).tooltip(move |_, cx| cx.new(|_| comun::Hint(label.into())).into()).on_click(cx.listener(move |this, _, window, cx| {
            this.focus.focus(window, cx);
            this.act(act, window, cx);
        }))
    }

    /// The chapters and the part that repeats, on the bar of the film.
    fn on_the_bar(&self) -> impl Iterator<Item = gpui::Div> + use<> {
        let long = self.now.length.unwrap_or(0.);
        let part = move |t: f64| gpui::relative((t / long.max(0.001)).clamp(0., 1.) as f32);
        let chapters: Vec<f64> = if long > 0. { self.chapters().iter().map(|c| c.at).filter(|at| *at > 0. && *at < long).collect() } else { vec![] };
        let marks = self.marks.0.filter(|_| long > 0.).map(|from| (from, self.marks.1));
        let round = marks.map(|(from, to)| {
            let d = div().absolute().top(px(-3.)).h(px(10.)).left(part(from)).rounded(px(2.)).border_1().border_color(theme::text());
            match to {
                Some(to) => d.w(part(to - from)),
                None => d.w(px(2.)).bg(theme::text()),
            }
        });
        chapters.into_iter().map(move |at| div().absolute().top(px(-2.)).left(part(at)).w(px(2.)).h(px(8.)).bg(theme::text_muted())).chain(round)
    }

    fn bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let several = self.list.files().len() > 1;
        let time = self.now.length.map_or_else(|| clock(self.now.at), |l| format!("{} / {}", clock(self.now.at), clock(l)));
        let part = self.now.length.map_or(0., |l| self.now.at / l.max(0.001));
        let full = window.is_fullscreen();
        let mini = self.mini.is_some();
        // In a narrow window what is less used is left to the menu.
        let wide = f32::from(window.viewport_size().width) - if self.side && !mini { LIST } else { 0. };
        div()
            .id("controls")
            .occlude()
            .w_full()
            .max_w(px(1100.))
            .flex()
            .items_center()
            .gap(theme::s_4())
            .px(theme::s_12())
            .py(if mini { theme::s_4() } else { theme::s_8() })
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .shadow(theme::elev_float())
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.over_bar = *over;
                this.wake(cx);
            }))
            .when(several && wide > 460., |d| d.child(Self::tool("prev", Icon::ArrowLeft, t("Înapoi (P)"), Act::Previous, cx).disabled(!self.list.has_before())))
            .child(if self.now.playing { Self::tool("play", Icon::Pause, t("Pauză (Spațiu)"), Act::Toggle, cx) } else { Self::tool("play", Icon::PlayBadge, t("Pornește (Spațiu)"), Act::Toggle, cx) })
            .when(several && wide > 460., |d| d.child(Self::tool("next", Icon::ArrowRight, t("Înainte (N)"), Act::Next, cx).disabled(!self.list.has_after())))
            .child(div().flex_1().min_w(px(40.)).mx(theme::s_12()).child(self.track(Track::Place, part, cx)))
            .when(wide > 400., |d| d.child(theme::type_detail(div()).flex_none().pr(theme::s_8()).child(time)))
            .child(Self::tool("mute", if self.muted || self.volume == 0. { Icon::VolumeMuted } else { Icon::Volume }, t("Fără sunet (M)"), Act::Mute, cx))
            .when(wide > 700., |d| d.child(div().w(px(80.)).flex_none().mx(theme::s_4()).child(self.track(Track::Volume, if self.muted { 0. } else { self.volume }, cx))))
            .when(wide > 600., |d| {
                d.child(
                    div()
                        .id("rate")
                        .a11y_button(t("Viteza"))
                        .flex_none()
                        .w(px(48.))
                        .py(theme::s_4())
                        .flex()
                        .justify_center()
                        .rounded(theme::r_8())
                        .cursor_pointer()
                        .text_size(theme::fs_12())
                        .text_color(if (self.rate - 1.).abs() < 0.001 { theme::text_muted() } else { theme::signal() })
                        .hover(|s| s.bg(theme::wash()))
                        .tooltip(|_, cx| cx.new(|_| comun::Hint(t("Viteza ([ și ])").into())).into())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let to = RATES.into_iter().find(|r| *r > this.rate + 0.001).unwrap_or(RATES[0]);
                            this.set_rate(to, cx);
                        }))
                        .child(times(self.rate)),
                )
            })
            .when(self.words.iter().any(|w| w.readable) && wide > 540., |d| d.child(Self::tool("subs", if self.subs_on && self.word.is_some() { Icon::Font } else { Icon::EyeOff }, t("Subtitrare (S)"), Act::ToggleWords, cx)))
            .when(!mini && wide > 460. && (several || self.side), |d| d.child(Self::tool("list", Icon::ViewList, t("Lista (L)"), Act::ShowList, cx)))
            .when(!mini, |d| {
                d.child(IconButton::new("more", Icon::More, t("Mai multe")).tooltip(|_, cx| cx.new(|_| comun::Hint(t("Mai multe").into())).into()).on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| {
                    let at = e.position();
                    this.open_menu(at, cx);
                })))
            })
            .when(!mini && !self.song(), |d| d.child(Self::tool("full", if full { Icon::FullscreenExit } else { Icon::Fullscreen }, t("Tot ecranul (F)"), Act::Full, cx)))
            .when(mini, |d| d.child(Self::tool("mini", Icon::WinRestore, t("Fereastra mare (I)"), Act::Mini, cx)))
    }

    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self.path.as_ref().filter(|_| !self.song()).map_or_else(|| TITLE.to_owned(), |p| stem(p));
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
                    .caption_area(WindowControlArea::Drag)
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(theme::FW_STRONG).child(title)),
            )
            .when(self.path.is_some(), |d| d.child(Self::tool("pin", Icon::Pin, t("Mereu deasupra (O)"), Act::Top, cx).selected(self.top)))
            .child(Self::tool("open", Icon::Folder, t("Deschide (Ctrl+O)"), Act::Open, cx))
            .child(div().flex_none().w_px().h(theme::s_16()).mx(theme::s_8()).bg(theme::line()))
            .child(comun::caption_buttons(window))
    }

    fn side(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let n = self.list.files().len();
        let e = cx.entity();
        let rows = uniform_list("files", n, move |range, _, cx| e.update(cx, |this, cx| range.filter_map(|i| this.row(i, cx)).collect::<Vec<_>>())).flex_1().min_h_0();
        let empty = div().flex_1().flex().items_center().justify_center().px(theme::s_16()).text_center().text_color(theme::text_muted()).child(t("Trage aici filme, muzică sau foldere."));
        let repeat = self.list.repeat;
        div()
            .id("side")
            .w(px(LIST))
            .flex_none()
            .h_full()
            .p(theme::s_8())
            .flex()
            .flex_col()
            .bg(theme::paper())
            .border_l_1()
            .border_color(theme::line())
            .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(theme::signal_wash()))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.dropped(paths.paths(), true, window, cx)))
            .map(|d| if n == 0 { d.child(empty) } else { d.child(rows) })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .pt(theme::s_8())
                    .gap(theme::s_2())
                    .child(Self::tool("add", Icon::Plus, t("Adaugă fișiere"), Act::Add, cx))
                    .child(Self::tool("shuffle", Icon::Compare, t("Amestecă (R)"), Act::Shuffle, cx).selected(self.list.shuffle()))
                    .child(Self::tool("repeat", Icon::Refresh, if repeat == Repeat::One { t("Se repetă fișierul ăsta (Shift+R)") } else { t("Repetă (Shift+R)") }, Act::NextRepeat, cx).selected(repeat != Repeat::Off))
                    .when(repeat != Repeat::Off, |d| d.child(theme::type_detail(div()).child(if repeat == Repeat::One { t("un fișier") } else { t("toată lista") })))
                    .child(div().flex_1())
                    .child(Self::tool("save", Icon::Update, t("Salvează lista (Ctrl+Y)"), Act::SaveList, cx).disabled(n == 0))
                    .child(Self::tool("clear", Icon::Trash, t("Golește lista"), Act::Clear, cx).disabled(n == 0)),
            )
    }

    /// A file of the list.
    fn row(&self, i: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name: SharedString = stem(self.list.files().get(i)?).into();
        let on = self.list.at() == Some(i);
        Some(
            div()
                .id(("file", i))
                .a11y_toggle(name.clone(), on)
                .group("file")
                .w_full()
                .h(px(36.))
                .px(theme::s_12())
                .flex()
                .items_center()
                .gap(theme::s_4())
                .rounded(theme::r_8())
                .border_t_2()
                .border_color(gpui::transparent_black())
                .cursor_pointer()
                .when(on, |d| d.bg(theme::wash_strong()).text_color(theme::signal()))
                .when(!on, |d| d.hover(|s| s.bg(theme::wash())))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name.clone()))
                .child(
                    div().flex_none().opacity(0.).group_hover("file", |s| s.opacity(1.)).child(IconButton::new(("out", i), Icon::Close, t("Scoate din listă")).on_click(cx.listener(move |this, _, _, cx| {
                        this.list.remove(i);
                        cx.stop_propagation();
                        cx.notify();
                    }))),
                )
                .on_drag(Carried(i, name), |c, _, _, cx| cx.new(|_| CarriedLook(c.1.clone())))
                .drag_over::<Carried>(|s, _, _, _| s.border_color(theme::signal()))
                .on_drop(cx.listener(move |this, c: &Carried, _, cx| {
                    // It goes before the one it is let go on.
                    this.list.shift(c.0, if c.0 < i { i - 1 } else { i });
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    if let Some(p) = this.list.go(i) {
                        this.go(p, window, cx);
                    }
                }))
                .into_any_element(),
        )
    }

    fn cover(&self, room: gpui::Size<Pixels>) -> impl IntoElement + use<> {
        let p = self.path.clone().unwrap_or_default();
        let tags = self.tags.as_ref().filter(|t| t.0 == p);
        let title = tags.map(|t| t.1.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| stem(&p));
        let who = tags.map(|t| [t.1.artist.clone(), t.1.album.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")).unwrap_or_default();
        let cover = tags.and_then(|t| t.2.clone());
        // In a small window: a small picture, without who sings, and as much as fits above the bar.
        let small = room.height < px(460.);
        let side = if small { (room.height - px(130.)).clamp(px(48.), px(280.)) } else { px(280.) };
        let square = div().size(side).flex_none().rounded(theme::r_12()).overflow_hidden().shadow(theme::elev_2()).bg(theme::wash()).flex().items_center().justify_center();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::s_8())
            .px(theme::s_32())
            .pb(px(if small { 56. } else { 84. }))
            .child(match cover {
                Some(c) => square.child(img(c).size(side).object_fit(gpui::ObjectFit::Cover).rounded(theme::r_12())),
                None => square.child(svg().path(Icon::KfMusic.path()).size(side * 0.34).text_color(theme::text_subtle())),
            })
            .child(div().when(!small, |d| d.mt(theme::s_12())).max_w_full().text_size(px(if small { 14. } else { 22. })).font_weight(theme::FW_STRONG).text_center().truncate().child(title))
            .when(!small && !who.is_empty(), |d| d.child(div().max_w_full().text_center().text_color(theme::text_muted()).child(who)))
    }

    fn stage(&self, room: gpui::Size<Pixels>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let middle = || div().size_full().flex().flex_col().items_center().justify_center().gap(theme::s_16());
        if self.path.is_none() {
            return middle()
                .child(svg().path(Icon::KfVideos.path()).size(px(64.)).text_color(theme::text_subtle()))
                .child(div().text_color(theme::text_muted()).child(t("Trage aici un film sau o melodie.")))
                .child(Button::new("choose", t("Alege un fișier")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.act(Act::Open, window, cx))))
                .into_any_element();
        }
        if self.now.failed {
            return middle()
                .child(div().max_w(px(560.)).px(theme::s_16()).text_center().text_color(theme::text_muted()).child(self.why()))
                .into_any_element();
        }
        if self.song() {
            return self.cover(room).into_any_element();
        }
        if self.now.ready && self.now.texture.is_none() {
            let codec = self.inside.as_ref().and_then(|i| i.of(Kind::Picture).next()).map(|t| t.said());
            let text = codec.map_or_else(|| t("Windows nu știe să redea imaginea filmului.").to_owned(), |c| cannot_show(&c));
            return middle()
                .child(div().text_color(theme::video_ink()).child(t("Se aude doar sunetul.")))
                .child(div().max_w(px(560.)).px(theme::s_16()).text_center().text_color(theme::video_ink_muted()).child(text))
                .into_any_element();
        }
        if !self.now.ready && self.path.as_ref().is_some_and(|p| list::is_address(p)) {
            return middle().child(div().text_color(theme::video_ink_muted()).child(t("Se deschide adresa…"))).into_any_element();
        }
        let mut stage = div().relative().size_full().flex().items_center().justify_center();
        if let Some(t) = self.now.texture.as_ref().filter(|_| self.now.seen) {
            let scale = window.scale_factor();
            #[expect(clippy::cast_precision_loss, reason = "sizes of a screen")]
            let picture = (t.width as f32, t.height as f32);
            let room = (f32::from(room.width), f32::from(room.height));
            let ((w, h), (all_w, all_h)) = picture::place(room, picture, picture::SHAPES[self.shape].1, picture::CUTS[self.cut].1, self.zoom);
            let snap = |v: f32| (v * scale).round() / scale;
            // Placed by hand: larger than the window, it still stays in its middle.
            let part = div().absolute().overflow_hidden().w(px(snap(w))).h(px(snap(h))).left(px(snap((room.0 - w) / 2.))).top(px(snap((room.1 - h) / 2.)));
            let all = gpui::surface(t.clone()).object_fit(gpui::ObjectFit::Fill).absolute().w(px(snap(all_w))).h(px(snap(all_h))).left(px(snap((w - all_w) / 2.))).top(px(snap((h - all_h) / 2.)));
            stage = stage.child(part.child(all));
        }
        let lines: Vec<String> = self.lines().flat_map(|l| l.text.lines()).map(str::to_owned).collect();
        if !lines.is_empty() {
            let letters = ((f32::from(room.height) * 0.045).clamp(14., 56.) * self.letters as f32 / 100.).max(10.);
            let up = if self.shows_bar() { if self.mini.is_some() { 64. } else { 96. } } else { f32::from(room.height) * 0.05 };
            stage = stage.child(div().absolute().bottom(px(up)).left_0().right_0().px(theme::s_16()).flex().flex_col().items_center().children(
                lines.into_iter().map(|t| div().max_w_full().px(px(letters * 0.4)).bg(gpui::rgba(0x0000_00a0)).text_color(gpui::white()).text_size(px(letters)).line_height(px(letters * 1.4)).text_center().child(t)),
            ));
        }
        stage.into_any_element()
    }
}

/// Everything that can be played in files, folders (with those in them) and lists.
fn gathered(from: Vec<PathBuf>) -> Vec<PathBuf> {
    fn folder(dir: &Path, deep: usize, all: &mut Vec<PathBuf>) {
        all.extend(media::folder(dir, false));
        all.extend(media::folder(dir, true));
        let mut inside: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
        inside.sort_by(|a, b| arke_core::sort::natural_cmp(&a.to_string_lossy().to_lowercase(), &b.to_string_lossy().to_lowercase()));
        for d in inside {
            if deep > 0 && all.len() < MOST {
                folder(&d, deep - 1, all);
            }
        }
    }
    let mut all = vec![];
    for p in from {
        if p.is_dir() {
            folder(&p, 3, &mut all);
        } else if list::is_list(&p) {
            let text = std::fs::read(&p).map(|b| subs::letters(&b)).unwrap_or_default();
            match list::read(&text, p.parent().unwrap_or(Path::new(""))) {
                Some(files) => all.extend(files),
                None => all.push(p),
            }
        } else {
            all.push(p);
        }
    }
    all.truncate(MOST);
    all
}

fn beside(file: &Path) -> Choice {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Choice { from: From::File(file.to_owned()), name, readable: true, romanian: subs::is_romanian(file), language: String::new(), default: false }
}

/// Windows plays two kinds of pictures only after something is added to it.
fn cannot_show(codec: &str) -> String {
    match codec {
        "HEVC (H.265)" => t("Imaginea e în formatul HEVC (H.265). Windows îl redă după ce instalezi „HEVC Video Extensions” din Microsoft Store.").into(),
        "AV1" => t("Imaginea e în formatul AV1. Windows îl redă după ce instalezi „AV1 Video Extension” din Microsoft Store.").into(),
        c => f("Windows nu știe să redea imagini în formatul {}.", &[&c]),
    }
}

impl Render for Films {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let full = window.is_fullscreen() && !self.song();
        let mini = self.mini.is_some();
        let list = self.side && !full && !mini && (self.path.is_some() || !self.list.files().is_empty());
        let whole = window.viewport_size();
        // Nothing around the film.
        let bare = full || mini;
        let gap = if bare { px(0.) } else { theme::paper_gap() };
        let top = if bare { px(0.) } else { theme::h_bar() };
        let room = size(whole.width - gap * 2. - if list { px(LIST) } else { px(0.) }, whole.height - gap - top);
        let film = self.path.is_some() && !self.song() && !self.now.failed;
        let stage = self.stage(room, window, cx);
        let bar = (self.path.is_some() && !self.now.failed && self.shows_bar()).then(|| self.bar(window, cx).into_any_element());
        let menu = self.menu(window, cx);
        let dialog = self.dialog(window, cx);
        let side = list.then(|| self.side(cx).into_any_element());
        let e = cx.entity();
        let dragging = self.drag.is_some();
        div()
            .id("root")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .bg(if full { gpui::rgb(0) } else { theme::frame() })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| this.open_menu(e.position, cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                // The small window has no bar: it is moved by the film itself.
                if let Some(from) = this.pressed
                    && e.pressed_button == Some(MouseButton::Left)
                    && (e.position - from).magnitude() > 4.
                {
                    this.pressed = None;
                    window.start_window_move();
                }
                if e.position != this.mouse {
                    this.mouse = e.position;
                    if !this.awake || this.woke.elapsed() > Duration::from_millis(300) {
                        this.wake(cx);
                    }
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.dropped(paths.paths(), false, window, cx);
            }))
            .when(!bare, |d| d.child(self.top_bar(window, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .overflow_hidden()
                    .when(!bare, |d| d.mx(theme::paper_gap()).mb(theme::paper_gap()).rounded(theme::r_paper()).shadow(theme::elev_2()))
                    .bg(if film { gpui::rgb(0) } else { theme::paper() })
                    .child(
                        div()
                            .id("stage")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, _| this.pressed = this.mini.is_some().then_some(e.position)))
                            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.pressed = None))
                            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                                if !film {
                                    return;
                                }
                                this.toggle(cx);
                                if e.click_count() == 2 {
                                    this.act(if this.mini.is_some() { Act::Mini } else { Act::Full }, window, cx);
                                }
                            }))
                            .on_scroll(cx.listener(|this, e: &ScrollEvent, window, cx| {
                                let by = f32::from(e.delta.pixel_delta(px(20.)).y).signum();
                                if e.modifiers.control {
                                    return this.act(Act::Letters(by as i32 * 10), window, cx);
                                }
                                this.set_volume(this.volume + f64::from(by) * 0.05, cx);
                            }))
                            .child(stage)
                            .children(bar.map(|b| div().absolute().bottom(px(if mini { 8. } else { 16. })).left_0().right_0().px(if mini { theme::s_8() } else { theme::s_16() }).flex().justify_center().child(motion::appear(div().w_full().flex().justify_center().child(b), "bar", 0., 0.)))),
                    )
                    .children(side),
            )
            .children(self.note.clone().map(|n| {
                div().absolute().top(px(if mini { 8. } else { 64. })).px(theme::s_16()).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("say", self.note_at),
                    0.,
                    motion::SLIDE,
                ))
            }))
            .children(menu)
            .children(dialog)
            .when(dragging, |d| {
                let end = e.clone();
                d.child(
                    canvas(
                        |_, _, _| {},
                        move |_, (), window, _| {
                            window.on_mouse_event(move |m: &MouseMoveEvent, phase, _, cx| {
                                if phase == gpui::DispatchPhase::Capture {
                                    e.update(cx, |this, cx| this.drag_to(m.position.x, cx));
                                }
                            });
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == gpui::DispatchPhase::Capture {
                                    end.update(cx, |this, cx| {
                                        this.drag = None;
                                        this.wake(cx);
                                    });
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    const ALL: &[&str] = &["mp4", "mkv", "mov", "avi", "webm", "m4v", "wmv", "mpg", "mpeg", "m2ts", "3gp", "mp3", "wav", "flac", "m4a", "aac", "ogg", "opus", "wma", "m3u8"];
    // Not "ts", which is a program in TypeScript as often as a film; the list of files is ours too.
    debug_assert_eq!(ALL.len(), media::VIDEO.len() + media::AUDIO.len());
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Bobina - Filme și muzică", "Bobina", "Filmele mele"], folder: "FilmeleMele", file: "filme.exe", about: "Filme și muzică", opens: Some(comun::install::Opens { kind: "Film sau muzică", extensions: ALL }) };
    if me.started_for_setup() {
        return;
    }
    let open = std::env::args_os().nth(1).map(PathBuf::from);
    if comun::one::hand_over(ID, open.as_ref()) {
        return;
    }
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        components::dialog::bind_keys(cx);
        text_input::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(1180.), px(760.)), size(px(320.), px(180.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Films::new(open, window, cx))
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
    fn times_are_said_as_people_say_them() {
        assert_eq!([clock(0.), clock(65.9), clock(3725.), clock(-1.)], ["0:00", "1:05", "1:02:05", "0:00"]);
        assert_eq!(stem(Path::new(r"C:\a\b.c.mp4")), "b.c");
        assert_eq!([times(1.), times(1.1), times(0.25)], ["1×", "1.1×", "0.25×"].map(|s| point(s.into())));
    }

    #[test]
    fn all_that_plays_can_be_chosen() {
        let all = media::OPENS[0].1;
        assert!(media::VIDEO.iter().chain(media::AUDIO).all(|e| all.contains(e)));
    }

    /// Texts that stand in tables are not found by the check in `comun`, which looks for the calls of `t`.
    #[test]
    fn texts_in_tables_have_their_english() {
        let mut all: Vec<&str> = asks::KEYS.iter().flat_map(|(name, keys)| keys.iter().map(|k| k.1).chain([*name])).collect();
        all.extend(asks::KEYS.iter().flat_map(|k| k.1).map(|k| k.0).filter(|k| k.contains('ț')));
        // Shapes in whole numbers are written the same everywhere.
        all.extend(picture::SHAPES.iter().map(|s| s.0).chain(picture::CUTS.iter().map(|c| c.0)).filter(|s| s.contains(',') || !s.contains(':')));
        all.extend("ro en fr de es it pt hu ru uk bg sr hr pl cs sk el tr nl sv no da fi ja ko zh ar he hi".split(' ').filter_map(container::language));
        all.extend(media::OPENS.iter().map(|k| k.0).chain(["Liste", "Subtitrări"]));
        let missing: Vec<&str> = all.into_iter().filter(|ro| comun::lang::english(ro) == *ro && !["Folder", "Hindi"].contains(ro)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn folders_and_lists_are_gathered() {
        let d = std::env::temp_dir().join(format!("filme-lista-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sezon 2")).unwrap();
        for f in ["10.mkv", "2.mkv", "poza.jpg", "a.mp3", r"sezon 2\1.mp4"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        assert_eq!(gathered(vec![d.clone()]), ["2.mkv", "10.mkv", "a.mp3", r"sezon 2\1.mp4"].map(|f| d.join(f)));
        std::fs::write(d.join("l.m3u8"), "#EXTM3U\r\n2.mkv\r\nhttps://a.ro/x.mp4\r\n").unwrap();
        assert_eq!(gathered(vec![d.join("l.m3u8"), d.join("a.mp3")]), [d.join("2.mkv"), "https://a.ro/x.mp4".into(), d.join("a.mp3")]);
        std::fs::write(d.join("flux.m3u8"), "#EXTM3U\n#EXT-X-TARGETDURATION:2\n1.ts\n").unwrap();
        assert_eq!(gathered(vec![d.join("flux.m3u8")]), [d.join("flux.m3u8")]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
