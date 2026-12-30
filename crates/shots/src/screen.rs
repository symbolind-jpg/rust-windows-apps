//! The screens as they are now, and the windows on them.

use smooth_platform::image::{self, Pixels};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsIconic, IsWindowVisible};
use windows::core::BOOL;

/// Left, top, right and bottom, in the screen's own pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl Area {
    pub fn of(a: (i32, i32), b: (i32, i32)) -> Self {
        Self { l: a.0.min(b.0), t: a.1.min(b.1), r: a.0.max(b.0), b: a.1.max(b.1) }
    }
    pub const fn w(self) -> i32 {
        self.r - self.l
    }
    pub const fn h(self) -> i32 {
        self.b - self.t
    }
    pub const fn has(self, x: i32, y: i32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
    /// The part inside `o`; `None` when nothing is.
    pub fn inside(self, o: Self) -> Option<Self> {
        let a = Self { l: self.l.max(o.l), t: self.t.max(o.t), r: self.r.min(o.r), b: self.b.min(o.b) };
        (a.w() > 0 && a.h() > 0).then_some(a)
    }
    const fn moved(self, x: i32, y: i32) -> Self {
        Self { l: self.l + x, t: self.t + y, r: self.r + x, b: self.b + y }
    }
}

impl From<RECT> for Area {
    fn from(r: RECT) -> Self {
        Self { l: r.left, t: r.top, r: r.right, b: r.bottom }
    }
}

/// One screen: its picture, and the windows on it from the front one back.
pub struct Screen {
    /// The number Windows knows the monitor by.
    pub id: u64,
    pub at: Area,
    pub picture: Pixels,
    pub windows: Vec<Area>,
}

unsafe extern "system" fn add_monitor(m: HMONITOR, _: HDC, _: *mut RECT, to: LPARAM) -> BOOL {
    // SAFETY: `to` is the list handed to `EnumDisplayMonitors` below, alive during the call.
    unsafe { (*(to.0 as *mut Vec<HMONITOR>)).push(m) };
    true.into()
}

unsafe extern "system" fn add_window(h: HWND, to: LPARAM) -> BOOL {
    // SAFETY: `to` is the list handed to `EnumWindows` below; every buffer has the size given.
    unsafe {
        let mut owner = 0;
        GetWindowThreadProcessId(h, Some(&raw mut owner));
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || owner == std::process::id() {
            return true.into();
        }
        let mut hidden = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut hidden).cast(), 4);
        let mut class = [0u16; 64];
        let n = usize::try_from(GetClassNameW(h, &mut class)).unwrap_or(0);
        let class = String::from_utf16_lossy(&class[..n]);
        let mut r = RECT::default();
        let known = DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size_of::<RECT>() as u32).is_ok();
        if hidden == 0 && known && !matches!(class.as_str(), "Progman" | "WorkerW") {
            let a = Area::from(r);
            // Slivers are helpers of other programs, not windows people see.
            if a.w() > 60 && a.h() > 40 {
                (*(to.0 as *mut Vec<Area>)).push(a);
            }
        }
    }
    true.into()
}

/// A picture of one part of the desktop.
fn picture(a: Area) -> Option<Pixels> {
    // SAFETY: what is made here is freed here, after the bitmap is no longer selected.
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, a.w(), a.h());
        let before = SelectObject(dc, bitmap.into());
        let done = BitBlt(dc, 0, 0, a.w(), a.h(), Some(screen), a.l, a.t, SRCCOPY | CAPTUREBLT);
        SelectObject(dc, before);
        let mut p = image::from_hbitmap(bitmap);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        done.ok()?;
        for px in p.as_mut()?.bgra.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        p
    }
}

pub fn all() -> Vec<Screen> {
    let (mut monitors, mut windows) = (Vec::<HMONITOR>::new(), Vec::<Area>::new());
    // SAFETY: both lists outlive the calls that fill them.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add_monitor), LPARAM((&raw mut monitors) as isize));
        let _ = EnumWindows(Some(add_window), LPARAM((&raw mut windows) as isize));
    }
    monitors
        .into_iter()
        .filter_map(|m| {
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            // SAFETY: the structure says its own size.
            unsafe { GetMonitorInfoW(m, &raw mut info) }.ok().ok()?;
            let at = Area::from(info.rcMonitor);
            let on = windows.iter().filter_map(|w| w.inside(at)).map(|w| w.moved(-at.l, -at.t)).collect();
            Some(Screen { id: m.0 as u64, at, picture: picture(at)?, windows: on })
        })
        .collect()
}

/// The part of a picture inside `a`.
pub fn cut(p: &Pixels, a: Area) -> Option<Pixels> {
    let a = a.inside(Area { l: 0, t: 0, r: i32::try_from(p.w).ok()?, b: i32::try_from(p.h).ok()? })?;
    let (line, w) = (p.w as usize * 4, a.w() as usize * 4);
    let mut bgra = Vec::with_capacity(w * a.h() as usize);
    for y in a.t..a.b {
        let from = y as usize * line + a.l as usize * 4;
        bgra.extend_from_slice(&p.bgra[from..from + w]);
    }
    Some(Pixels { w: a.w() as u32, h: a.h() as u32, bgra })
}

/// The picture with the part inside `a` in large squares, so nobody reads what was there.
pub fn covered(p: &Pixels, a: Area) -> Pixels {
    let mut out = p.clone();
    let Some(a) = a.inside(Area { l: 0, t: 0, r: p.w as i32, b: p.h as i32 }) else { return out };
    // Few squares, large ones: small ones can be read back.
    let side = (a.w().min(a.h()) / 4).clamp(12, 40);
    let line = p.w as usize * 4;
    let mut y = a.t;
    while y < a.b {
        let mut x = a.l;
        while x < a.r {
            let (x1, y1) = ((x + side).min(a.r), (y + side).min(a.b));
            let (mut sum, mut n) = ([0u32; 3], 0);
            for yy in y..y1 {
                for xx in x..x1 {
                    let i = yy as usize * line + xx as usize * 4;
                    for c in 0..3 {
                        sum[c] += u32::from(p.bgra[i + c]);
                    }
                    n += 1;
                }
            }
            for yy in y..y1 {
                for xx in x..x1 {
                    let i = yy as usize * line + xx as usize * 4;
                    for c in 0..3 {
                        out.bgra[i + c] = (sum[c] / n) as u8;
                    }
                }
            }
            x = x1;
        }
        y += side;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(w: u32, h: u32) -> Pixels {
        Pixels { w, h, bgra: (0..w * h).flat_map(|i| [i as u8, 0, 0, 255]).collect() }
    }

    #[test]
    fn a_cut_keeps_the_right_pixels() {
        let p = cut(&numbered(4, 4), Area { l: 1, t: 2, r: 3, b: 9 }).unwrap();
        assert_eq!((p.w, p.h), (2, 2));
        assert_eq!(p.bgra.iter().step_by(4).copied().collect::<Vec<_>>(), [9, 10, 13, 14]);
        assert!(cut(&p, Area { l: 5, t: 5, r: 8, b: 8 }).is_none());
    }

    #[test]
    fn what_is_covered_cannot_be_read_and_the_rest_stays() {
        let p = numbered(16, 16);
        let q = covered(&p, Area { l: 0, t: 0, r: 8, b: 8 });
        assert!(q.bgra[..32].chunks(4).all(|c| c == &q.bgra[..4]));
        assert_eq!(p.bgra[32..64], q.bgra[32..64]);
    }

    #[test]
    fn an_area_drawn_backwards_is_the_same() {
        assert_eq!(Area::of((9, 8), (1, 2)), Area { l: 1, t: 2, r: 9, b: 8 });
    }
}
