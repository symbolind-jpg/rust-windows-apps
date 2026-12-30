//! Asks for files on behalf of another program. What is wanted comes on the standard input, a
//! `name=value` on each line up to `end`, from the library in `crates/dialogs`; the answer goes to
//! the standard output:
//!
//! ```text
//! open            the window is on the screen
//! kind=1          the kind that was on
//! path=C:\a.txt   what was chosen, once for each
//! end
//! ```
//!
//! `none` instead of `path` lines: the user gave up. Anything else, or nothing, and the library
//! lets Windows ask as it always did.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use arke_ui::assets::Assets;
use arke_ui::motion;
use comun::files::{self, Ask, Kind};
use gpui::{App, Pixels, Point, Window, point, px};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use smooth_platform::util;
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWLP_HWNDPARENT, GetWindowLongPtrW, GetWindowRect, IsWindow, LWA_ALPHA, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, WS_EX_LAYERED,
};

#[derive(Debug, Default)]
struct Wanted {
    ask: Ask,
    saving: bool,
    /// The window that asks.
    owner: isize,
    program: String,
}

/// `None`: something is not as this program knows it.
fn read(lines: impl Iterator<Item = String>) -> Option<Wanted> {
    let mut w = Wanted::default();
    let mut kinds: Vec<Kind> = vec![];
    let mut default = None;
    for line in lines {
        if line == "end" {
            w.ask.only = true;
            if !w.program.is_empty() {
                files::act_for(&w.program);
            }
            w.ask.dir = w.ask.dir.or_else(|| default.filter(|_| files::last().is_none()));
            w.ask.kind = w.ask.kind.min(kinds.len().saturating_sub(1));
            // For as long as the program runs, which is one window.
            w.ask.kinds = Vec::leak(kinds);
            return Some(w);
        }
        let (name, value) = line.split_once('=')?;
        match name {
            "saving" => w.saving = value == "1",
            "many" => w.ask.many = value == "1",
            "folders" => w.ask.folders = value == "1",
            "title" => w.ask.title = value.to_owned().into(),
            "button" => w.ask.button = value.to_owned().into(),
            "name" => value.clone_into(&mut w.ask.name),
            "dir" => w.ask.dir = Some(PathBuf::from(value)),
            "default" => default = Some(PathBuf::from(value)),
            "kind" => w.ask.kind = value.parse().ok()?,
            "owner" => w.owner = value.parse().ok()?,
            "program" => value.clone_into(&mut w.program),
            // `endings|name`, the endings with commas between; none: all files.
            "type" => {
                let (endings, name) = value.split_once('|')?;
                let endings: Vec<&'static str> = endings.split(',').filter(|e| !e.is_empty()).map(|e| &*String::leak(e.to_lowercase())).collect();
                kinds.push((String::leak(name.to_owned()), Vec::leak(endings)));
            }
            _ => return None,
        }
    }
    None
}

fn answer(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

fn hwnd(of: isize) -> Option<HWND> {
    let h = HWND(of as *mut _);
    // SAFETY: only asks whether there is such a window.
    (of != 0 && unsafe { IsWindow(Some(h)) }.as_bool()).then_some(h)
}

/// The middle of the window that asks, as gpui counts.
fn middle(of: HWND) -> Option<Point<Pixels>> {
    let mut r = RECT::default();
    // SAFETY: `r` outlives the calls; a window gone meanwhile only makes them fail.
    let dpi = unsafe {
        GetWindowRect(of, &mut r).ok()?;
        GetDpiForWindow(of)
    };
    let k = 96. / dpi.max(96) as f32;
    // A minimised window is far off the screen.
    (r.left > -30000 && r.right > r.left).then(|| point(px((r.left + r.right) as f32 / 2. * k), px((r.top + r.bottom) as f32 / 2. * k)))
}

/// Stays above the window that asks, and is a touch see-through: a browser whose window is all
/// under a solid one takes itself for hidden, and gives up the question it has just asked.
fn belong(window: &Window, to: HWND) {
    if let Ok(RawWindowHandle::Win32(h)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        let h = HWND(h.hwnd.get() as *mut _);
        // SAFETY: our own window, and one that was there a moment ago.
        unsafe {
            SetWindowLongPtrW(h, GWLP_HWNDPARENT, to.0 as isize);
            SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE) | WS_EX_LAYERED.0 as isize);
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 254, LWA_ALPHA);
        }
    }
}

fn main() {
    let Some(mut wanted) = read(std::io::stdin().lock().lines().map_while(Result::ok)) else { std::process::exit(2) };
    util::thread("asker", || {
        // Nothing more is said; it ends with the program that asks.
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        std::process::exit(5);
    });
    let chosen = Arc::new(AtomicUsize::new(wanted.ask.kind));
    wanted.ask.chosen = Some(chosen.clone());
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        motion::set_system_setting(util::system_look().animations);
        let owner = hwnd(wanted.owner);
        let opened = move |window: Option<&Window>, _: &mut App| {
            let Some(window) = window else { std::process::exit(3) };
            if let Some(o) = owner {
                belong(window, o);
            }
            answer("open\n");
        };
        let asked = files::alone(wanted.ask, wanted.saving, owner.and_then(middle), opened, cx);
        cx.activate(true);
        cx.spawn(async move |_| {
            let paths = asked.await;
            if let Some(o) = owner {
                // While this program is still the one in front, or Windows would choose another.
                // SAFETY: as in `belong`.
                unsafe {
                    let _ = EnableWindow(o, true);
                    let _ = SetForegroundWindow(o);
                }
            }
            let mut text = format!("kind={}\n", chosen.load(Ordering::Relaxed));
            match paths {
                // Names Windows allows and text cannot hold are left to Windows' own window.
                Some(p) if p.iter().any(|p| p.to_str().is_none()) => std::process::exit(4),
                Some(p) => p.iter().filter_map(|p| p.to_str()).for_each(|p| text += &format!("path={p}\n")),
                None => text += "none\n",
            }
            answer(&(text + "end\n"));
            std::process::exit(0);
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Option<Wanted> {
        read(text.lines().map(str::to_owned))
    }

    #[test]
    fn what_is_wanted_is_read() {
        let w = of("saving=1\ntitle=Save = as\nname=a.png\ndir=C:\\x\ntype=png,JPG|Pictures|all\ntype=|All files\nkind=1\nowner=0\nprogram=Opera\nend").unwrap();
        assert!(w.saving && w.ask.only && !w.ask.many);
        assert_eq!((&*w.ask.title, &*w.ask.name, w.ask.kind, &*w.program), ("Save = as", "a.png", 1, "Opera"));
        assert_eq!(w.ask.kinds, [("Pictures|all", &["png", "jpg"][..]), ("All files", &[][..])]);
    }

    #[test]
    fn what_is_not_known_is_refused() {
        assert!(of("title=a").is_none(), "cut short");
        assert!(of("strange=1\nend").is_none());
        assert_eq!(of("kind=7\nend").unwrap().ask.kind, 0);
    }
}
