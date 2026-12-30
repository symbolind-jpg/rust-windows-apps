//! Ringing is left to Windows: it is told ahead of time and rings with the program closed.

use comun::toast::{add, forget, notifier, safe, to_utc};
use comun::{f, t};
use smooth_platform::util;
use windows::core::Result;

use crate::when::Alarm;

/// How far ahead a repeated alarm is told to Windows; each start of the program tells it again.
const WEEKS: i64 = 26;
const TIMER: &str = "t";

fn toast(title: &str, text: &str, snooze: bool, quiet: bool) -> String {
    let later = if snooze {
        format!(
            r#"<input id="cat" type="selection" defaultInput="10"><selection id="5" content="{}"/><selection id="10" content="{}"/><selection id="30" content="{}"/></input><action activationType="system" arguments="snooze" hint-inputId="cat" content="{}"/>"#,
            t("5 minute"),
            t("10 minute"),
            t("30 de minute"),
            t("Amână")
        )
    } else {
        String::new()
    };
    let sound = if quiet { r#"<audio silent="true"/>"# } else { r#"<audio src="ms-winsoundevent:Notification.Looping.Alarm2" loop="true"/>"# };
    format!(
        r#"<toast scenario="alarm"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>{sound}<actions>{later}<action activationType="system" arguments="dismiss" content="{}"/></actions></toast>"#,
        safe(title),
        safe(text),
        t("Oprește")
    )
}

/// Tells Windows about all alarms, in place of what it knew.
pub fn alarms(id: &str, all: &[Alarm]) -> Result<()> {
    let n = notifier(id)?;
    forget(&n, |i| i != TIMER)?;
    let local = util::local_now();
    for a in all {
        let title = if a.label.trim().is_empty() { t("Alarmă") } else { a.label.trim() };
        let xml = toast(title, &f("E ora {}", &[&a.clock()]), true, false);
        for (i, at) in a.rings(local, WEEKS).into_iter().enumerate() {
            add(&n, &format!("a{}-{i}", a.id), to_utc(at), &xml)?;
        }
    }
    Ok(())
}

/// The timer's end; `None`: it was stopped.
pub fn timer(id: &str, ends: Option<(i64, String)>) -> Result<()> {
    let n = notifier(id)?;
    forget(&n, |i| i == TIMER)?;
    match ends {
        Some((utc, length)) if utc > util::now() => add(&n, TIMER, utc, &toast(t("Timpul a trecut"), &length, false, std::env::var_os("CEAS_TACUT").is_some())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::core::HSTRING;

    use super::*;

    #[test]
    fn windows_takes_the_words_whatever_is_in_them() {
        let doc = XmlDocument::new().unwrap();
        doc.LoadXml(&HSTRING::from(toast("Pâine & <lapte> \"mic\"", "E ora 07:00", true, false))).unwrap();
        assert!(doc.GetXml().unwrap().to_string().contains("Pâine &amp; &lt;lapte&gt;"));
    }
}
