//! Bluetooth devices: the ones known, the ones around, pairing, connecting and forgetting.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use smooth_platform::util::take;
use windows::Devices::Bluetooth::{BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::*;
use windows::Foundation::{IPropertyValue, IReference, TypedEventHandler};
use windows::Win32::Devices::Properties::DEVPKEY_Device_ContainerId;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToGUID;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, STGM_READ};
use windows::core::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    Ears,
    Hand,
    Phone,
    Computer,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// "aa:bb:cc:dd:ee:ff": the same for both ways a device may speak.
    pub address: String,
    pub kind: Kind,
    pub connected: bool,
    pub battery: Option<u8>,
    /// What ties the device to its sound outputs and to its battery.
    pub container: u128,
    /// It plays or hears, so Windows can be asked to connect it.
    pub sound: bool,
}

const CONNECTED: &HSTRING = h!("System.Devices.Aep.IsConnected");
const CATEGORY: &HSTRING = h!("System.Devices.Aep.Category");
const CONTAINER: &HSTRING = h!("System.Devices.Aep.ContainerId");
const OF_DEVICE: &HSTRING = h!("System.Devices.ContainerId");
const BATTERY: &HSTRING = h!("{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2");

type Words = windows_collections::IIterable<HSTRING>;

fn wanted() -> Words {
    vec![CONNECTED.clone(), CATEGORY.clone(), CONTAINER.clone()].into()
}

fn value<T: RuntimeType + 'static>(d: &DeviceInformation, key: &HSTRING) -> Option<T> {
    d.Properties().ok()?.Lookup(key).ok()?.cast::<IReference<T>>().ok()?.Value().ok()
}

/// "Bluetooth#Bluetooth00:11:22:33:44:55-aa:bb:cc:dd:ee:ff": ours, then the device's.
fn address(id: &str) -> String {
    id.rsplit('-').next().filter(|a| a.len() == 17 && a.bytes().filter(|b| *b == b':').count() == 5).unwrap_or(id).to_lowercase()
}

fn kind(categories: &[String]) -> Kind {
    let has = |words: &[&str]| categories.iter().any(|c| words.iter().any(|w| c.contains(w)));
    if has(&["Audio", "Headphone", "Headset", "Speaker"]) {
        Kind::Ears
    } else if has(&["Input"]) {
        Kind::Hand
    } else if has(&["Communication.Phone", "Phone"]) {
        Kind::Phone
    } else if has(&["Computer"]) {
        Kind::Computer
    } else {
        Kind::Other
    }
}

fn describe(d: &DeviceInformation) -> Option<Device> {
    let id = d.Id().ok()?.to_string();
    let mut words = Array::new();
    let categories = d.Properties().ok().and_then(|p| p.Lookup(CATEGORY).ok()).and_then(|v| v.cast::<IPropertyValue>().ok()).and_then(|v| v.GetStringArray(&mut words).ok());
    let categories: Vec<String> = categories.map(|()| words.iter().map(ToString::to_string).collect()).unwrap_or_default();
    Some(Device {
        name: d.Name().ok()?.to_string().trim().to_owned(),
        address: address(&id),
        kind: kind(&categories),
        connected: value(d, CONNECTED).unwrap_or(false),
        battery: None,
        container: value::<GUID>(d, CONTAINER).map_or(0, |g| g.to_u128()),
        sound: false,
        id,
    })
}

fn find(selector: Result<HSTRING>) -> Vec<Device> {
    let all = || DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(&selector?, &wanted())?.join();
    all().map(|l| l.into_iter().filter_map(|d| describe(&d)).collect()).unwrap_or_default()
}

/// The same device may be there twice, once for each way it speaks: one row for people.
fn join(all: Vec<Device>) -> Vec<Device> {
    let mut out: Vec<Device> = vec![];
    for d in all {
        match out.iter_mut().find(|o| o.address == d.address) {
            Some(o) => {
                o.connected |= d.connected;
                if o.name.is_empty() {
                    o.name = d.name;
                }
                if o.kind == Kind::Other {
                    o.kind = d.kind;
                }
                if o.container == 0 {
                    o.container = d.container;
                }
            }
            None => out.push(d),
        }
    }
    out.retain(|d| !d.name.is_empty());
    out.sort_by_key(|d| (!d.connected, d.name.to_lowercase()));
    out
}

/// The devices this computer knows. Needs a thread with COM.
pub fn known() -> Vec<Device> {
    let mut all = find(BluetoothDevice::GetDeviceSelectorFromPairingState(true));
    all.extend(find(BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)));
    let mut all = join(all);
    if all.iter().any(|d| d.connected) {
        let levels = batteries().unwrap_or_default();
        for d in all.iter_mut().filter(|d| d.connected && d.container != 0) {
            d.battery = levels.iter().find(|l| l.0 == d.container).map(|l| l.1);
        }
    }
    let ears: Vec<u128> = sounds().unwrap_or_default().into_iter().map(|s| s.0).collect();
    for d in &mut all {
        d.sound = d.container != 0 && ears.contains(&d.container);
    }
    all
}

/// Battery levels hang on driver-level devices, which share the container.
fn batteries() -> Result<Vec<(u128, u8)>> {
    let props: Words = vec![BATTERY.clone(), OF_DEVICE.clone()].into();
    let all = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(h!("System.Devices.DeviceInstanceId:~<\"BTH\""), &props, DeviceInformationKind::Device)?.join()?;
    Ok(all.into_iter().filter_map(|d| Some((value::<GUID>(&d, OF_DEVICE)?.to_u128(), value::<u8>(&d, BATTERY)?.min(100)))).collect())
}

/// Every sound output and microphone, there or not, and the device behind it.
fn sounds() -> Result<Vec<(u128, String)>> {
    // SAFETY: plain questions to objects of ours; strings are taken over.
    unsafe {
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let all = e.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0))?;
        let key = PROPERTYKEY { fmtid: DEVPKEY_Device_ContainerId.fmtid, pid: DEVPKEY_Device_ContainerId.pid };
        let mut out = vec![];
        for i in 0..all.GetCount()? {
            let one = || -> Result<(u128, String)> {
                let d = all.Item(i)?;
                let of = PropVariantToGUID(&d.OpenPropertyStore(STGM_READ)?.GetValue(&raw const key)?)?;
                let behind = d.Activate::<IDeviceTopology>(CLSCTX_ALL, None)?.GetConnector(0)?.GetDeviceIdConnectedTo().map(take)?;
                Ok((of.to_u128(), behind))
            };
            if let Ok(s) = one()
                && s.1.to_lowercase().contains("bth")
                && !out.contains(&s)
            {
                out.push(s);
            }
        }
        Ok(out)
    }
}

/// Connects or lets go of the sound of a device: the only kind Windows can be asked for.
pub fn connect(container: u128, on: bool) -> bool {
    // SAFETY: the question and its length belong together; no answer is asked for.
    let one = |behind: &str| -> Result<()> {
        unsafe {
            let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let c: IKsControl = e.GetDevice(&HSTRING::from(behind))?.Activate(CLSCTX_ALL, None)?;
            let what = if on { KSPROPERTY_ONESHOT_RECONNECT } else { KSPROPERTY_ONESHOT_DISCONNECT };
            let mut ask = KSIDENTIFIER::default();
            ask.Anonymous.Anonymous = KSIDENTIFIER_0_0 { Set: KSPROPSETID_BtAudio, Id: what.0.cast_unsigned(), Flags: KSPROPERTY_TYPE_GET };
            let mut n = 0;
            c.KsProperty(&raw const ask, size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &raw mut n)
        }
    };
    sounds().unwrap_or_default().iter().filter(|s| container != 0 && s.0 == container).fold(false, |any, s| one(&s.1).is_ok() || any)
}

/// Looks around for devices that can be paired, until `turn` moves on or half a minute is over.
pub fn search(turn: &AtomicU32, mine: u32, found: impl Fn(Device) + Send + Sync + 'static) {
    let found = Arc::new(found);
    let watch = |selector: Result<HSTRING>| -> Result<DeviceWatcher> {
        let w = DeviceInformation::CreateWatcherAqsFilterAndAdditionalProperties(&selector?, &wanted())?;
        let f = Arc::clone(&found);
        w.Added(&TypedEventHandler::new(move |_, d: Ref<DeviceInformation>| {
            if let Some(d) = d.as_ref().and_then(describe).filter(|d| !d.name.is_empty()) {
                f(d);
            }
            Ok(())
        }))?;
        // Without somebody for these two, Windows says nothing after the first ones.
        w.Updated(&TypedEventHandler::new(|_, _| Ok(())))?;
        w.Removed(&TypedEventHandler::new(|_, _| Ok(())))?;
        w.Start()?;
        Ok(w)
    };
    let watchers = [watch(BluetoothDevice::GetDeviceSelectorFromPairingState(false)), watch(BluetoothLEDevice::GetDeviceSelectorFromPairingState(false))];
    let end = Instant::now() + Duration::from_secs(30);
    while turn.load(Relaxed) == mine && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    for w in watchers.into_iter().flatten() {
        let _ = w.Stop();
    }
}

/// What a device asks while it is paired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asks {
    /// This number is typed on the device; nothing to answer.
    Type(String),
    /// The same number stands on the device: yes or no.
    Same(String),
    /// The number on the device, or in its booklet.
    Number,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paired {
    Yes,
    /// It does not wait to be paired.
    NotReady,
    /// Refused, or the number was not the right one.
    Refused,
    No,
}

/// Pairs. `ask` waits for the person: `Some` with the number, or with nothing in it for yes.
pub fn pair(id: &str, ask: impl Fn(Asks) -> Option<String> + Send + 'static) -> Paired {
    let go = || -> Result<DevicePairingResultStatus> {
        let custom = DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))?.join()?.Pairing()?.Custom()?;
        let token = custom.PairingRequested(&TypedEventHandler::new(move |_, a: Ref<DevicePairingRequestedEventArgs>| {
            let a = a.ok()?;
            match a.PairingKind()? {
                // Pressing the button here was the yes.
                DevicePairingKinds::ConfirmOnly => a.Accept()?,
                DevicePairingKinds::DisplayPin => {
                    ask(Asks::Type(a.Pin()?.to_string()));
                    a.Accept()?;
                }
                DevicePairingKinds::ConfirmPinMatch => {
                    if ask(Asks::Same(a.Pin()?.to_string())).is_some() {
                        a.Accept()?;
                    }
                }
                DevicePairingKinds::ProvidePin => {
                    if let Some(n) = ask(Asks::Number) {
                        a.AcceptWithPin(&HSTRING::from(n))?;
                    }
                }
                _ => {}
            }
            Ok(())
        }))?;
        let kinds = DevicePairingKinds::ConfirmOnly | DevicePairingKinds::DisplayPin | DevicePairingKinds::ConfirmPinMatch | DevicePairingKinds::ProvidePin;
        let done = custom.PairAsync(kinds)?.join()?.Status();
        let _ = custom.RemovePairingRequested(token);
        done
    };
    match go() {
        Ok(DevicePairingResultStatus::Paired | DevicePairingResultStatus::AlreadyPaired) => Paired::Yes,
        Ok(DevicePairingResultStatus::NotReadyToPair | DevicePairingResultStatus::ConnectionRejected) => Paired::NotReady,
        Ok(DevicePairingResultStatus::AuthenticationFailure | DevicePairingResultStatus::AuthenticationTimeout | DevicePairingResultStatus::InvalidCeremonyData | DevicePairingResultStatus::PairingCanceled | DevicePairingResultStatus::RejectedByHandler) => Paired::Refused,
        _ => Paired::No,
    }
}

/// Forgets a device, both ways it may speak.
pub fn forget(address: &str) -> bool {
    let mut all = find(BluetoothDevice::GetDeviceSelectorFromPairingState(true));
    all.extend(find(BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)));
    let mut any = false;
    for d in all.iter().filter(|d| d.address == address) {
        let one = || DeviceInformation::CreateFromIdAsync(&HSTRING::from(d.id.as_str()))?.join()?.Pairing()?.UnpairAsync()?.join()?.Status();
        if !matches!(one(), Ok(DeviceUnpairingResultStatus::Unpaired | DeviceUnpairingResultStatus::AlreadyUnpaired)) {
            return false;
        }
        any = true;
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str, connected: bool) -> Device {
        Device { id: id.into(), address: address(id), name: name.into(), connected, ..Default::default() }
    }

    #[test]
    fn one_device_that_speaks_both_ways_is_one_row() {
        let all = vec![
            device("Bluetooth#Bluetooth00:11:22:33:44:55-aa:bb:cc:dd:ee:01", "Căști", false),
            device("BluetoothLE#BluetoothLE00:11:22:33:44:55-aa:bb:cc:dd:ee:01", "LE-Căști", true),
            device("BluetoothLE#BluetoothLE00:11:22:33:44:55-aa:bb:cc:dd:ee:02", "", true),
            device("Bluetooth#Bluetooth00:11:22:33:44:55-aa:bb:cc:dd:ee:03", "Mouse", false),
        ];
        let out = join(all);
        assert_eq!(out.iter().map(|d| (d.name.as_str(), d.connected)).collect::<Vec<_>>(), [("Căști", true), ("Mouse", false)]);
    }

    #[test]
    fn kinds_are_told_by_their_words() {
        let of = |s: &str| kind(&[s.to_owned()]);
        assert_eq!(of("Audio.Headphone"), Kind::Ears);
        assert_eq!(of("Input.Mouse"), Kind::Hand);
        assert_eq!(of("Communication.Phone.Smartphone"), Kind::Phone);
        assert_eq!(of(""), Kind::Other);
    }

    #[test]
    fn an_odd_id_is_its_own_address() {
        assert_eq!(address("Bluetooth#Bluetooth00:11:22:33:44:55-AA:bb:cc:dd:ee:ff"), "aa:bb:cc:dd:ee:ff");
        assert_eq!(address("altceva-1"), "altceva-1");
    }

    /// Only reads; a computer without Bluetooth is fine too.
    #[test]
    fn known_devices_have_a_name_and_one_row() {
        // SAFETY: once, on this thread.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let all = known();
        for (i, d) in all.iter().enumerate() {
            assert!(!d.name.is_empty() && all[..i].iter().all(|o| o.address != d.address));
        }
    }
}
