//! Which program opens which files. Only read: Windows lets nobody but the person change it, on
//! its own page.

use comun::t;
use windows::Win32::UI::Shell::{ASSOCF_INIT_IGNOREUNKNOWN, ASSOCF_NONE, ASSOCSTR, ASSOCSTR_EXECUTABLE, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW};
use windows::core::{HSTRING, PCWSTR, PWSTR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kind {
    pub name: &'static str,
    pub about: &'static str,
    /// The program's own name and file; both empty when nothing opens it.
    pub program: String,
    pub exe: String,
}

fn kinds() -> [(&'static str, &'static str, &'static str); 11] {
    [
    ("http", t("Pagini de internet"), t("Linkurile din orice program")),
    ("mailto", t("Scris un e-mail"), t("Când apeși pe o adresă de e-mail")),
    (".pdf", "PDF", ""),
    (".jpg", t("Poze"), "JPG"),
    (".png", t("Imagini"), "PNG"),
    (".mp4", t("Filme"), "MP4"),
    (".mp3", t("Muzică"), "MP3"),
    (".txt", t("Text simplu"), "TXT"),
    (".docx", t("Documente Word"), "DOCX"),
    (".xlsx", t("Tabele Excel"), "XLSX"),
    (".zip", t("Arhive"), "ZIP"),
    ]
}

fn ask(what: &str, which: ASSOCSTR) -> String {
    let mut b = [0u16; 1024];
    let mut n = b.len() as u32;
    let flags = if which == ASSOCSTR_EXECUTABLE { ASSOCF_NONE } else { ASSOCF_INIT_IGNOREUNKNOWN };
    // SAFETY: the string and the buffer outlive the call.
    let done = unsafe { AssocQueryStringW(flags, which, &HSTRING::from(what), PCWSTR::null(), Some(PWSTR(b.as_mut_ptr())), &raw mut n) };
    if done.is_ok() { smooth_platform::util::text(&b) } else { String::new() }
}

pub fn read() -> Vec<Kind> {
    kinds()
        .into_iter()
        .map(|(what, name, about)| {
            let exe = ask(what, ASSOCSTR_EXECUTABLE);
            let program = crate::names::plain(&exe).map_or_else(|| ask(what, ASSOCSTR_FRIENDLYAPPNAME), |n| n.0.to_owned());
            // The box that asks "with what?" is not a program that opens anything.
            let none = exe.to_lowercase().ends_with("openwith.exe") || program.is_empty();
            Kind { name, about, program: if none { String::new() } else { program }, exe: if none { String::new() } else { exe } }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn links_are_opened_by_something() {
        let all = super::read();
        assert_eq!(all.len(), super::kinds().len());
        assert!(!all[0].program.is_empty());
    }
}
