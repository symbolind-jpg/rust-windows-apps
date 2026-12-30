//! What programs are, in plain words, for the names nobody recognises.

use comun::t;

/// A program's plain name and what it does. `None`: its own name says enough.
pub fn plain(exe: &str) -> Option<(&'static str, &'static str)> {
    let stem = smooth_platform::util::file_stem(exe).to_lowercase();
    if stem == "claude" && exe.contains("claude-code") {
        return Some((t("Claude, sesiunile de lucru"), t("Fiecare conversație deschisă")));
    }
    Some(match stem.as_str() {
        s if s.starts_with("qemu-system") => (t("Emulatorul de Android"), t("Telefonul de probă pentru aplicație")),
        "smooth" => ("Smooth", t("Bara de jos")),
        "arke" => ("Arke", t("Folderele tale")),
        "setari" => ("Settings", t("Fereastra asta")),
        "poze" => ("Photos", t("Pozele tale")),
        "notite" => ("Notes", t("Notițele tale")),
        "filme" => ("Player", t("Filme și muzică")),
        "pdfuri" => ("PDF", t("PDF-uri")),
        "capturi" => ("Capture", t("Capturi și tastele rapide")),
        "ceas" => ("Clock", t("Alarme")),
        "reportofon" => ("Recorder", t("Reportofonul")),
        "forja" => ("Terminal", t("Terminalul")),
        "vizor" => ("Camera", "Camera"),
        "biletele" => ("Sticky", t("Bilețelele de pe ecran")),
        "zile" => ("Calendar", t("Calendarul")),
        "anydesk" => ("AnyDesk", t("Control de la distanță")),
        "rainmeter" => ("Rainmeter", t("Widget-urile de pe desktop")),
        "claude" => ("Claude", t("Asistentul")),
        "opera" => ("Opera", t("Browserul")),
        "chrome" => ("Chrome", t("Browserul")),
        "msedge" => ("Edge", t("Browserul Windows")),
        "msedgewebview2" => (t("Pagini web în alte programe"), t("Folosit de WhatsApp și de altele")),
        "whatsapp.root" | "whatsapp" => ("WhatsApp", t("Mesaje")),
        "discord" => ("Discord", t("Mesaje și voce")),
        "node" => ("Node", t("Rulează site-uri și unelte de lucru")),
        "bun" => ("Bun", t("Rulează site-uri și unelte de lucru")),
        "python" | "pythonw" => ("Python", t("Rulează un script")),
        "com.docker.backend" | "docker desktop" | "com.docker.build" => ("Docker", t("Baza de date pentru lucru")),
        "wslservice" | "wslhost" | "wslrelay" => (t("Linux în Windows"), t("Folosit de Docker")),
        "explorer" => (t("Desktopul Windows"), t("Iconițele de pe desktop")),
        "dwm" => (t("Ecranul Windows"), t("Desenează tot ce vezi")),
        "svchost" => (t("Servicii Windows"), t("Multe lucruri mici, împreună")),
        "msmpeng" => (t("Antivirusul Windows"), t("Verifică fișierele")),
        "searchindexer" | "searchhost" => (t("Căutarea Windows"), t("Ține minte unde sunt fișierele")),
        "sihost" | "startmenuexperiencehost" | "shellexperiencehost" | "runtimebroker" | "applicationframehost" => ("Windows", t("Piese ale ferestrelor")),
        "textinputhost" => (t("Tastatura Windows"), t("Emoji și scris")),
        "ctfmon" => (t("Tastatura Windows"), t("Limbile de scris")),
        "audiodg" => (t("Sunetul Windows"), t("Trece sunetul spre boxe")),
        "lghub" | "lghub_agent" | "lghub_system_tray" => ("Logitech G HUB", t("Mouse și tastatură Logitech")),
        "razerappengine" => ("Razer", t("Căștile și luminile Razer")),
        "wispr flow" => ("Wispr Flow", t("Scrie ce dictezi")),
        "radeonsoftware" | "amdrsserv" | "atieclxx" | "atiesrxx" => ("AMD", t("Placa video")),
        "steam" | "steamwebhelper" => ("Steam", t("Jocuri")),
        "powershell" | "pwsh" | "cmd" | "conhost" | "openconsole" | "windowsterminal" => ("Terminal", t("Comenzi")),
        "code" => ("Visual Studio Code", t("Cod")),
        "cargo" | "rustc" | "link" => ("Rust", t("Construiește un program")),
        _ => return None,
    })
}

/// Programs that must not be ended from here: Windows' own, and the ones that draw your desktop.
pub fn kept(exe: &str) -> bool {
    let lower = exe.to_lowercase();
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
    let stem = smooth_platform::util::file_stem(exe).to_lowercase();
    lower.starts_with(&windows) || lower.contains(r"\windows defender\") || matches!(stem.as_str(), "smooth" | "arke" | "setari")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_and_the_desktop_are_kept() {
        assert!(kept(r"C:\Windows\explorer.exe"));
        assert!(kept(r"C:\WINDOWS\System32\svchost.exe"));
        assert!(kept(r"C:\Users\x\AppData\Local\Programs\Smooth\smooth.exe"));
        assert!(!kept(r"C:\Users\x\AppData\Local\Discord\Discord.exe"));
        assert_eq!(plain(r"D:\sdk\qemu-system-x86_64.exe").map(|p| p.0), Some("Emulatorul de Android"));
    }
}
