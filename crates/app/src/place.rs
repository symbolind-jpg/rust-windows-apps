//! How the screens stand: which one is the main one, who is beside whom, which way up they are,
//! how large text is on them, and high dynamic range. All of it goes through the one question
//! Windows has for the whole arrangement, so the arrangement before can be put back whole.

use smooth_platform::util::text;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, LUID, POINTL};

/// The arrangement as Windows gave it, to be put back.
#[derive(Clone, Default)]
pub struct Shape {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

/// Which screens show something, when there are more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    Both,
    Same,
    First,
    Second,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// `\\.\DISPLAY1`
    pub device: String,
    /// What the screen calls itself.
    pub name: String,
    pub at: Rect,
    /// Quarter turns, 0–3.
    pub turned: u8,
    /// Percents it can have, and the one it has. Empty: not known, and not touched.
    pub scales: Vec<u32>,
    pub scale: u32,
    /// `None`: the screen has no high dynamic range.
    pub hdr: Option<bool>,
}

fn all(which: QUERY_DISPLAY_CONFIG_FLAGS) -> Option<Shape> {
    // Something may be plugged in between the two questions.
    for _ in 0..3 {
        let (mut p, mut m) = (0, 0);
        // SAFETY: the arrays are as long as Windows asked for, and shortened to what it filled.
        unsafe {
            if GetDisplayConfigBufferSizes(which, &raw mut p, &raw mut m) != ERROR_SUCCESS {
                return None;
            }
            let mut s = Shape { paths: vec![Default::default(); p as usize], modes: vec![Default::default(); m as usize] };
            if QueryDisplayConfig(which, &raw mut p, s.paths.as_mut_ptr(), &raw mut m, s.modes.as_mut_ptr(), None) == ERROR_SUCCESS {
                s.paths.truncate(p as usize);
                s.modes.truncate(m as usize);
                return Some(s);
            }
        }
    }
    None
}

pub fn shape() -> Option<Shape> {
    all(QDC_ONLY_ACTIVE_PATHS)
}

/// How many screens are plugged in, showing something or not.
pub fn plugged() -> usize {
    let Some(s) = all(QDC_ALL_PATHS) else { return 0 };
    let mut seen: Vec<(u32, i32, u32)> = s.paths.iter().filter(|p| p.targetInfo.targetAvailable.as_bool()).map(|p| (p.targetInfo.adapterId.LowPart, p.targetInfo.adapterId.HighPart, p.targetInfo.id)).collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

fn header(kind: i32, size: usize, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(kind), size: size as u32, adapterId: adapter, id }
}
/// Asks about a screen. Every packet starts with the header, which says how long it is.
fn ask<T>(packet: &mut T) -> bool {
    // SAFETY: see above; each caller builds the header with the packet's own size.
    unsafe { DisplayConfigGetDeviceInfo(std::ptr::from_mut(packet).cast()) == 0 }
}
fn tell<T>(packet: &T) -> bool {
    // SAFETY: as above.
    unsafe { DisplayConfigSetDeviceInfo(std::ptr::from_ref(packet).cast()) == 0 }
}

/// The steps of Windows' own list, in percents.
const STEPS: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

/// The size of text, counted in steps from the one Windows recommends. Windows' settings page asks
/// it this way; it is not documented, so an answer that makes no sense means hands off.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Scales {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    least: i32,
    now: i32,
    most: i32,
}
#[repr(C)]
struct SetScale {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    to: i32,
}
const GET_SCALE: i32 = -3;
const SET_SCALE: i32 = -4;

/// The percents a screen can have and the one it has, from the three numbers above.
fn percents(least: i32, now: i32, most: i32) -> Option<(Vec<u32>, u32)> {
    let recommended = usize::try_from(least.checked_neg()?).ok()?;
    let last = usize::try_from(least.checked_neg()?.checked_add(most)?).ok()?;
    let at = usize::try_from(least.checked_neg()?.checked_add(now)?).ok()?;
    (recommended < STEPS.len() && last < STEPS.len() && at <= last).then(|| (STEPS[..=last].to_vec(), STEPS[at]))
}

fn scales(source: &DISPLAYCONFIG_PATH_SOURCE_INFO) -> Option<(Scales, Vec<u32>, u32)> {
    let mut s = Scales { header: header(GET_SCALE, size_of::<Scales>(), source.adapterId, source.id), ..Default::default() };
    if !ask(&mut s) {
        return None;
    }
    let (all, now) = percents(s.least, s.now, s.most)?;
    Some((s, all, now))
}

fn device(source: &DISPLAYCONFIG_PATH_SOURCE_INFO) -> String {
    let mut n = DISPLAYCONFIG_SOURCE_DEVICE_NAME { header: header(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME.0, size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(), source.adapterId, source.id), ..Default::default() };
    if ask(&mut n) { text(&n.viewGdiDeviceName) } else { String::new() }
}

impl Shape {
    fn mode(&self, path: usize) -> Option<usize> {
        // SAFETY: asked without virtual modes, so the plain number is the one in use.
        let at = unsafe { self.paths.get(path)?.sourceInfo.Anonymous.modeInfoIdx } as usize;
        (self.modes.get(at)?.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE).then_some(at)
    }
    fn rects(&self) -> Option<Vec<Rect>> {
        (0..self.paths.len())
            .map(|p| {
                // SAFETY: `mode` gives only those that hold a source.
                let m = unsafe { self.modes[self.mode(p)?].Anonymous.sourceMode };
                Some(Rect { x: m.position.x, y: m.position.y, w: m.width.cast_signed(), h: m.height.cast_signed() })
            })
            .collect()
    }
    fn with(mut self, rects: &[Rect]) -> Option<Self> {
        for (p, r) in rects.iter().enumerate() {
            let at = self.mode(p)?;
            // SAFETY: as above.
            let m = unsafe { &mut self.modes[at].Anonymous.sourceMode };
            (m.position, m.width, m.height) = (POINTL { x: r.x, y: r.y }, r.w.cast_unsigned(), r.h.cast_unsigned());
        }
        Some(self)
    }
    fn at(&self, name: &str) -> Option<usize> {
        self.paths.iter().position(|p| device(&p.sourceInfo) == name)
    }

    pub fn screens(&self) -> Vec<Screen> {
        let rects = self.rects().unwrap_or_default();
        self.paths
            .iter()
            .zip(rects)
            .map(|(p, at)| {
                let (target, source) = (&p.targetInfo, &p.sourceInfo);
                let mut n = DISPLAYCONFIG_TARGET_DEVICE_NAME { header: header(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME.0, size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(), target.adapterId, target.id), ..Default::default() };
                let name = if ask(&mut n) { text(&n.monitorFriendlyDeviceName) } else { String::new() };
                let mut c = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO { header: header(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO.0, size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(), target.adapterId, target.id), ..Default::default() };
                // Bit 0: it can; bit 1: it does; bit 3: something forbids it.
                // SAFETY: both members of the union are the same number.
                let hdr = ask(&mut c).then(|| unsafe { c.Anonymous.value }).filter(|v| v & 0b1001 == 1).map(|v| v & 2 != 0);
                let (scales, scale) = scales(source).map_or_else(|| (vec![], 0), |s| (s.1, s.2));
                Screen { device: device(source), name, at, turned: (target.rotation.0 - 1).clamp(0, 3) as u8, scales, scale, hdr }
            })
            .collect()
    }

    pub fn main(&self, name: &str) -> Option<Self> {
        let rects = main(self.rects()?, self.at(name)?);
        self.clone().with(&rects)
    }
    pub fn beside(&self, name: &str, side: Side) -> Option<Self> {
        let rects = beside(self.rects()?, self.at(name)?, side)?;
        self.clone().with(&rects)
    }
    pub fn turn(&self, name: &str, to: u8) -> Option<Self> {
        let (at, mut rects) = (self.at(name)?, self.rects()?);
        let was = (self.paths[at].targetInfo.rotation.0 - 1).clamp(0, 3) as u8;
        if was % 2 != to % 2 {
            let r = &mut rects[at];
            (r.w, r.h) = (r.h, r.w);
        }
        let mut s = self.clone().with(&rects)?;
        s.paths[at].targetInfo.rotation = DISPLAYCONFIG_ROTATION(i32::from(to.min(3)) + 1);
        Some(s)
    }

    /// Puts the screens this way. `keep`: also after a restart; without it Windows forgets.
    pub fn put(&self, keep: bool) -> bool {
        let how = SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES;
        self.set(if keep { how | SDC_SAVE_TO_DATABASE } else { how })
    }
    fn set(&self, how: SET_DISPLAY_CONFIG_FLAGS) -> bool {
        // SAFETY: the arrays Windows itself filled, with places, sizes and turns changed.
        !self.paths.is_empty() && unsafe { SetDisplayConfig(Some(&self.paths), Some(&self.modes), how) } == 0
    }
}

/// The chosen one's corner is where counting starts; that makes it the main one.
fn main(mut rects: Vec<Rect>, which: usize) -> Vec<Rect> {
    let Some(&Rect { x, y, .. }) = rects.get(which) else { return rects };
    for r in &mut rects {
        (r.x, r.y) = (r.x - x, r.y - y);
    }
    rects
}

/// Moves a screen next to the outermost of the others on that side. The main one stays main.
fn beside(mut rects: Vec<Rect>, which: usize, side: Side) -> Option<Vec<Rect>> {
    let first = rects.iter().position(|r| (r.x, r.y) == (0, 0));
    let me = *rects.get(which)?;
    let others = rects.iter().enumerate().filter(|(i, _)| *i != which).map(|(_, r)| *r);
    let to = match side {
        Side::Left => others.min_by_key(|r| r.x).map(|r| (r.x - me.w, r.y)),
        Side::Right => others.max_by_key(|r| r.x + r.w).map(|r| (r.x + r.w, r.y)),
        Side::Above => others.min_by_key(|r| r.y).map(|r| (r.x, r.y - me.h)),
        Side::Below => others.max_by_key(|r| r.y + r.h).map(|r| (r.x, r.y + r.h)),
    }?;
    (rects[which].x, rects[which].y) = to;
    Some(match first {
        Some(f) => main(rects, f),
        None => rects,
    })
}

/// Where a screen stands seen from the others; `None` when it is somewhere in between.
pub fn side(rects: &[Rect], which: usize) -> Option<Side> {
    let me = rects.get(which)?;
    let mut others = rects.iter().enumerate().filter(|(i, _)| *i != which).map(|(_, r)| r).peekable();
    others.peek()?;
    let others: Vec<&Rect> = others.collect();
    let is = |f: &dyn Fn(&Rect) -> bool| others.iter().all(|r| f(r));
    [
        (Side::Left, is(&|r| me.x + me.w <= r.x)),
        (Side::Right, is(&|r| me.x >= r.x + r.w)),
        (Side::Above, is(&|r| me.y + me.h <= r.y)),
        (Side::Below, is(&|r| me.y >= r.y + r.h)),
    ]
    .into_iter()
    .find(|s| s.1)
    .map(|s| s.0)
}

/// Takes the last arrangement Windows remembers for it.
pub fn use_screens(how: Use) -> bool {
    let which = match how {
        Use::Both => SDC_TOPOLOGY_EXTEND,
        Use::Same => SDC_TOPOLOGY_CLONE,
        Use::First => SDC_TOPOLOGY_INTERNAL,
        Use::Second => SDC_TOPOLOGY_EXTERNAL,
    };
    // SAFETY: no arrays go with these.
    unsafe { SetDisplayConfig(None, None, SDC_APPLY | which) == 0 }
}

/// How large text is, in percents; only one the screen itself offers.
pub fn set_scale(name: &str, percent: u32) -> bool {
    let Some(s) = shape() else { return false };
    let Some(source) = s.at(name).map(|i| s.paths[i].sourceInfo) else { return false };
    let Some((now, all, _)) = scales(&source) else { return false };
    let Some(at) = all.iter().position(|p| *p == percent) else { return false };
    tell(&SetScale { header: header(SET_SCALE, size_of::<SetScale>(), source.adapterId, source.id), to: at as i32 + now.least })
}

pub fn set_hdr(name: &str, on: bool) -> bool {
    let Some(s) = shape() else { return false };
    let Some(target) = s.at(name).map(|i| s.paths[i].targetInfo) else { return false };
    let mut to = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE { header: header(DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE.0, size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>(), target.adapterId, target.id), ..Default::default() };
    to.Anonymous.value = u32::from(on);
    tell(&to)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn another_main_screen_moves_none_of_them() {
        let was = vec![r(0, 0, 2560, 1440), r(2560, 200, 1920, 1080)];
        assert_eq!(main(was.clone(), 1), [r(-2560, -200, 2560, 1440), r(0, 0, 1920, 1080)]);
        assert_eq!(main(main(was.clone(), 1), 0), was);
    }

    #[test]
    fn a_screen_goes_to_the_side_it_is_sent_to() {
        let was = vec![r(0, 0, 2560, 1440), r(2560, 0, 1920, 1080), r(-1280, 0, 1280, 1024)];
        for s in [Side::Left, Side::Right, Side::Above, Side::Below] {
            for i in 0..3 {
                let now = beside(was.clone(), i, s).unwrap();
                assert_eq!(side(&now, i), Some(s), "{i} {s:?} {now:?}");
                // The main one is still the main one, and none lies over another.
                assert_eq!((now[0].x, now[0].y), (0, 0));
                for (a, b) in [(0, 1), (0, 2), (1, 2)] {
                    let (a, b) = (now[a], now[b]);
                    assert!(a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y);
                }
            }
        }
        assert_eq!(beside(vec![r(0, 0, 1, 1)], 0, Side::Left), None);
        assert_eq!(side(&[r(0, 0, 1, 1)], 0), None);
    }

    #[test]
    fn steps_are_counted_from_the_recommended_one() {
        assert_eq!(percents(-2, 0, 1), Some((vec![100, 125, 150, 175], 150)));
        assert_eq!(percents(0, 0, 3), Some((vec![100, 125, 150, 175], 100)));
        for bad in [(1, 0, 1), (-2, 2, 1), (-2, -3, 1), (-20, 0, 0), (-2, 0, 30), (i32::MIN, 0, 0)] {
            assert_eq!(percents(bad.0, bad.1, bad.2), None, "{bad:?}");
        }
    }

    /// Asks Windows whether it would take what it has now; nothing is applied.
    #[test]
    fn the_arrangement_of_now_would_be_taken() {
        let Some(s) = shape().filter(|s| !s.paths.is_empty()) else { return };
        let screens = s.screens();
        assert_eq!(screens.len(), s.paths.len());
        assert!(plugged() >= screens.len());
        for (d, m) in screens.iter().filter_map(|s| smooth_platform::util::monitors().into_iter().find(|m| m.name == s.device).map(|m| (s, m))) {
            assert_eq!((d.at.x, d.at.y, d.at.w, d.at.h), (m.x, m.y, m.w, m.h));
            assert!(d.scales.is_empty() || d.scales.contains(&d.scale), "{d:?}");
        }
        let would = SDC_VALIDATE | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES;
        assert!(s.set(would));
        // The same through the ways that change something, each with what is there already.
        for d in &screens {
            assert!(s.turn(&d.device, d.turned).unwrap().set(would));
            assert!(s.turn(&d.device, (d.turned + 1) % 4).is_some());
            assert!(s.main(&d.device).unwrap().set(would));
        }
    }
}
