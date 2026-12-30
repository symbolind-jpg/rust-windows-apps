//! The keys Windows keeps for its own programs, given to ours. Waits without a window: no drawing,
//! no graphics.

use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::Relaxed};

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opens {
    Capture = 1,
    Words,
    Film,
    Settings,
    Working,
}

/// What a key opens, with the ones held beside it.
const fn asked(vk: VIRTUAL_KEY, win: bool, shift: bool, control: bool, alt: bool) -> Option<Opens> {
    match vk {
        VK_S if win && shift && !control && !alt => Some(Opens::Capture),
        VK_T if win && shift && !control && !alt => Some(Opens::Words),
        VK_R if win && shift && !control && !alt => Some(Opens::Film),
        VK_I if win && !shift && !control && !alt => Some(Opens::Settings),
        VK_ESCAPE if control && shift && !win && !alt => Some(Opens::Working),
        _ => None,
    }
}

static HOOK: AtomicIsize = AtomicIsize::new(0);
static THREAD: AtomicU32 = AtomicU32::new(0);
/// The key taken, whose release is not for others either.
static TAKEN: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Windows passes a valid structure when the code is 0; the rest are plain calls.
    unsafe {
        if code == 0 {
            let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
            let down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let held = |v: VIRTUAL_KEY| GetAsyncKeyState(i32::from(v.0)) < 0;
            if down {
                let what = asked(VIRTUAL_KEY(k.vkCode as u16), held(VK_LWIN) || held(VK_RWIN), held(VK_SHIFT), held(VK_CONTROL), held(VK_MENU));
                if let Some(o) = what {
                    // Held down it repeats, but opens once.
                    if TAKEN.swap(k.vkCode, Relaxed) != k.vkCode {
                        // The Windows key alone would open Start when it is let go.
                        let none = |up| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0xE8), dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() } } };
                        SendInput(&[none(false), none(true)], size_of::<INPUT>() as i32);
                        let _ = PostThreadMessageW(THREAD.load(Relaxed), WM_APP, WPARAM(o as usize), LPARAM(0));
                    }
                    return LRESULT(1);
                }
            } else if TAKEN.compare_exchange(k.vkCode, 0, Relaxed, Relaxed).is_ok() {
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}

fn start(what: usize) {
    let settings = || PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join(r"Programs\SetarileMele\setari.exe");
    let me = || std::env::current_exe().unwrap_or_default();
    let (program, page) = match what {
        x if x == Opens::Capture as usize => (me(), Some("--acum")),
        x if x == Opens::Words as usize => (me(), Some("--text")),
        x if x == Opens::Film as usize => (me(), Some("--film")),
        x if x == Opens::Working as usize => (settings(), Some("--acum")),
        _ => (settings(), None),
    };
    // SAFETY: a plain call: the program started may come to the front.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let _ = std::process::Command::new(program).args(page).spawn();
}

/// Until the user signs out: PrtScn and Win+Shift+S capture, Win+Shift+T takes the
/// words, Win+Shift+R films, Win+I and Ctrl+Shift+Esc open the
/// settings.
pub fn guard() {
    // SAFETY: a key, a hook and a message loop of this thread; the mutex lives as long as the
    // program.
    unsafe {
        let _one = CreateMutexW(None, false, &HSTRING::from(r"Local\CapturileMele.Paza"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        THREAD.store(GetCurrentThreadId(), Relaxed);
        if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0) {
            HOOK.store(h.0 as isize, Relaxed);
        }
        let key = || RegisterHotKey(None, 1, MOD_NOREPEAT, u32::from(VK_SNAPSHOT.0)).is_ok();
        // Windows' own tool may hold the key until it lets go; ask again for a while.
        let timer = if key() { 0 } else { SetTimer(None, 0, 5000, None) };
        let mut m = MSG::default();
        while GetMessageW(&raw mut m, None, 0, 0).as_bool() {
            match m.message {
                WM_HOTKEY => start(Opens::Capture as usize),
                WM_APP => start(m.wParam.0),
                WM_TIMER if key() => drop(KillTimer(None, timer)),
                _ => {}
            }
        }
        let _ = UnhookWindowsHookEx(HHOOK(HOOK.load(Relaxed) as *mut _));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_keys_are_taken() {
        assert_eq!(asked(VK_I, true, false, false, false), Some(Opens::Settings));
        assert_eq!(asked(VK_S, true, true, false, false), Some(Opens::Capture));
        assert_eq!(asked(VK_T, true, true, false, false), Some(Opens::Words));
        assert_eq!(asked(VK_R, true, true, false, false), Some(Opens::Film));
        assert_eq!(asked(VK_ESCAPE, false, true, true, false), Some(Opens::Working));
        for (k, w, s, c, a) in [(VK_I, false, false, false, false), (VK_I, false, false, true, false), (VK_S, true, false, false, false), (VK_R, true, false, false, false), (VK_T, false, true, true, false), (VK_S, false, true, false, false), (VK_ESCAPE, false, false, true, false), (VK_ESCAPE, false, true, false, false), (VK_I, true, false, false, true)] {
            assert_eq!(asked(k, w, s, c, a), None);
        }
    }
}
