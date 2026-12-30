//! The words in a picture, read by the reader Windows has inside. Nothing leaves the computer.

use smooth_platform::image::Pixels;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::core::{HSTRING, Result};

/// The reader of a language with its own letters reads English too; the English one drops them.
fn reader() -> Result<OcrEngine> {
    let all = OcrEngine::AvailableRecognizerLanguages()?;
    let tags: Vec<String> = all.into_iter().filter_map(|l| l.LanguageTag().ok()).map(|t| t.to_string()).collect();
    tags.iter()
        .find(|t| t.starts_with("ro"))
        .and_then(|t| OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from(t)).ok()?).ok())
        .map_or_else(OcrEngine::TryCreateFromUserProfileLanguages, Ok)
}

/// Twice as large, with the steps between filled in: small letters are read far better so.
fn doubled(p: &Pixels) -> Pixels {
    let (w, h) = (p.w as usize, p.h as usize);
    let mut bgra = vec![255u8; w * h * 16];
    for y in 0..h * 2 {
        let (y0, y1) = (y / 2, (y / 2 + y % 2).min(h - 1));
        for x in 0..w * 2 {
            let (x0, x1) = (x / 2, (x / 2 + x % 2).min(w - 1));
            for c in 0..3 {
                let at = |x: usize, y: usize| u32::from(p.bgra[(y * w + x) * 4 + c]);
                bgra[(y * w * 2 + x) * 4 + c] = ((at(x0, y0) + at(x1, y0) + at(x0, y1) + at(x1, y1) + 2) / 4) as u8;
            }
        }
    }
    Pixels { w: p.w * 2, h: p.h * 2, bgra }
}

/// A word and where it is in the picture: left, top, width, height.
pub type Word = (String, [f32; 4]);

/// The words in the picture, by lines; empty when there are none.
pub fn lines(p: &Pixels) -> Result<Vec<Vec<Word>>> {
    let most = OcrEngine::MaxImageDimension()?;
    let large = (p.w.max(p.h) * 2 <= most).then(|| doubled(p));
    let k = if large.is_some() { 0.5 } else { 1. };
    let p = large.as_ref().unwrap_or(p);
    let bytes = CryptographicBuffer::CreateFromByteArray(&p.bgra)?;
    let b = SoftwareBitmap::CreateCopyFromBuffer(&bytes, BitmapPixelFormat::Bgra8, p.w as i32, p.h as i32)?;
    let mut out: Vec<Vec<Word>> = vec![];
    for l in reader()?.RecognizeAsync(&b)?.join()?.Lines()? {
        let words = l.Words()?.into_iter().filter_map(|w| Some((w.Text().ok()?.to_string(), w.BoundingRect().ok()?)));
        out.push(words.map(|(t, r)| (t, [r.X * k, r.Y * k, r.Width * k, r.Height * k])).collect());
    }
    if out.iter().flatten().any(|w| w.0.contains(['ă', 'â', 'î', 'ș', 'ț'])) {
        for l in &mut out {
            for (i, w) in l.iter_mut().enumerate() {
                w.0 = mended(i, &w.0);
            }
        }
    }
    Ok(out)
}

/// What is written in the picture, line by line; empty when nothing is.
pub fn read(p: &Pixels) -> Result<String> {
    Ok(lines(p)?.iter().map(|l| l.iter().map(|w| w.0.as_str()).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\r\n"))
}

/// The few Romanian words the reader takes for others: a small L looks like a large i, and the
/// comma under `și` is easily missed. Names that begin with I are left as they are.
fn mended(i: usize, w: &str) -> String {
    let end = w.trim_end_matches(|c: char| !c.is_alphanumeric()).len();
    let right = match &w[..end] {
        "si" => "și",
        "Ia" if i > 0 => "la",
        "Ie" if i > 0 => "le",
        "Iei" => "lei",
        "Iui" => "lui",
        other => other,
    };
    format!("{right}{}", &w[end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubling_keeps_the_picture() {
        let p = doubled(&Pixels { w: 2, h: 1, bgra: vec![0, 0, 0, 255, 100, 100, 100, 255] });
        assert_eq!((p.w, p.h), (4, 2));
        assert_eq!(p.bgra.iter().step_by(4).copied().collect::<Vec<_>>(), [0, 50, 100, 100, 0, 50, 100, 100]);
    }

    #[test]
    fn small_words_are_mended_and_names_are_not() {
        let mended = |l: &str| l.split(' ').enumerate().map(|(i, w)| mended(i, w)).collect::<Vec<_>>().join(" ");
        assert_eq!(mended("Ion si Ioana vin Ia 14:30, plată 50 Iei."), "Ion și Ioana vin la 14:30, plată 50 lei.");
        assert_eq!(mended("Ia pastila"), "Ia pastila");
    }

    /// Reads the pictures named in PROBA_TEXT, for looking at what comes out.
    #[test]
    #[ignore = "needs pictures"]
    fn reads_these() {
        // SAFETY: COM for this test's thread.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        for f in std::env::var("PROBA_TEXT").unwrap().split(';') {
            println!("== {f}\n{}", read(&smooth_platform::image::load(f, 4000).unwrap()).unwrap());
        }
    }
}
