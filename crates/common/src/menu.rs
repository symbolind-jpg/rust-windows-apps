//! The menu of the right button, the same in all the programs. A view keeps `Option<Menu<Self>>`,
//! opens it with [`opens`], draws it last with [`draw`] and gives it the keys first, with [`key`] in
//! `capture_key_down` on its root.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use arke_ui::assets::Icon;
use arke_ui::components::MenuRow;
use arke_ui::text_input::{self, EditCommand};
use arke_ui::{motion, theme};
use gpui::{AnyElement, App, Context, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Window, anchored, deferred, div, point, prelude::*, px};
use smooth_platform::clipboard::{self, Clip};
use smooth_platform::util;

use crate::t;

/// As wide as its longest row asks, between these.
const NARROW: f32 = 200.;
const WIDE: f32 = 340.;
const LINE: f32 = 9.;

type Act<V> = Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)>;

/// A row of the menu; one that does nothing is the line between two groups.
pub struct Item<V> {
    text: SharedString,
    icon: Option<Icon>,
    keys: SharedString,
    on: bool,
    can: bool,
    danger: bool,
    act: Option<Act<V>>,
}

impl<V> Item<V> {
    pub fn new(text: impl Into<SharedString>, act: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Self {
        Self { text: text.into(), icon: None, keys: SharedString::default(), on: false, can: true, danger: false, act: Some(Rc::new(act)) }
    }
    pub fn line() -> Self {
        Self { text: SharedString::default(), icon: None, keys: SharedString::default(), on: false, can: false, danger: false, act: None }
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    /// The keys that do the same.
    pub fn keys(mut self, keys: &'static str) -> Self {
        self.keys = keys.into();
        self
    }
    /// The one in force now, of several.
    pub const fn on(mut self, yes: bool) -> Self {
        self.on = yes;
        self
    }
    pub const fn can(mut self, yes: bool) -> Self {
        self.can = yes;
        self
    }
    pub const fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

pub struct Menu<V> {
    at: Point<Pixels>,
    items: Vec<Item<V>>,
    /// The row the arrow keys are on.
    lit: Option<usize>,
}

impl<V> Menu<V> {
    /// Lines that would have nothing above or below them are left out.
    pub fn new(at: Point<Pixels>, items: Vec<Item<V>>) -> Self {
        let mut kept: Vec<Item<V>> = vec![];
        for i in items {
            if i.act.is_some() || kept.last().is_some_and(|l| l.act.is_some()) {
                kept.push(i);
            }
        }
        if kept.last().is_some_and(|l| l.act.is_none()) {
            kept.pop();
        }
        Self { at, items: kept, lit: None }
    }

    fn step(&mut self, by: isize) {
        let n = self.items.len().cast_signed();
        let mut at = self.lit.map_or(if by > 0 { -1 } else { n }, usize::cast_signed);
        for _ in 0..n {
            at = (at + by).rem_euclid(n);
            if self.items[at.cast_unsigned()].can {
                self.lit = Some(at.cast_unsigned());
                return;
            }
        }
    }
}

/// Where a view keeps its menu.
pub type Place<V> = fn(&mut V) -> &mut Option<Menu<V>>;

/// What the keyboard does while the menu is open. `false`: there is no menu, the key is the view's.
pub fn key<V: 'static>(this: &mut V, place: Place<V>, key: &str, window: &mut Window, cx: &mut Context<V>) -> bool {
    let Some(menu) = place(this) else { return false };
    let mut act = None;
    match key {
        "down" => menu.step(1),
        "up" => menu.step(-1),
        "home" => {
            menu.lit = None;
            menu.step(1);
        }
        "end" => {
            menu.lit = None;
            menu.step(-1);
        }
        "enter" | "space" => {
            act = menu.lit.and_then(|i| menu.items[i].act.clone());
            if act.is_some() {
                *place(this) = None;
            }
        }
        "escape" | "menu" | "tab" => *place(this) = None,
        _ => {}
    }
    if let Some(act) = act {
        act(this, window, cx);
    }
    cx.stop_propagation();
    cx.notify();
    true
}

/// For `on_mouse_down(menu::BUTTON, …)`: opens the menu made by `items` where the button was pressed.
pub fn opens<V: 'static>(cx: &Context<V>, place: Place<V>, items: impl Fn(&mut V, &mut Window, &mut Context<V>) -> Vec<Item<V>> + 'static) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
        let items = items(this, window, cx);
        *place(this) = (!items.is_empty()).then(|| Menu::new(e.position, items));
        // The root would take the keyboard back from what has it.
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    })
}

/// The open menu, over everything else in the window.
pub fn draw<V: 'static>(menu: Option<&Menu<V>>, place: Place<V>, window: &Window, cx: &Context<V>) -> Option<AnyElement> {
    let menu = menu?;
    let e = cx.entity();
    let view = window.viewport_size();
    let edge = f32::from(theme::s_4());
    let high = edge * 2. + menu.items.iter().map(|i| if i.act.is_none() { LINE } else { f32::from(theme::h_ctl_md()) }).sum::<f32>();
    let room = f32::from(view.height) - 16.;
    let long = |i: &Item<V>| 84. + 7.4 * i.text.chars().count() as f32 + if i.keys.is_empty() { 0. } else { 16. + 6.8 * i.keys.chars().count() as f32 };
    let wide = menu.items.iter().map(long).fold(NARROW, f32::max).min(WIDE).min(f32::from(view.width) - 16.);
    let left = f32::from(menu.at.x).min(f32::from(view.width) - wide - 8.).max(8.);
    let top = f32::from(menu.at.y).min(f32::from(view.height) - high.min(room) - 8.).max(8.);
    let marks = menu.items.iter().any(|i| i.on || i.icon.is_some());
    let rows = menu.items.iter().enumerate().map(|(n, i)| {
        let Some(act) = i.act.clone() else {
            return div().h(px(LINE)).flex_none().flex().items_center().px(theme::s_8()).child(div().h_px().w_full().bg(theme::line())).into_any_element();
        };
        let e = e.clone();
        MenuRow::new(("menu-row", n), i.text.clone())
            .when_some(i.icon, |r, icon| r.icon(icon))
            .marks(marks)
            .checked(i.on)
            .disabled(!i.can)
            .danger(i.danger)
            .highlighted(menu.lit == Some(n))
            .shortcut(i.keys.clone())
            .on_click(move |_, window, cx| {
                e.update(cx, |this, cx| {
                    *place(this) = None;
                    act(this, window, cx);
                    cx.notify();
                });
            })
            .into_any_element()
    });
    let panel = div()
        .id("menu")
        .w(px(wide))
        .max_h(px(room))
        .p(theme::s_4())
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .rounded(theme::r_12())
        .bg(theme::overlay())
        .shadow(theme::elev_menu())
        .text_color(theme::text())
        .occlude()
        // A press on the menu is not one beside it.
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .children(rows);
    let close = e;
    let veil = div()
        .id("menu-veil")
        .w(view.width)
        .h(view.height)
        .occlude()
        .on_any_mouse_down(move |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
            close.update(cx, |this, cx| {
                *place(this) = None;
                cx.notify();
            });
        })
        .child(div().absolute().left(px(left)).top(px(top)).child(motion::appear(div().child(panel), "menu-in", 0., 0.)));
    Some(deferred(anchored().position(point(px(0.), px(0.))).child(veil)).with_priority(2).into_any_element())
}

pub const BUTTON: MouseButton = MouseButton::Right;

/// Copies the file itself, to be pasted in a folder or a message.
pub fn copy_files(paths: &[PathBuf]) -> bool {
    clipboard::write(0, &Clip::Files(paths.iter().map(|p| p.to_string_lossy().into_owned()).collect()))
}

/// Shows a file in the program that opens folders.
pub fn show_in_folder(path: &Path) {
    let path = path.to_string_lossy().into_owned();
    util::thread("show", move || util::reveal(&path));
}

/// What every file on the screen can have done to it. `say` tells how the copying went.
pub fn file_items<V: 'static>(path: &Path, say: fn(&mut V, &'static str, &mut Context<V>)) -> [Item<V>; 3] {
    let (file, text, show) = (path.to_path_buf(), path.to_string_lossy().into_owned(), path.to_path_buf());
    [
        Item::new(t("Copiază fișierul"), move |this: &mut V, _, cx| {
            let done = copy_files(std::slice::from_ref(&file));
            say(this, if done { t("Fișierul e copiat. Apasă Ctrl+V unde vrei.") } else { t("Nu s-a putut copia. Mai încearcă.") }, cx);
        })
        .icon(Icon::Copy),
        Item::new(t("Copiază calea"), move |this: &mut V, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
            say(this, t("Calea e copiată."), cx);
        })
        .icon(Icon::CopyPath),
        Item::new(t("Arată în folder"), move |_, _, _| show_in_folder(&show)).icon(Icon::Folder),
    ]
}

/// The menu of the text boxes, in the language of the rest.
pub(crate) fn text_box_words() {
    text_input::set_edit_labels(|c| {
        t(match c {
            EditCommand::Undo => "Anulează",
            EditCommand::Cut => "Taie",
            EditCommand::Copy => "Copiază",
            EditCommand::Paste => "Lipește",
            EditCommand::Delete => "Șterge",
            EditCommand::SelectAll => "Alege tot",
        })
        .into()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(can: bool) -> Item<()> {
        Item::new("a", |(), _, _| {}).can(can)
    }

    #[test]
    fn lines_only_stand_between_rows() {
        let m = Menu::new(Point::default(), vec![Item::line(), some(true), Item::line(), Item::line(), some(true), Item::line()]);
        let lines: Vec<bool> = m.items.iter().map(|i| i.act.is_none()).collect();
        assert_eq!(lines, [false, true, false]);
    }

    #[test]
    fn the_arrows_go_round_and_skip_what_cannot_be_done() {
        let mut m = Menu::new(Point::default(), vec![some(false), some(true), Item::line(), some(true)]);
        m.step(1);
        assert_eq!(m.lit, Some(1));
        m.step(1);
        assert_eq!(m.lit, Some(3));
        m.step(1);
        assert_eq!(m.lit, Some(1));
        m.step(-1);
        assert_eq!(m.lit, Some(3));
        let mut none = Menu::new(Point::default(), vec![some(false)]);
        none.step(1);
        assert_eq!(none.lit, None);
    }
}
