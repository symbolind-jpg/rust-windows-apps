//! A shell that believes it runs in a console, and what goes in and out of it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use smooth_platform::util::{reg_keys, thread};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, PWSTR, Result};

pub enum Said {
    Out(Vec<u8>),
    Over,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub name: &'static str,
    pub command: String,
}

/// The shells this computer has, the usual one first.
pub fn shells() -> Vec<Shell> {
    let mut all = vec![];
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_default();
    let new = program_files.join(r"PowerShell\7\pwsh.exe");
    if new.is_file() {
        all.push(Shell { name: "PowerShell 7", command: format!("\"{}\" -NoLogo", new.display()) });
    }
    all.push(Shell { name: "PowerShell", command: "powershell.exe -NoLogo".into() });
    all.push(Shell { name: "Linia de comandă", command: "cmd.exe".into() });
    let bash = program_files.join(r"Git\bin\bash.exe");
    if bash.is_file() {
        all.push(Shell { name: "Git Bash", command: format!("\"{}\" -i -l", bash.display()) });
    }
    if reg_keys(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Lxss").iter().any(|k| k.starts_with('{')) {
        all.push(Shell { name: "Linux (WSL)", command: "wsl.exe".into() });
    }
    all
}

/// Handles are only numbers; each is used by one thread or by calls that allow several.
#[derive(Clone, Copy)]
struct Shared(HANDLE);
// SAFETY: a kernel handle may be used from any thread.
unsafe impl Send for Shared {}
impl Shared {
    const fn get(self) -> HANDLE {
        self.0
    }
}

pub struct Pty {
    con: HPCON,
    write: flume::Sender<Vec<u8>>,
    process: HANDLE,
    closed: Arc<AtomicBool>,
}

fn coord(cols: usize, rows: usize) -> COORD {
    let n = |v: usize| i16::try_from(v).unwrap_or(i16::MAX);
    COORD { X: n(cols), Y: n(rows) }
}

impl Pty {
    pub fn start(command: &str, dir: Option<&Path>, cols: usize, rows: usize, say: impl Fn(Said) -> bool + Send + Sync + 'static) -> Result<Self> {
        // SAFETY: the pipes' far ends belong to the console, which has its own copies; the list of
        // attributes lives until the process is made; each handle is closed once.
        unsafe {
            let (mut in_read, mut in_write, mut out_read, mut out_write) = (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
            CreatePipe(&raw mut in_read, &raw mut in_write, None, 0)?;
            CreatePipe(&raw mut out_read, &raw mut out_write, None, 0)?;
            let con = CreatePseudoConsole(coord(cols, rows), in_read, out_write, 0);
            let _ = CloseHandle(in_read);
            let _ = CloseHandle(out_write);
            let con = con?;

            let mut size = 0;
            let _ = InitializeProcThreadAttributeList(None, 1, None, &raw mut size);
            let mut buf = vec![0usize; size.div_ceil(size_of::<usize>())];
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr().cast());
            InitializeProcThreadAttributeList(Some(list), 1, None, &raw mut size)?;
            UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, Some(con.0 as *const _), size_of::<HPCON>(), None, None)?;
            let mut start = STARTUPINFOEXW { lpAttributeList: list, ..Default::default() };
            start.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // Otherwise a shell started from another console would write there.
            start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            let mut line: Vec<u16> = command.encode_utf16().chain([0]).collect();
            let mut made = PROCESS_INFORMATION::default();
            let dir = dir.map(HSTRING::from);
            let done = CreateProcessW(None, Some(PWSTR(line.as_mut_ptr())), None, None, false, EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT, None, dir.as_ref().map_or(windows::core::PCWSTR::null(), |d| windows::core::PCWSTR(d.as_ptr())), (&raw const start).cast(), &raw mut made);
            DeleteProcThreadAttributeList(list);
            if let Err(e) = done {
                ClosePseudoConsole(con);
                let _ = CloseHandle(in_write);
                let _ = CloseHandle(out_read);
                return Err(e);
            }
            let _ = CloseHandle(made.hThread);

            let say = Arc::new(say);
            let (reads, tell) = (Shared(out_read), Arc::clone(&say));
            thread("read", move || {
                let from = reads.get();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let mut n = 0;
                    if ReadFile(from, Some(&mut buf), Some(&raw mut n), None).is_err() || n == 0 || !tell(Said::Out(buf[..n as usize].to_vec())) {
                        break;
                    }
                }
                // Read to the end, or the console never closes.
                let mut n = 1;
                while n > 0 && ReadFile(from, Some(&mut buf), Some(&raw mut n), None).is_ok() {}
                let _ = CloseHandle(from);
            });
            let (write, wanted) = flume::unbounded::<Vec<u8>>();
            let writes = Shared(in_write);
            // A program that does not read must not stop the window.
            thread("write", move || {
                let to = writes.get();
                for text in wanted {
                    let mut left = &text[..];
                    while !left.is_empty() {
                        let mut n = 0;
                        if WriteFile(to, Some(left), Some(&raw mut n), None).is_err() || n == 0 {
                            break;
                        }
                        left = &left[n as usize..];
                    }
                }
                let _ = CloseHandle(to);
            });
            let waits = Shared(made.hProcess);
            let closed = Arc::new(AtomicBool::new(false));
            let gone = Arc::clone(&closed);
            thread("wait", move || {
                let p = waits.get();
                WaitForSingleObject(p, INFINITE);
                // Its last words may still be on the way.
                std::thread::sleep(std::time::Duration::from_millis(120));
                if !gone.load(Relaxed) {
                    say(Said::Over);
                }
                let _ = CloseHandle(p);
            });
            Ok(Self { con, write, process: made.hProcess, closed })
        }
    }

    pub fn write(&self, text: impl Into<Vec<u8>>) {
        let _ = self.write.send(text.into());
    }

    pub fn resize(&self, cols: usize, rows: usize) {
        // SAFETY: open until it is dropped.
        let _ = unsafe { ResizePseudoConsole(self.con, coord(cols, rows)) };
    }

    #[cfg(test)]
    fn runs(&self) -> bool {
        // SAFETY: the waiting thread closes it only after the process ended.
        unsafe { WaitForSingleObject(self.process, 0) == windows::Win32::Foundation::WAIT_TIMEOUT }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.closed.store(true, Relaxed);
        let _ = self.process;
        let con = self.con.0;
        // It waits for what still runs in it.
        // SAFETY: closed once, here.
        thread("close", move || unsafe { ClosePseudoConsole(HPCON(con)) });
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::grid::Term;

    #[test]
    fn a_shell_answers_and_ends() {
        let (tx, rx) = flume::unbounded();
        let p = Pty::start("cmd.exe /q /k echo salut", None, 60, 10, move |s| tx.send(s).is_ok()).unwrap();
        let mut t = Term::new(60, 10);
        let until = Instant::now() + Duration::from_secs(15);
        let (mut typed, mut over) = (false, false);
        while Instant::now() < until && !over {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Said::Out(b)) => t.feed(&b),
                Ok(Said::Over) => over = true,
                Err(_) => {}
            }
            p.write(std::mem::take(&mut t.reply));
            let all: String = t.screen.iter().map(|r| r.text()).collect();
            if !typed && all.contains("salut") {
                typed = true;
                assert!(p.runs());
                p.resize(80, 12);
                t.resize(80, 12);
                p.write("exit\r");
            }
        }
        assert!(typed && over);
    }

    #[test]
    fn there_is_always_a_shell() {
        assert!(shells().iter().any(|s| s.name == "PowerShell"));
    }
}
