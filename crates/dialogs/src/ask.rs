//! Asking `alege.exe`, and waiting for it the way a window of this program would be waited for.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, WPARAM};
use windows::Win32::System::LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW};
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetActiveWindow};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

/// Our window is on the screen by then, or Windows shows its own.
const PATIENCE: Duration = Duration::from_secs(5);

pub enum Answer {
    /// The paths, and which kind was on.
    Chosen(Vec<String>, u32),
    GaveUp,
    /// Ours did not come up: Windows is to ask.
    Theirs,
}

#[derive(Debug, Default)]
pub struct Request {
    pub saving: bool,
    pub many: bool,
    pub folders: bool,
    pub title: Option<String>,
    pub button: Option<String>,
    pub name: Option<String>,
    pub folder: Option<String>,
    pub default: Option<String>,
    pub ending: Option<String>,
    /// The endings, none for all files, and the name.
    pub kinds: Vec<(Vec<String>, String)>,
    pub kind: u32,
}

/// `*.png;*.jpg` as `png`, `jpg`; `*.*` as none. `None`: more than an ending is asked for.
fn endings(pattern: &str) -> Option<Vec<String>> {
    let mut all = vec![];
    for p in pattern.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        if p == "*" || p == "*.*" {
            return Some(vec![]);
        }
        let e = p.strip_prefix("*.")?;
        if e.is_empty() || e.contains(['*', '?', '.', ',', '|', '\\', '/']) {
            return None;
        }
        all.push(e.to_lowercase());
    }
    Some(all)
}

/// Labels mark the letter for Alt with `&`; two of them are one that is shown.
fn label(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut letters = text.chars();
    while let Some(c) = letters.next() {
        match c {
            '&' => out.extend(letters.next()),
            c => out.push(c),
        }
    }
    out
}

/// `Pictures (*.png;*.jpg)`: the window writes the endings itself.
fn kind_name(name: &str) -> String {
    match name.rfind('(') {
        Some(i) if i > 0 && name[i..].contains('*') => name[..i].trim_end().to_owned(),
        _ => name.to_owned(),
    }
}

impl Request {
    pub fn with_kinds(mut self, kinds: &[(String, String)]) -> Option<Self> {
        for (pattern, name) in kinds {
            self.kinds.push((endings(pattern)?, kind_name(name)));
        }
        Some(self)
    }

    fn text(&self, owner: isize, program: &str) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        // One line each: a line break in a title would end it.
        let mut put = |name: &str, value: &str| {
            let _ = writeln!(out, "{name}={}", value.replace(['\r', '\n'], " "));
        };
        for (name, on) in [("saving", self.saving), ("many", self.many), ("folders", self.folders)] {
            put(name, if on { "1" } else { "0" });
        }
        put("title", self.title.as_deref().unwrap_or_default());
        put("button", &label(self.button.as_deref().unwrap_or_default()));
        let (mut folder, mut name) = (self.folder.as_deref(), "");
        if self.saving {
            name = self.name.as_deref().unwrap_or_default();
            if let Some((d, n)) = name.rsplit_once('\\') {
                if d.contains(':') || d.starts_with('\\') {
                    folder = Some(d);
                }
                name = n;
            }
        }
        put("name", name);
        for (name, dir) in [("dir", folder), ("default", self.default.as_deref())] {
            if let Some(d) = dir.filter(|d| !d.is_empty()) {
                // `C:` alone is wherever that disk was last.
                put(name, &if d.ends_with(':') { format!("{d}\\") } else { d.to_owned() });
            }
        }
        for (endings, name) in &self.kinds {
            put("type", &format!("{}|{name}", endings.join(",")));
        }
        if self.kinds.is_empty()
            && self.saving
            && let Some(e) = self.ending.as_deref().map(|e| e.trim_start_matches('.')).filter(|e| !e.is_empty())
        {
            // The ending the name came with is as good.
            let own = name.rsplit_once('.').map(|n| format!(",{}", n.1)).unwrap_or_default();
            put("type", &format!("{e}{own}|"));
        }
        put("kind", &self.kind.to_string());
        put("owner", &owner.to_string());
        put("program", program);
        out + "end\n"
    }
}

enum Said {
    Open,
    Answer(Answer),
}

/// Reads until the answer is whole; anything unexpected leaves nothing said.
fn listen(from: impl BufRead, say: &dyn Fn(Said)) {
    let (mut paths, mut kind, mut none) = (vec![], 0, false);
    for line in from.lines().map_while(Result::ok) {
        match line.split_once('=') {
            None if line == "open" => say(Said::Open),
            None if line == "none" => none = true,
            None if line == "end" => {
                return say(Said::Answer(match paths.is_empty() {
                    false => Answer::Chosen(paths, kind),
                    true if none => Answer::GaveUp,
                    true => Answer::Theirs,
                }));
            }
            Some(("path", p)) => paths.push(p.to_owned()),
            Some(("kind", k)) => kind = k.parse().unwrap_or(0),
            _ => return,
        }
    }
}

/// The program next to this library.
fn picker() -> Option<PathBuf> {
    let mut me = HMODULE::default();
    let mut path = [0; 1024];
    // SAFETY: the address is in this library; `path` outlives the call.
    let n = unsafe {
        GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, PCWSTR(picker as *const u16), &mut me).ok()?;
        GetModuleFileNameW(Some(me), &mut path)
    } as usize;
    let p = PathBuf::from(String::from_utf16(path.get(..n).filter(|p| !p.is_empty() && p.len() < 1024)?).ok()?).with_file_name("alege.exe");
    p.is_file().then_some(p)
}

pub fn ask(r: &Request, owner: HWND, closed: &dyn Fn() -> bool) -> Answer {
    let Some(exe) = picker() else { return Answer::Theirs };
    // SAFETY: only questions about windows.
    let owner = unsafe {
        let o = if owner.is_invalid() { GetActiveWindow() } else { owner };
        if o.is_invalid() { o } else { GetAncestor(o, GA_ROOT) }
    };
    let program = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_default();
    let home = exe.parent().map(PathBuf::from).unwrap_or_default();
    let Ok(mut child) = Command::new(&exe).current_dir(home).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return Answer::Theirs };
    // SAFETY: lets it come in front of this program, which is in front now.
    let _ = unsafe { AllowSetForegroundWindow(child.id()) };
    let (say, said) = mpsc::channel();
    // Held until the end: when it closes, this program is gone, and the window goes too.
    let mut line = child.stdin.take();
    let sent = line.as_mut().is_some_and(|i| i.write_all(r.text(owner.0 as isize, &program).as_bytes()).is_ok());
    let heard = child.stdout.take().filter(|_| sent).and_then(|o| {
        std::thread::Builder::new().name("dialog".into()).spawn(move || listen(BufReader::new(o), &|s| drop(say.send(s)))).ok()
    });
    let Some(heard) = heard else {
        let _ = child.kill();
        let _ = child.wait();
        return Answer::Theirs;
    };
    // SAFETY: the window that asks; put back below. It says whether it was off before.
    let was_off = !owner.is_invalid() && unsafe { EnableWindow(owner, false) }.as_bool();
    let started = Instant::now();
    let mut open = false;
    let mut answer = None;
    let mut quit = None;
    loop {
        // SAFETY: the handle is the child's, open until `child` goes.
        let which = unsafe { MsgWaitForMultipleObjectsEx(Some(&[HANDLE(child.as_raw_handle())]), if open { INFINITE } else { 50 }, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }.0;
        let ended = which == 0 || which == u32::MAX;
        let mut m = MSG::default();
        // SAFETY: the usual way of letting this program's own windows live meanwhile.
        while quit.is_none() && unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
            if m.message == WM_QUIT {
                quit = Some(m.wParam);
                break;
            }
            unsafe {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        if ended {
            break;
        }
        while let Ok(s) = said.try_recv() {
            match s {
                Said::Open => open = true,
                Said::Answer(a) => answer = Some(a),
            }
        }
        if quit.is_some() || closed() {
            answer = Some(Answer::GaveUp);
            break;
        }
        if !open && started.elapsed() > PATIENCE {
            answer = Some(Answer::Theirs);
            break;
        }
    }
    if !owner.is_invalid() && !was_off {
        // SAFETY: as above.
        let _ = unsafe { EnableWindow(owner, true) };
    }
    let _ = child.kill();
    let _ = child.wait();
    drop(line);
    let _ = heard.join();
    // What it said last, just before it ended.
    for s in said.try_iter() {
        match s {
            Said::Open => open = true,
            Said::Answer(a) => {
                answer.get_or_insert(a);
            }
        }
    }
    if let Some(WPARAM(code)) = quit {
        // The program's own loop is to hear it as well.
        // SAFETY: no more than a message to this thread.
        unsafe { PostQuitMessage(code as i32) };
    }
    // Ended with nothing said after it was seen: closing it from outside is giving up.
    answer.unwrap_or(if open { Answer::GaveUp } else { Answer::Theirs })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_endings_are_ours_and_patterns_are_theirs() {
        assert_eq!(endings("*.PNG; *.jpg;"), Some(vec!["png".into(), "jpg".into()]));
        assert_eq!(endings("*.*"), Some(vec![]));
        assert_eq!(endings("*.txt;*"), Some(vec![]));
        for p in ["*.jp?g", "image*.png", "*.tar.gz", "readme"] {
            assert_eq!(endings(p), None, "{p}");
        }
        assert!(Request::default().with_kinds(&[("*.a?".into(), String::new())]).is_none());
    }

    #[test]
    fn names_are_shown_as_people_read_them() {
        assert_eq!(kind_name("Pictures (*.png;*.jpg)"), "Pictures");
        assert_eq!(kind_name("Text (old)"), "Text (old)");
        assert_eq!(label("&Open R&&D"), "Open R&D");
    }

    #[test]
    fn a_request_is_one_line_for_each_thing() {
        let r = Request { saving: true, title: Some("a\r\nend".into()), name: Some(r"D:\x\raport.txt".into()), folder: Some(r"C:\y".into()), ending: Some("txt".into()), ..Default::default() };
        let t = r.text(5, "Opera");
        for l in ["saving=1", "title=a  end", "name=raport.txt", r"dir=D:\x", "type=txt,txt|", "owner=5", "program=Opera"] {
            assert!(t.lines().any(|x| x == l), "{l} in {t}");
        }
        assert_eq!(t.lines().filter(|l| *l == "end").count(), 1);
    }

    #[test]
    fn an_answer_cut_short_is_no_answer() {
        let hear = |text: &str| {
            let (a, b) = mpsc::channel();
            listen(text.as_bytes(), &|s| drop(a.send(s)));
            drop(a);
            b.into_iter().collect::<Vec<_>>()
        };
        assert!(matches!(&hear("open\nkind=2\npath=C:\\a=b\npath=C:\\c\nend\n")[..], [Said::Open, Said::Answer(Answer::Chosen(p, 2))] if p == &["C:\\a=b", "C:\\c"]));
        assert!(matches!(&hear("open\nkind=0\nnone\nend\n")[..], [Said::Open, Said::Answer(Answer::GaveUp)]));
        assert!(matches!(&hear("open\npath=C:\\a\n")[..], [Said::Open]));
    }
}
