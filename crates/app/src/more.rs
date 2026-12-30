//! What the newer pages ask of Windows: mouse and keyboard, notifications, who hears and sees,
//! printers, the wallpaper and when the computer sleeps.

use std::path::Path;

use smooth_platform::util::{reg_bytes, reg_delete_tree, reg_keys, reg_set_text, reg_set_u32, reg_text, reg_u32};
use smooth_platform::{apps, image, util, wallpaper};
use comun::{f, t};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::System::UserProfile::LockScreen;
use windows::Win32::Graphics::Printing::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

// Mouse and keyboard.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hands {
    /// 1–20; Windows starts at 10.
    pub speed: i32,
    /// The pointer goes further when the hand is quick.
    pub quick: bool,
    /// The right button does what the left one did.
    pub left_handed: bool,
    pub lines: u32,
    /// 0–31.
    pub repeat: u32,
    /// 0–3, quarters of a second.
    pub delay: u32,
}

fn get<T: Default>(what: SYSTEM_PARAMETERS_INFO_ACTION) -> T {
    let mut v = T::default();
    // SAFETY: each question below is asked with the type its answer has.
    let _ = unsafe { SystemParametersInfoW(what, 0, Some((&raw mut v).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    v
}

pub fn hands() -> Hands {
    let mouse: [i32; 3] = get(SPI_GETMOUSE);
    Hands {
        speed: get(SPI_GETMOUSESPEED),
        quick: mouse[2] != 0,
        // SAFETY: plain question.
        left_handed: unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0,
        lines: get(SPI_GETWHEELSCROLLLINES),
        repeat: get(SPI_GETKEYBOARDSPEED),
        delay: get(SPI_GETKEYBOARDDELAY),
    }
}

/// Changes only what differs.
pub fn set_hands(was: Hands, now: Hands) {
    let keep = SPIF_UPDATEINIFILE | SPIF_SENDCHANGE;
    // SAFETY: numbers go in the place Windows documents for each; the array outlives its call.
    unsafe {
        if was.speed != now.speed {
            let _ = SystemParametersInfoW(SPI_SETMOUSESPEED, 0, Some(now.speed.clamp(1, 20) as usize as *mut _), keep);
        }
        if was.quick != now.quick {
            let mut v: [i32; 3] = if now.quick { [6, 10, 1] } else { [0, 0, 0] };
            let _ = SystemParametersInfoW(SPI_SETMOUSE, 0, Some(v.as_mut_ptr().cast()), keep);
        }
        if was.left_handed != now.left_handed {
            let _ = SystemParametersInfoW(SPI_SETMOUSEBUTTONSWAP, u32::from(now.left_handed), None, keep);
        }
        if was.lines != now.lines {
            let _ = SystemParametersInfoW(SPI_SETWHEELSCROLLLINES, now.lines, None, keep);
        }
        if was.repeat != now.repeat {
            let _ = SystemParametersInfoW(SPI_SETKEYBOARDSPEED, now.repeat.min(31), None, keep);
        }
        if was.delay != now.delay {
            let _ = SystemParametersInfoW(SPI_SETKEYBOARDDELAY, now.delay.min(3), None, keep);
        }
    }
}

// Notifications.

const TOASTS: &str = r"Software\Microsoft\Windows\CurrentVersion\PushNotifications";
const SENDERS: &str = r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sender {
    pub id: String,
    pub name: String,
    pub on: bool,
}

pub fn toasts() -> bool {
    reg_u32(HKEY_CURRENT_USER, TOASTS, "ToastEnabled") != Some(0)
}
pub fn set_toasts(on: bool) -> bool {
    reg_set_u32(HKEY_CURRENT_USER, TOASTS, "ToastEnabled", u32::from(on)).is_ok()
}

/// Who has shown a notification before, by the name people know.
pub fn senders() -> Vec<Sender> {
    let mut all: Vec<Sender> = reg_keys(HKEY_CURRENT_USER, SENDERS)
        .into_iter()
        .filter_map(|id| {
            let name = apps::sender_name(&id);
            // Parts of Windows and trays without a name: nothing a person could decide about.
            let odd = name.is_empty() || name.starts_with(['{', '@']) || name == id && (id.contains('.') || id.contains('_'));
            let on = reg_u32(HKEY_CURRENT_USER, &format!(r"{SENDERS}\{id}"), "Enabled") != Some(0);
            (!odd).then_some(Sender { id, name, on })
        })
        .collect();
    all.sort_by_key(|s| s.name.to_lowercase());
    all
}
pub fn set_sender(id: &str, on: bool) -> bool {
    reg_set_u32(HKEY_CURRENT_USER, &format!(r"{SENDERS}\{id}"), "Enabled", u32::from(on)).is_ok()
}

// Who hears, sees and knows where.

const CONSENT: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";
pub const SENSES: [&str; 3] = ["microphone", "webcam", "location"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    /// The key it is kept under; empty for one that only the general switch can stop.
    pub key: String,
    /// What its picture is asked by.
    pub icon: String,
    pub name: String,
    pub on: bool,
    /// Seconds since 1970; 0 never, -1 right now.
    pub used: i64,
}

pub fn sense(which: &str) -> bool {
    reg_text(HKEY_CURRENT_USER, &format!(r"{CONSENT}\{which}"), "Value").as_deref() != Some("Deny")
}
pub fn set_sense(which: &str, app: Option<&str>, on: bool) -> bool {
    let path = app.map_or_else(|| format!(r"{CONSENT}\{which}"), |a| format!(r"{CONSENT}\{which}\{a}"));
    reg_set_text(HKEY_CURRENT_USER, &path, "Value", if on { "Allow" } else { "Deny" }).is_ok()
}

fn time(path: &str, name: &str) -> i64 {
    let b = reg_bytes(HKEY_CURRENT_USER, path, name).and_then(|b| <[u8; 8]>::try_from(b.as_slice()).ok());
    b.map_or(0, |b| i64::from_le_bytes(b) / 10_000_000).max(0)
}
fn used(path: &str) -> i64 {
    match (time(path, "LastUsedTimeStart"), time(path, "LastUsedTimeStop")) {
        (0, 0) => 0,
        (_, 0) => -1,
        (_, stop) => stop - 11_644_473_600,
    }
}

/// The programs that asked for it, the last to use it first.
pub fn allowed(which: &str, installed: &[apps::App]) -> Vec<Allowed> {
    let root = format!(r"{CONSENT}\{which}");
    let mut all = vec![];
    for key in reg_keys(HKEY_CURRENT_USER, &root) {
        let path = format!(r"{root}\{key}");
        if key == "NonPackaged" {
            for exe in reg_keys(HKEY_CURRENT_USER, &path) {
                let file = exe.replace('#', r"\");
                let when = used(&format!(r"{path}\{exe}"));
                if when == 0 || !Path::new(&file).is_file() {
                    continue;
                }
                let name = crate::names::plain(&file).map_or_else(|| crate::win::about(&file).unwrap_or_else(|| util::file_stem(&file)), |n| n.0.to_owned());
                all.push(Allowed { key: String::new(), icon: file, name, on: true, used: when });
            }
            continue;
        }
        let Some(app) = installed.iter().find(|a| a.id.split('!').next().is_some_and(|f| f.eq_ignore_ascii_case(&key))) else { continue };
        let on = reg_text(HKEY_CURRENT_USER, &path, "Value").as_deref() == Some("Allow");
        all.push(Allowed { icon: app.id.clone(), name: app.name.clone(), on, used: used(&path), key });
    }
    // Several versions of one program are one program to people.
    all.sort_by_key(|a| (a.used != -1, std::cmp::Reverse(a.used), a.name.to_lowercase()));
    let mut seen = std::collections::HashSet::new();
    all.retain(|a| !a.key.is_empty() || seen.insert(a.name.to_lowercase()));
    all
}

/// "Acum", "azi", "acum 3 zile", from two moments in local time.
pub fn ago(then: i64, now: i64) -> String {
    match now.div_euclid(86_400) - then.div_euclid(86_400) {
        ..=0 => t("Folosit azi").into(),
        1 => t("Folosit ieri").into(),
        d @ 2..=19 => f("Folosit acum {} zile", &[&d]),
        d @ 20..=59 => f("Folosit acum {} de zile", &[&d]),
        d => f("Folosit acum {} luni", &[&(d / 30)]),
    }
}

// Printers.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Printer {
    pub name: String,
    pub main: bool,
}

pub fn printers() -> Vec<Printer> {
    let (mut need, mut count) = (0, 0);
    // SAFETY: asked first for the size, then with a buffer of it, aligned for the records; the
    // names in it are read before it goes.
    unsafe {
        let which = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let _ = EnumPrintersW(which, None, 4, None, &raw mut need, &raw mut count);
        let mut buf = vec![0u64; (need as usize).div_ceil(8)];
        let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8);
        if need == 0 || EnumPrintersW(which, None, 4, Some(bytes), &raw mut need, &raw mut count).is_err() {
            return vec![];
        }
        let mut main = [0u16; 512];
        let mut n = main.len() as u32;
        let main = if GetDefaultPrinterW(Some(PWSTR(main.as_mut_ptr())), &raw mut n).as_bool() { util::text(&main) } else { String::new() };
        let list = std::slice::from_raw_parts(buf.as_ptr().cast::<PRINTER_INFO_4W>(), count as usize);
        let mut all: Vec<Printer> = list.iter().filter_map(|p| p.pPrinterName.to_string().ok()).map(|name| Printer { main: name == main, name }).collect();
        all.sort_by_key(|p| p.name.to_lowercase());
        all
    }
}

pub fn set_printer(name: &str) -> bool {
    // Otherwise Windows moves it to whichever was used last.
    let _ = reg_set_u32(HKEY_CURRENT_USER, r"Software\Microsoft\Windows NT\CurrentVersion\Windows", "LegacyDefaultPrinterMode", 1);
    // SAFETY: the string outlives the call.
    unsafe { SetDefaultPrinterW(&HSTRING::from(name)).as_bool() }
}

/// What waits to be printed, in the printer's own window.
pub fn queue(name: &str) {
    util::run("rundll32.exe", &format!("printui.dll,PrintUIEntry /o /n \"{name}\""), false);
}

// The wallpaper.

/// Needs COM on its thread.
pub fn wallpaper(file: &Path) -> bool {
    // SAFETY: the string outlives the call.
    let done = unsafe { CoCreateInstance::<_, IDesktopWallpaper>(&DesktopWallpaper, None, CLSCTX_ALL).and_then(|w| w.SetWallpaper(None, &HSTRING::from(file))) }.is_ok();
    // The lock screen keeps the same one.
    if done && lock_is_ours() {
        lock_like_desktop();
    }
    done
}

// The picture shown while the computer is locked, and where one signs in. Only the picture: how
// one signs in is not touched.

const OURS: &str = r"Software\RustApps";
const ROTATING: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";

pub fn lock_is_ours() -> bool {
    reg_u32(HKEY_CURRENT_USER, OURS, "LockPicture") == Some(1)
}

/// The pixels as a `.bmp`, rows from the top.
fn bitmap(i: &image::Pixels) -> Vec<u8> {
    let mut out = b"BM".to_vec();
    let size = 54 + u32::try_from(i.bgra.len()).unwrap_or(0);
    for n in [size, 0, 54, 40, i.w, i.h.wrapping_neg(), 1 | 32 << 16, 0, size - 54, 0, 0, 0, 0] {
        out.extend(n.to_le_bytes());
    }
    out.extend(&i.bgra);
    out
}

fn lock_picture(file: &Path) -> windows::core::Result<()> {
    // Kinds the lock screen does not read are given to it as plain pixels.
    let known = file.extension().is_some_and(|e| ["jpg", "jpeg", "png", "bmp"].contains(&&*e.to_string_lossy().to_lowercase()));
    let bytes = if known { std::fs::read(file)? } else { image::load(&file.to_string_lossy(), 3840).map(|i| bitmap(&i))? };
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(&bytes)?;
    writer.StoreAsync()?.join()?;
    writer.FlushAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    LockScreen::SetImageStreamAsync(&stream)?.join()
}

/// The desktop's picture on the lock screen too.
pub fn lock_like_desktop() -> bool {
    let wallpaper::Picture::File(file) = wallpaper::current(0, 0) else { return false };
    // Otherwise Windows puts another picture there each day, with words on it.
    let _ = reg_set_u32(HKEY_CURRENT_USER, ROTATING, "RotatingLockScreenEnabled", 0);
    let _ = reg_set_u32(HKEY_CURRENT_USER, ROTATING, "RotatingLockScreenOverlayEnabled", 0);
    let _ = reg_set_u32(HKEY_CURRENT_USER, ROTATING, "SubscribedContent-338387Enabled", 0);
    lock_picture(Path::new(&file)).is_ok()
}

/// Turned off, what was there before comes back.
pub fn set_lock(on: bool) -> bool {
    if on {
        if !lock_is_ours() {
            let before = LockScreen::OriginalImageFile().and_then(|u| u.AbsoluteUri()).map(|u| u.to_string_lossy()).unwrap_or_default();
            let _ = reg_set_text(HKEY_CURRENT_USER, OURS, "LockBefore", &before);
            let _ = reg_set_u32(HKEY_CURRENT_USER, OURS, "LockRotated", reg_u32(HKEY_CURRENT_USER, ROTATING, "RotatingLockScreenEnabled").unwrap_or(1));
        }
        return lock_like_desktop() && reg_set_u32(HKEY_CURRENT_USER, OURS, "LockPicture", 1).is_ok();
    }
    let before = reg_text(HKEY_CURRENT_USER, OURS, "LockBefore").unwrap_or_default();
    let file = before.strip_prefix("file:///").map(|p| p.replace("%20", " ").replace('/', r"\")).filter(|p| Path::new(p).is_file()).unwrap_or_else(|| r"C:\Windows\Web\Screen\img100.jpg".into());
    let done = lock_picture(Path::new(&file)).is_ok();
    let _ = reg_set_u32(HKEY_CURRENT_USER, ROTATING, "RotatingLockScreenEnabled", reg_u32(HKEY_CURRENT_USER, OURS, "LockRotated").unwrap_or(1));
    reg_set_u32(HKEY_CURRENT_USER, OURS, "LockPicture", 0).is_ok() && done
}

// Our window for opening and saving files, in other programs too (`crates/dialogs`).

/// Windows' own two classes, asked for from this account first.
const DIALOGS: [&str; 2] = ["{DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7}", "{C0B4E2F3-BA21-4773-8DBA-335EC946EB8B}"];

fn dialog_key(class: &str) -> String {
    format!(r"Software\Classes\CLSID\{class}")
}

/// The library, if it is installed with the window it shows.
fn dialogs() -> Option<std::path::PathBuf> {
    let dir = Path::new(&std::env::var_os("LOCALAPPDATA")?).join(r"Programs\Alege");
    (dir.join("fereastra.dll").is_file() && dir.join("alege.exe").is_file()).then(|| dir.join("fereastra.dll"))
}

pub fn dialogs_here() -> bool {
    dialogs().is_some()
}

pub fn dialogs_are_ours() -> bool {
    DIALOGS.iter().any(|c| reg_text(HKEY_CURRENT_USER, &format!(r"{}\InprocServer32", dialog_key(c)), "").is_some())
}

/// Off takes the entries out whole: Windows finds its own again. Programs that are open keep what
/// they had until they start again.
pub fn set_dialogs(on: bool) -> bool {
    let done = on
        && dialogs().is_some_and(|dll| {
            DIALOGS.iter().all(|c| {
                let key = format!(r"{}\InprocServer32", dialog_key(c));
                reg_set_text(HKEY_CURRENT_USER, &key, "ThreadingModel", "Apartment").is_ok() && reg_set_text(HKEY_CURRENT_USER, &key, "", &dll.to_string_lossy()).is_ok()
            })
        });
    if !done {
        // Never one without the other.
        DIALOGS.iter().for_each(|c| reg_delete_tree(HKEY_CURRENT_USER, &dialog_key(c)));
    }
    done == on
}

// When the screen and the computer go to sleep.

const VIDEO: GUID = GUID::from_u128(0x7516b95f_f776_4464_8c53_06167f40cc99);
const VIDEO_IDLE: GUID = GUID::from_u128(0x3c0bc021_c8a8_4e07_a973_6b14cbcb2b7e);
const SLEEP: GUID = GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20);
const SLEEP_IDLE: GUID = GUID::from_u128(0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da);

/// Minutes; 0 is never.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rest {
    pub screen: u32,
    pub sleep: u32,
}

fn scheme() -> Option<GUID> {
    let mut p = std::ptr::null_mut();
    // SAFETY: Windows gives a block that is ours to free.
    unsafe {
        PowerGetActiveScheme(None, &raw mut p).ok().ok()?;
        let g = *p;
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(p.cast())));
        Some(g)
    }
}

pub fn rest(battery: bool) -> Option<Rest> {
    let s = scheme()?;
    let read = |group: &GUID, what: &GUID| {
        let mut v = 0u32;
        // SAFETY: all of them outlive the call.
        let ok = unsafe { if battery { PowerReadDCValueIndex(None, Some(&raw const s), Some(group), Some(what), &raw mut v) == 0 } else { PowerReadACValueIndex(None, Some(&raw const s), Some(group), Some(what), &raw mut v).is_ok() } };
        ok.then_some(v / 60)
    };
    Some(Rest { screen: read(&VIDEO, &VIDEO_IDLE)?, sleep: read(&SLEEP, &SLEEP_IDLE)? })
}

pub fn set_rest(battery: bool, now: Rest) -> bool {
    let Some(s) = scheme() else { return false };
    let write = |group: &GUID, what: &GUID, minutes: u32| {
        // SAFETY: as above.
        unsafe { if battery { PowerWriteDCValueIndex(None, &raw const s, Some(group), Some(what), minutes * 60) == 0 } else { PowerWriteACValueIndex(None, &raw const s, Some(group), Some(what), minutes * 60).is_ok() } }
    };
    let done = write(&VIDEO, &VIDEO_IDLE, now.screen) && write(&SLEEP, &SLEEP_IDLE, now.sleep);
    // SAFETY: as above; the values count once the plan is chosen again.
    done && unsafe { PowerSetActiveScheme(None, Some(&raw const s)) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bitmap_is_read_back_the_same() {
        let of = image::Pixels { w: 3, h: 2, bgra: (0..24).map(|n| if n % 4 == 3 { 255 } else { n * 9 }).collect() };
        let file = std::env::temp_dir().join(format!("bitmap-proba-{}.bmp", std::process::id()));
        std::fs::write(&file, bitmap(&of)).unwrap();
        // SAFETY: for this thread, which ends with the test.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let back = image::load(&file.to_string_lossy(), 100).unwrap();
        let _ = std::fs::remove_file(&file);
        assert_eq!((back.w, back.h), (3, 2));
        assert!(back.bgra.chunks(4).zip(of.bgra.chunks(4)).all(|(a, b)| a[..3] == b[..3]));
    }

    /// Changes this computer: only by hand, `--ignored`.
    #[test]
    #[ignore = "changes the lock screen"]
    fn the_lock_screen_takes_the_picture() {
        assert!(set_lock(true) && lock_is_ours());
    }


    #[test]
    fn what_windows_says_makes_sense() {
        let h = hands();
        assert!((1..=20).contains(&h.speed), "{h:?}");
        assert!(h.repeat <= 31 && h.delay <= 3 && h.lines > 0, "{h:?}");
        assert!(rest(false).is_some());
        assert!(printers().iter().filter(|p| p.main).count() <= 1);
        assert!(printers().iter().all(|p| !p.name.is_empty()));
    }

    #[test]
    fn the_same_again_changes_nothing() {
        let r = rest(false).unwrap();
        assert!(set_rest(false, r));
        assert_eq!(rest(false), Some(r));
        let h = hands();
        // Said as if all of it were different, with the values it already has.
        set_hands(Hands { speed: 0, quick: !h.quick, left_handed: h.left_handed, lines: 0, repeat: 99, delay: 99 }, h);
        assert_eq!(hands(), h);
    }

    #[test]
    fn days_are_said_as_people_do() {
        let now = 20_817 * 86_400 + 100;
        assert_eq!(ago(now - 50, now), "Folosit azi");
        assert_eq!(ago(now - 200, now), "Folosit ieri");
        assert_eq!(ago(now - 3 * 86_400, now), "Folosit acum 3 zile");
        assert_eq!(ago(now - 25 * 86_400, now), "Folosit acum 25 de zile");
        assert_eq!(ago(now - 90 * 86_400, now), "Folosit acum 3 luni");
    }
}
