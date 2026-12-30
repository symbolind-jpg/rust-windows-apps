//! The small bar under what is filmed, and the red line around it. Neither is in the film.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use arke_ui::components::{Button, ButtonVariant};
use arke_ui::theme::{self, UiFont as _};
use gpui::{App, Bounds, Context, Global, Pixels, SharedString, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, prelude::*, px, size};
use smooth_platform::clipboard::{self, Clip};
use smooth_platform::util;
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use crate::film::{Film, What};
use crate::screen::Area;

const W: i32 = 380;
const H: i32 = 52;
const LINE: i32 = 3;

pub enum Shows {
    Film(Film),
    /// The film is made and copied.
    Made(PathBuf),
    Says(SharedString),
}

pub struct Bar {
    shows: Shows,
    /// When it goes away by itself.
    until: Option<Instant>,
    over: bool,
    lines: Vec<isize>,
}

#[derive(Default)]
pub struct Open(pub Option<WindowHandle<Bar>>);
impl Global for Open {}

/// `4:07`, `1:02:03`.
fn length(s: f64) -> String {
    let s = s as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Keeps a window of ours out of every picture of the screen.
fn hide(h: HWND) {
    #[cfg(feature = "proba")]
    if std::env::var_os("PROBA_VEDE").is_some() {
        return;
    }
    // SAFETY: a call without pointers on our own window.
    let _ = unsafe { SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE) };
}

fn handle(window: &Window) -> HWND {
    HWND(crate::hwnd(window) as *mut _)
}

/// Thin red windows on the edges of the area; clicks go through them. Outside it where the
/// monitor has room.
fn lines(a: Area, monitor: Area) -> Vec<isize> {
    let o = Area { l: a.l - LINE, t: a.t - LINE, r: a.r + LINE, b: a.b + LINE }.inside(monitor).unwrap_or(a);
    let edges = [(o.l, o.t, o.w(), LINE), (o.l, o.b - LINE, o.w(), LINE), (o.l, o.t, LINE, o.h()), (o.r - LINE, o.t, LINE, o.h())];
    // SAFETY: windows of our own class, on the thread that reads their messages.
    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(plain), lpszClassName: w!("Capture.Line"), hbrBackground: CreateSolidBrush(COLORREF(0x0044_44ef)), ..Default::default() };
        RegisterClassW(&raw const class);
        edges
            .into_iter()
            .filter_map(|(x, y, w, h)| {
                let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE, w!("Capture.Line"), None, WS_POPUP, x, y, w, h, None, None, None, None).ok()?;
                let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
                hide(h);
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                Some(h.0 as isize)
            })
            .collect()
    }
}

unsafe extern "system" fn plain(h: HWND, m: u32, w: windows::Win32::Foundation::WPARAM, l: windows::Win32::Foundation::LPARAM) -> windows::Win32::Foundation::LRESULT {
    // SAFETY: what Windows gave is handed back to it.
    unsafe { DefWindowProcW(h, m, w, l) }
}

/// Where the bar goes: under the area, or over its lower edge where there is no room.
fn place(a: Area, monitor: Area, k: f32) -> Area {
    let v = |n: i32| (n as f32 * k).round() as i32;
    let (w, h) = (v(W), v(H));
    let l = (a.l + (a.w() - w) / 2).clamp(monitor.l, (monitor.r - w).max(monitor.l));
    let below = a.b + v(12);
    let t = if below + h <= monitor.b { below } else { a.b - h - v(64) }.max(monitor.t);
    Area { l, t, r: l + w, b: t + h }
}

fn open(shows: Shows, area: Area, monitor: Area, id: u64, cx: &mut App) {
    let display = cx.displays().into_iter().find(|d| u64::from(d.id()) == id);
    let start: Bounds<Pixels> = display.as_ref().map_or_else(Bounds::default, |d| Bounds { origin: d.bounds().origin, size: size(px(W as f32), px(H as f32)) });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(start)),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: display.map(|d| d.id()),
        window_background: WindowBackgroundAppearance::Opaque,
        ..Default::default()
    };
    let filming = matches!(shows, Shows::Film(_));
    let made = cx.open_window(options, |window, cx| {
        let h = handle(window);
        // SAFETY: our own window, just made. It takes no keys from the program being filmed.
        unsafe {
            let k = |m| windows::Win32::UI::HiDpi::GetDpiForWindow(m) as f32 / 96.;
            hide(h);
            // First onto the monitor, so its scale is known.
            let _ = SetWindowPos(h, None, monitor.l, monitor.t, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
            let at = place(area, monitor, k(h));
            SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE) | WS_EX_NOACTIVATE.0 as isize);
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), at.l, at.t, at.w(), at.h(), SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        cx.new(|cx| {
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(150)).await;
                    if !this.update_in(cx, |this: &mut Bar, window, cx| this.look(window, cx)).unwrap_or(false) {
                        return;
                    }
                }
            })
            .detach();
            Bar { shows, until: None, over: false, lines: if filming { lines(area, monitor) } else { vec![] } }
        })
    });
    cx.default_global::<Open>().0 = made.ok();
}

/// Starts filming. The film goes into Videos.
pub fn film(what: What, monitor: Area, cx: &mut App) {
    let dir = comun::disk::ours(&comun::disk::videos(), "Capturi");
    let _ = std::fs::create_dir_all(&dir);
    let file = comun::disk::free(&dir, &comun::f("Film {}", &[&crate::keep::moment()]), "mp4");
    let on_screen = Area { l: what.area.l + monitor.l, t: what.area.t + monitor.t, r: what.area.r + monitor.l, b: what.area.b + monitor.t };
    let id = what.monitor;
    open(Shows::Film(Film::start(what, file)), on_screen, monitor, id, cx);
}

/// Says that something is being done, until `tell`.
pub fn say(words: &'static str, area: Area, monitor: Area, id: u64, cx: &mut App) {
    open(Shows::Says(words.into()), area, monitor, id, cx);
}

/// A few words that go away by themselves.
pub fn tell(words: &'static str, cx: &mut App) {
    let Some(w) = cx.default_global::<Open>().0 else { return };
    let _ = w.update(cx, |b, _, cx| {
        b.shows = Shows::Says(words.into());
        b.until = Some(Instant::now() + Duration::from_millis(1800));
        cx.notify();
    });
}

/// The key pressed again ends the film. `false`: nothing is being filmed.
pub fn stop(cx: &mut App) -> bool {
    let Some(w) = cx.default_global::<Open>().0 else { return false };
    w.update(cx, |b, _, _| if let Shows::Film(f) = &b.shows { f.stop(); true } else { false }).unwrap_or(false)
}

impl Bar {
    /// `false`: it is gone.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Shows::Film(f) = &self.shows {
            if let Some(whole) = f.now().done {
                let file = f.file.clone();
                self.clear();
                self.shows = if whole {
                    clipboard::write(crate::hwnd(window), &Clip::Files(vec![file.to_string_lossy().into_owned()]));
                    Shows::Made(file)
                } else {
                    Shows::Says(comun::t("Nu am putut filma partea asta de ecran.").into())
                };
                self.until = Some(Instant::now() + Duration::from_secs(6));
            }
            cx.notify();
        }
        if self.until.is_some_and(|t| t < Instant::now()) && !self.over {
            self.close(window, cx);
            return false;
        }
        true
    }

    fn clear(&mut self) {
        for l in self.lines.drain(..) {
            // SAFETY: windows made by this thread, each destroyed once.
            let _ = unsafe { DestroyWindow(HWND(l as *mut _)) };
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear();
        window.remove_window();
        cx.default_global::<Open>().0 = None;
        // From a key: with the bar gone there is nothing left to do.
        cx.defer(|cx| {
            if !crate::editor_there(cx) && !crate::pick::going(cx) {
                cx.quit();
            }
        });
    }
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = div()
            .id("bar")
            .size_full()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .pl(theme::s_16())
            .pr(theme::s_8())
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            // Windows rounds the window and draws its edge.
            .bg(theme::overlay())
            .on_hover(cx.listener(|this, over: &bool, _, _| {
                this.over = *over;
                if !*over && this.until.is_some() {
                    this.until = Some(Instant::now() + Duration::from_secs(2));
                }
            }));
        let words = |t: SharedString| div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(t);
        match &self.shows {
            Shows::Film(f) => {
                let n = f.now();
                row.child(div().size(px(10.)).flex_none().rounded(theme::R_FULL).bg(if n.held { theme::text_subtle() } else { theme::danger() }))
                    .child(words(if n.held { format!("{}  {}", length(n.at), comun::t("Pauză")) } else { length(n.at) }.into()))
                    .child(Button::new("hold", if n.held { comun::t("Continuă") } else { comun::t("Pauză") }).on_click(cx.listener(|this, _, _, _| if let Shows::Film(f) = &this.shows { f.hold() })))
                    .child(Button::new("stop", comun::t("Gata")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, _, _| if let Shows::Film(f) = &this.shows { f.stop() })))
            }
            Shows::Made(file) => {
                let (see, show) = (file.clone(), file.clone());
                row.child(words(comun::t("Filmul e copiat. Ctrl+V").into()))
                    .child(Button::new("show", comun::t("Arată")).on_click(cx.listener(move |this, _, window, cx| {
                        util::reveal(&show.to_string_lossy());
                        this.close(window, cx);
                    })))
                    .child(Button::new("see", comun::t("Deschide")).on_click(cx.listener(move |this, _, window, cx| {
                        util::open(&see.to_string_lossy());
                        this.close(window, cx);
                    })))
            }
            Shows::Says(t) => row.child(words(t.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_stays_on_the_monitor() {
        let m = Area { l: 0, t: 0, r: 2560, b: 1440 };
        for a in [Area { l: 0, t: 0, r: 100, b: 100 }, Area { l: 2500, t: 1400, r: 2560, b: 1440 }, m] {
            let p = place(a, m, 1.5);
            assert_eq!(p.inside(m), Some(p));
        }
    }

    #[test]
    fn length_reads_as_a_clock() {
        assert_eq!((length(7.9), length(247.), length(3723.)), ("0:07".into(), "4:07".into(), "1:02:03".into()));
    }
}
