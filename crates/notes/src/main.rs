//! Notes: notes that save themselves, each a plain `.txt` in Documents\Notițe. Opened on
//! another text file it is a simple editor, which saves only when asked.
#![windows_subsystem = "windows"]


use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::{self, Button, ButtonVariant, Dialog, DialogButtons, IconButton};
use arke_ui::keynav;
use arke_ui::motion;
use arke_ui::text_input::{self, EditCommand, InputEvent, TextInput};
use arke_ui::theme::{self, UiFont as _};
use comun::menu;
use gpui::{AnyElement, App, Context, Entity, ExternalPaths, Focusable as _, KeyDownEvent, SharedString, Window, WindowControlArea, div, prelude::*, px, size, svg};
use smooth_platform::util;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use notite::editor::{Editor, EditorEvent};
use notite::store::{Form, Note, Opened};
use notite::{SIZE, doc, store};

const TITLE: &str = "Notes";
const ID: &str = "NotiteleMele";
const KEY: &str = r"Software\NotiteleMele";
/// The letters' size until it is changed.
const SIDE: f32 = 280.;
/// Saved this long after the last key.
const REST: Duration = Duration::from_millis(700);
const EXTENSIONS: &[&str] = &["txt", "md", "log", "ini", "cfg", "conf", "csv", "json", "xml", "yml", "yaml", "toml", "srt"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    Delete,
    /// Closing with something unsaved.
    Close,
    /// The file was changed elsewhere since it was opened.
    Overwrite { close: bool },
}

/// A text file from anywhere, saved only when asked.
struct File {
    path: PathBuf,
    form: Form,
    when: Option<SystemTime>,
    /// Why it is not shown.
    trouble: Option<&'static str>,
}

struct Notes {
    menu: Option<menu::Menu<Self>>,
    dir: PathBuf,
    editor: Entity<Editor>,
    search: Entity<TextInput>,
    notes: Vec<Note>,
    /// The one being written; `None`: a new one, with no file yet.
    current: Option<PathBuf>,
    /// Its name was taken from its title, so it follows it.
    named: bool,
    file: Option<File>,
    dirty: bool,
    turn: usize,
    ask: Option<Ask>,
    note: Option<SharedString>,
    note_at: usize,
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Documents, wherever the user keeps it.
fn folder() -> PathBuf {
    let shell = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders";
    let documents = util::reg_text(HKEY_CURRENT_USER, shell, "Personal").map(PathBuf::from).filter(|p| p.is_dir());
    documents.or_else(|| Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join("Documents"))).map(|d| comun::disk::ours(&d, "Notițe")).unwrap_or_default()
}

impl Notes {
    fn new(open: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dir = std::env::var_os("NOTITE_FOLDER").map_or_else(folder, PathBuf::from);
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        #[expect(clippy::cast_precision_loss, reason = "a small number")]
        let letters = util::reg_u32(HKEY_CURRENT_USER, KEY, "Marime").map_or(SIZE, |s| (s as f32).clamp(10., 40.));
        let editor = cx.new(|cx| Editor::new(letters, window, cx));
        let open = open.map(|p| std::path::absolute(&p).unwrap_or(p));
        let outside = open.as_ref().is_some_and(|p| p.parent() != Some(&dir));
        let search = cx.new(|cx| TextInput::new(if outside { comun::t("Caută în text") } else { comun::t("Caută") }, cx).key_stop());
        cx.subscribe_in(&editor, window, |this, _, e: &EditorEvent, _, cx| match e {
            EditorEvent::Changed => this.changed(cx),
            EditorEvent::Resized => {
                let size = this.editor.read(cx).size;
                let _ = util::reg_set_u32(HKEY_CURRENT_USER, KEY, "Marime", size as u32);
            }
        })
        .detach();
        cx.subscribe_in(&search, window, |this, search, e: &InputEvent, window, cx| match e {
            InputEvent::Changed => {
                let what = search.read(cx).text().to_owned();
                this.editor.update(cx, |e, cx| e.look_for(&what, cx));
                cx.notify();
            }
            InputEvent::Confirm => {
                let what = search.read(cx).text().to_owned();
                // Enter opens the first note found, then goes from place to place in it.
                if this.file.is_none() && this.editor.read(cx).found.is_empty() {
                    if let Some(p) = this.shown(cx).first().map(|n| n.path.clone()) {
                        this.select(Some(p), window, cx);
                        this.editor.update(cx, |e, cx| e.look_for(&what, cx));
                    }
                }
                this.editor.update(cx, |e, cx| e.next_found(window.modifiers().shift, cx));
            }
            InputEvent::Cancel => this.clear_search(window, cx),
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh(cx);
            } else if this.file.is_none() {
                this.save_note(cx);
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            if this.file.is_none() && this.dirty {
                let text = this.editor.read(cx).doc.text().to_owned();
                this.write_note(&text);
            }
        })
        .detach();
        let me = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            me.update(cx, |this, cx| {
                if this.file.is_none() {
                    this.save_note(cx);
                } else if this.dirty {
                    this.ask = Some(Ask::Close);
                    cx.notify();
                    return false;
                }
                true
            })
            .unwrap_or(true)
        });
        let mut this = Self { dir, editor, search, notes: vec![], current: None, named: true, file: None, dirty: false, turn: 0, ask: None, note: None, note_at: 0, menu: None };
        match open.filter(|_| outside) {
            Some(path) => this.open_file(path, false, window, cx),
            None => {
                this.notes = store::notes(&this.dir);
                let first = open_in(&this.notes, std::env::args_os().nth(1)).or_else(|| this.notes.first().map(|n| n.path.clone()));
                this.select(first, window, cx);
            }
        }
        this.editor.focus_handle(cx).focus(window, cx);
        this
    }

    fn open_file(&mut self, path: PathBuf, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut file = File { path, form: Form::default(), when: None, trouble: None };
        let mut text = String::new();
        match store::open(&file.path) {
            Opened::Text(t, form, when) => {
                text = t;
                (file.form, file.when) = (form, when);
            }
            Opened::TooLarge => file.trouble = Some(comun::t("Fișierul e prea mare pentru notițe.")),
            Opened::NotText => file.trouble = Some(comun::t("Fișierul ăsta nu e text.")),
            Opened::Missing => file.trouble = Some(comun::t("Nu găsesc fișierul ăsta.")),
        }
        let mono = !file.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("md"));
        self.editor.update(cx, |e, cx| e.open(text, false, mono, "", keep, cx));
        window.set_window_title(&format!("{} · {TITLE}", file_name(&file.path)));
        self.dirty = false;
        self.file = Some(file);
        cx.notify();
    }

    /// Goes to a note, or to a new one.
    fn select(&mut self, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.save_note(cx);
        let note = path.and_then(|p| self.notes.iter().find(|n| n.path == p).cloned());
        self.named = note.as_ref().is_none_or(|n| store::named_after(&n.path, &n.text));
        self.current = note.as_ref().map(|n| n.path.clone());
        let text = note.map(|n| n.text).unwrap_or_default();
        let what = self.search.read(cx).text().to_owned();
        self.editor.update(cx, |e, cx| {
            e.open(text, true, false, comun::t("Scrie ceva…"), false, cx);
            e.look_for(&what, cx);
        });
        self.dirty = false;
        if !self.search.focus_handle(cx).is_focused(window) {
            self.editor.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_text("", cx));
        self.editor.focus_handle(cx).focus(window, cx);
        self.select(None, window, cx);
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_text("", cx));
        self.editor.update(cx, |e, cx| e.look_for("", cx));
        self.editor.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        let what = self.search.read(cx).text().to_owned();
        if !what.is_empty() {
            self.editor.update(cx, |e, cx| e.look_for(&what, cx));
        }
        if self.file.is_none() {
            self.turn += 1;
            let turn = self.turn;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REST).await;
                let _ = this.update(cx, |this, cx| {
                    if this.turn == turn {
                        this.save_note(cx);
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn save_note(&mut self, cx: &mut Context<Self>) {
        if self.file.is_some() || !self.dirty {
            return;
        }
        let text = self.editor.read(cx).doc.text().to_owned();
        if let Some(say) = self.write_note(&text) {
            self.say(say, cx);
        }
        cx.notify();
    }

    /// Writes the note under way; says what the user should know, if anything.
    fn write_note(&mut self, text: &str) -> Option<&'static str> {
        let old = self.current.as_ref().and_then(|p| self.notes.iter().position(|n| n.path == *p));
        if old.is_none() && text.trim().is_empty() {
            self.dirty = false;
            return None;
        }
        if std::fs::create_dir_all(&self.dir).is_err() {
            return Some(comun::t("Nu pot scrie în Documente, deci n-am salvat."));
        }
        let mut say = None;
        let mut form = old.map_or_else(Form::default, |i| self.notes[i].form);
        let mut path = old.map(|i| self.notes[i].path.clone());
        // Changed by another program meanwhile: both stay, ours beside it.
        if let Some(i) = old
            && let Some(now) = store::changed(&self.notes[i].path)
            && Some(now) != self.notes[i].when
        {
            if let Opened::Text(theirs, f, when) = store::open(&self.notes[i].path) {
                if theirs != text {
                    say = Some(comun::t("Notița s-a schimbat și în alt program. Am păstrat amândouă variantele."));
                    path = None;
                }
                (self.notes[i].text, self.notes[i].form, self.notes[i].when) = (theirs, f, when);
            }
            form = Form::default();
        }
        let wanted = store::file_stem(text);
        let fresh = path.is_none();
        let mut to = path.unwrap_or_else(|| store::free(&self.dir, &wanted));
        if comun::disk::replace(&to, &store::encode(text, form)).is_err() {
            return Some(comun::t("N-am putut salva notița. Mai încerc când scrii."));
        }
        if !fresh && self.named && !store::named_after(&to, text) {
            let new = store::free(&self.dir, &wanted);
            if std::fs::rename(&to, &new).is_ok() {
                to = new;
            }
        }
        let note = Note { when: store::changed(&to), path: to.clone(), text: text.to_owned(), form };
        match old.filter(|_| !fresh) {
            Some(i) => self.notes[i] = note,
            None => self.notes.push(note),
        }
        store::sort(&mut self.notes);
        self.current = Some(to);
        self.dirty = false;
        say
    }

    /// What was changed by other programs while this one was behind.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = &self.file {
            if !self.dirty && f.trouble.is_none() && store::changed(&f.path).is_some_and(|w| Some(w) != f.when) {
                let path = f.path.clone();
                if let Opened::Text(text, form, when) = store::open(&path) {
                    let mono = !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("md"));
                    self.editor.update(cx, |e, cx| e.open(text, false, mono, "", true, cx));
                    self.file = Some(File { path, form, when, trouble: None });
                    cx.notify();
                }
            }
            return;
        }
        if self.dirty {
            return;
        }
        let now = store::notes(&self.dir);
        let same = now.len() == self.notes.len() && now.iter().zip(&self.notes).all(|(a, b)| a.path == b.path && a.when == b.when);
        if same {
            return;
        }
        self.notes = now;
        if let Some(p) = self.current.clone() {
            match self.notes.iter().find(|n| n.path == p) {
                Some(n) if n.text != self.editor.read(cx).doc.text() => {
                    let text = n.text.clone();
                    self.editor.update(cx, |e, cx| e.open(text, true, false, comun::t("Scrie ceva…"), true, cx));
                }
                Some(_) => {}
                // Gone from the folder: what is on the screen stays until something else is opened.
                None => self.current = None,
            }
        }
        cx.notify();
    }

    /// Ctrl+S on a file. `true`: it is written.
    fn save_file(&mut self, over: bool, close: bool, cx: &mut Context<Self>) -> bool {
        let text = self.editor.read(cx).doc.text().to_owned();
        let Some(f) = &mut self.file else { return false };
        if f.trouble.is_some() {
            return false;
        }
        if !over && store::changed(&f.path).is_some_and(|w| Some(w) != f.when) {
            self.ask = Some(Ask::Overwrite { close });
            cx.notify();
            return false;
        }
        if comun::disk::replace(&f.path, &store::encode(&text, f.form)).is_err() {
            self.say(comun::t("N-am putut salva. Poate fișierul e doar de citit sau e deschis în alt program."), cx);
            return false;
        }
        f.when = store::changed(&f.path);
        self.dirty = false;
        self.say(comun::t("Am salvat."), cx);
        true
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask = None;
        self.dirty = false;
        if let Some(p) = self.current.clone() {
            // The shell's file work wants a thread of its own kind.
            let at = p.clone();
            let done = std::thread::spawn(move || comun::disk::recycle(&at).is_ok()).join().unwrap_or(false);
            if !done {
                self.say(comun::t("Notița a rămas la locul ei."), cx);
                return;
            }
            let i = self.notes.iter().position(|n| n.path == p).unwrap_or(0);
            self.notes.retain(|n| n.path != p);
            let next = self.notes.get(i).or(self.notes.last()).map(|n| n.path.clone());
            self.current = None;
            self.select(next, window, cx);
            self.say(comun::t("Am mutat notița în Coș."), cx);
        } else {
            let first = self.notes.first().map(|n| n.path.clone());
            self.select(first, window, cx);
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

    /// The notes the search leaves.
    fn shown(&self, cx: &App) -> Vec<Note> {
        let what = self.search.read(cx).text().trim().to_owned();
        self.notes.iter().filter(|n| what.is_empty() || !doc::find(&n.text, &what).is_empty()).cloned().collect()
    }

    /// The menu of a note in the list, or of the empty place below them.
    fn items(&self, of: Option<&Note>) -> Vec<menu::Item<Self>> {
        use menu::Item;
        if self.ask.is_some() {
            return vec![];
        }
        let mut all = vec![];
        if let Some(n) = of {
            let (text, path) = (n.text.clone(), n.path.clone());
            all.push(
                Item::new(comun::t("Copiază textul"), move |this: &mut Self, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                    this.say(comun::t("Am copiat textul."), cx);
                })
                .icon(Icon::Copy),
            );
            all.extend(menu::file_items(&n.path, |this: &mut Self, text, cx| this.say(text, cx)));
            all.push(Item::line());
            all.push(
                Item::new(comun::t("Mută în Coș"), move |this: &mut Self, window, cx| {
                    if this.current.as_ref() != Some(&path) {
                        this.select(Some(path.clone()), window, cx);
                    }
                    this.ask = Some(Ask::Delete);
                    cx.notify();
                })
                .icon(Icon::Trash)
                .danger(),
            );
            all.push(Item::line());
        }
        all.push(Item::new(comun::t("Notiță nouă"), |this: &mut Self, window, cx| this.new_note(window, cx)).icon(Icon::Plus).keys("Ctrl+N"));
        all
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if self.ask.is_some() {
            match key {
                "escape" => self.ask = None,
                "tab" if m.shift => keynav::prev(window, cx),
                "tab" => keynav::next(window, cx),
                _ => {}
            }
            cx.notify();
            return;
        }
        if key == "f3" {
            self.editor.update(cx, |e, cx| e.next_found(m.shift, cx));
            return;
        }
        if !m.control || m.alt {
            return;
        }
        match key {
            "f" => {
                self.search.update(cx, |s, cx| s.select_all_text(cx));
                self.search.focus_handle(cx).focus(window, cx);
            }
            "s" if self.file.is_some() => {
                self.save_file(false, false, cx);
            }
            "s" => {
                self.save_note(cx);
                self.say(comun::t("Notițele se salvează singure."), cx);
            }
            "n" if self.file.is_none() => self.new_note(window, cx),
            "l" if self.file.is_none() => self.editor.update(cx, |e, cx| e.list(cx)),
            _ => {}
        }
    }

    fn tool(id: &'static str, icon: Icon, label: &'static str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> IconButton {
        IconButton::new(id, icon, label).tooltip(move |_, cx| cx.new(|_| comun::Hint(label.into())).into()).on_click(cx.listener(move |this, _, window, cx| {
            this.editor.focus_handle(cx).focus(window, cx);
            act(this, window, cx);
        }))
    }

    fn search_box(&self, window: &Window, cx: &App) -> gpui::Div {
        components::search_frame(self.search.focus_handle(cx).is_focused(window), !self.search.read(cx).text().is_empty())
            .child(svg().path(Icon::Search.path()).flex_none().size(theme::icon()).text_color(theme::text_subtle()))
            .child(div().flex_1().min_w_0().child(self.search.clone()))
    }

    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self.file.as_ref().map_or_else(|| TITLE.to_owned(), |f| file_name(&f.path));
        let bar = div().h(theme::h_bar()).flex_none().flex().items_center().gap(theme::s_2()).pl(theme::s_16()).pr(theme::s_8()).child(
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
                .when(self.file.is_some() && self.dirty, |d| d.child(div().flex_none().text_size(theme::fs_12()).text_color(theme::text_subtle()).child("nesalvat"))),
        );
        let bar = if self.file.is_some() {
            bar.when(self.dirty, |d| {
                d.child(div().pr(theme::s_8()).child(Button::new("save", comun::t("Salvează")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| {
                    this.save_file(false, false, cx);
                    this.editor.focus_handle(cx).focus(window, cx);
                }))))
            })
            .child(self.search_box(window, cx).w(theme::scaled_px(220.)).flex_shrink_1())
        } else {
            bar.child(Self::tool("new", Icon::Plus, comun::t("Notiță nouă (Ctrl+N)"), cx, Self::new_note))
                .child(Self::tool("list", Icon::Check, comun::t("Listă de bifat (Ctrl+L)"), cx, |this, _, cx| this.editor.update(cx, |e, cx| e.list(cx))))
                .child(Self::tool("folder", Icon::Folder, comun::t("Arată în folder"), cx, |this, _, cx| {
                    this.save_note(cx);
                    match &this.current {
                        Some(p) => util::reveal(&p.to_string_lossy()),
                        None => {
                            let _ = std::fs::create_dir_all(&this.dir);
                            util::run(&this.dir.to_string_lossy(), "", false);
                        }
                    }
                }))
                .child(Self::tool("delete", Icon::Trash, comun::t("Mută în Coș"), cx, |this, _, cx| {
                    if this.current.is_some() || !this.editor.read(cx).doc.text().is_empty() {
                        this.ask = Some(Ask::Delete);
                        cx.notify();
                    }
                }))
        };
        bar.child(div().flex_none().w_px().h(theme::s_16()).mx(theme::s_8()).bg(theme::line())).child(comun::caption_buttons(window))
    }

    fn side(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let searching = !self.search.read(cx).text().trim().is_empty();
        let row = |id: usize, title: &str, detail: String, on: bool| {
            div()
                .id(("note", id))
                .a11y_toggle(title.to_owned(), on)
                .px(theme::s_12())
                .py(theme::s_8())
                .rounded(theme::r_8())
                .cursor_pointer()
                .when(on, |d| d.bg(theme::wash_strong()))
                .when(!on, |d| d.hover(|s| s.bg(theme::wash())))
                .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(theme::FW_STRONG).child(title.to_owned()))
                .child(theme::type_detail(div()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(detail))
        };
        let mut rows: Vec<AnyElement> = vec![];
        if self.current.is_none() && !searching {
            let text = self.editor.read(cx).doc.text().to_owned();
            let title = store::title(&text);
            rows.push(row(usize::MAX, if title.is_empty() { comun::t("Notiță nouă") } else { title }, comun::t("acum").into(), true).into_any_element());
        }
        let shown = self.shown(cx);
        if searching && shown.is_empty() {
            rows.push(div().p(theme::s_12()).text_color(theme::text_muted()).child(comun::t("N-am găsit nimic.")).into_any_element());
        }
        for (i, n) in shown.into_iter().enumerate() {
            let (title, more) = (store::title(&n.text), store::preview(&n.text));
            let detail = [store::when(n.when), more.chars().take(80).collect()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ");
            let on = self.current.as_ref() == Some(&n.path);
            let (path, own) = (n.path.clone(), n.clone());
            rows.push(
                row(i, if title.is_empty() { comun::t("Notiță goală") } else { title }, detail, on)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.editor.focus_handle(cx).focus(window, cx);
                        if this.current.as_ref() != Some(&path) {
                            this.select(Some(path.clone()), window, cx);
                        }
                    }))
                    .on_mouse_down(menu::BUTTON, menu::opens(cx, |t| &mut t.menu, move |this, _, _| this.items(Some(&own))))
                    .into_any_element(),
            );
        }
        div()
            .w(px(SIDE))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme::line())
            .child(div().p(theme::s_8()).child(self.search_box(window, cx).w_full()))
            .on_mouse_down(menu::BUTTON, menu::opens(cx, |t| &mut t.menu, |this, _, _| this.items(None)))
            .child(div().id("notes").flex_1().min_h_0().overflow_y_scroll().px(theme::s_8()).pb(theme::s_8()).flex().flex_col().gap(theme::s_2()).children(rows))
    }

    fn question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ask = self.ask?;
        let (title, message, no, yes, danger) = match ask {
            Ask::Delete => (comun::t("Muți notița în Coș?"), comun::t("O poți lua înapoi din Coș."), comun::t("Las-o"), comun::t("Mută în Coș"), true),
            Ask::Close => (comun::t("Salvezi ce ai scris?"), comun::t("Dacă nu salvezi, se pierde ce ai schimbat."), comun::t("Nu salva"), comun::t("Salvează"), false),
            Ask::Overwrite { .. } => (comun::t("Fișierul s-a schimbat între timp"), comun::t("L-a schimbat alt program. Dacă salvezi, rămâne varianta ta."), comun::t("Renunță"), comun::t("Salvează a mea"), true),
        };
        let no = Button::new("no", no).key_stop().on_click(cx.listener(move |this, _, window, cx| {
            this.ask = None;
            if ask == Ask::Close {
                this.dirty = false;
                window.remove_window();
                return;
            }
            this.editor.focus_handle(cx).focus(window, cx);
            cx.notify();
        }));
        let yes = Button::new("yes", yes).key_stop().on_click(cx.listener(move |this, _, window, cx| {
            this.ask = None;
            this.editor.focus_handle(cx).focus(window, cx);
            match ask {
                Ask::Delete => this.delete(window, cx),
                Ask::Close => {
                    if this.save_file(false, true, cx) {
                        window.remove_window();
                    }
                }
                Ask::Overwrite { close } => {
                    if this.save_file(true, close, cx) && close {
                        window.remove_window();
                    }
                }
            }
            cx.notify();
        }));
        let e = cx.entity();
        Some(
            Dialog::new("ask", title)
                .alert(true)
                .message(message)
                .on_dismiss(move |_, _, cx| {
                    e.update(cx, |this, cx| {
                        this.ask = None;
                        cx.notify();
                    });
                })
                .buttons(DialogButtons::new(no, yes).danger(danger))
                .into_any_element(),
        )
    }
}

/// The note a path from the command line names.
fn open_in(notes: &[Note], arg: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let asked = std::path::absolute(PathBuf::from(arg?)).ok()?;
    notes.iter().map(|n| &n.path).find(|p| p.as_os_str().eq_ignore_ascii_case(asked.as_os_str())).cloned()
}

impl Render for Notes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let trouble = self.file.as_ref().and_then(|f| f.trouble);
        let body = trouble.map_or_else(|| self.editor.clone().into_any_element(), |t| div().size_full().flex().items_center().justify_center().text_color(theme::text_muted()).child(t).into_any_element());
        let side = self.file.is_none().then(|| self.side(window, cx).into_any_element());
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
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                menu::key(this, |t| &mut t.menu, &e.keystroke.key, window, cx);
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            .on_drop(cx.listener(|_, paths: &ExternalPaths, _, _| {
                // Each file in a window of its own; the note under way stays.
                if let Ok(me) = std::env::current_exe() {
                    for p in paths.paths().iter().take(10) {
                        let _ = std::process::Command::new(&me).arg(p).spawn();
                    }
                }
            }))
            .child(self.top_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .overflow_hidden()
                    .mx(theme::paper_gap())
                    .mb(theme::paper_gap())
                    .bg(theme::paper())
                    .rounded(theme::r_paper())
                    .shadow(theme::elev_2())
                    .children(side)
                    .child(div().flex_1().min_w_0().h_full().when(self.ask.is_some(), |d| d.opacity(0.4)).child(body)),
            )
            .children(self.note.clone().map(|n| {
                div().absolute().bottom(px(28.)).left_0().right_0().flex().justify_center().child(motion::appear(
                    div().px(theme::s_16()).py(theme::s_12()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float()).child(n),
                    ("say", self.note_at),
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
        was: &["Foița - Notițe", "Foița", "Notițele mele"],
        folder: "NotiteleMele",
        file: "notite.exe",
        about: "Notițe care se salvează singure",
        opens: Some(comun::install::Opens { kind: "Text", extensions: EXTENSIONS }),
    };
    if me.started_for_setup() {
        return;
    }
    let open = std::env::args_os().nth(1).map(PathBuf::from);
    if open.is_none() && std::env::var_os("NOTITE_FOLDER").is_none() && comun::show_running(TITLE) {
        return;
    }
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        components::dialog::bind_keys(cx);
        text_input::set_edit_labels(|c| {
            match c {
                EditCommand::Undo => comun::t("Anulează"),
                EditCommand::Cut => comun::t("Taie"),
                EditCommand::Copy => comun::t("Copiază"),
                EditCommand::Paste => comun::t("Lipește"),
                EditCommand::Delete => comun::t("Șterge"),
                EditCommand::SelectAll => comun::t("Alege tot"),
            }
            .into()
        });
        motion::set_system_setting(util::system_look().animations);
        let opened = cx.open_window(comun::options(TITLE, ID, size(px(1020.), px(720.)), size(px(560.), px(360.)), cx), |window, cx| {
            comun::apply_look(window);
            cx.new(|cx| Notes::new(open, window, cx))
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
