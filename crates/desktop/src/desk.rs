//! Which windows are the desktop, and handing a press back to Windows.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, w};

pub fn class(h: HWND) -> String {
    let mut b = [0u16; 64];
    // SAFETY: fills the buffer given.
    let n = unsafe { GetClassNameW(h, &mut b) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}

fn process(h: HWND) -> u32 {
    let mut id = 0;
    // SAFETY: a plain call that fills the number.
    unsafe { GetWindowThreadProcessId(h, Some(&raw mut id)) };
    id
}

/// Whether a press on a window of `class`, in a top window of class `top`, is one on the desktop.
fn named(class: &str, top: &str) -> bool {
    matches!(class, "SysListView32" | "SHELLDLL_DefView" | "WorkerW" | "Progman") && matches!(top, "Progman" | "WorkerW")
}

/// Whether the desktop itself is at this point, not a window, a widget or the taskbar.
pub fn at(x: i32, y: i32) -> bool {
    // SAFETY: plain calls on handles from Windows.
    unsafe {
        let h = WindowFromPoint(POINT { x, y });
        if h.is_invalid() || !named(&class(h), &class(GetAncestor(h, GA_ROOT))) {
            return false;
        }
        let shell = GetShellWindow();
        !shell.is_invalid() && process(shell) == process(h)
    }
}

pub fn child(of: HWND, class: PCWSTR) -> Option<HWND> {
    // SAFETY: a plain call.
    unsafe { FindWindowExW(Some(of), None, class, None).ok() }
}

/// The window that holds the icons. It moves under a `WorkerW` once Windows has shown the
/// pictures of the task view.
pub fn view() -> Option<HWND> {
    let inside = w!("SHELLDLL_DefView");
    // SAFETY: plain calls on handles from Windows.
    unsafe {
        let shell = GetShellWindow();
        if shell.is_invalid() {
            return None;
        }
        if let Some(v) = child(shell, inside) {
            return Some(v);
        }
        let mut after = None;
        while let Ok(h) = FindWindowExW(None, after, w!("WorkerW"), None) {
            if let Some(v) = child(h, inside).filter(|_| process(h) == process(shell)) {
                return Some(v);
            }
            after = Some(h);
        }
        None
    }
}

/// Windows' own menu, as if we had not been here. The desktop comes to the front for it, or the
/// menu would stay open after a click elsewhere.
pub fn windows_menu(view: HWND, x: i32, y: i32) -> bool {
    // SAFETY: messages without pointers; the handles are checked by Windows.
    unsafe {
        let _ = AllowSetForegroundWindow(process(view));
        let _ = SetForegroundWindow(GetAncestor(view, GA_ROOT));
        let from = child(view, w!("SysListView32")).unwrap_or(view);
        let at = ((y as u32 & 0xffff) << 16) | (x as u32 & 0xffff);
        PostMessageW(Some(view), WM_CONTEXTMENU, WPARAM(from.0 as usize), LPARAM(at as i32 as isize)).is_ok()
    }
}

/// Puts the desktop in front, as a press on it does.
pub fn to_front() {
    // SAFETY: a plain call on a handle from Windows.
    unsafe {
        let _ = SetForegroundWindow(GetShellWindow());
    }
}

/// Whether this process has a window on the screen.
pub fn have_window() -> bool {
    unsafe extern "system" fn one(h: HWND, found: LPARAM) -> BOOL {
        // SAFETY: the pointer is the one given below, still alive.
        unsafe {
            let mine = process(h) == std::process::id() && IsWindowVisible(h).as_bool();
            if mine {
                *(found.0 as *mut bool) = true;
            }
            (!mine).into()
        }
    }
    let mut found = false;
    // SAFETY: the pointer outlives the call, which ends with an error when it is stopped early.
    let _ = unsafe { EnumWindows(Some(one), LPARAM(&raw mut found as isize)) };
    found
}

/// A program of ours, where it is installed.
pub fn program(folder: &str, exe: &str) -> Option<String> {
    let p = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join(folder).join(exe);
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::named;

    #[test]
    fn only_the_desktops_own_windows_count() {
        assert!(named("SysListView32", "Progman"));
        assert!(named("SysListView32", "WorkerW"));
        assert!(named("Progman", "Progman"));
        assert!(!named("SysListView32", "CabinetWClass"), "a folder window has such a list too");
        assert!(!named("Edit", "Progman"), "a name being typed under an icon");
        assert!(!named("RainmeterMeterWindow", "RainmeterMeterWindow"));
        assert!(!named("Shell_TrayWnd", "Shell_TrayWnd"));
    }
}
