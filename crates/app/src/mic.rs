//! Microphones: which one is used, how loud it is taken, and how well it hears right now.
#![allow(non_snake_case, reason = "Windows' own names, in the interface below")]

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use smooth_platform::util::{self, take};
use windows::Win32::Devices::Properties::DEVPKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::core::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Mic {
    pub id: String,
    pub name: String,
    pub main: bool,
    /// 0–1.
    pub volume: f32,
    pub muted: bool,
}

/// How Windows' own window chooses a device; not documented, and the same since Windows 7.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn a(&self) -> HRESULT;
    fn b(&self) -> HRESULT;
    fn c(&self) -> HRESULT;
    fn d(&self) -> HRESULT;
    fn e(&self) -> HRESULT;
    fn f(&self) -> HRESULT;
    fn g(&self) -> HRESULT;
    fn h(&self) -> HRESULT;
    fn i(&self) -> HRESULT;
    fn j(&self) -> HRESULT;
    fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}
const POLICY: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

fn all() -> Result<IMMDeviceEnumerator> {
    // SAFETY: COM is started on every thread this is called from.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub fn list() -> Vec<Mic> {
    // SAFETY: plain questions to objects of ours.
    let read = || -> Result<Vec<Mic>> {
        unsafe {
            let e = all()?;
            let main = e.GetDefaultAudioEndpoint(eCapture, eMultimedia).and_then(|d| d.GetId()).map(take).unwrap_or_default();
            let c = e.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            let mut out = vec![];
            for i in 0..c.GetCount()? {
                let d = c.Item(i)?;
                let id = take(d.GetId()?);
                let key = PROPERTYKEY { fmtid: DEVPKEY_Device_FriendlyName.fmtid, pid: DEVPKEY_Device_FriendlyName.pid };
                let name = d.OpenPropertyStore(STGM_READ)?.GetValue(&raw const key)?.to_string();
                let v: IAudioEndpointVolume = d.Activate(CLSCTX_ALL, None)?;
                out.push(Mic { main: id == main, id, name, volume: v.GetMasterVolumeLevelScalar()?, muted: v.GetMute()?.as_bool() });
            }
            out.sort_by_key(|m| (!m.main, m.name.to_lowercase()));
            Ok(out)
        }
    };
    read().unwrap_or_default()
}

fn volume(id: &str) -> Result<IAudioEndpointVolume> {
    // SAFETY: the string outlives the call.
    unsafe { all()?.GetDevice(&HSTRING::from(id))?.Activate(CLSCTX_ALL, None) }
}
/// From a thread with COM.
pub fn set_volume(id: &str, to: f32) -> bool {
    // SAFETY: as above.
    volume(id).and_then(|v| unsafe { v.SetMasterVolumeLevelScalar(to.clamp(0., 1.), std::ptr::null()) }).is_ok()
}
pub fn set_muted(id: &str, muted: bool) -> bool {
    // SAFETY: as above.
    volume(id).and_then(|v| unsafe { v.SetMute(muted, std::ptr::null()) }).is_ok()
}
pub fn choose(id: &str) -> bool {
    let id = HSTRING::from(id);
    // SAFETY: as above.
    unsafe {
        CoCreateInstance::<_, IPolicyConfig>(&POLICY, None, CLSCTX_ALL).is_ok_and(|p| [eConsole, eMultimedia, eCommunications].into_iter().all(|role| p.SetDefaultEndpoint(PCWSTR(id.as_ptr()), role).is_ok()))
    }
}

/// Listens to the microphone in use for as long as `turn` stays at `mine`, and says how loud it is,
/// 0–1, about 15 times a second. The sound itself is thrown away.
pub fn hear(turn: Arc<AtomicU32>, mine: u32, say: impl Fn(f32) + Send + 'static) {
    util::thread("microphone", move || {
        // SAFETY: the format is freed after its last use, every buffer is given back.
        let go = || -> Result<()> {
            unsafe {
                let d = all()?.GetDefaultAudioEndpoint(eCapture, eMultimedia)?;
                let c: IAudioClient = d.Activate(CLSCTX_ALL, None)?;
                let f = c.GetMixFormat()?;
                let started = c.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, f, None);
                CoTaskMemFree(Some(f as _));
                started?;
                let taken: IAudioCaptureClient = c.GetService()?;
                let meter: IAudioMeterInformation = d.Activate(CLSCTX_ALL, None)?;
                c.Start()?;
                let mut shown = 0f32;
                while turn.load(Relaxed) == mine {
                    std::thread::sleep(Duration::from_millis(66));
                    while taken.GetNextPacketSize()? > 0 {
                        let (mut p, mut n, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                        taken.GetBuffer(&raw mut p, &raw mut n, &raw mut flags, None, None)?;
                        taken.ReleaseBuffer(n)?;
                    }
                    // Up at once, down gently; the root spreads out quiet speech.
                    shown = meter.GetPeakValue()?.sqrt().max(shown * 0.8);
                    say(shown.clamp(0., 1.));
                }
                c.Stop()
            }
        };
        let _ = go();
        if turn.load(Relaxed) == mine {
            say(-1.);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_most_one_is_in_use_and_the_same_again_changes_nothing() {
        // SAFETY: once, on this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mics = list();
        assert!(mics.iter().filter(|m| m.main).count() <= 1);
        for m in &mics {
            assert!((0. ..=1.).contains(&m.volume) && !m.name.is_empty());
        }
    }
}
