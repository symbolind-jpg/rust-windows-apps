//! The camera, on a thread of its own: it hands over the last picture seen and takes the ones asked.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use comun::t;
use smooth_platform::util;
use windows::Devices::Enumeration::{DeviceClass, DeviceInformation};
use windows::Media::Capture::Frames::{MediaFrameReader, MediaFrameReaderStartStatus, MediaFrameSourceKind};
use windows::Media::Capture::{MediaCapture, MediaCaptureInitializationSettings, MediaCaptureMemoryPreference, MediaStreamType, StreamingCaptureMode};
use windows::Media::MediaProperties::{ImageEncodingProperties, MediaEncodingProfile, MediaEncodingSubtypes, VideoEncodingQuality};
use windows::Storage::StorageFile;
use windows::Storage::Streams::{Buffer, DataReader};
use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL};
use windows::core::{HSTRING, Result};

pub enum Do {
    /// The camera with this number, instead of the one that runs.
    Look(usize),
    Photo(PathBuf),
    Film(PathBuf),
    /// Ends the film.
    Stop,
    Done(Sender<()>),
}

/// A picture as gpui draws it: blue, green, red, alpha.
pub struct Seen {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

#[derive(Default)]
pub struct Now {
    pub cameras: Vec<String>,
    pub at: usize,
    pub looked: bool,
    pub seen: Option<Seen>,
    pub films: Option<Instant>,
    pub made: Option<PathBuf>,
    pub error: Option<&'static str>,
    /// Why there is no picture.
    pub blind: Option<&'static str>,
}

pub struct Eye {
    ask: Sender<Do>,
    now: Arc<Mutex<Now>>,
}

fn lock(m: &Mutex<Now>) -> MutexGuard<'_, Now> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Eye {
    pub fn start() -> Self {
        let (ask, asked) = channel();
        let now = Arc::new(Mutex::new(Now::default()));
        let theirs = Arc::clone(&now);
        util::thread("camera", move || run(&asked, &theirs));
        let this = Self { ask, now };
        this.ask(Do::Look(0));
        this
    }
    pub fn ask(&self, d: Do) {
        let _ = self.ask.send(d);
    }
    pub fn now(&self) -> MutexGuard<'_, Now> {
        lock(&self.now)
    }
    /// Ends the film and waits until its file is whole.
    pub fn finish(&self) {
        let (tx, rx) = channel();
        self.ask(Do::Stop);
        self.ask(Do::Done(tx));
        let _ = rx.recv_timeout(Duration::from_secs(5));
    }
}

fn cameras() -> Vec<(String, HSTRING)> {
    let all = DeviceInformation::FindAllAsyncDeviceClass(DeviceClass::VideoCapture).and_then(|a| a.join());
    all.into_iter().flatten().filter_map(|d| Some((d.Name().ok()?.to_string(), d.Id().ok()?))).collect()
}

struct Open {
    from: MediaCapture,
    reader: MediaFrameReader,
}

fn begin(id: &HSTRING, mode: StreamingCaptureMode) -> Result<MediaCapture> {
    let from = MediaCapture::new()?;
    let s = MediaCaptureInitializationSettings::new()?;
    s.SetVideoDeviceId(id)?;
    s.SetStreamingCaptureMode(mode)?;
    s.SetMemoryPreference(MediaCaptureMemoryPreference::Cpu)?;
    from.InitializeWithSettingsAsync(&s)?.join()?;
    Ok(from)
}

impl Open {
    fn new(id: &HSTRING) -> Result<Self> {
        // Without a microphone it still sees.
        let from = begin(id, StreamingCaptureMode::AudioAndVideo).or_else(|_| begin(id, StreamingCaptureMode::Video))?;
        let mut best = None;
        for kv in from.FrameSources()? {
            let s = kv.Value()?;
            let i = s.Info()?;
            if i.SourceKind()? == MediaFrameSourceKind::Color {
                let live = i.MediaStreamType()? == MediaStreamType::VideoPreview;
                if best.is_none() || live {
                    best = Some(s);
                }
            }
        }
        let source = best.ok_or(E_FAIL)?;
        // The largest up to Full HD that still moves smoothly.
        let mut pick = (0, None);
        for f in source.SupportedFormats()? {
            let (v, r) = (f.VideoFormat()?, f.FrameRate()?);
            let (w, h, fps) = (v.Width()?, v.Height()?, r.Numerator()? / r.Denominator()?.max(1));
            let score = w * h + fps.min(30);
            if w <= 1920 && h <= 1080 && fps >= 20 && score > pick.0 {
                pick = (score, Some(f));
            }
        }
        if let Some(f) = pick.1 {
            let _ = source.SetFormatAsync(&f).and_then(|a| a.join());
        }
        let reader = from.CreateFrameReaderWithSubtypeAsync(&source, &MediaEncodingSubtypes::Bgra8()?)?.join()?;
        if reader.StartAsync()?.join()? != MediaFrameReaderStartStatus::Success {
            return Err(E_FAIL.into());
        }
        Ok(Self { from, reader })
    }

    /// The newest picture, if there is a new one; as in a mirror.
    fn see(&self) -> Option<Seen> {
        let f = self.reader.TryAcquireLatestFrame().ok()?;
        let b = f.VideoMediaFrame().ok()?.SoftwareBitmap().ok()?;
        let (w, h) = (u32::try_from(b.PixelWidth().ok()?).ok()?, u32::try_from(b.PixelHeight().ok()?).ok()?);
        let n = w.checked_mul(h)?.checked_mul(4)?;
        let to = Buffer::Create(n).ok()?;
        b.CopyToBuffer(&to).ok()?;
        let mut bgra = vec![0; n as usize];
        DataReader::FromBuffer(&to).ok()?.ReadBytes(&mut bgra).ok()?;
        let _ = f.Close();
        mirror(&mut bgra, w as usize);
        Some(Seen { w, h, bgra })
    }

    fn photo(&self, to: &Path) -> Result<()> {
        let f = StorageFile::GetFileFromPathAsync(&HSTRING::from(to))?.join()?;
        self.from.CapturePhotoToStorageFileAsync(&ImageEncodingProperties::CreateJpeg()?, &f)?.join()
    }
    fn film(&self, to: &Path) -> Result<()> {
        let f = StorageFile::GetFileFromPathAsync(&HSTRING::from(to))?.join()?;
        self.from.StartRecordToStorageFileAsync(&MediaEncodingProfile::CreateMp4(VideoEncodingQuality::Auto)?, &f)?.join()
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = self.reader.StopAsync().and_then(|a| a.join());
        let _ = self.reader.Close();
        let _ = self.from.Close();
    }
}

/// Turns each row around, and fills in alpha, which cameras leave empty.
fn mirror(bgra: &mut [u8], w: usize) {
    if w == 0 {
        return;
    }
    for row in bgra.chunks_exact_mut(w * 4) {
        let (px, _) = row.as_chunks_mut::<4>();
        px.reverse();
        px.iter_mut().for_each(|p| p[3] = 255);
    }
}

fn run(asked: &Receiver<Do>, now: &Mutex<Now>) {
    let mut open: Option<Open> = None;
    let mut film: Option<PathBuf> = None;
    loop {
        let next = if open.is_some() { asked.recv_timeout(Duration::from_millis(12)) } else { asked.recv().map_err(|_| RecvTimeoutError::Disconnected) };
        match next {
            Ok(Do::Look(i)) => {
                stop(open.as_ref(), &mut film, now);
                // Let go first: some cameras can be open only once.
                drop(open.take());
                let all = cameras();
                let i = if all.is_empty() { 0 } else { i % all.len() };
                let found = all.get(i).map(|c| Open::new(&c.1));
                let blind = match &found {
                    None => Some(t("Nu văd nicio cameră legată la calculator.")),
                    Some(Err(e)) if e.code() == E_ACCESSDENIED => Some(t("Windows nu lasă programele la cameră. Pornește camera din Settings, la Permisiuni.")),
                    Some(Err(_)) => Some(t("Camera nu pornește. Poate o folosește alt program.")),
                    Some(Ok(_)) => None,
                };
                open = found.and_then(Result::ok);
                let mut n = lock(now);
                (n.cameras, n.at, n.blind, n.looked, n.seen) = (all.into_iter().map(|c| c.0).collect(), i, blind, true, None);
            }
            Ok(Do::Photo(to)) => {
                let ok = open.as_ref().is_some_and(|o| o.photo(&to).is_ok());
                made(ok, to, t("Poza nu a ieșit. Mai încearcă o dată."), now);
            }
            Ok(Do::Film(to)) => {
                if open.as_ref().is_some_and(|o| o.film(&to).is_ok()) {
                    film = Some(to);
                    lock(now).films = Some(Instant::now());
                } else {
                    made(false, to, t("Nu pot filma acum."), now);
                }
            }
            Ok(Do::Stop) => stop(open.as_ref(), &mut film, now),
            Ok(Do::Done(tell)) => drop(tell.send(())),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return stop(open.as_ref(), &mut film, now),
        }
        if let Some(s) = open.as_ref().and_then(Open::see) {
            lock(now).seen = Some(s);
        }
    }
}

fn stop(open: Option<&Open>, film: &mut Option<PathBuf>, now: &Mutex<Now>) {
    let (Some(o), Some(file)) = (open, film.take()) else { return };
    let ok = o.from.StopRecordAsync().and_then(|a| a.join()).is_ok();
    lock(now).films = None;
    made(ok, file, t("Filmul nu s-a putut încheia cum trebuie."), now);
}

fn made(ok: bool, file: PathBuf, trouble: &'static str, now: &Mutex<Now>) {
    // The empty file made for it.
    if !ok && file.metadata().is_ok_and(|m| m.len() == 0) {
        let _ = std::fs::remove_file(&file);
    }
    let mut n = lock(now);
    if ok { n.made = Some(file) } else { n.error = Some(trouble) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_is_as_in_a_mirror() {
        let mut p: Vec<u8> = (0..24).collect();
        mirror(&mut p, 3);
        assert_eq!(p[..12], [8, 9, 10, 255, 4, 5, 6, 255, 0, 1, 2, 255]);
        assert_eq!(p[12..16], [20, 21, 22, 255]);
    }
}
