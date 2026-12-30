//! Reads a PDF and draws its pages with the reader built into Windows (`Windows.Data.Pdf`), on a
//! thread of its own.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use gpui::RenderImage;
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{GUID, HSTRING, Result};

/// The widest or tallest a page is drawn.
const LARGEST: f32 = 8000.;
/// Quicker to write and read back than a PNG.
const BMP: GUID = GUID::from_u128(0x69be8bb4_d66d_47c8_865a_ed1589433782);
const WRONG_PASSWORD: i32 = 0x8007_052B_u32.cast_signed();

/// What is wanted drawn: a page and how wide, in pixels.
pub type Want = (usize, u32);

pub enum Said {
    /// Each page's size, in the units the PDF is measured in (96 to an inch).
    Open(Vec<(f32, f32)>),
    /// The file is locked; `true`: the password tried was wrong.
    Locked(bool),
    Failed,
    Page(Want, Option<Arc<RenderImage>>),
}

#[derive(Default)]
struct Asked {
    list: Vec<Want>,
    password: Option<String>,
    closed: bool,
}

/// The pages wanted now, the most wanted first; a new list replaces the old one, so pages that
/// were scrolled past are never drawn.
#[derive(Default)]
pub struct Desk {
    asked: Mutex<Asked>,
    bell: Condvar,
}

impl Desk {
    pub fn want(&self, list: Vec<Want>) {
        if let Ok(mut a) = self.asked.lock() {
            a.list = list;
            self.bell.notify_one();
        }
    }
    pub fn unlock(&self, password: String) {
        if let Ok(mut a) = self.asked.lock() {
            a.password = Some(password);
            self.bell.notify_one();
        }
    }
    pub fn close(&self) {
        if let Ok(mut a) = self.asked.lock() {
            a.closed = true;
            self.bell.notify_one();
        }
    }
    fn wait<T>(&self, take: impl Fn(&mut Asked) -> Option<T>) -> Option<T> {
        let mut a = self.asked.lock().ok()?;
        loop {
            if a.closed {
                return None;
            }
            if let Some(t) = take(&mut a) {
                return Some(t);
            }
            a = self.bell.wait(a).ok()?;
        }
    }
}

fn load(bytes: &[u8], password: Option<&str>) -> Result<PdfDocument> {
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

fn draw(doc: &PdfDocument, (page, width): Want) -> Option<Arc<RenderImage>> {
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
    let mut picture = image::load_from_memory_with_format(&go().ok()?, image::ImageFormat::Bmp).ok()?.into_rgba8();
    for px in picture.pixels_mut() {
        px.0 = [px.0[2], px.0[1], px.0[0], 255];
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(picture)])))
}

pub fn run(path: &Path, desk: &Desk, say: &dyn Fn(Said) -> bool) {
    // SAFETY: this thread's own; it ends with the thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let Ok(bytes) = std::fs::read(path) else {
        say(Said::Failed);
        return;
    };
    let mut password: Option<String> = None;
    let doc = loop {
        match load(&bytes, password.as_deref()) {
            Ok(d) => break d,
            Err(e) if e.code().0 == WRONG_PASSWORD => {
                if !say(Said::Locked(password.is_some())) {
                    return;
                }
                let Some(p) = desk.wait(|a| a.password.take()) else { return };
                password = Some(p);
            }
            Err(_) => {
                say(Said::Failed);
                return;
            }
        }
    };
    drop(bytes);
    let sizes: Vec<(f32, f32)> = (0..doc.PageCount().unwrap_or(0)).map(|i| doc.GetPage(i).and_then(|p| p.Size()).map_or((794., 1123.), |s| (s.Width.max(1.), s.Height.max(1.)))).collect();
    if sizes.is_empty() {
        say(Said::Failed);
        return;
    }
    if !say(Said::Open(sizes)) {
        return;
    }
    while let Some(w) = desk.wait(|a| (!a.list.is_empty()).then(|| a.list.remove(0))) {
        if !say(Said::Page(w, draw(&doc, w))) {
            return;
        }
    }
}

pub fn open(path: PathBuf, say: impl Fn(Said) -> bool + Send + 'static) -> Arc<Desk> {
    let desk = Arc::new(Desk::default());
    let d = Arc::clone(&desk);
    std::thread::spawn(move || run(&path, &d, &say));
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
        let p = draw(&doc, (0, 400)).unwrap();
        let s = p.size(0);
        assert_eq!((s.width.0, s.height.0), (400, 200));
        assert_eq!(&p.as_bytes(0).unwrap()[..4], &[255, 255, 255, 255]);
        assert!(load(b"nu e pdf", None).is_err());
    }
}
