//! What the pages ask of Windows and `smooth-platform` does not have: startup programs, the look
//! switches, refresh rates, what a program calls itself, ending one.

use std::collections::HashMap;
use std::path::Path;

use comun::t;
use smooth_platform::util::{reg_bytes, reg_keys, reg_set_u32, reg_text, reg_u32, text};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const PACKAGED: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";
const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

/// Where Windows keeps whether a startup program is on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Kept {
    /// A value under `StartupApproved`: this list, this name, for this user or for everyone.
    Approved { list: &'static str, name: String, everyone: bool },
    /// A Store app's startup task: its `State`.
    Task(String),
}

/// A program that starts with Windows.
#[derive(Clone, Debug, PartialEq)]
pub struct Startup {
    pub name: String,
    /// The program, when it can be told.
    pub exe: String,
    /// What to ask the icon of.
    pub icon: String,
    pub on: bool,
    /// Whether it was on when the page was opened: a row stays where it is while it is switched,
    /// so a second click never lands on its neighbour.
    pub was_on: bool,
    pub kept: Kept,
}

impl Startup {
    /// Entries for all accounts are changed by an administrator only.
    pub fn locked(&self) -> bool {
        matches!(self.kept, Kept::Approved { everyone: true, .. })
    }
}

/// The names and texts of the values of a key.
fn values(root: HKEY, path: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut key = HKEY::default();
    // SAFETY: the buffers outlive the calls and their sizes are passed with them.
    unsafe {
        if RegOpenKeyExW(root, &HSTRING::from(path), None, KEY_READ, &mut key).is_err() {
            return out;
        }
        for i in 0.. {
            let (mut name, mut n) = ([0u16; 512], 512u32);
            let r = RegEnumValueW(key, i, Some(PWSTR(name.as_mut_ptr())), &mut n, None, None, None, None);
            if r != ERROR_SUCCESS {
                break;
            }
            let name = String::from_utf16_lossy(&name[..n as usize]);
            if let Some(v) = reg_text(root, path, &name) {
                out.push((name, v));
            }
        }
        let _ = RegCloseKey(key);
    }
    out
}

/// The program at the start of a command line.
fn program(command: &str) -> String {
    let c = command.trim();
    if let Some(rest) = c.strip_prefix('"') {
        return rest.split('"').next().unwrap_or_default().to_owned();
    }
    let lower = c.to_lowercase();
    match lower.find(".exe") {
        Some(at) if lower.is_char_boundary(at + 4) && c.is_char_boundary(at + 4) => c[..at + 4].to_owned(),
        _ => c.split(' ').next().unwrap_or_default().to_owned(),
    }
}

/// Windows writes an even first byte for "on" and an odd one for "off"; nothing at all is "on".
pub fn approved(bytes: Option<&[u8]>) -> bool {
    bytes.and_then(|b| b.first()).is_none_or(|b| b & 1 == 0)
}

fn root(everyone: bool) -> HKEY {
    if everyone { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER }
}

/// Everything that starts with Windows, on or off, by name.
pub fn startups() -> Vec<Startup> {
    let mut out: Vec<Startup> = vec![];
    for (everyone, path, list) in [(false, RUN, "Run"), (true, RUN, "Run"), (true, RUN32, "Run32")] {
        for (name, command) in values(root(everyone), path) {
            let exe = program(&command);
            let on = approved(reg_bytes(root(everyone), &format!("{APPROVED}\\{list}"), &name).as_deref());
            out.push(Startup { name: shown_name(&name, &exe), icon: exe.clone(), exe, on, was_on: on, kept: Kept::Approved { list, name, everyone } });
        }
    }
    for (everyone, var) in [(false, "APPDATA"), (true, "ProgramData")] {
        let Ok(base) = std::env::var(var) else { continue };
        let dir = Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let on = approved(reg_bytes(root(everyone), &format!("{APPROVED}\\StartupFolder"), &name).as_deref());
            let shown = name.rsplit_once('.').map_or(name.as_str(), |n| n.0).to_owned();
            let icon = f.path().to_string_lossy().into_owned();
            out.push(Startup { name: shown, exe: String::new(), icon, on, was_on: on, kept: Kept::Approved { list: "StartupFolder", name, everyone } });
        }
    }
    for package in reg_keys(HKEY_CURRENT_USER, PACKAGED) {
        let path = format!("{PACKAGED}\\{package}");
        for task in reg_keys(HKEY_CURRENT_USER, &path) {
            let path = format!("{path}\\{task}");
            if reg_u32(HKEY_CURRENT_USER, &path, "UserEnabledStartupOnce").is_none() {
                continue;
            }
            // 0 off, 1 off by the user, 2 on; 3 and 4 are an administrator's choice.
            let Some(state @ 0..=2) = reg_u32(HKEY_CURRENT_USER, &path, "State") else { continue };
            out.push(Startup { name: package_name(&package), exe: String::new(), icon: package.clone(), on: state == 2, was_on: state == 2, kept: Kept::Task(path) });
        }
    }
    out.sort_by_key(|s| (!s.on, s.name.to_lowercase()));
    out
}

/// Store apps, and programs started by their updater, get the icon of the installed app.
pub fn better_icons(all: &mut [Startup], installed: &[smooth_platform::apps::App]) {
    for s in all {
        let found = match &s.kept {
            Kept::Task(_) => installed.iter().find(|a| a.id.split('!').next() == Some(s.icon.as_str())),
            Kept::Approved { .. } if s.exe.to_lowercase().ends_with("update.exe") => installed.iter().find(|a| a.name.eq_ignore_ascii_case(&s.name)),
            Kept::Approved { .. } => None,
        };
        if let Some(a) = found {
            s.icon.clone_from(&a.id);
        }
    }
}

/// "Microsoft.WindowsTerminal_8wekyb3d8bbwe" as people know it.
fn package_name(package: &str) -> String {
    let full = package.split('_').next().unwrap_or(package);
    match full {
        "Microsoft.WindowsTerminal" => "Terminal".into(),
        "5319275A.WhatsAppDesktop" => "WhatsApp".into(),
        "9426MICRO-STARINTERNATION.MSICenter" => "MSI Center".into(),
        "com.notion.app.desktop.notion" => "Notion".into(),
        "TradingView.Desktop" => "TradingView".into(),
        "OpenAI.Codex" => "ChatGPT / Codex".into(),
        other => other.rsplit('.').next().unwrap_or(other).to_owned(),
    }
}

/// The value's name, or what the program calls itself when the name is one for machines.
fn shown_name(name: &str, exe: &str) -> String {
    match name {
        "Opera Stable" => return "Opera".into(),
        "utweb" => return "uTorrent Web".into(),
        "SecurityHealth" => return t("Securitate Windows (iconița)").into(),
        "RtkAudUService" => return t("Realtek, sunetul plăcii de bază").into(),
        "LGHUB" => return "Logitech G HUB".into(),
        "RazerAppEngine" => return "Razer Synapse".into(),
        "AMDNoiseSuppression" => return t("AMD, curăță zgomotul microfonului").into(),
        _ => {}
    }
    for (start, shown) in [("MicrosoftEdgeAutoLaunch", "Microsoft Edge"), ("GoogleChromeAutoLaunch", "Google Chrome")] {
        if name.starts_with(start) {
            return shown.into();
        }
    }
    if name.len() > 40 { about(exe).unwrap_or_else(|| name.to_owned()) } else { name.to_owned() }
}

/// Turns a startup program on or off. Nothing is deleted: Task Manager shows the same state.
pub fn set_startup(kept: &Kept, on: bool) -> bool {
    match kept {
        Kept::Approved { everyone: true, .. } => false,
        Kept::Task(path) => reg_set_u32(HKEY_CURRENT_USER, path, "State", if on { 2 } else { 1 }).is_ok(),
        Kept::Approved { list, name, .. } => {
            let mut b = [0u8; 12];
            b[0] = if on { 2 } else { 3 };
            if !on {
                // SAFETY: no arguments.
                let t = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
                b[4..8].copy_from_slice(&t.dwLowDateTime.to_le_bytes());
                b[8..].copy_from_slice(&t.dwHighDateTime.to_le_bytes());
            }
            // SAFETY: the data and its length belong together.
            unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(format!("{APPROVED}\\{list}")), &HSTRING::from(name.as_str()), REG_BINARY.0, Some(b.as_ptr().cast()), 12).is_ok() }
        }
    }
}

/// The switches of the Look page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub dark_apps: bool,
    pub dark_windows: bool,
    pub glass: bool,
    pub animations: bool,
}

pub fn look() -> Look {
    let s = smooth_platform::util::system_look();
    Look {
        dark_apps: reg_u32(HKEY_CURRENT_USER, PERSONALIZE, "AppsUseLightTheme") == Some(0),
        dark_windows: reg_u32(HKEY_CURRENT_USER, PERSONALIZE, "SystemUsesLightTheme") == Some(0),
        glass: s.transparency,
        animations: s.animations,
    }
}

pub fn set_look(was: Look, now: Look) {
    let write = |name: &str, on: bool| {
        let _ = reg_set_u32(HKEY_CURRENT_USER, PERSONALIZE, name, u32::from(on));
    };
    if was.dark_apps != now.dark_apps {
        write("AppsUseLightTheme", !now.dark_apps);
    }
    if was.dark_windows != now.dark_windows {
        write("SystemUsesLightTheme", !now.dark_windows);
    }
    if was.glass != now.glass {
        write("EnableTransparency", now.glass);
    }
    // SAFETY: the string outlives the call, which waits for each window at most a moment.
    unsafe {
        if was.animations != now.animations {
            let on = usize::from(now.animations) as *mut core::ffi::c_void;
            let _ = SystemParametersInfoW(SPI_SETCLIENTAREAANIMATION, 0, Some(on), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE);
        }
        let what = w!("ImmersiveColorSet");
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(what.as_ptr() as isize), SMTO_ABORTIFHUNG, 200, None);
    }
}

/// A screen as it is set now, and the rates it can have at this size.
#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    pub id: isize,
    /// `\\.\DISPLAY1`
    pub device: String,
    pub w: u32,
    pub h: u32,
    pub hz: u32,
    pub rates: Vec<u32>,
    /// The sizes it can have, the largest first.
    pub sizes: Vec<(u32, u32)>,
    pub scale: f32,
    pub primary: bool,
}

fn mode(device: &str, n: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut m = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: `m` says its own size.
    unsafe { EnumDisplaySettingsW(&HSTRING::from(device), n, &mut m).as_bool().then_some(m) }
}

pub fn displays() -> Vec<Display> {
    smooth_platform::util::monitors()
        .into_iter()
        .filter_map(|m| {
            let now = mode(&m.name, ENUM_CURRENT_SETTINGS)?;
            let all: Vec<DEVMODEW> = (0..).map_while(|i| mode(&m.name, ENUM_DISPLAY_SETTINGS_MODE(i))).collect();
            let mut sizes: Vec<(u32, u32)> = all.iter().map(|o| (o.dmPelsWidth, o.dmPelsHeight)).filter(|s| s.1 >= 720).collect();
            sizes.sort_unstable_by(|a, b| b.cmp(a));
            sizes.dedup();
            let mut rates: Vec<u32> = all
                .iter()
                .filter(|o| (o.dmPelsWidth, o.dmPelsHeight, o.dmBitsPerPel) == (now.dmPelsWidth, now.dmPelsHeight, now.dmBitsPerPel))
                .map(|o| o.dmDisplayFrequency)
                .collect();
            rates.sort_unstable();
            rates.dedup();
            Some(Display { id: m.id, device: m.name, w: now.dmPelsWidth, h: now.dmPelsHeight, hz: now.dmDisplayFrequency, rates, sizes, scale: m.scale, primary: m.primary })
        })
        .collect()
}

/// Width, height and rate of a screen.
pub type Mode = (u32, u32, u32);

/// The best rate a screen has at a size, not above the one it has now if it can keep it.
pub fn rate_at(device: &str, size: (u32, u32), now: u32) -> Option<u32> {
    let rates: Vec<u32> = (0..).map_while(|i| mode(device, ENUM_DISPLAY_SETTINGS_MODE(i))).filter(|o| (o.dmPelsWidth, o.dmPelsHeight) == size).map(|o| o.dmDisplayFrequency).collect();
    if rates.contains(&now) { Some(now) } else { rates.iter().copied().max() }
}

/// Changes a screen's size and how often it is redrawn. `keep`: also after a restart; without it Windows
/// forgets the change, so a rate the screen cannot show is never saved.
pub fn set_mode(device: &str, (w, h, hz): Mode, keep: bool) -> bool {
    let Some(mut m) = mode(device, ENUM_CURRENT_SETTINGS) else { return false };
    (m.dmPelsWidth, m.dmPelsHeight, m.dmDisplayFrequency) = (w, h, hz);
    m.dmFields = DM_DISPLAYFREQUENCY | DM_PELSWIDTH | DM_PELSHEIGHT;
    let name = HSTRING::from(device);
    // SAFETY: `m` was filled by Windows and only its size and rate are changed.
    unsafe {
        ChangeDisplaySettingsExW(&name, Some(&m), None, CDS_TEST, None) == DISP_CHANGE_SUCCESSFUL
            && ChangeDisplaySettingsExW(&name, Some(&m), None, if keep { CDS_UPDATEREGISTRY } else { CDS_TYPE(0) }, None) == DISP_CHANGE_SUCCESSFUL
    }
}

/// What a program file says it is ("FileDescription").
pub fn about(exe: &str) -> Option<String> {
    let path = HSTRING::from(exe);
    // SAFETY: the block is as large as Windows asked for, and the pointers it gives point into it.
    unsafe {
        let n = GetFileVersionInfoSizeW(&path, None);
        if n == 0 {
            return None;
        }
        let mut block = vec![0u8; n as usize];
        GetFileVersionInfoW(&path, None, n, block.as_mut_ptr().cast()).ok()?;
        let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
        if !VerQueryValueW(block.as_ptr().cast(), w!(r"\VarFileInfo\Translation"), &mut p, &mut len).as_bool() || len < 4 {
            return None;
        }
        let lang = *p.cast::<[u16; 2]>();
        for key in ["FileDescription", "ProductName"] {
            let q = HSTRING::from(format!(r"\StringFileInfo\{:04x}{:04x}\{key}", lang[0], lang[1]));
            let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
            if VerQueryValueW(block.as_ptr().cast(), &q, &mut p, &mut len).as_bool() && len > 1 {
                let s = text(std::slice::from_raw_parts(p.cast::<u16>(), len as usize)).trim().to_owned();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
    }
    None
}

/// Ends every process of the program at `exe`. Returns how many ended.
pub fn end(exe: &str) -> usize {
    let mut ended = 0;
    // SAFETY: plain handles, each closed.
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return 0 };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(all, &mut e).is_ok();
        while more {
            let pid = e.th32ProcessID;
            if pid > 4
                && pid != std::process::id()
                && smooth_platform::util::process_path(pid).is_some_and(|p| p.eq_ignore_ascii_case(exe))
                && let Ok(p) = OpenProcess(PROCESS_TERMINATE, false, pid)
            {
                ended += usize::from(TerminateProcess(p, 1).is_ok());
                let _ = CloseHandle(p);
            }
            more = Process32NextW(all, &mut e).is_ok();
        }
        let _ = CloseHandle(all);
    }
    ended
}

/// Remembers what programs call themselves: reading it opens the file.
#[derive(Default)]
pub struct Names(HashMap<String, String>);

impl Names {
    pub fn of(&mut self, exe: &str) -> String {
        if let Some(n) = self.0.get(exe) {
            return n.clone();
        }
        let n = about(exe).unwrap_or_else(|| smooth_platform::util::file_stem(exe));
        self.0.insert(exe.to_owned(), n.clone());
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_startup_is_on_unless_windows_wrote_an_odd_byte() {
        assert!(approved(None));
        assert!(approved(Some(&[2, 0, 0])));
        assert!(approved(Some(&[6])));
        assert!(!approved(Some(&[3, 0, 0])));
        assert!(!approved(Some(&[1])));
    }

    /// Ends a program made for the test, and only that one.
    #[test]
    fn a_program_can_be_ended() {
        let exe = std::env::temp_dir().join(format!("setari-proba-{}.exe", std::process::id()));
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &exe).unwrap();
        let mut child = std::process::Command::new(&exe).args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(end(&exe.to_string_lossy()), 1);
        assert_eq!(child.wait().unwrap().code(), Some(1));
        assert_eq!(end(&exe.to_string_lossy()), 0);
        let _ = std::fs::remove_file(exe);
    }

    /// Asks each screen for the rate it already has: nothing changes on it.
    #[test]
    fn a_rate_a_screen_has_is_taken() {
        for d in displays() {
            assert!(d.rates.contains(&d.hz), "{d:?}");
            assert!(set_mode(&d.device, (d.w, d.h, d.hz), false), "{d:?}");
            assert!(!set_mode(&d.device, (d.w, d.h, 7), false), "{d:?}");
        }
    }

    #[test]
    fn the_program_is_found_in_a_command_line() {
        assert_eq!(program(r#""C:\A b\c.exe" --x"#), r"C:\A b\c.exe");
        assert_eq!(program(r"C:\Program Files\Docker\Docker Desktop.exe"), r"C:\Program Files\Docker\Docker Desktop.exe");
        assert_eq!(program(r"C:\a\b.exe -min"), r"C:\a\b.exe");
    }
}
