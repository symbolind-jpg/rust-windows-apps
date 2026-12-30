//! What is in a folder, and what can be typed for one. Everything here that touches a disk is
//! called away from the window.

use std::cmp::Ordering;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering as Atomic};

use arke_core::sort::natural_cmp;
use smooth_platform::util::{self, reg_set_text, reg_text};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::core::HSTRING;

use crate::day;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    /// In small letters, to sort and search by.
    pub plain: String,
    pub folder: bool,
    pub size: u64,
    /// Seconds since 1970, local time.
    pub changed: i64,
    /// Kept somewhere else (OneDrive): reading it would download it.
    pub away: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Name,
    Changed,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub by: By,
    pub down: bool,
}

pub enum Read {
    Here(Vec<Item>),
    /// The folder is there but Windows does not let it be read.
    Closed,
    Missing,
}

const HIDDEN: u32 = 0x2;
const SYSTEM: u32 = 0x4;
const FOLDER: u32 = 0x10;
/// Offline, recall on open, recall on data access.
const AWAY: u32 = 0x1000 | 0x4_0000 | 0x40_0000;

/// As it is searched: small letters, without the marks a hurried hand leaves out.
pub fn plain(name: &str) -> String {
    let bare = |c| match c {
        'ă' | 'â' => 'a',
        'î' => 'i',
        'ș' | 'ş' => 's',
        'ț' | 'ţ' => 't',
        c => c,
    };
    name.to_lowercase().chars().map(bare).collect()
}

/// Reads a folder; `stop` gives it up half way.
pub fn read(dir: &Path, hidden: bool, stop: &AtomicBool) -> Read {
    use std::os::windows::fs::MetadataExt as _;
    let all = match std::fs::read_dir(dir) {
        Ok(all) => all,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Read::Closed,
        Err(_) => return Read::Missing,
    };
    let mut out = vec![];
    for e in all.flatten() {
        if stop.load(Atomic::Relaxed) {
            break;
        }
        let Ok(m) = e.metadata() else { continue };
        let a = m.file_attributes();
        if a & HIDDEN != 0 && !hidden || a & (HIDDEN | SYSTEM) == HIDDEN | SYSTEM {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        // From hundreds of nanoseconds since 1601.
        let utc = i64::try_from(m.last_write_time() / 10_000_000).unwrap_or(0) - 11_644_473_600;
        out.push(Item { plain: plain(&name), name, folder: a & FOLDER != 0, size: m.file_size(), changed: util::to_local(utc), away: a & AWAY != 0 });
    }
    Read::Here(out)
}

/// Folders first, whatever the order.
pub fn sort(all: &mut [Item], order: Order) {
    all.sort_by(|a, b| {
        let first = match order.by {
            By::Name => Ordering::Equal,
            By::Changed => a.changed.cmp(&b.changed),
            By::Size if a.folder => Ordering::Equal,
            By::Size => a.size.cmp(&b.size),
        };
        let all = first.then_with(|| natural_cmp(&a.plain, &b.plain));
        b.folder.cmp(&a.folder).then(if order.down { all.reverse() } else { all })
    });
}

pub fn ending(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Whether the name ends in one of these; no endings at all means every file.
pub fn fits(name: &str, endings: &[&str]) -> bool {
    endings.is_empty() || endings.contains(&ending(name).as_str())
}

/// The name with the ending its kind has, unless it has one of them already.
pub fn with_ending(name: &str, endings: &[&str]) -> String {
    match endings.first() {
        Some(e) if !fits(name, endings) => format!("{name}.{e}"),
        _ => name.to_owned(),
    }
}

/// The name for another kind: the ending it had for the kind before goes.
pub fn change_ending(name: &str, was: &[&str], now: &[&str]) -> String {
    let stem = if !was.is_empty() && fits(name, was) { &name[..name.len() - ending_len(name)] } else { name };
    with_ending(stem, now)
}
/// How long the ending is, with its dot.
pub fn ending_len(name: &str) -> usize {
    Path::new(name).extension().map_or(0, |e| e.len() + 1)
}

/// Whether Windows takes this as the name of a file.
pub fn can_be_named(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let kept = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit() && c != '0');
    !name.is_empty() && !kept && !name.ends_with(['.', ' ']) && !name.contains(|c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c)) && name.encode_utf16().count() <= 255
}

/// What was typed or pasted, as a path; `None` when it is only a name.
pub fn typed(text: &str, dir: &Path) -> Option<PathBuf> {
    let text = text.trim().trim_matches('"').trim();
    let mut out = String::new();
    let mut rest = text;
    // `%USERPROFILE%` and the like.
    while let Some((before, after)) = rest.split_once('%') {
        let value = after.split_once('%').and_then(|(name, after)| Some((std::env::var(name).ok()?, after)));
        out += before;
        if let Some((value, after)) = value {
            out += &value;
            rest = after;
        } else {
            out.push('%');
            rest = after;
        }
    }
    out += rest;
    let text = out.replace('/', "\\");
    let b = text.as_bytes();
    if b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return Some(PathBuf::from(format!("{text}\\")));
    }
    let up = text == ".." || text == ".";
    if !up && !text.contains('\\') {
        return None;
    }
    let mut all = PathBuf::new();
    for c in dir.join(&text).components() {
        match c {
            Component::ParentDir => {
                all.pop();
            }
            Component::CurDir => {}
            c => all.push(c),
        }
    }
    Some(all)
}

/// The parts of a path, each with the folder it leads to.
pub fn parts(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = vec![];
    let mut at = PathBuf::new();
    for c in dir.components() {
        at.push(c);
        match c {
            Component::Prefix(p) => {
                let name = match p.kind() {
                    Prefix::Disk(l) | Prefix::VerbatimDisk(l) => format!("{}:", char::from(l)),
                    _ => p.as_os_str().to_string_lossy().trim_start_matches('\\').to_owned(),
                };
                out.push((name, at.clone()));
            }
            // `C:` alone is another folder than `C:\`.
            Component::RootDir => {
                if let Some(last) = out.last_mut() {
                    last.1.clone_from(&at);
                }
            }
            c => out.push((c.as_os_str().to_string_lossy().into_owned(), at.clone())),
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disk {
    Inside,
    Stick,
    Net,
    Disc,
}

/// The letters in use; nothing is asked of the drives themselves.
pub fn letters() -> Vec<(char, Disk)> {
    // SAFETY: plain calls; the string outlives its call.
    let all = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(i, _)| all & (1 << i) != 0)
        .map(|(_, l)| {
            // SAFETY: as above.
            let kind = unsafe { GetDriveTypeW(&HSTRING::from(format!("{l}:\\"))) };
            let kind = match kind {
                2 => Disk::Stick,
                4 => Disk::Net,
                5 => Disk::Disc,
                _ => Disk::Inside,
            };
            (l, kind)
        })
        .collect()
}

/// The name given to a drive. It waits for one that sleeps or is not there.
pub fn label(letter: char) -> Option<String> {
    let mut name = [0u16; 261];
    // SAFETY: the string and the buffer outlive the call.
    unsafe { GetVolumeInformationW(&HSTRING::from(format!("{letter}:\\")), Some(&mut name), None, None, None, None) }.ok()?;
    Some(util::text(&name)).filter(|n| !n.is_empty())
}

pub fn size(b: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "shown with one decimal")]
    let of = |unit: u64| format!("{:.1}", b as f64 / unit as f64).replace('.', if crate::lang::romanian() { "," } else { "." });
    match b {
        0 => "0 KB".into(),
        1..=1_048_575 => format!("{} KB", b.div_ceil(1024)),
        1_048_576..=1_073_741_823 => format!("{} MB", of(1 << 20)),
        _ => format!("{} GB", of(1 << 30)),
    }
}

/// `30.12.2026 16:04`.
pub fn date(local: i64) -> String {
    let (y, m, d) = day::civil(local.div_euclid(day::DAY));
    let s = local.rem_euclid(day::DAY);
    format!("{d:02}.{m:02}.{y} {:02}:{:02}", s / 3600, s / 60 % 60)
}

const KEY: &str = r"Software\RustApps\Files";
const RECENT: &str = "Recent";
const KEPT: usize = 6;

/// The program asked for, when it is not this one: each remembers its own folder.
static FOR: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn act_for(program: &str) {
    let _ = FOR.set(program.to_lowercase());
}

fn program() -> String {
    if let Some(p) = FOR.get() {
        return p.clone();
    }
    std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase())).unwrap_or_default()
}
/// The folder this program was last in.
pub fn last() -> Option<PathBuf> {
    reg_text(HKEY_CURRENT_USER, KEY, &program()).map(PathBuf::from).filter(|p| p.is_absolute())
}
pub fn recent() -> Vec<PathBuf> {
    reg_text(HKEY_CURRENT_USER, KEY, RECENT).unwrap_or_default().split('|').map(PathBuf::from).filter(|p| p.is_absolute()).collect()
}
pub fn remember(dir: &Path) {
    let _ = reg_set_text(HKEY_CURRENT_USER, KEY, &program(), &dir.to_string_lossy());
    let mut all = recent();
    all.retain(|o| o != dir);
    all.insert(0, dir.to_path_buf());
    all.truncate(KEPT);
    let text: Vec<String> = all.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let _ = reg_set_text(HKEY_CURRENT_USER, KEY, RECENT, &text.join("|"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, folder: bool, size: u64, changed: i64) -> Item {
        Item { name: name.into(), plain: name.to_lowercase(), folder, size, changed, away: false }
    }
    fn names(all: &[Item]) -> Vec<&str> {
        all.iter().map(|i| i.name.as_str()).collect()
    }

    #[test]
    fn folders_stay_first_in_every_order() {
        let mut all = vec![item("b10.png", false, 5, 30), item("Zeta", true, 0, 1), item("b9.png", false, 9, 10), item("Alfa", true, 0, 2)];
        sort(&mut all, Order { by: By::Name, down: false });
        assert_eq!(names(&all), ["Alfa", "Zeta", "b9.png", "b10.png"]);
        sort(&mut all, Order { by: By::Size, down: true });
        assert_eq!(names(&all), ["Zeta", "Alfa", "b9.png", "b10.png"]);
        sort(&mut all, Order { by: By::Changed, down: true });
        assert_eq!(names(&all), ["Alfa", "Zeta", "b10.png", "b9.png"]);
    }

    #[test]
    fn a_name_gets_the_ending_of_its_kind() {
        let jpg = &["jpg", "jpeg"];
        assert_eq!(with_ending("poza", jpg), "poza.jpg");
        assert_eq!(with_ending("poza.JPEG", jpg), "poza.JPEG");
        assert_eq!(with_ending("poza 1.2", jpg), "poza 1.2.jpg");
        assert_eq!(with_ending("orice", &[]), "orice");
        assert_eq!(change_ending("poza.jpeg", jpg, &["png"]), "poza.png");
        assert_eq!(change_ending("v1.2", jpg, &["png"]), "v1.2.png");
    }

    #[test]
    fn names_windows_refuses_are_known() {
        for good in ["a.txt", "Ședință 1", ".gitignore", "console.log", "COM10"] {
            assert!(can_be_named(good), "{good}");
        }
        for bad in ["", "a/b", "ce?", "con", "nul.txt", "LPT1", "a.", "a ", "x\u{1}"] {
            assert!(!can_be_named(bad), "{bad}");
        }
    }

    #[test]
    fn what_is_typed_becomes_a_path() {
        let dir = Path::new(r"C:\Users\eu\Poze");
        let is = |t: &str| typed(t, dir).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(is("poza.png"), None);
        assert_eq!(is("100% gata"), None);
        assert_eq!(is("d:").as_deref(), Some(r"d:\"));
        assert_eq!(is("..").as_deref(), Some(r"C:\Users\eu"));
        assert_eq!(is(r"..\Muzică\a.mp3").as_deref(), Some(r"C:\Users\eu\Muzică\a.mp3"));
        assert_eq!(is(r#" "E:\un loc\x.pdf" "#).as_deref(), Some(r"E:\un loc\x.pdf"));
        assert_eq!(is(r"\\server\share\dir").as_deref(), Some(r"\\server\share\dir"));
        assert_eq!(is("D:/a/b").as_deref(), Some(r"D:\a\b"));
        assert_eq!(is(r"%USERPROFILE%\x"), std::env::var("USERPROFILE").ok().map(|h| format!(r"{h}\x")));
    }

    #[test]
    fn a_path_is_cut_in_parts_that_lead_somewhere() {
        let p: Vec<(String, String)> = parts(Path::new(r"C:\Users\eu")).into_iter().map(|(n, p)| (n, p.to_string_lossy().into_owned())).collect();
        assert_eq!(p, [("C:".into(), r"C:\".into()), ("Users".into(), r"C:\Users".into()), ("eu".into(), r"C:\Users\eu".into())]);
        let n = parts(Path::new(r"\\server\share\a"));
        assert_eq!(n.len(), 2);
        assert_eq!((n[0].0.as_str(), n[1].0.as_str()), (r"server\share", "a"));
    }

    #[test]
    fn a_folder_is_read_without_what_is_hidden() {
        let dir = std::env::temp_dir().join(format!("comun-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        std::fs::write(dir.join("a.txt"), "abc").unwrap();
        let go = AtomicBool::new(false);
        let Read::Here(all) = read(&dir, false, &go) else { panic!("not read") };
        assert_eq!(all.len(), 2);
        let a = all.iter().find(|i| i.name == "a.txt").unwrap();
        assert_eq!((a.size, a.folder), (3, false));
        assert!((a.changed - util::local_now()).abs() < 120);
        assert!(matches!(read(&dir.join("nu"), false, &go), Read::Missing));
        std::fs::remove_file(dir.join("a.txt")).unwrap();
        std::fs::remove_dir(dir.join("in")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn sizes_and_dates_are_short() {
        assert_eq!((size(0).as_str(), size(1).as_str(), size(1_572_864).replace(',', ".").as_str(), size(3 << 30).replace(',', ".").as_str()), ("0 KB", "1 KB", "1.5 MB", "3.0 GB"));
        assert_eq!(date(20_817 * day::DAY + 57_849), "30.12.2026 16:04");
    }
}
