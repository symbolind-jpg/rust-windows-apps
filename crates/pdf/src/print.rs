//! Prints. The pages are drawn as pictures at the printer's own fineness and handed to it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use smooth_platform::image::Pixels;
use smooth_platform::util;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDCW, DEVMODEW, DIB_RGB_COLORS, DM_COLOR, DM_COPIES, DM_DUPLEX, DM_IN_BUFFER, DM_ORIENTATION, DM_OUT_BUFFER, DMCOLLATE_TRUE, DM_COLLATE, DMCOLOR_COLOR, DMCOLOR_MONOCHROME, DMDUP_HORIZONTAL, DMDUP_SIMPLEX, DMDUP_VERTICAL, DeleteDC, GetDeviceCaps, HALFTONE, HDC, HORZRES, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, ResetDCW, SRCCOPY, SetStretchBltMode, StretchDIBits, VERTRES};
use windows::Win32::Graphics::Printing::{ClosePrinter, DocumentPropertiesW, EnumPrintersW, GetDefaultPrinterW, OpenPrinterW, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_HANDLE, PRINTER_INFO_4W};
use windows::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::pages::{self, Bytes};

/// The printers, the usual one first.
pub fn printers() -> Vec<String> {
    let (mut need, mut count) = (0, 0);
    // SAFETY: asked first for the size, then with a buffer of it, aligned for the records; the
    // names in it are read before it goes.
    unsafe {
        let which = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let _ = EnumPrintersW(which, None, 4, None, &raw mut need, &raw mut count);
        let mut buf = vec![0u64; (need as usize).div_ceil(8)];
        let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8);
        if need == 0 || EnumPrintersW(which, None, 4, Some(bytes), &raw mut need, &raw mut count).is_err() {
            return vec![];
        }
        let mut main = [0u16; 512];
        let mut n = main.len() as u32;
        let main = if GetDefaultPrinterW(Some(PWSTR(main.as_mut_ptr())), &raw mut n).as_bool() { util::text(&main) } else { String::new() };
        let list = std::slice::from_raw_parts(buf.as_ptr().cast::<PRINTER_INFO_4W>(), count as usize);
        let mut all: Vec<String> = list.iter().filter_map(|p| p.pPrinterName.to_string().ok()).collect();
        all.sort_by_key(|p| (*p != main, p.to_lowercase()));
        all
    }
}

#[derive(Clone)]
pub struct Order {
    pub printer: String,
    pub name: String,
    /// Which pages, from 0.
    pub pages: Vec<usize>,
    pub copies: u16,
    pub both_sides: bool,
    pub color: bool,
    /// Where a printer that makes files puts it, when it should not ask.
    pub to: Option<PathBuf>,
}

/// The settings of the printer, changed to what is wanted: its own record, longer than Windows'.
struct Settings(Vec<u64>);

impl Settings {
    fn of(printer: &str, o: &Order) -> Option<Self> {
        let name = HSTRING::from(printer);
        let mut h = PRINTER_HANDLE::default();
        // SAFETY: the buffer has the size the printer asks for; the handle is closed.
        unsafe {
            OpenPrinterW(&name, &raw mut h, None).ok()?;
            let need = DocumentPropertiesW(None::<HWND>, h, &name, None, None, 0);
            let mut s = Self(vec![0; (usize::try_from(need).unwrap_or(0)).max(size_of::<DEVMODEW>()).div_ceil(8)]);
            let got = need > 0 && DocumentPropertiesW(None, h, &name, Some(s.0.as_mut_ptr().cast()), None, DM_OUT_BUFFER.0) >= 0;
            if got {
                let d = s.mode();
                d.dmFields |= DM_COPIES | DM_COLLATE | DM_DUPLEX | DM_COLOR | DM_ORIENTATION;
                d.Anonymous1.Anonymous1.dmCopies = o.copies.cast_signed();
                d.dmCollate = DMCOLLATE_TRUE;
                d.dmDuplex = if o.both_sides { DMDUP_VERTICAL } else { DMDUP_SIMPLEX };
                d.dmColor = if o.color { DMCOLOR_COLOR } else { DMCOLOR_MONOCHROME };
                let p: *mut DEVMODEW = s.0.as_mut_ptr().cast();
                let _ = DocumentPropertiesW(None, h, &name, Some(p), Some(p), (DM_IN_BUFFER | DM_OUT_BUFFER).0);
            }
            let _ = ClosePrinter(h);
            got.then_some(s)
        }
    }
    fn mode(&mut self) -> &mut DEVMODEW {
        // SAFETY: at least as large as the record, and aligned.
        unsafe { &mut *self.0.as_mut_ptr().cast::<DEVMODEW>() }
    }
    fn lies(&mut self, down: bool, both: bool) {
        let d = self.mode();
        d.Anonymous1.Anonymous1.dmOrientation = if down { 2 } else { 1 };
        if both {
            d.dmDuplex = if down { DMDUP_HORIZONTAL } else { DMDUP_VERTICAL };
        }
    }
}

fn cap(dc: HDC, what: windows::Win32::Graphics::Gdi::GET_DEVICE_CAPS_INDEX) -> f32 {
    // SAFETY: a plain question.
    unsafe { GetDeviceCaps(Some(dc), what) as f32 }
}

/// Where a page lies on the paper, in the printer's points: as large as it is, made smaller only
/// when it would not fit in what the printer can reach.
fn placed(page: (f32, f32), fine: (f32, f32), paper: (f32, f32), room: (f32, f32), edge: (f32, f32)) -> (i32, i32, i32, i32) {
    let (w, h) = (page.0 / 96. * fine.0, page.1 / 96. * fine.1);
    let whole = w <= paper.0 * 1.01 && h <= paper.1 * 1.01;
    // A page the size of the paper keeps its size: its own margins are there for the edges.
    let (k, x, y) = if whole {
        (1., (paper.0 - w) / 2. - edge.0, (paper.1 - h) / 2. - edge.1)
    } else {
        let k = (room.0 / w).min(room.1 / h);
        (k, (room.0 - w * k) / 2., (room.1 - h * k) / 2.)
    };
    (x.round() as i32, y.round() as i32, (w * k).round() as i32, (h * k).round() as i32)
}

fn put(dc: HDC, p: &Pixels, (x, y, w, h): (i32, i32, i32, i32)) -> bool {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: p.w as i32, biHeight: -(p.h as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
        ..Default::default()
    };
    // SAFETY: the picture is as large as the record says.
    unsafe {
        SetStretchBltMode(dc, HALFTONE);
        StretchDIBits(dc, x, y, w, h, 0, 0, p.w as i32, p.h as i32, Some(p.bgra.as_ptr().cast()), &raw const info, DIB_RGB_COLORS, SRCCOPY) != 0
    }
}

/// Prints, on the calling thread. `tell` hears how many pages are done; `stop` ends it.
pub fn print(bytes: &Bytes, password: Option<&str>, o: &Order, stop: &Arc<AtomicBool>, tell: &dyn Fn(usize)) -> Result<(), String> {
    pages::com();
    let doc = pages::open_with(bytes, password).map_err(|_| "file")?;
    let mut settings = Settings::of(&o.printer, o).ok_or("printer")?;
    let (printer, name) = (HSTRING::from(&o.printer), HSTRING::from(&o.name));
    let to = o.to.as_ref().map(|p| HSTRING::from(p.as_os_str()));
    // SAFETY: the strings and the settings outlive the calls; whatever was begun is ended.
    unsafe {
        let dc = CreateDCW(w!("WINSPOOL"), &printer, None, Some(settings.mode()));
        if dc.is_invalid() {
            return Err("printer".into());
        }
        let info = DOCINFOW { cbSize: size_of::<DOCINFOW>() as i32, lpszDocName: PCWSTR(name.as_ptr()), lpszOutput: to.as_ref().map_or(PCWSTR::null(), |t| PCWSTR(t.as_ptr())), ..Default::default() };
        let mut go = || -> Result<(), String> {
            if StartDocW(dc, &raw const info) <= 0 {
                // The person changed their mind where the file should go, or the printer is off.
                return Err("stopped".into());
            }
            for (n, page) in o.pages.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    return Err("stopped".into());
                }
                let size = doc.GetPage(*page as u32).and_then(|p| p.Size()).map_err(|e| e.message())?;
                settings.lies(size.Width > size.Height, o.both_sides);
                ResetDCW(dc, settings.mode());
                if StartPage(dc) <= 0 {
                    return Err("printer".into());
                }
                let fine = (cap(dc, LOGPIXELSX), cap(dc, LOGPIXELSY));
                let at = placed((size.Width, size.Height), fine, (cap(dc, PHYSICALWIDTH), cap(dc, PHYSICALHEIGHT)), (cap(dc, HORZRES), cap(dc, VERTRES)), (cap(dc, PHYSICALOFFSETX), cap(dc, PHYSICALOFFSETY)));
                // Letters are sharp at 300 to an inch; more only makes the printer wait.
                let wide = (at.2 as f32 * (300. / fine.0).min(1.)) as u32;
                let mut p = pages::pixels(&doc, *page, wide.max(1)).ok_or("page")?;
                if !o.color {
                    p.bgra.chunks_exact_mut(4).for_each(|c| {
                        let g = ((u32::from(c[0]) * 29 + u32::from(c[1]) * 150 + u32::from(c[2]) * 77) >> 8) as u8;
                        (c[0], c[1], c[2]) = (g, g, g);
                    });
                }
                if !put(dc, &p, at) || EndPage(dc) <= 0 {
                    return Err("printer".into());
                }
                tell(n + 1);
            }
            Ok(())
        };
        let mut done = go();
        if done.is_ok() {
            if EndDoc(dc) <= 0 {
                done = Err("printer".into());
            }
        } else {
            AbortDoc(dc);
        }
        let _ = DeleteDC(dc);
        done
    }
}

/// `1-3, 7` as pages from 0; nothing when it is not that.
pub fn chosen(text: &str, all: usize) -> Option<Vec<usize>> {
    let mut out = vec![];
    for part in text.split([',', ';', ' ']).filter(|p| !p.is_empty()) {
        let (a, b) = part.split_once(['-', '–']).unwrap_or((part, part));
        let a: usize = if a.is_empty() { 1 } else { a.parse().ok()? };
        let b: usize = if b.is_empty() { all } else { b.parse().ok()? };
        if a == 0 || b < a || b > all {
            return None;
        }
        out.extend(a - 1..b);
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_chosen_as_written() {
        assert_eq!(chosen("1-3, 7", 9), Some(vec![0, 1, 2, 6]));
        assert_eq!(chosen("8-", 9), Some(vec![7, 8]));
        assert!(["", "0", "3-1", "2-10", "ab"].iter().all(|t| chosen(t, 9).is_none()));
    }

    #[test]
    fn a_page_keeps_its_size_unless_it_does_not_fit() {
        let (fine, paper, room, edge) = ((96., 96.), (800., 1100.), (780., 1080.), (10., 10.));
        assert_eq!(placed((800., 1100.), fine, paper, room, edge), (-10, -10, 800, 1100));
        assert_eq!(placed((400., 100.), fine, paper, room, edge), (190, 490, 400, 100));
        assert_eq!(placed((1560., 1080.), fine, paper, room, edge), (0, 270, 780, 540));
    }

    /// Prints into a file with the printer Windows has for that.
    #[test]
    #[ignore = "needs the files"]
    fn into_a_file() {
        let dir = PathBuf::from(std::env::var("PROBA_PDF").unwrap());
        let to = dir.join("out-printed.pdf");
        let _ = std::fs::remove_file(&to);
        println!("{} printers", printers().len());
        let o = Order { printer: "Microsoft Print to PDF".into(), name: "proba".into(), pages: vec![0, 2], copies: 1, both_sides: false, color: true, to: Some(to.clone()) };
        let b = Arc::new(std::fs::read(dir.join("text90.pdf")).unwrap());
        print(&b, None, &o, &Arc::default(), &|_| {}).unwrap();
        for _ in 0..50 {
            if std::fs::metadata(&to).is_ok_and(|m| m.len() > 1000) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        panic!("nothing was printed");
    }
}
