//! Making room: temporary files nobody touched for a week, crash reports, and the Recycle Bin.

use std::os::windows::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use windows::Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW, SHQUERYRBINFO, SHQueryRecycleBinW};
use windows::core::PCWSTR;

const WEEK: Duration = Duration::from_hours(7 * 24);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Room {
    pub temporary: u64,
    pub reports: u64,
    pub bin: u64,
    pub binned: u64,
}

fn temporary() -> PathBuf {
    std::env::temp_dir()
}
fn reports() -> Vec<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
    vec![local.join("CrashDumps"), local.join(r"Microsoft\Windows\WER\ReportArchive"), local.join(r"Microsoft\Windows\WER\ReportQueue")]
}

/// Goes through a folder's old files, and with `remove` deletes them and the folders left empty.
/// Links to other folders are neither followed nor touched. Returns the bytes.
fn old(dir: &Path, before: SystemTime, remove: bool) -> u64 {
    let mut sum = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        // Of the entry itself: a link says it is one.
        let Ok(m) = e.metadata() else { continue };
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            continue;
        }
        let path = e.path();
        let aged = [m.modified(), m.created()].into_iter().all(|t| t.is_ok_and(|t| t < before));
        if m.is_dir() {
            sum += old(&path, before, remove);
            if remove && aged {
                // Only an empty one goes.
                let _ = std::fs::remove_dir(&path);
            }
        } else if aged && (!remove || std::fs::remove_file(&path).is_ok()) {
            sum += m.len();
        }
    }
    sum
}

fn week_ago() -> SystemTime {
    SystemTime::now().checked_sub(WEEK).unwrap_or(SystemTime::UNIX_EPOCH)
}

pub fn measure() -> Room {
    let mut q = SHQUERYRBINFO { cbSize: u32::try_from(size_of::<SHQUERYRBINFO>()).unwrap_or(0), ..Default::default() };
    // SAFETY: a structure of ours that says its size.
    let _ = unsafe { SHQueryRecycleBinW(PCWSTR::null(), &raw mut q) };
    let n = |v: i64| u64::try_from(v).unwrap_or(0);
    Room { temporary: old(&temporary(), week_ago(), false), reports: reports().iter().map(|d| old(d, week_ago(), false)).sum(), bin: n(q.i64Size), binned: n(q.i64NumItems) }
}

/// Deletes the old temporary files and the reports; returns the bytes made free.
pub fn sweep() -> u64 {
    old(&temporary(), week_ago(), true) + reports().iter().map(|d| old(d, week_ago(), true)).sum::<u64>()
}

pub fn empty_bin() -> bool {
    // SAFETY: a plain call without pointers.
    unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_old_goes_and_links_are_left_alone() {
        let base = std::env::temp_dir().join(format!("curatenie-proba-{}", std::process::id()));
        let (room, kept) = (base.join("temp"), base.join("pastrat"));
        std::fs::create_dir_all(room.join("gol")).unwrap();
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("important.txt"), "1234").unwrap();
        std::fs::write(room.join("a.txt"), "12345").unwrap();
        let link = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(room.join("legatura")).arg(&kept).output().unwrap();
        assert!(link.status.success());
        let (past, future) = (SystemTime::now() - WEEK, SystemTime::now() + WEEK);
        // All was made now: nothing is a week old.
        assert_eq!(old(&room, past, true), 0);
        assert!(room.join("a.txt").exists());
        // Seen from next week all is old, but what the link shows is not of this folder.
        assert_eq!(old(&room, future, false), 5);
        assert_eq!(old(&room, future, true), 5);
        assert!(!room.join("a.txt").exists() && !room.join("gol").exists());
        assert!(kept.join("important.txt").exists() && room.join("legatura").exists());
        std::fs::remove_dir(room.join("legatura")).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }
}
