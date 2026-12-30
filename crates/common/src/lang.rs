//! The words on the screen: written in Romanian in the code, shown in English to everyone else.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;

use smooth_platform::util;
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayoutList, HKL};

const KEY: &str = r"Software\RustApps";
const NAME: &str = "Limba";
const ROMANIAN: u32 = 0x18;

/// Every text and its English, one pair to two lines, with an empty line between pairs. A file for
/// each program, and one for what they share.
const ENGLISH: &[&str] = &[
    include_str!("english/app.txt"),
    include_str!("english/archive.txt"),
    include_str!("english/backup.txt"),
    include_str!("english/calendar.txt"),
    include_str!("english/camera.txt"),
    include_str!("english/clock.txt"),
    include_str!("english/common.txt"),
    include_str!("english/desktop.txt"),
    include_str!("english/documents.txt"),
    include_str!("english/files.txt"),
    include_str!("english/films.txt"),
    include_str!("english/fonts.txt"),
    include_str!("english/notes.txt"),
    include_str!("english/pdf.txt"),
    include_str!("english/photos.txt"),
    include_str!("english/recorder.txt"),
    include_str!("english/shots.txt"),
    include_str!("english/stickies.txt"),
    include_str!("english/terminal.txt"),
];

fn pairs() -> impl Iterator<Item = Vec<&'static str>> {
    ENGLISH.iter().flat_map(|f| f.lines().collect::<Vec<_>>().split(|l| l.is_empty()).filter(|p| !p.is_empty()).map(<[_]>::to_vec).collect::<Vec<_>>())
}

/// Romanian when chosen; when nothing was chosen, for those whose Windows or keyboard is.
pub fn romanian() -> bool {
    static RO: OnceLock<bool> = OnceLock::new();
    *RO.get_or_init(|| {
        #[cfg(feature = "proba")]
        if let Ok(l) = std::env::var("PROBA_LIMBA") {
            return l == "ro";
        }
        chosen().unwrap_or_else(at_home)
    })
}

fn at_home() -> bool {
    let mut all = [HKL::default(); 32];
    // SAFETY: plain calls that fill the list given.
    let (shown, n) = unsafe { (GetUserDefaultUILanguage(), GetKeyboardLayoutList(Some(&mut all))) };
    let ours = |id: u32| id & 0x3ff == ROMANIAN;
    ours(u32::from(shown)) || all[..usize::try_from(n).unwrap_or(0).min(32)].iter().any(|k| ours(k.0 as usize as u32))
}

/// What was chosen: `true` for Romanian.
pub fn chosen() -> Option<bool> {
    util::reg_u32(HKEY_CURRENT_USER, KEY, NAME).map(|v| v == 1)
}

/// Kept for all the programs; each takes it up when it next starts.
pub fn choose(romanian: bool) -> bool {
    util::reg_set_u32(HKEY_CURRENT_USER, KEY, NAME, if romanian { 1 } else { 2 }).is_ok()
}

fn table() -> &'static HashMap<&'static str, &'static str> {
    static ALL: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    ALL.get_or_init(|| pairs().filter_map(|p| Some((*p.first()?, *p.get(1)?))).collect())
}

/// The text in the language of whoever looks.
pub fn t(ro: &'static str) -> &'static str {
    if romanian() { ro } else { table().get(ro).copied().unwrap_or(ro) }
}

/// Its English, whatever the language now.
pub fn english(ro: &'static str) -> &'static str {
    table().get(ro).copied().unwrap_or(ro)
}

fn fill(text: &str, with: &[&dyn Display]) -> String {
    let mut parts = text.split("{}");
    let mut out = parts.next().unwrap_or_default().to_owned();
    let mut with = with.iter();
    for p in parts {
        if let Some(w) = with.next() {
            out += &w.to_string();
        }
        out += p;
    }
    out
}

/// The same, with a value in the place of each `{}`, in order.
pub fn f(ro: &'static str, with: &[&dyn Display]) -> String {
    fill(t(ro), with)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_take_their_places() {
        assert_eq!(fill("Pagina {} din {}", &[&2, &"9"]), "Pagina 2 din 9");
        assert_eq!(fill("gata", &[]), "gata");
    }

    #[test]
    fn every_pair_is_whole_and_keeps_its_places() {
        for p in pairs() {
            assert_eq!(p.len(), 2, "{p:?}");
            assert_eq!(p[0].matches("{}").count(), p[1].matches("{}").count(), "{p:?}");
        }
        assert!(!table().is_empty());
    }

    /// One table for all the programs: a text cannot mean two things.
    #[test]
    fn a_text_has_one_english() {
        let mut known = HashMap::new();
        let twice: Vec<_> = pairs().filter(|p| known.insert(p[0], p[1]).is_some_and(|was| was != p[1])).collect();
        assert!(twice.is_empty(), "{twice:#?}");
    }

    /// Reads the code of all the programs for `t("…")` and `f("…")`.
    #[test]
    fn every_text_in_the_code_has_its_english() {
        fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    files(&p, out);
                } else if p.extension().is_some_and(|e| e == "rs") {
                    out.push(p);
                }
            }
        }
        let mut all = vec![];
        for e in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/..")).unwrap().flatten() {
            let of = std::fs::read_to_string(e.path().join("Cargo.toml")).unwrap_or_default();
            if of.contains("comun") {
                files(&e.path().join("src"), &mut all);
            }
        }
        let mut missing = vec![];
        for p in all.iter().filter(|p| !p.ends_with("lang.rs")) {
            let code = std::fs::read_to_string(p).unwrap();
            for call in ["t(\"", "f(\""] {
                for (at, _) in code.match_indices(call) {
                    if code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.') {
                        continue;
                    }
                    let mut text = String::new();
                    let mut rest = code[at + call.len()..].chars();
                    while let Some(c) = rest.next().filter(|c| *c != '"') {
                        text.push(if c == '\\' { match rest.next() { Some('n') => '\n', Some(c) => c, None => break } } else { c });
                    }
                    if !table().contains_key(text.as_str()) {
                        missing.push(format!("{}: {text}", p.file_name().unwrap().to_string_lossy()));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{} without English:\n{}", missing.len(), missing.join("\n"));
    }
}
