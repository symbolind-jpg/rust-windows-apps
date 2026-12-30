//! Films a part of the screen: Windows hands over each picture of the screen as a texture, the
//! graphics card cuts and packs it, and the sound the computer makes goes beside it.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use smooth_platform::util;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{Error, HSTRING, Interface, Result, factory};

use crate::screen::Area;

const RATE: u32 = 60;
/// Of the sound, a second and both ears.
const HZ: i64 = 48_000;
/// Sound is written this much later than it is heard, so nothing still on its way is missed.
const LATE: i64 = HZ / 8;
/// The packers of some graphics cards take nothing smaller.
const LEAST: (i32, i32) = (192, 128);

/// What to film: a part of one monitor, in its own pixels.
#[derive(Clone)]
pub struct What {
    pub monitor: u64,
    pub size: (i32, i32),
    pub area: Area,
    pub sound: bool,
    pub voice: bool,
}

enum Do {
    Hold,
    Stop,
}

#[derive(Clone, Default)]
pub struct Now {
    /// Seconds filmed.
    pub at: f64,
    pub held: bool,
    /// The film is whole (`true`), or could not be made.
    pub done: Option<bool>,
}

pub struct Film {
    ask: Sender<Do>,
    now: Arc<Mutex<Now>>,
    pub file: PathBuf,
}

impl Film {
    pub fn start(what: What, file: PathBuf) -> Self {
        let (ask, asked) = channel();
        let now = Arc::new(Mutex::new(Now::default()));
        let (theirs, to) = (Arc::clone(&now), file.clone());
        util::thread("film", move || {
            let made = run(&what, &to, &asked, &theirs);
            #[cfg(feature = "proba")]
            if let Err(e) = &made {
                eprintln!("film: {e:?}");
            }
            if made.is_err() {
                // Half a film cannot be opened by anything.
                let _ = std::fs::remove_file(&to);
            }
            theirs.lock().unwrap_or_else(PoisonError::into_inner).done = Some(made.is_ok());
        });
        Self { ask, now, file }
    }
    pub fn hold(&self) {
        let _ = self.ask.send(Do::Hold);
    }
    pub fn stop(&self) {
        let _ = self.ask.send(Do::Stop);
    }
    pub fn now(&self) -> Now {
        self.now.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// An area the packer takes: even sides, not too small, inside the monitor.
fn fit(a: Area, (w, h): (i32, i32)) -> Area {
    let side = |from: i32, to: i32, least: i32, all: i32| {
        let long = (to - from).max(least).min(all) & !1;
        let from = from.min(all - long).max(0);
        (from, from + long)
    };
    let ((l, r), (t, b)) = (side(a.l, a.r, LEAST.0, w), side(a.t, a.b, LEAST.1, h));
    Area { l, t, r, b }
}

/// Windows' own steady clock, in tenths of a microsecond: the one sound is stamped with.
fn clock() -> i64 {
    let (mut t, mut f) = (0, 1);
    // SAFETY: both write one number.
    unsafe {
        let _ = QueryPerformanceCounter(&raw mut t);
        let _ = QueryPerformanceFrequency(&raw mut f);
    }
    (i128::from(t) * 10_000_000 / i128::from(f.max(1))) as i64
}

/// Sound from one place, laid where it belongs in the film.
struct Ear {
    client: IAudioClient,
    from: IAudioCaptureClient,
    line: Line,
}

/// Samples waiting to be written; the first one belongs at `base`.
#[derive(Default)]
struct Line {
    base: i64,
    wait: VecDeque<[i16; 2]>,
}

impl Line {
    /// Puts sound at its place. A small slip of the clock is not heard as a gap.
    fn lay(&mut self, at: i64, sound: &[[i16; 2]]) {
        let end = self.base + self.wait.len() as i64;
        let at = if !self.wait.is_empty() && (at - end).abs() < HZ / 40 { end } else { at };
        // What is already written cannot be changed.
        let skip = usize::try_from(end - at).unwrap_or(0).min(sound.len());
        let gap = usize::try_from(at - end).unwrap_or(0).min(10 * HZ as usize);
        self.wait.extend(std::iter::repeat_n([0; 2], gap));
        self.wait.extend(&sound[skip..]);
    }
    fn take(&mut self) -> [i16; 2] {
        self.base += 1;
        self.wait.pop_front().unwrap_or_default()
    }
}

impl Ear {
    /// `loopback`: what the speakers play; else the microphone.
    fn open(loopback: bool) -> Result<Self> {
        let f = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: HZ as u32, nAvgBytesPerSec: HZ as u32 * 4, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
        let how = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY | if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
        // SAFETY: COM runs on this thread and the format outlives the call.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let client: IAudioClient = all.GetDefaultAudioEndpoint(if loopback { eRender } else { eCapture }, eConsole)?.Activate(CLSCTX_ALL, None)?;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, how, 5_000_000, 0, &raw const f, None)?;
            let from = client.GetService()?;
            client.Start()?;
            Ok(Self { client, from, line: Line::default() })
        }
    }
    /// Everything heard since the last time. `zero`: when the film began; nothing is kept while
    /// it is held.
    fn listen(&mut self, zero: i64, held: bool) -> Result<()> {
        // SAFETY: the buffer is read only between getting it and giving it back.
        unsafe {
            while self.from.GetNextPacketSize()? > 0 {
                let (mut data, mut n, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0u64);
                self.from.GetBuffer(&raw mut data, &raw mut n, &raw mut flags, None, Some(&raw mut at))?;
                if !held && n > 0 && !data.is_null() {
                    let place = (at as i64 - zero) * HZ / 10_000_000;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                        self.line.lay(place, &vec![[0; 2]; n as usize]);
                    } else {
                        self.line.lay(place, std::slice::from_raw_parts(data.cast::<[i16; 2]>(), n as usize));
                    }
                }
                self.from.ReleaseBuffer(n)?;
            }
        }
        Ok(())
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        // SAFETY: a plain call on our own client.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Two numbers in one, as Media Foundation keeps sizes and rates.
const fn pair(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

struct Card {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    manager: IMFDXGIDeviceManager,
}

impl Card {
    fn open() -> Result<Self> {
        let (mut device, mut context) = (None, None);
        // SAFETY: every out pointer is a local; the manager is given the device it was made for.
        unsafe {
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT, None, D3D11_SDK_VERSION, Some(&raw mut device), None, Some(&raw mut context))?;
            let (device, context) = (device.ok_or(E_FAIL)?, context.ok_or(E_FAIL)?);
            let _ = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager)?;
            let manager = manager.ok_or(E_FAIL)?;
            manager.ResetDevice(&device, token)?;
            Ok(Self { device, context, manager })
        }
    }
    fn texture(&self, w: u32, h: u32) -> Result<ID3D11Texture2D> {
        let d = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, ..Default::default() };
        let mut t = None;
        // SAFETY: the description outlives the call.
        unsafe { self.device.CreateTexture2D(&raw const d, None, Some(&raw mut t))? };
        t.ok_or_else(|| Error::from(E_FAIL))
    }
}

/// The file being written, and the pictures the packer gives back once it is done with them.
struct Tape {
    to: IMFSinkWriter,
    pictures: IMFVideoSampleAllocatorEx,
    video: u32,
    audio: Option<u32>,
}

impl Tape {
    fn open(card: &Card, w: u32, h: u32, sound: bool, file: &Path) -> Result<Self> {
        // SAFETY: Media Foundation runs; every object used here was made here.
        unsafe {
            let with = |n| -> Result<IMFAttributes> {
                let mut a = None;
                MFCreateAttributes(&raw mut a, n)?;
                a.ok_or_else(|| Error::from(E_FAIL))
            };
            let how = with(4)?;
            how.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &card.manager)?;
            how.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            how.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            how.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            let to = MFCreateSinkWriterFromURL(&HSTRING::from(file), None, &how)?;

            let picture = |kind| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, kind)?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pair(RATE, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                Ok(t)
            };
            let out = picture(&MFVideoFormat_H264)?;
            // Enough for letters to stay sharp; a still screen takes far less than this.
            let bits = (u64::from(w) * u64::from(h) * 5).clamp(2_000_000, 40_000_000) as u32;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bits)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            // The colours of ordinary films, said out loud, so every player shows the same ones.
            out.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            out.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            out.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            out.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            let video = to.AddStream(&out)?;
            // The same layout as the screen's pictures: between others a copy silently does nothing.
            let raw = picture(&MFVideoFormat_ARGB32)?;
            let pack = with(3)?;
            pack.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32)?;
            pack.SetUINT32(&CODECAPI_AVEncCommonMeanBitRate, bits)?;
            pack.SetUINT32(&CODECAPI_AVEncMPVGOPSize, RATE * 2)?;
            // A card that does not know one of these still films, its own way.
            to.SetInputMediaType(video, &raw, &pack).or_else(|_| to.SetInputMediaType(video, &raw, None))?;

            let audio = if sound {
                let heard = |kind| -> Result<IMFMediaType> {
                    let t = MFCreateMediaType()?;
                    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    t.SetGUID(&MF_MT_SUBTYPE, kind)?;
                    t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                    t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, HZ as u32)?;
                    t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                    Ok(t)
                };
                let out = heard(&MFAudioFormat_AAC)?;
                out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)?;
                let i = to.AddStream(&out)?;
                let raw = heard(&MFAudioFormat_PCM)?;
                raw.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                raw.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, HZ as u32 * 4)?;
                to.SetInputMediaType(i, &raw, None)?;
                Some(i)
            } else {
                None
            };

            let mut p = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &raw mut p)?;
            let pictures = IMFVideoSampleAllocatorEx::from_raw(p);
            pictures.SetDirectXManager(&card.manager)?;
            let kept = with(2)?;
            kept.SetUINT32(&MF_SA_D3D11_BINDFLAGS, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32)?;
            kept.SetUINT32(&MF_SA_D3D11_USAGE, D3D11_USAGE_DEFAULT.0 as u32)?;
            pictures.InitializeSampleAllocatorEx(4, 16, &kept, &raw)?;
            to.BeginWriting()?;
            Ok(Self { to, pictures, video, audio })
        }
    }

    /// One picture, at its place in the film. `false`: the card is behind, so this one is left out.
    fn show(&self, card: &Card, from: &ID3D11Texture2D, at: i64) -> Result<bool> {
        // SAFETY: a sample of our own, filled before it is handed over.
        unsafe {
            let s = match self.pictures.AllocateSample() {
                Ok(s) => s,
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(false),
                Err(e) => return Err(e),
            };
            let b = s.GetBufferByIndex(0)?;
            let mut p = std::ptr::null_mut();
            b.cast::<IMFDXGIBuffer>()?.GetResource(&ID3D11Texture2D::IID, &raw mut p)?;
            let to = ID3D11Texture2D::from_raw(p);
            card.context.CopyResource(&to, from);
            b.SetCurrentLength(b.GetMaxLength()?)?;
            s.SetSampleTime(at)?;
            s.SetSampleDuration(10_000_000 / i64::from(RATE))?;
            self.to.WriteSample(self.video, &s)?;
        }
        Ok(true)
    }

    fn say(&self, sound: &[[i16; 2]], at: i64) -> Result<()> {
        let Some(audio) = self.audio.filter(|_| !sound.is_empty()) else { return Ok(()) };
        // SAFETY: the buffer is as long as what is copied into it.
        unsafe {
            let long = size_of_val(sound) as u32;
            let b = MFCreateMemoryBuffer(long)?;
            let mut to = std::ptr::null_mut();
            b.Lock(&raw mut to, None, None)?;
            std::ptr::copy_nonoverlapping(sound.as_ptr().cast::<u8>(), to, long as usize);
            b.Unlock()?;
            b.SetCurrentLength(long)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&b)?;
            s.SetSampleTime(at * 10_000_000 / HZ)?;
            s.SetSampleDuration(sound.len() as i64 * 10_000_000 / HZ)?;
            self.to.WriteSample(audio, &s)
        }
    }
}

/// Media Foundation, until dropped.
struct Media;
impl Media {
    fn start() -> Result<Self> {
        // SAFETY: a plain call, paired with the one in `drop`.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
        Ok(Self)
    }
}
impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe {
            let _ = MFShutdown();
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

/// The screen, picture by picture.
struct Eye {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
}
impl Eye {
    fn open(card: &Card, monitor: u64) -> Result<Self> {
        // SAFETY: the monitor's number came from Windows; the device is ours.
        let (device, item): (IDirect3DDevice, GraphicsCaptureItem) = unsafe {
            let d = CreateDirect3D11DeviceFromDXGIDevice(&card.device.cast::<IDXGIDevice>()?)?.cast()?;
            (d, factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForMonitor(HMONITOR(monitor as *mut _))?)
        };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, item.Size()?)?;
        let session = pool.CreateCaptureSession(&item)?;
        // Older Windows always draws its yellow line.
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture()?;
        Ok(Self { pool, session })
    }
    /// The newest picture, cut into `to`. `false`: nothing moved on the screen.
    fn look(&self, card: &Card, a: Area, to: &ID3D11Texture2D) -> Result<bool> {
        let mut last = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            if let Some(old) = last.replace(f) {
                old.Close()?;
            }
        }
        let Some(f) = last else { return Ok(false) };
        // SAFETY: the box lies inside the monitor; the picture lives until the frame is closed.
        unsafe {
            let t: ID3D11Texture2D = f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            let part = D3D11_BOX { left: a.l as u32, top: a.t as u32, front: 0, right: a.r as u32, bottom: a.b as u32, back: 1 };
            card.context.CopySubresourceRegion(to, 0, 0, 0, 0, &t, 0, Some(&raw const part));
        }
        f.Close()?;
        Ok(true)
    }
}
impl Drop for Eye {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn run(what: &What, file: &Path, asked: &Receiver<Do>, now: &Mutex<Now>) -> Result<()> {
    let _media = Media::start()?;
    // SAFETY: a plain call: the screen stays on while it is filmed.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
    let a = fit(what.area, what.size);
    let (w, h) = (a.w() as u32, a.h() as u32);
    let card = Card::open()?;
    // A computer without speakers or microphone still films.
    let mut ears: Vec<Ear> = [(what.sound, true), (what.voice, false)].into_iter().filter(|e| e.0).filter_map(|e| Ear::open(e.1).ok()).collect();
    let last = card.texture(w, h)?;
    let eye = Eye::open(&card, what.monitor)?;
    let tape = Tape::open(&card, w, h, !ears.is_empty(), file)?;
    #[cfg(feature = "proba")]
    packer(&tape);
    // The first picture may take a moment.
    for _ in 0..200 {
        if eye.look(&card, a, &last)? {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    // The packer takes its time with the first two; the film begins once it runs.
    let two = [0, 1].map(|i| i * 10_000_000 / i64::from(RATE));
    for at in two {
        tape.show(&card, &last, at)?;
    }
    let mut zero = clock() - two[1];
    let mut held: Option<i64> = None;
    let (mut frame, mut written) = (2i64, 0i64);
    let mut stop = false;
    while !stop {
        match asked.try_recv() {
            Ok(Do::Hold) => match held.take() {
                // The film goes on from where it stopped.
                Some(since) => zero += clock() - since,
                None => held = Some(clock()),
            },
            Ok(Do::Stop) | Err(TryRecvError::Disconnected) => stop = true,
            Err(TryRecvError::Empty) => {}
        }
        let t = held.unwrap_or_else(clock) - zero;
        for e in &mut ears {
            // One that was pulled out goes quiet; the film goes on.
            let _ = e.listen(zero, held.is_some());
        }
        eye.look(&card, a, &last)?;
        let due = t * i64::from(RATE) / 10_000_000;
        if due >= frame && held.is_none() {
            tape.show(&card, &last, due * 10_000_000 / i64::from(RATE))?;
            frame = due + 1;
        }
        let until = t * HZ / 10_000_000 - if stop || held.is_some() { 0 } else { LATE };
        if until - written >= HZ / 50 || (stop && until > written) {
            let sound: Vec<[i16; 2]> = (written..until)
                .map(|_| {
                    let mut both = [0i32; 2];
                    for e in &mut ears {
                        let s = e.line.take();
                        both = [both[0] + i32::from(s[0]), both[1] + i32::from(s[1])];
                    }
                    both.map(|v| v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16)
                })
                .collect();
            tape.say(&sound, written)?;
            written = until;
        }
        {
            let mut n = now.lock().unwrap_or_else(PoisonError::into_inner);
            (n.at, n.held) = (t as f64 / 1e7, held.is_some());
        }
        // Until the next picture is due; Windows' sleep is good to about a millisecond or two.
        let next = zero + frame * 10_000_000 / i64::from(RATE);
        let wait = if held.is_some() { 100_000 } else { next - clock() };
        if wait > 0 {
            std::thread::sleep(Duration::from_micros(wait.min(100_000) as u64 / 10));
        }
    }
    drop(eye);
    // SAFETY: every stream was written; the file is whole after this.
    unsafe { tape.to.Finalize() }
}

/// Films a corner of the first screen for two seconds, without any window.
#[cfg(feature = "proba")]
pub fn trial(file: &str) {
    let s = crate::screen::all().swap_remove(0);
    let size = (s.at.w(), s.at.h());
    let area = std::env::var("PROBA_TOT").map_or(Area { l: 200, t: 200, r: 800, b: 600 }, |_| Area { l: 0, t: 0, r: size.0, b: size.1 });
    let t = std::time::Instant::now();
    let f = Film::start(What { monitor: s.id, size, area, sound: std::env::var_os("PROBA_MUT").is_none(), voice: false }, file.into());
    while f.now().at < 2. && f.now().done.is_none() {
        std::thread::sleep(Duration::from_millis(5));
    }
    if std::env::var_os("PROBA_PAUZA").is_some() {
        f.hold();
        std::thread::sleep(Duration::from_secs(1));
        eprintln!("held {} at {:.2}", f.now().held, f.now().at);
        f.hold();
        std::thread::sleep(Duration::from_secs(1));
    }
    f.stop();
    while f.now().done.is_none() {
        std::thread::sleep(Duration::from_millis(5));
    }
    eprintln!("done {:?} after {:?}", f.now().done, t.elapsed());
}

/// Says which part of the computer packs the film.
#[cfg(feature = "proba")]
fn packer(tape: &Tape) {
    // SAFETY: questions to objects of our own.
    unsafe {
        let Ok(ex) = tape.to.cast::<IMFSinkWriterEx>() else { return };
        for i in 0.. {
            let mut t = None;
            if ex.GetTransformForStream(tape.video, i, None, &raw mut t).is_err() {
                return;
            }
            let Some(t) = t else { return };
            let (mut b, mut n) = (windows::core::PWSTR::null(), 0);
            let name = t.GetAttributes().and_then(|a| a.GetAllocatedString(&MFT_ENUM_HARDWARE_URL_Attribute, &raw mut b, &raw mut n)).map(|()| util::take(b));
            eprintln!("packer {i}: {name:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_filmed_is_even_and_on_the_screen() {
        let all = (2560, 1440);
        assert_eq!(fit(Area { l: 11, t: 21, r: 812, b: 622 }, all), Area { l: 11, t: 21, r: 811, b: 621 });
        assert_eq!(fit(Area { l: 2550, t: 1430, r: 2560, b: 1440 }, all), Area { l: 2368, t: 1312, r: 2560, b: 1440 });
        assert_eq!(fit(Area { l: 0, t: 0, r: 1367, b: 769 }, (1367, 769)), Area { l: 0, t: 0, r: 1366, b: 768 });
    }

    #[test]
    fn sound_lands_where_it_was_heard() {
        let mut l = Line::default();
        l.lay(3, &[[1, 1], [2, 2]]);
        assert_eq!((0..6).map(|_| l.take()[0]).collect::<Vec<_>>(), [0, 0, 0, 1, 2, 0]);
        // Too late for its place: only what is still ahead is heard.
        l.lay(4, &[[7, 7], [8, 8], [9, 9]]);
        assert_eq!((l.take()[0], l.take()[0]), (9, 0));
        // A slip of a few samples is closed up.
        l.lay(8, &[[1, 1]]);
        l.lay(11, &[[2, 2]]);
        assert_eq!((l.take()[0], l.take()[0]), (1, 2));
    }
}
