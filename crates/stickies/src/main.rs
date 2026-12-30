//! Sticky: small notes that stay on the screen, in Arke's design. Each is a window of its own.
#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::time::Duration;

use arke_ui::a11y::{self, A11yExt as _};
use arke_ui::assets::{Assets, Icon};
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::components::IconButton;
use arke_ui::motion;
use arke_ui::text_input;
use arke_ui::theme::{self, UiFont as _};
use comun::menu;
use gpui::{AnyWindowHandle, App, Bounds, Context, Entity, Focusable as _, Global, KeyDownEvent, Pixels, Rgba, Window, WindowBounds, WindowControlArea, div, point, prelude::*, px, rgb, size};
use notite::editor::{Editor, EditorEvent};
use serde_json::{Value, json};
use smooth_platform::util;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};

const TITLE: &str = "Sticky";
const ID: &str = "Bilet";
const LETTERS: f32 = 14.;
const COLORS: [(&str, u32); 6] = [("Galben", 0xf7d774), ("Verde", 0x9ad9a0), ("Albastru", 0x8fc4f2), ("Roz", 0xf4a6c0), ("Mov", 0xc5a8ee), ("Gri", 0xb8bcc4)];

#[derive(Clone, Debug, PartialEq)]
struct Slip {
    id: u64,
    text: String,
    color: usize,
    pinned: bool,
    /// Put away: it comes back when the program is started again.
    away: bool,
    /// Left, top, width, height.
    place: Option<[f32; 4]>,
}

#[derive(Default)]
struct All {
    slips: Vec<Slip>,
    open: Vec<(u64, AnyWindowHandle)>,
    /// The file could not be read, so it is not written over.
    broken: bool,
    turn: usize,
}
impl Global for All {}

fn file() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(ID).join("biletele.json")
}

fn write(all: &[Slip]) -> String {
    let l: Vec<Value> = all.iter().map(|s| json!({"id": s.id, "text": s.text, "culoare": s.color, "deasupra": s.pinned, "strans": s.away, "loc": s.place})).collect();
    serde_json::to_string_pretty(&json!({"biletele": l})).unwrap_or_default()
}
fn read(text: &str) -> Option<Vec<Slip>> {
    let v: Value = serde_json::from_str(text).ok()?;
    let one = |s: &Value| {
        #[expect(clippy::cast_possible_truncation, reason = "a place on a screen")]
        let place = s["loc"].as_array().and_then(|a| <[f32; 4]>::try_from(a.iter().filter_map(|v| v.as_f64().map(|f| f as f32)).collect::<Vec<_>>()).ok());
        Some(Slip {
            id: s["id"].as_u64()?,
            text: s["text"].as_str()?.to_owned(),
            color: s["culoare"].as_u64().and_then(|c| usize::try_from(c).ok()).unwrap_or(0).min(COLORS.len() - 1),
            pinned: s["deasupra"].as_bool().unwrap_or(false),
            away: s["strans"].as_bool().unwrap_or(false),
            place: place.filter(|p| p.iter().all(|v| v.is_finite())),
        })
    };
    Some(v["biletele"].as_array()?.iter().filter_map(one).collect())
}

/// The slip's paper, readable with the letters of the look in use.
fn paper(color: usize) -> Rgba {
    let c = rgb(COLORS[color.min(COLORS.len() - 1)].1);
    if theme::is_dark() { theme::blend(theme::paper(), c, 0.32) } else { theme::blend(rgb(0xffffff), c, 0.62) }
}

fn save_now(cx: &mut App) {
    let all = cx.global::<All>();
    if all.broken {
        return;
    }
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = comun::disk::replace(&f, write(&all.slips).as_bytes());
}

/// Written once the hand rests.
fn save_soon(cx: &mut App) {
    let all = cx.global_mut::<All>();
    all.turn += 1;
    let turn = all.turn;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(400)).await;
        cx.update(|cx| {
            if cx.global::<All>().turn == turn {
                save_now(cx);
            }
        });
    })
    .detach();
}

fn slip(id: u64, cx: &mut App, change: impl FnOnce(&mut Slip)) {
    if let Some(s) = cx.global_mut::<All>().slips.iter_mut().find(|s| s.id == id) {
        change(s);
        save_soon(cx);
    }
}

fn new_slip(near: Option<Bounds<Pixels>>, color: usize, cx: &mut App) {
    let all = cx.global_mut::<All>();
    let id = all.slips.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    let place = near.map(|b| [f32::from(b.origin.x) + 32., f32::from(b.origin.y) + 32., f32::from(b.size.width), f32::from(b.size.height)]);
    all.slips.push(Slip { id, text: String::new(), color, pinned: false, away: false, place });
    save_soon(cx);
    show(id, cx);
}

fn show(id: u64, cx: &mut App) {
    show_as(id, true, cx);
}

/// `front`: the user asked for it now, so it may take the keys.
fn show_as(id: u64, front: bool, cx: &mut App) {
    let all = cx.global::<All>();
    if let Some((_, w)) = all.open.iter().find(|o| o.0 == id) {
        let _ = w.clone().update(cx, |_, window, _| window.activate_window());
        return;
    }
    let Some(s) = all.slips.iter().find(|s| s.id == id).cloned() else { return };
    let mut o = comun::options(TITLE, ID, size(px(260.), px(260.)), size(px(170.), px(120.)), cx);
    o.focus = front;
    if let Some([x, y, w, h]) = s.place {
        let b = Bounds::new(point(px(x), px(y)), size(px(w.max(170.)), px(h.max(120.))));
        // A screen that was unplugged takes no slip with it.
        if cx.displays().iter().any(|d| d.bounds().contains(&point(b.origin.x + px(60.), b.origin.y + px(16.)))) {
            o.window_bounds = Some(WindowBounds::Windowed(b));
        }
    }
    let opened = cx.open_window(o, |window, cx| {
        comun::apply_look(window);
        cx.new(|cx| View::new(&s, window, cx))
    });
    if let Ok(w) = opened {
        #[cfg(feature = "proba")]
        if cx.global::<All>().open.is_empty() {
            comun::proba::follow(w.into(), cx);
        }
        cx.global_mut::<All>().open.push((id, w.into()));
    }
}

/// All that were left, put away or not; with none, a first one.
fn show_all(cx: &mut App) {
    let ids: Vec<u64> = cx.global::<All>().slips.iter().map(|s| s.id).collect();
    if ids.is_empty() {
        return new_slip(None, 0, cx);
    }
    for id in ids {
        slip(id, cx, |s| s.away = false);
        show(id, cx);
    }
}

/// Those left on the screen, where they were.
fn show_left(cx: &mut App) {
    let ids: Vec<u64> = cx.global::<All>().slips.iter().filter(|s| !s.away).map(|s| s.id).collect();
    for id in ids {
        show_as(id, false, cx);
    }
}

struct View {
    menu: Option<menu::Menu<Self>>,
    id: u64,
    color: usize,
    pinned: bool,
    editor: Entity<Editor>,
}

fn on_top(window: &Window, on: bool) {
    use raw_window_handle::RawWindowHandle;
    if let Ok(RawWindowHandle::Win32(h)) = raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        // SAFETY: a call without pointers on our own window.
        let _ = unsafe { SetWindowPos(HWND(h.hwnd.get() as *mut _), Some(if on { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
    }
}

impl View {
    fn new(s: &Slip, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let id = s.id;
        let editor = cx.new(|cx| {
            let mut e = Editor::new(LETTERS, window, cx);
            e.pad = 14.;
            e.open(s.text.clone(), true, false, comun::t("Scrie aici"), false, cx);
            e
        });
        cx.subscribe(&editor, move |_, e, event: &EditorEvent, cx| {
            if *event == EditorEvent::Changed {
                let text = e.read(cx).doc.text().to_owned();
                slip(id, cx, |s| s.text = text);
            }
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            comun::apply_look(window);
            cx.notify();
        })
        .detach();
        cx.observe_window_bounds(window, move |_, window, cx| {
            if let WindowBounds::Windowed(b) = window.window_bounds() {
                slip(id, cx, |s| s.place = Some([b.origin.x.into(), b.origin.y.into(), b.size.width.into(), b.size.height.into()]));
            }
        })
        .detach();
        window.on_window_should_close(cx, move |_, cx| {
            slip(id, cx, |s| s.away = true);
            cx.global_mut::<All>().open.retain(|o| o.0 != id);
            // An empty one is not worth keeping.
            cx.global_mut::<All>().slips.retain(|s| s.id != id || !s.text.trim().is_empty());
            save_now(cx);
            true
        });
        if s.pinned {
            on_top(window, true);
        }
        editor.read(cx).focus_handle(cx).focus(window, cx);
        Self { id, color: s.color, pinned: s.pinned, editor, menu: None }
    }

    fn add(&self, window: &Window, cx: &mut Context<Self>) {
        let (b, color) = (window.bounds(), self.color);
        cx.defer(move |cx| new_slip(Some(b), color, cx));
    }

    /// Its text goes to the Recycle Bin, so it can be found again.
    fn remove(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (id, text) = (self.id, self.editor.read(cx).doc.text().to_owned());
        if !text.trim().is_empty() {
            let to = comun::disk::free(&std::env::temp_dir(), &format!("Sticky - {}", notite::store::file_stem(&text)), "txt");
            if std::fs::write(&to, text).is_ok() {
                // Not a daemon of the window: the program waits for it before it ends.
                let _ = std::thread::spawn(move || comun::disk::recycle(&to)).join();
            }
        }
        let all = cx.global_mut::<All>();
        all.slips.retain(|s| s.id != id);
        all.open.retain(|o| o.0 != id);
        save_now(cx);
        window.remove_window();
    }

    fn pin(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        let on = self.pinned;
        on_top(window, on);
        slip(self.id, cx, |s| s.pinned = on);
        cx.notify();
    }

    /// Put away; it comes back when the program is started again.
    fn put_away(&self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        slip(id, cx, |s| s.away = true);
        let all = cx.global_mut::<All>();
        all.open.retain(|o| o.0 != id);
        all.slips.retain(|s| s.id != id || !s.text.trim().is_empty());
        save_now(cx);
        window.remove_window();
    }

    /// The menu of the bars; the text has its own.
    fn items(&self) -> Vec<menu::Item<Self>> {
        use menu::Item;
        vec![
            Item::new(comun::t("Alt bilet"), |this: &mut Self, window, cx| this.add(window, cx)).icon(Icon::Plus).keys("Ctrl+N"),
            Item::new(comun::t("Arată-le pe toate"), |_: &mut Self, _, cx| cx.defer(show_all)).icon(Icon::ViewGrid),
            Item::new(comun::t("Ține-l deasupra"), |this: &mut Self, window, cx| this.pin(window, cx)).icon(Icon::Pin).on(self.pinned),
            Item::line(),
            Item::new(comun::t("Strânge"), |this: &mut Self, window, cx| this.put_away(window, cx)).icon(Icon::Close),
            Item::new(comun::t("Aruncă"), |this: &mut Self, window, cx| this.remove(window, cx)).icon(Icon::Trash).danger(),
        ]
    }

    fn key(&self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.control && e.keystroke.key == "n" {
            self.add(window, cx);
            cx.stop_propagation();
        }
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let awake = window.is_window_active();
        let hint = |t: &'static str| move |_: &mut Window, cx: &mut App| gpui::AnyView::from(cx.new(|_| comun::Hint(t.into())));
        let dots = COLORS.iter().enumerate().map(|(i, (name, c))| {
            div().id(*name).a11y_toggle(comun::t(name), i == self.color).p(px(3.)).cursor_pointer().child(div().size(px(13.)).rounded(theme::R_FULL).bg(rgb(*c)).when(i == self.color, |d| d.border_2().border_color(theme::text()))).on_click(cx.listener(move |this, _, _, cx| {
                this.color = i;
                slip(this.id, cx, |s| s.color = i);
                cx.notify();
            }))
        }).collect::<Vec<_>>();
        let pinned = self.pinned;
        // While it only lies there, nothing but the text is seen.
        let tools = |d: gpui::Div| if awake { d } else { d.opacity(0.) };
        div()
            .id("root")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .bg(paper(self.color))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                menu::key(this, |t| &mut t.menu, &e.keystroke.key, window, cx);
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            .on_mouse_down(menu::BUTTON, menu::opens(cx, |t| &mut t.menu, |this, _, _| this.items()))
            .child(
                div()
                    .h(px(34.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(theme::s_4())
                    .child(tools(div()).child(IconButton::new("new", Icon::Plus, comun::t("Alt bilet")).quiet().tooltip(hint("Alt bilet (Ctrl+N)")).on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))))
                    .child(div().id("drag").h_full().flex_1().caption_area(WindowControlArea::Drag))
                    .child(
                        tools(div().flex())
                            .child(IconButton::new("pin", Icon::Pin, comun::t("Ține-l deasupra")).quiet().selected(pinned).tooltip(hint(if pinned { comun::t("Lasă-l printre ferestre") } else { comun::t("Ține-l deasupra") })).on_click(cx.listener(|this, _, window, cx| this.pin(window, cx))))
                            .child(IconButton::new("remove", Icon::Trash, comun::t("Aruncă")).quiet().tooltip(hint("Aruncă (textul rămâne în Coș)")).on_click(cx.listener(|this, _, window, cx| this.remove(window, cx))))
                            .child(IconButton::new("away", Icon::Close, comun::t("Strânge")).quiet().tooltip(hint("Strânge-l; revine din Start")).on_click(cx.listener(|this, _, window, cx| this.put_away(window, cx)))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.editor.clone()))
            .child(tools(div().flex_none().h(px(26.)).px(theme::s_8()).flex().items_center().children(dots)))
            .children(menu::draw(self.menu.as_ref(), |t| &mut t.menu, window, cx))
            .children(chrome::resize_frame(window))
    }
}

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &["Bilet - Bilețele", "Bilet"], folder: "Bilet", file: "biletele.exe", about: "Bilețele care stau pe ecran", opens: None };
    // Windows starts it so when the user signs in.
    let signed_in = std::env::args_os().nth(1).is_some_and(|a| a == "--pornire");
    if me.started_for_setup() {
        return;
    }
    if signed_in {
        // With none left on the screen there is nothing to stay open for.
        let left = std::fs::read_to_string(file()).ok().and_then(|t| read(&t)).is_some_and(|l| l.iter().any(|s| !s.away));
        if !left {
            return;
        }
    }
    if comun::one::hand_over(ID, None) {
        return;
    }
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        let text = std::fs::read_to_string(file());
        let (slips, broken) = match text.as_deref().map(read) {
            Ok(Some(s)) => (s, false),
            Ok(None) => (vec![], true),
            Err(e) => (vec![], e.kind() != std::io::ErrorKind::NotFound),
        };
        cx.set_global(All { slips, broken, ..All::default() });
        let (tx, rx) = flume::unbounded();
        comun::one::listen(ID, move |_| {
            let _ = tx.send(());
        });
        cx.spawn(async move |cx| {
            while rx.recv_async().await.is_ok() {
                cx.update(show_all);
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        if signed_in {
            show_left(cx);
        } else {
            show_all(cx);
            cx.activate(true);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slips_come_back_as_they_were() {
        let all = vec![
            Slip { id: 1, text: "Pâine\n☐ \"lapte\"".into(), color: 2, pinned: true, away: false, place: Some([10., -20.5, 260., 300.]) },
            Slip { id: 7, text: String::new(), color: 0, pinned: false, away: true, place: None },
        ];
        assert_eq!(read(&write(&all)), Some(all));
        assert_eq!(read("stricat"), None);
        assert_eq!(read(r#"{"biletele":[{"id":1,"text":"x","culoare":99,"loc":[1,2]}]}"#).unwrap()[0].color, COLORS.len() - 1);
    }
}
