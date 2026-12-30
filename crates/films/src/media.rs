//! What a file says about itself, and the keys and the bar of Windows that play and pause.

use std::path::{Path, PathBuf};

use smooth_platform::image::Pixels;
use windows::Foundation::TypedEventHandler;
use windows::Media::{MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls, SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs};
use windows::Storage::StorageFile;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, Result, factory};

pub const VIDEO: &[&str] = &["mp4", "mkv", "mov", "avi", "webm", "m4v", "wmv", "mpg", "mpeg", "ts", "m2ts", "3gp"];
/// What is chosen from when opening.
pub const OPENS: &[comun::files::Kind] = &[
    (
        "Filme, muzică și liste",
        &["mp4", "mkv", "mov", "avi", "webm", "m4v", "wmv", "mpg", "mpeg", "ts", "m2ts", "3gp", "mp3", "wav", "flac", "m4a", "aac", "ogg", "opus", "wma", "m3u8", "m3u"],
    ),
    ("Filme", VIDEO),
    ("Muzică", AUDIO),
];
pub const AUDIO: &[&str] = &["mp3", "wav", "flac", "m4a", "aac", "ogg", "opus", "wma"];

fn has(path: &Path, list: &[&str]) -> bool {
    path.extension().is_some_and(|e| list.iter().any(|l| e.eq_ignore_ascii_case(l)))
}
pub fn is_song(path: &Path) -> bool {
    has(path, AUDIO)
}
pub fn is_media(path: &Path) -> bool {
    has(path, AUDIO) || has(path, VIDEO)
}

/// The films, or the songs, of a folder, in the order people count.
pub fn folder(dir: &Path, songs: bool) -> Vec<PathBuf> {
    let mut all: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| has(&e.path(), if songs { AUDIO } else { VIDEO }) && e.file_type().is_ok_and(|t| !t.is_dir()))
        .map(|e| (e.file_name().to_string_lossy().to_lowercase(), e.path()))
        .collect();
    all.sort_by(|a, b| arke_core::sort::natural_cmp(&a.0, &b.0));
    all.into_iter().map(|a| a.1).collect()
}

#[derive(Default)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<Pixels>,
}

/// Title, artist and cover of a song. For a thread of its own.
pub fn tags(path: &Path) -> Tags {
    let read = || -> Result<Tags> {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
        let m = file.Properties()?.GetMusicPropertiesAsync()?.join()?;
        Ok(Tags { title: m.Title()?.to_string(), artist: m.Artist()?.to_string(), album: m.Album()?.to_string(), cover: None })
    };
    let mut t = read().unwrap_or_default();
    t.cover = smooth_platform::apps::thumbnail(&path.to_string_lossy(), 512);
    t
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Play,
    Pause,
    Next,
    Previous,
}

/// The media keys, and what the bar shows as playing.
#[derive(Clone)]
pub struct Controls(SystemMediaTransportControls);

impl Controls {
    pub fn new(window: HWND, pressed: impl Fn(Key) + Send + 'static) -> Result<Self> {
        let interop: ISystemMediaTransportControlsInterop = factory::<SystemMediaTransportControls, _>()?;
        // SAFETY: a window of this program.
        let c: SystemMediaTransportControls = unsafe { interop.GetForWindow(window)? };
        c.SetIsPlayEnabled(true)?;
        c.SetIsPauseEnabled(true)?;
        c.SetIsNextEnabled(true)?;
        c.SetIsPreviousEnabled(true)?;
        c.ButtonPressed(&TypedEventHandler::new(move |_, e: windows::core::Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
            let key = match e.ok()?.Button()? {
                SystemMediaTransportControlsButton::Play => Key::Play,
                SystemMediaTransportControlsButton::Pause => Key::Pause,
                SystemMediaTransportControlsButton::Next => Key::Next,
                SystemMediaTransportControlsButton::Previous => Key::Previous,
                _ => return Ok(()),
            };
            pressed(key);
            Ok(())
        }))?;
        Ok(Self(c))
    }

    pub fn playing(&self, on: bool) {
        let _ = self.0.SetPlaybackStatus(if on { MediaPlaybackStatus::Playing } else { MediaPlaybackStatus::Paused });
    }

    /// Shows the file's own title and cover. For a thread of its own.
    pub fn show(&self, path: &Path) {
        let go = || -> Result<()> {
            let d = self.0.DisplayUpdater()?;
            let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
            let song = is_song(path);
            let _ = d.CopyFromFileAsync(if song { MediaPlaybackType::Music } else { MediaPlaybackType::Video }, &file)?.join()?;
            let name = HSTRING::from(super::stem(path));
            if song {
                if d.MusicProperties()?.Title()?.is_empty() {
                    d.MusicProperties()?.SetTitle(&name)?;
                }
            } else {
                d.VideoProperties()?.SetTitle(&name)?;
            }
            d.Update()
        };
        if let Err(e) = go() {
            log::debug!("media controls: {e}");
        }
    }
}
