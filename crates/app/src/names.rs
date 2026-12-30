//! What programs are, in plain words, for the names nobody recognises.

/// A program's plain name and what it does. `None`: its own name says enough.
pub fn plain(exe: &str) -> Option<(&'static str, &'static str)> {
    let stem = smooth_platform::util::file_stem(exe).to_lowercase();
    if stem == "claude" && exe.contains("claude-code") {
        return Some(("Claude, sesiunile de lucru", "Fiecare conversație deschisă"));
    }
    Some(match stem.as_str() {
        s if s.starts_with("qemu-system") => ("Emulatorul de Android", "Telefonul de probă pentru aplicație"),
        "smooth" => ("Smooth", "Bara de jos"),
        "arke" => ("Arke", "Folderele tale"),
        "setari" => ("Settings", "Fereastra asta"),
        "poze" => ("Photos", "Pozele tale"),
        "notite" => ("Notes", "Notițele tale"),
        "filme" => ("Player", "Filme și muzică"),
        "pdfuri" => ("PDF", "PDF-uri"),
        "capturi" => ("Capture", "Capturi și tastele rapide"),
        "ceas" => ("Clock", "Alarme"),
        "reportofon" => ("Recorder", "Reportofonul"),
        "forja" => ("Terminal", "Terminalul"),
        "vizor" => ("Camera", "Camera"),
        "biletele" => ("Sticky", "Bilețelele de pe ecran"),
        "zile" => ("Calendar", "Calendarul"),
        "anydesk" => ("AnyDesk", "Control de la distanță"),
        "rainmeter" => ("Rainmeter", "Widget-urile de pe desktop"),
        "claude" => ("Claude", "Asistentul"),
        "opera" => ("Opera", "Browserul"),
        "chrome" => ("Chrome", "Browserul"),
        "msedge" => ("Edge", "Browserul Windows"),
        "msedgewebview2" => ("Pagini web în alte programe", "Folosit de WhatsApp și de altele"),
        "whatsapp.root" | "whatsapp" => ("WhatsApp", "Mesaje"),
        "discord" => ("Discord", "Mesaje și voce"),
        "node" => ("Node", "Rulează site-uri și unelte de lucru"),
        "bun" => ("Bun", "Rulează site-uri și unelte de lucru"),
        "python" | "pythonw" => ("Python", "Rulează un script"),
        "com.docker.backend" | "docker desktop" | "com.docker.build" => ("Docker", "Baza de date pentru lucru"),
        "wslservice" | "wslhost" | "wslrelay" => ("Linux în Windows", "Folosit de Docker"),
        "explorer" => ("Desktopul Windows", "Iconițele de pe desktop"),
        "dwm" => ("Ecranul Windows", "Desenează tot ce vezi"),
        "svchost" => ("Servicii Windows", "Multe lucruri mici, împreună"),
        "msmpeng" => ("Antivirusul Windows", "Verifică fișierele"),
        "searchindexer" | "searchhost" => ("Căutarea Windows", "Ține minte unde sunt fișierele"),
        "sihost" | "startmenuexperiencehost" | "shellexperiencehost" | "runtimebroker" | "applicationframehost" => ("Windows", "Piese ale ferestrelor"),
        "textinputhost" => ("Tastatura Windows", "Emoji și scris"),
        "ctfmon" => ("Tastatura Windows", "Limbile de scris"),
        "audiodg" => ("Sunetul Windows", "Trece sunetul spre boxe"),
        "lghub" | "lghub_agent" | "lghub_system_tray" => ("Logitech G HUB", "Mouse și tastatură Logitech"),
        "razerappengine" => ("Razer", "Căștile și luminile Razer"),
        "wispr flow" => ("Wispr Flow", "Scrie ce dictezi"),
        "radeonsoftware" | "amdrsserv" | "atieclxx" | "atiesrxx" => ("AMD", "Placa video"),
        "steam" | "steamwebhelper" => ("Steam", "Jocuri"),
        "powershell" | "pwsh" | "cmd" | "conhost" | "openconsole" | "windowsterminal" => ("Terminal", "Comenzi"),
        "code" => ("Visual Studio Code", "Cod"),
        "cargo" | "rustc" | "link" => ("Rust", "Construiește un program"),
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
