//! Keyboard layouts: the ones used, all the ones Windows has, adding and removing.

use smooth_platform::util::{reg_keys, reg_text, text};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::Globalization::{LCIDToLocaleName, GetLocaleInfoEx, LOCALE_SENGLISHLANGUAGENAME, LOCALE_SNATIVELANGUAGENAME};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::core::{BOOL, HSTRING, PCWSTR, w};

const ALL: &str = r"SYSTEM\CurrentControlSet\Control\Keyboard Layouts";
const MINE: &str = r"Keyboard Layout\Preload";
const INSTEAD: &str = r"Keyboard Layout\Substitutes";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The number of the language, and the number of the layout: "0418" and "00010418".
    pub language: String,
    pub id: String,
    /// "Romanian (Standard)"
    pub name: String,
    /// "română"
    pub of: String,
}

fn hex(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The language of the last four digits, as its speakers call it and in English.
fn language(id: &str) -> (String, String) {
    let Some(n) = id.get(id.len().saturating_sub(4)..).and_then(|n| u32::from_str_radix(n, 16).ok()) else { return Default::default() };
    let mut name = [0u16; 85];
    // SAFETY: buffers of ours.
    unsafe {
        if LCIDToLocaleName(n, Some(&mut name), 0) == 0 {
            return Default::default();
        }
        let of = |what| {
            let mut b = [0u16; 80];
            GetLocaleInfoEx(PCWSTR(name.as_ptr()), what, Some(&mut b));
            text(&b)
        };
        (of(LOCALE_SNATIVELANGUAGENAME), of(LOCALE_SENGLISHLANGUAGENAME))
    }
}

fn describe(id: &str, language_id: &str) -> Layout {
    let path = format!(r"{ALL}\{id}");
    let named = reg_text(HKEY_LOCAL_MACHINE, &path, "Layout Display Name").and_then(|n| {
        let mut b = [0u16; 256];
        // SAFETY: the string and the buffer outlive the call.
        unsafe { SHLoadIndirectString(&HSTRING::from(n), &mut b, None) }.is_ok().then(|| text(&b))
    });
    let name = named.or_else(|| reg_text(HKEY_LOCAL_MACHINE, &path, "Layout Text")).unwrap_or_else(|| id.to_owned());
    let (native, english) = language(language_id);
    let of = if native.eq_ignore_ascii_case(&english) || english.is_empty() { native } else { format!("{native}, {english}") };
    Layout { language: language_id.to_uppercase(), id: id.to_owned(), name, of }
}

/// The ones the keyboard goes through, the first one first.
pub fn mine() -> Vec<Layout> {
    (1..50)
        .map_while(|i| reg_text(HKEY_CURRENT_USER, MINE, &i.to_string()))
        .filter(|k| hex(k))
        .map(|k| {
            let real = reg_text(HKEY_CURRENT_USER, INSTEAD, &k).filter(|r| hex(r)).unwrap_or_else(|| k.clone());
            describe(&real, &k[4..])
        })
        .collect()
}

/// Every layout Windows has, by name.
pub fn every() -> Vec<Layout> {
    let mut all: Vec<Layout> = reg_keys(HKEY_LOCAL_MACHINE, ALL).into_iter().filter(|k| hex(k)).map(|k| describe(&k, &k[4..])).filter(|l| !l.of.is_empty()).collect();
    all.sort_by_key(|l| l.name.to_lowercase());
    all
}

type Install = unsafe extern "system" fn(PCWSTR, u32) -> BOOL;
/// Takes it away instead of adding it.
const UNINSTALL: u32 = 1;

/// Windows documents this one, but only by name.
fn install(l: &Layout, how: u32) -> bool {
    if !hex(&l.id) || l.language.len() != 4 {
        return false;
    }
    // SAFETY: the signature is the documented one; the library is let go after the call.
    unsafe {
        let Ok(input) = LoadLibraryExW(w!("input.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return false };
        let done = GetProcAddress::<_>(input, windows::core::s!("InstallLayoutOrTip")).is_some_and(|f| {
            let f = std::mem::transmute::<unsafe extern "system" fn() -> isize, Install>(f);
            let which = HSTRING::from(format!("{}:{}", l.language, l.id));
            f(PCWSTR(which.as_ptr()), how).as_bool()
        });
        let _ = FreeLibrary(HMODULE(input.0));
        done
    }
}

pub fn add(l: &Layout) -> bool {
    install(l, 0)
}
/// The last one stays: without any, nothing could be typed.
pub fn remove(l: &Layout) -> bool {
    mine().len() > 1 && install(l, UNINSTALL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_types_in_something() {
        let (mine, all) = (mine(), every());
        assert!(!mine.is_empty() && all.len() > 50);
        assert!(mine.iter().all(|m| all.iter().any(|a| a.id.eq_ignore_ascii_case(&m.id))), "{mine:?}");
        assert!(all.iter().all(|l| !l.name.is_empty() && !l.name.starts_with('@')));
        assert!(language("0418").1.starts_with("Romanian"));
    }

    #[test]
    fn nonsense_is_never_installed() {
        let bad = Layout { language: "0418".into(), id: "x; y".into(), name: String::new(), of: String::new() };
        assert!(!install(&bad, 0));
    }
}
