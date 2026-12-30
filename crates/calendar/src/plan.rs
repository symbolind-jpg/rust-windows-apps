//! What is in the calendar, without a window: free days, events, and what is said about them.
//!
//! Days are counted from 1 January 1970.

use comun::day::{DAY, civil, days, in_month, weekday};
use comun::t;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Again {
    #[default]
    Never,
    Week,
    Month,
    Year,
}
impl Again {
    pub const ALL: [(Self, &str); 4] = [(Self::Never, "O dată"), (Self::Week, "Săptămânal"), (Self::Month, "Lunar"), (Self::Year, "Anual")];
}

/// Minutes before, for a notice.
pub const BEFORE: [(Option<i64>, &str); 5] = [(None, "Nu"), (Some(0), "La oră"), (Some(15), "15 min"), (Some(60), "O oră"), (Some(1440), "O zi")];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub id: u32,
    pub name: String,
    pub day: i64,
    /// Minutes from midnight; `None`: the whole day.
    pub at: Option<i64>,
    pub before: Option<i64>,
    pub again: Again,
}

impl Event {
    pub fn is_on(&self, day: i64) -> bool {
        if day < self.day {
            return false;
        }
        let ((_, m, d), (y2, m2, d2)) = (civil(self.day), civil(day));
        // The 31st falls on the last day of a shorter month, 29 February on the 28th.
        let same = d2 == d || d2 < d && d2 == in_month(y2, m2);
        match self.again {
            Again::Never => day == self.day,
            Again::Week => weekday(day) == weekday(self.day),
            Again::Month => same,
            Again::Year => m == m2 && same,
        }
    }

    /// Local times of its notices from now to `ahead` days.
    pub fn notices(&self, now: i64, ahead: i64) -> Vec<i64> {
        let Some(before) = self.before else { return vec![] };
        let today = now.div_euclid(DAY);
        // One for the whole day is told at nine.
        let at = self.at.unwrap_or(9 * 60);
        (today..=today + ahead).filter(|d| self.is_on(*d)).map(|d| d * DAY + (at - before) * 60).filter(|t| *t > now).collect()
    }

    pub fn clock(&self) -> String {
        self.at.map_or_else(|| t("Toată ziua").into(), clock)
    }
}

pub fn clock(at: i64) -> String {
    format!("{:02}:{:02}", at / 60, at % 60)
}

/// The Orthodox Easter Sunday, after Meeus; right from 1900 to 2099.
const fn easter(y: i64) -> i64 {
    let d = (19 * (y % 19) + 15) % 30;
    let e = (2 * (y % 4) + 4 * (y % 7) - d + 34) % 7;
    let n = d + e + 114;
    days(y, n / 31, n % 31 + 1) + 13
}

/// The days nobody works in Romania, by law.
pub fn holiday(day: i64) -> Option<&'static str> {
    let (y, m, d) = civil(day);
    match day - easter(y) {
        -2 => return Some(t("Vinerea Mare")),
        0 | 1 => return Some(t("Paștele")),
        49 | 50 => return Some(t("Rusaliile")),
        _ => {}
    }
    Some(match (m, d) {
        (1, 1 | 2) => t("Anul Nou"),
        (1, 6) => t("Boboteaza"),
        (1, 7) => t("Sfântul Ion"),
        (1, 24) => t("Unirea"),
        (5, 1) => t("Ziua Muncii"),
        (6, 1) => t("Ziua Copilului"),
        (8, 15) => t("Sfânta Maria"),
        (11, 30) => t("Sfântul Andrei"),
        (12, 1) => t("Ziua Națională"),
        (12, 25 | 26) => t("Crăciunul"),
        _ => return None,
    })
}

/// `14:30 dentist`, `ora 9 ședință` or only words: the time, if there is one in front, and the rest.
pub fn heard(text: &str) -> (Option<i64>, String) {
    let text = text.trim();
    let rest = text.strip_prefix("ora ").or_else(|| text.strip_prefix("Ora "));
    let (first, words) = rest.unwrap_or(text).split_once(' ').unwrap_or((rest.unwrap_or(text), ""));
    let time = match first.split_once([':', '.']) {
        Some((h, m)) if m.len() == 2 => h.parse::<i64>().ok().zip(m.parse::<i64>().ok()),
        // A bare number is a time only after "ora".
        None if rest.is_some() => first.parse().ok().map(|h| (h, 0)),
        _ => None,
    };
    match time.filter(|(h, m)| (0..24).contains(h) && (0..60).contains(m)) {
        Some((h, m)) if !words.trim().is_empty() => (Some(h * 60 + m), words.trim().to_owned()),
        _ => (None, text.to_owned()),
    }
}

pub fn write(all: &[Event]) -> String {
    let list: Vec<Value> = all
        .iter()
        .map(|e| {
            let (y, m, d) = civil(e.day);
            json!({"id": e.id, "nume": e.name, "zi": format!("{y:04}-{m:02}-{d:02}"), "ora": e.at.map(clock), "anunta": e.before, "repeta": Again::ALL.iter().position(|a| a.0 == e.again)})
        })
        .collect();
    serde_json::to_string_pretty(&json!({"evenimente": list})).unwrap_or_default()
}

/// `None`: the text is no calendar, so it must not be written over.
pub fn read(text: &str) -> Option<Vec<Event>> {
    let v: Value = serde_json::from_str(text).ok()?;
    let two = |s: &str, by: char| s.split_once(by).and_then(|(a, b)| Some((a.parse::<i64>().ok()?, b.to_owned())));
    let one = |e: &Value| {
        let (y, rest) = two(e["zi"].as_str()?, '-')?;
        let (m, d) = two(&rest, '-')?;
        let at = e["ora"].as_str().and_then(|s| two(s, ':')).and_then(|(h, m)| Some(h * 60 + m.parse::<i64>().ok()?));
        Some(Event {
            id: u32::try_from(e["id"].as_u64()?).ok()?,
            name: e["nume"].as_str()?.to_owned(),
            day: days(y, m.clamp(1, 12), d.parse::<i64>().ok()?.clamp(1, 31)),
            at: at.filter(|a| (0..1440).contains(a)),
            before: e["anunta"].as_i64(),
            again: e["repeta"].as_u64().and_then(|i| Again::ALL.get(usize::try_from(i).ok()?)).map_or(Again::Never, |a| a.0),
        })
    };
    Some(v["evenimente"].as_array()?.iter().filter_map(one).collect())
}

/// Those of one day, the ones for the whole day first.
pub fn of(all: &[Event], day: i64) -> Vec<&Event> {
    let mut l: Vec<_> = all.iter().filter(|e| e.is_on(day)).collect();
    l.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.name.cmp(&b.name)));
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easter_is_when_the_church_says() {
        for (y, m, d) in [(2024, 5, 5), (2025, 4, 20), (2026, 4, 12), (2027, 5, 2), (2028, 4, 16)] {
            assert_eq!(easter(y), days(y, m, d), "{y}");
        }
        assert_eq!(holiday(days(2026, 6, 1)), Some(t("Rusaliile")));
        assert_eq!(holiday(days(2026, 4, 10)), Some(t("Vinerea Mare")));
        assert_eq!(holiday(days(2026, 12, 30)), None);
    }

    /// Texts that stand in tables are not found by the check in `comun`, which looks for the calls of `t`.
    #[test]
    fn texts_in_tables_have_their_english() {
        let all = Again::ALL.iter().map(|a| a.1).chain(BEFORE.iter().map(|b| b.1)).chain(comun::day::MONTHS).chain(comun::day::WEEK);
        let missing: Vec<&str> = all.filter(|ro| comun::lang::english(ro) == *ro && *ro != "15 min").collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn a_time_in_front_is_understood() {
        assert_eq!(heard("14:30 Dentist"), (Some(870), "Dentist".into()));
        assert_eq!(heard("ora 9 ședință"), (Some(540), "ședință".into()));
        assert_eq!(heard("9.05 tren"), (Some(545), "tren".into()));
        for s in ["2 pâini", "25:00 nimic", "14:30", "3.5 kg mere", "ora închiderii"] {
            assert_eq!(heard(s), (None, s.to_owned()));
        }
    }

    #[test]
    fn repeated_ones_fall_on_the_right_days() {
        let e = |again| Event { day: days(2027, 1, 31), again, ..Event::default() };
        assert!(e(Again::Month).is_on(days(2027, 2, 28)) && !e(Again::Month).is_on(days(2027, 3, 30)) && e(Again::Month).is_on(days(2027, 3, 31)));
        assert!(e(Again::Week).is_on(days(2027, 2, 7)) && !e(Again::Week).is_on(days(2027, 1, 24)));
        let leap = Event { day: days(2028, 2, 29), again: Again::Year, ..Event::default() };
        assert!(leap.is_on(days(2029, 2, 28)) && !leap.is_on(days(2032, 2, 28)) && leap.is_on(days(2032, 2, 29)));
    }

    #[test]
    fn notices_come_before_and_never_in_the_past() {
        let now = days(2026, 12, 30) * DAY + 16 * 3600;
        let e = Event { day: days(2026, 12, 30), at: Some(17 * 60), before: Some(15), again: Again::Week, ..Event::default() };
        assert_eq!(e.notices(now, 7), [now + 45 * 60, now + 45 * 60 + 7 * DAY]);
        assert!(Event { before: Some(60), again: Again::Never, ..e }.notices(now, 7).is_empty());
    }

    #[test]
    fn what_is_kept_comes_back_and_nonsense_is_not_taken() {
        let all = vec![
            Event { id: 1, name: "Ziua \"mamei\"".into(), day: days(2027, 3, 8), at: None, before: Some(1440), again: Again::Year },
            Event { id: 2, name: "Dentist".into(), day: 20_817, at: Some(870), before: None, again: Again::Never },
        ];
        assert_eq!(read(&write(&all)), Some(all));
        assert_eq!(read("stricat"), None);
    }
}
