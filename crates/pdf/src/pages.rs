//! The work behind the window, each on a thread of its own: drawing the pages with the reader
//! built into Windows (`Windows.Data.Pdf`), reading the letters on them, and putting changes on.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use gpui::RenderImage;
use hayro_interpret::hayro_syntax::Pdf;
use hayro_interpret::hayro_syntax::page::Rotation;
use smooth_platform::image::Pixels;
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{GUID, HSTRING, Result};

use crate::edit::State;
use crate::geom::{self, Affine};
use crate::read::{self, Info};
use crate::text::Text;
use crate::write::{self, Added, Base};

/// The widest or tallest a page is drawn.
const LARGEST: f32 = 8000.;
/// Quicker to write and read back than a PNG.
const BMP: GUID = GUID::from_u128(0x69be8bb4_d66d_47c8_865a_ed1589433782);
const WRONG_PASSWORD: i32 = 0x8007_052B_u32.cast_signed();

pub type Bytes = Arc<Vec<u8>>;

/// What is wanted drawn: the place of a page among those shown, and how wide, in pixels.
pub type Want = (usize, u32);
/// A page of a file: which file, which page.
pub type Spot = (usize, usize);

pub enum Said {
    /// Each page's size, in the units the PDF is measured in (96 to an inch), and what opened it.
    Open(Vec<(f32, f32)>, Bytes, Option<String>),
    /// The file is locked; `true`: the password tried was wrong.
    Locked(bool),
    Failed,
    /// The pages are now those of this version.
    Fresh(u32),
    Page(Want, u32, Option<Arc<RenderImage>>),
    Text(Spot, Arc<Text>),
    /// What the file holds; nothing when it cannot be changed, only read.
    Info(Option<Arc<Info>>),
    Built(u32, std::result::Result<Bytes, String>),
    Saved(Saved),
    Added(Vec<Arc<Added>>, Vec<String>),
}

pub enum Saved {
    /// The file itself, with the changes up to this one.
    Done(PathBuf, u32),
    Copy(PathBuf),
    /// It could not be made smaller.
    Same,
    Failed(String),
}

struct Asked<T> {
    now: T,
    closed: bool,
}

/// Holds what is asked of a thread now; asking again replaces what was not begun, so pages that
/// were scrolled past are never drawn.
pub struct Desk<T> {
    asked: Mutex<Asked<T>>,
    bell: Condvar,
}

impl<T: Default> Default for Desk<T> {
    fn default() -> Self {
        Self { asked: Mutex::new(Asked { now: T::default(), closed: false }), bell: Condvar::new() }
    }
}

impl<T> Desk<T> {
    pub fn ask(&self, change: impl FnOnce(&mut T)) {
        if let Ok(mut a) = self.asked.lock() {
            change(&mut a.now);
            self.bell.notify_one();
        }
    }
    pub fn close(&self) {
        if let Ok(mut a) = self.asked.lock() {
            a.closed = true;
            self.bell.notify_one();
        }
    }
    fn wait<R>(&self, take: impl Fn(&mut T) -> Option<R>) -> Option<R> {
        let mut a = self.asked.lock().ok()?;
        loop {
            if a.closed {
                return None;
            }
            if let Some(t) = take(&mut a.now) {
                return Some(t);
            }
            a = self.bell.wait(a).ok()?;
        }
    }
}

#[derive(Default)]
pub struct Draw {
    pub list: Vec<Want>,
    pub password: Option<String>,
    pub fresh: Option<(u32, Bytes)>,
}

pub fn com() {
    // SAFETY: the calling thread's own; it ends with the thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

/// Windows puts a red sign of its own over every note and forgets its colour. For the screen, and
/// for paper, ours pass for drawings, which it shows as they look in the file.
fn as_drawn(bytes: &[u8]) -> Cow<'_, [u8]> {
    const OURS: &[u8] = b"/NM(rust-";
    const NOTE: &[u8] = b")/Subtype/Text";
    const DRAWING: &[u8] = b")/Subtype/Ink ";
    let mut out = Cow::Borrowed(bytes);
    let mut at = 0;
    while let Some(i) = bytes[at..].windows(OURS.len()).position(|w| w == OURS) {
        at += i + OURS.len();
        let end = at + bytes[at..].iter().take_while(|b| b.is_ascii_digit()).count();
        if bytes[end..].starts_with(NOTE) {
            out.to_mut()[end..end + DRAWING.len()].copy_from_slice(DRAWING);
        }
    }
    out
}

pub fn load(bytes: &[u8], password: Option<&str>) -> Result<PdfDocument> {
    let bytes = &*as_drawn(bytes);
    let stream = InMemoryRandomAccessStream::new()?;
    let w = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
    for part in bytes.chunks(16 << 20) {
        w.WriteBytes(part)?;
        w.StoreAsync()?.join()?;
    }
    w.FlushAsync()?.join()?;
    match password {
        Some(p) => PdfDocument::LoadFromStreamWithPasswordAsync(&stream, &HSTRING::from(p))?.join(),
        None => PdfDocument::LoadFromStreamAsync(&stream)?.join(),
    }
}

/// Whether the file is locked, or cannot be read at all.
pub enum Shut {
    Locked,
    Broken(String),
}

/// Opens a file for drawing. Windows does not know the newest kind of lock; such a file is
/// unlocked in memory, with its password, before it is handed over.
pub fn open_with(bytes: &[u8], password: Option<&str>) -> std::result::Result<PdfDocument, Shut> {
    let e = match load(bytes, password) {
        Ok(d) => return Ok(d),
        Err(e) if e.code().0 == WRONG_PASSWORD => return Err(Shut::Locked),
        Err(e) => e,
    };
    match write::unlocked(bytes, password) {
        Some(Ok(b)) => load(&b, None).map_err(|e| Shut::Broken(e.message())),
        Some(Err(())) => Err(Shut::Locked),
        None => Err(Shut::Broken(e.message())),
    }
}

/// A page as a picture this wide: blue, green, red, solid.
pub fn pixels(doc: &PdfDocument, page: usize, width: u32) -> Option<Pixels> {
    let go = || -> Result<Vec<u8>> {
        let p = doc.GetPage(u32::try_from(page).unwrap_or(0))?;
        let s = p.Size()?;
        let k = (width as f32 / s.Width).min(LARGEST / s.Width).min(LARGEST / s.Height);
        let options = PdfPageRenderOptions::new()?;
        options.SetDestinationWidth(((s.Width * k).round() as u32).max(1))?;
        options.SetDestinationHeight(((s.Height * k).round() as u32).max(1))?;
        options.SetBitmapEncoderId(BMP)?;
        let stream = InMemoryRandomAccessStream::new()?;
        p.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
        let _ = p.Close();
        let r = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        let n = r.LoadAsync(u32::try_from(stream.Size()?).unwrap_or(u32::MAX))?.join()?;
        let mut out = vec![0; n as usize];
        r.ReadBytes(&mut out)?;
        Ok(out)
    };
    let mut p = image::load_from_memory_with_format(&go().ok()?, image::ImageFormat::Bmp).ok()?.into_rgba8();
    for px in p.pixels_mut() {
        px.0 = [px.0[2], px.0[1], px.0[0], 255];
    }
    Some(Pixels { w: p.width(), h: p.height(), bgra: p.into_raw() })
}

fn draw(doc: &PdfDocument, (page, width): Want) -> Option<Arc<RenderImage>> {
    let p = pixels(doc, page, width)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(image::RgbaImage::from_raw(p.w, p.h, p.bgra)?)])))
}

fn run(path: &Path, desk: &Desk<Draw>, say: &dyn Fn(Said) -> bool) {
    com();
    let Ok(bytes) = std::fs::read(path).map(Arc::new) else {
        say(Said::Failed);
        return;
    };
    let mut password: Option<String> = None;
    let mut doc = loop {
        match open_with(&bytes, password.as_deref()) {
            Ok(d) => break d,
            Err(Shut::Locked) => {
                if !say(Said::Locked(password.is_some())) {
                    return;
                }
                let Some(p) = desk.wait(|a| a.password.take()) else { return };
                password = Some(p);
            }
            Err(Shut::Broken(_)) => {
                say(Said::Failed);
                return;
            }
        }
    };
    let sizes: Vec<(f32, f32)> = (0..doc.PageCount().unwrap_or(0)).map(|i| doc.GetPage(i).and_then(|p| p.Size()).map_or((794., 1123.), |s| (s.Width.max(1.), s.Height.max(1.)))).collect();
    if sizes.is_empty() {
        say(Said::Failed);
        return;
    }
    if !say(Said::Open(sizes, bytes, password.clone())) {
        return;
    }
    let mut version = 0;
    enum Next {
        Fresh(u32, Bytes),
        Draw(Want),
    }
    while let Some(next) = desk.wait(|a| match a.fresh.take() {
        Some((v, b)) => Some(Next::Fresh(v, b)),
        None => (!a.list.is_empty()).then(|| Next::Draw(a.list.remove(0))),
    }) {
        let go_on = match next {
            Next::Draw(w) => say(Said::Page(w, version, draw(&doc, w))),
            Next::Fresh(v, b) => match open_with(&b, password.as_deref()) {
                Ok(d) => {
                    (doc, version) = (d, v);
                    // What was wanted was of the pages before.
                    desk.ask(|a| a.list.clear());
                    say(Said::Fresh(v))
                }
                Err(Shut::Broken(e)) => say(Said::Built(v, Err(e))),
                Err(Shut::Locked) => say(Said::Built(v, Err("locked".into()))),
            },
        };
        if !go_on {
            return;
        }
    }
}

pub fn open(path: PathBuf, say: impl Fn(Said) -> bool + Send + 'static) -> Arc<Desk<Draw>> {
    let desk = Arc::new(Desk::default());
    let d = Arc::clone(&desk);
    std::thread::spawn(move || run(&path, &d, &say));
    desk
}

/// The pages whose letters are wanted, the most wanted first.
pub type Letters = Vec<(Spot, Bytes)>;

struct Source {
    bytes: Bytes,
    pdf: Option<Pdf>,
    doc: Option<PdfDocument>,
}

fn read_page(s: &mut Source, page: usize, password: Option<&str>) -> Text {
    // A file made badly on purpose must not take the program with it.
    let read = |pdf: &Pdf| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pdf.pages().get(page).map(|p| Text::read(pdf, p)))).ok().flatten();
    let text = s.pdf.as_ref().and_then(read).unwrap_or_default();
    if !text.is_empty() {
        return text;
    }
    // Nothing written: a scan, most likely. Its picture is read instead.
    if s.doc.is_none() {
        s.doc = open_with(&s.bytes, password).ok();
    }
    let scan = || {
        let at = s.pdf.as_ref()?.pages().get(page)?;
        let c = at.intersected_crop_box();
        let turned = match at.rotation() {
            Rotation::None => 0,
            Rotation::Horizontal => 90,
            Rotation::Flipped => 180,
            Rotation::FlippedHorizontal => 270,
        };
        let crop = geom::Rect::new(c.x0, c.y0, c.x1, c.y1);
        let p = pixels(s.doc.as_ref()?, page, 1700)?;
        let words = comun::words::lines(&p).ok()?;
        let k = f64::from(geom::size(crop, turned).0) / f64::from(p.w);
        Some(Text::from_words(&words, geom::seen(crop, turned).inverse() * Affine::scale(k)))
    };
    scan().unwrap_or_default()
}

pub fn letters(password: Option<String>, say: impl Fn(Said) -> bool + Send + 'static) -> Arc<Desk<Letters>> {
    let desk = Arc::new(Desk::<Letters>::default());
    let d = Arc::clone(&desk);
    std::thread::spawn(move || {
        com();
        let mut files: HashMap<usize, Source> = HashMap::new();
        while let Some((spot, bytes)) = d.wait(|a| (!a.is_empty()).then(|| a.remove(0))) {
            let s = files.entry(spot.0).or_insert_with(|| {
                let pdf = Pdf::new_with_password(Arc::clone(&bytes), password.as_deref().unwrap_or_default()).ok();
                Source { bytes, pdf, doc: None }
            });
            if !say(Said::Text(spot, Arc::new(read_page(s, spot.1, password.as_deref())))) {
                return;
            }
        }
    });
    desk
}

/// The version made for the printer; it is not shown.
pub const PRINT: u32 = u32::MAX;

pub enum Job {
    Build(u32, State, Vec<Arc<Added>>),
    Save(PathBuf, State, Vec<Arc<Added>>),
    /// Only these pages, in a file of their own.
    Part(PathBuf, State, Vec<Arc<Added>>, Vec<u32>),
    Smaller(PathBuf, State, Vec<Arc<Added>>),
    Add(Vec<PathBuf>),
}

fn added(path: &Path) -> std::result::Result<Added, write::Failed> {
    let mut bytes = std::fs::read(path)?;
    let pdf = bytes.get(..1024.min(bytes.len())).is_some_and(|b| b.windows(5).any(|w| w == b"%PDF-"));
    if !pdf {
        bytes = write::page_of(&write::image(&bytes).ok_or("not a picture")?)?;
    }
    let doc = write::load(&bytes, None)?;
    if doc.is_encrypted() {
        return Err("locked".into());
    }
    let info = read::info(&doc);
    if info.pages.is_empty() {
        return Err("no pages".into());
    }
    Ok(Added { bytes: Arc::new(bytes), doc, info })
}

fn change(bytes: &Bytes, password: Option<&str>, jobs: &Desk<Vec<Job>>, say: &dyn Fn(Said) -> bool) {
    let opened = write::load(bytes, password).ok().filter(|d| !d.is_encrypted());
    let Some(doc) = opened else {
        say(Said::Info(None));
        return;
    };
    let info = Arc::new(read::info(&doc));
    let mut base = Base::new(bytes.to_vec(), doc);
    if !say(Said::Info(Some(Arc::clone(&info)))) {
        return;
    }
    let keep = |to: PathBuf, made: std::result::Result<Vec<u8>, write::Failed>, done: &dyn Fn(PathBuf) -> Saved| match made.and_then(|b| Ok(comun::disk::replace(&to, &b)?)) {
        Ok(()) => done(to),
        Err(e) => Saved::Failed(e.to_string()),
    };
    while let Some(job) = jobs.wait(|a| (!a.is_empty()).then(|| a.remove(0))) {
        let said = match job {
            Job::Build(v, state, files) => {
                // Only the last of the changes waiting is worth showing.
                let mut newer = false;
                jobs.ask(|a| newer = a.iter().any(|j| matches!(j, Job::Build(n, ..) if *n != PRINT)));
                if newer && v != PRINT {
                    continue;
                }
                Said::Built(v, base.with(&state, &files, &info, false).map(Arc::new).map_err(|e| e.to_string()))
            }
            Job::Save(to, state, files) => {
                let clean = !state.gone.is_empty() || !state.dropped(info.pages.len()).is_empty();
                Said::Saved(keep(to, base.with(&state, &files, &info, clean), &|p| Saved::Done(p, state.turn)))
            }
            Job::Part(to, state, files, only) => Said::Saved(keep(to, base.part(&state, &files, &info, &only), &Saved::Copy)),
            Job::Smaller(to, state, files) => Said::Saved(match base.with(&state, &files, &info, true).and_then(|b| write::smaller(&b)) {
                Ok(Some(b)) => keep(to, Ok(b), &Saved::Copy),
                Ok(None) => Saved::Same,
                Err(e) => Saved::Failed(e.to_string()),
            }),
            Job::Add(paths) => {
                let (mut good, mut bad) = (vec![], vec![]);
                for p in paths {
                    match added(&p) {
                        Ok(a) => good.push(Arc::new(a)),
                        Err(_) => bad.push(p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                    }
                }
                Said::Added(good, bad)
            }
        };
        if !say(said) {
            return;
        }
    }
}

pub fn changes(bytes: Bytes, password: Option<String>, say: impl Fn(Said) -> bool + Send + 'static) -> Arc<Desk<Vec<Job>>> {
    let desk = Arc::new(Desk::default());
    let d = Arc::clone(&desk);
    std::thread::spawn(move || change(&bytes, password.as_deref(), &d, &say));
    desk
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny() -> Vec<u8> {
        let objects = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>", "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >>", "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 200] >>"];
        let (mut out, mut at) = (b"%PDF-1.4\n".to_vec(), vec![]);
        for (i, o) in objects.iter().enumerate() {
            at.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        let x = out.len();
        out.extend(format!("xref\n0 5\n0000000000 65535 f \n{}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n", at.iter().map(|a| format!("{a:010} 00000 n \n")).collect::<String>()).bytes());
        out
    }

    #[test]
    fn windows_draws_the_pages() {
        let doc = load(&tiny(), None).unwrap();
        assert_eq!(doc.PageCount().unwrap(), 2);
        let p = pixels(&doc, 0, 400).unwrap();
        assert_eq!((p.w, p.h), (400, 200));
        assert_eq!(&p.bgra[..4], &[255, 255, 255, 255]);
        assert!(load(b"nu e pdf", None).is_err());
    }

    use crate::edit::{Filled, How, Kind, Leaf, Mark, Picture};
    use crate::geom::Point;
    use crate::letters::Hand;

    fn said(b: &[u8]) -> Vec<String> {
        let pdf = Pdf::new(b.to_vec()).unwrap();
        pdf.pages().iter().map(|p| Text::read(&pdf, p).all()).collect()
    }
    fn base(b: &[u8]) -> (Base, Info) {
        let doc = write::load(b, None).unwrap();
        let info = read::info(&doc);
        (Base::new(b.to_vec(), doc), info)
    }
    fn dark(p: &Pixels) -> usize {
        p.bgra.chunks(4).filter(|c| c[0] < 90 && c[1] < 90 && c[2] < 90).count()
    }
    fn mark(id: u32, leaf: u32, kind: Kind, at: Affine) -> Mark {
        Mark { id, leaf, kind, color: [255, 210, 0], at, since: 1 }
    }

    #[test]
    fn marks_are_drawn_and_the_file_before_stays_whole() {
        let bytes = tiny();
        let (mut b, info) = base(&bytes);
        let mut s = State::new(2);
        s.turn = 1;
        let pic = Picture { wide: 2, high: 1, jpeg: None, rgb: vec![255, 0, 0, 0, 0, 255], alpha: vec![] };
        s.marks = Arc::new(vec![
            mark(1, 0, Kind::Words("Știință".into(), 20., Hand::Print), Affine::translate((10., 90.))),
            mark(2, 0, Kind::Strips(How::Over, vec![[(110., 10.), (150., 10.), (150., 30.), (110., 30.)].map(Point::from)]), Affine::IDENTITY),
            mark(3, 1, Kind::Picture(Arc::new(pic)), Affine::new([40., 0., 0., 20., 10., 10.])),
            mark(4, 1, Kind::Note("Bună".into()), Affine::translate((70., 150.))),
        ]);
        // Yellow, as asked, and not the red sign of Windows.
        let note = |p: &Pixels| p.bgra.chunks(4).filter(|c| c[0] < 30 && c[1] > 190 && c[2] > 230).count();
        let out = b.with(&s, &[], &info, false).unwrap();
        assert!(out.starts_with(&bytes));
        let doc = load(&out, None).unwrap();
        let at = |p: &Pixels, x: u32, y: u32| p.bgra[((y * p.w + x) * 4) as usize..][..3].to_vec();
        let p = pixels(&doc, 0, 200).unwrap();
        assert_eq!(at(&p, 130, 80), [0, 210, 255]);
        assert!(p.bgra.chunks(4).filter(|c| c[0] < 60 && c[2] > 200).count() > 900);
        let p = pixels(&doc, 1, 100).unwrap();
        assert_eq!((at(&p, 15, 180), at(&p, 45, 180)), (vec![0, 0, 255], vec![255, 0, 0]));
        assert!(note(&p) > 100, "{}", note(&p));
        // Read again, the marks are found, with their words; taken away, they are gone for good.
        let (mut b, info) = base(&out);
        assert_eq!(info.pages[1].old.iter().map(|o| o.text.as_str()).collect::<Vec<_>>(), ["", "Bună"]);
        let mut s = State::new(2);
        s.turn = 1;
        s.gone = Arc::new(info.pages.iter().flat_map(|p| &p.old).map(|o| o.id).collect());
        let clean = b.with(&s, &[], &info, true).unwrap();
        assert!(base(&clean).1.pages.iter().all(|p| p.old.is_empty()));
        assert!(clean.len() < out.len() / 2, "{} {}", clean.len(), out.len());
        assert_eq!(pixels(&load(&clean, None).unwrap(), 0, 200).unwrap().bgra.iter().filter(|v| **v != 255).count(), 0);
    }

    /// The files made by `probe.py`, in the folder named by PROBA_PDF.
    #[test]
    #[ignore = "needs the files"]
    fn real_files() {
        com();
        let dir = PathBuf::from(std::env::var("PROBA_PDF").unwrap());
        let get = |n: &str| std::fs::read(dir.join(n)).unwrap();
        // Letters, links, contents, whichever way the page is turned.
        for turn in ["", "90", "180", "270"] {
            let b = get(&format!("text{turn}.pdf"));
            let (_, info) = base(&b);
            let pdf = Pdf::new(b.clone()).unwrap();
            let t = Text::read(&pdf, &pdf.pages()[0]);
            assert!(t.all().contains("Ștefan și Ioana merg în țară"), "{}", t.all());
            // The letters are where they are drawn: dark points inside, none just outside.
            let page = &info.pages[0];
            let doc = load(&b, None).unwrap();
            let s = doc.GetPage(0).unwrap().Size().unwrap();
            let g = geom::size(page.crop, page.turned);
            assert!((s.Width - g.0).abs() < 1.5 && (s.Height - g.1).abs() < 1.5, "{s:?} {g:?}");
            let p = pixels(&doc, 0, s.Width as u32).unwrap();
            let r = t.find(&crate::text::needle("ioana"))[0].clone();
            let r = geom::moved(crate::text::frame(&t.strips(r)).unwrap(), geom::seen(page.crop, page.turned));
            let inside = |r: geom::Rect| (r.y0 as u32..r.y1 as u32).flat_map(|y| (r.x0 as u32..r.x1 as u32).map(move |x| (x, y))).filter(|(x, y)| p.bgra[((y * p.w + x) * 4) as usize] < 120).count();
            assert!(inside(r) > 40, "{turn} {r:?} {}", inside(r));
            assert_eq!(page.links.len(), 2);
            assert_eq!(page.links[0].to, read::To::Web("https://example.com/".into()));
            assert!(matches!(page.links[1].to, read::To::Page(1, _)));
            assert_eq!(info.items.iter().map(|i| (i.title.as_str(), i.deep)).collect::<Vec<_>>(), [("Început", 0), ("Mai jos", 1), ("Sfârșit", 0)]);
        }
        // A scan is read from its picture, and the words lie where they are seen.
        let b = Arc::new(get("scan.pdf"));
        let mut s = Source { bytes: Arc::clone(&b), pdf: Pdf::new(b.to_vec()).ok(), doc: None };
        let t = read_page(&mut s, 0, None);
        assert!(t.all().contains("Factura"), "{}", t.all());
        let at = crate::text::frame(&t.strips(t.find(&crate::text::needle("factura"))[0].clone())).unwrap();
        println!("scan {at:?}");
        assert!((at.x0 - 72.).abs() < 6. && (at.y1 - 742.).abs() < 30.);
        // Pages moved, turned, dropped, brought in; the dropped one leaves nothing behind.
        for name in ["text.pdf", "modern.pdf"] {
            let b = get(name);
            let (mut base1, info) = base(&b);
            let more = Arc::new(added(&dir.join("form.pdf")).unwrap());
            let photo = Arc::new(added(&dir.join("photo.png")).unwrap());
            let files = [more, photo];
            let mut s = State::new(3);
            s.turn = 1;
            let leaf = |id, file, index, turn| Leaf { id, file, index, turn };
            s.leaves = Arc::new(vec![leaf(2, 0, 2, 0), leaf(9, 1, 0, 0), leaf(0, 0, 0, 90), leaf(10, 2, 0, 0)]);
            for clean in [false, true] {
                let out = base1.with(&s, &files, &info, clean).unwrap();
                std::fs::write(dir.join(format!("out-{clean}-{name}")), &out).unwrap();
                let t = said(&out);
                assert_eq!(t.len(), 4);
                assert!(t[0].contains("pagina 3") && t[1].contains("Nume") && t[2].contains("pagina 1"), "{t:?}");
                let doc = load(&out, None).unwrap();
                assert_eq!(doc.PageCount().unwrap(), 4);
                let s = doc.GetPage(2).unwrap().Size().unwrap();
                assert!(s.Width > s.Height);
                let left = write::load(&out, None).unwrap();
                let kept = left.objects.values().filter_map(|o| o.as_stream().ok()).any(|s| s.decompressed_content().unwrap_or_else(|_| s.content.clone()).windows(12).any(|w| w == b"534543524554"));
                assert_eq!(kept, !clean, "{name}");
            }
            let part = base1.part(&s, &files, &info, &[0]).unwrap();
            assert_eq!(said(&part).len(), 1);
        }
        // Fields filled in.
        let b = get("form.pdf");
        let (mut base1, info) = base(&b);
        println!("{:?}", info.fields.iter().map(|f| (&f.label, &f.ask, &f.value)).collect::<Vec<_>>());
        assert_eq!(info.fields.len(), 4);
        let before = dark(&pixels(&load(&b, None).unwrap(), 0, 794).unwrap());
        let mut s = State::new(1);
        s.turn = 1;
        s.fields = Arc::new(info.fields.iter().map(|f| (f.holds, match &f.ask {
            read::Ask::Tick(on) | read::Ask::Round(on) => Filled::On(on.clone()),
            read::Ask::Choice(c) => Filled::Text(c[1].clone()),
            read::Ask::Text { .. } => Filled::Text("Ștefan Țăranu".into()),
        })).collect());
        let out = base1.with(&s, &[], &info, false).unwrap();
        std::fs::write(dir.join("out-form.pdf"), &out).unwrap();
        let after = dark(&pixels(&load(&out, None).unwrap(), 0, 794).unwrap());
        assert!(after > before + 200, "{before} {after}");
        assert_eq!(base(&out).1.fields.iter().filter(|f| f.value == "Ștefan Țăranu").count(), 2);
        // Locked files stay locked with the same password.
        for n in ["l-RC4-40.pdf", "l-RC4-128.pdf", "l-AES-128.pdf", "l-AES-256-R5.pdf", "l-AES-256.pdf"] {
            let b = get(n);
            assert!(matches!(open_with(&b, None), Err(Shut::Locked)) && matches!(open_with(&b, Some("x")), Err(Shut::Locked)), "{n}");
            assert!(open_with(&b, Some("secret")).is_ok());
            let pdf = Pdf::new_with_password(b.clone(), "secret").unwrap();
            assert!(Text::read(&pdf, &pdf.pages()[0]).all().contains("Ioana"));
            let doc = write::load(&b, Some("secret")).unwrap();
            let info = read::info(&doc);
            let mut base1 = Base::new(b.clone(), doc);
            let mut s = State::new(3);
            s.turn = 1;
            s.marks = Arc::new(vec![mark(1, 0, Kind::Note("vezi".into()), Affine::translate((10., 10.)))]);
            for clean in [false, true] {
                let out = base1.with(&s, &[], &info, clean).unwrap();
                assert!(matches!(open_with(&out, Some("x")), Err(Shut::Locked)));
                assert_eq!(open_with(&out, Some("secret")).ok().unwrap().PageCount().unwrap(), 3);
                assert_eq!(read::info(&write::load(&out, Some("secret")).unwrap()).pages[0].old[0].text, "vezi");
            }
        }
        // Photos made smaller.
        let b = get("heavy.pdf");
        let small = write::smaller(&b).unwrap().unwrap();
        println!("smaller {} -> {}", b.len(), small.len());
        assert_eq!(load(&small, None).unwrap().PageCount().unwrap(), 2);
        std::fs::write(dir.join("out-smaller.pdf"), &small).unwrap();
    }
}
