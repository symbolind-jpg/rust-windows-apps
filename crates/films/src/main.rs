//! Player: plays films and music. A song brings the others of its folder along.
#![windows_subsystem = "windows"]

mod engine;
mod media;
mod player;
mod subs;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, IconButton};
use arke_ui::motion;
use arke_ui::theme::{self, UiFont as _};
use gpui::{
    AnyElement, App, Bounds, Context, ExternalPaths, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, RenderImage, ScrollEvent, SharedString,
    SharedTexture, Window, WindowControlArea, canvas, div, img, prelude::*, px, size, svg,
};
use smooth_platform::util;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use media::{Controls, Key, Tags};
use player::{Do, Said};

const TITLE: &str = "Player";
const ID: &str = "FilmeleMele";
const KEY: &str = r"Software\FilmeleMele";
/// Where each film was left.
const PLACES: &str = r"Software\FilmeleMele\Locuri";
/// The controls go away this long after the mouse rests on a film.
const REST: Duration = Duration::from_millis(2500);
/// Films at least this long are taken up where they were left.
const LONG: f64 = 600.;
const RATES: [f64; 6] = [1., 1.25, 1.5, 2., 0.5, 0.75];
const LIST: f32 = 300.;

pub(crate) fn stem(path: &Path) -> String {
    path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

enum Msg {
    Player(u64, Said),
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
    seen: bool,
}

struct Films {
    focus: FocusHandle,
    files: Vec<PathBuf>,
    path: Option<PathBuf>,
    id: u64,
    now: Now,
    ask: flume::Sender<Do>,
    answers: flume::Sender<Msg>,
    controls: Option<Controls>,
    tags: Option<(PathBuf, Box<Tags>, Option<Arc<RenderImage>>)>,
    subs: Vec<subs::Line>,
    subs_on: bool,
    volume: f64,
    muted: bool,
    rate: usize,
    list: bool,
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
        cx.on_release(|this, _| this.keep_place()).detach();
        let mut this = Self {
            focus: cx.focus_handle(),
            files: vec![],
            path: None,
            id: 0,
            now: Now::default(),
            ask,
            answers,
            controls,
            tags: None,
            subs: vec![],
            subs_on: util::reg_u32(HKEY_CURRENT_USER, KEY, "Subtitrare") != Some(0),
            volume: f64::from(util::reg_u32(HKEY_CURRENT_USER, KEY, "Volum").unwrap_or(100).min(100)) / 100.,
            muted: false,
            rate: 0,
            list: false,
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
    fn at(&self) -> Option<usize> {
        self.files.iter().position(|f| Some(f) == self.path.as_ref())
    }

    fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        if !path.is_dir() {
            let song = media::is_song(&path);
            self.list = song;
            self.files = vec![path.clone()];
            self.go(path.clone(), window, cx);
        }
        let a = self.answers.clone();
        std::thread::spawn(move || {
            let all = if path.is_dir() {
                let films = media::folder(&path, false);
                if films.is_empty() { media::folder(&path, true) } else { films }
            } else {
                path.parent().map(|d| media::folder(d, media::is_song(&path))).unwrap_or_default()
            };
            let _ = a.send(Msg::Folder(path, all));
        });
    }

    fn go(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_place();
        self.let_go();
        self.id += 1;
        self.now = Now::default();
        self.subs = subs::beside(&path).and_then(|s| std::fs::read(s).ok()).map(|b| subs::parse(&b)).unwrap_or_default();
        let from = util::reg_u32(HKEY_CURRENT_USER, PLACES, &path.to_string_lossy()).map_or(0., f64::from);
        if !media::is_song(&path) {
            self.rate = 0;
        }
        self.send(Do::Open { id: self.id, path: path.clone(), from, volume: self.loud(), rate: RATES[self.rate] });
        if from > 0. {
            self.say(format!("Continuă de la {}", clock(from)), cx);
        }
        window.set_window_title(&format!("{} · {TITLE}", stem(&path)));
        let (a, controls, p) = (self.answers.clone(), self.controls.clone(), path.clone());
        std::thread::spawn(move || {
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

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.at().and_then(|i| i.checked_add_signed(by)).and_then(|i| self.files.get(i)).cloned();
        if let Some(p) = to {
            self.go(p, window, cx);
        }
    }

    fn answer(&mut self, m: Msg, window: &mut Window, cx: &mut Context<Self>) {
        match m {
            Msg::Player(id, s) if id == self.id => return self.played(s, window, cx),
            // About a film that is no longer open: what it was drawn from is closed.
            Msg::Player(_, Said::Opened(engine::Opened { handles, .. }) | Said::Resized { handles, .. }) => handles.into_iter().for_each(engine::close_shared_handle),
            Msg::Player(..) => return,
            Msg::Folder(asked, all) => {
                if asked.is_dir() {
                    let Some(first) = all.first().cloned() else {
                        self.say("În folderul ăsta nu sunt filme sau muzică.", cx);
                        return;
                    };
                    self.list = true;
                    self.files = all;
                    self.go(first, window, cx);
                } else if self.path.as_ref() == Some(&asked) && all.contains(&asked) {
                    self.files = all;
                }
            }
            Msg::Tags(p, mut t) => {
                let cover = t.cover.take().and_then(|c| {
                    let b = image::RgbaImage::from_raw(u32::try_from(c.w).ok()?, u32::try_from(c.h).ok()?, c.bgra)?;
                    Some(Arc::new(RenderImage::new([image::Frame::new(b)])))
                });
                if let Some((_, _, Some(old))) = self.tags.replace((p, t, cover)) {
                    cx.defer(move |cx| cx.drop_image(old, None));
                }
            }
            Msg::Key(k) => match k {
                Key::Play if !self.now.playing => self.toggle(cx),
                Key::Pause if self.now.playing => self.toggle(cx),
                Key::Next => self.step(1, window, cx),
                Key::Previous => self.step(-1, window, cx),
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
                let before = self.line().map(|l| l.from);
                if self.drag != Some(Track::Place) {
                    self.now.at = t;
                }
                // Nothing on the screen says the time: only a new line of subtitles is drawn.
                if !self.shows_bar() && before == self.line().map(|l| l.from) {
                    return;
                }
            }
            Said::Opened(o) => {
                self.now.length = o.duration;
                self.now.ready = true;
                self.now.playing = true;
                if o.width > 0 {
                    self.now.texture = Some(self.ring(o.handles, o.width, o.height));
                } else if !self.song() {
                    self.say("Aici se aude doar sunetul: Windows nu știe imaginea filmului.", cx);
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
                if self.song() {
                    self.step(1, window, cx);
                }
                self.wake(cx);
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

    fn line(&self) -> Option<&subs::Line> {
        subs::at(&self.subs, self.now.at).filter(|_| self.subs_on)
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        if !self.now.ready || self.now.failed {
            return;
        }
        if self.now.playing {
            self.send(Do::Pause);
        } else {
            if self.now.ended {
                self.send(Do::Seek(0.));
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
        self.volume = v.clamp(0., 1.);
        self.muted = false;
        self.send(Do::Volume(self.loud()));
        let _ = util::reg_set_u32(HKEY_CURRENT_USER, KEY, "Volum", (self.volume * 100.).round() as u32);
        self.wake(cx);
    }
    fn mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        self.send(Do::Volume(self.loud()));
        self.wake(cx);
    }
    fn next_rate(&mut self, cx: &mut Context<Self>) {
        self.rate = (self.rate + 1) % RATES.len();
        self.send(Do::Rate(RATES[self.rate]));
        self.wake(cx);
    }
    fn toggle_subs(&mut self, cx: &mut Context<Self>) {
        self.subs_on = !self.subs_on;
        let _ = util::reg_set_u32(HKEY_CURRENT_USER, KEY, "Subtitrare", u32::from(self.subs_on));
        self.wake(cx);
    }

    fn shows_bar(&self) -> bool {
        self.awake || self.song() || !self.now.playing || self.over_bar || self.drag.is_some()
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

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if m.alt || m.platform {
            return;
        }
        if m.control {
            match key {
                "o" => self.choose(window, cx),
                "right" => self.seek(self.now.at + 60., cx),
                "left" => self.seek(self.now.at - 60., cx),
                _ => {}
            }
            return;
        }
        match key {
            "space" | "k" if !e.is_held => self.toggle(cx),
            "right" => self.seek(self.now.at + 5., cx),
            "left" => self.seek(self.now.at - 5., cx),
            "up" => self.set_volume(self.volume + 0.05, cx),
            "down" => self.set_volume(self.volume - 0.05, cx),
            "home" => self.seek(0., cx),
            "pagedown" | "n" => self.step(1, window, cx),
            "pageup" | "p" => self.step(-1, window, cx),
            "m" => self.mute(cx),
            "s" => self.toggle_subs(cx),
            "l" => {
                self.list = !self.list;
                cx.notify();
            }
            "f" | "f11" | "enter" => window.toggle_fullscreen(),
            "escape" if window.is_fullscreen() => window.toggle_fullscreen(),
            _ => {}
        }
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
        let (id, label) = match t {
            Track::Place => ("place", "Locul din film"),
            Track::Volume => ("volume", "Volum"),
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
                    .child(div().absolute().top(px(-4.)).left(gpui::relative(part)).ml(px(-6.)).size(px(12.)).rounded_full().bg(theme::text()).when(!held, |d| d.opacity(0.).group_hover("track", |s| s.opacity(1.)))),
            )
    }

    fn tool(id: &'static str, icon: Icon, label: &'static str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> IconButton {
        IconButton::new(id, icon, label).tooltip(move |_, cx| cx.new(|_| comun::Hint(label.into())).into()).on_click(cx.listener(move |this, _, window, cx| {
            this.focus.focus(window, cx);
            act(this, window, cx);
        }))
    }

    fn bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let at = self.at();
        let several = self.files.len() > 1;
        let (before, after) = (at.is_some_and(|i| i > 0), at.is_some_and(|i| i + 1 < self.files.len()));
        let time = self.now.length.map_or_else(|| clock(self.now.at), |l| format!("{} / {}", clock(self.now.at), clock(l)));
        let part = self.now.length.map_or(0., |l| self.now.at / l.max(0.001));
        let rate = RATES[self.rate];
        let full = window.is_fullscreen();
        div()
            .id("controls")
            .occlude()
            .w_full()
            .max_w(px(1100.))
            .flex()
            .items_center()
            .gap(theme::s_4())
            .px(theme::s_12())
            .py(theme::s_8())
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .shadow(theme::elev_float())
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.over_bar = *over;
                this.wake(cx);
            }))
            .when(several, |d| d.child(Self::tool("prev", Icon::ArrowLeft, "Înapoi (P)", cx, |t, w, cx| t.step(-1, w, cx)).disabled(!before)))
            .child(if self.now.playing { Self::tool("play", Icon::Pause, "Pauză (Spațiu)", cx, |t, _, cx| t.toggle(cx)) } else { Self::tool("play", Icon::PlayBadge, "Pornește (Spațiu)", cx, |t, _, cx| t.toggle(cx)) })
            .when(several, |d| d.child(Self::tool("next", Icon::ArrowRight, "Înainte (N)", cx, |t, w, cx| t.step(1, w, cx)).disabled(!after)))
            .child(div().flex_1().min_w(px(60.)).mx(theme::s_12()).child(self.track(Track::Place, part, cx)))
            .child(theme::type_detail(div()).flex_none().pr(theme::s_8()).child(time))
            .child(Self::tool("mute", if self.muted || self.volume == 0. { Icon::VolumeMuted } else { Icon::Volume }, "Fără sunet (M)", cx, |t, _, cx| t.mute(cx)))
            .child(div().w(px(80.)).flex_none().mx(theme::s_4()).child(self.track(Track::Volume, if self.muted { 0. } else { self.volume }, cx)))
            .child(
                div()
                    .id("rate")
                    .a11y_button("Viteza")
                    .flex_none()
                    .w(px(48.))
                    .py(theme::s_4())
                    .flex()
                    .justify_center()
                    .rounded(theme::r_8())
                    .cursor_pointer()
                    .text_size(theme::fs_12())
                    .text_color(if self.rate == 0 { theme::text_muted() } else { theme::signal() })
                    .hover(|s| s.bg(theme::wash()))
                    .tooltip(|_, cx| cx.new(|_| comun::Hint("Viteza".into())).into())
                    .on_click(cx.listener(|this, _, _, cx| this.next_rate(cx)))
                    .child(format!("{rate}×").replace('.', ",")),
            )
            .when(!self.subs.is_empty(), |d| d.child(Self::tool("subs", if self.subs_on { Icon::Font } else { Icon::EyeOff }, "Subtitrare (S)", cx, |t, _, cx| t.toggle_subs(cx))))
            .when(several, |d| {
                d.child(Self::tool("list", Icon::ViewList, "Lista (L)", cx, |t, _, cx| {
                    t.list = !t.list;
                    cx.notify();
                }))
            })
            .when(!self.song(), |d| d.child(Self::tool("full", if full { Icon::FullscreenExit } else { Icon::Fullscreen }, "Tot ecranul (F)", cx, |_, w, _| w.toggle_fullscreen())))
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
            .child(Self::tool("open", Icon::Folder, "Deschide (Ctrl+O)", cx, Self::choose))
            .child(div().flex_none().w_px().h(theme::s_16()).mx(theme::s_8()).bg(theme::line()))
            .child(comun::caption_buttons(window))
    }

    fn side(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows = self.files.iter().enumerate().map(|(i, f)| {
            let on = self.path.as_ref() == Some(f);
            let p = f.clone();
            div()
                .id(("file", i))
                .a11y_toggle(stem(f), on)
                .px(theme::s_12())
                .py(theme::s_8())
                .rounded(theme::r_8())
                .cursor_pointer()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .when(on, |d| d.bg(theme::wash_strong()).text_color(theme::signal()))
                .when(!on, |d| d.hover(|s| s.bg(theme::wash())))
                .child(stem(f))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.go(p.clone(), window, cx);
                }))
        });
        div().id("files").w(px(LIST)).flex_none().h_full().p(theme::s_8()).flex().flex_col().gap(theme::s_2()).overflow_y_scroll().border_l_1().border_color(theme::line()).children(rows)
    }

    fn cover(&self) -> impl IntoElement + use<> {
        let p = self.path.clone().unwrap_or_default();
        let tags = self.tags.as_ref().filter(|t| t.0 == p);
        let title = tags.map(|t| t.1.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| stem(&p));
        let who = tags.map(|t| [t.1.artist.clone(), t.1.album.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")).unwrap_or_default();
        let cover = tags.and_then(|t| t.2.clone());
        let side = px(280.);
        let square = div().size(side).flex_none().rounded(theme::r_12()).overflow_hidden().shadow(theme::elev_2()).bg(theme::wash()).flex().items_center().justify_center();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::s_8())
            .px(theme::s_32())
            .pb(px(84.))
            .child(match cover {
                Some(c) => square.child(img(c).size(side).object_fit(gpui::ObjectFit::Cover).rounded(theme::r_12())),
                None => square.child(svg().path(Icon::KfMusic.path()).size(px(96.)).text_color(theme::text_subtle())),
            })
            .child(div().mt(theme::s_12()).max_w_full().text_size(px(22.)).font_weight(theme::FW_STRONG).text_center().child(title))
            .when(!who.is_empty(), |d| d.child(div().max_w_full().text_center().text_color(theme::text_muted()).child(who)))
    }

    fn stage(&self, room: gpui::Size<Pixels>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let middle = || div().size_full().flex().flex_col().items_center().justify_center().gap(theme::s_16());
        if self.path.is_none() {
            return middle()
                .child(svg().path(Icon::KfVideos.path()).size(px(64.)).text_color(theme::text_subtle()))
                .child(div().text_color(theme::text_muted()).child("Trage aici un film sau o melodie."))
                .child(Button::new("choose", "Alege un fișier").variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))))
                .into_any_element();
        }
        if self.now.failed {
            return middle()
                .child(div().text_color(theme::text_muted()).child("Windows nu știe să redea fișierul ăsta, sau fișierul e stricat."))
                .into_any_element();
        }
        if self.song() {
            return self.cover().into_any_element();
        }
        let mut stage = div().relative().size_full().flex().items_center().justify_center();
        if let Some(t) = self.now.texture.as_ref().filter(|_| self.now.seen) {
            let scale = window.scale_factor();
            #[expect(clippy::cast_precision_loss, reason = "sizes of a screen")]
            let (w, h) = (t.width as f32, t.height as f32);
            let k = (f32::from(room.width) / w).min(f32::from(room.height) / h);
            let snap = |v: f32| px((v * scale).round() / scale);
            stage = stage.child(div().relative().flex_none().w(snap(w * k)).h(snap(h * k)).child(gpui::surface(t.clone()).absolute().top_0().left_0().size_full()));
        }
        if let Some(l) = self.line() {
            let letters = (f32::from(room.height) * 0.045).clamp(16., 56.);
            let up = if self.shows_bar() { 96. } else { f32::from(room.height) * 0.05 };
            stage = stage.child(
                div().absolute().bottom(px(up)).left_0().right_0().flex().flex_col().items_center().children(
                    l.text.lines().map(|t| div().px(px(letters * 0.4)).bg(gpui::rgba(0x0000_00a0)).text_color(gpui::white()).text_size(px(letters)).line_height(px(letters * 1.4)).text_center().child(t.to_owned())),
                ),
            );
        }
        stage.into_any_element()
    }
}

impl Render for Films {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let full = window.is_fullscreen() && !self.song();
        let list = self.list && !full && self.files.len() > 1;
        let whole = window.viewport_size();
        let gap = if full { px(0.) } else { theme::paper_gap() };
        let top = if full { px(0.) } else { theme::h_bar() };
        let room = size(whole.width - gap * 2. - if list { px(LIST) } else { px(0.) }, whole.height - gap - top);
        let film = self.path.is_some() && !self.song() && !self.now.failed;
        let stage = self.stage(room, window, cx);
        let bar = (self.path.is_some() && !self.now.failed && self.shows_bar()).then(|| self.bar(window, cx).into_any_element());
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
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if e.position != this.mouse {
                    this.mouse = e.position;
                    if !this.awake || this.woke.elapsed() > Duration::from_millis(300) {
                        this.wake(cx);
                    }
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if let Some(p) = paths.paths().iter().find(|p| p.is_dir() || media::is_media(p)) {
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
                    .bg(if film { gpui::rgb(0) } else { theme::paper() })
                    .child(
                        div()
                            .id("stage")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                                if !film {
                                    return;
                                }
                                this.toggle(cx);
                                if e.click_count() == 2 {
                                    window.toggle_fullscreen();
                                }
                            }))
                            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                                let by = f32::from(e.delta.pixel_delta(px(20.)).y).signum();
                                this.set_volume(this.volume + f64::from(by) * 0.05, cx);
                            }))
                            .child(stage)
                            .children(bar.map(|b| div().absolute().bottom(px(16.)).left_0().right_0().px(theme::s_16()).flex().justify_center().child(motion::appear(div().w_full().flex().justify_center().child(b), "bar", 0., 0.)))),
                    )
                    .children(side),
            )
            .children(self.note.clone().map(|n| {
                div().absolute().top(px(64.)).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("say", self.note_at),
                    0.,
                    motion::SLIDE,
                ))
            }))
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
    const ALL: &[&str] = &["mp4", "mkv", "mov", "avi", "webm", "m4v", "wmv", "mpg", "mpeg", "ts", "m2ts", "3gp", "mp3", "wav", "flac", "m4a", "aac", "ogg", "opus", "wma"];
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
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(1180.), px(760.)), size(px(620.), px(420.)), cx), |window, cx| {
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
    }
}
