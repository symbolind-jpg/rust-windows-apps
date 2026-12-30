//! Documents: shows Word, Excel and PowerPoint files, and makes simple changes to the first two.
#![windows_subsystem = "windows"]

mod calc;
mod deck;
mod grid;
mod pack;
mod page;
mod sheet;
mod slides;
mod word;
mod xml;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use arke_ui::a11y;
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, Dialog, DialogButtons, IconButton};
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use arke_ui::{keynav, motion};
use comun::files::{self, Ask, Kind};
use comun::{f, menu, t};
use deck::Show;
use gpui::{
    AnyElement, App, Context, Entity, ExternalPaths, FocusHandle, Focusable as _, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Window, WindowControlArea, div, prelude::*, px, size, svg,
};
use grid::{Grid, GridEvent};
use pack::Failed;
use page::{Page, PageEvent};
use sheet::Book;
use slides::Deck;
use smooth_platform::util;
use word::{Mark, Word};

const TITLE: &str = "Documents";
const ID: &str = "Documente";
const WORDS: &[&str] = &["docx", "docm", "dotx"];
const SHEETS: &[&str] = &["xlsx", "xlsm"];
/// Read, and saved as xlsx.
const OLD: &[&str] = &["xls", "xlsb", "ods"];
const DECKS: &[&str] = &["pptx", "ppsx", "pptm"];
const ENDINGS: &[&str] = &["docx", "docm", "dotx", "xlsx", "xlsm", "xls", "xlsb", "ods", "csv", "tsv", "pptx", "ppsx", "pptm"];

enum Read {
    Word(Box<Word>),
    Book(Box<Book>),
    Deck(Deck),
}

enum Open {
    Nothing,
    Page(Entity<Page>),
    Grid(Entity<Grid>),
    Deck(Entity<Show>),
}

/// What waits until the changes are saved or let go.
#[derive(Clone)]
enum Then {
    Close,
    Open(PathBuf),
    NewPage,
    NewGrid,
}

#[derive(Clone)]
enum Question {
    Save(Then),
    /// Another program changed the file since.
    Over(Option<Then>),
}

struct Documents {
    focus: FocusHandle,
    round: FocusHandle,
    path: Option<PathBuf>,
    /// When the file on the disk was last written by this program, or read.
    when: Option<SystemTime>,
    open: Open,
    reading: bool,
    question: Option<Question>,
    find: Entity<TextInput>,
    finding: bool,
    found: Option<usize>,
    note: Option<SharedString>,
    note_at: usize,
    menu: Option<menu::Menu<Self>>,
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn ending(p: &Path) -> String {
    files::ending(&name_of(p)).to_lowercase()
}

fn read(path: &Path) -> Result<Read, Failed> {
    let end = ending(path);
    let is = |l: &[&str]| l.contains(&end.as_str());
    if matches!(end.as_str(), "doc" | "ppt" | "rtf" | "odt" | "odp") {
        return Err(Failed::Old);
    }
    let bytes = pack::read_file(path)?;
    Ok(if is(WORDS) {
        Read::Word(Box::new(Word::read(bytes)?))
    } else if is(SHEETS) {
        Read::Book(Box::new(Book::read(bytes)?))
    } else if is(OLD) {
        Read::Book(Box::new(Book::read_old(bytes)?))
    } else if is(DECKS) {
        Read::Deck(Deck::read(bytes)?)
    } else {
        Read::Book(Box::new(Book::read_csv(&bytes)?))
    })
}

fn when(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

impl Documents {
    fn new(open: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = cx.new(|cx| TextInput::new(t("Caută"), cx).key_stop());
        cx.subscribe_in(&find, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Confirm => this.next(false, window, cx),
            InputEvent::Cancel => this.stop_finding(window, cx),
            InputEvent::Changed => this.look(window, cx),
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        let me = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            me.update(cx, |this, cx| {
                let go = this.may(Then::Close, window, cx);
                cx.notify();
                go
            })
            .unwrap_or(true)
        });
        let mut this = Self { focus: cx.focus_handle(), round: cx.focus_handle(), path: None, when: None, open: Open::Nothing, reading: false, question: None, find, finding: false, found: None, note: None, note_at: 0, menu: None };
        this.focus.focus(window, cx);
        if let Some(p) = open {
            this.load(p, window, cx);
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

    fn changed(&self, cx: &App) -> bool {
        match &self.open {
            Open::Page(p) => p.read(cx).word.changed(),
            Open::Grid(g) => g.read(cx).book.changed(),
            _ => false,
        }
    }

    // ---- Files ----

    /// Whether this may be done now; if not, it is done after the answer.
    fn may(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Open::Grid(g) = &self.open {
            g.clone().update(cx, |g, cx| g.done(window, cx));
        }
        if !self.changed(cx) {
            return true;
        }
        self.question = Some(Question::Save(then));
        self.menu = None;
        self.round.focus(window, cx);
        false
    }

    fn act(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        match then {
            Then::Close => window.remove_window(),
            Then::Open(p) => self.load(p, window, cx),
            Then::NewPage => self.show(Read::Word(Box::new(Word::new())), window, cx),
            Then::NewGrid => self.show(Read::Book(Box::new(Book::new(&[t("Foaia 1").into()]))), window, cx),
        }
    }

    fn want(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        if self.may(then.clone(), window, cx) {
            if matches!(then, Then::NewPage | Then::NewGrid) {
                (self.path, self.when) = (None, None);
            }
            self.act(then, window, cx);
        }
        cx.notify();
    }

    fn load(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading {
            return;
        }
        self.reading = true;
        let (said, heard) = flume::bounded(1);
        let from = path.clone();
        // Deep files need more room than a thread usually has.
        let _ = std::thread::Builder::new().stack_size(32 << 20).spawn(move || drop(said.send((when(&from), read(&from)))));
        cx.spawn_in(window, async move |this, cx| {
            let done = heard.recv_async().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.reading = false;
                match done {
                    Ok((when, Ok(read))) => {
                        // An old one is saved beside itself, as a new kind of file.
                        this.path = Some(path);
                        this.when = when;
                        this.show(read, window, cx);
                    }
                    Ok((_, Err(e))) => this.say(e.words(), cx),
                    Err(_) => this.say(Failed::Broken.words(), cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn show(&mut self, read: Read, window: &mut Window, cx: &mut Context<Self>) {
        self.open = match read {
            Read::Word(w) => {
                let p = cx.new(|cx| Page::new(*w, cx));
                cx.subscribe_in(&p, window, |this, _, e: &PageEvent, window, cx| match e {
                    PageEvent::Changed => cx.notify(),
                    PageEvent::Say(s) => this.say(*s, cx),
                    PageEvent::Menu(at) => this.menu_at(*at, window, cx),
                })
                .detach();
                Open::Page(p)
            }
            Read::Book(b) => {
                let more = b.pages.iter().any(|p| p.view.more_rows || p.view.more_cols);
                let g = cx.new(|cx| Grid::new(*b, window, cx));
                cx.subscribe_in(&g, window, |this, _, e: &GridEvent, window, cx| match e {
                    GridEvent::Changed => cx.notify(),
                    GridEvent::Say(s) => this.say(*s, cx),
                    GridEvent::Menu(at) => this.menu_at(*at, window, cx),
                })
                .detach();
                cx.observe(&g, |_, _, cx| cx.notify()).detach();
                if more {
                    self.say(t("Tabelul e foarte mare: se văd primele 20.000 de rânduri. Restul rămâne în fișier."), cx);
                }
                Open::Grid(g)
            }
            Read::Deck(d) => {
                let s = cx.new(|cx| Show::new(d, cx));
                cx.observe(&s, |_, _, cx| cx.notify()).detach();
                Open::Deck(s)
            }
        };
        self.finding = false;
        self.back(window, cx);
        cx.notify();
    }

    /// The keys go to the document again.
    fn back(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.open {
            Open::Nothing => self.focus.focus(window, cx),
            Open::Page(p) => p.focus_handle(cx).focus(window, cx),
            Open::Grid(g) => g.focus_handle(cx).focus(window, cx),
            Open::Deck(d) => d.focus_handle(cx).focus(window, cx),
        }
    }

    fn save(&mut self, as_new: bool, over: bool, then: Option<Then>, window: &mut Window, cx: &mut Context<Self>) {
        if let Open::Grid(g) = &self.open
            && !g.clone().update(cx, |g, cx| g.done(window, cx))
        {
            return;
        }
        let here = self.path.clone().filter(|p| !as_new && !OLD.contains(&ending(p).as_str()));
        if let Some(p) = here {
            if !over && self.when.is_some() && when(&p) != self.when && p.exists() {
                self.question = Some(Question::Over(then));
                self.round.focus(window, cx);
                return cx.notify();
            }
            return self.write(p, then, window, cx);
        }
        const PAGE: &[Kind] = &[("Document Word", &["docx"])];
        const GRID: &[Kind] = &[("Tabel Excel", &["xlsx"])];
        const LIST: &[Kind] = &[("Listă CSV", &["csv"])];
        // A file with macros, or a pattern, keeps its kind: another ending would not open.
        const PAGE_M: &[Kind] = &[("Document Word", &["docm"])];
        const PAGE_T: &[Kind] = &[("Document Word", &["dotx"])];
        const GRID_M: &[Kind] = &[("Tabel Excel", &["xlsm"])];
        let end = self.path.as_deref().map(ending).unwrap_or_default();
        let kinds = match &self.open {
            Open::Page(_) if end == "docm" => PAGE_M,
            Open::Page(_) if end == "dotx" => PAGE_T,
            Open::Page(_) => PAGE,
            Open::Grid(g) if g.read(cx).book.is_csv() => LIST,
            Open::Grid(_) if end == "xlsm" => GRID_M,
            Open::Grid(_) => GRID,
            _ => return,
        };
        let stem = self.path.as_ref().and_then(|p| p.file_stem()).map_or_else(|| t("Document nou").into(), |s| s.to_string_lossy().into_owned());
        let asked = files::save(Ask { kinds, dir: self.path.as_ref().and_then(|p| p.parent()).map(Path::to_owned), name: format!("{stem}.{}", kinds[0].1[0]), ..Ask::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(to) = asked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| this.write(to, then, window, cx));
        })
        .detach();
    }

    fn write(&mut self, to: PathBuf, then: Option<Then>, window: &mut Window, cx: &mut Context<Self>) {
        let bytes = match &self.open {
            Open::Page(p) => p.clone().update(cx, |p, _| p.word.bytes()),
            Open::Grid(g) => g.clone().update(cx, |g, _| g.book.bytes()),
            _ => return,
        };
        let done = bytes.and_then(|b| pack::write_file(&to, &b).map(|()| b));
        match done {
            Ok(b) => {
                match &self.open {
                    Open::Page(p) => p.clone().update(cx, |p, _| p.word.saved(b)),
                    Open::Grid(g) => g.clone().update(cx, |g, _| g.book.saved(b)),
                    _ => {}
                }
                self.when = when(&to);
                self.path = Some(to);
                match then {
                    Some(then) => {
                        if matches!(then, Then::NewPage | Then::NewGrid) {
                            (self.path, self.when) = (None, None);
                        }
                        self.act(then, window, cx);
                    }
                    None => self.say(t("Salvat."), cx),
                }
            }
            Err(e) => self.say(e.words(), cx),
        }
        cx.notify();
    }

    fn ask_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const KINDS: &[Kind] = &[("Documente", ENDINGS), ("Word", WORDS), ("Excel", &["xlsx", "xlsm", "xls", "xlsb", "ods", "csv", "tsv"]), ("PowerPoint", DECKS)];
        let asked = files::open(Ask { kinds: KINDS, ..Ask::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(p) = asked.await.and_then(|p| p.into_iter().next()) else { return };
            let _ = this.update_in(cx, |this, window, cx| this.want(Then::Open(p), window, cx));
        })
        .detach();
    }

    // ---- Looking for ----

    fn start_finding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.open, Open::Nothing) {
            return;
        }
        self.finding = true;
        self.find.update(cx, |i, cx| i.select_all_text(cx));
        self.find.focus_handle(cx).focus(window, cx);
        self.look(window, cx);
    }

    fn stop_finding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = false;
        self.set_find(String::new(), cx);
        self.back(window, cx);
        cx.notify();
    }

    fn set_find(&mut self, what: String, cx: &mut Context<Self>) {
        macro_rules! set {
            ($e:expr) => {
                $e.clone().update(cx, |v, cx| {
                    v.find = what;
                    v.look();
                    cx.notify();
                })
            };
        }
        match &self.open {
            Open::Nothing => {}
            Open::Page(p) => set!(p),
            Open::Grid(g) => set!(g),
            Open::Deck(d) => set!(d),
        }
        self.found = None;
    }

    fn look(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.set_find(self.find.read(cx).text().trim().to_owned(), cx);
        cx.notify();
    }

    fn next(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.found = match &self.open {
            Open::Nothing => None,
            Open::Page(p) => p.clone().update(cx, |p, cx| p.next(back, cx)),
            Open::Grid(g) => g.clone().update(cx, |g, cx| g.next(back, cx)),
            Open::Deck(d) => d.clone().update(cx, |d, cx| d.next(back, window, cx)),
        };
        cx.notify();
    }

    fn count(&self, cx: &App) -> usize {
        match &self.open {
            Open::Nothing => 0,
            Open::Page(p) => p.read(cx).found.len(),
            Open::Grid(g) => g.read(cx).found.len(),
            Open::Deck(d) => d.read(cx).found.len(),
        }
    }

    // ---- Keys and menus ----

    fn undo(&mut self, forward: bool, cx: &mut Context<Self>) {
        match &self.open {
            Open::Page(p) => p.clone().update(cx, |p, cx| p.undo(forward, cx)),
            Open::Grid(g) => g.clone().update(cx, |g, cx| g.undo(forward, cx)),
            _ => {}
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if self.question.is_some() {
            match key {
                "escape" => self.leave(window, cx),
                "enter" if self.round.is_focused(window) => self.answer(true, window, cx),
                "tab" if m.shift => keynav::prev(window, cx),
                "tab" => keynav::next(window, cx),
                _ => {}
            }
            return;
        }
        match key {
            "s" if m.control && m.shift => self.save(true, false, None, window, cx),
            "s" if m.control => self.save(false, false, None, window, cx),
            "o" if m.control => self.ask_open(window, cx),
            "f" if m.control => self.start_finding(window, cx),
            "f3" => self.next(m.shift, window, cx),
            "escape" if self.finding => self.stop_finding(window, cx),
            "tab" if m.shift => keynav::prev(window, cx),
            "tab" => keynav::next(window, cx),
            _ => {}
        }
    }

    fn menu_at(&mut self, at: Point<Pixels>, _: &mut Window, cx: &mut Context<Self>) {
        self.menu = Some(menu::Menu::new(at, self.items(cx)));
        cx.notify();
    }

    fn items(&self, cx: &App) -> Vec<menu::Item<Self>> {
        use menu::Item;
        let mut all = vec![];
        macro_rules! on {
            ($text:expr, $icon:expr, $keys:expr, $what:ident, $v:ident, $cx:ident, $do:expr) => {
                Item::new($text, |this: &mut Self, window, cx| {
                    if let Open::$what(v) = &this.open {
                        v.clone().update(cx, |$v, $cx| $do);
                    }
                    this.back(window, cx);
                })
                .icon($icon)
                .keys($keys)
            };
        }
        match &self.open {
            Open::Page(p) => {
                if p.read(cx).has_chosen() {
                    all.push(on!(t("Taie"), Icon::Cut, "Ctrl+X", Page, p, cx, p.cut(cx)));
                    all.push(on!(t("Copiază"), Icon::Copy, "Ctrl+C", Page, p, cx, p.copy(cx)));
                }
                all.push(on!(t("Lipește"), Icon::Paste, "Ctrl+V", Page, p, cx, p.paste(cx)));
                all.push(on!(t("Alege tot"), Icon::Check, "Ctrl+A", Page, p, cx, p.all(cx)));
                all.push(Item::line());
            }
            Open::Grid(_) => {
                all.push(on!(t("Copiază"), Icon::Copy, "Ctrl+C", Grid, g, cx, g.copy(cx)));
                all.push(on!(t("Lipește"), Icon::Paste, "Ctrl+V", Grid, g, cx, g.paste(cx)));
                all.push(on!(t("Golește"), Icon::Trash, "Del", Grid, g, cx, g.clear(cx)));
                all.push(Item::line());
            }
            Open::Deck(_) => {
                all.push(Item::new(t("Pe tot ecranul"), |this: &mut Self, window, cx| this.present(window, cx)).icon(Icon::Open).keys("F5"));
                all.push(Item::line());
            }
            Open::Nothing => {}
        }
        if matches!(self.open, Open::Page(_) | Open::Grid(_)) {
            all.push(Item::new(t("Anulează ultima schimbare"), |this: &mut Self, _, cx| this.undo(false, cx)).icon(Icon::Undo).keys("Ctrl+Z"));
            all.push(Item::new(t("Salvează"), |this: &mut Self, window, cx| this.save(false, false, None, window, cx)).icon(Icon::Save).keys("Ctrl+S"));
            all.push(Item::new(t("Salvează ca…"), |this: &mut Self, window, cx| this.save(true, false, None, window, cx)).icon(Icon::Save).keys("Ctrl+Shift+S"));
            all.push(Item::line());
        }
        if let Some(p) = &self.path {
            all.extend(menu::file_items(p, |this: &mut Self, text, cx| this.say(text, cx)));
            all.push(Item::line());
        }
        all.push(Item::new(t("Deschide…"), |this: &mut Self, window, cx| this.ask_open(window, cx)).icon(Icon::Open).keys("Ctrl+O"));
        all.push(Item::new(t("Document nou"), |this: &mut Self, window, cx| this.want(Then::NewPage, window, cx)).icon(Icon::KfDocuments));
        all.push(Item::new(t("Tabel nou"), |this: &mut Self, window, cx| this.want(Then::NewGrid, window, cx)).icon(Icon::ViewList));
        all
    }

    fn present(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Open::Deck(d) = &self.open {
            d.clone().update(cx, |d, cx| d.present(window, cx));
        }
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.question = None;
        self.back(window, cx);
        cx.notify();
    }

    fn answer(&mut self, yes: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(q) = self.question.take() else { return };
        self.back(window, cx);
        cx.notify();
        match q {
            Question::Save(then) if yes => self.save(false, false, Some(then), window, cx),
            Question::Save(then) => {
                if matches!(then, Then::NewPage | Then::NewGrid) {
                    (self.path, self.when) = (None, None);
                }
                self.act(then, window, cx);
            }
            Question::Over(then) if yes => self.save(false, true, then, window, cx),
            Question::Over(_) => {}
        }
    }

    // ---- Drawing ----

    fn tool(id: &'static str, icon: Icon, text: &'static str, cx: &Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> IconButton {
        IconButton::new(id, icon, text).tooltip(move |_, cx| cx.new(|_| comun::Hint(text.into())).into()).on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
    }

    /// Bold, italic and underlined, for what is chosen.
    fn marks(&self, cx: &Context<Self>) -> Option<AnyElement> {
        use arke_ui::a11y::A11yExt as _;
        let Open::Page(p) = &self.open else { return None };
        let one = |id: &'static str, letter: &'static str, name: &'static str, mark: Mark| {
            let on = p.read(cx).is_marked(mark);
            let page = p.clone();
            div()
                .id(id)
                .a11y_toggle(name, on)
                .size(theme::h_ctl())
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::r_8())
                .when(on, |d| d.bg(theme::wash_strong()))
                .hover(|s| s.bg(theme::wash()))
                .tooltip(move |_, cx| cx.new(|_| comun::Hint(name.into())).into())
                .map(|d| match mark {
                    Mark::Bold => d.font_weight(FontWeight::BOLD),
                    Mark::Italic => d.italic(),
                    Mark::Underline => d.underline(),
                })
                // The choice stays while the button is pressed.
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(move |_, window, cx| page.update(cx, |p, cx| {
                    p.mark(mark, cx);
                    p.focus_handle(cx).focus(window, cx);
                }))
                .child(letter)
        };
        Some(div().flex().gap(theme::s_2()).child(one("bold", "B", t("Îngroșat (Ctrl+B)"), Mark::Bold)).child(one("italic", "I", t("Înclinat (Ctrl+I)"), Mark::Italic)).child(one("under", "U", t("Subliniat (Ctrl+U)"), Mark::Underline)).into_any_element())
    }

    fn top(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let name = match (&self.path, &self.open) {
            (_, Open::Nothing) => TITLE.to_owned(),
            (Some(p), _) => name_of(p),
            (None, _) => t("Document nou").to_owned(),
        };
        let writes = matches!(self.open, Open::Page(_) | Open::Grid(_));
        let changed = self.changed(cx);
        div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .pl(theme::s_16())
            .pr(theme::s_8())
            .gap(theme::s_2())
            .child(
                div().id("drag").h_full().flex_1().min_w_0().flex().items_center().gap(theme::s_8()).caption_area(WindowControlArea::Drag).child(div().font_weight(theme::FW_STRONG).truncate().child(name)).when(changed, |d| d.child(div().flex_none().text_size(theme::fs_12()).text_color(theme::text_muted()).child(t("nesalvat")))),
            )
            .children(self.marks(cx))
            .when(writes, |d| d.child(Self::tool("save", Icon::Save, t("Salvează (Ctrl+S)"), cx, |this, window, cx| this.save(false, false, None, window, cx)).disabled(!changed)))
            .when(matches!(self.open, Open::Deck(_)), |d| d.child(Self::tool("present", Icon::Fullscreen, t("Pe tot ecranul (F5)"), cx, Self::present)))
            .when(!matches!(self.open, Open::Nothing), |d| {
                d.child(Self::tool("find", Icon::Search, t("Caută (Ctrl+F)"), cx, |this, window, cx| if this.finding { this.stop_finding(window, cx) } else { this.start_finding(window, cx) }))
                    .child(Self::tool("open", Icon::Folder, t("Deschide (Ctrl+O)"), cx, Self::ask_open))
                    .child(Self::tool("more", Icon::More, t("Mai multe"), cx, |this, window, cx| {
                        let at = gpui::point(window.viewport_size().width - px(280.), theme::h_bar());
                        this.menu_at(at, window, cx);
                    }))
            })
            .child(comun::caption_buttons(window))
            .into_any_element()
    }

    fn finder(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let n = self.count(cx);
        let words = match (self.find.read(cx).text().trim().is_empty(), n, self.found) {
            (true, ..) => String::new(),
            (_, 0, _) => t("Nu am găsit").into(),
            (_, n, Some(i)) => f("{} din {}", &[&(i + 1), &n]),
            (_, n, None) => n.to_string(),
        };
        div()
            .flex_none()
            .px(theme::s_12())
            .py(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .border_b_1()
            .border_color(theme::line())
            .child(div().w(px(280.)).child(components::field(&self.find, window, cx)))
            .child(div().min_w(px(80.)).text_size(theme::fs_12()).text_color(theme::text_muted()).child(words))
            .child(Self::tool("back", Icon::ArrowLeft, t("Înapoi (Shift+F3)"), cx, |this, window, cx| this.next(true, window, cx)).disabled(n == 0))
            .child(Self::tool("next", Icon::ArrowRight, t("Înainte (F3)"), cx, |this, window, cx| this.next(false, window, cx)).disabled(n == 0))
            .child(div().flex_1())
            .child(Self::tool("done", Icon::Close, t("Închide căutarea"), cx, Self::stop_finding))
            .into_any_element()
    }

    fn nothing(&self, cx: &Context<Self>) -> AnyElement {
        let base = div().size_full().flex().flex_col().items_center().justify_center().gap(theme::s_12());
        if self.reading {
            return base.text_color(theme::text_muted()).child(t("Deschid fișierul…")).into_any_element();
        }
        base.child(svg().path(Icon::KfDocuments.path()).size(px(40.)).text_color(theme::text_subtle()))
            .child(theme::type_page_section(div()).child(t("Trage aici un document")))
            .child(div().text_color(theme::text_muted()).child(t("Word, Excel, CSV și PowerPoint")))
            .child(
                div()
                    .pt(theme::s_8())
                    .flex()
                    .gap(theme::s_8())
                    .child(Button::new("open-one", t("Deschide")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.ask_open(window, cx))))
                    .child(Button::new("new-page", t("Document nou")).on_click(cx.listener(|this, _, window, cx| this.want(Then::NewPage, window, cx))))
                    .child(Button::new("new-grid", t("Tabel nou")).on_click(cx.listener(|this, _, window, cx| this.want(Then::NewGrid, window, cx)))),
            )
            .into_any_element()
    }

    fn asked(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let q = self.question.as_ref()?;
        let (title, message, no, yes, danger) = match q {
            Question::Save(_) => (t("Salvezi ce ai schimbat?"), t("Dacă nu salvezi, se pierde ce ai schimbat."), t("Nu salva"), t("Salvează"), false),
            Question::Over(_) => (t("Fișierul s-a schimbat între timp"), t("L-a schimbat alt program. Dacă salvezi, rămâne varianta ta."), t("Renunță"), t("Salvează a mea"), true),
        };
        let leave = cx.listener(|this, _: &MouseDownEvent, window, cx| this.leave(window, cx));
        Some(
            Dialog::new("ask", title)
                .alert(true)
                .focus_scope(&self.round)
                .message(message)
                .on_dismiss(leave)
                .buttons(
                    DialogButtons::new(Button::new("no", no).key_stop().on_click(cx.listener(|this, _, window, cx| this.answer(false, window, cx))), Button::new("yes", yes).key_stop().on_click(cx.listener(|this, _, window, cx| this.answer(true, window, cx)))).danger(danger),
                )
                .into_any_element(),
        )
    }

    fn foot(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let words: SharedString = match &self.open {
            Open::Grid(g) => {
                let g = g.read(cx);
                match g.sums() {
                    Some(s) => s,
                    None if !g.book.pages[g.page].waiting.is_empty() => t("Celulele cu … se calculează când deschizi fișierul în Excel.").into(),
                    None => return None,
                }
            }
            _ => return None,
        };
        Some(div().flex_none().h(px(32.)).px(theme::s_16()).flex().items_center().justify_end().border_t_1().border_color(theme::line()).text_size(theme::fs_12()).text_color(theme::text_muted()).child(words).into_any_element())
    }
}

impl Render for Documents {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let alone = matches!(&self.open, Open::Deck(d) if d.read(cx).alone.is_some());
        let body = match &self.open {
            Open::Nothing => self.nothing(cx),
            Open::Page(p) => p.clone().into_any_element(),
            Open::Grid(g) => g.clone().into_any_element(),
            Open::Deck(d) => d.clone().into_any_element(),
        };
        let base = div().id("root").track_focus(&self.focus).size_full().relative().flex().flex_col().ui_font().text_size(theme::fs_14()).text_color(theme::text()).bg(theme::frame());
        if alone {
            return base.child(body);
        }
        base.capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
            menu::key(this, |t| &mut t.menu, &e.keystroke.key, window, cx);
        }))
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
        .on_mouse_down(menu::BUTTON, menu::opens(cx, |t| &mut t.menu, |this, _, cx| this.items(cx)))
        .on_drop(cx.listener(|this, p: &ExternalPaths, window, cx| {
            if let Some(p) = p.paths().first() {
                this.want(Then::Open(p.clone()), window, cx);
            }
        }))
        .child(self.top(window, cx))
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
                .when(self.finding, |d| d.child(self.finder(window, cx)))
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
        .children(self.asked(cx))
        .children(menu::draw(self.menu.as_ref(), |t| &mut t.menu, window, cx))
        .children(chrome::resize_frame(window))
    }
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &[], folder: "Documente", file: "documente.exe", about: "Arată fișiere Word, Excel și PowerPoint și schimbă lucruri simple în ele", opens: Some(comun::install::Opens { kind: "Document", extensions: ENDINGS }) };
    if me.started_for_setup() {
        return;
    }
    let open = std::env::args_os().nth(1).map(PathBuf::from).map(|p| std::path::absolute(&p).unwrap_or(p));
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        components::dialog::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(1080.), px(820.)), size(px(620.), px(440.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Documents::new(open, window, cx))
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
