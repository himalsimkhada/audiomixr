//! Talks to Windows: lists devices and apps, sets volume, moves apps.

use crate::app_info;
use crate::engine::{Backend, Loudness};
use crate::model::{AppInfo, Device, Level, Session, Snapshot, exe_from_session_id};
use crate::worker::Message;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::c_void,
    ptr::null,
    sync::mpsc::Sender,
};
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::PROPERTYKEY,
        Media::Audio::{Endpoints::IAudioMeterInformation, *},
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ},
            WinRT::{RO_INIT_MULTITHREADED, RoGetActivationFactory, RoInitialize},
        },
    },
    core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, PWSTR, Ref, Result, implement},
};

pub struct WindowsAudio {
    enumerator: IMMDeviceEnumerator,
    _listener: IMMNotificationClient,
    router: std::result::Result<Router, String>,
    volumes: HashMap<String, ISimpleAudioVolume>,
    /// For each playing stream: the exe name and its loudness meter. Kept from
    /// one check to the next, so that the readings go on without a break.
    meters: HashMap<String, (String, IAudioMeterInformation)>,
    /// Kept open per device, because Windows only announces new apps on these.
    managers: HashMap<String, Manager>,
    /// Reading a name is slow, so it is done once per device.
    device_names: HashMap<String, String>,
    changes: Sender<Message>,
    /// Names and icons, looked up once per app.
    apps: BTreeMap<String, AppInfo>,
}

impl WindowsAudio {
    /// Must be created and used on the same thread.
    pub fn new(changes: Sender<Message>) -> std::result::Result<Self, String> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED).map_err(text)?;
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(text)?;
            let listener: IMMNotificationClient = DeviceListener(changes.clone()).into();
            // Without announcements the regular check still finds everything.
            let _ = enumerator.RegisterEndpointNotificationCallback(&listener);
            Ok(Self {
                enumerator,
                _listener: listener,
                router: Router::new().map_err(text),
                volumes: HashMap::new(),
                meters: HashMap::new(),
                managers: HashMap::new(),
                device_names: HashMap::new(),
                changes,
                apps: BTreeMap::new(),
            })
        }
    }

    unsafe fn read(&mut self) -> Result<Snapshot> {
        unsafe {
            let mut snapshot = Snapshot::default();
            self.volumes.clear();
            let mut old_meters = std::mem::take(&mut self.meters);
            let devices = self
                .enumerator
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for i in 0..devices.GetCount()? {
                // A device can vanish while we look at it; skip it, not the rest.
                let Ok(device) = devices.Item(i) else {
                    continue;
                };
                let Ok(id) = device.GetId().map(|s| take_string(s)) else {
                    continue;
                };
                let name = match self.device_names.get(&id) {
                    Some(name) => name.clone(),
                    None => {
                        let name = device
                            .OpenPropertyStore(STGM_READ)
                            .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
                            .map(|value| value.to_string());
                        if let Ok(name) = &name {
                            self.device_names.insert(id.clone(), name.clone());
                        }
                        name.unwrap_or_else(|_| "Unknown device".into())
                    }
                };
                if self
                    .read_sessions(&id, &device, &mut old_meters, &mut snapshot.sessions)
                    .is_err()
                {
                    self.managers.remove(&id); // start afresh next time
                }
                snapshot.devices.push(Device { id, name });
            }
            snapshot.default_device = self
                .enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .and_then(|device| device.GetId())
                .map(|id| take_string(id))
                .ok(); // there may be none
            // Unplugged devices: forget them, and read the name again later.
            let present = |id: &String| snapshot.devices.iter().any(|d| d.id == *id);
            self.managers.retain(|id, _| present(id));
            self.device_names.retain(|id, _| present(id));
            snapshot
                .sessions
                .sort_by(|a, b| (&a.exe, &a.id).cmp(&(&b.exe, &b.id)));
            for s in &snapshot.sessions {
                let info = self
                    .apps
                    .entry(s.exe.clone())
                    .or_insert_with(|| app_info::look_up(s.pid, &s.exe));
                snapshot
                    .apps
                    .entry(s.exe.clone())
                    .or_insert_with(|| info.clone());
            }
            Ok(snapshot)
        }
    }

    unsafe fn read_sessions(
        &mut self,
        id: &str,
        device: &IMMDevice,
        old_meters: &mut HashMap<String, (String, IAudioMeterInformation)>,
        out: &mut Vec<Session>,
    ) -> Result<()> {
        unsafe {
            if !self.managers.contains_key(id) {
                let manager = Manager::new(device, self.changes.clone())?;
                self.managers.insert(id.to_owned(), manager);
            }
            let sessions = self.managers[id].manager.GetSessionEnumerator()?;
            for i in 0..sessions.GetCount()? {
                if let Ok(Some((session, volume))) = read_session(&sessions, i) {
                    if session.playing {
                        let meter = old_meters.remove(&session.id).or_else(|| {
                            let meter = volume.cast().ok()?;
                            Some((session.exe.clone(), meter))
                        });
                        if let Some(meter) = meter {
                            self.meters.insert(session.id.clone(), meter);
                        }
                    }
                    self.volumes.insert(session.id.clone(), volume);
                    out.push(session);
                }
            }
            Ok(())
        }
    }
}

/// A device's list of apps, with announcements of new ones.
struct Manager {
    manager: IAudioSessionManager2,
    listener: IAudioSessionNotification,
}

impl Manager {
    unsafe fn new(device: &IMMDevice, changes: Sender<Message>) -> Result<Self> {
        unsafe {
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let listener: IAudioSessionNotification = SessionListener(changes).into();
            // Without announcements the regular check still finds everything.
            let _ = manager.RegisterSessionNotification(&listener);
            Ok(Self { manager, listener })
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        let _ = unsafe { self.manager.UnregisterSessionNotification(&self.listener) };
    }
}

/// Windows calls these on its own threads and they must return at once, so
/// they only pass word to the worker.
#[implement(IAudioSessionNotification)]
struct SessionListener(Sender<Message>);

impl IAudioSessionNotification_Impl for SessionListener_Impl {
    fn OnSessionCreated(&self, _session: Ref<IAudioSessionControl>) -> Result<()> {
        let _ = self.0.send(Message::AudioChanged);
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceListener(Sender<Message>);

impl IMMNotificationClient_Impl for DeviceListener_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> Result<()> {
        let _ = self.0.send(Message::AudioChanged);
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> Result<()> {
        let _ = self.0.send(Message::AudioChanged);
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> Result<()> {
        let _ = self.0.send(Message::AudioChanged);
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _id: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eMultimedia {
            let _ = self.0.send(Message::AudioChanged);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

unsafe fn read_session(
    sessions: &IAudioSessionEnumerator,
    index: i32,
) -> Result<Option<(Session, ISimpleAudioVolume)>> {
    unsafe {
        let control: IAudioSessionControl2 = sessions.GetSession(index)?.cast()?;
        let state = control.GetState()?;
        // S_OK means "yes, these are the system sounds"; S_FALSE means no.
        if state == AudioSessionStateExpired || control.IsSystemSoundsSession() == HRESULT(0) {
            return Ok(None);
        }
        let pid = control.GetProcessId()?;
        // Not every session id holds a path, so fall back to asking the process.
        // Never skip an app only because its name is unreadable.
        let exe = control
            .GetSessionIdentifier()
            .ok()
            .and_then(|id| exe_from_session_id(&take_string(id)))
            .or_else(|| app_info::exe_name(pid))
            .unwrap_or_else(|| "unknown app".into());
        let volume: ISimpleAudioVolume = control.cast()?;
        let session = Session {
            id: control
                .GetSessionInstanceIdentifier()
                .map(|id| take_string(id))
                .unwrap_or_else(|_| format!("{exe} {pid}")),
            pid,
            exe,
            level: Level {
                volume: volume.GetMasterVolume()?,
                muted: volume.GetMute()?.as_bool(),
            },
            playing: state == AudioSessionStateActive,
        };
        Ok((pid != 0).then_some((session, volume)))
    }
}

impl Backend for WindowsAudio {
    fn snapshot(&mut self) -> std::result::Result<Snapshot, String> {
        unsafe { self.read() }.map_err(text)
    }

    fn set_route(&mut self, pid: u32, device: Option<&str>) -> std::result::Result<bool, String> {
        let router = self.router.as_ref().map_err(Clone::clone)?;
        router.set(pid, device).map_err(text)
    }

    fn set_default_device(&mut self, device: &str) -> std::result::Result<(), String> {
        set_default_device(device).map_err(text)
    }

    fn set_level(&mut self, id: &str, level: Level) -> std::result::Result<(), String> {
        let volume = self.volumes.get(id).ok_or("The app stopped playing")?;
        unsafe {
            volume.SetMasterVolume(level.volume, null()).map_err(text)?;
            volume.SetMute(level.muted, null()).map_err(text)
        }
    }

    fn loudness(&mut self) -> Loudness {
        let meters = LoudnessMeters(self.meters.values().cloned().collect());
        Box::new(move || meters.read())
    }
}

struct LoudnessMeters(Vec<(String, IAudioMeterInformation)>);

/// Everything here is made on a thread that joined the multithreaded
/// apartment, whose objects may be used from any other thread in it. Threads
/// that join none, like the one for the lines, count as part of it.
unsafe impl Send for LoudnessMeters {}

impl LoudnessMeters {
    fn read(&self) -> Vec<(String, f32)> {
        let read = |meter: &IAudioMeterInformation| unsafe { meter.GetPeakValue() };
        self.0
            .iter()
            .map(|(exe, meter)| (exe.clone(), read(meter).unwrap_or(0.0)))
            .collect()
    }
}

/// The per-app output setting behind Settings > Sound > Volume mixer.
///
/// Microsoft does not document this interface. The ids and method order match
/// EarTrumpet's `IAudioPolicyConfigFactoryVariantFor21H2` and `...ForDownlevel`.
struct Router(IUnknown);

#[repr(C)]
struct RouterVtable {
    /// IUnknown (3), IInspectable (3), then 19 methods we do not use.
    _unused: [usize; 25],
    set_persisted_default_endpoint: unsafe extern "system" fn(
        this: *mut c_void,
        pid: u32,
        flow: EDataFlow,
        role: ERole,
        device: *mut c_void, // HSTRING, null to clear
    ) -> HRESULT,
    get_persisted_default_endpoint: unsafe extern "system" fn(
        this: *mut c_void,
        pid: u32,
        flow: EDataFlow,
        role: ERole,
        device: *mut *mut c_void, // HSTRING, which the caller frees
    ) -> HRESULT,
}

const ROUTER_IDS: [GUID; 2] = [
    GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324), // Windows 10 21H2+, 11
    GUID::from_u128(0x2a59116d_6c4f_45e0_a74f_707e3fef9258), // older Windows 10
];

impl Router {
    fn new() -> Result<Self> {
        unsafe {
            let class = HSTRING::from("Windows.Media.Internal.AudioPolicyConfig");
            let factory: IUnknown = RoGetActivationFactory(&class)?;
            let mut last = HRESULT(0);
            for id in &ROUTER_IDS {
                let mut raw = std::ptr::null_mut();
                last = factory.query(id, &mut raw);
                if last.is_ok() && !raw.is_null() {
                    return Ok(Self(IUnknown::from_raw(raw)));
                }
            }
            Err(last.into())
        }
    }

    /// Returns whether anything had to be changed.
    fn set(&self, pid: u32, device: Option<&str>) -> Result<bool> {
        let id = device.map_or_else(HSTRING::new, |id| {
            HSTRING::from(format!(
                r"\\?\SWD#MMDEVAPI#{id}#{{e6327cad-dcec-4949-ae8a-991e976a79d2}}"
            ))
        });
        unsafe {
            let this = self.0.as_raw();
            let vtable = *(this as *const *const RouterVtable);
            // An HSTRING is a single pointer. The callee copies what it needs
            // and `id` outlives both calls.
            let raw_id: *mut c_void = std::mem::transmute_copy(&id);
            let there = |role| {
                let mut raw = std::ptr::null_mut();
                let get = (*vtable).get_persisted_default_endpoint;
                let found = get(this, pid, eRender, role, &mut raw);
                // Takes over the string, so it is freed.
                let current: HSTRING = std::mem::transmute(raw);
                found.is_ok()
                    && current
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&id.to_string_lossy())
            };
            // Even choosing the same output again makes some apps start over.
            if there(eMultimedia) && there(eConsole) {
                return Ok(false);
            }
            for role in [eMultimedia, eConsole] {
                ((*vtable).set_persisted_default_endpoint)(this, pid, eRender, role, raw_id)
                    .ok()?;
            }
        }
        Ok(true)
    }
}

/// The start of `IPolicyConfig`, behind the output choice in Windows' own sound
/// settings. Not documented either; this matches EarTrumpet's
/// `IPolicyConfigWin7`, which has held from Windows 7 to 11.
#[repr(C)]
struct PolicyConfigVtable {
    /// IUnknown (3), then 10 methods we do not use.
    _unused: [usize; 13],
    set_default_endpoint:
        unsafe extern "system" fn(this: *mut c_void, device: PCWSTR, role: ERole) -> HRESULT,
}

const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

fn set_default_device(id: &str) -> Result<()> {
    let id = HSTRING::from(id);
    unsafe {
        let client: IUnknown = CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)?;
        let mut raw = std::ptr::null_mut();
        client.query(&POLICY_CONFIG, &mut raw).ok()?;
        let policy = IUnknown::from_raw(raw);
        let this = policy.as_raw();
        let vtable = *(this as *const *const PolicyConfigVtable);
        // The default for calls is a separate choice in Windows; leave it be.
        for role in [eMultimedia, eConsole] {
            ((*vtable).set_default_endpoint)(this, PCWSTR(id.as_ptr()), role).ok()?;
        }
    }
    Ok(())
}

/// Copies a string Windows allocated for us, then frees it.
pub unsafe fn take_string(s: PWSTR) -> String {
    unsafe {
        let copy = String::from_utf16_lossy(s.as_wide());
        CoTaskMemFree(Some(s.0 as *const c_void));
        copy
    }
}

fn text(e: windows::core::Error) -> String {
    format!("{} (0x{:08X})", e.message(), e.code().0)
}
