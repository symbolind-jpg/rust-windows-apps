//! Wi-Fi beyond the list `smooth-platform` keeps: joining with a password, the networks this
//! computer remembers, and what the connection of now looks like. Passwords go to Windows and
//! nowhere else; they are never written down or shown.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use smooth_platform::util::text;
use windows::Networking::Connectivity::NetworkInformation;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKET_ADDRESS};
use windows::core::*;

struct Wlan {
    handle: HANDLE,
    card: GUID,
}

impl Drop for Wlan {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed once.
        unsafe { WlanCloseHandle(self.handle, None) };
    }
}

/// A network as it is around right now.
struct Around {
    ssid: Vec<u8>,
    profile: String,
    secure: bool,
    auth: DOT11_AUTH_ALGORITHM,
    signal: u32,
}

/// Why a network was not joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    Gone,
    /// It wants an account, not a password: a company's or a school's.
    Account,
    /// It was asked, and did not let us in.
    Refused,
    No,
}

fn name(ssid: &[u8]) -> String {
    String::from_utf8_lossy(ssid).into_owned()
}

impl Wlan {
    fn open() -> Option<Self> {
        // SAFETY: the list is read before it is freed; the handle is closed by `drop`.
        unsafe {
            let (mut v, mut h) = (0, HANDLE::default());
            if WlanOpenHandle(2, None, &raw mut v, &raw mut h) != 0 {
                return None;
            }
            let mut w = Self { handle: h, card: GUID::zeroed() };
            let mut l = std::ptr::null_mut();
            if WlanEnumInterfaces(h, None, &raw mut l) != 0 || l.is_null() {
                return None;
            }
            let any = (*l).dwNumberOfItems > 0;
            if any {
                w.card = (*l).InterfaceInfo[0].InterfaceGuid;
            }
            WlanFreeMemory(l.cast());
            any.then_some(w)
        }
    }

    fn around(&self) -> Vec<Around> {
        let mut l = std::ptr::null_mut();
        // SAFETY: as many records as the list says, read before it is freed.
        unsafe {
            if WlanGetAvailableNetworkList(self.handle, &raw const self.card, 0, None, &raw mut l) != 0 || l.is_null() {
                return vec![];
            }
            let all = std::slice::from_raw_parts((*l).Network.as_ptr(), (*l).dwNumberOfItems as usize)
                .iter()
                .map(|n| Around {
                    ssid: n.dot11Ssid.ucSSID[..(n.dot11Ssid.uSSIDLength as usize).min(32)].to_vec(),
                    profile: text(&n.strProfileName),
                    secure: n.bSecurityEnabled.as_bool(),
                    auth: n.dot11DefaultAuthAlgorithm,
                    signal: n.wlanSignalQuality,
                })
                .collect();
            WlanFreeMemory(l.cast());
            all
        }
    }

    /// The profile as Windows keeps it, its password still locked.
    fn kept(&self, profile: &str) -> Option<String> {
        let mut p = PWSTR::null();
        // SAFETY: the text is copied before it is freed.
        unsafe {
            if WlanGetProfile(self.handle, &raw const self.card, &HSTRING::from(profile), None, &raw mut p, None, None) != 0 || p.is_null() {
                return None;
            }
            let s = p.to_string().ok();
            WlanFreeMemory(p.0.cast());
            s
        }
    }
    fn keep(&self, xml: &str) -> bool {
        let mut why = 0;
        // SAFETY: the string outlives the call.
        unsafe { WlanSetProfile(self.handle, &raw const self.card, 0, &HSTRING::from(xml), None, true, None, &raw mut why) == 0 }
    }
    fn forget(&self, profile: &str) -> bool {
        // SAFETY: as above.
        unsafe { WlanDeleteProfile(self.handle, &raw const self.card, &HSTRING::from(profile), None) == 0 }
    }

    fn connect(&self, profile: &str) -> bool {
        let profile = HSTRING::from(profile);
        let c = WLAN_CONNECTION_PARAMETERS { wlanConnectionMode: wlan_connection_mode_profile, strProfile: PCWSTR(profile.as_ptr()), dot11BssType: dot11_BSS_type_any, ..Default::default() };
        // SAFETY: the name outlives the call.
        unsafe { WlanConnect(self.handle, &raw const self.card, &raw const c, None) == 0 }
    }

    /// The state of the card, and the network it is on or on its way to.
    fn state(&self) -> Option<(WLAN_INTERFACE_STATE, Vec<u8>)> {
        let (mut n, mut p) = (0, std::ptr::null_mut());
        // SAFETY: the answer to this question is this record; read before it is freed.
        unsafe {
            if WlanQueryInterface(self.handle, &raw const self.card, wlan_intf_opcode_current_connection, None, &raw mut n, &raw mut p, None) != 0 || p.is_null() {
                return None;
            }
            let a = *p.cast::<WLAN_CONNECTION_ATTRIBUTES>();
            WlanFreeMemory(p);
            let s = a.wlanAssociationAttributes.dot11Ssid;
            Some((a.isState, s.ucSSID[..(s.uSSIDLength as usize).min(32)].to_vec()))
        }
    }

    /// Waits until the network is joined, for at most twenty seconds.
    fn joined(&self, ssid: &[u8]) -> bool {
        let mut idle = 0;
        for i in 0..40 {
            std::thread::sleep(Duration::from_millis(500));
            match self.state() {
                Some((s, on)) if s == wlan_interface_state_connected && on == ssid => return true,
                Some((s, _)) if s != wlan_interface_state_disconnected && s != wlan_interface_state_connected => idle = 0,
                // It gave up, or went back to the network from before.
                _ => idle += 1,
            }
            if i > 6 && idle > 6 {
                return false;
            }
        }
        false
    }
}

/// 8 to 63 characters, or the 64 digits of the key itself.
pub fn fits(password: &str) -> bool {
    password.is_ascii() && ((8..=63).contains(&password.len()) || raw_key(password))
}
fn raw_key(p: &str) -> bool {
    p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit())
}

fn escaped(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// What Windows is told about a network. `None`: of a kind that is not joined from here.
fn profile(ssid: &[u8], auth: DOT11_AUTH_ALGORITHM, password: Option<&str>) -> Option<String> {
    let (how, cipher, more) = match auth {
        DOT11_AUTH_ALGO_80211_OPEN => ("open", "none", ""),
        DOT11_AUTH_ALGO_OWE => ("OWE", "AES", ""),
        DOT11_AUTH_ALGO_WPA_PSK => ("WPAPSK", "AES", ""),
        DOT11_AUTH_ALGO_RSNA_PSK => ("WPA2PSK", "AES", ""),
        // Many of these also let the older way in; Windows then picks.
        DOT11_AUTH_ALGO_WPA3_SAE => ("WPA3SAE", "AES", r#"<transitionMode xmlns="http://www.microsoft.com/networking/WLAN/profile/v4">true</transitionMode>"#),
        _ => return None,
    };
    let open = matches!(auth, DOT11_AUTH_ALGO_80211_OPEN | DOT11_AUTH_ALGO_OWE);
    let key = match password {
        None if open => String::new(),
        Some(p) if !open && fits(p) => format!("<sharedKey><keyType>{}</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>", if raw_key(p) { "networkKey" } else { "passPhrase" }, escaped(p)),
        _ => return None,
    };
    let name = escaped(&name(ssid));
    let hex: String = ssid.iter().map(|b| format!("{b:02X}")).collect();
    // Anybody can put up an open network with the same name, so those are never joined unasked.
    let mode = if open { "manual" } else { "auto" };
    Some(format!(
        r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>{mode}</connectionMode><MSM><security><authEncryption><authentication>{how}</authentication><encryption>{cipher}</encryption><useOneX>false</useOneX>{more}</authEncryption>{key}</security></MSM></WLANProfile>"#
    ))
}

/// Joins a network, with a password the first time. What was known about it before is put back
/// when the new password does not work.
pub fn join(wanted: &str, password: Option<&str>) -> std::result::Result<(), Fail> {
    let w = Wlan::open().ok_or(Fail::No)?;
    let mut all: Vec<Around> = w.around().into_iter().filter(|n| name(&n.ssid) == wanted).collect();
    all.sort_by_key(|n| (n.profile.is_empty(), std::cmp::Reverse(n.signal)));
    let n = all.first().ok_or(Fail::Gone)?;
    if password.is_none() && !n.profile.is_empty() {
        return if w.connect(&n.profile) && w.joined(&n.ssid) { Ok(()) } else { Err(Fail::Refused) };
    }
    if matches!(n.auth, DOT11_AUTH_ALGO_RSNA | DOT11_AUTH_ALGO_WPA | DOT11_AUTH_ALGO_WPA3_ENT | DOT11_AUTH_ALGO_WPA3_ENT_192) {
        return Err(Fail::Account);
    }
    let xml = profile(&n.ssid, n.auth, password.filter(|_| n.secure)).ok_or(Fail::No)?;
    let before = w.kept(wanted);
    let done = w.keep(&xml) && w.connect(wanted) && w.joined(&n.ssid);
    if done {
        return Ok(());
    }
    // A wrong password must not stay, or nobody would be asked for the right one.
    match before {
        Some(old) => {
            w.keep(&old);
        }
        None => {
            w.forget(wanted);
        }
    }
    Err(Fail::Refused)
}

/// The names of the networks this computer remembers.
pub fn remembered() -> Vec<String> {
    let Some(w) = Wlan::open() else { return vec![] };
    let mut l = std::ptr::null_mut();
    // SAFETY: as many records as the list says, read before it is freed.
    unsafe {
        if WlanGetProfileList(w.handle, &raw const w.card, None, &raw mut l) != 0 || l.is_null() {
            return vec![];
        }
        let all = std::slice::from_raw_parts((*l).ProfileInfo.as_ptr(), (*l).dwNumberOfItems as usize).iter().map(|p| text(&p.strProfileName)).collect();
        WlanFreeMemory(l.cast());
        all
    }
}

pub fn forget(profile: &str) -> bool {
    Wlan::open().is_some_and(|w| w.forget(profile))
}

/// The connection to the internet, seen from this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    pub ip: String,
    pub router: String,
    pub dns: String,
    /// Bits a second, to here and from here: what the cable or the air allows, not the provider.
    pub down: u64,
    pub up: u64,
}

fn ip(a: &SOCKET_ADDRESS) -> Option<IpAddr> {
    // SAFETY: Windows says how long the address is and of which family.
    let b = unsafe {
        if a.lpSockaddr.is_null() || a.iSockaddrLength < 16 {
            return None;
        }
        std::slice::from_raw_parts(a.lpSockaddr.cast::<u8>(), a.iSockaddrLength as usize)
    };
    match u16::from_ne_bytes([b[0], b[1]]) {
        f if f == AF_INET.0 => Some(Ipv4Addr::new(b[4], b[5], b[6], b[7]).into()),
        f if f == AF_INET6.0 => Some(Ipv6Addr::from(<[u8; 16]>::try_from(b.get(8..24)?).ok()?).into()),
        _ => None,
    }
}

pub fn details() -> Option<Details> {
    let card = NetworkInformation::GetInternetConnectionProfile().ok()?.NetworkAdapter().ok()?.NetworkAdapterId().ok()?;
    let mut n = 16 * 1024u32;
    for _ in 0..3 {
        let mut b = vec![0u64; (n as usize).div_ceil(8)];
        let first = b.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: the buffer is as long as `n` says and aligned for the records; every pointer in
        // them points into it, and it lives until the end of the round.
        unsafe {
            match GetAdaptersAddresses(u32::from(AF_UNSPEC.0), GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST, None, Some(first), &raw mut n) {
                0 => {}
                111 => continue,
                _ => return None,
            }
            let mut at = first;
            while let Some(a) = at.as_ref() {
                at = a.Next;
                let same = a.AdapterName.to_string().is_ok_and(|s| s.trim_matches(['{', '}']).eq_ignore_ascii_case(&format!("{card:?}")));
                if !same {
                    continue;
                }
                // The old kind of address is the one people type.
                let best = |all: Vec<IpAddr>| all.iter().find(|i| i.is_ipv4()).or(all.first()).map(ToString::to_string).unwrap_or_default();
                let (mut ips, mut routers, mut names) = (vec![], vec![], vec![]);
                let mut p = a.FirstUnicastAddress;
                while let Some(u) = p.as_ref() {
                    ips.extend(ip(&u.Address));
                    p = u.Next;
                }
                let mut p = a.FirstGatewayAddress;
                while let Some(u) = p.as_ref() {
                    routers.extend(ip(&u.Address));
                    p = u.Next;
                }
                let mut p = a.FirstDnsServerAddress;
                while let Some(u) = p.as_ref() {
                    names.extend(ip(&u.Address));
                    p = u.Next;
                }
                let known = |v: u64| if v == u64::MAX { 0 } else { v };
                return Some(Details { ip: best(ips), router: best(routers), dns: best(names), down: known(a.ReceiveLinkSpeed), up: known(a.TransmitLinkSpeed) });
            }
        }
        return None;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_passwords_cannot_break_the_profile() {
        let p = profile(b"a<b>&\"c", DOT11_AUTH_ALGO_RSNA_PSK, Some("parola&<1")).unwrap();
        assert!(p.contains("<name>a&lt;b&gt;&amp;&quot;c</name>") && p.contains("<keyMaterial>parola&amp;&lt;1</keyMaterial>"));
        assert!(p.contains("<hex>613C623E262263</hex>") && p.contains(">auto<") && p.contains("WPA2PSK"));
        assert!(profile(b"x", DOT11_AUTH_ALGO_WPA3_SAE, Some("12345678")).unwrap().contains("WPA3SAE"));
    }

    #[test]
    fn open_networks_are_joined_only_when_asked() {
        let p = profile(b"cafenea", DOT11_AUTH_ALGO_80211_OPEN, None).unwrap();
        assert!(p.contains(">manual<") && !p.contains("sharedKey"));
        // A locked one without a password, an open one with, an account: not from here.
        assert_eq!(profile(b"x", DOT11_AUTH_ALGO_RSNA_PSK, None), None);
        assert_eq!(profile(b"x", DOT11_AUTH_ALGO_80211_OPEN, Some("12345678")), None);
        assert_eq!(profile(b"x", DOT11_AUTH_ALGO_RSNA, Some("12345678")), None);
    }

    #[test]
    fn passwords_have_the_length_wifi_wants() {
        assert!(!fits("1234567") && fits("12345678") && fits(&"a".repeat(63)));
        assert!(fits(&"a".repeat(64)) && !fits(&"z".repeat(64)) && !fits(&"a".repeat(65)) && !fits("parolă de casă"));
    }

    /// Only reads; a computer without Wi-Fi or without a network is fine too.
    #[test]
    fn this_computer_says_how_it_is_connected() {
        if let Some(d) = details() {
            assert!(d.ip.parse::<IpAddr>().is_ok());
            assert!(d.router.is_empty() || d.router.parse::<IpAddr>().is_ok());
        }
        assert!(remembered().iter().all(|n| !n.is_empty()));
    }
}
