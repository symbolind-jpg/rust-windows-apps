//! What this computer is, and whether what guards it is on.

use smooth_platform::util::{reg_text, reg_u32, text};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::SecurityCenter::*;
use windows::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW, GetPhysicallyInstalledSystemMemory, GetTickCount64};
use windows::core::PWSTR;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Computer {
    pub name: String,
    pub processor: String,
    /// Threads it works on at once.
    pub threads: usize,
    pub memory: u64,
    /// Each card and its own memory.
    pub graphics: Vec<(String, u64)>,
    pub windows: String,
    /// "10.0.26300.1234"
    pub build: String,
    pub board: String,
    /// Seconds since it started.
    pub up: u64,
}

const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const BOARD: &str = r"HARDWARE\DESCRIPTION\System\BIOS";

/// "Intel(R) Core(TM) i9-14900KF" without the marks and doubled spaces.
fn tidy(s: &str) -> String {
    s.replace("(R)", "").replace("(TM)", "").replace("(tm)", "").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Windows 11 still calls itself 10 in that place.
fn edition(product: &str, build: u32, version: &str) -> String {
    let name = if build >= 22_000 { product.replace("Windows 10", "Windows 11") } else { product.to_owned() };
    if version.is_empty() { name } else { format!("{name}, {version}") }
}

pub fn read() -> Computer {
    let of = |path, name| reg_text(HKEY_LOCAL_MACHINE, path, name).unwrap_or_default();
    let build = of(VERSION, "CurrentBuildNumber");
    let mut name = [0u16; 256];
    let (mut n, mut kilobytes) = (name.len() as u32, 0u64);
    // SAFETY: buffers of ours with their sizes.
    let up = unsafe {
        let _ = GetComputerNameExW(ComputerNamePhysicalDnsHostname, Some(PWSTR(name.as_mut_ptr())), &raw mut n);
        let _ = GetPhysicallyInstalledSystemMemory(&raw mut kilobytes);
        GetTickCount64() / 1000
    };
    let maker = of(BOARD, "BaseBoardManufacturer");
    Computer {
        name: text(&name),
        processor: tidy(&of(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString")),
        threads: std::thread::available_parallelism().map_or(0, usize::from),
        memory: kilobytes * 1024,
        graphics: graphics().unwrap_or_default(),
        windows: edition(&of(VERSION, "ProductName"), build.parse().unwrap_or(0), &of(VERSION, "DisplayVersion")),
        build: format!("10.0.{build}.{}", reg_u32(HKEY_LOCAL_MACHINE, VERSION, "UBR").unwrap_or(0)),
        board: tidy(&format!("{maker} {}", of(BOARD, "BaseBoardProduct"))),
        up,
    }
}

fn graphics() -> windows::core::Result<Vec<(String, u64)>> {
    // SAFETY: plain questions to objects of ours.
    unsafe {
        let f: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut out: Vec<(String, u64)> = vec![];
        for i in 0.. {
            let Ok(d) = f.EnumAdapters1(i).and_then(|a| a.GetDesc1()) else { break };
            let one = (tidy(&text(&d.Description)), d.DedicatedVideoMemory as u64);
            // The same card can be there once for each of its drivers.
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0 && !out.contains(&one) {
                out.push(one);
            }
        }
        Ok(out)
    }
}

/// What guards the computer. Shown only: changing it is left to Windows' own window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guards {
    /// `None`: Windows does not say.
    pub antivirus: Option<bool>,
    pub firewall: Option<bool>,
    /// Windows asks before a program gets an administrator's rights.
    pub asks: Option<bool>,
}

pub fn guards() -> Guards {
    let of = |what: WSC_SECURITY_PROVIDER| {
        let mut h = WSC_SECURITY_PROVIDER_HEALTH::default();
        // SAFETY: a number of ours.
        unsafe { WscGetSecurityProviderHealth(what.0.cast_unsigned(), &raw mut h) }.ok()?;
        match h {
            WSC_SECURITY_PROVIDER_HEALTH_GOOD => Some(true),
            WSC_SECURITY_PROVIDER_HEALTH_POOR | WSC_SECURITY_PROVIDER_HEALTH_SNOOZE => Some(false),
            _ => None,
        }
    };
    Guards {
        antivirus: of(WSC_SECURITY_PROVIDER_ANTIVIRUS),
        firewall: of(WSC_SECURITY_PROVIDER_FIREWALL),
        asks: reg_u32(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System", "EnableLUA").map(|v| v != 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain() {
        assert_eq!(tidy("Intel(R) Core(TM) i9-14900KF"), "Intel Core i9-14900KF");
        assert_eq!(edition("Windows 10 Pro", 26_300, "25H2"), "Windows 11 Pro, 25H2");
        assert_eq!(edition("Windows 10 Pro", 19_045, ""), "Windows 10 Pro");
    }

    #[test]
    fn this_computer_says_what_it_is() {
        let c = read();
        assert!(!c.name.is_empty() && !c.processor.is_empty() && c.windows.starts_with("Windows"));
        assert!(c.memory >= 1 << 30 && c.threads > 0);
    }
}
