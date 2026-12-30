//! The menu of the title bar, in our look in place of Windows'.

use std::collections::HashMap;

use arke_ui::assets::Icon;
use arke_ui::chrome::TitleMenu;
use gpui::{App, Context, FocusHandle, Global, KeyDownEvent, Pixels, Point, Subscription, WeakEntity, Window, WindowId, div, point, prelude::*, px};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{HTCAPTION, SC_KEYMENU, WM_NCRBUTTONUP, WM_RBUTTONUP, WM_SYSCOMMAND};

use crate::menu::{self, Item, Menu};
use crate::t;

/// Drawn by the buttons of the title bar, which every window of ours has.
pub struct Bar {
    menu: Option<Menu<Self>>,
    focus: FocusHandle,
    /// What had the keys before the menu.
    before: Option<FocusHandle>,
}

#[derive(Default)]
struct Bars {
    all: HashMap<WindowId, WeakEntity<Bar>>,
    _keys: Option<Subscription>,
}
impl Global for Bars {}

impl Bar {
    pub fn new(window: &Window, cx: &mut Context<Self>) -> Self {
        if !cx.has_global::<TitleMenu>() {
            cx.set_global(TitleMenu(open));
            // Alt+Space, before Windows takes it for its own menu.
            let keys = cx.intercept_keystrokes(|e, window, cx| {
                if e.keystroke.modifiers.alt && e.keystroke.key == "space" {
                    cx.stop_propagation();
                    open(point(px(8.), px(8.)), window, cx);
                }
            });
            cx.set_global(Bars { all: HashMap::new(), _keys: Some(keys) });
        }
        let (id, me) = (window.window_handle().window_id(), cx.weak_entity());
        cx.global_mut::<Bars>().all.insert(id, me);
        Self { menu: None, focus: cx.focus_handle(), before: None }
    }

    fn items(window: &Window) -> Vec<Item<Self>> {
        let large = window.is_maximized();
        vec![
            Item::new(t("Ascunde fereastra"), |_: &mut Self, window, _| window.minimize_window()).icon(Icon::WinMin),
            Item::new(if large { t("Mărimea dinainte") } else { t("Mărește") }, |_: &mut Self, window, _| window.zoom_window()).icon(if large { Icon::WinRestore } else { Icon::WinMax }),
            Item::line(),
            Item::new(t("Închide fereastra"), |_: &mut Self, window, _| crate::window::ask_to_close(window)).icon(Icon::WinClose).keys("Alt+F4"),
        ]
    }
}

fn open(at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    let Some(bar) = cx.try_global::<Bars>().and_then(|b| b.all.get(&id)?.upgrade()) else { return };
    if window.is_fullscreen() {
        return;
    }
    bar.update(cx, |bar, cx| {
        if bar.menu.is_none() {
            bar.before = window.focused(cx);
        }
        bar.menu = Some(Menu::new(at, Bar::items(window)));
        bar.focus.focus(window, cx);
        cx.notify();
    });
}

/// Windows shows its menu when the right button is let go on the title bar, and for Alt+Space.
pub fn keep_windows_menu_away(window: HWND) {
    // SAFETY: called on the thread of the window; the same id again changes nothing.
    let _ = unsafe { SetWindowSubclass(window, Some(without_menu), 1, 0) };
}

unsafe extern "system" fn without_menu(window: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    let (mut message, mut w, mut l) = (message, w, l);
    if message == WM_SYSCOMMAND && w.0 & 0xfff0 == SC_KEYMENU as usize && l.0 == isize::from(b' ') {
        return LRESULT(0);
    }
    if message == WM_NCRBUTTONUP && w.0 == HTCAPTION as usize {
        // Let go anywhere else in the window, the button brings nothing.
        let mut at = POINT { x: i32::from(l.0 as i16), y: i32::from((l.0 >> 16) as i16) };
        // SAFETY: a point of ours, to fill.
        let _ = unsafe { ScreenToClient(window, &raw mut at) };
        (message, w) = (WM_RBUTTONUP, WPARAM(0));
        l = LPARAM(((at.y & 0xffff) << 16 | at.x & 0xffff) as isize);
    }
    // SAFETY: what came is passed on.
    unsafe { DefSubclassProc(window, message, w, l) }
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.menu.is_none()
            && let Some(before) = self.before.take()
            && self.focus.is_focused(window)
        {
            before.focus(window, cx);
        }
        div()
            .absolute()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                menu::key(this, |b| &mut b.menu, &e.keystroke.key, window, cx);
            }))
            .children(menu::draw(self.menu.as_ref(), |b| &mut b.menu, window, cx))
    }
}
