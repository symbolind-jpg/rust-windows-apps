//! The few things only an administrator may do. This program starts itself again with one narrow
//! order, so Windows asks once and nothing else gets those rights. What is under way comes back
//! over a pipe that only that second copy may write to; how it ended is its exit code.

use std::fs::OpenOptions;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::FromRawHandle as _;
use std::os::windows::process::CommandExt as _;
use std::path::PathBuf;

use smooth_platform::util::{reg_delete, reg_set_text};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, SECURITY_IDENTIFICATION};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Services::*;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::*;

use crate::updates;

/// The first word of a start that carries an order.
pub const WORD: &str = "--administrator";
/// Windows itself does not pause for longer.
pub const MOST_WEEKS: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    /// The updates with these identities.
    Install(Vec<String>),
    /// For so many weeks; 0 ends the pause.
    Pause(u32),
    AutoTime(bool),
    SyncTime,
    AutoZone(bool),
}

/// How it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    Yes,
    /// Done, and the computer has to start again.
    Restart,
    No,
    /// Somebody said no to Windows' question.
    Refused,
}

/// "8f1c…-…": letters, digits and dashes only, as Windows writes them.
fn identity(s: &str) -> bool {
    s.len() == 36 && s.char_indices().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() })
}

impl Order {
    fn words(&self) -> Vec<String> {
        let flag = |name: &str, on: bool| vec![name.to_owned(), u8::from(on).to_string()];
        match self {
            Self::Install(ids) => std::iter::once("actualizari".to_owned()).chain(ids.iter().cloned()).collect(),
            Self::Pause(weeks) => vec!["pauza".into(), weeks.to_string()],
            Self::AutoTime(on) => flag("ora-automata", *on),
            Self::SyncTime => vec!["ora-acum".into()],
            Self::AutoZone(on) => flag("fus-automat", *on),
        }
    }

    /// `None` for anything that is not exactly one of the orders above.
    fn parse(words: &[String]) -> Option<Self> {
        let flag = |s: &str| match s {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["actualizari", ids @ ..] if !ids.is_empty() && ids.iter().all(|i| identity(i)) => Some(Self::Install(ids.iter().map(|i| (*i).to_owned()).collect())),
            ["pauza", weeks] => weeks.parse().ok().filter(|w| *w <= MOST_WEEKS).map(Self::Pause),
            ["ora-automata", on] => flag(on).map(Self::AutoTime),
            ["ora-acum"] => Some(Self::SyncTime),
            ["fus-automat", on] => flag(on).map(Self::AutoZone),
            _ => None,
        }
    }
}

fn pipe_name(number: &str) -> Option<String> {
    (number.len() == 32 && number.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!(r"\\.\pipe\setari-{number}"))
}

/// Asks Windows for the rights and waits until the order is carried out. `line` gets what the
/// other copy says meanwhile. Takes as long as it takes: call it on a thread of its own.
pub fn ask(order: &Order, line: impl Fn(&str)) -> Done {
    let mut random = [0u8; 16];
    // SAFETY: a buffer of ours.
    if unsafe { BCryptGenRandom(None, &mut random, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_err() {
        return Done::No;
    }
    let number: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let (Some(name), Ok(me)) = (pipe_name(&number), std::env::current_exe()) else { return Done::No };
    // SAFETY: the name outlives the call; the handle is given to `File` below, or closed.
    let pipe = unsafe { CreateNamedPipeW(&HSTRING::from(&name), PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 0, 4096, 0, None) };
    if pipe.is_invalid() {
        return Done::No;
    }
    // SAFETY: the handle is ours and valid.
    let heard = unsafe { std::fs::File::from_raw_handle(pipe.0) };
    let (file, args) = (HSTRING::from(me.as_path()), HSTRING::from(format!("{WORD} {number} {}", order.words().join(" "))));
    let mut start = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the strings outlive the call.
    if let Err(e) = unsafe { ShellExecuteExW(&raw mut start) } {
        return if e.code() == ERROR_CANCELLED.to_hresult() { Done::Refused } else { Done::No };
    }
    let process = start.hProcess;
    if process.is_invalid() {
        return Done::No;
    }
    // It may end before it says anything; then this thread, not it, opens the other end.
    let (waited, own_name) = (process.0 as usize, name);
    let watcher = std::thread::spawn(move || {
        // SAFETY: the process handle is closed after this thread has ended.
        unsafe { WaitForSingleObject(HANDLE(waited as _), INFINITE) };
        let _ = OpenOptions::new().write(true).open(own_name);
    });
    // SAFETY: the pipe is open as long as `heard`; the process handle is ours.
    let its_own = unsafe {
        let _ = ConnectNamedPipe(pipe, None);
        let mut who = 0;
        GetNamedPipeClientProcessId(pipe, &raw mut who).is_ok() && who == GetProcessId(process)
    };
    if its_own {
        for l in BufReader::new(&heard).lines() {
            match l {
                Ok(l) => line(&l),
                Err(_) => break,
            }
        }
    }
    drop(heard);
    let _ = watcher.join();
    let mut code = 1;
    // SAFETY: the process has ended; the handle is closed once.
    unsafe {
        let _ = GetExitCodeProcess(process, &raw mut code);
        let _ = CloseHandle(process);
    }
    match code {
        0 => Done::Yes,
        3 => Done::Restart,
        _ => Done::No,
    }
}

/// The other side: carries out the order of this start, if it is one. Gives the exit code.
pub fn serve() -> Option<i32> {
    let mut args = std::env::args().skip(1);
    if args.next()? != WORD {
        return None;
    }
    let number = args.next().unwrap_or_default();
    let words: Vec<String> = args.collect();
    let (Some(name), Some(order)) = (pipe_name(&number), Order::parse(&words)) else { return Some(2) };
    // Whoever has the other end may see who writes, not act for them.
    let mut out = OpenOptions::new().write(true).security_qos_flags(SECURITY_IDENTIFICATION.0).open(name).ok();
    let mut say = |l: &str| {
        if let Some(f) = &mut out {
            let _ = writeln!(f, "{l}");
        }
    };
    // SAFETY: once, at the start of this process.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let install = matches!(order, Order::Install(_));
    let done = match order {
        Order::Install(ids) => updates::install(&ids, &mut say),
        Order::Pause(weeks) => pause(weeks),
        Order::AutoTime(on) => {
            let done = time_tool(&["/config", if on { "/syncfromflags:manual" } else { "/syncfromflags:no" }, "/update"]);
            if done && on {
                // Right away, if a server answers; by itself later otherwise.
                time_tool(&["/resync"]);
            }
            done
        }
        Order::SyncTime => time_tool(&["/resync", "/force"]),
        Order::AutoZone(on) => zone_service(on),
    };
    Some(match done {
        false => 1,
        true if install && updates::restart_needed() => 3,
        true => 0,
    })
}

fn system(file: &str) -> PathBuf {
    let mut b = [0u16; 260];
    // SAFETY: a buffer of ours.
    let n = unsafe { GetSystemDirectoryW(Some(&mut b)) } as usize;
    PathBuf::from(String::from_utf16_lossy(&b[..n.min(b.len())])).join(file)
}

/// A service opened with some rights, for a moment.
fn service<T>(name: PCWSTR, rights: u32, f: impl FnOnce(SC_HANDLE) -> Result<T>) -> Result<T> {
    // SAFETY: both handles are closed after the last use.
    unsafe {
        let all = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?;
        let done = OpenServiceW(all, name, rights).and_then(|s| {
            let r = f(s);
            let _ = CloseServiceHandle(s);
            r
        });
        let _ = CloseServiceHandle(all);
        done
    }
}

/// Windows' own tool for the clock. It needs the clock's service at work.
fn time_tool(args: &[&str]) -> bool {
    let started = service(w!("W32Time"), SERVICE_START | SERVICE_QUERY_STATUS, |s| {
        let state = || {
            let mut now = SERVICE_STATUS::default();
            // SAFETY: an open handle and a structure of ours.
            unsafe { QueryServiceStatus(s, &raw mut now) }.map(|()| now.dwCurrentState)
        };
        if state()? == SERVICE_RUNNING {
            return Ok(true);
        }
        // SAFETY: an open handle.
        unsafe { StartServiceW(s, None)? };
        for _ in 0..40 {
            if state()? == SERVICE_RUNNING {
                return Ok(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        Ok(false)
    });
    started.unwrap_or(false) && std::process::Command::new(system("w32tm.exe")).args(args).creation_flags(CREATE_NO_WINDOW.0).status().is_ok_and(|s| s.success())
}

/// The service that follows the place the computer is in: on demand, or never.
fn zone_service(on: bool) -> bool {
    service(w!("tzautoupdate"), SERVICE_CHANGE_CONFIG, |s| {
        // SAFETY: an open handle; everything else stays as it is.
        unsafe { ChangeServiceConfigW(s, ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE), if on { SERVICE_DEMAND_START } else { SERVICE_DISABLED }, SERVICE_ERROR(SERVICE_NO_CHANGE), None, None, None, None, None, None, None) }
    })
    .is_ok()
}

/// The values Windows' settings page writes for a pause.
fn pause(weeks: u32) -> bool {
    let (from, to) = (smooth_platform::util::now(), smooth_platform::util::now() + i64::from(weeks) * 7 * 86_400);
    let ends = ["PauseUpdatesExpiryTime", "PauseFeatureUpdatesEndTime", "PauseQualityUpdatesEndTime"];
    let starts = ["PauseUpdatesStartTime", "PauseFeatureUpdatesStartTime", "PauseQualityUpdatesStartTime"];
    ends.iter().map(|n| (n, to)).chain(starts.iter().map(|n| (n, from))).fold(true, |ok, (name, at)| {
        if weeks == 0 {
            reg_delete(HKEY_LOCAL_MACHINE, updates::CHOICES, name);
            return ok;
        }
        reg_set_text(HKEY_LOCAL_MACHINE, updates::CHOICES, name, &updates::stamp(at)).is_ok() && ok
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_is_read_as_it_was_given() {
        let id = "8F1C2d3e-0000-4abc-9def-0123456789ab".to_owned();
        for o in [Order::Install(vec![id.clone(), id]), Order::Pause(0), Order::Pause(5), Order::AutoTime(true), Order::AutoTime(false), Order::SyncTime, Order::AutoZone(true)] {
            assert_eq!(Order::parse(&o.words()), Some(o));
        }
    }

    #[test]
    fn nothing_else_is_an_order() {
        let of = |s: &str| Order::parse(&s.split(' ').map(str::to_owned).collect::<Vec<_>>());
        for bad in ["", "actualizari", "actualizari x", "actualizari 8F1C2d3e-0000-4abc-9def-0123456789ab;x", "pauza 6", "pauza -1", "pauza", "ora-automata 2", "ora-acum acum", "sterge c:"] {
            assert_eq!(of(bad), None, "{bad}");
        }
        assert_eq!(pipe_name(r"..\x"), None);
        assert_eq!(pipe_name(&"a".repeat(32)).as_deref(), Some(r"\\.\pipe\setari-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
    }
}
