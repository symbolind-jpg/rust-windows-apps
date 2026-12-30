//! One window for a program: started again, it hands the file over to the one already open.

use std::path::{Path, PathBuf};

use windows::Win32::System::Threading::{CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::HSTRING;

fn event(id: &str) -> HSTRING {
    HSTRING::from(format!(r"Local\{id}.Deschide"))
}
fn letter(id: &str) -> PathBuf {
    std::env::temp_dir().join(format!("{id}-deschide.txt"))
}

/// The whole path, since the other window may be started from elsewhere; an address stays as it is.
fn whole(p: &Path) -> PathBuf {
    let text = p.to_string_lossy();
    let address = ["http://", "https://"].iter().any(|s| text.get(..s.len()).is_some_and(|t| t.eq_ignore_ascii_case(s)));
    if address { p.to_path_buf() } else { std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()) }
}

/// Gives the file to the window that is open. `false`: there is none.
pub fn hand_over(id: &str, path: Option<&PathBuf>) -> bool {
    // SAFETY: the name outlives the call; the handle is used at once and goes with the process.
    unsafe {
        let Ok(e) = OpenEventW(EVENT_MODIFY_STATE, false, &event(id)) else { return false };
        let path = path.map(|p| whole(p));
        if std::fs::write(letter(id), path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()).is_err() {
            return false;
        }
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        SetEvent(e).is_ok()
    }
}

/// Calls `asked` each time the program is started again, with the file it was given.
pub fn listen(id: &'static str, asked: impl Fn(Option<PathBuf>) + Send + 'static) {
    // SAFETY: an event of our own, never closed: it lives as long as the program.
    let Ok(e) = (unsafe { CreateEventW(None, false, false, &event(id)) }) else { return };
    let e = e.0 as usize;
    std::thread::spawn(move || {
        let e = windows::Win32::Foundation::HANDLE(e as *mut _);
        // SAFETY: the event above.
        while unsafe { WaitForSingleObject(e, INFINITE) }.0 == 0 {
            let path = std::fs::read_to_string(letter(id)).unwrap_or_default();
            let _ = std::fs::remove_file(letter(id));
            asked((!path.is_empty()).then(|| PathBuf::from(path)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_left_alone() {
        for a in ["http://un.loc/film.mp4", "https://un.loc/a?b=1", "HTTPS://UN.LOC/x"] {
            assert_eq!(whole(Path::new(a)), Path::new(a));
        }
        assert_eq!(whole(Path::new(r"C:\a\b.mp4")), Path::new(r"C:\a\b.mp4"));
        assert_eq!(whole(Path::new("b.mp4")), std::env::current_dir().unwrap().join("b.mp4"));
    }
}
