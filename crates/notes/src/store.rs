//! Notes and text files on the disk: plain `.txt`, one for each note, so any program reads them.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar, WideCharToMultiByte};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::core::BOOL;

/// Larger files belong in a program made for them.
const LARGEST: u64 = 30 << 20;

/// How the letters are written in a file; kept as found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Letters {
    Utf8,
    Utf8Marked,
    Utf16,
    Utf16Swapped,
    /// The older way of Windows, one byte a letter.
    Old,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Form {
    pub letters: Letters,
    pub crlf: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self { letters: Letters::Utf8, crlf: true }
    }
}

fn from_old(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    // SAFETY: the second call writes at most what the first one counted.
    unsafe {
        let n = MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None);
        let mut wide = vec![0u16; usize::try_from(n).ok()?];
        let n = MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut wide));
        wide.truncate(usize::try_from(n).ok()?);
        Some(String::from_utf16_lossy(&wide))
    }
}

/// `None` when a letter has no place in the older way.
fn to_old(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() {
        return Some(vec![]);
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: as above.
    unsafe {
        let n = WideCharToMultiByte(CP_ACP, 0, &wide, None, None, None);
        let (mut out, mut lost) = (vec![0u8; usize::try_from(n).ok()?], BOOL(0));
        let n = WideCharToMultiByte(CP_ACP, 0, &wide, Some(&mut out), None, Some(&raw mut lost));
        out.truncate(usize::try_from(n).ok()?);
        // Some letters are quietly swapped for a look-alike, so it is read back too.
        (!lost.as_bool() && from_old(&out)? == text).then_some(out)
    }
}

/// The text, its lines ending in `\n`; `None`: this is no text.
pub fn decode(bytes: &[u8]) -> Option<(String, Form)> {
    let wide = |swapped: bool| {
        let units: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|c| if swapped { u16::from_be_bytes(*c) } else { u16::from_le_bytes(*c) }).collect();
        String::from_utf16(&units).ok()
    };
    let (text, letters) = if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        (std::str::from_utf8(rest).ok()?.to_owned(), Letters::Utf8Marked)
    } else if bytes.starts_with(&[0xff, 0xfe]) {
        (wide(false)?, Letters::Utf16)
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        (wide(true)?, Letters::Utf16Swapped)
    } else if bytes.contains(&0) {
        return None;
    } else if let Ok(t) = std::str::from_utf8(bytes) {
        (t.to_owned(), Letters::Utf8)
    } else {
        (from_old(bytes)?, Letters::Old)
    };
    let (crlf, all) = (text.matches("\r\n").count(), text.matches('\n').count());
    let form = Form { letters, crlf: crlf * 2 > all || all == 0 };
    Some((if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text }, form))
}

pub fn encode(text: &str, form: Form) -> Vec<u8> {
    let text = if form.crlf { text.replace('\n', "\r\n") } else { text.to_owned() };
    let marked = |t: &str| [&[0xef, 0xbb, 0xbf], t.as_bytes()].concat();
    match form.letters {
        Letters::Utf8 => text.into_bytes(),
        Letters::Utf8Marked => marked(&text),
        Letters::Utf16 => [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect(),
        Letters::Utf16Swapped => [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_be_bytes).collect(),
        // A letter the older way does not have: better the newer way than a question mark.
        Letters::Old => to_old(&text).unwrap_or_else(|| marked(&text)),
    }
}

pub fn changed(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

pub enum Opened {
    Text(String, Form, Option<SystemTime>),
    TooLarge,
    NotText,
    Missing,
}

pub fn open(path: &Path) -> Opened {
    match std::fs::metadata(path) {
        Ok(m) if m.len() > LARGEST => return Opened::TooLarge,
        Ok(m) if m.is_file() => {}
        _ => return Opened::Missing,
    }
    let when = changed(path);
    match std::fs::read(path) {
        Ok(b) => decode(&b).map_or(Opened::NotText, |(t, f)| Opened::Text(t, f, when)),
        Err(_) => Opened::Missing,
    }
}

#[derive(Clone, Debug)]
pub struct Note {
    pub path: PathBuf,
    pub text: String,
    pub form: Form,
    pub when: Option<SystemTime>,
}

fn is_note(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("md"))
}

pub fn title(text: &str) -> &str {
    text.lines().map(bare).find(|l| !l.is_empty()).unwrap_or_default()
}
/// The first words after the title.
pub fn preview(text: &str) -> &str {
    text.lines().map(bare).filter(|l| !l.is_empty()).nth(1).unwrap_or_default()
}
fn bare(line: &str) -> &str {
    line.trim().trim_start_matches(['☐', '☑', '#', '•', ' '])
}

/// What a note's file is called: its title, without what Windows does not take in a name.
pub fn file_stem(text: &str) -> String {
    let clean: String = title(text).chars().map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { ' ' } else { c }).collect();
    let mut name = String::new();
    for word in clean.split_whitespace() {
        if name.chars().count() + word.chars().count() > 60 {
            if name.is_empty() {
                name = word.chars().take(60).collect();
            }
            break;
        }
        if !name.is_empty() {
            name.push(' ');
        }
        name.push_str(word);
    }
    let name = name.trim_matches(['.', ' ']).to_owned();
    let upper = name.split('.').next().unwrap_or_default().trim().to_uppercase();
    let taken = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") || ((upper.starts_with("COM") || upper.starts_with("LPT")) && upper.len() == 4 && upper.ends_with(|c: char| c.is_ascii_digit()));
    if name.is_empty() {
        comun::t("Notiță").into()
    } else if taken {
        comun::f("Notiță {}", &[&name])
    } else {
        name
    }
}

/// Whether the file is named after its title, so its name may follow the title.
pub fn named_after(path: &Path, text: &str) -> bool {
    let (stem, own) = (path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), file_stem(text));
    stem == own || stem.strip_prefix(&format!("{own} (")).and_then(|r| r.strip_suffix(')')).is_some_and(|n| n.parse::<u32>().is_ok())
}

/// A name in the folder nobody has.
pub fn free(dir: &Path, stem: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.txt"));
    if !first.exists() {
        return first;
    }
    (2..).map(|i| dir.join(format!("{stem} ({i}).txt"))).find(|p| !p.exists()).unwrap_or(first)
}

pub fn notes(dir: &Path) -> Vec<Note> {
    let mut all: Vec<Note> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_note(p))
        .filter_map(|path| match open(&path) {
            Opened::Text(text, form, when) => Some(Note { path, text, form, when }),
            _ => None,
        })
        .collect();
    sort(&mut all);
    all
}
/// The last written first.
pub fn sort(all: &mut [Note]) {
    all.sort_by(|a, b| b.when.cmp(&a.when).then_with(|| a.path.cmp(&b.path)));
}

fn local(t: SystemTime) -> Option<SYSTEMTIME> {
    let ticks = t.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs().checked_add(11_644_473_600)?.checked_mul(10_000_000)?;
    let (mut utc, mut s) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: plain structures in and out.
    unsafe {
        FileTimeToSystemTime(&FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 }, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut s).ok()?;
    }
    Some(s)
}

/// "20:14" today, "ieri", "12 dec." this year, "12.12.2025" before.
pub fn when(t: Option<SystemTime>) -> String {
    const MONTHS: [&str; 12] = ["ian.", "feb.", "mar.", "apr.", "mai", "iun.", "iul.", "aug.", "sept.", "oct.", "nov.", "dec."];
    let now = SystemTime::now();
    let (Some(s), Some(n)) = (t.and_then(local), local(now)) else { return String::new() };
    let day = |d: &SYSTEMTIME| (d.wYear, d.wMonth, d.wDay);
    if day(&s) == day(&n) {
        format!("{:02}:{:02}", s.wHour, s.wMinute)
    } else if now.checked_sub(Duration::from_hours(24)).and_then(local).is_some_and(|y| day(&y) == day(&s)) {
        "ieri".into()
    } else if s.wYear == n.wYear {
        format!("{} {}", s.wDay, MONTHS.get(usize::from(s.wMonth).saturating_sub(1)).unwrap_or(&""))
    } else {
        format!("{:02}.{:02}.{}", s.wDay, s.wMonth, s.wYear)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_written_back_byte_for_byte() {
        let utf16: Vec<u8> = [0xfeff].into_iter().chain("ș\r\nb".encode_utf16()).flat_map(u16::to_le_bytes).collect();
        let swapped: Vec<u8> = [0xfeff].into_iter().chain("ș\nb".encode_utf16()).flat_map(u16::to_be_bytes).collect();
        let files: [&[u8]; 7] = [b"", "ăâîșț\r\nx\r\n".as_bytes(), b"a\nb\n", b"\xef\xbb\xbfa\r\n", b"caf\xe9\r\nx", &utf16, &swapped];
        for f in files {
            let (text, form) = decode(f).unwrap();
            assert!(!text.contains('\r'));
            assert_eq!(encode(&text, form), f, "{text:?} {form:?}");
        }
    }

    #[test]
    fn letters_the_older_way_lacks_are_not_lost() {
        let (text, form) = decode(b"caf\xe9").unwrap();
        assert_eq!(form.letters, Letters::Old);
        let out = encode(&format!("{text} ☐ 😀"), form);
        assert_eq!(decode(&out).unwrap().0, format!("{text} ☐ 😀"));
    }

    #[test]
    fn a_program_is_no_text() {
        assert!(decode(b"MZ\x90\0\x03\0\0\0").is_none());
    }

    #[test]
    fn a_title_makes_a_name_windows_takes() {
        assert_eq!(file_stem("\n☐ Lapte: 2/3?\nouă"), "Lapte 2 3");
        assert_eq!(file_stem("   "), comun::t("Notiță"));
        assert_eq!(file_stem("con"), comun::f("Notiță {}", &[&"con"]));
        assert_eq!(file_stem("..ceva.."), "ceva");
        assert!(file_stem(&"ș".repeat(300)).chars().count() == 60);
        assert_eq!((title("# A\n\nb"), preview("# A\n\nb")), ("A", "b"));
    }

    #[test]
    fn only_a_name_taken_from_the_title_follows_it() {
        assert!(named_after(Path::new(r"C:\n\Lapte (2).txt"), "Lapte\n"));
        assert!(!named_after(Path::new(r"C:\n\parole.txt"), "wifi acasă"));
    }
}
