//! The clock: time zone, who sets it, and how hours and weeks are written.

use smooth_platform::util::{reg_text, reg_u32, text};
use windows::Win32::Foundation::{CloseHandle, HANDLE, LPARAM, LUID, WPARAM};
use windows::Win32::Globalization::{GetLocaleInfoW, LOCALE_IFIRSTDAYOFWEEK, LOCALE_SSHORTTIME, LOCALE_STIMEFORMAT, LOCALE_USER_DEFAULT, SetLocaleInfoW};
use windows::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_TIME_ZONE_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation, GetDynamicTimeZoneInformation, SetDynamicTimeZoneInformation};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE};
use windows::core::{HSTRING, PCWSTR, w};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    /// What Windows keeps it under, "GTB Standard Time".
    pub key: String,
    /// "(UTC+02:00) Athens, Bucharest"
    pub name: String,
}

/// How the clock is set and written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    pub zone: String,
    /// Set from the internet.
    pub automatic: bool,
    pub server: String,
    /// The zone follows the place the computer is in; `None` where Windows cannot.
    pub follows: Option<bool>,
    pub h24: bool,
    /// 0 Monday … 6 Sunday.
    pub first_day: u32,
}

const TIME: &str = r"SYSTEM\CurrentControlSet\Services\W32Time\Parameters";

pub fn read() -> Clock {
    let mut z = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: a structure of ours.
    unsafe { GetDynamicTimeZoneInformation(&raw mut z) };
    let server = reg_text(HKEY_LOCAL_MACHINE, TIME, "NtpServer").unwrap_or_default();
    Clock {
        zone: text(&z.TimeZoneKeyName),
        automatic: reg_text(HKEY_LOCAL_MACHINE, TIME, "Type").is_none_or(|t| !t.eq_ignore_ascii_case("NoSync")),
        // "time.windows.com,0x9", and more after a space.
        server: server.split([',', ' ']).next().unwrap_or_default().to_owned(),
        follows: reg_u32(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Services\tzautoupdate", "Start").map(|s| s != 4),
        h24: locale(LOCALE_SSHORTTIME).contains('H'),
        first_day: locale(LOCALE_IFIRSTDAYOFWEEK).parse().unwrap_or(0),
    }
}

fn each_zone() -> impl Iterator<Item = DYNAMIC_TIME_ZONE_INFORMATION> {
    (0..).map_while(|i| {
        let mut z = DYNAMIC_TIME_ZONE_INFORMATION::default();
        // SAFETY: a structure of ours.
        (unsafe { EnumDynamicTimeZoneInformation(i, &raw mut z) } == 0).then_some(z)
    })
}

/// Every zone Windows knows, from west to east.
pub fn zones() -> Vec<Zone> {
    let mut all: Vec<(i32, Zone)> = each_zone()
        .map(|z| {
            let key = text(&z.TimeZoneKeyName);
            let name = reg_text(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones\{key}"), "Display").unwrap_or_else(|| key.clone());
            (-z.Bias, Zone { key, name })
        })
        .collect();
    all.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
    all.into_iter().map(|z| z.1).collect()
}

/// A right every account has, but which has to be taken up before it is used.
fn may_change_zone() -> bool {
    // SAFETY: the token is closed after the last use.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &raw mut token).is_err() {
            return false;
        }
        let mut id = LUID::default();
        let mut p = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
        let done = LookupPrivilegeValueW(None, SE_TIME_ZONE_NAME, &raw mut id).and_then(|()| {
            p.Privileges[0].Luid = id;
            p.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            AdjustTokenPrivileges(token, false, Some(&raw const p), 0, None, None)
        });
        let _ = CloseHandle(token);
        done.is_ok()
    }
}

pub fn set_zone(key: &str) -> bool {
    let Some(z) = each_zone().find(|z| text(&z.TimeZoneKeyName) == key) else { return false };
    // SAFETY: a structure Windows filled itself.
    let done = may_change_zone() && unsafe { SetDynamicTimeZoneInformation(&raw const z) }.is_ok();
    if done {
        tell(PCWSTR::null());
    }
    done
}

fn locale(what: u32) -> String {
    let mut b = [0u16; 80];
    // SAFETY: a buffer of ours.
    unsafe { GetLocaleInfoW(LOCALE_USER_DEFAULT, what, Some(&mut b)) };
    text(&b)
}
fn set_locale(what: u32, value: &str) -> bool {
    // SAFETY: the string outlives the call.
    unsafe { SetLocaleInfoW(LOCALE_USER_DEFAULT, what, &HSTRING::from(value)) }.is_ok()
}

/// Every window, so clocks on the screen follow.
fn tell(what: PCWSTR) {
    // SAFETY: the string is a constant; each window is waited for a moment at most.
    unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(what.as_ptr() as isize), SMTO_ABORTIFHUNG, 200, None) };
}

/// The same way of writing the hour, on 24 or on 12 hours: "h:mm tt" and "HH:mm".
fn hours(format: &str, h24: bool) -> String {
    if h24 {
        format.replace(['h', 'H'], "H").replace("tt", "").replace('t', "").trim().to_owned()
    } else {
        let f = format.replace('H', "h");
        if f.contains('t') { f } else { format!("{} tt", f.trim()) }
    }
}

pub fn set_h24(on: bool) -> bool {
    let done = [LOCALE_SSHORTTIME, LOCALE_STIMEFORMAT].into_iter().all(|w| set_locale(w, &hours(&locale(w), on)));
    tell(w!("intl"));
    done
}

pub fn set_first_day(day: u32) -> bool {
    let done = day < 7 && set_locale(LOCALE_IFIRSTDAYOFWEEK, &day.to_string());
    tell(w!("intl"));
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_change_and_the_rest_stays() {
        assert_eq!(hours("h:mm tt", true), "H:mm");
        assert_eq!(hours("HH:mm", false), "hh:mm tt");
        assert_eq!(hours("H.mm.ss", false), "h.mm.ss tt");
        assert_eq!(hours("tt h:mm", true), "H:mm");
        assert_eq!(hours("HH:mm", true), "HH:mm");
        assert_eq!(hours("h:mm tt", false), "h:mm tt");
    }

    #[test]
    fn this_computer_has_a_zone_from_the_list() {
        let (now, all) = (read(), zones());
        assert!(all.len() > 100);
        assert!(all.iter().any(|z| z.key == now.zone), "{now:?}");
        assert!(now.first_day < 7);
    }
}
