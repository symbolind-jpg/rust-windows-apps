//! Archive: looks into zip, rar and 7z files, takes things out of them and makes new ones.
#![windows_subsystem = "windows"]

mod work;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use arke_core::archive::{ArchiveKind, ArchiveTree, Clash, NodeId, ZipChange};
use arke_core::sort::natural_cmp;
use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, Dialog, DialogButtons, IconButton};
use arke_ui::scrollbar::{self, ScrollbarDrag};
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use arke_ui::{keynav, motion};
use comun::files::{self, Ask, Picks};
use comun::{f, menu, t};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, ExternalPaths, FocusHandle, Focusable as _, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, ScrollStrategy, SharedString, UniformListScrollHandle, Window,
    WindowControlArea, div, prelude::*, px, size, svg, uniform_list,
};
use smooth_platform::util;
use work::{Failed, Meter};

const TITLE: &str = "Archive";
const ID: &str = "Arhive";
const CHANGED: f32 = 136.;
const SIZE: f32 = 84.;

struct Row {
    id: NodeId,
    name: String,
    folder: bool,
    size: u64,
    /// Seconds since 1970, local time.
    changed: Option<i64>,
}

/// What is done at the moment, away from the window.
struct Busy {
    text: SharedString,
    meter: Arc<Meter>,
    /// Quick work is not worth words about it.
    shown: bool,
}

/// What waits for a password.
#[derive(Clone)]
enum Then {
    Read,
    All(PathBuf),
    Some(Vec<NodeId>, PathBuf),
    Peek(NodeId),
    Change(Vec<ZipChange>),
}

enum Question {
    Password(Then, bool),
    Rename(NodeId),
    Delete(Vec<NodeId>),
    Replace(Vec<ZipChange>),
    /// A new archive out of these; `true`: 7z.
    New(Vec<PathBuf>, bool),
}

struct Archive {
    focus: FocusHandle,
    round: FocusHandle,
    path: Option<PathBuf>,
    tree: Option<Arc<ArchiveTree>>,
    at: NodeId,
    rows: Rc<Vec<Row>>,
    picks: Picks,
    password: Option<String>,
    busy: Option<Busy>,
    turn: u64,
    question: Option<Question>,
    input: Entity<TextInput>,
    note: Option<SharedString>,
    note_at: usize,
    menu: Option<menu::Menu<Self>>,
    scroll: UniformListScrollHandle,
    bar: ScrollbarDrag,
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `12 fișiere`, with the `de` Romanian wants from twenty on.
fn counted(n: u64) -> String {
    match n {
        1 => t("un fișier").into(),
        _ if n % 100 == 0 || n % 100 > 19 => f("{} de fișiere", &[&n]),
        _ => f("{} fișiere", &[&n]),
    }
}

fn rows(tree: &ArchiveTree, at: NodeId) -> Vec<Row> {
    let mut all: Vec<Row> = tree
        .children(at)
        .map(|id| {
            let n = tree.node(id);
            Row { id, name: n.name.to_owned(), folder: n.is_dir, size: n.size, changed: n.modified.map(work::local) }
        })
        .collect();
    let mut keyed: Vec<(String, Row)> = all.drain(..).map(|r| (files::plain(&r.name), r)).collect();
    keyed.sort_by(|a, b| b.1.folder.cmp(&a.1.folder).then_with(|| natural_cmp(&a.0, &b.0)));
    keyed.into_iter().map(|k| k.1).collect()
}

/// The name a new archive starts with: that of the only thing in it, or of their folder.
fn first_name(from: &[PathBuf]) -> String {
    let one = match from {
        [one] if one.is_dir() => one.file_name(),
        [one] => one.file_stem(),
        [first, ..] => first.parent().and_then(Path::file_name),
        [] => None,
    };
    one.map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| t("Arhivă").into())
}

impl Archive {
    fn new(open: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("", cx).key_stop());
        cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.answer(window, cx),
            InputEvent::Cancel => this.leave(window, cx),
            InputEvent::Changed => cx.notify(),
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        let me = cx.weak_entity();
        // What is half done stops, and takes away what it left.
        window.on_window_should_close(cx, move |_, cx| {
            let _ = me.update(cx, |this, _| this.stop());
            true
        });
        util::thread("old", work::forget_peeked);
        let mut this = Self {
            focus: cx.focus_handle(),
            round: cx.focus_handle(),
            path: None,
            tree: None,
            at: NodeId::ROOT,
            rows: Rc::default(),
            picks: Picks::default(),
            password: None,
            busy: None,
            turn: 0,
            question: None,
            input,
            note: None,
            note_at: 0,
            menu: None,
            scroll: UniformListScrollHandle::new(),
            bar: ScrollbarDrag::default(),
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

    // ---- Work ----

    fn stop(&self) {
        if let Some(b) = &self.busy {
            b.meter.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Does `job` on a thread of its own, one at a time, then `after` here.
    fn run<T: Send + 'static>(
        &mut self,
        text: impl Into<SharedString>,
        window: &Window,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Meter) -> T + Send + 'static,
        after: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.busy.is_some() {
            return self.say(t("Mai am puțin de lucru la ce ai cerut înainte."), cx);
        }
        self.turn += 1;
        let turn = self.turn;
        let meter = Arc::new(Meter::default());
        self.busy = Some(Busy { text: text.into(), meter: Arc::clone(&meter), shown: false });
        let (said, heard) = flume::bounded(1);
        std::thread::spawn(move || drop(said.send(job(&meter))));
        cx.spawn_in(window, async move |this, cx| {
            let done = heard.recv_async().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                cx.notify();
                if let Ok(done) = done {
                    after(this, done, window, cx);
                }
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            loop {
                let more = this.update(cx, |this, cx| {
                    let on = this.turn == turn && this.busy.as_mut().map(|b| b.shown = true).is_some();
                    if on {
                        cx.notify();
                    }
                    on
                });
                if !matches!(more, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(80)).await;
            }
        })
        .detach();
        cx.notify();
    }

    /// Asks for a password where one is needed, and for the rest says what went wrong.
    fn failed(&mut self, e: &Failed, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(wrong) = e.locked() {
            self.password = None;
            return self.ask(Question::Password(then, wrong), "", window, cx);
        }
        self.say(e.words(), cx);
    }

    fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_with(path, None, window, cx);
    }

    fn open_with(&mut self, path: PathBuf, password: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return self.say(t("Mai am puțin de lucru la ce ai cerut înainte."), cx);
        }
        self.path = Some(path);
        self.tree = None;
        self.rows = Rc::default();
        self.password = password;
        self.at = NodeId::ROOT;
        self.read(None, window, cx);
    }

    /// Reads the archive again; `at` is the folder to be in after.
    fn read(&mut self, at: Option<String>, window: &Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else { return };
        let password = self.password.clone();
        self.run(
            t("Citesc arhiva…"),
            window,
            cx,
            move |m| work::read(&path, password.as_deref(), m),
            move |this, done, window, cx| match done {
                Ok(tree) => {
                    this.tree = Some(Arc::new(tree));
                    let to = at.and_then(|a| this.tree.as_ref()?.find(&a)).unwrap_or(NodeId::ROOT);
                    this.go(to, None, cx);
                }
                Err(e) => {
                    if this.tree.is_none() && e.locked().is_none() {
                        this.path = None;
                    }
                    this.failed(&e, Then::Read, window, cx);
                }
            },
        );
    }

    fn go(&mut self, to: NodeId, on: Option<NodeId>, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else { return };
        self.at = to;
        self.rows = Rc::new(rows(tree, to));
        let on = on.and_then(|id| self.rows.iter().position(|r| r.id == id));
        self.picks = on.map(Picks::one).unwrap_or_default();
        self.scroll.scroll_to_item(on.unwrap_or(0), ScrollStrategy::Center);
        cx.notify();
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        let from = self.at;
        if let Some(p) = self.tree.as_ref().and_then(|t| t.parent(from)) {
            self.go(p, Some(from), cx);
        }
    }

    fn picked(&self) -> Vec<NodeId> {
        self.picks.set.iter().filter_map(|i| self.rows.get(*i)).map(|r| r.id).collect()
    }

    /// Goes into a folder, or opens a copy of a file with its own program.
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.picks.at.and_then(|i| self.rows.get(i)) else { return };
        if r.folder { self.go(r.id, None, cx) } else { self.start(Then::Peek(r.id), window, cx) }
    }

    fn start(&mut self, what: Then, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(what, Then::Read) {
            return self.read(None, window, cx);
        }
        let (Some(path), Some(tree)) = (self.path.clone(), self.tree.clone()) else { return };
        let (password, then) = (self.password.clone(), what.clone());
        let out = move |this: &mut Self, done: Result<work::Out, Failed>, window: &mut Window, cx: &mut Context<Self>| match done {
            Ok(o) => {
                let mut words = f("Gata: {}.", &[&counted(o.files)]);
                if o.kept > 0 {
                    words = f("Gata: {}. Ce era deja acolo a rămas neatins.", &[&counted(o.files)]);
                } else if o.unsafe_names > 0 {
                    words = f("Gata: {}. Am lăsat afară ce nu era sigur.", &[&counted(o.files)]);
                }
                this.say(words, cx);
                if !cfg!(feature = "proba") {
                    util::open(&o.at.to_string_lossy());
                }
            }
            Err(e) => this.failed(&e, then, window, cx),
        };
        match what {
            Then::Read => {}
            Then::All(dir) => self.run(t("Scot fișierele…"), window, cx, move |m| work::take_all(&path, &tree, &dir, password.as_deref(), m), out),
            Then::Some(items, dir) => self.run(t("Scot fișierele…"), window, cx, move |m| work::take_some(&path, &tree, &items, &dir, password.as_deref(), m), out),
            Then::Peek(item) => self.run(
                t("Deschid fișierul…"),
                window,
                cx,
                move |m| work::peek(&path, &tree, item, password.as_deref(), m),
                move |this, done, window, cx| match done {
                    Ok(p) => {
                        this.say(t("Ai deschis o copie. Ce schimbi în ea nu ajunge în arhivă."), cx);
                        if !cfg!(feature = "proba") {
                            util::open(&p.to_string_lossy());
                        }
                    }
                    Err(e) => this.failed(&e, Then::Peek(item), window, cx),
                },
            ),
            Then::Change(changes) => {
                let again = changes.clone();
                let here = tree.path(self.at);
                self.run(
                    t("Schimb arhiva…"),
                    window,
                    cx,
                    move |m| work::change(&path, &tree, &changes, password.as_deref(), m),
                    move |this, done, window, cx| match done {
                        Ok(()) => this.read(Some(here), window, cx),
                        Err(e) if e.taken() && again.iter().all(|c| matches!(c, ZipChange::Add { .. })) => this.ask(Question::Replace(again), "", window, cx),
                        Err(e) => this.failed(&e, Then::Change(again), window, cx),
                    },
                );
            }
        }
    }

    fn take_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()).map(Path::to_owned) {
            self.start(Then::All(dir), window, cx);
        }
    }

    /// Takes out what is chosen, or everything, to a folder that is asked for.
    fn take_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone().filter(|_| self.tree.is_some()) else { return };
        let items = self.picked();
        let ask = Ask { title: t("Unde le scot?").into(), button: t("Scoate aici").into(), folders: true, dir: path.parent().map(Path::to_owned), ..Ask::default() };
        let asked = files::open(ask, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(dir) = asked.await.and_then(|p| p.into_iter().next()) else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let what = if items.is_empty() { Then::All(dir) } else { Then::Some(items, dir) };
                this.start(what, window, cx);
            });
        })
        .detach();
    }

    // ---- Asking ----

    fn ask(&mut self, q: Question, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        // One that is being chosen stays readable: a slip of the finger would lock the archive for good.
        let (masked, secret) = (matches!(q, Question::Password(..)), matches!(q, Question::Password(..) | Question::New(..)));
        let stem = match &q {
            Question::Rename(_) if !text.starts_with('.') => text.rfind('.').unwrap_or(text.len()),
            _ => text.len(),
        };
        self.input.update(cx, |i, cx| {
            i.set_masked(masked, cx);
            i.set_placeholder(if secret { t("Parola") } else { t("Nume") }, cx);
            i.set_text(text.to_owned(), cx);
            i.select_range(0..stem, cx);
        });
        if matches!(q, Question::Delete(_) | Question::Replace(_) | Question::New(_, false)) {
            self.round.focus(window, cx);
        } else {
            self.input.focus_handle(cx).focus(window, cx);
        }
        self.menu = None;
        self.question = Some(q);
        cx.notify();
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An archive whose list is locked cannot be shown without its password.
        if matches!(self.question.take(), Some(Question::Password(Then::Read, _))) && self.tree.is_none() {
            self.path = None;
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_owned();
        let empty = text.trim().is_empty();
        if empty && matches!(self.question, Some(Question::Password(..) | Question::Rename(_))) {
            return;
        }
        let Some(q) = self.question.take() else { return };
        self.focus.focus(window, cx);
        cx.notify();
        match q {
            Question::Password(then, _) => {
                self.password = Some(text);
                self.start(then, window, cx);
            }
            Question::Rename(id) => {
                let Some(tree) = &self.tree else { return };
                let (from, name) = (tree.path(id), text.trim().to_owned());
                if tree.node(id).name == name {
                    return;
                }
                if !files::can_be_named(&name) {
                    return self.say(t("Windows nu primește numele ăsta."), cx);
                }
                let to = from.rfind('/').map_or_else(|| name.clone(), |i| format!("{}/{name}", &from[..i]));
                self.start(Then::Change(vec![ZipChange::Move { from, to, clash: Clash::Fail }]), window, cx);
            }
            Question::Delete(ids) => {
                let Some(tree) = &self.tree else { return };
                let all = ids.iter().map(|id| ZipChange::Delete { path: tree.path(*id) }).collect();
                self.start(Then::Change(all), window, cx);
            }
            Question::Replace(mut all) => {
                for c in &mut all {
                    if let ZipChange::Add { clash, .. } = c {
                        *clash = Clash::Replace;
                    }
                }
                self.start(Then::Change(all), window, cx);
            }
            Question::New(from, seven) => self.save_new(from, seven.then_some(text).filter(|p| !p.is_empty()), seven, window, cx),
        }
    }

    // ---- Making ----

    fn choose(&mut self, folders: bool, window: &mut Window, cx: &mut Context<Self>) {
        let title = if folders { t("Ce folder pui în arhivă?") } else { t("Ce fișiere pui în arhivă?") };
        let asked = files::open(Ask { title: title.into(), many: true, folders, ..Ask::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(from) = asked.await.filter(|p| !p.is_empty()) else { return };
            let _ = this.update_in(cx, |this, window, cx| this.ask(Question::New(from, false), "", window, cx));
        })
        .detach();
    }

    fn save_new(&mut self, from: Vec<PathBuf>, password: Option<String>, seven: bool, window: &mut Window, cx: &mut Context<Self>) {
        const ZIP: &[files::Kind] = &[("Arhivă zip", &["zip"])];
        const SEVEN: &[files::Kind] = &[("Arhivă 7z", &["7z"])];
        let ask = Ask { kinds: if seven { SEVEN } else { ZIP }, dir: from.first().and_then(|p| p.parent()).map(Path::to_owned), name: format!("{}.{}", first_name(&from), if seven { "7z" } else { "zip" }), ..Ask::default() };
        let asked = files::save(ask, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(to) = asked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let (made, known) = (to.clone(), password.clone());
                this.run(
                    t("Fac arhiva…"),
                    window,
                    cx,
                    move |m| work::make(&from, &to, password.as_deref(), m),
                    move |this, done, window, cx| match done {
                        Ok(()) => {
                            this.open_with(made, known, window, cx);
                            this.say(t("Arhiva e gata."), cx);
                        }
                        Err(e) => this.say(e.words(), cx),
                    },
                );
            });
        })
        .detach();
    }

    fn can_change(&self) -> bool {
        self.tree.as_ref().is_some_and(|t| t.changeable().is_ok())
    }

    fn add(&mut self, from: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else { return };
        let at = tree.path(self.at);
        let all = from.iter().map(|p| ZipChange::Add { from: p.clone(), to: if at.is_empty() { name_of(p) } else { format!("{at}/{}", name_of(p)) }, clash: Clash::Fail }).collect();
        self.start(Then::Change(all), window, cx);
    }

    fn add_some(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = files::open(Ask { title: t("Ce pui în arhivă?").into(), button: t("Adaugă").into(), many: true, ..Ask::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(from) = asked.await.filter(|p| !p.is_empty()) else { return };
            let _ = this.update_in(cx, |this, window, cx| this.add(&from, window, cx));
        })
        .detach();
    }

    fn ask_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = files::open(Ask { title: t("Deschide o arhivă").into(), kinds: &[("Arhive", work::ENDINGS)], ..Ask::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(p) = asked.await.and_then(|p| p.into_iter().next()) else { return };
            let _ = this.update_in(cx, |this, window, cx| this.open(p, window, cx));
        })
        .detach();
    }

    /// One archive is opened; anything else goes into the open zip, or into a new one.
    fn dropped(&mut self, all: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        if self.question.is_some() || all.is_empty() {
            return;
        }
        match all {
            [one] if one.is_file() && arke_core::archive::archive_kind(&name_of(one)).is_some() => self.open(one.clone(), window, cx),
            _ if self.can_change() => self.add(all, window, cx),
            _ => self.ask(Question::New(all.to_vec(), false), "", window, cx),
        }
    }

    // ---- Keys and menus ----

    fn pick(&mut self, i: usize, m: Modifiers, cx: &mut Context<Self>) {
        self.picks.to(i, m, true);
        self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn step(&mut self, by: isize, m: Modifiers, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        let to = self.picks.at.map_or(0, |i| i.saturating_add_signed(by).min(last));
        self.pick(to, Modifiers { shift: m.shift, ..Modifiers::default() }, cx);
    }

    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, name)) = self.picks.at.and_then(|i| self.rows.get(i)).map(|r| (r.id, r.name.clone())) else { return };
        if self.can_change() {
            self.ask(Question::Rename(id), &name, window, cx);
        }
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.picked();
        if !ids.is_empty() && self.can_change() {
            self.ask(Question::Delete(ids), "", window, cx);
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if self.question.is_some() {
            match key {
                "escape" => self.leave(window, cx),
                "enter" if self.round.is_focused(window) => self.answer(window, cx),
                "tab" if m.shift => keynav::prev(window, cx),
                "tab" => keynav::next(window, cx),
                _ => {}
            }
            return;
        }
        match key {
            "tab" if m.shift => keynav::prev(window, cx),
            "tab" => keynav::next(window, cx),
            "o" if m.control => self.ask_open(window, cx),
            "n" if m.control => self.choose(false, window, cx),
            "e" if m.control => self.take_all(window, cx),
            "a" if m.control => {
                self.picks.set = (0..self.rows.len()).collect();
                cx.notify();
            }
            "up" if m.alt => self.up(cx),
            "backspace" => self.up(cx),
            "up" => self.step(-1, m, cx),
            "down" => self.step(1, m, cx),
            "pageup" => self.step(-15, m, cx),
            "pagedown" => self.step(15, m, cx),
            "home" => self.step(isize::MIN / 2, m, cx),
            "end" => self.step(isize::MAX / 2, m, cx),
            "enter" if self.focus.is_focused(window) => self.enter(window, cx),
            "f2" => self.rename(window, cx),
            "delete" => self.delete(window, cx),
            "f5" => {
                let at = self.tree.as_ref().map(|t| t.path(self.at));
                self.read(at, window, cx);
            }
            "escape" if self.busy.is_some() => self.stop(),
            _ => {}
        }
    }

    fn items(&self) -> Vec<menu::Item<Self>> {
        use menu::Item;
        let mut all = vec![];
        if self.tree.is_some() {
            let some = !self.picks.set.is_empty();
            if some {
                all.push(Item::new(t("Deschide"), |this: &mut Self, window, cx| this.enter(window, cx)).icon(Icon::Open).keys("Enter"));
            }
            all.push(Item::new(if some { t("Scoate ce am ales…") } else { t("Scoate tot în…") }, |this: &mut Self, window, cx| this.take_to(window, cx)).icon(Icon::Folder));
            all.push(Item::new(t("Scoate tot aici"), |this: &mut Self, window, cx| this.take_all(window, cx)).icon(Icon::Zip).keys("Ctrl+E"));
            all.push(Item::line());
            if self.can_change() {
                all.push(Item::new(t("Adaugă fișiere…"), |this: &mut Self, window, cx| this.add_some(window, cx)).icon(Icon::Plus));
                if some {
                    all.push(Item::new(t("Schimbă numele"), |this: &mut Self, window, cx| this.rename(window, cx)).icon(Icon::Rename).keys("F2"));
                    all.push(Item::new(t("Șterge din arhivă"), |this: &mut Self, window, cx| this.delete(window, cx)).icon(Icon::Trash).keys("Del").danger());
                }
                all.push(Item::line());
            }
            if let Some(p) = &self.path {
                all.extend(menu::file_items(p, |this: &mut Self, text, cx| this.say(text, cx)));
                all.push(Item::line());
            }
        }
        all.push(Item::new(t("Deschide o arhivă…"), |this: &mut Self, window, cx| this.ask_open(window, cx)).icon(Icon::Open).keys("Ctrl+O"));
        all.push(Item::new(t("Arhivă din fișiere…"), |this: &mut Self, window, cx| this.choose(false, window, cx)).icon(Icon::Plus).keys("Ctrl+N"));
        all.push(Item::new(t("Arhivă dintr-un folder…"), |this: &mut Self, window, cx| this.choose(true, window, cx)).icon(Icon::FolderPlus));
        all
    }

    // ---- Drawing ----

    fn tool(id: &'static str, icon: Icon, text: &'static str, cx: &Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> IconButton {
        IconButton::new(id, icon, text).tooltip(move |_, cx| cx.new(|_| comun::Hint(text.into())).into()).on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
    }

    /// The archive and the folders inside it that lead here, then what can be done.
    fn way(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (tree, path) = (self.tree.as_ref()?, self.path.as_ref()?);
        let mut trail = vec![];
        let mut at = Some(self.at);
        while let Some(id) = at {
            trail.push((id, if id == NodeId::ROOT { name_of(path) } else { tree.node(id).name.to_owned() }));
            at = tree.parent(id);
        }
        trail.reverse();
        // A long way shows its two ends.
        if trail.len() > 4 {
            trail.drain(1..trail.len() - 3);
        }
        let last = trail.len() - 1;
        let trail = trail.into_iter().enumerate().map(|(n, (id, name))| {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .when(n > 0, |d| d.flex_none().child(svg().path(Icon::ChevronRight.path()).flex_none().size(theme::icon_sm()).text_color(theme::text_subtle())))
                .child(
                    div()
                        .id(("way", n))
                        .a11y_button(name.clone())
                        .min_w_0()
                        .max_w(px(260.))
                        .px(theme::s_6())
                        .py(theme::s_2())
                        .truncate()
                        .rounded(theme::r_8())
                        .when(n < last, |d| d.text_color(theme::text_muted()).hover(|s| s.bg(theme::wash())).on_click(cx.listener(move |this, _, _, cx| this.go(id, None, cx))))
                        .when(n == last, |d| d.font_weight(theme::FW_STRONG))
                        .child(name),
                )
        });
        let some = !self.picks.set.is_empty();
        let still = self.busy.is_some();
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .px(theme::s_12())
                .py(theme::s_8())
                .border_b_1()
                .border_color(theme::line())
                .child(Self::tool("up", Icon::ArrowUp, t("Un folder mai sus"), cx, |this, _, cx| this.up(cx)).disabled(self.at == NodeId::ROOT))
                .child(div().flex_1().min_w_0().flex().items_center().overflow_hidden().children(trail))
                .when(self.can_change(), |d| d.child(Self::tool("add", Icon::Plus, t("Adaugă fișiere în arhivă"), cx, |this, window, cx| this.add_some(window, cx)).disabled(still)))
                .child(Button::new("take-to", if some { t("Scoate ce am ales…") } else { t("Scoate în…") }).disabled(still).on_click(cx.listener(|this, _, window, cx| this.take_to(window, cx))))
                .child(Button::new("take-all", t("Scoate tot")).variant(ButtonVariant::Primary).disabled(still).tooltip(|_, cx| cx.new(|_| comun::Hint(t("Într-un folder nou, lângă arhivă").into())).into()).on_click(cx.listener(|this, _, window, cx| this.take_all(window, cx))))
                .into_any_element(),
        )
    }

    fn draw_rows(&self, range: Range<usize>, e: &Entity<Self>) -> Vec<AnyElement> {
        let quiet = |w: f32, text: String| div().w(px(w)).flex_none().px(theme::s_8()).text_size(theme::fs_12()).text_color(theme::text_muted()).child(text);
        range
            .filter_map(|i| Some((i, self.rows.get(i)?)))
            .map(|(i, r)| {
                let on = self.picks.set.contains(&i);
                let (pick, ask) = (e.clone(), e.clone());
                div()
                    .id(("row", i))
                    .a11y_toggle(r.name.clone(), on)
                    .rounded(theme::r_8())
                    .when(on, |d| d.bg(theme::list_selection(true)))
                    .when(!on, |d| d.hover(|s| s.bg(theme::wash())))
                    .border_1()
                    .border_color(if self.picks.at == Some(i) && !on { theme::line_strong() } else { theme::clear() })
                    .h(theme::h_ctl_md())
                    .w_full()
                    .px(theme::s_8())
                    .flex()
                    .items_center()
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
                    .on_mouse_down(menu::BUTTON, move |m: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        ask.update(cx, |this, cx| {
                            if !this.picks.set.contains(&i) {
                                this.picks = Picks::one(i);
                            }
                            this.menu = Some(menu::Menu::new(m.position, this.items()));
                            cx.notify();
                        });
                    })
                    .child(div().w(px(24.)).flex_none().flex().justify_center().child(files::art(&r.name, r.folder, false)))
                    .child(div().flex_1().min_w_0().px(theme::s_6()).truncate().child(r.name.clone()))
                    .child(quiet(CHANGED, r.changed.map(files::date).unwrap_or_default()))
                    .child(quiet(SIZE, if r.folder { String::new() } else { files::size_words(r.size) }).text_right())
                    .into_any_element()
            })
            .collect()
    }

    fn list(&self, cx: &Context<Self>) -> AnyElement {
        if self.rows.is_empty() {
            return div().size_full().flex().items_center().justify_center().text_color(theme::text_muted()).child(t("Nu e nimic aici.")).into_any_element();
        }
        let head = |w: f32, text: &'static str| div().w(px(w)).flex_none().px(theme::s_8()).child(text);
        let e = cx.entity();
        let handle = self.scroll.0.borrow().base_handle.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .h(theme::h_ctl())
                    .px(theme::s_16())
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(theme::line())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(div().flex_1().pl(theme::s_4()).child(t("Nume")))
                    .child(head(CHANGED, t("Modificat")))
                    .child(head(SIZE, t("Mărime")).text_right()),
            )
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
                    .child(uniform_list("rows", self.rows.len(), move |range, _, cx| e.read(cx).draw_rows(range, &e)).track_scroll(&self.scroll).size_full().p(theme::s_8()))
                    .child(scrollbar::scrollbar(handle, Rc::clone(&self.bar))),
            )
            .into_any_element()
    }

    fn nothing(cx: &Context<Self>) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::s_12())
            .child(svg().path(Icon::Zip.path()).size(px(40.)).text_color(theme::text_subtle()))
            .child(theme::type_page_section(div()).child(t("Trage aici o arhivă sau ce vrei să strângi")))
            .child(div().text_color(theme::text_muted()).child(t("Deschide zip, rar, 7z și tar. Face zip și 7z.")))
            .child(
                div()
                    .pt(theme::s_8())
                    .flex()
                    .gap(theme::s_8())
                    .child(Button::new("open", t("Deschide o arhivă")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.ask_open(window, cx))))
                    .child(Button::new("files", t("Strânge fișiere")).on_click(cx.listener(|this, _, window, cx| this.choose(false, window, cx))))
                    .child(Button::new("folder", t("Strânge un folder")).on_click(cx.listener(|this, _, window, cx| this.choose(true, window, cx)))),
            )
            .into_any_element()
    }

    /// How much there is, or how far the work is.
    fn foot(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let base = div().flex_none().h(px(40.)).px(theme::s_16()).flex().items_center().gap(theme::s_12()).border_t_1().border_color(theme::line()).text_size(theme::fs_12()).text_color(theme::text_muted());
        if let Some(b) = self.busy.as_ref().filter(|b| b.shown) {
            let line = b.meter.part().map(|p| div().w(px(220.)).h(px(4.)).rounded(theme::R_FULL).bg(theme::wash_strong()).child(div().h_full().rounded(theme::R_FULL).bg(theme::signal()).w(gpui::relative(p))));
            return Some(
                base.child(b.text.clone())
                    .children(line)
                    .child(div().flex_1())
                    .child(Button::new("stop", t("Oprește")).on_click(cx.listener(|this, _, _, _| this.stop())))
                    .into_any_element(),
            );
        }
        let tree = self.tree.as_ref()?;
        let words = match self.picks.set.len() {
            0 => {
                let all = tree.totals(NodeId::ROOT);
                format!("{}, {}", counted(all.files), files::size_words(all.size))
            }
            1 => f("Unul ales, {}", &[&files::size_words(self.picks.set.iter().filter_map(|i| self.rows.get(*i)).map(|r| tree.totals(r.id).size.max(r.size)).sum())]),
            n => f("{} alese, {}", &[&n, &files::size_words(self.picks.set.iter().filter_map(|i| self.rows.get(*i)).map(|r| tree.totals(r.id).size.max(r.size)).sum())]),
        };
        let kind = match tree.kind() {
            ArchiveKind::Rar | ArchiveKind::SevenZip => Some(t("Din arhiva asta doar scoți. În zip poți și adăuga.")),
            _ => None,
        };
        Some(base.child(words).child(div().flex_1()).children(kind).into_any_element())
    }

    fn asked(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let no = |text: &'static str| Button::new("no", text).key_stop().on_click(cx.listener(|this, _, window, cx| this.leave(window, cx)));
        let yes = |text: &'static str| Button::new("yes", text).key_stop().on_click(cx.listener(|this, _, window, cx| this.answer(window, cx)));
        let leave = cx.listener(|this, _: &MouseDownEvent, window, cx| this.leave(window, cx));
        let empty = self.input.read(cx).text().trim().is_empty();
        Some(match self.question.as_ref()? {
            Question::Password(_, wrong) => Dialog::new("password", t("Arhiva are parolă"))
                .focus_scope(&self.round)
                .child(components::field(&self.input, window, cx))
                .children(wrong.then(|| components::dialog::error_line(t("Parola nu e bună."))))
                .on_dismiss(leave)
                .buttons(DialogButtons::new(no(t("Renunță")), yes(t("Deschide")).disabled(empty)))
                .into_any_element(),
            Question::Rename(_) => Dialog::new("rename", t("Schimbă numele"))
                .focus_scope(&self.round)
                .child(components::field(&self.input, window, cx))
                .on_dismiss(leave)
                .buttons(DialogButtons::new(no(t("Renunță")), yes(t("Schimbă")).disabled(empty)))
                .into_any_element(),
            Question::Delete(ids) => {
                let title = match ids.as_slice() {
                    [one] => f("Ștergi „{}” din arhivă?", &[&self.tree.as_ref()?.node(*one).name]),
                    all => f("Ștergi {} lucruri din arhivă?", &[&all.len()]),
                };
                Dialog::new("delete", title).alert(true).focus_scope(&self.round).message(t("Ce ștergi nu se mai poate aduce înapoi.")).on_dismiss(leave).buttons(DialogButtons::new(no(t("Nu")), yes(t("Șterge"))).danger(true)).into_any_element()
            }
            Question::Replace(_) => Dialog::new("replace", t("Sunt deja în arhivă. Le înlocuiești?"))
                .alert(true)
                .focus_scope(&self.round)
                .message(t("Cele vechi se pierd."))
                .on_dismiss(leave)
                .buttons(DialogButtons::new(no(t("Nu")), yes(t("Înlocuiește"))).danger(true))
                .into_any_element(),
            Question::New(from, seven) => {
                let what = match from.as_slice() {
                    [one] => name_of(one),
                    all => f("{} alese", &[&all.len()]),
                };
                let kind = |id: &'static str, seven_one: bool, name: &'static str, about: &'static str| {
                    let on = *seven == seven_one;
                    div()
                        .id(id)
                        .a11y_toggle(name, on)
                        .px(theme::s_12())
                        .py(theme::s_8())
                        .rounded(theme::r_12())
                        .border_1()
                        .border_color(if on { theme::signal() } else { theme::line() })
                        .hover(|s| s.bg(theme::wash()))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(Question::New(_, seven)) = &mut this.question {
                                *seven = seven_one;
                            }
                            if seven_one { this.input.focus_handle(cx).focus(window, cx) } else { this.round.focus(window, cx) }
                            cx.notify();
                        }))
                        .child(div().font_weight(theme::FW_STRONG).child(name))
                        .child(div().text_size(theme::fs_12()).text_color(theme::text_muted()).child(about))
                };
                Dialog::new("new", t("Arhivă nouă"))
                    .focus_scope(&self.round)
                    .message(what)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::s_8())
                            .child(kind("zip", false, "zip", t("Se deschide pe orice calculator.")))
                            .child(kind("7z", true, "7z", t("Iese mai mică și poate avea parolă.")))
                            .when(*seven, |d| d.child(components::field(&self.input, window, cx)).child(div().text_size(theme::fs_12()).text_color(theme::text_muted()).child(t("Lasă gol dacă nu vrei parolă. Dacă o uiți, nu o mai poate deschide nimeni.")))),
                    )
                    .on_dismiss(leave)
                    .buttons(DialogButtons::new(no(t("Renunță")), yes(t("Salvează…"))))
                    .into_any_element()
            }
        })
    }
}

impl Render for Archive {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let body = if self.tree.is_some() {
            self.list(cx)
        } else if self.path.is_some() {
            div().size_full().into_any_element()
        } else {
            Self::nothing(cx)
        };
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
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Back), cx.listener(|this, _, _, cx| this.up(cx)))
            .on_mouse_down(
                menu::BUTTON,
                menu::opens(cx, |t| &mut t.menu, |this, _, _| {
                    this.picks = Picks::default();
                    this.items()
                }),
            )
            .on_drop(cx.listener(|this, p: &ExternalPaths, window, cx| this.dropped(p.paths(), window, cx)))
            .child(
                div()
                    .h(theme::h_bar())
                    .flex_none()
                    .flex()
                    .items_center()
                    .pl(theme::s_16())
                    .pr(theme::s_8())
                    .gap(theme::s_2())
                    .child(div().id("drag").h_full().flex_1().min_w_0().flex().items_center().caption_area(WindowControlArea::Drag).child(div().font_weight(theme::FW_STRONG).child(TITLE)))
                    .when(self.path.is_some(), |d| {
                        d.child(Self::tool("new", Icon::Plus, t("Arhivă din fișiere (Ctrl+N)"), cx, |this, window, cx| this.choose(false, window, cx)))
                            .child(Self::tool("open", Icon::Folder, t("Deschide o arhivă (Ctrl+O)"), cx, Self::ask_open))
                    })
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
                    .children(self.way(cx))
                    .child(div().flex_1().min_h_0().child(body))
                    .children(self.foot(cx)),
            )
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(px(64.)).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).mx(theme::s_16()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("note", self.note_at),
                    0.,
                    motion::SLIDE,
                ))
            }))
            .children(self.asked(window, cx))
            .children(menu::draw(self.menu.as_ref(), |t| &mut t.menu, window, cx))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &[], folder: "Arhive", file: "arhive.exe", about: "Deschide și face arhive zip, rar și 7z", opens: Some(comun::install::Opens { kind: "Arhivă", extensions: work::ENDINGS }) };
    if me.started_for_setup() {
        return;
    }
    let open = std::env::args_os().nth(1).map(PathBuf::from).map(|p| std::path::absolute(&p).unwrap_or(p));
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        components::dialog::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(900.), px(640.)), size(px(560.), px(420.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Archive::new(open, window, cx))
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
    fn files_are_counted_as_people_say_it() {
        assert_eq!([1, 2, 19, 20, 101, 119, 120].map(counted), ["un fișier", "2 fișiere", "19 fișiere", "20 de fișiere", "101 fișiere", "119 fișiere", "120 de fișiere"]);
    }

    #[test]
    fn a_new_archive_is_named_after_what_is_in_it() {
        assert_eq!(first_name(&[PathBuf::from(r"C:\Acte\contract.v2.pdf")]), "contract.v2");
        assert_eq!(first_name(&[PathBuf::from(r"C:\Acte\a.pdf"), PathBuf::from(r"C:\Acte\b.pdf")]), "Acte");
    }
}
