//! Settings: the settings people use, a small task manager and a calculator, in Romanian,
//! with Arke's design (`arke-ui`) and Smooth's way of talking to Windows (`smooth-platform`).
//!
//! Slow work is on threads that answer with a [`Msg`]; the window sleeps between answers.
#![windows_subsystem = "windows"]

mod about;
mod admin;
mod bond;
mod bt;
mod calc;
mod clean;
mod clock;
mod kinds;
mod layouts;
mod mic;
mod more;
mod names;
mod night;
mod pages;
mod place;
mod updates;
mod weigh;
mod wifi;
mod win;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::time::Duration;

use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, Dialog, DialogButtons};
use arke_ui::scrollbar::{self, ScrollbarDrag};
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::{keynav, motion};
use comun::{f, t};
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable as _, RenderImage, ScrollHandle, SharedString, Subscription, Window, WindowControlArea, div, prelude::*, px, size, svg,
};
use smooth_platform::{apps, audio, image::Pixels, net, power, stats, util};

const TITLE: &str = "Settings";
const ID: &str = "SetarileMele";

/// The pages, in the order of the list on the left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Page {
    Now,
    Sound,
    Screens,
    Net,
    Look,
    Hands,
    Time,
    Notes,
    Senses,
    Printers,
    Startup,
    Apps,
    Space,
    Power,
    Updates,
    About,
    Calc,
    More,
}

impl Page {
    const ALL: [Self; 18] = [Self::Now, Self::Sound, Self::Screens, Self::Net, Self::Look, Self::Hands, Self::Time, Self::Notes, Self::Senses, Self::Printers, Self::Startup, Self::Apps, Self::Space, Self::Power, Self::Updates, Self::About, Self::Calc, Self::More];

    pub fn name(self) -> &'static str {
        match self {
            Self::Now => t("Ce lucrează acum"),
            Self::Sound => t("Sunet"),
            Self::Screens => t("Ecrane"),
            Self::Net => t("Internet și Bluetooth"),
            Self::Look => t("Aspect"),
            Self::Hands => t("Mouse și tastatură"),
            Self::Time => t("Data și ora"),
            Self::Notes => t("Notificări"),
            Self::Senses => t("Cine te aude și te vede"),
            Self::Printers => t("Imprimante"),
            Self::Startup => t("La pornire"),
            Self::Apps => t("Programe"),
            Self::Space => t("Spațiu pe disc"),
            Self::Power => t("Energie"),
            Self::Updates => t("Actualizări"),
            Self::About => t("Despre calculator"),
            Self::Calc => "Calculator",
            Self::More => t("Mai multe"),
        }
    }

    const fn icon(self) -> Icon {
        match self {
            Self::Now => Icon::Bolt,
            Self::Sound => Icon::Volume,
            Self::Screens => Icon::Monitor,
            Self::Net => Icon::Globe,
            Self::Look => Icon::Theme,
            Self::Hands => Icon::Grip,
            Self::Time => Icon::Clock,
            Self::Notes => Icon::Feedback,
            Self::Senses => Icon::Camera,
            Self::Printers => Icon::PageLine,
            Self::Startup => Icon::WindowStart,
            Self::Apps => Icon::ViewGrid,
            Self::Space => Icon::Drive,
            Self::Power => Icon::Power,
            Self::Updates => Icon::Update,
            Self::About => Icon::Info,
            Self::Calc => Icon::Calculator,
            Self::More => Icon::More,
        }
    }

    /// Words people may look for that are not in the name.
    const fn words(self) -> &'static str {
        match self {
            Self::Now => "task manager procesor memorie cpu ram lent blocat inchide program running processes processor memory slow frozen end task",
            Self::Sound => "volum boxe casti mut audio microfon main volume speakers headphones mute microphone output",
            Self::Screens => "monitor rezolutie luminozitate hertz rata scalare marimea textului principal asezare rotire hdr lumina de noapte albastru night light screens monitors resolution brightness refresh rate scale text size arrangement orientation hdr colors",
            Self::Net => "wifi wi-fi retea casti bluetooth mod avion ip dns router imperechere network wireless headphones pairing airplane mode",
            Self::Look => "intunecat luminos tema dark mode transparenta sticla animatii fundal wallpaper ecran blocare pornire lock screen sign in limba programelor engleza dark light theme taskbar transparency effects glass animations background colors language english romanian",
            Self::Hands => "cursor viteza butoane rotita stangaci taste limba de scris romana diacritice layout pointer speed acceleration scroll wheel lines left-handed key repeat delay typing languages",
            Self::Time => "ceas fus orar 24 de ore calendar saptamana clock time zone internet 24 hour first day week format",
            Self::Notes => "alerte anunturi sunete alerts",
            Self::Senses => "camera microfon locatie permisiuni confidentialitate privacy microphone location permissions hears sees",
            Self::Printers => "printer tiparit scanner pdf print queue",
            Self::Startup => "startup autostart porneste singur start sign-in boot",
            Self::Apps => "dezinstalare sterge aplicatii instalate uninstall remove delete programs installed",
            Self::Space => "disc c: d: plin liber stocare foldere mari disk drive full free space large folders temporary files recycle bin",
            Self::Power => "alimentare consum performanta baterie plan somn adoarme energy performance battery sleep screen off",
            Self::Updates => "update windows repornire pauza antivirus firewall siguranta restart pause security",
            Self::About => "procesor memorie placa video versiune nume calculator pc processor memory graphics card version name",
            Self::Calc => "calcul adunare procent tva calculation sum percent",
            Self::More => "cu ce se deschid fisierele program principal default apps open with files",
        }
    }

    fn from_arg(arg: &str) -> Option<Self> {
        Some(match arg {
            "--acum" => Self::Now,
            "--sunet" => Self::Sound,
            "--ecrane" => Self::Screens,
            "--internet" => Self::Net,
            "--aspect" => Self::Look,
            "--mouse" => Self::Hands,
            "--ora" => Self::Time,
            "--notificari" => Self::Notes,
            "--permisiuni" => Self::Senses,
            "--imprimante" => Self::Printers,
            "--pornire" => Self::Startup,
            "--programe" => Self::Apps,
            "--spatiu" => Self::Space,
            "--energie" => Self::Power,
            "--actualizari" => Self::Updates,
            "--despre" => Self::About,
            "--calculator" => Self::Calc,
            "--altele" => Self::More,
            _ => return None,
        })
    }
}

/// A program at work, as the first page shows it.
#[derive(Clone, Debug)]
pub struct Working {
    pub exe: String,
    pub name: String,
    pub about: String,
    pub cpu: f32,
    pub memory: u64,
    pub kept: bool,
}

/// What the threads answer with.
enum Msg {
    Stats(stats::Stats, Vec<Working>),
    Sound(audio::Sound),
    Net(net::Net),
    Light(Vec<power::Screen>),
    Startups(Vec<win::Startup>),
    Apps(Vec<apps::App>),
    Icon(String, Option<Pixels>),
    Notes(Vec<more::Sender>),
    Senses(Vec<(bool, Vec<more::Allowed>)>),
    Printers(Vec<more::Printer>),
    Wallpaper(bool),
    Removed(Result<bool, String>),
    Ended(String, usize),
    Room(clean::Room),
    Swept(u64),
    Emptied(bool),
    /// Anything else: what to do with what came out.
    Do(Box<dyn FnOnce(&mut Settings, &mut Context<Settings>) + Send>),
}

/// What an answer does; it gets what was typed, if something was asked for.
type Act = Rc<dyn Fn(&mut Settings, String, &mut Context<Settings>)>;

/// A question with its own words and its own consequences.
#[derive(Clone)]
pub struct Question {
    title: String,
    text: String,
    cancel: &'static str,
    ok: &'static str,
    danger: bool,
    /// Something is typed: what makes it worth sending.
    typed: Option<fn(&str) -> bool>,
    /// Seconds until it is a no by itself.
    left: Option<u32>,
    yes: Act,
    no: Option<Act>,
}

impl Question {
    fn new(title: impl Into<String>, text: impl Into<String>, ok: &'static str, yes: impl Fn(&mut Settings, String, &mut Context<Settings>) + 'static) -> Self {
        Self { title: title.into(), text: text.into(), cancel: t("Renunță"), ok, danger: false, typed: None, left: None, yes: Rc::new(yes), no: None }
    }
    /// One that cannot be taken back.
    fn danger(mut self) -> Self {
        (self.danger, self.cancel) = (true, t("Lasă"));
        self
    }
    fn or(mut self, no: impl Fn(&mut Settings, String, &mut Context<Settings>) + 'static) -> Self {
        self.no = Some(Rc::new(no));
        self
    }
}

/// A question over the window.
#[derive(Clone)]
pub enum Ask {
    End { exe: String, name: String },
    Remove(apps::App),
    Bin,
    Do(Question),
}

pub struct Settings {
    page: Page,
    focus: FocusHandle,
    scroll: ScrollHandle,
    scroll_drag: ScrollbarDrag,
    drags: RefCell<HashMap<String, Rc<Cell<bool>>>>,
    search: Entity<TextInput>,
    app_search: Entity<TextInput>,
    calc: Entity<TextInput>,
    _subs: Vec<Subscription>,
    answers: flume::Sender<Msg>,
    /// What the statistics thread is asked for: 0 nothing, 1 by processor, 2 by memory, 3 disks only.
    watch: Arc<AtomicU8>,
    by_memory: bool,
    stats: stats::Stats,
    working: Vec<Working>,
    sound: audio::Sound,
    sound_tx: Sender<audio::Cmd>,
    net: net::Net,
    net_tx: Sender<net::Cmd>,
    light: Vec<power::Screen>,
    light_tx: Sender<power::Cmd>,
    displays: Vec<win::Display>,
    look: win::Look,
    plans: Vec<power::Plan>,
    mode: Option<power::Mode>,
    startups: Option<Vec<win::Startup>>,
    apps: Option<Vec<apps::App>>,
    hands: more::Hands,
    toasts: bool,
    /// The lock screen shows the desktop's picture.
    lock: bool,
    senders: Option<Vec<more::Sender>>,
    senses: Option<Vec<(bool, Vec<more::Allowed>)>>,
    printers: Option<Vec<more::Printer>>,
    room: Option<clean::Room>,
    sweeping: bool,
    /// On the cable, and on the battery where there is one.
    rest: [Option<more::Rest>; 2],
    icons: RefCell<HashMap<String, Option<Arc<RenderImage>>>>,
    icon_tx: Sender<String>,
    past: Vec<(String, f64)>,
    /// What the pages of `pages/` remember.
    near: pages::net::Near,
    place: pages::screens::Place,
    ears: pages::sound::Ears,
    time: pages::time::Time,
    updates: pages::updates::News,
    rest_of: pages::rest::Rest,
    /// The search over a long list, when one is open.
    pick: Entity<TextInput>,
    /// What a question asks to be typed.
    typed: Entity<TextInput>,
    typed_wants_focus: bool,
    /// Changes with the page, so what repeats on one ends with it.
    turn: Arc<AtomicU32>,
    ask: Option<Ask>,
    note: Option<SharedString>,
    note_at: usize,
}

fn picture(p: Pixels) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(p.w, p.h, p.bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

impl Settings {
    fn new(page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (answers, answered) = flume::unbounded::<Msg>();


        let a = answers.clone();
        let sound_tx = audio::start(Arc::new(move |s| {
            let _ = a.send(Msg::Sound(s));
        }));
        let a = answers.clone();
        let net_tx = net::start(Arc::new(move |n| {
            let _ = a.send(Msg::Net(n));
        }));
        let a = answers.clone();
        let light_tx = power::brightness(Arc::new(move |s| {
            let _ = a.send(Msg::Light(s));
        }));

        let watch = Arc::new(AtomicU8::new(0));
        let (w, a) = (Arc::clone(&watch), answers.clone());
        util::thread("stats", move || {
            let mut sampler = stats::Sampler::default();
            let mut called = win::Names::default();
            let mut last = 0;
            loop {
                let want = w.load(Relaxed);
                if want == 0 {
                    last = 0;
                    std::thread::sleep(Duration::from_millis(150));
                    continue;
                }
                let first = last == 0;
                let stats = sampler.sample();
                let top = if want == 3 { vec![] } else { sampler.top(30, want == 2) };
                last = want;
                if first && want != 3 {
                    // Loads are the difference between two readings: read once more, soon.
                    std::thread::sleep(Duration::from_millis(400));
                    continue;
                }
                let top = top
                    .into_iter()
                    .map(|p| {
                        let own = called.of(&p.exe);
                        let (name, about) = names::plain(&p.exe).map_or_else(|| (own, String::new()), |(n, d)| (n.to_owned(), d.to_owned()));
                        Working { kept: names::kept(&p.exe), name, about, cpu: p.cpu, memory: p.memory, exe: p.exe }
                    })
                    .collect();
                if a.send(Msg::Stats(stats, top)).is_err() {
                    return;
                }
                // In short steps, so another page or order is not waited for.
                for _ in 0..15 {
                    std::thread::sleep(Duration::from_millis(100));
                    if w.load(Relaxed) != want {
                        break;
                    }
                }
            }
        });

        let (icon_tx, icons_wanted) = std::sync::mpsc::channel::<String>();
        let a = answers.clone();
        util::thread("icons", move || {
            for id in icons_wanted {
                let icon = apps::icon(&id, 32);
                if a.send(Msg::Icon(id, icon)).is_err() {
                    return;
                }
            }
        });

        cx.spawn_in(window, async move |this, cx| {
            while let Ok(first) = answered.recv_async().await {
                let batch: Vec<Msg> = std::iter::once(first).chain(answered.try_iter()).collect();
                let done = this.update(cx, |this, cx| {
                    for m in batch {
                        this.answer(m, cx);
                    }
                    cx.notify();
                });
                if done.is_err() {
                    return;
                }
            }
        })
        .detach();

        let search = cx.new(|cx| TextInput::new(t("Caută o setare"), cx).key_stop());
        let app_search = cx.new(|cx| TextInput::new(t("Caută un program"), cx).key_stop());
        let calc = cx.new(|cx| TextInput::new(t("Scrie un calcul, de exemplu 200 + 19%"), cx).key_stop());
        let pick = cx.new(|cx| TextInput::new(t("Caută în listă"), cx).key_stop());
        let typed = cx.new(|cx| TextInput::new("", cx).key_stop());
        // A screen that is being tried goes back before the window does.
        let me = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = me.update(cx, |this, cx| this.no(cx));
            true
        });
        let subs = vec![
            cx.subscribe(&pick, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&typed, |this, _, e: &InputEvent, cx| match e {
                InputEvent::Confirm => this.yes(cx),
                InputEvent::Cancel => this.no(cx),
                InputEvent::Changed => cx.notify(),
            }),
            cx.subscribe_in(&search, window, |this, input, e: &InputEvent, window, cx| match e {
                InputEvent::Cancel => {
                    input.update(cx, |i, cx| i.set_text("", cx));
                    this.focus.focus(window, cx);
                    cx.notify();
                }
                InputEvent::Confirm => {
                    let first = pages::hits(input.read(cx).text()).into_iter().next();
                    if let Some(hit) = first {
                        this.go(&hit, window, cx);
                    }
                }
                InputEvent::Changed => cx.notify(),
            }),
            cx.subscribe(&app_search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&calc, |this, input, e: &InputEvent, cx| {
                match e {
                    InputEvent::Confirm => this.equals(cx),
                    InputEvent::Cancel => input.update(cx, |i, cx| i.set_text("", cx)),
                    InputEvent::Changed => {}
                }
                cx.notify();
            }),
            cx.observe_window_appearance(window, |this, window, cx| {
                comun::apply_look(window);
                this.look = win::look();
                cx.notify();
            }),
        ];

        let mut this = Self {
            page,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            scroll_drag: ScrollbarDrag::default(),
            drags: RefCell::default(),
            search,
            app_search,
            calc,
            _subs: subs,
            answers,
            watch,
            by_memory: true,
            stats: stats::Stats::default(),
            working: vec![],
            sound: audio::Sound::default(),
            sound_tx,
            net: net::Net::default(),
            net_tx,
            light: vec![],
            light_tx,
            displays: vec![],
            look: win::look(),
            plans: vec![],
            mode: None,
            startups: None,
            apps: None,
            hands: more::hands(),
            toasts: true,
            lock: more::lock_is_ours(),
            senders: None,
            senses: None,
            printers: None,
            room: None,
            sweeping: false,
            rest: [None; 2],
            icons: RefCell::default(),
            icon_tx,
            past: vec![],
            near: Default::default(),
            place: Default::default(),
            ears: Default::default(),
            time: Default::default(),
            updates: Default::default(),
            rest_of: Default::default(),
            pick,
            typed,
            typed_wants_focus: false,
            turn: Arc::default(),
            ask: None,
            note: None,
            note_at: 0,
        };
        this.show(page, window, cx);
        this
    }

    fn answer(&mut self, m: Msg, cx: &mut Context<Self>) {
        match m {
            Msg::Stats(s, top) => {
                self.stats = s;
                self.working = top;
            }
            Msg::Sound(s) => {
                // While a slider is held, what it shows is the user's, not an answer from before.
                let held = self.drags.borrow().values().any(|d| d.get());
                if !held {
                    self.sound = s;
                }
            }
            Msg::Net(n) => {
                self.net = n;
                if self.page == Page::Net {
                    self.read_net();
                }
            }
            Msg::Do(f) => f(self, cx),
            Msg::Light(s) => {
                let held = self.drags.borrow().values().any(|d| d.get());
                if !held {
                    self.light = s;
                }
            }
            Msg::Startups(s) => self.startups = Some(s),
            Msg::Apps(a) => self.apps = Some(a),
            Msg::Notes(s) => self.senders = Some(s),
            Msg::Senses(s) => self.senses = Some(s),
            Msg::Printers(p) => self.printers = Some(p),
            Msg::Room(r) => self.room = Some(r),
            Msg::Swept(n) => {
                self.sweeping = false;
                self.say(if n == 0 { t("Era deja curat.").to_owned() } else { f("Am făcut loc: {}.", &[&pages::amount(n)]) }, cx);
                self.worker("room", || Msg::Room(clean::measure()));
            }
            Msg::Emptied(ok) => {
                self.say(if ok { t("Coșul e gol.") } else { t("Windows nu a golit Coșul.") }, cx);
                self.worker("room", || Msg::Room(clean::measure()));
            }
            Msg::Wallpaper(true) => self.say(t("Gata, l-am pus."), cx),
            Msg::Wallpaper(false) => self.say(t("Windows nu a primit imaginea asta."), cx),
            Msg::Icon(id, p) => {
                self.icons.borrow_mut().insert(id, p.and_then(picture));
            }
            Msg::Removed(Ok(true)) => {
                self.say(t("S-a pornit dezinstalarea. Lista se actualizează când e gata."), cx);
                self.read_apps();
            }
            Msg::Removed(Ok(false)) => self.say(t("N-am schimbat nimic."), cx),
            Msg::Removed(Err(e)) => self.say(f("Nu s-a putut dezinstala: {}", &[&e]), cx),
            Msg::Ended(name, 0) => self.say(f("{} nu m-a lăsat să-l închid.", &[&name]), cx),
            Msg::Ended(name, _) => self.say(f("Am închis {}.", &[&name]), cx),
        }
    }

    /// A line at the bottom that goes away by itself.
    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        self.note_at += 1;
        let at = self.note_at;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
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

    fn worker(&self, name: &str, f: impl FnOnce() -> Msg + Send + 'static) {
        let a = self.answers.clone();
        util::thread(name, move || {
            let _ = a.send(f());
        });
    }

    /// Works on a thread of its own, then does something here with what came out.
    fn later<T: Send + 'static>(&self, name: &str, work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&mut Self, T, &mut Context<Self>) + Send + 'static) {
        self.worker(name, move || {
            let out = work();
            Msg::Do(Box::new(move |this, cx| then(this, out, cx)))
        });
    }

    /// Puts a question over the window; one that still waited there gets a no.
    fn put(&mut self, q: Question, cx: &mut Context<Self>) {
        self.no(cx);
        self.typed.update(cx, |i, cx| i.set_text("", cx));
        self.typed_wants_focus = q.typed.is_some();
        let counts = q.left.is_some();
        self.ask = Some(Ask::Do(q));
        if counts {
            self.count_down(cx);
        }
        cx.notify();
    }

    fn count_down(&self, cx: &mut Context<Self>) {
        let Some(Ask::Do(Question { yes, .. })) = &self.ask else { return };
        let mine = Rc::clone(yes);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let on = this.update(cx, |this, cx| {
                    let Some(Ask::Do(Question { left: Some(left), yes, .. })) = &mut this.ask else { return false };
                    // Another question took its place, and counts for itself.
                    if !Rc::ptr_eq(yes, &mine) {
                        return false;
                    }
                    *left = left.saturating_sub(1);
                    let over = *left == 0;
                    if over {
                        this.no(cx);
                    }
                    cx.notify();
                    !over
                });
                if !on.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Something about a screen was changed: `keep` it when somebody says it is fine, otherwise
    /// go `back` by itself.
    fn tried(&mut self, title: String, keep: impl Fn() + 'static, back: impl Fn() + 'static, cx: &mut Context<Self>) {
        self.read_screens();
        let mut q = Question::new(title, "", t("Păstrează"), move |this, _, _| {
            keep();
            this.read_screens();
        })
        .or(move |this, _, _| {
            back();
            this.read_screens();
        });
        (q.cancel, q.left) = (t("Pune la loc"), Some(12));
        self.put(q, cx);
    }

    fn read_apps(&self) {
        self.worker("apps", || {
            let mut all = apps::installed();
            all.extend(apps::steam());
            all.retain(|a| a.remove != smooth_core::removal::Remove::No);
            all.sort_by_key(|a| a.name.to_lowercase());
            all.dedup_by(|a, b| a.remove == b.remove && a.remove != smooth_core::removal::Remove::List);
            Msg::Apps(all)
        });
    }

    fn icon(&self, id: &str) -> Option<Arc<RenderImage>> {
        if let Some(i) = self.icons.borrow().get(id) {
            return i.clone();
        }
        self.icons.borrow_mut().insert(id.to_owned(), None);
        let _ = self.icon_tx.send(id.to_owned());
        None
    }

    /// Shows a page and starts reading only what it needs.
    fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.turn.fetch_add(1, Relaxed);
        self.rest_of.picking = false;
        self.scroll.set_offset(gpui::Point::default());
        self.watch_for(page);
        let _ = self.sound_tx.send(audio::Cmd::Watch(page == Page::Sound));
        match page {
            Page::Now => {}
            Page::More => self.later("kinds", kinds::read, |this, k, _| this.rest_of.kinds = Some(k)),
            Page::Time => self.read_time(),
            Page::Updates => self.read_updates(cx),
            Page::About => self.later("about", || (about::read(), about::guards()), |this, (c, g), _| this.rest_of.about = Some((c, g))),
            Page::Space => {
                self.stop_weighing();
                self.worker("room", || Msg::Room(clean::measure()));
            }
            Page::Sound => {
                let _ = self.sound_tx.send(audio::Cmd::Refresh);
                self.read_mics(cx);
            }
            Page::Screens => {
                self.read_screens();
                self.place.night = night::read();
                let _ = self.light_tx.send(power::Cmd::Refresh);
            }
            Page::Net => {
                let _ = self.net_tx.send(net::Cmd::Refresh);
                let _ = self.net_tx.send(net::Cmd::Scan);
                self.watch_net(cx);
            }
            Page::Look => self.look = win::look(),
            Page::Hands => {
                self.hands = more::hands();
                self.rest_of.layouts = layouts::mine();
            }
            Page::Notes => {
                self.toasts = more::toasts();
                self.worker("notes", || Msg::Notes(more::senders()));
            }
            Page::Senses => self.worker("senses", || {
                let installed = apps::installed();
                Msg::Senses(more::SENSES.map(|s| (more::sense(s), more::allowed(s, &installed))).into())
            }),
            Page::Printers => self.worker("printers", || Msg::Printers(more::printers())),
            Page::Startup => {
                let a = self.answers.clone();
                util::thread("startups", move || {
                    let mut all = win::startups();
                    let _ = a.send(Msg::Startups(all.clone()));
                    // Finding the icons of Store apps takes a moment: the list does not wait for it.
                    win::better_icons(&mut all, &apps::installed());
                    let _ = a.send(Msg::Startups(all));
                });
            }
            Page::Apps => self.read_apps(),
            Page::Power => {
                self.plans = power::plans();
                self.mode = power::mode();
                self.rest = [more::rest(false), power::battery().and_then(|_| more::rest(true))];
            }
            Page::Calc => {}
        }
        if page == Page::Calc {
            self.calc.focus_handle(cx).focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn watch_for(&self, page: Page) {
        let want = match page {
            Page::Now if self.by_memory => 2,
            Page::Now => 1,
            Page::Space => 3,
            _ => 0,
        };
        self.watch.store(want, Relaxed);
    }

    fn go(&mut self, hit: &pages::Hit, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |i, cx| i.set_text("", cx));
        match hit {
            pages::Hit::Page(p) => self.show(*p, window, cx),
            pages::Hit::Windows(link) => {
                util::open(link.target);
                self.focus.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn equals(&mut self, cx: &mut Context<Self>) {
        let text = self.calc.read(cx).text().trim().to_owned();
        if let Some(v) = calc::solve(&text) {
            self.past.insert(0, (text, v));
            self.past.truncate(30);
            self.calc.update(cx, |i, cx| i.set_text(calc::plain(v), cx));
        }
    }

    /// Tries a size or a refresh rate, and goes back by itself when nobody says it is fine.
    fn try_rate(&mut self, device: String, was: win::Mode, now: win::Mode, cx: &mut Context<Self>) {
        if !win::set_mode(&device, now, false) {
            self.say(t("Ecranul nu primește asta."), cx);
            return;
        }
        let title = if was.2 == now.2 { f("Se vede bine la {} × {}?", &[&now.0, &now.1]) } else { f("Se vede bine la {} Hz?", &[&now.2]) };
        let other = device.clone();
        self.tried(
            title,
            move || {
                win::set_mode(&device, now, true);
            },
            move || {
                win::set_mode(&other, was, false);
            },
            cx,
        );
    }

    /// What was typed, taken out of the box: a password does not stay behind in it.
    fn take_typed(&mut self, cx: &mut Context<Self>) -> String {
        let text = self.typed.read(cx).text().to_owned();
        self.typed.update(cx, |i, cx| i.set_text("", cx));
        text
    }

    fn yes(&mut self, cx: &mut Context<Self>) {
        if let Some(Ask::Do(Question { typed: Some(fits), .. })) = &self.ask
            && !fits(self.typed.read(cx).text())
        {
            return;
        }
        match self.ask.take() {
            Some(Ask::End { exe, name }) => self.worker("end", move || Msg::Ended(name, win::end(&exe))),
            Some(Ask::Remove(app)) => self.worker("remove", move || Msg::Removed(apps::uninstall(&app.remove))),
            Some(Ask::Do(q)) => {
                let text = self.take_typed(cx);
                (q.yes)(self, text, cx);
            }
            Some(Ask::Bin) => self.worker("bin", || Msg::Emptied(clean::empty_bin())),
            None => {}
        }
        cx.notify();
    }

    fn no(&mut self, cx: &mut Context<Self>) {
        if let Some(Ask::Do(q)) = self.ask.take() {
            let text = self.take_typed(cx);
            if let Some(no) = q.no {
                no(self, text, cx);
            }
        }
        cx.notify();
    }

    fn question(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (title, text, cancel, ok, danger) = match self.ask.as_ref()? {
            Ask::End { name, .. } => (f("Închizi {}?", &[name]), t("Se închide pe loc. Ce n-ai salvat în el se pierde.").to_owned(), t("Lasă-l"), t("Închide"), true),
            Ask::Remove(app) => (f("Dezinstalezi {}?", &[&app.name]), t("Programul se șterge de pe calculator. Ca să-l ai din nou, îl instalezi iar.").to_owned(), t("Lasă-l"), t("Dezinstalează"), true),
            Ask::Bin => (t("Golești Coșul de reciclare?").to_owned(), t("Ce e în el se șterge de tot și nu mai poate fi adus înapoi.").to_owned(), t("Lasă-l"), t("Golește"), true),
            Ask::Do(q) => (q.title.clone(), q.left.map_or_else(|| q.text.clone(), |left| f("Dacă nu răspunzi, revine singur în {} secunde.", &[&left])), q.cancel, q.ok, q.danger),
        };
        let cancel = Button::new("ask-no", cancel).key_stop().on_click(cx.listener(|this, _, _, cx| this.no(cx)));
        let fits = if let Some(Ask::Do(Question { typed, .. })) = &self.ask { *typed } else { None };
        let ok = Button::new("ask-yes", ok).key_stop().disabled(fits.is_some_and(|f| !f(self.typed.read(cx).text()))).on_click(cx.listener(|this, _, _, cx| this.yes(cx)));
        let e = cx.entity();
        Some(
            Dialog::new("ask", title)
                .alert(true)
                .message(text)
                .children(fits.map(|_| components::field(&self.typed, window, cx)))
                .on_dismiss(move |_, _, cx| e.update(cx, Self::no))
                .buttons(DialogButtons::new(cancel, ok).danger(danger).default_cancel(danger))
                .into_any_element(),
        )
    }

    fn nav(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let searching = !self.search.read(cx).text().trim().is_empty();
        div()
            .id("nav")
            .flex_none()
            .w(theme::scaled_px(232.))
            .h_full()
            .p(theme::s_8())
            .flex()
            .flex_col()
            .gap(theme::s_2())
            .border_r_1()
            .border_color(theme::line())
            .overflow_y_scroll()
            .children(Page::ALL.into_iter().map(|p| {
                let on = p == self.page && !searching;
                div()
                    .id(p.name())
                    .a11y_toggle(p.name(), on)
                    .h(theme::h_row_side())
                    .flex_none()
                    .px(theme::s_12())
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .rounded(theme::r_8())
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme::selection()).text_color(theme::text()))
                    .when(!on, |d| d.text_color(theme::text_muted()).hover(|s| s.bg(theme::wash()).text_color(theme::text())))
                    .child(svg().path(p.icon().path()).flex_none().size(theme::icon()).text_color(if on { theme::text() } else { theme::text_subtle() }))
                    .child(p.name())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.search.update(cx, |i, cx| i.set_text("", cx));
                        this.show(p, window, cx);
                    }))
            }))
    }

    fn top_bar(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let drag = |id: &'static str| div().id(id).h_full().flex_1().min_w(theme::s_16()).caption_area(WindowControlArea::Drag);
        let focused = self.search.focus_handle(cx).is_focused(window);
        let typed = !self.search.read(cx).text().is_empty();
        div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_2())
            .pl(theme::s_16())
            .pr(theme::s_8())
            .child(div().flex_none().font_weight(theme::FW_STRONG).child(TITLE))
            .child(drag("drag-left"))
            .child(
                components::search_frame(focused, typed)
                    .w(theme::scaled_px(360.))
                    .flex_shrink_1()
                    .child(svg().path(Icon::Search.path()).flex_none().size(theme::icon()).text_color(theme::text_subtle()))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(drag("drag-right"))
            .child(comun::caption_buttons(window))
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        keynav::set_view(Some(self.scroll.clone()));
        if std::mem::take(&mut self.typed_wants_focus) {
            self.typed.focus_handle(cx).focus(window, cx);
        }
        let query = self.search.read(cx).text().trim().to_owned();
        let (key, title, body) = if query.is_empty() {
            (self.page as usize, SharedString::from(self.page.name()), self.page_body(window, cx))
        } else {
            (99, SharedString::from(t("Ce am găsit")), self.found(&query, cx))
        };
        let column = div()
            .w_full()
            .max_w(theme::scaled_px(1000.))
            .mx_auto()
            .px(theme::s_32())
            .py(theme::s_24())
            .flex()
            .flex_col()
            .relative()
            .child(theme::type_page_title(div()).pb(theme::s_8()).child(title))
            .children(body);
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
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                "escape" if this.ask.is_some() => this.no(cx),
                "f" if e.keystroke.modifiers.control => this.search.focus_handle(cx).focus(window, cx),
                "tab" if e.keystroke.modifiers.shift => keynav::prev(window, cx),
                "tab" => keynav::next(window, cx),
                _ => {}
            }))
            .child(self.top_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mx(theme::paper_gap())
                    .mb(theme::paper_gap())
                    .flex()
                    .bg(theme::paper())
                    .rounded(theme::r_paper())
                    .shadow(theme::elev_2())
                    .overflow_hidden()
                    .child(self.nav(cx))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(div().id("page").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(motion::appear(column, ("page", key), 0., motion::NUDGE)))
                            .child(scrollbar::scrollbar(self.scroll.clone(), Rc::clone(&self.scroll_drag))),
                    ),
            )
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(theme::s_24()).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("note", self.note_at),
                    0.,
                    motion::SLIDE,
                ))
            }))
            .children(self.question(window, cx))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    // The copy with an administrator's rights: one order, no window.
    if let Some(code) = admin::serve() {
        std::process::exit(code);
    }
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Cârma - Setări", "Cârma", "Setările mele"], folder: "SetarileMele", file: "setari.exe", about: "Setările calculatorului, pe scurt", opens: None };
    if me.started_for_setup() {
        return;
    }
    let page = std::env::args().skip(1).find_map(|a| Page::from_arg(&a));
    // One window is enough; asked for a page, a new one opens on it.
    if page.is_none() && comun::show_running(TITLE) {
        return;
    }
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        components::dialog::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(
            comun::options(TITLE, ID, size(px(1120.), px(760.)), size(px(760.), px(480.)), cx),
            |window, cx| {
                comun::apply_look(window);
                cx.new(|cx| Settings::new(page.unwrap_or(Page::Now), window, cx))
            },
        );
        if opened.is_err() {
            cx.quit();
        }
        cx.activate(true);
    });
}
