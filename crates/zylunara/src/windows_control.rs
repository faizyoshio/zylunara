//! Phase 5 system-control workers: volume/mute (Core Audio COM),
//! Windows dark/light mode (Personalize registry), Wi-Fi radio
//! (Native Wi-Fi), and brightness (WMI internal panel, DDC/CI
//! external monitors).
//!
//! Threading rule: every call into Windows system APIs happens on a
//! worker thread, never on the UI thread — DDC/CI and WMI can block
//! for hundreds of milliseconds, and a frozen shell is worse than a
//! slightly stale slider. Workers receive [`ControlCommand`]s over
//! channels and report [`ControlEvent`]s through a shared queue plus
//! a posted window message. COM callbacks only enqueue events; they
//! never draw.
//!
//! Honest limits (see docs/ARCHITECTURE.md): Bluetooth power and
//! Windows Focus have no documented Win32 API for unpackaged apps, so
//! they are deep-links in the UI, not toggles here. Windows
//! notification capture needs package identity and lives behind the
//! helper IPC gate, not in this file.
//!
//! windows-sys 0.59 does not expose the Core Audio / WMI COM
//! vtables, so the minimal documented vtable layouts are declared
//! here by hand. Only the slots actually called are typed; the rest
//! are opaque placeholders that keep slot order exact. GUIDs and
//! slot orders follow the public SDK headers (mmdeviceapi.h,
//! endpointvolume.h, wbemcli.h).

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows_sys::Win32::Media::Audio::AUDIO_VOLUME_NOTIFICATION_DATA;
use windows_sys::Win32::NetworkManagement::WiFi::{
    dot11_radio_state_off, dot11_radio_state_on, wlan_interface_state_connected,
    wlan_intf_opcode_current_connection, wlan_intf_opcode_radio_state, WlanCloseHandle,
    WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface, WlanSetInterface,
    WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST, WLAN_PHY_RADIO_STATE, WLAN_RADIO_STATE,
};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD,
};
use windows_sys::Win32::System::Variant::VariantClear;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

use zylunara_core::control::{
    brightness_percent_to_raw, brightness_raw_to_percent, volume_percent_to_scalar,
    volume_scalar_to_percent, ControlId, UnavailableReason, VolumeState,
};

/// Commands from the UI thread to the workers.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ControlCommand {
    /// Re-read every control (panel opened / external change hint).
    RefreshAll,
    SetVolume(u8),
    SetMute(bool),
    SetWifi(bool),
    SetDarkMode(bool),
    SetBrightness(u8),
    /// Default audio device changed: re-activate the endpoint.
    /// Internal (COM callback -> audio worker), never sent by the UI.
    ReacquireAudio,
    Shutdown,
}

/// Results/events from workers (and COM callbacks) to the UI thread.
/// `Err` carries the honest reason the control is unavailable; the
/// UI rolls optimistic changes back on `Failed`/error results.
#[derive(Debug, Clone)]
pub(crate) enum ControlEvent {
    Volume(Result<VolumeState, UnavailableReason>),
    Wifi(Result<(bool, Option<String>), UnavailableReason>),
    DarkMode(Result<bool, UnavailableReason>),
    Brightness(Result<(u8, Option<String>), UnavailableReason>),
    Failed(ControlId, UnavailableReason),
}

type EventQueue = Arc<Mutex<Vec<ControlEvent>>>;

#[derive(Clone)]
struct EventSink {
    queue: EventQueue,
    window: isize,
    message: u32,
    /// True while a wake-up message is already queued for the UI;
    /// coalesces PostMessage floods from chatty callbacks (M2).
    posted: Arc<AtomicBool>,
}

impl EventSink {
    fn push(&self, event: ControlEvent) {
        if let Ok(mut q) = self.queue.lock() {
            // Bounded, drop-OLDEST: the newest state is the one the
            // UI must end on; dropping the newest (the old behavior)
            // left stale slider values on screen (audit M2).
            while q.len() >= 256 {
                q.remove(0);
            }
            q.push(event);
        }
        if !self.posted.swap(true, Ordering::SeqCst) {
            // SAFETY: posting to our own shell window; if it is gone
            // the post simply fails and the queue drops with the app.
            unsafe {
                PostMessageW(self.window as HWND, self.message, 0, 0);
            }
        }
    }
}

/// Bounded latest-wins command queue (audit M1). Slider drags used
/// to queue dozens of stale SetBrightness/SetVolume commands on an
/// unbounded channel, each running slow WMI/DDC work in sequence.
/// Now a newer command of the same kind replaces the queued one,
/// the queue is capped, and Shutdown is never dropped.
#[derive(Clone)]
struct CommandQueue {
    inner: Arc<(Mutex<VecDeque<ControlCommand>>, Condvar)>,
}

impl CommandQueue {
    fn new() -> CommandQueue {
        CommandQueue {
            inner: Arc::new((Mutex::new(VecDeque::new()), Condvar::new())),
        }
    }

    fn push(&self, command: ControlCommand) {
        let (lock, cv) = &*self.inner;
        if let Ok(mut q) = lock.lock() {
            // Latest wins per kind: drop any queued command the new
            // one supersedes (same slider/toggle, or a stale refresh).
            let supersedes = |old: &ControlCommand| {
                matches!(
                    (old, &command),
                    (ControlCommand::SetVolume(_), ControlCommand::SetVolume(_))
                        | (ControlCommand::SetMute(_), ControlCommand::SetMute(_))
                        | (ControlCommand::SetWifi(_), ControlCommand::SetWifi(_))
                        | (
                            ControlCommand::SetDarkMode(_),
                            ControlCommand::SetDarkMode(_)
                        )
                        | (
                            ControlCommand::SetBrightness(_),
                            ControlCommand::SetBrightness(_)
                        )
                        | (ControlCommand::RefreshAll, ControlCommand::RefreshAll)
                        | (
                            ControlCommand::ReacquireAudio,
                            ControlCommand::ReacquireAudio
                        )
                        | (ControlCommand::Shutdown, ControlCommand::Shutdown)
                )
            };
            q.retain(|old| !supersedes(old));
            while q.len() >= 16 {
                // Never drop Shutdown to make room.
                match q
                    .iter()
                    .position(|c| !matches!(c, ControlCommand::Shutdown))
                {
                    Some(index) => {
                        q.remove(index);
                    }
                    None => break,
                }
            }
            q.push_back(command);
        }
        cv.notify_one();
    }

    fn pop(&self) -> ControlCommand {
        let (lock, cv) = &*self.inner;
        let mut q = match lock.lock() {
            Ok(q) => q,
            Err(poisoned) => poisoned.into_inner(),
        };
        loop {
            if let Some(command) = q.pop_front() {
                return command;
            }
            q = match cv.wait(q) {
                Ok(q) => q,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }
}

/// Handle the UI thread keeps: command queues + the event queue +
/// worker join handles (joined on quit so no COM callback can touch
/// freed state during process teardown — audit H1).
pub(crate) struct ControlWorkers {
    audio_tx: CommandQueue,
    system_tx: CommandQueue,
    sink: EventSink,
    handles: Vec<std::thread::JoinHandle<()>>,
}

impl ControlWorkers {
    pub(crate) fn send(&self, command: ControlCommand) {
        // Volume/mute go to the audio worker so a slow DDC/WMI call
        // can never delay them; everything else to the system worker.
        match command {
            ControlCommand::SetVolume(_) | ControlCommand::SetMute(_) => {
                self.audio_tx.push(command);
            }
            ControlCommand::RefreshAll | ControlCommand::Shutdown => {
                self.audio_tx.push(command);
                self.system_tx.push(command);
            }
            _ => self.system_tx.push(command),
        }
    }

    /// Drain queued events. The posted flag is cleared BEFORE taking
    /// the queue so a push racing the drain still posts a wake-up.
    pub(crate) fn take_events(&self) -> Vec<ControlEvent> {
        self.sink.posted.store(false, Ordering::SeqCst);
        self.sink
            .queue
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    /// Ask both workers to stop and join them. Bounded by the
    /// workers' own call timeouts (WMI Next is finite now); a worker
    /// stuck in a hung provider can delay exit, which is still
    /// safer than exiting mid-callback. Called once from quit().
    pub(crate) fn shutdown_and_join(mut self) {
        self.send(ControlCommand::Shutdown);
        // Join with a deadline: workers have finite call timeouts,
        // but a hung provider must not hang exit forever. A worker
        // still alive after the deadline is abandoned (process is
        // exiting; documented residual risk in ARCHITECTURE).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        for handle in self.handles.drain(..) {
            while !handle.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

/// Spawn both workers. They idle on the command queues (zero CPU)
/// and only wake for commands or OS callbacks.
pub(crate) fn spawn(window: isize, message: u32) -> ControlWorkers {
    let events: EventQueue = Arc::new(Mutex::new(Vec::new()));
    let sink = EventSink {
        queue: events,
        window,
        message,
        posted: Arc::new(AtomicBool::new(false)),
    };
    let audio_tx = CommandQueue::new();
    let system_tx = CommandQueue::new();
    let audio_sink = sink.clone();
    let system_sink = sink.clone();
    let wake_tx = audio_tx.clone();
    let audio_queue = audio_tx.clone();
    let system_queue = system_tx.clone();
    let handles = vec![
        std::thread::spawn(move || audio_worker(audio_queue, audio_sink, wake_tx)),
        std::thread::spawn(move || system_worker(system_queue, system_sink)),
    ];
    ControlWorkers {
        audio_tx,
        system_tx,
        sink,
        handles,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

// ---------------------------------------------------------------------------
// Minimal COM plumbing (IUnknown + typed vtable slots)
// ---------------------------------------------------------------------------

type HResult = i32;
const S_OK: HResult = 0;
const E_NOINTERFACE: HResult = 0x8000_4002u32 as i32;

#[repr(C)]
struct IUnknownVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HResult,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// Release a COM interface pointer obtained from Windows. Null-safe.
unsafe fn com_release(ptr: *mut c_void) {
    if !ptr.is_null() {
        let vtbl = *(ptr as *const *const IUnknownVtbl);
        ((*vtbl).release)(ptr);
    }
}

// ---------------------------------------------------------------------------
// Core Audio: IMMDeviceEnumerator / IMMDevice / IAudioEndpointVolume
// ---------------------------------------------------------------------------

// CLSID_MMDeviceEnumerator, IID_IMMDeviceEnumerator,
// IID_IMMNotificationClient, IID_IAudioEndpointVolume,
// IID_IAudioEndpointVolumeCallback (mmdeviceapi.h / endpointvolume.h).
const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID {
    data1: 0xBCDE_0395,
    data2: 0xE52F,
    data3: 0x467C,
    data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
};
const IID_MM_DEVICE_ENUMERATOR: GUID = GUID {
    data1: 0xA956_64D2,
    data2: 0x9614,
    data3: 0x4F35,
    data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
};
const IID_MM_NOTIFICATION_CLIENT: GUID = GUID {
    data1: 0x7991_EEC9,
    data2: 0x7E89,
    data3: 0x4D85,
    data4: [0x83, 0x90, 0x6C, 0x70, 0x3C, 0xEC, 0x60, 0xC0],
};
const IID_AUDIO_ENDPOINT_VOLUME: GUID = GUID {
    data1: 0x5CDF_2C82,
    data2: 0x841E,
    data3: 0x4546,
    data4: [0x97, 0x22, 0x0C, 0xF7, 0x40, 0x78, 0x22, 0x9A],
};
const IID_AUDIO_ENDPOINT_VOLUME_CALLBACK: GUID = GUID {
    data1: 0x6578_04FA,
    data2: 0xD6AD,
    data3: 0x4496,
    data4: [0x8A, 0x60, 0x35, 0x27, 0x52, 0xAF, 0x4F, 0x89],
};
const IID_IUNKNOWN: GUID = GUID {
    data1: 0,
    data2: 0,
    data3: 0,
    data4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46],
};

const E_RENDER: i32 = 0;
const E_MULTIMEDIA: i32 = 1;
const CLSCTX_ALL: u32 = 23;

#[repr(C)]
struct MMDeviceEnumeratorVtbl {
    unknown: IUnknownVtbl,
    enum_audio_endpoints: usize,
    get_default_audio_endpoint:
        unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> HResult,
    get_device: usize,
    register_endpoint_notification_callback:
        unsafe extern "system" fn(*mut c_void, *mut c_void) -> HResult,
    unregister_endpoint_notification_callback:
        unsafe extern "system" fn(*mut c_void, *mut c_void) -> HResult,
}

#[repr(C)]
struct MMDeviceVtbl {
    unknown: IUnknownVtbl,
    activate: unsafe extern "system" fn(
        *mut c_void,
        *const GUID,
        u32,
        *mut c_void,
        *mut *mut c_void,
    ) -> HResult,
    // OpenPropertyStore / GetId / GetState: not called.
}

#[repr(C)]
struct AudioEndpointVolumeVtbl {
    unknown: IUnknownVtbl,
    register_control_change_notify: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HResult,
    unregister_control_change_notify:
        unsafe extern "system" fn(*mut c_void, *mut c_void) -> HResult,
    get_channel_count: usize,
    set_master_volume_level: usize,
    set_master_volume_level_scalar:
        unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> HResult,
    get_master_volume_level: usize,
    get_master_volume_level_scalar: unsafe extern "system" fn(*mut c_void, *mut f32) -> HResult,
    set_channel_volume_level: usize,
    set_channel_volume_level_scalar: usize,
    get_channel_volume_level: usize,
    get_channel_volume_level_scalar: usize,
    set_mute: unsafe extern "system" fn(*mut c_void, i32, *const GUID) -> HResult,
    get_mute: unsafe extern "system" fn(*mut c_void, *mut i32) -> HResult,
}

/// Shared callback context: where to report, and how to wake the
/// audio worker when the default device changes.
struct CallbackCtx {
    sink: EventSink,
    wake: CommandQueue,
}

/// COM callback lifetime (audit H1): each callback object is an
/// `Arc` leaked via `Arc::into_raw` as the initial COM reference
/// (refcount 1, owned by `AudioState`). AddRef increments both the
/// COM refcount and the Arc strong count; Release decrements both
/// and the last release drops the Arc, freeing the object. Callback
/// entry points take a self-reference guard first, so an in-flight
/// callback keeps its object alive even if unregister+shutdown race
/// it on another thread. No Box is ever freed under a live callback.
///
/// IAudioEndpointVolumeCallback implementation (OnNotify only).
#[repr(C)]
struct VolumeCallback {
    vtbl: *const VolumeCallbackVtbl,
    refcount: AtomicU32,
    ctx: Arc<CallbackCtx>,
}

// SAFETY: the vtbl pointer is to a 'static table, the refcount is
// atomic, and the context is Arc-shared thread-safe state; COM may
// call these objects from MMDevice threads.
unsafe impl Send for VolumeCallback {}
unsafe impl Sync for VolumeCallback {}

#[repr(C)]
struct VolumeCallbackVtbl {
    unknown: IUnknownVtbl,
    on_notify:
        unsafe extern "system" fn(*mut c_void, *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> HResult,
}

unsafe extern "system" fn volume_query_interface(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_NOINTERFACE;
    }
    let iid = &*iid;
    if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_AUDIO_ENDPOINT_VOLUME_CALLBACK) {
        *out = this;
        volume_add_ref(this);
        S_OK
    } else {
        *out = ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn volume_add_ref(this: *mut c_void) -> u32 {
    let obj = &*(this as *const VolumeCallback);
    Arc::increment_strong_count(this as *const VolumeCallback);
    obj.refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn volume_release(this: *mut c_void) -> u32 {
    let obj = &*(this as *const VolumeCallback);
    let previous = obj.refcount.fetch_sub(1, Ordering::SeqCst);
    // Drop one Arc strong reference; the last one frees the object.
    // `obj` must not be touched after this line.
    drop(Arc::from_raw(this as *const VolumeCallback));
    previous.saturating_sub(1)
}

/// Self-reference guard for callback entry: keeps the object alive
/// for the whole callback body.
struct VolumeCallbackGuard(*const VolumeCallback);
impl Drop for VolumeCallbackGuard {
    fn drop(&mut self) {
        // SAFETY: balances the increment in `volume_guard`.
        unsafe {
            drop(Arc::from_raw(self.0));
        }
    }
}
unsafe fn volume_guard(this: *mut c_void) -> VolumeCallbackGuard {
    Arc::increment_strong_count(this as *const VolumeCallback);
    VolumeCallbackGuard(this as *const VolumeCallback)
}

unsafe extern "system" fn volume_on_notify(
    this: *mut c_void,
    data: *mut AUDIO_VOLUME_NOTIFICATION_DATA,
) -> HResult {
    if !data.is_null() {
        let _guard = volume_guard(this);
        let obj = &*(this as *const VolumeCallback);
        let data = &*data;
        obj.ctx.sink.push(ControlEvent::Volume(Ok(VolumeState {
            percent: volume_scalar_to_percent(data.fMasterVolume),
            muted: data.bMuted != 0,
        })));
    }
    S_OK
}

static VOLUME_CALLBACK_VTBL: VolumeCallbackVtbl = VolumeCallbackVtbl {
    unknown: IUnknownVtbl {
        query_interface: volume_query_interface,
        add_ref: volume_add_ref,
        release: volume_release,
    },
    on_notify: volume_on_notify,
};

/// IMMNotificationClient implementation. Only default-device changes
/// matter; the rest are acknowledged and ignored.
#[repr(C)]
struct DeviceCallback {
    vtbl: *const DeviceCallbackVtbl,
    refcount: AtomicU32,
    ctx: Arc<CallbackCtx>,
}

// SAFETY: same reasoning as VolumeCallback.
unsafe impl Send for DeviceCallback {}
unsafe impl Sync for DeviceCallback {}

#[repr(C)]
struct DeviceCallbackVtbl {
    unknown: IUnknownVtbl,
    on_device_state_changed: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> HResult,
    on_device_added: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult,
    on_device_removed: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult,
    on_default_device_changed:
        unsafe extern "system" fn(*mut c_void, i32, i32, *const u16) -> HResult,
    on_property_value_changed:
        unsafe extern "system" fn(*mut c_void, *const u16, *const PropertyKey) -> HResult,
}

unsafe extern "system" fn device_query_interface(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HResult {
    if iid.is_null() || out.is_null() {
        return E_NOINTERFACE;
    }
    let iid = &*iid;
    if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_MM_NOTIFICATION_CLIENT) {
        *out = this;
        device_add_ref(this);
        S_OK
    } else {
        *out = ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn device_add_ref(this: *mut c_void) -> u32 {
    let obj = &*(this as *const DeviceCallback);
    Arc::increment_strong_count(this as *const DeviceCallback);
    obj.refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn device_release(this: *mut c_void) -> u32 {
    let obj = &*(this as *const DeviceCallback);
    let previous = obj.refcount.fetch_sub(1, Ordering::SeqCst);
    // Drop one Arc strong reference; the last one frees the object.
    drop(Arc::from_raw(this as *const DeviceCallback));
    previous.saturating_sub(1)
}

struct DeviceCallbackGuard(*const DeviceCallback);
impl Drop for DeviceCallbackGuard {
    fn drop(&mut self) {
        // SAFETY: balances the increment in `device_guard`.
        unsafe {
            drop(Arc::from_raw(self.0));
        }
    }
}
unsafe fn device_guard(this: *mut c_void) -> DeviceCallbackGuard {
    Arc::increment_strong_count(this as *const DeviceCallback);
    DeviceCallbackGuard(this as *const DeviceCallback)
}

unsafe extern "system" fn device_ignored_id(_this: *mut c_void, _id: *const u16) -> HResult {
    S_OK
}

unsafe extern "system" fn device_ignored_state(
    _this: *mut c_void,
    _id: *const u16,
    _state: u32,
) -> HResult {
    S_OK
}

unsafe extern "system" fn device_default_changed(
    this: *mut c_void,
    flow: i32,
    _role: i32,
    _id: *const u16,
) -> HResult {
    if flow == E_RENDER {
        let _guard = device_guard(this);
        let obj = &*(this as *const DeviceCallback);
        // Re-activation happens on the audio worker, not here:
        // callbacks must return promptly and never block MMDevice.
        obj.ctx.wake.push(ControlCommand::ReacquireAudio);
    }
    S_OK
}

/// PROPERTYKEY { GUID fmtid; DWORD pid }: a 20-byte aggregate, so
/// the x64 ABI passes it by reference even though the header
/// declares it by value (audit M10).
#[repr(C)]
struct PropertyKey {
    fmtid: GUID,
    pid: u32,
}

unsafe extern "system" fn device_ignored_property(
    _this: *mut c_void,
    _id: *const u16,
    _key: *const PropertyKey,
) -> HResult {
    S_OK
}

static DEVICE_CALLBACK_VTBL: DeviceCallbackVtbl = DeviceCallbackVtbl {
    unknown: IUnknownVtbl {
        query_interface: device_query_interface,
        add_ref: device_add_ref,
        release: device_release,
    },
    on_device_state_changed: device_ignored_state,
    on_device_added: device_ignored_id,
    on_device_removed: device_ignored_id,
    on_default_device_changed: device_default_changed,
    on_property_value_changed: device_ignored_property,
};

struct AudioState {
    enumerator: *mut c_void,
    endpoint_volume: *mut c_void,
    /// Arc-owned callback objects (see lifetime note above); the
    /// pointers carry AudioState's own COM reference, released in
    /// `shutdown` after unregistering.
    volume_callback: *mut VolumeCallback,
    device_callback: *mut DeviceCallback,
    device_registered: bool,
    volume_registered: bool,
}

impl AudioState {
    fn enumerator_vtbl(&self) -> &MMDeviceEnumeratorVtbl {
        // SAFETY: enumerator is a live IMMDeviceEnumerator or null;
        // callers check null first.
        unsafe { &**(self.enumerator as *const *const MMDeviceEnumeratorVtbl) }
    }
    fn volume_vtbl(&self) -> &AudioEndpointVolumeVtbl {
        // SAFETY: endpoint_volume is a live IAudioEndpointVolume or
        // null; callers check null first.
        unsafe { &**(self.endpoint_volume as *const *const AudioEndpointVolumeVtbl) }
    }

    /// (Re)activate the default render endpoint's volume interface.
    /// Safe to call on every refresh: unregisters the old callback,
    /// releases the old interface, activates the current default.
    fn activate(&mut self) -> Result<VolumeState, UnavailableReason> {
        // SAFETY: all pointers below are COM interfaces owned by this
        // state; every acquisition is checked before use and released
        // on every path.
        unsafe {
            if self.enumerator.is_null() {
                let mut enumerator: *mut c_void = ptr::null_mut();
                let hr = CoCreateInstance(
                    &CLSID_MM_DEVICE_ENUMERATOR,
                    ptr::null_mut(),
                    CLSCTX_INPROC_SERVER,
                    &IID_MM_DEVICE_ENUMERATOR,
                    &mut enumerator,
                );
                if hr < 0 || enumerator.is_null() {
                    return Err(UnavailableReason::NoDevice);
                }
                self.enumerator = enumerator;
                let vtbl = self.enumerator_vtbl();
                let hr = (vtbl.register_endpoint_notification_callback)(
                    self.enumerator,
                    self.device_callback as *mut c_void,
                );
                self.device_registered = hr >= 0;
            }
            if !self.endpoint_volume.is_null() {
                if self.volume_registered {
                    let vtbl = self.volume_vtbl();
                    (vtbl.unregister_control_change_notify)(
                        self.endpoint_volume,
                        self.volume_callback as *mut c_void,
                    );
                    self.volume_registered = false;
                }
                com_release(self.endpoint_volume);
                self.endpoint_volume = ptr::null_mut();
            }
            let mut device: *mut c_void = ptr::null_mut();
            let vtbl = self.enumerator_vtbl();
            let hr = (vtbl.get_default_audio_endpoint)(
                self.enumerator,
                E_RENDER,
                E_MULTIMEDIA,
                &mut device,
            );
            if hr < 0 || device.is_null() {
                return Err(UnavailableReason::NoDevice);
            }
            let device_vtbl = &**(device as *const *const MMDeviceVtbl);
            let mut volume: *mut c_void = ptr::null_mut();
            let hr = (device_vtbl.activate)(
                device,
                &IID_AUDIO_ENDPOINT_VOLUME,
                CLSCTX_ALL,
                ptr::null_mut(),
                &mut volume,
            );
            com_release(device);
            if hr < 0 || volume.is_null() {
                return Err(UnavailableReason::NoDevice);
            }
            self.endpoint_volume = volume;
            let vtbl = self.volume_vtbl();
            let hr = (vtbl.register_control_change_notify)(
                self.endpoint_volume,
                self.volume_callback as *mut c_void,
            );
            self.volume_registered = hr >= 0;
            self.read()
        }
    }

    fn read(&self) -> Result<VolumeState, UnavailableReason> {
        if self.endpoint_volume.is_null() {
            return Err(UnavailableReason::NoDevice);
        }
        // SAFETY: live interface, out-params are stack locals.
        unsafe {
            let vtbl = self.volume_vtbl();
            let mut scalar = 0.0f32;
            let mut muted = 0i32;
            let hr1 = (vtbl.get_master_volume_level_scalar)(self.endpoint_volume, &mut scalar);
            let hr2 = (vtbl.get_mute)(self.endpoint_volume, &mut muted);
            if hr1 < 0 || hr2 < 0 {
                return Err(UnavailableReason::Failed);
            }
            Ok(VolumeState {
                percent: volume_scalar_to_percent(scalar),
                muted: muted != 0,
            })
        }
    }

    fn set_volume(&mut self, percent: u8) -> Result<VolumeState, UnavailableReason> {
        if self.endpoint_volume.is_null() {
            self.activate()?;
        }
        // SAFETY: live interface; null event-context GUID is allowed.
        let hr = unsafe {
            let vtbl = self.volume_vtbl();
            (vtbl.set_master_volume_level_scalar)(
                self.endpoint_volume,
                volume_percent_to_scalar(percent),
                ptr::null(),
            )
        };
        if hr < 0 {
            // Device may have vanished; re-activate once and report
            // the real current value instead of discarding it, so
            // the UI never sits on a stale optimistic value (M11).
            return self.activate();
        }
        self.read()
    }

    fn set_mute(&mut self, muted: bool) -> Result<VolumeState, UnavailableReason> {
        if self.endpoint_volume.is_null() {
            self.activate()?;
        }
        // SAFETY: live interface; null event-context GUID is allowed.
        let hr = unsafe {
            let vtbl = self.volume_vtbl();
            (vtbl.set_mute)(self.endpoint_volume, i32::from(muted), ptr::null())
        };
        if hr < 0 {
            return self.activate();
        }
        self.read()
    }

    fn shutdown(&mut self) {
        // SAFETY: unregister before release, release before the
        // callback Boxes drop with this state.
        unsafe {
            if !self.endpoint_volume.is_null() {
                if self.volume_registered {
                    let vtbl = self.volume_vtbl();
                    (vtbl.unregister_control_change_notify)(
                        self.endpoint_volume,
                        self.volume_callback as *mut c_void,
                    );
                    self.volume_registered = false;
                }
                com_release(self.endpoint_volume);
                self.endpoint_volume = ptr::null_mut();
            }
            if !self.enumerator.is_null() {
                if self.device_registered {
                    let vtbl = self.enumerator_vtbl();
                    (vtbl.unregister_endpoint_notification_callback)(
                        self.enumerator,
                        self.device_callback as *mut c_void,
                    );
                    self.device_registered = false;
                }
                com_release(self.enumerator);
                self.enumerator = ptr::null_mut();
            }
            // Drop our own references last: any callback still in
            // flight holds its guard reference and frees the object
            // when it returns (audit H1).
            if !self.volume_callback.is_null() {
                com_release(self.volume_callback as *mut c_void);
                self.volume_callback = ptr::null_mut();
            }
            if !self.device_callback.is_null() {
                com_release(self.device_callback as *mut c_void);
                self.device_callback = ptr::null_mut();
            }
        }
    }
}

fn audio_worker(queue: CommandQueue, sink: EventSink, wake: CommandQueue) {
    // SAFETY: COM MTA for this dedicated thread; balanced below
    // only when initialization actually succeeded (audit M12).
    let com_hr = unsafe { CoInitializeEx(ptr::null(), 0) }; // COINIT_MULTITHREADED
    let ctx = Arc::new(CallbackCtx {
        sink: sink.clone(),
        wake,
    });
    let mut state = AudioState {
        enumerator: ptr::null_mut(),
        endpoint_volume: ptr::null_mut(),
        // Arc::into_raw: refcount 1 is AudioState's own reference.
        volume_callback: Arc::into_raw(Arc::new(VolumeCallback {
            vtbl: &VOLUME_CALLBACK_VTBL,
            refcount: AtomicU32::new(1),
            ctx: ctx.clone(),
        })) as *mut VolumeCallback,
        device_callback: Arc::into_raw(Arc::new(DeviceCallback {
            vtbl: &DEVICE_CALLBACK_VTBL,
            refcount: AtomicU32::new(1),
            ctx,
        })) as *mut DeviceCallback,
        device_registered: false,
        volume_registered: false,
    };
    sink.push(ControlEvent::Volume(state.activate()));
    loop {
        let command = queue.pop();
        match command {
            ControlCommand::RefreshAll => {
                // No callback churn on plain refresh: re-read the
                // live endpoint, re-activate only if it is gone or
                // the read fails (audit LOW).
                let result = if state.endpoint_volume.is_null() {
                    state.activate()
                } else {
                    state.read().or_else(|_| state.activate())
                };
                sink.push(ControlEvent::Volume(result));
            }
            ControlCommand::ReacquireAudio => {
                sink.push(ControlEvent::Volume(state.activate()));
            }
            ControlCommand::SetVolume(percent) => match state.set_volume(percent) {
                Ok(value) => sink.push(ControlEvent::Volume(Ok(value))),
                Err(reason) => sink.push(ControlEvent::Failed(ControlId::Volume, reason)),
            },
            ControlCommand::SetMute(muted) => match state.set_mute(muted) {
                Ok(value) => sink.push(ControlEvent::Volume(Ok(value))),
                Err(reason) => sink.push(ControlEvent::Failed(ControlId::Volume, reason)),
            },
            ControlCommand::Shutdown => break,
            _ => {}
        }
    }
    state.shutdown();
    if com_hr >= 0 {
        // SAFETY: balances a successful CoInitializeEx above.
        unsafe {
            CoUninitialize();
        }
    }
}

// ---------------------------------------------------------------------------
// System worker: dark mode, Wi-Fi, brightness
// ---------------------------------------------------------------------------

fn system_worker(queue: CommandQueue, sink: EventSink) {
    // SAFETY: COM MTA for WMI on this dedicated thread; balanced
    // below only when initialization succeeded (audit M12).
    let com_hr = unsafe { CoInitializeEx(ptr::null(), 0) }; // COINIT_MULTITHREADED
    let mut brightness = BrightnessCache::default();
    loop {
        let command = queue.pop();
        match command {
            ControlCommand::RefreshAll => {
                sink.push(ControlEvent::Wifi(wifi_read()));
                sink.push(ControlEvent::Brightness(brightness.read()));
            }
            ControlCommand::SetWifi(on) => match wifi_set(on) {
                Ok(value) => sink.push(ControlEvent::Wifi(Ok(value))),
                Err(reason) => sink.push(ControlEvent::Failed(ControlId::Wifi, reason)),
            },
            ControlCommand::SetDarkMode(dark) => match dark_mode_set(dark) {
                Ok(()) => sink.push(ControlEvent::DarkMode(Ok(dark))),
                Err(reason) => sink.push(ControlEvent::Failed(ControlId::DarkMode, reason)),
            },
            ControlCommand::SetBrightness(percent) => match brightness.set(percent) {
                Ok(value) => sink.push(ControlEvent::Brightness(Ok(value))),
                Err(reason) => sink.push(ControlEvent::Failed(ControlId::Brightness, reason)),
            },
            ControlCommand::Shutdown => break,
            _ => {}
        }
    }
    if com_hr >= 0 {
        // SAFETY: balances a successful CoInitializeEx above.
        unsafe {
            CoUninitialize();
        }
    }
}

/// Write Windows' own dark/light preference and broadcast the change
/// the way Settings does. This is Zylunara's only registry write
/// outside its settings file; it is user-initiated from the panel
/// toggle and documented in README/ARCHITECTURE.
fn dark_mode_set(dark: bool) -> Result<(), UnavailableReason> {
    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let mut key: HKEY = ptr::null_mut();
    // Open, never create: the Personalize key exists on every
    // Windows 11 install, and creating registry keys is more
    // invasive than this toggle warrants (audit M4).
    // SAFETY: subkey buffer outlives the call; key closed below.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE | KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if status != 0 || key.is_null() {
        return Err(UnavailableReason::Failed);
    }
    let read_value = |name: &str| -> Option<u32> {
        let name_w = wide(name);
        let mut value = 0u32;
        let mut size = 4u32;
        let mut kind = 0u32;
        // SAFETY: buffers outlive the call; type+size verified.
        let status = unsafe {
            RegQueryValueExW(
                key,
                name_w.as_ptr(),
                ptr::null(),
                &mut kind,
                &mut value as *mut u32 as *mut u8,
                &mut size,
            )
        };
        if status == 0 && kind == REG_DWORD && size == 4 {
            Some(value)
        } else {
            None
        }
    };
    let write_value = |name: &str, value: u32| -> bool {
        let name_w = wide(name);
        // SAFETY: name/value buffers outlive the call.
        let status = unsafe {
            RegSetValueExW(
                key,
                name_w.as_ptr(),
                0,
                REG_DWORD,
                &value as *const u32 as *const u8,
                4,
            )
        };
        status == 0
    };
    let names = ["AppsUseLightTheme", "SystemUsesLightTheme"];
    let originals = [read_value(names[0]), read_value(names[1])];
    let value: u32 = if dark { 0 } else { 1 }; // *UseLightTheme
    let wrote = [write_value(names[0], value), write_value(names[1], value)];
    // Read back: only report success when Windows actually holds
    // the new values in both places.
    let verified = wrote[0]
        && wrote[1]
        && read_value(names[0]) == Some(value)
        && read_value(names[1]) == Some(value);
    if !verified {
        // Roll back whichever half landed so Windows is never left
        // half-dark while the panel reports failure (audit M4).
        for (index, name) in names.iter().enumerate() {
            if wrote[index] {
                if let Some(original) = originals[index] {
                    let _ = write_value(name, original);
                }
            }
        }
        // SAFETY: key from RegOpenKeyExW above.
        unsafe {
            RegCloseKey(key);
        }
        return Err(UnavailableReason::Failed);
    }
    // SAFETY: key from RegOpenKeyExW above.
    unsafe {
        RegCloseKey(key);
    }
    // Tell running apps the immersive color set changed, exactly as
    // Windows Settings does; timeout so a hung app cannot stall us.
    let setting = wide("ImmersiveColorSet");
    let mut result = 0usize;
    // SAFETY: broadcast with a static string buffer; result ignored.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0 as WPARAM,
            setting.as_ptr() as LPARAM,
            SMTO_ABORTIFHUNG,
            1000,
            &mut result,
        );
    }
    Ok(())
}

// --- Native Wi-Fi -----------------------------------------------------------

struct WlanHandle(HWND);

impl Drop for WlanHandle {
    fn drop(&mut self) {
        // SAFETY: handle from WlanOpenHandle, closed exactly once.
        unsafe {
            WlanCloseHandle(self.0, ptr::null());
        }
    }
}

fn wlan_open() -> Result<WlanHandle, UnavailableReason> {
    let mut negotiated = 0u32;
    let mut handle: HWND = ptr::null_mut();
    // SAFETY: out-params are stack locals.
    let status = unsafe { WlanOpenHandle(2, ptr::null(), &mut negotiated, &mut handle) };
    if status != 0 || handle.is_null() {
        return Err(if status == 5 {
            UnavailableReason::PermissionDenied
        } else {
            UnavailableReason::NoDevice
        });
    }
    Ok(WlanHandle(handle))
}

/// First Wi-Fi interface GUID, if any adapter exists.
fn wlan_first_interface(handle: HWND) -> Result<GUID, UnavailableReason> {
    let mut list: *mut WLAN_INTERFACE_INFO_LIST = ptr::null_mut();
    // SAFETY: list freed with WlanFreeMemory on every path below.
    let status = unsafe { WlanEnumInterfaces(handle, ptr::null(), &mut list) };
    if status != 0 || list.is_null() {
        return Err(if status == 5 {
            UnavailableReason::PermissionDenied
        } else {
            UnavailableReason::NoDevice
        });
    }
    // SAFETY: list is a valid WLAN_INTERFACE_INFO_LIST from the API.
    let guid = unsafe {
        if (*list).dwNumberOfItems == 0 {
            None
        } else {
            Some((*list).InterfaceInfo[0].InterfaceGuid)
        }
    };
    // SAFETY: frees the API allocation above.
    unsafe {
        WlanFreeMemory(list as *const c_void);
    }
    guid.ok_or(UnavailableReason::NoDevice)
}

fn wifi_read() -> Result<(bool, Option<String>), UnavailableReason> {
    let handle = wlan_open()?;
    let interface = wlan_first_interface(handle.0)?;
    // Radio state: software state is what we can toggle; a hardware
    // switch / airplane mode wins and is reported honestly.
    let mut size = 0u32;
    let mut data: *mut c_void = ptr::null_mut();
    let mut value_type = 0i32;
    // SAFETY: data freed with WlanFreeMemory below when non-null.
    let status = unsafe {
        WlanQueryInterface(
            handle.0,
            &interface,
            wlan_intf_opcode_radio_state,
            ptr::null(),
            &mut size,
            &mut data,
            &mut value_type,
        )
    };
    if status != 0 || data.is_null() {
        return Err(if status == 5 {
            UnavailableReason::PermissionDenied
        } else {
            UnavailableReason::Failed
        });
    }
    // SAFETY: data points to a WLAN_RADIO_STATE of `size` bytes;
    // the PHY count is bounded by the reported buffer size, not
    // just by the struct capacity (audit LOW).
    let (software_on, hardware_on) = unsafe {
        let radio = &*(data as *const WLAN_RADIO_STATE);
        let fits = (size as usize).saturating_sub(4) / std::mem::size_of::<WLAN_PHY_RADIO_STATE>();
        let count = (radio.dwNumberOfPhys as usize).min(64).min(fits);
        let mut software_on = false;
        let mut hardware_on = false;
        for phy in &radio.PhyRadioState[..count] {
            software_on = software_on || phy.dot11SoftwareRadioState == dot11_radio_state_on;
            hardware_on = hardware_on || phy.dot11HardwareRadioState == dot11_radio_state_on;
        }
        (software_on, hardware_on)
    };
    // SAFETY: frees the API allocation above.
    unsafe {
        WlanFreeMemory(data);
    }
    if !hardware_on {
        return Err(UnavailableReason::HardwareSwitch);
    }
    let ssid = if software_on {
        wifi_ssid(handle.0, &interface)
    } else {
        None
    };
    Ok((software_on, ssid))
}

fn wifi_ssid(handle: HWND, interface: &GUID) -> Option<String> {
    let mut size = 0u32;
    let mut data: *mut c_void = ptr::null_mut();
    let mut value_type = 0i32;
    // SAFETY: data freed with WlanFreeMemory below when non-null.
    let status = unsafe {
        WlanQueryInterface(
            handle,
            interface,
            wlan_intf_opcode_current_connection,
            ptr::null(),
            &mut size,
            &mut data,
            &mut value_type,
        )
    };
    if status != 0
        || data.is_null()
        || (size as usize) < std::mem::size_of::<WLAN_CONNECTION_ATTRIBUTES>()
    {
        if !data.is_null() {
            // SAFETY: frees the API allocation above.
            unsafe {
                WlanFreeMemory(data);
            }
        }
        return None;
    }
    // SAFETY: data points to WLAN_CONNECTION_ATTRIBUTES.
    let ssid = unsafe {
        let attrs = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
        if attrs.isState != wlan_interface_state_connected {
            None
        } else {
            let ssid = &attrs.wlanAssociationAttributes.dot11Ssid;
            let len = (ssid.uSSIDLength as usize).min(32);
            let text = String::from_utf8_lossy(&ssid.ucSSID[..len]).into_owned();
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
    };
    // SAFETY: frees the API allocation above.
    unsafe {
        WlanFreeMemory(data);
    }
    ssid
}

fn wifi_set(on: bool) -> Result<(bool, Option<String>), UnavailableReason> {
    // Fail honestly before touching anything if a hardware switch
    // or airplane mode is in charge.
    match wifi_read() {
        Ok((current, ssid)) if current == on => return Ok((current, ssid)),
        Ok(_) => {}
        Err(reason) => return Err(reason),
    }
    let handle = wlan_open()?;
    let interface = wlan_first_interface(handle.0)?;
    let mut radio = WLAN_RADIO_STATE {
        dwNumberOfPhys: 1,
        PhyRadioState: [WLAN_PHY_RADIO_STATE {
            dwPhyIndex: 0,
            dot11SoftwareRadioState: if on {
                dot11_radio_state_on
            } else {
                dot11_radio_state_off
            },
            dot11HardwareRadioState: dot11_radio_state_on,
        }; 64],
    };
    // SAFETY: radio struct outlives the call; size is its exact size.
    let status = unsafe {
        WlanSetInterface(
            handle.0,
            &interface,
            wlan_intf_opcode_radio_state,
            std::mem::size_of::<WLAN_RADIO_STATE>() as u32,
            &mut radio as *mut WLAN_RADIO_STATE as *const c_void,
            ptr::null(),
        )
    };
    if status != 0 {
        return Err(if status == 5 {
            UnavailableReason::PermissionDenied
        } else {
            UnavailableReason::Failed
        });
    }
    // Radio changes apply asynchronously; give the stack a moment,
    // then report the real re-read state (external truth wins).
    std::thread::sleep(std::time::Duration::from_millis(350));
    wifi_read()
}

// --- Brightness: WMI internal panel, DDC/CI external ------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrightnessPath {
    Wmi,
    Ddc,
    None,
}

#[derive(Default)]
struct BrightnessCache {
    path: Option<BrightnessPath>,
    /// Label of the DDC monitor read last; `set` writes that same
    /// monitor or fails — never a different one (audit M3).
    ddc_label: Option<String>,
    /// When the path was last probed; a `None` path re-probes after
    /// a cooldown so a monitor plugged in later is found (M3).
    probed_at: Option<std::time::Instant>,
}

impl BrightnessCache {
    fn probe(&mut self) -> Result<(u8, Option<String>), UnavailableReason> {
        self.probed_at = Some(std::time::Instant::now());
        // Internal panel first (laptops), then DDC/CI.
        if let Ok(value) = wmi_brightness_read() {
            self.path = Some(BrightnessPath::Wmi);
            return Ok(value);
        }
        if let Ok(value) = ddc_brightness_read() {
            self.ddc_label = value.1.clone();
            self.path = Some(BrightnessPath::Ddc);
            return Ok(value);
        }
        self.path = Some(BrightnessPath::None);
        Err(UnavailableReason::NoDevice)
    }

    fn read(&mut self) -> Result<(u8, Option<String>), UnavailableReason> {
        match self.path {
            Some(BrightnessPath::Wmi) => match wmi_brightness_read() {
                Ok(value) => Ok(value),
                // Panel vanished / driver reset: fall through to a
                // fresh probe (which may land on DDC) instead of
                // reporting NoDevice forever.
                Err(_) => {
                    self.path = None;
                    self.probe()
                }
            },
            Some(BrightnessPath::Ddc) => match ddc_brightness_read() {
                Ok(value) => {
                    self.ddc_label = value.1.clone();
                    Ok(value)
                }
                Err(_) => {
                    self.path = None;
                    self.probe()
                }
            },
            Some(BrightnessPath::None) => {
                let stale = self
                    .probed_at
                    .map(|at| at.elapsed() >= std::time::Duration::from_secs(30))
                    .unwrap_or(true);
                if stale {
                    self.path = None;
                    self.probe()
                } else {
                    Err(UnavailableReason::NoDevice)
                }
            }
            None => self.probe(),
        }
    }

    fn set(&mut self, percent: u8) -> Result<(u8, Option<String>), UnavailableReason> {
        // Ensure the path is known; a failed read re-probes once
        // rather than failing the set outright (audit M3).
        if self.read().is_err() {
            self.path = None;
            self.probed_at = None;
            self.read()?;
        }
        let result = match self.path {
            Some(BrightnessPath::Wmi) => wmi_brightness_set(percent),
            Some(BrightnessPath::Ddc) => ddc_brightness_set(percent, self.ddc_label.as_deref()),
            _ => Err(UnavailableReason::NoDevice),
        };
        if result.is_err() {
            // Monitor may have been unplugged; re-probe next time.
            self.path = None;
            self.probed_at = None;
        }
        result
    }
}

// DDC/CI via Monitor Configuration API (dxva2.dll).

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _dc: HDC,
    _rect: *mut windows_sys::Win32::Foundation::RECT,
    data: LPARAM,
) -> i32 {
    let monitors = &mut *(data as *mut Vec<HMONITOR>);
    monitors.push(monitor);
    1 // continue enumeration
}

fn physical_monitors() -> Vec<PHYSICAL_MONITOR> {
    let mut monitors: Vec<HMONITOR> = Vec::new();
    // SAFETY: callback only pushes into `monitors`, which outlives
    // the synchronous enumeration.
    unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect_monitor),
            &mut monitors as *mut Vec<HMONITOR> as LPARAM,
        );
    }
    let mut physical: Vec<PHYSICAL_MONITOR> = Vec::new();
    for monitor in monitors {
        let mut count = 0u32;
        // SAFETY: count is a stack out-param.
        let ok = unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count) };
        if ok == 0 || count == 0 || count > 16 {
            continue;
        }
        let mut batch: Vec<PHYSICAL_MONITOR> = (0..count)
            .map(|_| PHYSICAL_MONITOR {
                hPhysicalMonitor: ptr::null_mut(),
                szPhysicalMonitorDescription: [0; 128],
            })
            .collect();
        // SAFETY: batch has room for `count` entries.
        let ok = unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, count, batch.as_mut_ptr()) };
        if ok != 0 {
            physical.extend(batch);
        }
    }
    physical
}

fn destroy_physical(physical: &[PHYSICAL_MONITOR]) {
    if !physical.is_empty() {
        // SAFETY: handles came from GetPhysicalMonitorsFromHMONITOR
        // and are destroyed exactly once here.
        unsafe {
            DestroyPhysicalMonitors(physical.len() as u32, physical.as_ptr());
        }
    }
}

fn monitor_label(monitor: &PHYSICAL_MONITOR) -> Option<String> {
    // PHYSICAL_MONITOR is packed; copy the description out first.
    let description = monitor.szPhysicalMonitorDescription;
    let end = description.iter().position(|&c| c == 0).unwrap_or(128);
    let text = String::from_utf16_lossy(&description[..end]);
    let text = text.trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn ddc_brightness_read() -> Result<(u8, Option<String>), UnavailableReason> {
    let physical = physical_monitors();
    let mut result = Err(UnavailableReason::NoDevice);
    for monitor in &physical {
        let (mut min, mut current, mut max) = (0u32, 0u32, 0u32);
        // SAFETY: live physical-monitor handle, stack out-params.
        let ok = unsafe {
            GetMonitorBrightness(monitor.hPhysicalMonitor, &mut min, &mut current, &mut max)
        };
        if ok != 0 && max > min {
            result = Ok((
                brightness_raw_to_percent(min, current, max),
                monitor_label(monitor),
            ));
            break;
        }
    }
    destroy_physical(&physical);
    result
}

fn ddc_brightness_set(
    percent: u8,
    only_label: Option<&str>,
) -> Result<(u8, Option<String>), UnavailableReason> {
    let physical = physical_monitors();
    let mut result = Err(UnavailableReason::NoDevice);
    for monitor in &physical {
        // Write only the monitor the slider is showing (audit M3).
        if let Some(label) = only_label {
            if monitor_label(monitor).as_deref() != Some(label) {
                continue;
            }
        }
        let (mut min, mut current, mut max) = (0u32, 0u32, 0u32);
        // SAFETY: live physical-monitor handle, stack out-params.
        let ok = unsafe {
            GetMonitorBrightness(monitor.hPhysicalMonitor, &mut min, &mut current, &mut max)
        };
        if ok == 0 || max <= min {
            continue;
        }
        let raw = brightness_percent_to_raw(min, percent, max);
        // SAFETY: live handle; raw clamped to [min, max] by core.
        let ok = unsafe { SetMonitorBrightness(monitor.hPhysicalMonitor, raw) };
        if ok == 0 {
            result = Err(UnavailableReason::Failed);
            if only_label.is_some() {
                break;
            }
            continue;
        }
        // Re-read: HDR/adaptive features may fight the slider, and
        // the UI must show the monitor's real value.
        let (mut min2, mut current2, mut max2) = (0u32, 0u32, 0u32);
        // SAFETY: live handle, stack out-params.
        let ok = unsafe {
            GetMonitorBrightness(
                monitor.hPhysicalMonitor,
                &mut min2,
                &mut current2,
                &mut max2,
            )
        };
        result = if ok != 0 && max2 > min2 {
            Ok((
                brightness_raw_to_percent(min2, current2, max2),
                monitor_label(monitor),
            ))
        } else {
            Ok((percent, monitor_label(monitor)))
        };
        break;
    }
    destroy_physical(&physical);
    result
}

// WMI (root\WMI, WmiMonitorBrightness / WmiMonitorBrightnessMethods).
// Minimal documented vtables from wbemcli.h; only called slots typed.

const CLSID_WBEM_LOCATOR: GUID = GUID {
    data1: 0x4590_F811,
    data2: 0x1D3A,
    data3: 0x11D0,
    data4: [0x89, 0x1F, 0x00, 0xAA, 0x00, 0x4B, 0x2E, 0x24],
};
const IID_WBEM_LOCATOR: GUID = GUID {
    data1: 0xDC12_A687,
    data2: 0x737F,
    data3: 0x11CF,
    data4: [0x88, 0x4D, 0x00, 0xAA, 0x00, 0x4B, 0x2E, 0x24],
};

type Bstr = *const u16;

#[repr(C)]
struct WbemLocatorVtbl {
    unknown: IUnknownVtbl,
    connect_server: unsafe extern "system" fn(
        *mut c_void,
        Bstr,
        Bstr,
        Bstr,
        Bstr,
        i32,
        Bstr,
        *mut c_void,
        *mut *mut c_void,
    ) -> HResult,
}

#[repr(C)]
struct WbemServicesVtbl {
    unknown: IUnknownVtbl,
    // OpenNamespace..CreateInstanceEnumAsync (slots 3..=19)
    _slots_3_19: [usize; 17],
    exec_query: unsafe extern "system" fn(
        *mut c_void,
        Bstr,
        Bstr,
        i32,
        *mut c_void,
        *mut *mut c_void,
    ) -> HResult,
    _exec_query_async: usize,
    _exec_notification_query: usize,
    _exec_notification_query_async: usize,
    exec_method: unsafe extern "system" fn(
        *mut c_void,
        Bstr,
        Bstr,
        i32,
        *mut c_void,
        *mut c_void,
        *mut *mut c_void,
        *mut *mut c_void,
    ) -> HResult,
}

#[repr(C)]
struct EnumWbemVtbl {
    unknown: IUnknownVtbl,
    _reset: usize,
    next: unsafe extern "system" fn(*mut c_void, i32, u32, *mut *mut c_void, *mut u32) -> HResult,
}

#[repr(C)]
struct WbemClassObjectVtbl {
    unknown: IUnknownVtbl,
    _get_qualifier_set: usize,
    get: unsafe extern "system" fn(
        *mut c_void,
        Bstr,
        i32,
        *mut windows_sys::Win32::System::Variant::VARIANT,
        *mut i32,
        *mut i32,
    ) -> HResult,
    put: unsafe extern "system" fn(
        *mut c_void,
        Bstr,
        i32,
        *mut windows_sys::Win32::System::Variant::VARIANT,
        i32,
    ) -> HResult,
    // Delete..GetObjectText (slots 6..=13)
    _slots_6_13: [usize; 8],
    _spawn_derived_class: usize,
    spawn_instance: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> HResult,
    // CompareTo..InheritsFrom (slots 16..=18)
    _slots_16_18: [usize; 3],
    get_method: unsafe extern "system" fn(
        *mut c_void,
        Bstr,
        i32,
        *mut *mut c_void,
        *mut *mut c_void,
    ) -> HResult,
}

fn bstr(text: &str) -> Bstr {
    let wide_text = wide(text);
    // SAFETY: wide_text is NUL-terminated and outlives the call.
    unsafe { windows_sys::Win32::Foundation::SysAllocString(wide_text.as_ptr()) }
}

fn free_bstr(text: Bstr) {
    if !text.is_null() {
        // SAFETY: text came from SysAllocString / a VARIANT we own.
        unsafe {
            windows_sys::Win32::Foundation::SysFreeString(text);
        }
    }
}

fn bstr_to_string(text: Bstr) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // BSTRs are length-prefixed; scan for NUL with a hard bound so a
    // malformed value cannot walk memory.
    let mut len = 0usize;
    // SAFETY: text is a live BSTR; bounded scan.
    unsafe {
        while len < 4096 && *text.add(len) != 0 {
            len += 1;
        }
        Some(String::from_utf16_lossy(std::slice::from_raw_parts(
            text, len,
        )))
    }
}

/// Connect to root\WMI. Caller releases the returned services ptr.
fn wmi_connect() -> Option<*mut c_void> {
    // SAFETY: COM calls with checked results; locator released here,
    // services ownership passes to the caller.
    unsafe {
        let mut locator: *mut c_void = ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_WBEM_LOCATOR,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_WBEM_LOCATOR,
            &mut locator,
        );
        if hr < 0 || locator.is_null() {
            return None;
        }
        let vtbl = &**(locator as *const *const WbemLocatorVtbl);
        let namespace = bstr(r"ROOT\WMI");
        if namespace.is_null() {
            com_release(locator);
            return None;
        }
        let mut services: *mut c_void = ptr::null_mut();
        let hr = (vtbl.connect_server)(
            locator,
            namespace,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut services,
        );
        free_bstr(namespace);
        com_release(locator);
        if hr < 0 || services.is_null() {
            return None;
        }
        // WMI requires impersonation-level proxy blanket; failure
        // here would otherwise masquerade as "no device" (M12).
        let hr = CoSetProxyBlanket(
            services,
            10, // RPC_C_AUTHN_WINNT
            0,  // RPC_C_AUTHZ_NONE
            ptr::null(),
            windows_sys::Win32::System::Com::RPC_C_AUTHN_LEVEL_CALL,
            windows_sys::Win32::System::Com::RPC_C_IMP_LEVEL_IMPERSONATE,
            ptr::null(),
            0, // EOAC_NONE
        );
        if hr < 0 {
            com_release(services);
            return None;
        }
        Some(services)
    }
}

/// First object matching a WQL query, or None. Caller releases it.
fn wmi_first(services: *mut c_void, query: &str) -> Option<*mut c_void> {
    // SAFETY: checked COM calls; enumerator released here, object
    // ownership passes to the caller.
    unsafe {
        let vtbl = &**(services as *const *const WbemServicesVtbl);
        let language = bstr("WQL");
        let query_bstr = bstr(query);
        if language.is_null() || query_bstr.is_null() {
            free_bstr(language);
            free_bstr(query_bstr);
            return None;
        }
        let mut enumerator: *mut c_void = ptr::null_mut();
        // WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY
        let hr = (vtbl.exec_query)(
            services,
            language,
            query_bstr,
            0x20 | 0x10,
            ptr::null_mut(),
            &mut enumerator,
        );
        free_bstr(language);
        free_bstr(query_bstr);
        if hr < 0 || enumerator.is_null() {
            return None;
        }
        let enum_vtbl = &**(enumerator as *const *const EnumWbemVtbl);
        let mut object: *mut c_void = ptr::null_mut();
        let mut returned = 0u32;
        // Finite timeout (audit M1): a hung WMI provider must not
        // wedge the system worker — and with it Wi-Fi/dark-mode and
        // the Shutdown command — forever. 3 s is generous for a
        // local class enumeration; on timeout we report NoDevice
        // and the brightness cache re-probes later.
        let hr = (enum_vtbl.next)(enumerator, 3000, 1, &mut object, &mut returned);
        com_release(enumerator);
        if hr < 0 || returned == 0 || object.is_null() {
            return None;
        }
        Some(object)
    }
}

fn wmi_get_u8(object: *mut c_void, name: &str) -> Option<u8> {
    // SAFETY: checked COM call; VARIANT cleared on every path.
    unsafe {
        let vtbl = &**(object as *const *const WbemClassObjectVtbl);
        let name_bstr = bstr(name);
        if name_bstr.is_null() {
            return None;
        }
        let mut value: windows_sys::Win32::System::Variant::VARIANT = std::mem::zeroed();
        let hr = (vtbl.get)(
            object,
            name_bstr,
            0,
            &mut value,
            ptr::null_mut(),
            ptr::null_mut(),
        );
        free_bstr(name_bstr);
        if hr < 0 {
            return None;
        }
        let vt = value.Anonymous.Anonymous.vt;
        let result = if vt == 17 {
            // VT_UI1
            Some(value.Anonymous.Anonymous.Anonymous.bVal)
        } else if vt == 3 {
            // VT_I4
            let v = value.Anonymous.Anonymous.Anonymous.lVal;
            u8::try_from(v.clamp(0, 100)).ok()
        } else {
            None
        };
        VariantClear(&mut value);
        result
    }
}

fn wmi_get_string(object: *mut c_void, name: &str) -> Option<String> {
    // SAFETY: checked COM call; VARIANT cleared on every path.
    unsafe {
        let vtbl = &**(object as *const *const WbemClassObjectVtbl);
        let name_bstr = bstr(name);
        if name_bstr.is_null() {
            return None;
        }
        let mut value: windows_sys::Win32::System::Variant::VARIANT = std::mem::zeroed();
        let hr = (vtbl.get)(
            object,
            name_bstr,
            0,
            &mut value,
            ptr::null_mut(),
            ptr::null_mut(),
        );
        free_bstr(name_bstr);
        if hr < 0 {
            return None;
        }
        let result = if value.Anonymous.Anonymous.vt == 8 {
            // VT_BSTR
            bstr_to_string(value.Anonymous.Anonymous.Anonymous.bstrVal)
        } else {
            None
        };
        VariantClear(&mut value);
        result
    }
}

fn wmi_brightness_read() -> Result<(u8, Option<String>), UnavailableReason> {
    let services = wmi_connect().ok_or(UnavailableReason::NoDevice)?;
    let object = wmi_first(
        services,
        "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active=TRUE",
    );
    let result = match object {
        Some(object) => {
            let value = wmi_get_u8(object, "CurrentBrightness");
            // SAFETY: object from wmi_first, released exactly once.
            unsafe { com_release(object) };
            match value {
                Some(percent) => Ok((percent.min(100), None)),
                None => Err(UnavailableReason::NoDevice),
            }
        }
        None => Err(UnavailableReason::NoDevice),
    };
    // SAFETY: services from wmi_connect, released exactly once.
    unsafe { com_release(services) };
    result
}

fn wmi_brightness_set(percent: u8) -> Result<(u8, Option<String>), UnavailableReason> {
    let services = wmi_connect().ok_or(UnavailableReason::NoDevice)?;
    let result = wmi_brightness_set_inner(services, percent);
    // SAFETY: services from wmi_connect, released exactly once.
    unsafe { com_release(services) };
    // Re-read so the UI shows the panel's real value.
    result.and_then(|()| wmi_brightness_read())
}

fn wmi_brightness_set_inner(services: *mut c_void, percent: u8) -> Result<(), UnavailableReason> {
    let object = wmi_first(
        services,
        "SELECT __PATH FROM WmiMonitorBrightnessMethods WHERE Active=TRUE",
    )
    .ok_or(UnavailableReason::NoDevice)?;
    // SAFETY: every COM pointer below is checked and released on
    // every path; BSTRs/VARIANTs freed exactly once.
    unsafe {
        let path = wmi_get_string(object, "__PATH");
        let class_vtbl = &**(object as *const *const WbemClassObjectVtbl);
        let method_name = bstr("WmiSetBrightness");
        if method_name.is_null() {
            com_release(object);
            return Err(UnavailableReason::Failed);
        }
        let mut in_class: *mut c_void = ptr::null_mut();
        let hr = (class_vtbl.get_method)(object, method_name, 0, &mut in_class, ptr::null_mut());
        if hr < 0 || in_class.is_null() || path.is_none() {
            free_bstr(method_name);
            com_release(object);
            return Err(UnavailableReason::Failed);
        }
        let in_vtbl = &**(in_class as *const *const WbemClassObjectVtbl);
        let mut in_params: *mut c_void = ptr::null_mut();
        let hr = (in_vtbl.spawn_instance)(in_class, 0, &mut in_params);
        com_release(in_class);
        if hr < 0 || in_params.is_null() {
            free_bstr(method_name);
            com_release(object);
            return Err(UnavailableReason::Failed);
        }
        let params_vtbl = &**(in_params as *const *const WbemClassObjectVtbl);
        // Timeout (seconds) then Brightness (percent), both VT_I4.
        let mut ok = true;
        for (name, value) in [("Timeout", 1i32), ("Brightness", i32::from(percent))] {
            let name_bstr = bstr(name);
            if name_bstr.is_null() {
                ok = false;
                continue;
            }
            let mut variant: windows_sys::Win32::System::Variant::VARIANT = std::mem::zeroed();
            variant.Anonymous.Anonymous.vt = 3; // VT_I4
            variant.Anonymous.Anonymous.Anonymous.lVal = value;
            let hr = (params_vtbl.put)(in_params, name_bstr, 0, &mut variant, 0);
            free_bstr(name_bstr);
            ok = ok && hr >= 0;
        }
        let mut result = Err(UnavailableReason::Failed);
        if ok {
            if let Some(path) = path {
                let path_bstr = bstr(&path);
                if path_bstr.is_null() {
                    free_bstr(method_name);
                    com_release(in_params);
                    com_release(object);
                    return Err(UnavailableReason::Failed);
                }
                let services_vtbl = &**(services as *const *const WbemServicesVtbl);
                let hr = (services_vtbl.exec_method)(
                    services,
                    path_bstr,
                    method_name,
                    0,
                    ptr::null_mut(),
                    in_params,
                    ptr::null_mut(),
                    ptr::null_mut(),
                );
                free_bstr(path_bstr);
                if hr >= 0 {
                    result = Ok(());
                }
            }
        }
        free_bstr(method_name);
        com_release(in_params);
        com_release(object);
        result
    }
}
