//! Alarms and time, without a window: when an alarm rings, and how that is said.
//!
//! Local time is counted in seconds since 1970 as well, as if the clock on the wall were UTC.

use comun::{f, t};
use serde_json::{Value, json};

pub const DAY: i64 = 86_400;
/// Shown through [`day`] and [`day_short`].
pub const DAYS: [(&str, &str); 7] = [("L", "luni"), ("Ma", "marți"), ("Mi", "miercuri"), ("J", "joi"), ("V", "vineri"), ("S", "sâmbătă"), ("D", "duminică")];

pub fn day(i: usize) -> &'static str {
    t(DAYS[i].1)
}

pub fn day_short(i: usize) -> &'static str {
    // English ones are the first two letters; pairs of a letter or two would be taken for other things.
    if comun::lang::romanian() { DAYS[i].0 } else { day(i).get(..2).unwrap_or_default() }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alarm {
    pub id: u32,
    pub hour: u32,
    pub minute: u32,
    pub label: String,
    /// Bit 0 is Monday. None set: it rings once.
    pub days: u8,
    pub on: bool,
    /// When one that rings once does so, in local time.
    pub once: i64,
}

/// 0 is Monday.
pub const fn weekday(local: i64) -> i64 {
    // 1 January 1970 was a Thursday.
    (local.div_euclid(DAY) + 3).rem_euclid(7)
}

impl Alarm {
    fn today(&self, local: i64) -> i64 {
        local.div_euclid(DAY) * DAY + i64::from(self.hour) * 3600 + i64::from(self.minute) * 60
    }

    /// Turned on now: when one that rings once does.
    pub fn arm(&mut self, local: i64) {
        self.on = true;
        let t = self.today(local);
        self.once = if t > local { t } else { t + DAY };
    }

    /// One that rang and does not repeat is off.
    pub const fn is_on(&self, local: i64) -> bool {
        self.on && (self.days != 0 || self.once > local)
    }

    /// The times it rings in the next `weeks`, the first one first.
    pub fn rings(&self, local: i64, weeks: i64) -> Vec<i64> {
        if !self.is_on(local) {
            return vec![];
        }
        if self.days == 0 {
            return vec![self.once];
        }
        let first = self.today(local);
        (0..=weeks * 7).map(|d| first + d * DAY).filter(|t| *t > local && self.days & (1 << weekday(*t)) != 0).collect()
    }

    pub fn clock(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    pub fn days_said(&self, local: i64) -> String {
        match self.days {
            0 if self.is_on(local) => if self.once.div_euclid(DAY) == local.div_euclid(DAY) { t("Azi") } else { t("Mâine") }.into(),
            0 => t("O singură dată").into(),
            0b111_1111 => t("În fiecare zi").into(),
            0b001_1111 => t("De luni până vineri").into(),
            0b110_0000 => t("În weekend").into(),
            d => {
                let list: Vec<&str> = (0..7).filter(|i| d & (1 << i) != 0).map(day).collect();
                let mut s = match list.split_last() {
                    Some((last, [])) => (*last).to_owned(),
                    Some((last, rest)) => f("{} și {}", &[&rest.join(", "), last]),
                    None => String::new(),
                };
                // The first letter, which may be more than one byte.
                if let Some(c) = s.chars().next() {
                    s.replace_range(..c.len_utf8(), &c.to_uppercase().to_string());
                }
                s
            }
        }
    }
}

/// `2 ore`, `1 minut`, `20 de minute`.
fn count(n: i64, one: &str, few: String, many: String) -> String {
    match n {
        1 => one.to_owned(),
        n if n == 0 || (1..20).contains(&(n % 100)) => few,
        _ => many,
    }
}

/// How far away something is, to the minute.
pub fn far(seconds: i64) -> String {
    let m = (seconds + 59) / 60;
    let (d, h, m) = (m / 1440, m / 60 % 24, m % 60);
    let mut parts = vec![];
    if d > 0 {
        parts.push(count(d, t("o zi"), f("{} zile", &[&d]), f("{} de zile", &[&d])));
    }
    if h > 0 {
        parts.push(count(h, t("o oră"), f("{} ore", &[&h]), f("{} de ore", &[&h])));
    }
    if m > 0 && d == 0 {
        parts.push(count(m, t("un minut"), f("{} minute", &[&m]), f("{} de minute", &[&m])));
    }
    match parts.as_slice() {
        [one, two] => f("{} și {}", &[one, two]),
        _ => parts.concat(),
    }
}

/// `1:05:09`, or `05:09` under an hour.
pub fn counted(seconds: i64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// A stopwatch, to the hundredth.
pub fn exact(ms: i64) -> String {
    let point = if comun::lang::romanian() { ',' } else { '.' };
    format!("{}{point}{:02}", counted(ms / 1000), ms / 10 % 100)
}

/// What is kept between two starts of the program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    pub alarms: Vec<Alarm>,
    /// The timer: its length, and either when it ends (UTC) or what is left of it.
    pub length: i64,
    pub ends: i64,
    pub left: i64,
}

impl Kept {
    pub fn write(&self) -> String {
        let alarms: Vec<Value> = self.alarms.iter().map(|a| json!({"id": a.id, "ora": a.hour, "minut": a.minute, "nume": a.label, "zile": a.days, "pornita": a.on, "cand": a.once})).collect();
        json!({"alarme": alarms, "durata": self.length, "pana_la": self.ends, "ramas": self.left}).to_string()
    }

    pub fn read(text: &str) -> Self {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        let n = |v: &Value, k: &str| v[k].as_i64().unwrap_or(0);
        let alarms = v["alarme"].as_array().into_iter().flatten().map(|a| Alarm {
            id: n(a, "id").clamp(0, 999_999) as u32,
            hour: n(a, "ora").clamp(0, 23) as u32,
            minute: n(a, "minut").clamp(0, 59) as u32,
            label: a["nume"].as_str().unwrap_or_default().to_owned(),
            days: (n(a, "zile") & 0x7f) as u8,
            on: a["pornita"].as_bool().unwrap_or(false),
            once: n(a, "cand"),
        });
        Self { alarms: alarms.collect(), length: n(&v, "durata").clamp(0, 99 * 3600), ends: n(&v, "pana_la"), left: n(&v, "ramas").max(0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wednesday, 30 December 2026, 16:00.
    const NOW: i64 = 20_817 * DAY + 16 * 3600;

    fn alarm(hour: u32, minute: u32, days: u8) -> Alarm {
        let mut a = Alarm { id: 1, hour, minute, label: String::new(), days, on: false, once: 0 };
        a.arm(NOW);
        a
    }

    #[test]
    fn the_days_are_the_right_ones() {
        assert_eq!(weekday(NOW), 2);
        assert_eq!(weekday(0), 3);
        assert_eq!(weekday(NOW + 5 * DAY), 0);
    }

    #[test]
    fn once_means_the_next_time_the_clock_shows_it() {
        assert_eq!(alarm(16, 30, 0).rings(NOW, 4), [NOW + 1800]);
        assert_eq!(alarm(16, 0, 0).rings(NOW, 4), [NOW + DAY]);
        assert_eq!(alarm(7, 0, 0).rings(NOW, 4), [NOW + 15 * 3600]);
        assert_eq!(alarm(7, 0, 0).days_said(NOW), t("Mâine"));
        // After it rang it is off by itself.
        assert!(!alarm(16, 30, 0).is_on(NOW + 1801));
    }

    #[test]
    fn a_repeated_one_rings_on_its_days_only() {
        let a = alarm(7, 0, 0b001_1111);
        let r = a.rings(NOW, 1);
        assert_eq!(r[0], NOW + 15 * 3600);
        assert_eq!(r.iter().map(|t| weekday(*t)).collect::<Vec<_>>(), [3, 4, 0, 1, 2]);
        assert!(r.iter().all(|t| t.rem_euclid(DAY) == 7 * 3600));
    }

    #[test]
    fn times_and_days_are_said_as_people_do() {
        let said = |ro, en| if comun::lang::romanian() { ro } else { en };
        assert_eq!(far(3600 + 60), said("o oră și un minut", "1 hour and 1 minute"));
        assert_eq!(far(20 * 60), said("20 de minute", "20 minutes"));
        assert_eq!(far(7 * 3600 + 19 * 60 + 1), said("7 ore și 20 de minute", "7 hours and 20 minutes"));
        assert_eq!(far(2 * DAY + 3600), said("2 zile și o oră", "2 days and 1 hour"));
        assert_eq!(alarm(7, 0, 0b000_0101).days_said(NOW), said("Luni și miercuri", "Monday and Wednesday"));
        assert_eq!(alarm(7, 0, 0b010_0000).days_said(NOW), said("Sâmbătă", "Saturday"));
        assert_eq!((counted(65).as_str(), counted(3661).as_str(), exact(61_239).as_str()), ("01:05", "1:01:01", said("01:01,23", "01:01.23")));
    }

    /// Texts that stand in tables are not found by the check in `comun`, which looks for the calls of `t`.
    #[test]
    fn texts_in_tables_have_their_english() {
        let missing: Vec<&str> = DAYS.iter().map(|d| d.1).chain(crate::Page::ALL.iter().map(|p| p.1)).filter(|ro| comun::lang::english(ro) == *ro).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn what_is_kept_comes_back() {
        let mut a = alarm(7, 5, 3);
        a.label = "Trezirea \"mare\"".into();
        let k = Kept { alarms: vec![a], length: 300, ends: 0, left: 120 };
        assert_eq!(Kept::read(&k.write()), k);
        assert_eq!(Kept::read("stricat"), Kept::default());
    }
}
