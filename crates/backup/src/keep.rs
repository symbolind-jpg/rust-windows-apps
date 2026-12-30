//! What was chosen, when the last copy was made, and the part that works with the window closed.

use std::io;
use std::os::windows::process::CommandExt as _;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::Command;
use std::time::{Duration, SystemTime};

use comun::files::Disk;
use comun::{day, disk, f, t, toast};
use serde::{Deserialize, Serialize};
use smooth_platform::util::{self, reg_delete, reg_set_text};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumeInformationW};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, CreateMutexW, GetCurrentThread, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
use windows::core::HSTRING;

use crate::ID;
use crate::copy::{self, Done, Job, Meter};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NOW: &str = "Current";
const OLD: &str = "Older versions";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Every {
    Day,
    Week,
    #[default]
    Never,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub folders: Vec<PathBuf>,
    pub to: Option<PathBuf>,
    /// The number of the disk, so that another one with the same letter is not taken for it.
    pub volume: Option<u32>,
    pub every: Every,
    /// When this was chosen, and when a copy was last finished; seconds since 1970.
    pub since: i64,
    pub last: i64,
    pub seen: u64,
    pub copied: u64,
    pub bytes: u64,
    pub failed: u64,
    pub names: Vec<PathBuf>,
    pub full: bool,
    /// When one was last begun: after a bad end the next one waits a little.
    pub tried: i64,
    /// When the person was last told that no copy could be made.
    pub told: i64,
}

fn file() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(ID).join("copii.json")
}

impl State {
    pub fn read() -> Self {
        std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Changes only what is asked: the window and the part without one may both write.
    pub fn change(how: impl FnOnce(&mut Self)) -> io::Result<Self> {
        let mut s = Self::read();
        how(&mut s);
        let path = file();
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        disk::replace(&path, &serde_json::to_vec_pretty(&s)?)?;
        Ok(s)
    }

    fn is_due(&self, now: i64) -> bool {
        let wait = match self.every {
            Every::Day => 20 * 3600,
            Every::Week => 6 * day::DAY + 12 * 3600,
            Every::Never => return false,
        };
        // A clock set back must not stop the copies.
        !self.folders.is_empty() && self.to.is_some() && (now - self.last >= wait || self.last > now + day::DAY)
    }

    /// Where the copies are now: the disk may have another letter today. `None`: it is not there.
    pub fn place(&self) -> Option<PathBuf> {
        let to = self.to.as_ref()?;
        let Some(want) = self.volume else { return to.exists().then(|| to.clone()) };
        if volume(to) == Some(want) {
            return Some(to.clone());
        }
        let rest: PathBuf = to.components().filter(|c| matches!(c, Component::Normal(_))).collect();
        comun::files::letters().into_iter().filter(|(_, d)| matches!(d, Disk::Inside | Disk::Stick)).map(|(l, _)| PathBuf::from(format!("{l}:\\"))).find(|r| volume(r) == Some(want)).map(|r| r.join(rest))
    }
}

fn root(p: &Path) -> Option<HSTRING> {
    match p.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(l) | Prefix::VerbatimDisk(l) => Some(HSTRING::from(format!("{}:\\", char::from(l)))),
            _ => None,
        },
        _ => None,
    }
}

/// The number a disk was given when it was formatted; none for a folder in the network.
pub fn volume(p: &Path) -> Option<u32> {
    let mut n = 0;
    // SAFETY: the string and the number outlive the call.
    unsafe { GetVolumeInformationW(&root(p)?, None, Some(&raw mut n), None, None, None) }.ok()?;
    Some(n)
}

pub fn free(p: &Path) -> Option<u64> {
    let mut n = 0;
    // The nearest folder that is there.
    let there = p.ancestors().find(|a| a.exists())?;
    // SAFETY: as above.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(there), Some(&raw mut n), None, None) }.ok()?;
    Some(n)
}

/// Each computer has its own folder, so that two of them can share a disk.
pub fn home(to: &Path) -> PathBuf {
    let pc = std::env::var("COMPUTERNAME").unwrap_or_default();
    to.join(format!("Backup {pc}").trim_end())
}

fn name(what: &str) -> HSTRING {
    HSTRING::from(format!(r"Local\{ID}.{what}"))
}

/// Held by the one that copies.
pub struct Lock(HANDLE);

impl Lock {
    pub fn take(what: &str) -> Option<Self> {
        // SAFETY: the name outlives the call; the handle is closed once.
        unsafe {
            let h = CreateMutexW(None, false, &name(what)).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return None;
            }
            Some(Self(h))
        }
    }

    pub fn is_taken(what: &str) -> bool {
        // SAFETY: as above.
        unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name(what)).map(|h| CloseHandle(h)).is_ok() }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: ours, closed here only.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub enum Ended {
    Done(Done),
    NoDisk,
    Busy,
    Failed,
}

/// Makes the copy and writes down how it went.
pub fn copy_now(meter: &Meter) -> Ended {
    let Some(_lock) = Lock::take("Lucru") else { return Ended::Busy };
    let s = State::read();
    let Some(to) = s.place() else { return Ended::NoDisk };
    let to = home(&to);
    let _ = State::change(|s| s.tried = copy::unix(SystemTime::now()));
    let day: String = day::stamp(util::local_now()).chars().take(10).collect();
    let Ok(d) = copy::run(&Job { folders: &s.folders, to: &to, names: (NOW, OLD), day: &day, free: &|| free(&to) }, meter) else { return Ended::Failed };
    if !d.stopped {
        let _ = State::change(|s| {
            // One that ran out of room is tried again; what was copied stays.
            if !d.full {
                s.last = copy::unix(SystemTime::now());
            }
            (s.seen, s.copied, s.bytes, s.failed, s.names, s.full) = (d.seen, d.copied, d.bytes, d.failed, d.names.clone(), d.full);
        });
    }
    Ended::Done(d)
}

/// Starts the part without a window with Windows, or no longer.
pub fn schedule(on: bool) {
    // A trial copy starts nothing by itself.
    if cfg!(feature = "proba") {
        return;
    }
    let Ok(me) = std::env::current_exe() else { return };
    if on {
        let _ = reg_set_text(HKEY_CURRENT_USER, RUN, "Backup", &format!("\"{}\" --paza", me.display()));
        let _ = Command::new(me).arg("--paza").creation_flags(CREATE_NO_WINDOW.0).spawn();
    } else {
        // The one that runs sees it is not wanted and ends.
        reg_delete(HKEY_CURRENT_USER, RUN, "Backup");
    }
}

fn tell(s: &State, now: i64) {
    let days = (now - s.last.max(s.since)) / day::DAY;
    if days < 7 || now - s.told < 3 * day::DAY {
        return;
    }
    let why = if s.full { t("Pe discul de copii nu mai e loc.") } else { t("Discul de copii nu e legat la calculator.") };
    let xml = format!("<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>", toast::safe(&f("Nicio copie de {} zile", &[&days])), toast::safe(why));
    if toast::notifier(ID).and_then(|n| toast::add(&n, "copie", now + 5, &xml)).is_ok() {
        let _ = State::change(|s| s.told = now);
    }
}

/// Waits, and copies when it is time. It takes the disk only when nobody else needs it.
pub fn guard() {
    let Some(_one) = Lock::take("Paza") else { return };
    // SAFETY: about this thread only.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
    // The computer has enough to do right after it starts.
    std::thread::sleep(Duration::from_secs(180));
    loop {
        let s = State::read();
        if s.every == Every::Never {
            return;
        }
        let now = copy::unix(SystemTime::now());
        if s.is_due(now) && (now - s.tried).abs() > 3 * 3600 {
            let _ = copy_now(&Meter::default());
            let s = State::read();
            if s.is_due(now) {
                tell(&s, now);
            }
        }
        std::thread::sleep(Duration::from_secs(600));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_are_made_when_it_is_time() {
        let mut s = State { folders: vec!["C:\\x".into()], to: Some("D:\\".into()), every: Every::Day, last: 1_000_000, ..State::default() };
        assert!(!s.is_due(1_000_000 + 3600) && s.is_due(1_000_000 + day::DAY));
        s.every = Every::Week;
        assert!(!s.is_due(1_000_000 + day::DAY) && s.is_due(1_000_000 + 7 * day::DAY));
        s.every = Every::Never;
        assert!(!s.is_due(i64::MAX / 2));
        s.every = Every::Day;
        s.last = 90_000_000;
        assert!(s.is_due(1_000_000));
    }

    #[test]
    fn another_disk_is_not_taken_for_it() {
        let c = volume(Path::new("C:\\")).unwrap();
        let mut s = State { to: Some("C:\\Copii".into()), volume: Some(c), ..State::default() };
        assert_eq!(s.place(), Some("C:\\Copii".into()));
        // The same disk under another letter is found.
        s.to = Some("Q:\\Copii".into());
        assert_eq!(s.place(), Some("C:\\Copii".into()));
        s.volume = Some(c.wrapping_add(1));
        s.to = Some("C:\\Copii".into());
        assert_eq!(s.place(), None);
    }

    #[test]
    fn a_lock_is_held_by_one() {
        let one = Lock::take("Proba").unwrap();
        assert!(Lock::take("Proba").is_none() && Lock::is_taken("Proba"));
        drop(one);
        assert!(!Lock::is_taken("Proba"));
    }
}
