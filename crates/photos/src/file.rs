//! Reading a picture: with Windows' own decoders (so whatever Windows can show, HEIC included,
//! opens here), except moving GIFs and WebPs, and SVG drawings.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{DevicePixels, RenderImage, SvgRenderer, SvgSize, size};
use image::{AnimationDecoder as _, Frame, RgbaImage};
use smooth_platform::{apps, image::Pixels};
use windows::Win32::Foundation::{E_FAIL, FILETIME, GENERIC_READ, SYSTEMTIME};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToFileTime, PropVariantToStringAlloc, PropVariantToUInt16};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::System::Variant::PSTF_LOCAL;
use windows::core::{HSTRING, Interface, Result};

pub const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jfif", "png", "gif", "webp", "bmp", "heic", "heif", "avif", "tif", "tiff", "svg", "ico", "jxl", "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2", "raf",
];

/// The largest side a texture of the graphics card may have.
const LARGEST: u32 = 16384;
/// A neighbour larger than this is not read ahead: 160 MB each would be too much for a guess.
const AHEAD: u64 = 40_000_000;
/// All the frames of a moving picture together.
const MOVING: usize = 700 << 20;

pub fn is_picture(path: &Path) -> bool {
    path.extension().is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

pub fn is_jpeg(path: &Path) -> bool {
    path.extension().is_some_and(|e| ["jpg", "jpeg", "jfif"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// What the information panel says besides the size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub bytes: u64,
    pub taken: Option<String>,
    pub changed: Option<String>,
    pub camera: Option<String>,
}

#[derive(Clone)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    /// As it is, then half as large each time: a large picture shown small stays smooth.
    pub levels: Vec<Arc<RenderImage>>,
    pub drawing: bool,
    /// How the file says to turn it (EXIF, 1 to 8); the levels are turned already.
    pub orientation: u16,
    /// Behind a see-through picture that would vanish on the window's own colour: its lightness
    /// (0 dark, 1 light).
    pub ink: Option<f32>,
    pub facts: Facts,
}

pub enum Read {
    Picture(Box<Picture>),
    /// Not read ahead; it is read when its turn comes.
    TooLarge,
    Failed,
}

/// Straight BGRA.
struct Raster {
    w: u32,
    h: u32,
    bgra: Vec<u8>,
}

/// Where the pixel shown at (x, y) comes from in a `w`×`h` picture with this EXIF orientation.
fn source(o: u16, w: u32, h: u32, x: u32, y: u32) -> (u32, u32) {
    match o {
        2 => (w - 1 - x, y),
        3 => (w - 1 - x, h - 1 - y),
        4 => (x, h - 1 - y),
        5 => (y, x),
        6 => (y, h - 1 - x),
        7 => (w - 1 - y, h - 1 - x),
        8 => (w - 1 - y, x),
        _ => (x, y),
    }
}

/// The orientation after one more quarter turn to the right.
pub fn turned_right(o: u16) -> u16 {
    match o {
        6 => 3,
        3 => 8,
        8 => 1,
        2 => 7,
        7 => 4,
        4 => 5,
        5 => 2,
        _ => 6,
    }
}

fn turn(r: &[u8], w: u32, h: u32, o: u16) -> (u32, u32, Vec<u8>) {
    let (dw, dh) = if o >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; r.len()];
    let (px, _) = r.as_chunks::<4>();
    let line = dw as usize * 4;
    let threads = 8.min(dh as usize).max(1);
    let rows = (dh as usize).div_ceil(threads);
    std::thread::scope(|s| {
        for (part, chunk) in out.chunks_mut(rows * line).enumerate() {
            s.spawn(move || {
                for (i, row) in chunk.chunks_mut(line).enumerate() {
                    let y = (part * rows + i) as u32;
                    for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let (sx, sy) = source(o, w, h, x as u32, y);
                        *p = px[sy as usize * w as usize + sx as usize];
                    }
                }
            });
        }
    });
    (dw, dh, out)
}

/// Half the size, each pixel the average of four; see-through pixels count for what they cover.
fn half(r: &Raster) -> Raster {
    let (w, h) = ((r.w / 2).max(1), (r.h / 2).max(1));
    let (px, _) = r.bgra.as_chunks::<4>();
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let (y0, y1) = ((y * 2) as usize, ((y * 2 + 1).min(r.h - 1)) as usize);
        for x in 0..w {
            let (x0, x1) = ((x * 2) as usize, ((x * 2 + 1).min(r.w - 1)) as usize);
            let line = r.w as usize;
            let four = [px[y0 * line + x0], px[y0 * line + x1], px[y1 * line + x0], px[y1 * line + x1]];
            let alpha: u32 = four.iter().map(|p| u32::from(p[3])).sum();
            if alpha == 0 {
                bgra.extend([0; 4]);
                continue;
            }
            let mix = |c: usize| ((four.iter().map(|p| u32::from(p[c]) * u32::from(p[3])).sum::<u32>() + alpha / 2) / alpha) as u8;
            bgra.extend([mix(0), mix(1), mix(2), ((alpha + 2) / 4) as u8]);
        }
    }
    Raster { w, h, bgra }
}

/// How light what can be seen of a see-through picture is; `None` when it has no holes.
fn ink(r: &Raster) -> Option<f32> {
    let (mut holes, mut seen, mut light) = (0u32, 0f64, 0f64);
    for p in r.bgra.as_chunks::<4>().0 {
        holes += u32::from(p[3] < 128);
        let a = f64::from(p[3]) / 255.;
        seen += a;
        light += a * (0.114 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.299 * f64::from(p[2])) / 255.;
    }
    (holes * 50 > r.w * r.h && seen > 0.).then(|| (light / seen) as f32)
}

fn render(r: Raster) -> Option<Arc<RenderImage>> {
    Some(Arc::new(RenderImage::new(vec![Frame::new(RgbaImage::from_raw(r.w, r.h, r.bgra)?)])))
}

fn pyramid(r: Raster) -> Option<(Vec<Arc<RenderImage>>, Option<f32>)> {
    let mut all = vec![r];
    while let Some(last) = all.last()
        && last.w.max(last.h) > 700
    {
        let next = half(last);
        all.push(next);
    }
    let ink = all.last().and_then(ink);
    Some((all.into_iter().map(render).collect::<Option<_>>()?, ink))
}

/// The picture turned a quarter to the right.
pub fn turned(p: &Picture, right: bool) -> Option<Picture> {
    let o = if right { 6 } else { 8 };
    let levels = p
        .levels
        .iter()
        .map(|l| {
            let frames = (0..l.frame_count())
                .map(|i| {
                    let s = l.size(i);
                    let (w, h, bgra) = turn(l.as_bytes(i)?, s.width.0 as u32, s.height.0 as u32, o);
                    Some(Frame::from_parts(RgbaImage::from_raw(w, h, bgra)?, 0, 0, l.delay(i)))
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Arc::new(RenderImage::new(frames)))
        })
        .collect::<Option<Vec<_>>>()?;
    let orientation = if right { turned_right(p.orientation) } else { turned_right(turned_right(turned_right(p.orientation))) };
    Some(Picture { w: p.h, h: p.w, levels, orientation, ..p.clone() })
}

fn shown_time(t: FILETIME, local: bool) -> Option<String> {
    let (mut utc, mut s) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: plain structures in and out.
    unsafe {
        FileTimeToSystemTime(&t, &mut utc).ok()?;
        if local {
            s = utc;
        } else {
            SystemTimeToTzSpecificLocalTime(None, &utc, &mut s).ok()?;
        }
    }
    const MONTHS: [&str; 12] = ["ianuarie", "februarie", "martie", "aprilie", "mai", "iunie", "iulie", "august", "septembrie", "octombrie", "noiembrie", "decembrie"];
    let month = MONTHS.get(usize::from(s.wMonth).checked_sub(1)?)?;
    Some(format!("{} {} {}, {:02}:{:02}", s.wDay, comun::t(month), s.wYear, s.wHour, s.wMinute))
}

fn file_time(t: SystemTime) -> Option<FILETIME> {
    let d = t.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let ticks = d.as_secs().checked_add(11_644_473_600)?.checked_mul(10_000_000)?;
    Some(FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 })
}

fn asked(q: &IWICMetadataQueryReader, name: &str) -> Option<PROPVARIANT> {
    let mut v = PROPVARIANT::default();
    // SAFETY: the value is Windows' to fill and frees itself.
    unsafe { q.GetMetadataByName(&HSTRING::from(name), &mut v).ok()? };
    Some(v)
}

fn words(v: &PROPVARIANT) -> Option<String> {
    // SAFETY: the text is copied, then freed as documented.
    unsafe {
        let p = PropVariantToStringAlloc(v).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0.cast()));
        s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
    }
}

enum Decoded {
    Raster(Raster, u16),
    TooLarge,
}

fn windows_decode(path: &Path, ahead: bool, facts: &mut Facts) -> Result<Decoded> {
    // SAFETY: COM is up on this thread; the buffer is as large as its line and height say.
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let d = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        // An icon holds several sizes: the largest is the picture. The pages of a TIFF start at the first.
        let icon = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ico"));
        let mut frame = d.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        for i in 1..if icon { d.GetFrameCount()?.min(24) } else { 1 } {
            let other = d.GetFrame(i)?;
            let (mut ow, mut oh) = (0, 0);
            other.GetSize(&mut ow, &mut oh)?;
            if ow > w {
                (frame, w, h) = (other, ow, oh);
            }
        }
        if w == 0 || h == 0 {
            return Err(E_FAIL.into());
        }
        if ahead && u64::from(w) * u64::from(h) > AHEAD {
            return Ok(Decoded::TooLarge);
        }
        let mut orientation = 1;
        if let Ok(q) = frame.GetMetadataQueryReader() {
            orientation = asked(&q, "System.Photo.Orientation").and_then(|v| PropVariantToUInt16(&v).ok()).filter(|o| (1..=8).contains(o)).unwrap_or(1);
            facts.taken = asked(&q, "System.Photo.DateTaken").and_then(|v| PropVariantToFileTime(&v, PSTF_LOCAL).ok()).and_then(|t| shown_time(t, true));
            facts.camera = asked(&q, "System.Photo.CameraModel").and_then(|v| words(&v));
        }
        let mut src: IWICBitmapSource = frame.cast()?;
        if w.max(h) > LARGEST {
            let k = f64::from(LARGEST) / f64::from(w.max(h));
            (w, h) = (((f64::from(w) * k) as u32).max(1), ((f64::from(h) * k) as u32).max(1));
            let s = f.CreateBitmapScaler()?;
            s.Initialize(&src, w, h, WICBitmapInterpolationModeFant)?;
            src = s.cast()?;
        }
        let c = f.CreateFormatConverter()?;
        c.Initialize(&src, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0., WICBitmapPaletteTypeCustom)?;
        let mut bgra = vec![0u8; w as usize * h as usize * 4];
        c.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
        Ok(Decoded::Raster(Raster { w, h, bgra }, orientation))
    }
}

/// The frames of a moving GIF or WebP; `None` when it stands still, or is too long to hold.
fn moving(path: &Path) -> Option<Vec<Frame>> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    if ext != "gif" && ext != "webp" {
        return None;
    }
    let bytes = Cursor::new(std::fs::read(path).ok()?);
    let frames = if ext == "gif" {
        image::codecs::gif::GifDecoder::new(bytes).ok()?.into_frames()
    } else {
        let d = image::codecs::webp::WebPDecoder::new(bytes).ok()?;
        if !d.has_animation() {
            return None;
        }
        d.into_frames()
    };
    let (mut out, mut held) = (vec![], 0);
    for f in frames {
        // A file cut short still plays what it has.
        let Ok(mut f) = f else { break };
        for p in f.buffer_mut().as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
        held += f.buffer().len();
        if held > MOVING {
            return None;
        }
        out.push(f);
    }
    (out.len() > 1).then_some(out)
}

/// An SVG with its longer side of `side` pixels.
fn drawing(path: &Path, svg: &SvgRenderer, side: i32) -> Option<Raster> {
    let tree = svg.parse_svg(&std::fs::read(path).ok()?).ok()?;
    let mut image = svg.render_parsed(&tree, SvgSize::Size(size(DevicePixels(side), DevicePixels(side)))).ok()?;
    let s = image.size(0);
    if s.height.0 > side {
        let w = i32::try_from(i64::from(s.width.0) * i64::from(side) / i64::from(s.height.0)).ok()?.max(1);
        image = svg.render_parsed(&tree, SvgSize::ExactSize(size(DevicePixels(w), DevicePixels(side)))).ok()?;
    }
    let s = image.size(0);
    Some(Raster { w: s.width.0 as u32, h: s.height.0 as u32, bgra: image.as_bytes(0)?.to_vec() })
}

fn is_drawing(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

/// A small one for the strip. Windows has none for drawings, only the icon of what opens them.
pub fn small(path: &Path, svg: &SvgRenderer) -> Option<Pixels> {
    if is_drawing(path) {
        return drawing(path, svg, 112).map(|r| Pixels { w: r.w, h: r.h, bgra: r.bgra });
    }
    apps::preview(&path.to_string_lossy(), 112)
}

/// Reads a picture. `ahead`: it is only a neighbour of the one shown.
pub fn read(path: &Path, svg: &SvgRenderer, ahead: bool) -> Read {
    let mut facts = Facts::default();
    if let Ok(m) = std::fs::metadata(path) {
        facts.bytes = m.len();
        facts.changed = m.modified().ok().and_then(file_time).and_then(|t| shown_time(t, false));
    }
    let is_svg = is_drawing(path);
    if let Some(frames) = moving(path) {
        let (w, h) = frames[0].buffer().dimensions();
        let levels = vec![Arc::new(RenderImage::new(frames))];
        return Read::Picture(Box::new(Picture { w, h, levels, drawing: false, orientation: 1, ink: None, facts }));
    }
    let (raster, orientation) = if is_svg {
        match drawing(path, svg, 2400) {
            Some(r) => (r, 1),
            None => return Read::Failed,
        }
    } else {
        match windows_decode(path, ahead, &mut facts) {
            Ok(Decoded::Raster(r, o)) => (r, o),
            Ok(Decoded::TooLarge) => return Read::TooLarge,
            Err(_) => return Read::Failed,
        }
    };
    let raster = if orientation == 1 {
        raster
    } else {
        let (w, h, bgra) = turn(&raster.bgra, raster.w, raster.h, orientation);
        Raster { w, h, bgra }
    };
    let (w, h) = (raster.w, raster.h);
    match pyramid(raster) {
        Some((levels, ink)) => Read::Picture(Box::new(Picture { w, h, levels, drawing: is_svg, orientation, ink, facts })),
        None => Read::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3×2, each pixel its own number.
    fn numbered() -> Vec<u8> {
        (0..6u8).flat_map(|i| [i, i, i, 255]).collect()
    }
    fn numbers(v: &[u8]) -> Vec<u8> {
        v.as_chunks::<4>().0.iter().map(|p| p[0]).collect()
    }

    #[test]
    fn a_right_turn_turns_right() {
        // 0 1 2        3 0
        // 3 4 5   →    4 1
        //              5 2
        let (w, h, out) = turn(&numbered(), 3, 2, 6);
        assert_eq!((w, h, numbers(&out)), (2, 3, vec![3, 0, 4, 1, 5, 2]));
        let (w, h, out) = turn(&out, w, h, 8);
        assert_eq!((w, h, numbers(&out)), (3, 2, vec![0, 1, 2, 3, 4, 5]));
    }

    #[test]
    fn every_orientation_plus_a_turn_is_the_next_one() {
        for o in 1..=8 {
            let (w, h, out) = turn(&numbered(), 3, 2, o);
            let (_, _, then) = turn(&out, w, h, 6);
            let (_, _, at_once) = turn(&numbered(), 3, 2, turned_right(o));
            assert_eq!(numbers(&then), numbers(&at_once), "{o}");
        }
    }

    #[test]
    fn half_keeps_colour_at_the_edge_of_a_hole() {
        let r = Raster { w: 2, h: 2, bgra: vec![200, 100, 50, 255, 0, 0, 0, 0, 0, 0, 0, 0, 200, 100, 50, 255] };
        assert_eq!(half(&r).bgra, [200, 100, 50, 128]);
    }
}
