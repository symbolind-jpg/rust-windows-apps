//! Notices told to Windows ahead of time: they come with the program closed too.

use smooth_platform::util;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::DateTime;
use windows::UI::Notifications::{ScheduledToastNotification, ToastNotificationManager, ToastNotifier};
use windows::core::{HSTRING, Result};

/// The moment the wall clock shows `local`, also across a change to summer time.
pub fn to_utc(local: i64) -> i64 {
    let guess = local - (util::local_now() - util::now());
    guess + (local - util::to_local(guess))
}

/// Text as it may stand inside a notice.
pub fn safe(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// What the program with this name in Start may tell.
pub fn notifier(program: &str) -> Result<ToastNotifier> {
    // A trial copy leaves the notices of the real program alone.
    let own = if cfg!(feature = "proba") { ".Proba" } else { "" };
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(format!("{program}{own}")))
}

pub fn add(n: &ToastNotifier, id: &str, utc: i64, xml: &str) -> Result<()> {
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;
    let at = DateTime { UniversalTime: (utc + 11_644_473_600) * 10_000_000 };
    let t = ScheduledToastNotification::CreateScheduledToastNotification(&doc, at)?;
    t.SetId(&HSTRING::from(id))?;
    n.AddToSchedule(&t)
}

pub fn forget(n: &ToastNotifier, which: impl Fn(&str) -> bool) -> Result<()> {
    for t in n.GetScheduledToastNotifications()? {
        if which(&t.Id()?.to_string()) {
            n.RemoveFromSchedule(&t)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wall_clock_is_turned_back_right_in_summer_and_winter() {
        // Noon on 15 January and 15 July 2027.
        for local in [20_833 * 86_400 + 43_200, 21_014 * 86_400 + 43_200] {
            assert_eq!(util::to_local(to_utc(local)), local);
        }
    }
}
