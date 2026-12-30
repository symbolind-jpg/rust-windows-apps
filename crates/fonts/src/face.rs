//! Font files: what is in them, and putting them in Windows for this person.

use std::path::{Path, PathBuf};

use smooth_platform::util::{reg_delete, reg_set_text, reg_text};
use ttf_parser::{Face as Parsed, name_id};
use windows::Win32::Foundation::{ERROR_SUCCESS, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{AddFontResourceW, RemoveFontResourceW};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegEnumValueW, RegOpenKeyExW};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SendNotifyMessageW, WM_FONTCHANGE};
use windows::core::{HSTRING, PWSTR};

const OURS: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Fonts";
/// Larger than any font someone has.
const MOST: u64 = 200 << 20;

/// One font of a file; a `.ttc` has more.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub family: String,
    /// The family and the style together, as Windows lists it.
    pub full: String,
    pub weight: u16,
    pub italic: bool,
    pub letters: u16,
    pub romanian: bool,
}

pub struct File {
    pub path: PathBuf,
    pub faces: Vec<Face>,
    pub bytes: Vec<u8>,
}

fn name(f: &Parsed, wanted: &[u16]) -> Option<String> {
    // English first; other languages only when there is nothing else.
    wanted.iter().find_map(|id| {
        let all = || f.names().into_iter().filter(|n| n.name_id == *id && n.is_unicode());
        all().find(|n| n.language_id == 0x409 || n.platform_id == ttf_parser::PlatformId::Unicode).or_else(|| all().next()).and_then(|n| n.to_string()).map(|s| s.trim_matches(['\0', ' ']).to_owned()).filter(|s| !s.is_empty())
    })
}

pub fn read(bytes: &[u8]) -> Vec<Face> {
    // A made-up file may claim any number of fonts.
    (0..ttf_parser::fonts_in_collection(bytes).unwrap_or(1).min(64))
        .filter_map(|i| {
            let f = Parsed::parse(bytes, i).ok()?;
            let family = name(&f, &[name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY])?;
            Some(Face {
                full: name(&f, &[name_id::FULL_NAME]).unwrap_or_else(|| family.clone()),
                family,
                weight: f.weight().to_number(),
                italic: f.is_italic() || f.is_oblique(),
                letters: f.number_of_glyphs(),
                romanian: "ăâîșțĂÂÎȘȚ".chars().all(|c| f.glyph_index(c).is_some()),
            })
        })
        .collect()
}

pub fn open(path: &Path) -> Option<File> {
    if std::fs::metadata(path).ok()?.len() > MOST {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let faces = read(&bytes);
    (!faces.is_empty()).then(|| File { path: path.to_owned(), faces, bytes })
}

/// The fonts this person installed: the name in Windows and the file.
pub fn own() -> Vec<(String, PathBuf)> {
    let mut key = HKEY::default();
    let mut out = vec![];
    // SAFETY: the buffers outlive the calls and their sizes are given.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(OURS), None, KEY_READ, &raw mut key) != ERROR_SUCCESS {
            return out;
        }
        for i in 0.. {
            let mut name = [0u16; 16_384];
            let mut len = name.len() as u32;
            if RegEnumValueW(key, i, Some(PWSTR(name.as_mut_ptr())), &raw mut len, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            let name = String::from_utf16_lossy(&name[..len as usize]);
            if let Some(file) = reg_text(HKEY_CURRENT_USER, OURS, &name) {
                out.push((name, PathBuf::from(file)));
            }
        }
        let _ = RegCloseKey(key);
    }
    out
}

fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Microsoft\Windows\Fonts"))
}

fn tell() {
    // SAFETY: a message without pointers; nobody is waited for.
    unsafe {
        let _ = SendNotifyMessageW(HWND_BROADCAST, WM_FONTCHANGE, WPARAM(0), LPARAM(0));
    }
}

fn listed(f: &File) -> String {
    let names: Vec<&str> = f.faces.iter().map(|f| f.full.as_str()).collect();
    let kind = if f.bytes.starts_with(b"OTTO") { "OpenType" } else { "TrueType" };
    format!("{} ({kind})", names.join(" & "))
}

/// Whether this very font is there for this person already.
pub fn is_installed(f: &File) -> bool {
    let name = listed(f);
    own().iter().any(|(n, p)| *n == name && p.exists())
}

/// Copies the font to this person's fonts and tells the open programs. No administrator is needed.
pub fn install(f: &File) -> std::io::Result<()> {
    let none = || std::io::Error::other("no folder");
    let dir = folder().ok_or_else(none)?;
    std::fs::create_dir_all(&dir)?;
    let (stem, ext) = (f.path.file_stem().ok_or_else(none)?.to_string_lossy().into_owned(), f.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default());
    let name = listed(f);
    let same = |p: &Path| std::fs::read(p).is_ok_and(|b| b == f.bytes);
    // Another font may have the file name; it stays.
    let to = (1..1000).map(|i| dir.join(if i == 1 { format!("{stem}.{ext}") } else { format!("{stem} {i}.{ext}") })).find(|p| !p.exists() || same(p)).ok_or_else(none)?;
    if !to.exists() {
        std::fs::write(&to, &f.bytes)?;
    }
    reg_set_text(HKEY_CURRENT_USER, OURS, &name, &to.to_string_lossy()).map_err(std::io::Error::other)?;
    // SAFETY: the string outlives the call.
    unsafe { AddFontResourceW(&HSTRING::from(to.as_path())) };
    tell();
    Ok(())
}

/// Files of fonts that were taken out while a program was using them.
const LEFT: (&str, &str) = (r"Software\RustApps\Fonts", "Left");

fn left() -> Vec<PathBuf> {
    reg_text(HKEY_CURRENT_USER, LEFT.0, LEFT.1).unwrap_or_default().split('|').filter(|p| !p.is_empty()).map(PathBuf::from).collect()
}

fn keep_left(all: &[PathBuf]) {
    let all: Vec<_> = all.iter().map(|p| p.to_string_lossy()).collect();
    let _ = reg_set_text(HKEY_CURRENT_USER, LEFT.0, LEFT.1, &all.join("|"));
}

/// Takes out one of this person's own fonts; the file goes to the Recycle Bin. `false`: a program
/// is using it, so the file goes the next time, and Windows no longer loads it.
pub fn remove(name: &str, file: &Path) -> bool {
    // Only what is in this person's folder is deleted; a font listed from elsewhere is left there.
    let ours = folder().is_some_and(|d| file.starts_with(d));
    // SAFETY: the string outlives the call.
    while unsafe { RemoveFontResourceW(&HSTRING::from(file)) }.as_bool() {}
    reg_delete(HKEY_CURRENT_USER, OURS, name);
    let gone = !ours || !file.exists() || comun::disk::recycle_quietly(file).is_ok();
    if !gone {
        let mut all = left();
        all.retain(|p| p != file);
        all.push(file.to_owned());
        keep_left(&all);
    }
    tell();
    gone
}

/// The files left behind before, now that nothing may be using them.
pub fn sweep() {
    let was = left();
    if was.is_empty() {
        return;
    }
    let used = own();
    let still: Vec<PathBuf> = was
        .into_iter()
        // One that was installed again since stays, and so does whatever is not in the fonts folder.
        .filter(|p| folder().is_some_and(|d| p.parent() == Some(&d)) && !used.iter().any(|(_, u)| u == p))
        .filter(|p| p.exists() && comun::disk::recycle_quietly(p).is_err())
        .collect();
    keep_left(&still);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_font_is_read() {
        let bytes = std::fs::read(r"C:\Windows\Fonts\arialbi.ttf").unwrap();
        let f = &read(&bytes)[0];
        assert_eq!((f.family.as_str(), f.full.as_str(), f.weight, f.italic, f.romanian), ("Arial", "Arial Bold Italic", 700, true, true));
    }

    #[test]
    fn what_is_not_a_font_is_nothing() {
        assert!(read(b"ttcf\x00\x01\x00\x00\x00\x00\x00\x01\x00\xff\xff\xff").is_empty());
        assert!(read(b"").is_empty());
    }
}
