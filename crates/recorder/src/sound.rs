//! Recording and playing, on a thread of their own; the window asks and looks at how it goes.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use smooth_platform::util;
use windows::Foundation::TimeSpan;
use windows::Media::Capture::{MediaCapture, MediaCaptureInitializationSettings, StreamingCaptureMode};
use windows::Media::Core::MediaSource;
use windows::Media::Devices::MediaCapturePauseBehavior;
use windows::Media::MediaProperties::{AudioEncodingQuality, MediaEncodingProfile};
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer};
use windows::Storage::StorageFile;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::core::{HSTRING, Result};

pub enum Do {
    Record(PathBuf),
    /// Pause or go on, whichever is running.
    Hold,
    /// Ends the recording, or the playing.
    Stop,
    Play(PathBuf),
    Seek(f64),
    /// Answers once everything before it is done.
    Done(Sender<()>),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Busy {
    #[default]
    No,
    Records,
    Plays,
}

#[derive(Clone, Default)]
pub struct Now {
    pub busy: Busy,
    pub held: bool,
    pub file: PathBuf,
    pub at: f64,
    pub length: f64,
    /// How loud it was, the last one now; 0 to 1.
    pub levels: Vec<f32>,
    pub error: Option<&'static str>,
    /// Goes up each time a file is finished.
    pub made: usize,
}

pub const LEVELS: usize = 72;

pub struct Sound {
    ask: Sender<Do>,
    now: Arc<Mutex<Now>>,
}

fn lock(m: &Mutex<Now>) -> MutexGuard<'_, Now> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Sound {
    pub fn start() -> Self {
        let (ask, asked) = channel();
        let now = Arc::new(Mutex::new(Now::default()));
        let theirs = Arc::clone(&now);
        util::thread("sound", move || run(&asked, &theirs));
        Self { ask, now }
    }
    pub fn ask(&self, d: Do) {
        let _ = self.ask.send(d);
    }
    pub fn now(&self) -> Now {
        lock(&self.now).clone()
    }
    pub fn take_error(&self) -> Option<&'static str> {
        lock(&self.now).error.take()
    }
    /// Ends whatever runs and waits until the file is whole.
    pub fn finish(&self) {
        let (tx, rx) = channel();
        self.ask(Do::Stop);
        self.ask(Do::Done(tx));
        let _ = rx.recv_timeout(Duration::from_secs(5));
    }
}

fn meter() -> Result<IAudioMeterInformation> {
    // SAFETY: COM runs on this thread.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        all.GetDefaultAudioEndpoint(eCapture, eConsole)?.Activate(CLSCTX_ALL, None)
    }
}

struct Recording {
    from: MediaCapture,
    meter: Option<IAudioMeterInformation>,
    /// Time before the last pause, and since when it runs again.
    before: Duration,
    since: Option<Instant>,
}

impl Recording {
    fn start(file: &Path) -> Result<Self> {
        let from = MediaCapture::new()?;
        let s = MediaCaptureInitializationSettings::new()?;
        s.SetStreamingCaptureMode(StreamingCaptureMode::Audio)?;
        from.InitializeWithSettingsAsync(&s)?.join()?;
        let to = StorageFile::GetFileFromPathAsync(&HSTRING::from(file))?.join()?;
        from.StartRecordToStorageFileAsync(&MediaEncodingProfile::CreateM4a(AudioEncodingQuality::High)?, &to)?.join()?;
        Ok(Self { from, meter: meter().ok(), before: Duration::ZERO, since: Some(Instant::now()) })
    }
    fn at(&self) -> Duration {
        self.before + self.since.map_or(Duration::ZERO, |s| s.elapsed())
    }
    fn hold(&mut self) -> Result<()> {
        if self.since.is_some() {
            self.before = self.at();
            self.since = None;
            self.from.PauseRecordAsync(MediaCapturePauseBehavior::RetainHardwareResources)?.join()
        } else {
            self.from.ResumeRecordAsync()?.join()?;
            self.since = Some(Instant::now());
            Ok(())
        }
    }
    fn loud(&self) -> f32 {
        // SAFETY: a plain question to an object of this thread.
        let peak = self.meter.as_ref().and_then(|m| unsafe { m.GetPeakValue() }.ok()).unwrap_or(0.);
        // As the ear hears it: a voice from a metre away should be seen too.
        ((20. * peak.max(1e-4).log10() + 54.) / 54.).clamp(0., 1.)
    }
}

enum Work {
    None,
    Records(Recording),
    Plays(MediaPlayer),
}

fn play(file: &Path) -> Result<MediaPlayer> {
    let p = MediaPlayer::new()?;
    let f = StorageFile::GetFileFromPathAsync(&HSTRING::from(file))?.join()?;
    p.SetSource(&MediaSource::CreateFromStorageFile(&f)?)?;
    p.Play()?;
    Ok(p)
}

/// How long a sound file is, in seconds.
pub fn length(file: &Path) -> Option<f64> {
    let f = StorageFile::GetFileFromPathAsync(&HSTRING::from(file)).ok()?.join().ok()?;
    let d = f.Properties().ok()?.GetMusicPropertiesAsync().ok()?.join().ok()?.Duration().ok()?;
    Some(seconds(d))
}

#[expect(clippy::cast_precision_loss, reason = "seconds for people")]
const fn seconds(t: TimeSpan) -> f64 {
    t.Duration as f64 / 1e7
}

fn run(asked: &Receiver<Do>, now: &Mutex<Now>) {
    let mut work = Work::None;
    let mut looked = Instant::now();
    loop {
        let next = if matches!(work, Work::None) { asked.recv().map_err(|_| RecvTimeoutError::Disconnected) } else { asked.recv_timeout(Duration::from_millis(40)) };
        match next {
            Ok(Do::Record(file)) => {
                end(&mut work, now);
                match Recording::start(&file) {
                    Ok(r) => {
                        work = Work::Records(r);
                        begin(now, Busy::Records, file);
                    }
                    Err(_) => {
                        // The empty file made for it.
                        if file.metadata().is_ok_and(|m| m.len() == 0) {
                            let _ = std::fs::remove_file(&file);
                        }
                        lock(now).error = Some(comun::t("Nu aud niciun microfon. Verifică dacă e băgat și dacă aplicațiile au voie la el."));
                    }
                }
            }
            Ok(Do::Play(file)) => {
                end(&mut work, now);
                match play(&file) {
                    Ok(p) => {
                        work = Work::Plays(p);
                        begin(now, Busy::Plays, file);
                    }
                    Err(_) => lock(now).error = Some(comun::t("Nu pot reda fișierul ăsta.")),
                }
            }
            Ok(Do::Hold) => {
                let held = match &mut work {
                    Work::Records(r) => r.hold().map(|()| r.since.is_none()),
                    Work::Plays(p) => {
                        let runs = p.PlaybackSession().and_then(|s| s.PlaybackState()).is_ok_and(|s| s != MediaPlaybackState::Paused);
                        if runs { p.Pause() } else { p.Play() }.map(|()| runs)
                    }
                    Work::None => Ok(false),
                };
                match held {
                    Ok(h) => lock(now).held = h,
                    Err(_) => lock(now).error = Some(comun::t("Microfonul nu răspunde la pauză.")),
                }
            }
            Ok(Do::Seek(to)) => {
                if let Work::Plays(p) = &work {
                    #[expect(clippy::cast_possible_truncation, reason = "a place inside a recording")]
                    let _ = p.PlaybackSession().and_then(|s| s.SetPosition(TimeSpan { Duration: (to * 1e7) as i64 }));
                    lock(now).at = to;
                }
            }
            Ok(Do::Stop) => end(&mut work, now),
            Ok(Do::Done(tell)) => drop(tell.send(())),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return end(&mut work, now),
        }
        match &work {
            Work::None => {}
            Work::Records(r) => {
                let mut n = lock(now);
                n.at = r.at().as_secs_f64();
                if looked.elapsed() >= Duration::from_millis(70) && !n.held {
                    looked = Instant::now();
                    n.levels.push(r.loud());
                    let over = n.levels.len().saturating_sub(LEVELS);
                    n.levels.drain(..over);
                }
            }
            Work::Plays(p) => {
                let Ok(s) = p.PlaybackSession() else { continue };
                let (at, long) = (s.Position().map_or(0., seconds), s.NaturalDuration().map_or(0., seconds));
                let mut n = lock(now);
                (n.at, n.length) = (at, long);
                let over = long > 0. && at >= long - 0.03;
                drop(n);
                if over {
                    end(&mut work, now);
                }
            }
        }
    }
}

fn begin(now: &Mutex<Now>, busy: Busy, file: PathBuf) {
    // SAFETY: a plain call; Windows forgets it with the thread.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    let mut n = lock(now);
    *n = Now { busy, file, made: n.made, ..Now::default() };
}

fn end(work: &mut Work, now: &Mutex<Now>) {
    let mut made = 0;
    match std::mem::replace(work, Work::None) {
        Work::None => return,
        Work::Records(r) => {
            let saved = r.from.StopRecordAsync().and_then(|a| a.join());
            let _ = r.from.Close();
            if saved.is_err() {
                lock(now).error = Some(comun::t("Înregistrarea nu s-a putut încheia cum trebuie."));
            }
            made = 1;
        }
        Work::Plays(p) => {
            let _ = p.Pause();
            let _ = p.Close();
        }
    }
    // SAFETY: as in `begin`.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    let mut n = lock(now);
    *n = Now { made: n.made + made, error: n.error, ..Now::default() };
}
