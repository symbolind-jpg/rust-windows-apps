//! Plays a film or a song: Windows' media engine decodes it on the graphics card and hands each
//! frame to the window through textures both can read. From Arke (`arke-platform`, `video.rs`),
//! where it runs in a process of its own; here the whole program is that process.

use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_CLOSE_SOURCE, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HMODULE,
    E_NOTIMPL, LUID, RECT,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_CAPS, D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_ROTATION_90,
    D3D11_VIDEO_PROCESSOR_ROTATION_180, D3D11_VIDEO_PROCESSOR_ROTATION_270,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11VideoContext,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX,
    D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::System::Variant::{VT_CLSID, VT_LPWSTR};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIAdapter,
    IDXGIDevice, IDXGIFactory4, IDXGIKeyedMutex, IDXGIResource1,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFDXGIDeviceManager, IMFMediaEngine,
    IMFMediaEngineClassFactory, IMFMediaEngineEx, IMFMediaEngineNotify, MF_MEDIA_ENGINE_CALLBACK,
    MF_MT_MAJOR_TYPE, MF_SD_LANGUAGE, MF_SD_STREAM_NAME, MFMediaType_Audio,
    MF_MEDIA_ENGINE_DXGI_MANAGER, MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR,
    MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_EVENT_PAUSE,
    MF_MEDIA_ENGINE_EVENT_PLAYING, MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION, MFARGB,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateMFByteStreamOnStream, MFSTARTUP_FULL, MFShutdown, MFStartup,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE};
use windows::core::{BSTR, Interface, PCWSTR};

/// Textures in the ring: one Arke draws, one being written, one spare, so the host never waits
/// for Arke's frame and Arke never waits for a frame being written.
pub const RING: usize = 3;
/// Longest the metadata may take to load before the file counts as unplayable.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest the host waits for Arke to finish drawing a texture before it skips a frame.
const WRITE_WAIT_MS: u32 = 100;

/// What [`Player::open`] needs to know.
pub struct OpenRequest<'a> {
    /// The video file.
    pub path: &'a Path,
    /// The adapter Arke renders with (`LUID::HighPart` in the upper 32 bits); the textures must be
    /// made on it for Arke to open them.
    pub adapter_luid: u64,
    /// Arke's process, which the textures' handles are duplicated into.
    pub arke_pid: u32,
    /// Frames are scaled down to fit this (device pixels, the screen's size), never up.
    pub max_width: u32,
    /// See `max_width`.
    pub max_height: u32,
    /// What to read differently from the file; nothing, usually.
    pub changes: crate::veiled::Changes,
}

/// A video opened and ready to play.
#[derive(Clone, Debug, PartialEq)]
pub struct Opened {
    /// The textures' size: the picture's display size (its pixel aspect ratio applied), fitted
    /// within the request's maximum. 0 (with `height` and no handles) for an audio file.
    pub width: u32,
    /// See `width`.
    pub height: u32,
    /// Length in seconds; `None` when unknown (a live or broken stream).
    pub duration: Option<f64>,
    /// Whether it has a sound track.
    pub has_audio: bool,
    /// The ring's textures, as NT handles valid in Arke's process ([`RING`] of them).
    pub handles: Vec<u64>,
    /// Its sound tracks.
    pub sounds: Vec<Sound>,
    /// The LUID of the adapter the device was made on, as read back from the device (the same
    /// encoding as the request's), so a log line shows whether it is Arke's.
    pub adapter_luid: u64,
}

/// A sound track, as the engine numbers its streams.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sound {
    /// The stream's number.
    pub stream: u32,
    /// `en`, or empty.
    pub language: String,
    /// What the file calls it, or empty.
    pub name: String,
    /// Whether it is the one heard.
    pub on: bool,
}

/// Something the engine reports between ticks.
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    /// Playback started (or went on after a seek or a stall).
    Playing,
    /// Playback paused.
    Paused,
    /// Playback reached the end.
    Ended,
    /// The picture changed size mid-stream: the ring was made again at the new size, with new
    /// handles in Arke's process (the old ones are Arke's to close).
    Resized {
        /// The new textures' size.
        width: u32,
        /// See `width`.
        height: u32,
        /// The new ring's handles.
        handles: Vec<u64>,
    },
    /// Playback failed (a decoder error mid-stream, the device gone, the textures couldn't be
    /// made again at a new size).
    Error(String),
}

/// Why a video can't be played here.
#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    /// No device on Arke's adapter, or the textures can't be shared with Arke.
    #[error("can't share frames with Arke's adapter: {0}")]
    Adapter(String),
    /// The file can't be read or decoded (no codec, damaged), or took too long to open.
    #[error("can't play the file: {0}")]
    Media(String),
}

/// COM for this thread as a multithreaded apartment, as the media engine expects.
struct Mta;

impl Mta {
    fn init() -> Result<Self, VideoError> {
        // SAFETY: initializes COM on this thread; Drop pairs it with CoUninitialize.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        hr.ok()
            .map_err(|e| VideoError::Media(format!("COM: {e}")))?;
        Ok(Self)
    }
}

impl Drop for Mta {
    fn drop(&mut self) {
        // SAFETY: pairs with the successful CoInitializeEx in init.
        unsafe { CoUninitialize() };
    }
}

/// Media Foundation started, until dropped.
struct MediaFoundation;

impl MediaFoundation {
    fn start() -> Result<Self, VideoError> {
        // SAFETY: plain startup call; Drop pairs it with MFShutdown.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
            .map_err(|e| VideoError::Media(format!("Media Foundation: {e}")))?;
        Ok(Self)
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: pairs with the successful MFStartup in start.
        if let Err(err) = unsafe { MFShutdown() } {
            log::debug!("MFShutdown: {err}");
        }
    }
}

/// The media engine's notifications, passed on to the thread that owns the player. Code
/// generated by `#[implement]` trips two pedantic lints, so they are allowed for this module.
#[allow(
    clippy::ref_as_ptr,
    clippy::inline_always,
    reason = "code generated by #[implement]"
)]
mod notify {
    use windows::Win32::Media::MediaFoundation::{IMFMediaEngineNotify, IMFMediaEngineNotify_Impl};

    #[windows::core::implement(IMFMediaEngineNotify)]
    pub(super) struct Notify {
        pub(super) events: flume::Sender<u32>,
    }

    impl IMFMediaEngineNotify_Impl for Notify_Impl {
        fn EventNotify(
            &self,
            event: u32,
            _param1: usize,
            _param2: u32,
        ) -> windows::core::Result<()> {
            // The player may be gone already; nothing waits for the event then.
            let _ = self.events.send(event);
            Ok(())
        }
    }
}

/// One texture of the ring.
struct Slot {
    texture: ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
}

/// A video being played in this process. Dropping it stops playback and releases everything.
pub struct Player {
    engine: IMFMediaEngine,
    /// What the sound goes through on its way out.
    wish: std::sync::Arc<crate::sound::Wish>,
    events: flume::Receiver<u32>,
    ring: Vec<Slot>,
    next: usize,
    width: u32,
    height: u32,
    /// The picture's size as the engine decodes it, to notice a change mid-stream.
    native: (u32, u32),
    /// Where new textures go when the picture changes size, and how large they may be.
    arke_pid: u32,
    max: (u32, u32),
    /// Events found while ticking (a size change), handed out with the engine's own.
    pending: Vec<PlayerEvent>,
    /// How far the picture is turned, in degrees to the right, and what turns it.
    turned: u16,
    turner: Option<Turner>,
    /// The texture written last, and whether the same picture has to be written again.
    last: Option<usize>,
    again: bool,
    /// Whether a failed frame copy was logged already (once per video, not once per frame).
    copy_failure_logged: bool,
    // Kept alive while the engine uses them, dropped after it in this order.
    device: ID3D11Device,
    _manager: IMFDXGIDeviceManager,
    _mf: MediaFoundation,
    _com: Mta,
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: the engine is valid; nothing uses it after this.
        if let Err(err) = unsafe { self.engine.Shutdown() } {
            log::debug!("media engine shutdown: {err}");
        }
    }
}

impl Player {
    /// Opens the file and makes the shared textures; waits until the engine knows the picture's
    /// size (or gives up after [`OPEN_TIMEOUT`]). Playback starts paused, on the first frame.
    pub fn open(request: &OpenRequest<'_>) -> Result<(Self, Opened), VideoError> {
        let com = Mta::init()?;
        let mf = MediaFoundation::start()?;
        let (device, adapter_luid) = device_on(request.adapter_luid)?;

        let mut token = 0u32;
        let mut manager: Option<IMFDXGIDeviceManager> = None;
        // SAFETY: both out pointers are valid locals.
        unsafe { MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager) }
            .map_err(media("DXGI device manager"))?;
        let manager = manager.ok_or_else(|| VideoError::Media("no DXGI device manager".into()))?;
        // SAFETY: hands the device to the manager made above with its token.
        unsafe { manager.ResetDevice(&device, token) }.map_err(media("DXGI device manager"))?;

        let (sender, events) = flume::unbounded();
        let notify: IMFMediaEngineNotify = notify::Notify { events: sender }.into();
        let mut attributes: Option<IMFAttributes> = None;
        // SAFETY: the out pointer is a valid local.
        unsafe { MFCreateAttributes(&raw mut attributes, 3) }.map_err(media("attributes"))?;
        let attributes = attributes.ok_or_else(|| VideoError::Media("no attributes".into()))?;
        // SAFETY: the GUID is a constant; the manager outlives the call (the store keeps a
        // reference).
        unsafe { attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager) }
            .map_err(media("attributes"))?;
        // SAFETY: as above, for the callback.
        unsafe { attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify) }
            .map_err(media("attributes"))?;
        // SAFETY: as above, for a plain value.
        unsafe {
            attributes.SetUINT32(
                &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
            )
        }
        .map_err(media("attributes"))?;
        // SAFETY: creates the system's class factory in this (COM-initialized) thread.
        let factory: IMFMediaEngineClassFactory = unsafe {
            CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)
        }
        .map_err(media("media engine"))?;
        // SAFETY: the attributes made above; no flags (frame-server mode: no window is given).
        let engine =
            unsafe { factory.CreateInstance(0, &attributes) }.map_err(media("media engine"))?;
        // SAFETY: plain property setter on the engine.
        unsafe { engine.SetAutoPlay(false) }.map_err(media("media engine"))?;
        // Sound on at full volume until Arke says otherwise, whatever the engine's defaults.
        // SAFETY: plain property setter on the engine.
        unsafe { engine.SetMuted(false) }.map_err(media("media engine"))?;
        // SAFETY: as above.
        unsafe { engine.SetVolume(1.) }.map_err(media("media engine"))?;
        // Without it the film plays all the same, only never louder than the file.
        let wish = std::sync::Arc::new(crate::sound::Wish::default());
        // SAFETY: the engine keeps the effect as long as it needs it.
        if let Err(err) = engine.cast::<IMFMediaEngineEx>().and_then(|e| unsafe { e.InsertAudioEffect(&crate::sound::effect(std::sync::Arc::clone(&wish)), true) }) {
            log::info!("video: sound effect: {err}");
        }
        let source = BSTR::from(request.path.as_os_str().to_string_lossy().as_ref());
        if request.changes.is_empty() {
            // SAFETY: the engine copies the string; setting the source starts loading it.
            unsafe { engine.SetSource(&source) }.map_err(media("source"))?;
        } else {
            let stream = crate::veiled::open(request.path, request.changes.clone())
                .map_err(|e| VideoError::Media(e.to_string()))?;
            // SAFETY: as above; the engine keeps the stream as long as it reads from it.
            unsafe {
                let stream = MFCreateMFByteStreamOnStream(&stream).map_err(media("stream"))?;
                engine
                    .cast::<IMFMediaEngineEx>()
                    .and_then(|e| e.SetSourceFromByteStream(&stream, &source))
                    .map_err(media("source"))?;
            }
        }

        let mut player = Self {
            engine,
            wish,
            events,
            ring: Vec::new(),
            next: 0,
            width: 0,
            height: 0,
            native: (0, 0),
            arke_pid: request.arke_pid,
            max: (request.max_width, request.max_height),
            pending: Vec::new(),
            turned: 0,
            turner: None,
            last: None,
            again: false,
            copy_failure_logged: false,
            device,
            _manager: manager,
            _mf: mf,
            _com: com,
        };
        // A failed open names the file's size and how long it took, to tell a slow read (a big
        // file on a slow or scanned disk) from a codec the engine doesn't have (#1383).
        let began = Instant::now();
        player.wait_for_metadata().map_err(|err| match err {
            VideoError::Media(text) => {
                let bytes = std::fs::metadata(request.path).map_or(0, |m| m.len());
                VideoError::Media(format!(
                    "{text} (file {bytes} bytes, after {} ms)",
                    began.elapsed().as_millis()
                ))
            }
            other @ VideoError::Adapter(_) => other,
        })?;
        // SAFETY: plain getters on the engine.
        let duration = unsafe { player.engine.GetDuration() };
        // SAFETY: as above.
        let has_audio = unsafe { player.engine.HasAudio() }.as_bool();
        // An audio file has no picture: the engine reports no size (or fails to). It plays all the
        // same, with no textures; the sizes in the answer are 0 to tell Arke so.
        player.native = player.native_size().unwrap_or((0, 0));
        let (width, height, handles) = if has_audio && player.native == (0, 0) {
            (0, 0, Vec::new())
        } else {
            let (width, height) = player.display_size()?;
            player.width = width;
            player.height = height;
            (width, height, player.make_ring()?)
        };
        let opened = Opened {
            width,
            height,
            duration: (duration.is_finite() && duration > 0.).then_some(duration),
            has_audio,
            handles,
            sounds: player.sounds(),
            adapter_luid,
        };
        Ok((player, opened))
    }

    /// Waits for the engine to know the picture's size, or to fail.
    fn wait_for_metadata(&self) -> Result<(), VideoError> {
        let deadline = Instant::now() + OPEN_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(event) if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32 => {
                    return Ok(());
                }
                Ok(event) if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 => {
                    return Err(VideoError::Media(self.error_text()));
                }
                Ok(_) => {}
                Err(_) => return Err(VideoError::Media("timed out loading".into())),
            }
        }
    }

    /// The engine's last error, as a line for the log.
    fn error_text(&self) -> String {
        // SAFETY: plain getter on the engine.
        let Ok(error) = (unsafe { self.engine.GetError() }) else {
            return "unknown error".into();
        };
        // SAFETY: plain getter on the error object.
        let code = unsafe { error.GetErrorCode() };
        // SAFETY: as above; the extended code comes back as the call's result.
        let extended = unsafe { error.GetExtendedErrorCode() };
        format!(
            "media engine error {code} ({})",
            extended
                .err()
                .map_or_else(|| "no detail".into(), |e| e.to_string())
        )
    }

    /// The picture's size as the engine decodes it.
    fn native_size(&self) -> Result<(u32, u32), VideoError> {
        let (mut width, mut height) = (0u32, 0u32);
        // SAFETY: both out pointers are valid locals.
        unsafe {
            self.engine
                .GetNativeVideoSize(Some(&raw mut width), Some(&raw mut height))
        }
        .map_err(|e| VideoError::Media(format!("video size: {e}")))?;
        Ok((width, height))
    }

    /// The picture's display size fitted within the maximum (never scaled up), or why there's
    /// no picture.
    fn display_size(&self) -> Result<(u32, u32), VideoError> {
        let (width, height) = self.native;
        let (mut horizontal, mut vertical) = (0u32, 0u32);
        // SAFETY: as above.
        let aspect = unsafe {
            self.engine
                .GetVideoAspectRatio(Some(&raw mut horizontal), Some(&raw mut vertical))
        };
        let aspect = aspect
            .ok()
            .filter(|()| horizontal > 0 && vertical > 0)
            .map(|()| (horizontal, vertical));
        display_size((width, height), aspect, self.max)
            .ok_or_else(|| VideoError::Media("no picture".into()))
    }

    /// The ring of shared textures at the current size, their handles duplicated into Arke's
    /// process; replaces the ring there was.
    fn make_ring(&mut self) -> Result<Vec<u64>, VideoError> {
        self.ring.clear();
        self.next = 0;
        self.last = None;
        self.turner = None;
        let (wide, high) = self.shown();
        let arke_pid = self.arke_pid;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: wide,
            Height: high,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            // The media engine renders into it; Arke samples it.
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0
                | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0) as u32,
        };
        // SAFETY: opens Arke's process (the same user's) only to duplicate handles into it.
        let arke = unsafe { OpenProcess(PROCESS_DUP_HANDLE, false, arke_pid) }
            .map_err(adapter("Arke's process"))?;
        let arke = OwnedHandle(arke);
        let mut handles = Vec::with_capacity(RING);
        let made = (0..RING).try_for_each(|_| {
            let mut texture: Option<ID3D11Texture2D> = None;
            // SAFETY: desc and the out pointer are valid locals.
            unsafe {
                self.device
                    .CreateTexture2D(&raw const desc, None, Some(&raw mut texture))
            }
            .map_err(adapter("texture"))?;
            let texture = texture.ok_or_else(|| VideoError::Adapter("no texture".into()))?;
            let mutex: IDXGIKeyedMutex = texture.cast().map_err(adapter("keyed mutex"))?;
            let resource: IDXGIResource1 = texture.cast().map_err(adapter("shared texture"))?;
            // SAFETY: an unnamed handle with default security, for the texture made above.
            let local = unsafe {
                resource.CreateSharedHandle(
                    None,
                    DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0,
                    PCWSTR::null(),
                )
            }
            .map_err(adapter("shared handle"))?;
            let local = OwnedHandle(local);
            let mut remote = HANDLE::default();
            // SAFETY: a pseudo handle to this process, always valid.
            let this = unsafe { GetCurrentProcess() };
            // SAFETY: both process handles and the source handle are valid; the out pointer is a
            // valid local.
            unsafe {
                DuplicateHandle(
                    this,
                    local.0,
                    arke.0,
                    &raw mut remote,
                    0,
                    false,
                    DUPLICATE_SAME_ACCESS,
                )
            }
            .map_err(adapter("handing the texture to Arke"))?;
            handles.push(remote.0 as usize as u64);
            self.ring.push(Slot { texture, mutex });
            Ok(())
        });
        if let Err(err) = made {
            // The handles already in Arke's process would leak there: close them from here.
            for &handle in &handles {
                // SAFETY: closes a handle this function duplicated into Arke's process.
                let closed = unsafe {
                    DuplicateHandle(
                        arke.0,
                        HANDLE(handle as usize as *mut core::ffi::c_void),
                        HANDLE::default(),
                        std::ptr::null_mut(),
                        0,
                        false,
                        DUPLICATE_CLOSE_SOURCE,
                    )
                };
                if let Err(e) = closed {
                    log::debug!("closing a shared texture handle in Arke: {e}");
                }
            }
            return Err(err);
        }
        Ok(handles)
    }

    /// Plays from where it is (from the start after the end).
    pub fn play(&self) {
        // SAFETY: plain call on the engine.
        if let Err(err) = unsafe { self.engine.Play() } {
            log::info!("video: play: {err}");
        }
    }

    /// Pauses where it is.
    pub fn pause(&self) {
        // SAFETY: plain call on the engine.
        if let Err(err) = unsafe { self.engine.Pause() } {
            log::info!("video: pause: {err}");
        }
    }

    /// Goes to `seconds` from the start (clamped to the video).
    pub fn seek(&self, seconds: f64) {
        // SAFETY: plain getter on the engine.
        let duration = unsafe { self.engine.GetDuration() };
        let to = if duration.is_finite() {
            seconds.clamp(0., duration)
        } else {
            seconds.max(0.)
        };
        // SAFETY: plain call on the engine.
        if let Err(err) = unsafe { self.engine.SetCurrentTime(to) } {
            log::info!("video: seek: {err}");
        }
    }

    /// How much later than the picture the sound comes, in thousandths of a second.
    pub fn set_sound_delay(&self, ms: i32) {
        self.wish.later(ms);
    }

    /// The sound's volume, 0 (silent) to 1 (as in the file) and louder.
    pub fn set_volume(&self, volume: f64) {
        self.wish.louder(volume);
        // SAFETY: plain call on the engine.
        if let Err(err) = unsafe { self.engine.SetVolume(volume.clamp(0., 1.)) } {
            log::info!("video: volume: {err}");
        }
    }

    /// Where playback is, in seconds.
    pub fn position(&self) -> f64 {
        // SAFETY: plain getter on the engine.
        unsafe { self.engine.GetCurrentTime() }
    }

    /// How fast it plays: 1 is as filmed.
    pub fn set_rate(&self, rate: f64) {
        // SAFETY: plain calls on the engine; the first keeps the rate over a seek.
        unsafe {
            let _ = self.engine.SetDefaultPlaybackRate(rate);
            let _ = self.engine.SetPlaybackRate(rate);
        }
    }

    /// The size of what is shown: on its side the picture is as wide as it was high.
    fn shown(&self) -> (u32, u32) {
        if self.turned.is_multiple_of(180) {
            (self.width, self.height)
        } else {
            (self.height, self.width)
        }
    }

    /// Turns the picture: 0, 90, 180 or 270 degrees to the right.
    pub fn turn(&mut self, by: u16) {
        if by == self.turned || self.ring.is_empty() {
            return;
        }
        self.turned = by;
        let made = self.make_ring();
        let (width, height) = self.shown();
        self.pending.push(match made {
            Ok(handles) => PlayerEvent::Resized { width, height, handles },
            Err(err) => PlayerEvent::Error(format!("turned picture: {err}")),
        });
        self.again = true;
    }

    /// Shows the next picture and stays on it.
    pub fn step(&self) {
        // SAFETY: plain call on the engine's other interface.
        let done = self
            .engine
            .cast::<IMFMediaEngineEx>()
            .and_then(|e| unsafe { e.FrameStep(true) });
        if let Err(err) = done {
            log::info!("video: step: {err}");
        }
    }

    /// The sound tracks of the file.
    pub fn sounds(&self) -> Vec<Sound> {
        let Ok(engine) = self.engine.cast::<IMFMediaEngineEx>() else {
            return Vec::new();
        };
        // SAFETY: plain getters on the engine; the answers are read as the kind they say they
        // are and freed when dropped.
        unsafe {
            let text = |stream, key| {
                engine
                    .GetStreamAttribute(stream, key)
                    .ok()
                    .filter(|v| v.Anonymous.Anonymous.vt == VT_LPWSTR)
                    .and_then(|v| v.Anonymous.Anonymous.Anonymous.pwszVal.to_string().ok())
                    .unwrap_or_default()
            };
            (0..engine.GetNumberOfStreams().unwrap_or(0))
                .filter(|&i| {
                    engine
                        .GetStreamAttribute(i, &MF_MT_MAJOR_TYPE)
                        .is_ok_and(|v| {
                            let v = &v.Anonymous.Anonymous;
                            v.vt == VT_CLSID
                                && v.Anonymous.puuid.as_ref() == Some(&MFMediaType_Audio)
                        })
                })
                .map(|stream| Sound {
                    stream,
                    language: text(stream, &MF_SD_LANGUAGE),
                    name: text(stream, &MF_SD_STREAM_NAME),
                    on: engine
                        .GetStreamSelection(stream)
                        .is_ok_and(|on| on.as_bool()),
                })
                .collect()
        }
    }

    /// Plays this sound track instead of the one heard.
    pub fn choose_sound(&self, stream: u32) {
        let go = || -> windows::core::Result<()> {
            let engine = self.engine.cast::<IMFMediaEngineEx>()?;
            // The new one is on before the old one goes off, so there always is one.
            let mut all = self.sounds();
            all.sort_by_key(|s| s.stream != stream);
            for s in all {
                // SAFETY: plain calls on the engine, for streams it has.
                unsafe { engine.SetStreamSelection(s.stream, s.stream == stream) }?;
            }
            // SAFETY: as above.
            unsafe { engine.ApplyStreamSelections() }
        };
        if let Err(err) = go() {
            log::info!("video: sound track: {err}");
        }
    }

    /// The picture shown now: width, height, and its pixels (BGRA, no holes between rows).
    pub fn photo(&self) -> Option<(u32, u32, Vec<u8>)> {
        let slot = self.ring.get(self.last?)?;
        let (width, height) = self.shown();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        // SAFETY: descriptions and out pointers are valid locals; the shared texture is read
        // while its mutex is held, and the copy only while it is mapped, a row at a time.
        unsafe {
            let mut copy: Option<ID3D11Texture2D> = None;
            self.device
                .CreateTexture2D(&raw const desc, None, Some(&raw mut copy))
                .ok()?;
            let copy = copy?;
            let context = self.device.GetImmediateContext().ok()?;
            if !acquire(&slot.mutex, WRITE_WAIT_MS) {
                return None;
            }
            context.CopySubresourceRegion(
                &copy,
                0,
                0,
                0,
                0,
                &slot.texture,
                0,
                None::<*const D3D11_BOX>,
            );
            let _ = slot.mutex.ReleaseSync(0);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&raw mut map))
                .ok()?;
            let row = width as usize * 4;
            let mut pixels = Vec::with_capacity(row * height as usize);
            for y in 0..height as usize {
                let from = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(from, row));
            }
            context.Unmap(&copy, 0);
            for p in pixels.as_chunks_mut::<4>().0 {
                p[3] = 255;
            }
            Some((width, height, pixels))
        }
    }

    /// What the engine reported since the last call, and size changes found while ticking.
    pub fn events(&mut self) -> Vec<PlayerEvent> {
        let mut events = std::mem::take(&mut self.pending);
        let engine = self
            .events
            .try_iter()
            .filter_map(|event| match event {
                e if e == MF_MEDIA_ENGINE_EVENT_PLAYING.0 as u32 => Some(PlayerEvent::Playing),
                e if e == MF_MEDIA_ENGINE_EVENT_PAUSE.0 as u32 => Some(PlayerEvent::Paused),
                e if e == MF_MEDIA_ENGINE_EVENT_ENDED.0 as u32 => Some(PlayerEvent::Ended),
                e if e == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 => {
                    Some(PlayerEvent::Error(self.error_text()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        events.extend(engine);
        events
    }

    /// The picture changed size mid-stream (an adaptive stream, a resolution switch): the ring
    /// is made again at the new size instead of squeezing frames into the old one. Reported
    /// through [`Player::events`].
    fn follow_size(&mut self) {
        let Ok(native) = self.native_size() else {
            return;
        };
        if native == self.native || native.0 == 0 || native.1 == 0 {
            return;
        }
        self.native = native;
        let remade = self.display_size().and_then(|(width, height)| {
            self.width = width;
            self.height = height;
            self.make_ring()
        });
        let (width, height) = self.shown();
        self.pending.push(match remade {
            Ok(handles) => PlayerEvent::Resized { width, height, handles },
            Err(err) => PlayerEvent::Error(format!("new picture size: {err}")),
        });
    }

    /// Copies the engine's frame into the next texture of the ring when it has a new one, and
    /// says which texture and where playback is. Called every few milliseconds while playing.
    pub fn tick(&mut self) -> Option<(usize, f64)> {
        let mut pts = 0i64;
        // SAFETY: the engine is valid and the out pointer a valid local. Called through the
        // vtable because the wrapper takes S_FALSE ("no new frame") for success.
        let hr = unsafe {
            (Interface::vtable(&self.engine).OnVideoStreamTick)(
                Interface::as_raw(&self.engine),
                &raw mut pts,
            )
        };
        if hr.0 != 0 && !self.again {
            return None;
        }
        // Audio only: nothing to copy, the host reports the position instead.
        if self.ring.is_empty() && self.native == (0, 0) {
            return None;
        }
        self.follow_size();
        self.again = false;
        let index = self.next;
        if self.turned != 0 && self.turner.is_none() {
            self.turner = Turner::new(&self.device, self.width, self.height, self.turned)
                .inspect_err(|e| log::info!("video: turning: {e}"))
                .ok();
        }
        let slot = self.ring.get(index)?;
        if !acquire(&slot.mutex, WRITE_WAIT_MS) {
            return None;
        }
        let rect = RECT {
            left: 0,
            top: 0,
            right: i32::try_from(self.width).unwrap_or(i32::MAX),
            bottom: i32::try_from(self.height).unwrap_or(i32::MAX),
        };
        let black = MFARGB {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbAlpha: 255,
        };
        // SAFETY: the texture is the engine's device's, held through its keyed mutex; rect and
        // black are valid locals.
        let copied = unsafe {
            self.engine.TransferVideoFrame(
                self.turner.as_ref().map_or(&slot.texture, |t| &t.flat),
                None,
                &raw const rect,
                Some(&raw const black),
            )
        };
        let copied = copied.and_then(|()| {
            self.turner
                .as_ref()
                .map_or(Ok(()), |t| t.turn(&slot.texture))
        });
        // SAFETY: releases the keyed mutex taken above.
        if let Err(err) = unsafe { slot.mutex.ReleaseSync(0) } {
            log::debug!("video: releasing a texture: {err}");
        }
        if let Err(err) = copied {
            // The first one is in the log at the default level: a video that opens but never
            // shows a picture (sound only) is otherwise silent there.
            if self.copy_failure_logged {
                log::debug!("video: frame copy: {err}");
            } else {
                self.copy_failure_logged = true;
                log::info!("video: frame copy failed: {err}");
            }
            return None;
        }
        self.next = (index + 1) % self.ring.len();
        self.last = Some(index);
        Some((index, self.position()))
    }
}

/// Turns pictures on the graphics card, on their way from the engine to the window.
struct Turner {
    /// Where the engine draws.
    flat: ID3D11Texture2D,
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    list: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

impl Turner {
    fn new(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        by: u16,
    ) -> windows::core::Result<Self> {
        let sideways = !by.is_multiple_of(180);
        let (wide, high) = if sideways { (height, width) } else { (width, height) };
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: width,
            InputHeight: height,
            OutputFrameRate: rate,
            OutputWidth: wide,
            OutputHeight: high,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        // SAFETY: descriptions and out pointers are valid locals, the interfaces are the
        // device's own.
        unsafe {
            let mut flat = None;
            device.CreateTexture2D(&raw const desc, None, Some(&raw mut flat))?;
            let video: ID3D11VideoDevice = device.cast()?;
            let context: ID3D11VideoContext = device.GetImmediateContext()?.cast()?;
            let list = video.CreateVideoProcessorEnumerator(&raw const content)?;
            let mut can = D3D11_VIDEO_PROCESSOR_CAPS::default();
            list.GetVideoProcessorCaps(&raw mut can)?;
            if can.FeatureCaps & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION.0 as u32 == 0 {
                return Err(E_NOTIMPL.into());
            }
            let processor = video.CreateVideoProcessor(&list, 0)?;
            context.VideoProcessorSetStreamRotation(
                &processor,
                0,
                true,
                match by {
                    90 => D3D11_VIDEO_PROCESSOR_ROTATION_90,
                    180 => D3D11_VIDEO_PROCESSOR_ROTATION_180,
                    _ => D3D11_VIDEO_PROCESSOR_ROTATION_270,
                },
            );
            // The card is not to make the picture "better" on the way.
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            Ok(Self {
                flat: flat.ok_or(E_NOTIMPL)?,
                device: video,
                context,
                list,
                processor,
            })
        }
    }

    fn turn(&self, to: &ID3D11Texture2D) -> windows::core::Result<()> {
        let from = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let out = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        // SAFETY: descriptions and out pointers are valid locals; the stream borrows the input
        // view for the call and gives it back after.
        unsafe {
            let (mut input, mut output) = (None, None);
            self.device.CreateVideoProcessorInputView(
                &self.flat,
                &self.list,
                &raw const from,
                Some(&raw mut input),
            )?;
            self.device.CreateVideoProcessorOutputView(
                to,
                &self.list,
                &raw const out,
                Some(&raw mut output),
            )?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(input),
                ..Default::default()
            };
            let done = self.context.VideoProcessorBlt(
                &self.processor,
                output.as_ref().ok_or(E_NOTIMPL)?,
                0,
                std::slice::from_ref(&stream),
            );
            std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            done
        }
    }
}

/// Takes a keyed mutex (key 0) unless it is held past `wait_ms`. `AcquireSync` reports a timeout
/// as a success code, so the code itself is compared.
fn acquire(mutex: &IDXGIKeyedMutex, wait_ms: u32) -> bool {
    // SAFETY: the mutex is valid. Called through the vtable to see the exact code.
    let hr =
        unsafe { (Interface::vtable(mutex).AcquireSync)(Interface::as_raw(mutex), 0, wait_ms) };
    // WAIT_ABANDONED: Arke ended while holding it; the texture is ours all the same.
    hr.0 == 0 || hr.0 == WAIT_ABANDONED
}

/// `AcquireSync`'s code when the other side ended while holding the mutex.
const WAIT_ABANDONED: i32 = 0x80;

/// A failed call while opening the file, as a [`VideoError::Media`].
fn media(what: &'static str) -> impl FnOnce(windows::core::Error) -> VideoError {
    move |e| VideoError::Media(format!("{what}: {e}"))
}

/// A failed call while making or sharing the textures, as a [`VideoError::Adapter`].
fn adapter(what: &'static str) -> impl FnOnce(windows::core::Error) -> VideoError {
    move |e| VideoError::Adapter(format!("{what}: {e}"))
}

/// Arke's side: closes a texture handle [`Player::open`] duplicated into this process, once the
/// video is closed. The renderer keeps the textures it opened until its next frame without them.
pub fn close_shared_handle(handle: u64) {
    if handle == 0 {
        return;
    }
    // SAFETY: the handle was duplicated into this process for Arke to close, and is closed once.
    if let Err(err) = unsafe { CloseHandle(HANDLE(handle as usize as *mut core::ffi::c_void)) } {
        log::debug!("closing a shared texture handle: {err}");
    }
}

/// A handle closed on drop.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle is this guard's own, closed once.
        if let Err(err) = unsafe { CloseHandle(self.0) } {
            log::debug!("closing a handle: {err}");
        }
    }
}

/// A Direct3D 11 device on the adapter with this LUID, for video (decoding through the media
/// engine) and BGRA textures, safe to use from the engine's threads; and the LUID of the adapter
/// the device is on, read back from it.
fn device_on(luid: u64) -> Result<(ID3D11Device, u64), VideoError> {
    if luid == 0 {
        return Err(VideoError::Adapter("Arke's adapter isn't known".into()));
    }
    // SAFETY: plain factory creation.
    let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }.map_err(adapter("DXGI"))?;
    let luid = LUID {
        LowPart: luid as u32,
        HighPart: (luid >> 32) as i32,
    };
    // SAFETY: plain lookup on the factory.
    let gpu: IDXGIAdapter =
        unsafe { factory.EnumAdapterByLuid(luid) }.map_err(adapter("Arke's adapter"))?;
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    // SAFETY: the adapter is valid; the out pointers are valid locals.
    unsafe {
        D3D11CreateDevice(
            &gpu,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[
                D3D_FEATURE_LEVEL_11_1,
                D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_10_1,
                D3D_FEATURE_LEVEL_10_0,
            ]),
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            Some(&raw mut context),
        )
    }
    .map_err(adapter("device"))?;
    let device = device.ok_or_else(|| VideoError::Adapter("no device".into()))?;
    // The media engine decodes on its own threads with this device.
    if let Some(multithread) = context.and_then(|c| c.cast::<ID3D11Multithread>().ok()) {
        // SAFETY: plain setter on the device context's interface.
        let _ = unsafe { multithread.SetMultithreadProtected(true) };
    }
    let used = device
        .cast::<IDXGIDevice>()
        .ok()
        // SAFETY: plain getter on the device's DXGI interface.
        .and_then(|dxgi| unsafe { dxgi.GetAdapter() }.ok())
        // SAFETY: plain getter on the adapter.
        .and_then(|adapter| unsafe { adapter.GetDesc() }.ok())
        .map_or(0, |desc| {
            (u64::from(desc.AdapterLuid.HighPart.cast_unsigned()) << 32)
                | u64::from(desc.AdapterLuid.LowPart)
        });
    Ok((device, used))
}

/// Whether `aspect` (`x:y`), as the engine reports it, is a pixel aspect ratio worth applying.
/// The engine may report the picture's aspect ratio instead (2.39:1 for a 3840x1608 video):
/// applying that as a pixel ratio makes the textures several times too wide, and the engine
/// letterboxes the picture inside them, so it plays small. A ratio equal to the picture's own
/// shape, or beyond what any real pixel shape is, is therefore left out.
fn is_pixel_aspect(native: (u32, u32), (x, y): (u32, u32)) -> bool {
    if x == 0 || y == 0 || x == y || native.0 == 0 || native.1 == 0 {
        return false;
    }
    let ratio = f64::from(x) / f64::from(y);
    let shape = f64::from(native.0) / f64::from(native.1);
    (0.4..=2.5).contains(&ratio) && (ratio / shape - 1.).abs() > 0.03
}

/// The size to show a picture of `native` pixels with pixel aspect ratio `aspect` (`x:y`) at,
/// fitted within `max` and never scaled up; `None` when there's no picture.
fn display_size(
    native: (u32, u32),
    aspect: Option<(u32, u32)>,
    max: (u32, u32),
) -> Option<(u32, u32)> {
    let (width, height) = native;
    if width == 0 || height == 0 {
        return None;
    }
    let mut w = f64::from(width);
    let h = f64::from(height);
    if let Some((x, y)) = aspect.filter(|&(x, y)| is_pixel_aspect(native, (x, y))) {
        w = w * f64::from(x) / f64::from(y);
    }
    let (room_width, room_height) = (f64::from(max.0.max(1)), f64::from(max.1.max(1)));
    let scale = (room_width / w).min(room_height / h).min(1.);
    Some((
        ((w * scale).round() as u32).max(1),
        ((h * scale).round() as u32).max(1),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pixel aspect ratios widen the picture; a large one is fitted within the maximum, a small
    /// one never enlarged; no picture is `None`.
    #[test]
    fn display_sizes() {
        assert_eq!(
            display_size((1920, 1080), None, (3840, 2160)),
            Some((1920, 1080))
        );
        assert_eq!(
            display_size((720, 480), Some((32, 27)), (3840, 2160)),
            Some((853, 480))
        );
        assert_eq!(
            display_size((3840, 2160), None, (1920, 1200)),
            Some((1920, 1080))
        );
        assert_eq!(
            display_size((3840, 2160), Some((1, 1)), (1920, 1200)),
            Some((1920, 1080))
        );
        // A picture aspect ratio (2.39:1, 16:9) is no pixel aspect ratio: the textures keep the
        // picture's own shape, so the engine doesn't letterbox it inside them.
        assert_eq!(
            display_size((3840, 1608), Some((239, 100)), (3840, 2160)),
            Some((3840, 1608))
        );
        assert_eq!(
            display_size((3840, 1608), Some((160, 67)), (1920, 1080)),
            Some((1920, 804))
        );
        assert_eq!(
            display_size((1920, 1080), Some((16, 9)), (3840, 2160)),
            Some((1920, 1080))
        );
        assert_eq!(display_size((0, 1080), None, (1920, 1080)), None);
    }

    /// Plays a film with two quiet sounds, at 2 s and at 6 s, and says when each is heard and how
    /// loud, by the meter Windows keeps for this program alone.
    #[test]
    #[ignore = "needs speakers and FILME_BIP, a film made for it"]
    fn the_sound_is_heard_when_asked() {
        use windows::Win32::Graphics::Dxgi::IDXGIFactory1;
        use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
        use windows::Win32::Media::Audio::{IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
        use windows::Win32::System::Com::CLSCTX_ALL;
        let path = std::path::PathBuf::from(std::env::var_os("FILME_BIP").unwrap());
        // SAFETY: plain calls on objects made here.
        let adapter_luid = unsafe {
            let id = CreateDXGIFactory1::<IDXGIFactory1>().unwrap().EnumAdapters1(0).unwrap().GetDesc1().unwrap().AdapterLuid;
            (u64::from(id.HighPart.cast_unsigned()) << 32) | u64::from(id.LowPart)
        };
        let meter = || unsafe {
            // SAFETY: as above.
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            // One session may be the system's own.
            let list = all.GetDefaultAudioEndpoint(eRender, eConsole).ok()?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None).ok()?.GetSessionEnumerator().ok()?;
            (0..list.GetCount().ok()?).filter_map(|i| list.GetSession(i).ok()).find(|s| s.cast::<IAudioSessionControl2>().and_then(|s| s.GetProcessId()).is_ok_and(|id| id == std::process::id()))?.cast::<IAudioMeterInformation>().ok()
        };
        let go = |ms: i32, volume: f64, from: f64, rate: f64| {
            let (mut p, _) = Player::open(&OpenRequest { path: &path, adapter_luid, arke_pid: std::process::id(), max_width: 320, max_height: 180, changes: vec![] }).unwrap();
            p.set_volume(volume);
            p.set_sound_delay(ms);
            p.set_rate(rate);
            p.seek(from);
            p.play();
            let (mut m, mut heard, mut quiet) = (None, vec![], 0);
            let began = Instant::now();
            while p.position() < from + 4. && began.elapsed() < Duration::from_secs(9) {
                m = m.or_else(meter);
                p.tick();
                for e in p.events() { assert!(!matches!(e, PlayerEvent::Error(_)), "{e:?}"); }
                // SAFETY: as above.
                let peak = m.as_ref().and_then(|m: &IAudioMeterInformation| unsafe { m.GetPeakValue() }.ok()).unwrap_or(0.);
                if peak > 0.002 {
                    if quiet > 20 {
                        heard.push((p.position(), 0f32));
                    }
                    quiet = 0;
                    if let Some(h) = heard.last_mut() {
                        h.1 = h.1.max(peak);
                    }
                } else {
                    quiet += 1;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            println!("delay {ms} volume {volume} from {from} rate {rate}: {heard:.3?}");
            heard
        };
        let com = Mta::init().unwrap();
        for (ms, volume, from, rate) in [(0, 1., 0., 1.), (0, 2., 0., 1.), (600, 1., 0., 1.), (-600, 1., 0., 1.), (-600, 3., 4., 1.), (600, 1., 4., 1.), (0, 2., 0., 2.)] {
            let heard = go(ms, volume, from, rate);
            let at = if from == 0. { 2. } else { 6. } + f64::from(ms) / 1000.;
            assert!(heard.len() == 1 && (heard[0].0 - at).abs() < 0.15, "asked for {at}: {heard:?}");
            assert!((f64::from(heard[0].1) / 0.01 / volume - 1.).abs() < 0.3, "loudness: {heard:?}");
        }
        drop(com);
    }
}
