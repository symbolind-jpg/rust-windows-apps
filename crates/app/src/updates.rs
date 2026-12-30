//! Windows' updates, through the agent Windows itself uses: what waits, how long they are put off,
//! and, from the copy with an administrator's rights, installing them.

use smooth_platform::util::reg_text;
use windows::Win32::Foundation::{DECIMAL, E_FAIL, VARIANT_TRUE};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::UpdateAgent::*;
use windows::core::*;

/// Where Windows keeps what was chosen on its page of updates.
pub const CHOICES: &str = r"SOFTWARE\Microsoft\WindowsUpdate\UX\Settings";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub id: String,
    pub name: String,
    /// At most so many bytes; 0 when Windows does not say.
    pub size: u64,
    /// Windows offers it, but does not install it unasked.
    pub optional: bool,
    /// Its terms were not accepted yet.
    pub terms: bool,
    /// Its own window asks things: Windows' page is the place for it.
    pub asks: bool,
    pub ready: bool,
}

/// `1767089040` as `2025-12-30T10:04:00Z`.
pub fn stamp(utc: i64) -> String {
    let (y, m, d) = date(utc);
    let s = utc.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}
/// The day of the moment: year, month, day.
pub fn date(at: i64) -> (i64, i64, i64) {
    // Years counted from March, so the odd day of February is the last one.
    let z = at.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}
/// The moment written as above. Windows leaves nothing out.
pub fn unstamp(s: &str) -> Option<i64> {
    let part = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (part(0..4)?, part(5..7)?, part(8..10)?);
    let time = part(11..13)? * 3600 + part(14..16)? * 60 + part(17..19)?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1970..3000).contains(&y) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = y / 400 * 146_097 + (y % 400) * 365 + y % 400 / 4 - y % 400 / 100 + doy - 719_468;
    Some(days * 86_400 + time)
}

/// Until when updates are put off, if they are.
pub fn paused(now: i64) -> Option<i64> {
    reg_text(HKEY_LOCAL_MACHINE, CHOICES, "PauseUpdatesExpiryTime").and_then(|t| unstamp(&t)).filter(|t| *t > now)
}

fn session() -> Result<IUpdateSession> {
    // SAFETY: COM is started on every thread this is called from.
    unsafe {
        let s: IUpdateSession = CoCreateInstance(&UpdateSession, None, CLSCTX_ALL)?;
        s.SetClientApplicationID(&BSTR::from("Settings"))?;
        Ok(s)
    }
}

/// Everything Windows has for this computer and it does not have yet.
fn waiting(s: &IUpdateSession) -> Result<Vec<IUpdate>> {
    // SAFETY: plain questions to objects of ours.
    unsafe {
        let found = s.CreateUpdateSearcher()?.Search(&BSTR::from("IsInstalled=0 and IsHidden=0"))?;
        if !matches!(found.ResultCode()?, r if r == orcSucceeded || r == orcSucceededWithErrors) {
            return Err(E_FAIL.into());
        }
        let all = found.Updates()?;
        (0..all.Count()?).map(|i| all.get_Item(i)).collect()
    }
}

fn describe(u: &IUpdate) -> Result<Update> {
    // SAFETY: as above.
    unsafe {
        let bytes = |d: DECIMAL| d.Anonymous2.Lo64 / 10u64.pow(u32::from(d.Anonymous1.Anonymous.scale.min(19)));
        let (least, most) = (u.MinDownloadSize().map_or(0, bytes), u.MaxDownloadSize().map_or(0, bytes));
        // The antivirus says up to 1.7 GB for a few MB of news: a number that far off says nothing.
        let size = if least.saturating_mul(20) < most && most > 100 << 20 { 0 } else { most };
        Ok(Update {
            id: u.Identity()?.UpdateID()?.to_string(),
            name: u.Title()?.to_string(),
            size,
            optional: u.cast::<IUpdate3>().and_then(|u| u.BrowseOnly()).is_ok_and(|b| b == VARIANT_TRUE),
            terms: u.EulaAccepted().is_ok_and(|a| a != VARIANT_TRUE),
            asks: u.InstallationBehavior().and_then(|b| b.CanRequestUserInput()).is_ok_and(|b| b == VARIANT_TRUE),
            ready: u.IsDownloaded().is_ok_and(|b| b == VARIANT_TRUE),
        })
    }
}

/// Asks Microsoft; may take a minute. The error is Windows' own number for it.
pub fn look() -> std::result::Result<Vec<Update>, String> {
    let all = session().and_then(|s| waiting(&s)).map_err(|e| format!("0x{:08X}", e.code().0))?;
    let mut all: Vec<Update> = all.iter().filter_map(|u| describe(u).ok()).collect();
    all.sort_by_key(|u| (u.optional, u.name.to_lowercase()));
    Ok(all)
}

/// Something installed waits for the computer to start again.
pub fn restart_needed() -> bool {
    // SAFETY: as above.
    unsafe { CoCreateInstance::<_, ISystemInformation>(&SystemInformation, None, CLSCTX_ALL).and_then(|i| i.RebootRequired()) }.is_ok_and(|r| r == VARIANT_TRUE)
}

/// What the copy at work says while it installs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// From 1.
    pub at: u32,
    pub of: u32,
    /// Downloaded already, and going in.
    pub installing: bool,
}

impl Step {
    fn line(self) -> String {
        format!("pas {} {} {}", self.at, self.of, u8::from(self.installing))
    }
    pub fn parse(line: &str) -> Option<Self> {
        let mut w = line.split(' ');
        let step = (w.next()? == "pas").then_some(Self { at: w.next()?.parse().ok()?, of: w.next()?.parse().ok()?, installing: w.next()? == "1" })?;
        (w.next().is_none() && (1..=step.of).contains(&step.at)).then_some(step)
    }
}

/// Downloads and installs the updates with these identities, one after another, and nothing else.
/// Needs an administrator. `false` when any of them did not go in.
pub fn install(ids: &[String], say: &mut impl FnMut(&str)) -> bool {
    let mut done = || -> Result<bool> {
        let s = session()?;
        // SAFETY: as above.
        let chosen: Vec<IUpdate> = waiting(&s)?.into_iter().filter(|u| unsafe { u.Identity().and_then(|i| i.UpdateID()) }.is_ok_and(|id| ids.iter().any(|i| i.eq_ignore_ascii_case(&id.to_string())))).collect();
        let mut fine = chosen.len() == ids.len();
        let of = chosen.len() as u32;
        for (at, u) in (1..).zip(&chosen) {
            say(&Step { at, of, installing: false }.line());
            let mut one = || -> Result<bool> {
                // SAFETY: as above.
                unsafe {
                    if u.EulaAccepted()? != VARIANT_TRUE {
                        // The question before this said so, and was answered with yes.
                        u.AcceptEula()?;
                    }
                    let list: IUpdateCollection = CoCreateInstance(&UpdateCollection, None, CLSCTX_ALL)?;
                    list.Add(u)?;
                    if u.IsDownloaded()? != VARIANT_TRUE {
                        let d = s.CreateUpdateDownloader()?;
                        d.SetUpdates(&list)?;
                        if d.Download()?.ResultCode()? != orcSucceeded {
                            return Ok(false);
                        }
                    }
                    say(&Step { at, of, installing: true }.line());
                    let i = s.CreateUpdateInstaller()?;
                    i.SetUpdates(&list)?;
                    let r = i.Install()?.ResultCode()?;
                    Ok(r == orcSucceeded || r == orcSucceededWithErrors)
                }
            };
            // One that fails does not keep the others from going in.
            fine &= one().unwrap_or(false);
        }
        Ok(fine)
    };
    done().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_are_written_as_windows_does() {
        for (at, s) in [(0, "1970-01-01T00:00:00Z"), (951_782_400, "2000-02-29T00:00:00Z"), (1_798_628_645, "2026-12-30T11:04:05Z"), (1_767_225_599, "2025-12-31T23:59:59Z")] {
            assert_eq!(stamp(at), s);
            assert_eq!(unstamp(s), Some(at));
        }
        for day in (0..40_000).step_by(17) {
            assert_eq!(unstamp(&stamp(day * 86_400 + 61)), Some(day * 86_400 + 61));
        }
        for bad in ["", "2026", "2026-13-01T00:00:00Z", "mâine, la prânz, după masă"] {
            assert_eq!(unstamp(bad), None);
        }
    }

    #[test]
    fn a_step_is_read_as_it_was_said() {
        let s = Step { at: 2, of: 3, installing: true };
        assert_eq!(Step::parse(&s.line()), Some(s));
        for bad in ["", "pas", "pas 4 3 0", "pas 0 3 0", "pas 1 3 0 x", "gata"] {
            assert_eq!(Step::parse(bad), None, "{bad}");
        }
    }
}
