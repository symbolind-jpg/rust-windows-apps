//! Windows' own night light: whether it is on, how warm it is and between which hours. Windows has
//! no question for it, only two values in the registry that its settings page writes. They are
//! changed only when every byte of them is understood; otherwise they are left alone.

use smooth_platform::util::{now, reg_bytes};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_BINARY, RegSetKeyValueW};
use windows::core::{HSTRING, w};

use crate::bond::{self, Field, INT16, INT32, Value};

const STORE: &str = r"Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current";
const STATE: &str = r"default$windows.data.bluelightreduction.bluelightreductionstate\windows.data.bluelightreduction.bluelightreductionstate";
const SETTINGS: &str = r"default$windows.data.bluelightreduction.settings\windows.data.bluelightreduction.settings";

/// The coldest and the warmest light, in kelvins, at the ends of Windows' own slider.
const COLD: i64 = 6500;
const WARM: i64 = 1200;
/// Where the slider stands before anybody moves it.
const USUAL: i64 = 4000;

/// An hour and its minutes.
pub type Hour = (u8, u8);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Night {
    pub on: bool,
    /// 0 as in daylight, 1 the warmest.
    pub warmth: f32,
    /// Turns on and off by itself.
    pub by_itself: bool,
    /// At sunset and sunrise rather than at the hours below.
    pub with_sun: bool,
    pub from: Hour,
    pub to: Hour,
}

/// A value of the store: an envelope with the moment it was written, and in it the setting.
struct Kept {
    outer: Vec<Field>,
    outer_zeros: usize,
    inner: Vec<Field>,
    inner_zeros: usize,
}

/// The list inside the envelope, and the moment on it.
fn parts(outer: &[Field]) -> Option<(&Vec<u8>, u64)> {
    let Value::Struct(envelope) = bond::get(outer, 1)? else { return None };
    let Value::Unsigned(_, at) = bond::get(envelope, 0)? else { return None };
    let Value::Struct(holder) = bond::get(envelope, 1)? else { return None };
    let Value::Bytes(_, bytes) = bond::get(holder, 1)? else { return None };
    Some((bytes, *at))
}

fn open(bytes: &[u8]) -> Option<Kept> {
    let (outer, outer_zeros) = bond::read(bytes)?;
    let (inner, inner_zeros) = bond::read(parts(&outer)?.0)?;
    Some(Kept { outer, outer_zeros, inner, inner_zeros })
}

impl Kept {
    /// The bytes with what is in `inner` now, dated `at` but never before what was there: Windows
    /// ignores a value older than the one it knows.
    fn close(&self, at: u64) -> Option<Vec<u8>> {
        let mut outer = self.outer.clone();
        let was = parts(&outer)?.1;
        let Some(Value::Struct(envelope)) = outer.iter_mut().find(|f| f.id == 1).map(|f| &mut f.value) else { return None };
        for f in envelope {
            match (&mut f.value, f.id) {
                (Value::Unsigned(_, t), 0) => *t = at.max(was + 1),
                (Value::Struct(holder), 1) => {
                    for f in holder {
                        if let (Value::Bytes(_, b), 1) = (&mut f.value, f.id) {
                            *b = bond::write(&self.inner, self.inner_zeros);
                        }
                    }
                }
                _ => {}
            }
        }
        Some(bond::write(&outer, self.outer_zeros))
    }
}

fn hour(fields: &[Field], id: u16) -> Option<Hour> {
    let Value::Struct(h) = bond::get(fields, id)? else { return None };
    let part = |id| match bond::get(h, id) {
        Some(Value::I8(v)) => u8::try_from(*v).ok(),
        None => Some(0),
        Some(_) => None,
    };
    Some((part(0).filter(|h| *h < 24)?, part(1).filter(|m| *m < 60)?))
}
/// Windows leaves out what is zero.
fn hour_value((h, m): Hour) -> Value {
    let part = |id, v: u8| (v != 0).then(|| Field { id, value: Value::I8(v.cast_signed()) });
    Value::Struct([part(0, h), part(1, m)].into_iter().flatten().collect())
}

#[expect(clippy::cast_precision_loss, reason = "a few thousand kelvins")]
fn warmth(kelvins: i64) -> f32 {
    ((COLD - kelvins) as f32 / (COLD - WARM) as f32).clamp(0., 1.)
}
#[expect(clippy::cast_precision_loss, clippy::cast_possible_truncation, reason = "a few thousand kelvins")]
fn kelvins(warmth: f32) -> i64 {
    COLD - ((COLD - WARM) as f32 * warmth.clamp(0., 1.)).round() as i64
}

fn night(state: &Kept, settings: &Kept) -> Option<Night> {
    let s = &settings.inner;
    let flag = |id, usual| match bond::get(s, id) {
        Some(Value::Bool(b)) => Some(*b),
        None => Some(usual),
        Some(_) => None,
    };
    let kelvins = match bond::get(s, 40) {
        Some(Value::Signed(INT16, k)) => *k,
        None => USUAL,
        Some(_) => return None,
    };
    Some(Night {
        // On is a field that is there, whatever it holds.
        on: bond::get(&state.inner, 0).is_some(),
        warmth: warmth(kelvins),
        by_itself: flag(0, false)?,
        with_sun: flag(10, true)?,
        from: hour(s, 20).unwrap_or((21, 0)),
        to: hour(s, 30).unwrap_or((7, 0)),
    })
}

fn apply(state: &mut Kept, settings: &mut Kept, was: Night, now: Night) {
    if was.on != now.on {
        bond::set(&mut state.inner, 0, now.on.then_some(Value::Signed(INT32, 0)));
    }
    let s = &mut settings.inner;
    if was.by_itself != now.by_itself {
        bond::set(s, 0, now.by_itself.then_some(Value::Bool(true)));
    }
    if was.with_sun != now.with_sun {
        bond::set(s, 10, (!now.with_sun).then_some(Value::Bool(false)));
    }
    if was.from != now.from {
        bond::set(s, 20, Some(hour_value(now.from)));
    }
    if was.to != now.to {
        bond::set(s, 30, Some(hour_value(now.to)));
    }
    if (was.warmth - now.warmth).abs() > 0.001 {
        bond::set(s, 40, Some(Value::Signed(INT16, kelvins(now.warmth))));
    }
}

fn kept(name: &str) -> Option<Kept> {
    open(&reg_bytes(HKEY_CURRENT_USER, &format!(r"{STORE}\{name}"), "Data")?)
}

/// `None`: this Windows keeps it in a way that is not known here.
pub fn read() -> Option<Night> {
    night(&kept(STATE)?, &kept(SETTINGS)?)
}

/// Writes only the value that differs.
pub fn set(now_wanted: Night) -> bool {
    let (Some(mut state), Some(mut settings)) = (kept(STATE), kept(SETTINGS)) else { return false };
    let Some(was) = night(&state, &settings) else { return false };
    let (state_was, settings_was) = (state.inner.clone(), settings.inner.clone());
    apply(&mut state, &mut settings, was, now_wanted);
    let write = |k: &Kept, name: &str| {
        let Some(bytes) = u64::try_from(now()).ok().and_then(|t| k.close(t)) else { return false };
        // SAFETY: the data and its length belong together.
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(format!(r"{STORE}\{name}")), w!("Data"), REG_BINARY.0, Some(bytes.as_ptr().cast()), bytes.len() as u32).is_ok() }
    };
    // The warmth and the hours first, so it comes on as it was asked for.
    (settings.inner == settings_was || write(&settings, SETTINGS)) && (state.inner == state_was || write(&state, STATE))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFF: &str = "43420100 0A020100 2A06 83C8B2CC06 2A2B0E13 43420100 D00A02 C614 B3C4D2A4D6EDA6EE01 00 000000";
    const PLAIN: &str = "43420100 0A020100 2A06 82C8B2CC06 2A2B0E18 43420100 C20A00 CA140E1500 CA1E0E0700 CA3200 CA3C00 00 000000";

    fn bytes(hex: &str) -> Vec<u8> {
        let hex: String = hex.split_whitespace().collect();
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn what_windows_wrote_is_understood() {
        let n = night(&open(&bytes(OFF)).unwrap(), &open(&bytes(PLAIN)).unwrap()).unwrap();
        assert!(!n.on && !n.by_itself && !n.with_sun);
        assert_eq!((n.from, n.to), ((21, 0), (7, 0)));
        assert!((n.warmth - warmth(USUAL)).abs() < 0.001);
    }

    #[test]
    fn a_change_can_be_read_back_and_undone() {
        let (mut state, mut settings) = (open(&bytes(OFF)).unwrap(), open(&bytes(PLAIN)).unwrap());
        let was = night(&state, &settings).unwrap();
        let wanted = Night { on: true, warmth: 0.75, by_itself: true, with_sun: false, from: (22, 30), to: (0, 15) };
        apply(&mut state, &mut settings, was, wanted);
        let state_bytes = state.close(2_000_000_000).unwrap();
        // The field Windows itself writes for "on", right after the start of the inner value.
        assert!(state_bytes.windows(7).any(|w| w == [0x43, 0x42, 1, 0, 0x10, 0, 0xD0]));
        let (mut state, mut settings) = (open(&state_bytes).unwrap(), open(&settings.close(2_000_000_000).unwrap()).unwrap());
        let read = night(&state, &settings).unwrap();
        assert_eq!((read.on, read.by_itself, read.with_sun, read.from, read.to), (true, true, false, (22, 30), (0, 15)));
        assert!((read.warmth - 0.75).abs() < 0.001);
        apply(&mut state, &mut settings, read, Night { warmth: read.warmth, ..was });
        assert_eq!(state.inner, open(&bytes(OFF)).unwrap().inner);
    }

    #[test]
    fn the_date_never_goes_back() {
        let k = open(&bytes(OFF)).unwrap();
        let was = parts(&k.outer).unwrap().1;
        assert_eq!(parts(&open(&k.close(5).unwrap()).unwrap().outer).unwrap().1, was + 1);
    }

    /// Reads what this computer has; Windows without it is fine too.
    #[test]
    fn this_computer_is_understood_or_left_alone() {
        if let Some(n) = read() {
            assert!((0. ..=1.).contains(&n.warmth) && n.from.0 < 24 && n.to.0 < 24, "{n:?}");
        }
    }
}
