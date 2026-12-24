use crate::shell::icons::{extract_icon, RawIcon};
use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use windows::core::{w, GUID, HRESULT, Interface, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, BOOL};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateActive,
    AudioSessionStateInactive, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_READ, REG_QWORD, REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct AudioState {
    pub volume: f32,
    pub muted: bool,
    pub mic_volume: f32,
    pub mic_muted: bool,
    pub has_mic: bool,
    #[allow(dead_code)]
    pub available: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct MicUsageState {
    pub active: bool,
    pub app_name: Option<String>,
    pub muted: bool,
}

#[derive(Debug, Clone)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    #[allow(dead_code)]
    pub is_input: bool,
}

pub struct AppAudioSession {
    pub id: String,
    pub pid: u32,
    pub name: String,
    #[allow(dead_code)]
    pub exe_path: String,
    pub volume: f32,
    pub muted: bool,
    pub icon: Option<RawIcon>,
    handle: ISimpleAudioVolume,
}

impl AppAudioSession {
    pub fn set_volume(&mut self, level: f32) {
        let clamped = level.clamp(0.0, 1.0);
        unsafe {
            if self.handle.SetMasterVolume(clamped, std::ptr::null()).is_ok() {
                self.volume = clamped;
                if self.muted && clamped > 0.005 {
                    let _ = self.handle.SetMute(false, std::ptr::null());
                    self.muted = false;
                }
            }
        }
    }

    pub fn toggle_mute(&mut self) {
        let next = !self.muted;
        unsafe {
            if self.handle.SetMute(BOOL(next as i32), std::ptr::null()).is_ok() {
                self.muted = next;
            }
        }
    }
}

pub struct AudioController {
    enumerator: Option<IMMDeviceEnumerator>,
    endpoint: Option<IAudioEndpointVolume>,
    mic_endpoint: Option<IAudioEndpointVolume>,
    last_vol_pct: i32,
    last_muted: bool,
}

impl AudioController {
    pub fn new() -> Self {
        let mut ctrl = Self {
            enumerator: None,
            endpoint: None,
            mic_endpoint: None,
            last_vol_pct: -1,
            last_muted: false,
        };
        ctrl.reconnect();
        if let Some(st) = ctrl.read_raw() {
            ctrl.last_vol_pct = (st.volume * 100.0).round() as i32;
            ctrl.last_muted = st.muted;
        }
        ctrl
    }

    pub fn reconnect(&mut self) {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                    Ok(e) => e,
                    Err(_) => return,
                };
            self.endpoint = enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
                .ok()
                .and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok());
            self.mic_endpoint = enumerator
                .GetDefaultAudioEndpoint(eCapture, eMultimedia)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eConsole))
                .ok()
                .and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok());
            self.enumerator = Some(enumerator);
        }
    }

    fn read_raw(&self) -> Option<AudioState> {
        let ep = self.endpoint.as_ref()?;
        unsafe {
            let vol = ep.GetMasterVolumeLevelScalar().ok()?.clamp(0.0, 1.0);
            let muted = ep.GetMute().ok()?.as_bool();
            let (mic_volume, mic_muted, has_mic) = if let Some(mic) = &self.mic_endpoint {
                let mv = mic.GetMasterVolumeLevelScalar().unwrap_or(0.0).clamp(0.0, 1.0);
                let mm = mic.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                (mv, mm, true)
            } else {
                (0.0, false, false)
            };
            Some(AudioState {
                volume: vol,
                muted,
                mic_volume,
                mic_muted,
                has_mic,
                available: true,
            })
        }
    }

    /// Polls current audio state; returns `(state, output_changed_since_last_poll)`.
    pub fn poll(&mut self) -> (AudioState, bool) {
        if self.endpoint.is_none() {
            self.reconnect();
        }
        let Some(state) = self.read_raw() else {
            self.endpoint = None;
            return (AudioState::default(), false);
        };
        let pct = (state.volume * 100.0).round() as i32;
        let changed =
            self.last_vol_pct >= 0 && (pct != self.last_vol_pct || state.muted != self.last_muted);
        self.last_vol_pct = pct;
        self.last_muted = state.muted;
        (state, changed)
    }

    pub fn set_volume(&mut self, level: f32) {
        if self.endpoint.is_none() {
            self.reconnect();
        }
        if let Some(ep) = &self.endpoint {
            let c = level.clamp(0.0, 1.0);
            unsafe {
                let _ = ep.SetMasterVolumeLevelScalar(c, std::ptr::null());
                if c > 0.005 {
                    let _ = ep.SetMute(false, std::ptr::null());
                }
            }
        }
    }

    pub fn toggle_mute(&mut self) {
        if self.endpoint.is_none() {
            self.reconnect();
        }
        if let Some(ep) = &self.endpoint {
            unsafe {
                if let Ok(muted) = ep.GetMute() {
                    let _ = ep.SetMute(!muted.as_bool(), std::ptr::null());
                }
            }
        }
    }

    pub fn set_mic_volume(&mut self, level: f32) {
        if self.mic_endpoint.is_none() {
            self.reconnect();
        }
        if let Some(mic) = &self.mic_endpoint {
            let c = level.clamp(0.0, 1.0);
            unsafe {
                let _ = mic.SetMasterVolumeLevelScalar(c, std::ptr::null());
                if c > 0.005 {
                    let _ = mic.SetMute(false, std::ptr::null());
                }
            }
        }
    }

    /// Flips mute state across all active capture (`eCapture`) endpoints so clicking the privacy
    /// indicator mutes every live microphone, returning the new muted state.
    pub fn toggle_mic_mute_state(&mut self) -> bool {
        let was_all_muted = self.read_mic_muted();
        let next = !was_all_muted;
        let mut touched_any = false;
        unsafe {
            let enumerator: Option<IMMDeviceEnumerator> = self.enumerator.clone().or_else(|| {
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()
            });
            if let Some(en) = enumerator {
                if let Ok(coll) = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) {
                    let count = coll.GetCount().unwrap_or(0);
                    for i in 0..count {
                        if let Ok(dev) = coll.Item(i) {
                            if let Ok(vol) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                                if vol.SetMute(next, std::ptr::null()).is_ok() {
                                    touched_any = true;
                                }
                            }
                        }
                    }
                }
            }
            if !touched_any {
                if self.mic_endpoint.is_none() {
                    self.reconnect();
                }
                if let Some(mic) = &self.mic_endpoint {
                    if mic.SetMute(next, std::ptr::null()).is_ok() {
                        touched_any = true;
                    }
                }
            }
        }
        if touched_any {
            self.read_mic_muted()
        } else {
            was_all_muted
        }
    }

    /// Returns `true` only when at least one active capture endpoint exists and EVERY active
    /// capture endpoint is muted (never claiming muted while a secondary mic is still live).
    fn read_mic_muted(&self) -> bool {
        read_all_capture_endpoints_muted(self.enumerator.as_ref(), self.mic_endpoint.as_ref())
    }

}

fn read_all_capture_endpoints_muted(
    cached_enum: Option<&IMMDeviceEnumerator>,
    fallback_mic: Option<&IAudioEndpointVolume>,
) -> bool {
    unsafe {
        let enumerator: Option<IMMDeviceEnumerator> = cached_enum
            .cloned()
            .or_else(|| CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok());
        if let Some(en) = enumerator {
            if let Ok(coll) = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) {
                let count = coll.GetCount().unwrap_or(0);
                let mut seen = 0u32;
                let mut all_muted = true;
                for i in 0..count {
                    let muted = coll
                        .Item(i)
                        .ok()
                        .and_then(|dev| dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok())
                        .and_then(|vol| vol.GetMute().ok())
                        .map(|m| m.as_bool());
                    match muted {
                        Some(true) => seen += 1,
                        Some(false) => {
                            seen += 1;
                            all_muted = false;
                        }
                        None => {
                            // Never claim "Mic Muted" when an active capture endpoint's
                            // mute state could not be verified.
                            all_muted = false;
                        }
                    }
                }
                if count > 0 && seen > 0 {
                    return all_muted;
                }
            }
        }
        if let Some(mic) = fallback_mic {
            return mic.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        }
        false
    }
}

fn detect_wasapi_capture_app_with_enumerator(
    enumerator: &IMMDeviceEnumerator,
) -> Option<Option<String>> {
    let own_pid = std::process::id();
    unsafe {
        let coll = enumerator
            .EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)
            .ok()?;
        let count = coll.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(dev) = coll.Item(i) else {
                continue;
            };
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(senum) = mgr.GetSessionEnumerator() else {
                continue;
            };
            let scount = senum.GetCount().unwrap_or(0);
            for j in 0..scount {
                let Ok(ctl) = senum.GetSession(j) else {
                    continue;
                };
                let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                if ctl2.GetState() != Ok(AudioSessionStateActive) {
                    continue;
                }
                let pid = ctl2.GetProcessId().unwrap_or(0);
                if pid == 0 || pid == own_pid {
                    continue;
                }
                let exe = query_process_exe(pid);
                let app_name = exe.as_deref().and_then(extract_exe_app_name);
                if let Some(ref name) = app_name {
                    if name.eq_ignore_ascii_case("chalzdock") {
                        continue;
                    }
                }
                return Some(app_name);
            }
        }
    }
    None
}

fn poll_mic_usage_off_thread(enumerator: Option<&IMMDeviceEnumerator>) -> MicUsageState {
    let mut active = false;
    let mut app_name = detect_consent_store_mic_app();
    if app_name.is_some() {
        active = true;
    } else if let Some(en) = enumerator {
        if let Some(wasapi_app) = detect_wasapi_capture_app_with_enumerator(en) {
            active = true;
            app_name = wasapi_app;
        }
    }
    let muted = read_all_capture_endpoints_muted(enumerator, None);
    MicUsageState {
        active,
        app_name,
        muted,
    }
}

/// Non-blocking background monitor for live microphone-in-use privacy status.
/// Polls Windows ConsentStore + WASAPI `eCapture` on a tiny worker thread so the UI thread never stalls.
pub struct MicPrivacyMonitor {
    state: Arc<Mutex<MicUsageState>>,
    version: Arc<AtomicU64>,
    wake_tx: mpsc::Sender<()>,
}

impl MicPrivacyMonitor {
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(MicUsageState::default()));
        let version = Arc::new(AtomicU64::new(0));
        let (wake_tx, wake_rx) = mpsc::channel::<()>();
        let bg_state = Arc::clone(&state);
        let bg_ver = Arc::clone(&version);

        let _ = std::thread::Builder::new()
            .name("mic-privacy-poller".into())
            .spawn(move || {
                let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
                let enumerator: Option<IMMDeviceEnumerator> =
                    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };
                loop {
                    let next = poll_mic_usage_off_thread(enumerator.as_ref());
                    if let Ok(mut guard) = bg_state.lock() {
                        if *guard != next {
                            *guard = next;
                            bg_ver.fetch_add(1, Ordering::Release);
                        }
                    }
                    match wake_rx.recv_timeout(Duration::from_millis(1200)) {
                        Ok(()) => {
                            // Coalesce burst wake requests
                            while wake_rx.try_recv().is_ok() {}
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
                if com_ok {
                    unsafe { CoUninitialize() };
                }
            });

        Self {
            state,
            version,
            wake_tx,
        }
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> MicUsageState {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn request_refresh(&self) {
        let _ = self.wake_tx.send(());
    }
}

impl AudioController {
    #[allow(dead_code)]
    fn detect_wasapi_capture_app(&self) -> Option<Option<String>> {
        let en = self.enumerator.clone().or_else(|| unsafe {
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()
        })?;
        detect_wasapi_capture_app_with_enumerator(&en)
    }

    pub fn list_devices(&mut self, is_input: bool) -> Vec<AudioDeviceInfo> {
        if self.enumerator.is_none() {
            self.reconnect();
        }
        let Some(en) = &self.enumerator else {
            return Vec::new();
        };
        let flow = if is_input { eCapture } else { eRender };
        unsafe {
            let def_id = en
                .GetDefaultAudioEndpoint(flow, eMultimedia)
                .or_else(|_| en.GetDefaultAudioEndpoint(flow, eConsole))
                .ok()
                .and_then(|d| read_device_id(&d))
                .unwrap_or_default();

            let Ok(coll) = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
                return Vec::new();
            };
            let count = coll.GetCount().unwrap_or(0);
            let mut out = Vec::new();
            for i in 0..count {
                let Ok(dev) = coll.Item(i) else { continue };
                let Some(id) = read_device_id(&dev) else {
                    continue;
                };
                let name = read_device_name(&dev).unwrap_or_else(|| {
                    if is_input {
                        "Microphone".to_string()
                    } else {
                        "Speakers".to_string()
                    }
                });
                let is_default = id.eq_ignore_ascii_case(&def_id);
                out.push(AudioDeviceInfo {
                    id,
                    name,
                    is_default,
                    is_input,
                });
            }
            out.sort_by(|a, b| {
                b.is_default
                    .cmp(&a.is_default)
                    .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
            });
            out
        }
    }

    pub fn set_default_device(&mut self, device_id: &str) -> bool {
        let ok = set_default_endpoint_com(device_id);
        self.reconnect();
        ok
    }

    /// Enumerates live per-application audio sessions (Spotify, Brave, Discord, System Sounds, etc.).
    pub fn list_app_sessions(&mut self) -> Vec<AppAudioSession> {
        if self.enumerator.is_none() {
            self.reconnect();
        }
        let Some(en) = &self.enumerator else {
            return Vec::new();
        };

        let mut sessions = Vec::new();
        let mut seen_ids = HashSet::new();
        let own_pid = std::process::id();

        unsafe {
            let Ok(def_dev) = en
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .or_else(|_| en.GetDefaultAudioEndpoint(eRender, eConsole))
            else {
                return sessions;
            };
            collect_device_sessions(&def_dev, own_pid, &mut seen_ids, &mut sessions);
        }

        sessions.sort_by(|a, b| {
            let a_sys = a.pid == 0;
            let b_sys = b.pid == 0;
            a_sys
                .cmp(&b_sys)
                .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
        });
        sessions
    }
}

unsafe fn collect_device_sessions(
    device: &IMMDevice,
    own_pid: u32,
    seen_ids: &mut HashSet<String>,
    out: &mut Vec<AppAudioSession>,
) {
    let Ok(mgr) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
        return;
    };
    let Ok(senum) = mgr.GetSessionEnumerator() else {
        return;
    };
    let count = senum.GetCount().unwrap_or(0);
    for i in 0..count {
        let Ok(ctl) = senum.GetSession(i) else {
            continue;
        };
        let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
            continue;
        };
        let Ok(vol_ctl) = ctl.cast::<ISimpleAudioVolume>() else {
            continue;
        };
        let Ok(state) = ctl2.GetState() else {
            continue;
        };
        if state != AudioSessionStateActive && state != AudioSessionStateInactive {
            continue;
        }
        let is_sys = ctl2.IsSystemSoundsSession() == HRESULT(0);
        let pid = ctl2.GetProcessId().unwrap_or(0);
        if !is_sys && pid == own_pid {
            continue;
        }

        let (id, name, exe_path) = if is_sys {
            ("sys:sounds".to_string(), "System Sounds".to_string(), String::new())
        } else if pid > 0 {
            let exe = query_process_exe(pid).unwrap_or_default();
            let friendly = exe
                .rsplit(['\\', '/'])
                .next()
                .map(|s| s.strip_suffix(".exe").or_else(|| s.strip_suffix(".EXE")).unwrap_or(s))
                .filter(|s| !s.is_empty())
                .map(prettify_app_name)
                .unwrap_or_else(|| format!("App ({pid})"));
            (format!("app:{}", friendly.to_ascii_lowercase()), friendly, exe)
        } else {
            continue;
        };

        if !seen_ids.insert(id.clone()) {
            continue;
        }

        let Ok(volume) = vol_ctl.GetMasterVolume() else {
            continue;
        };
        let muted = vol_ctl.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        let icon = if !exe_path.is_empty() {
            extract_icon(&exe_path, 32)
        } else {
            None
        };

        out.push(AppAudioSession {
            id,
            pid: if is_sys { 0 } else { pid },
            name,
            exe_path,
            volume: volume.clamp(0.0, 1.0),
            muted,
            icon,
            handle: vol_ctl,
        });
    }
}

fn prettify_app_name(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "spotify" => "Spotify".to_string(),
        "brave" => "Brave".to_string(),
        "chrome" => "Chrome".to_string(),
        "msedge" => "Edge".to_string(),
        "discord" => "Discord".to_string(),
        "firefox" => "Firefox".to_string(),
        "code" => "VS Code".to_string(),
        "zeron" => "Zeron".to_string(),
        _ => {
            let mut chars = raw.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => "App".to_string(),
            }
        }
    }
}

unsafe fn read_device_id(dev: &IMMDevice) -> Option<String> {
    let pw = dev.GetId().ok()?;
    let s = pw.to_string().ok();
    CoTaskMemFree(Some(pw.0 as *const c_void));
    s
}

unsafe fn read_device_name(dev: &IMMDevice) -> Option<String> {
    let store = dev.OpenPropertyStore(STGM_READ).ok()?;
    let pv = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
    let pw = PropVariantToStringAlloc(&pv).ok()?;
    let s = pw.to_string().ok();
    CoTaskMemFree(Some(pw.0 as *const c_void));
    s
}

fn query_process_exe(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(h);
        if ok && len > 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

/// Switches the system default audio device (Output or Input) via Windows' undocumented
/// `IPolicyConfig::SetDefaultEndpoint` COM interface (same mechanism as OpenTaskbar & EarTrumpet).
fn set_default_endpoint_com(device_id: &str) -> bool {
    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

    unsafe {
        let mut raw_ptr: *mut c_void = std::ptr::null_mut();
        let hr = windows::Win32::System::Com::CoCreateInstance(
            &CLSID_POLICY_CONFIG,
            None,
            CLSCTX_ALL,
        );
        // Query IUnknown then QI for IID_IPOLICY_CONFIG so we can call vtable slot 13 cleanly.
        let Ok(unk): windows::core::Result<windows::core::IUnknown> = hr else {
            return false;
        };
        if unk.query(&IID_IPOLICY_CONFIG, &mut raw_ptr).is_err() || raw_ptr.is_null() {
            return false;
        }
        // Vtable layout of IPolicyConfig (inherits IUnknown: slots 0,1,2):
        // 3: GetMixFormat, 4: GetDeviceFormat, 5: ResetDeviceFormat, 6: SetDeviceFormat,
        // 7: GetProcessingPeriod, 8: SetProcessingPeriod, 9: GetShareMode, 10: SetShareMode,
        // 11: GetPropertyValue, 12: SetPropertyValue, 13: SetDefaultEndpoint
        let vtable = *(raw_ptr as *const *const usize);
        let set_default: extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT =
            std::mem::transmute(*vtable.add(13));
        let release: extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vtable.add(2));

        let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
        let pcw = PCWSTR(wide.as_ptr());
        let r0 = set_default(raw_ptr, pcw, eConsole.0);
        let r1 = set_default(raw_ptr, pcw, eMultimedia.0);
        let r2 = set_default(raw_ptr, pcw, eCommunications.0);
        let _ = r2;
        release(raw_ptr);

        default_switch_succeeded(r0.is_ok(), r1.is_ok())
    }
}

fn default_switch_succeeded(console_ok: bool, multimedia_ok: bool) -> bool {
    console_ok && multimedia_ok
}

fn is_consent_store_entry_active(start: u64, stop: u64) -> bool {
    start > 0 && stop == 0
}

fn extract_exe_app_name(exe_path: &str) -> Option<String> {
    let file = exe_path.rsplit(['\\', '/']).next()?.trim();
    let stem = file
        .strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file);
    if stem.is_empty() {
        None
    } else {
        Some(prettify_app_name(stem))
    }
}

fn parse_consent_store_app_name(subkey: &str, non_packaged: bool) -> Option<String> {
    let trimmed = subkey.trim();
    if trimmed.is_empty() {
        return None;
    }

    let cleaned = if non_packaged {
        let last = trimmed.rsplit(['#', '\\', '/']).next()?.trim();
        let stem = if last
            .len()
            .checked_sub(4)
            .and_then(|start| last.get(start..))
            .is_some_and(|tail| tail.eq_ignore_ascii_case(".exe"))
        {
            last.get(..last.len() - 4).unwrap_or(last)
        } else {
            last
        };
        let stem = stem.trim();
        if stem.is_empty() || stem.contains(':') || stem.contains('\\') || stem.contains('/') {
            return None;
        }
        prettify_app_name(stem)
    } else {
        let base = match trimmed.rsplit_once('_') {
            Some((prefix, _pub_id)) => prefix,
            None => trimmed,
        };
        let without_ms = if base
            .get(..10)
            .is_some_and(|head| head.eq_ignore_ascii_case("Microsoft."))
        {
            base.get(10..).unwrap_or(base)
        } else {
            base
        };
        let without_ms = without_ms.trim();
        if without_ms.is_empty()
            || without_ms.contains(':')
            || without_ms.contains('\\')
            || without_ms.contains('/')
            || without_ms.contains('#')
        {
            return None;
        }
        without_ms.to_string()
    };

    if cleaned.eq_ignore_ascii_case("chalzdock") {
        None
    } else {
        Some(cleaned)
    }
}

unsafe fn reg_read_qword(hkey: HKEY, name: PCWSTR) -> Option<u64> {
    let mut val = 0u64;
    let mut size = std::mem::size_of::<u64>() as u32;
    let mut ty = REG_VALUE_TYPE::default();
    if RegQueryValueExW(
        hkey,
        name,
        None,
        Some(&mut ty),
        Some((&mut val as *mut u64).cast::<u8>()),
        Some(&mut size),
    )
    .is_ok()
        && ty == REG_QWORD
        && size == std::mem::size_of::<u64>() as u32
    {
        Some(val)
    } else {
        None
    }
}

unsafe fn scan_consent_store_key(root: HKEY, non_packaged: bool) -> Option<String> {
    let mut idx = 0u32;
    let mut name_buf = [0u16; 512];
    loop {
        let mut name_len = name_buf.len() as u32;
        let res = RegEnumKeyExW(
            root,
            idx,
            PWSTR(name_buf.as_mut_ptr()),
            &mut name_len,
            None,
            PWSTR::null(),
            None,
            None,
        );
        if res.is_err() {
            break;
        }
        idx += 1;
        let sub_slice = &name_buf[..name_len as usize];
        let sub_name = String::from_utf16_lossy(sub_slice);
        if !non_packaged && sub_name.eq_ignore_ascii_case("NonPackaged") {
            continue;
        }

        let mut sub_wide = Vec::with_capacity(sub_slice.len() + 1);
        sub_wide.extend_from_slice(sub_slice);
        sub_wide.push(0);

        let mut sub_key = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(sub_wide.as_ptr()), 0, KEY_READ, &mut sub_key).is_err() {
            continue;
        }
        let start = reg_read_qword(sub_key, w!("LastUsedTimeStart")).unwrap_or(0);
        let stop = reg_read_qword(sub_key, w!("LastUsedTimeStop")).unwrap_or(0);
        let _ = RegCloseKey(sub_key);

        if is_consent_store_entry_active(start, stop) {
            if let Some(app_name) = parse_consent_store_app_name(&sub_name, non_packaged) {
                return Some(app_name);
            }
        }
    }
    None
}

fn detect_consent_store_mic_app() -> Option<String> {
    const CONSENT_MIC_KEY: PCWSTR =
        w!(r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone");
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, CONSENT_MIC_KEY, 0, KEY_READ, &mut root).is_err() {
            return None;
        }

        let packaged_match = scan_consent_store_key(root, false);
        let result = if packaged_match.is_some() {
            packaged_match
        } else {
            let mut non_packaged_key = HKEY::default();
            if RegOpenKeyExW(root, w!("NonPackaged"), 0, KEY_READ, &mut non_packaged_key).is_ok() {
                let found = scan_consent_store_key(non_packaged_key, true);
                let _ = RegCloseKey(non_packaged_key);
                found
            } else {
                None
            }
        };

        let _ = RegCloseKey(root);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_device_switch_requires_console_and_multimedia_roles() {
        assert!(default_switch_succeeded(true, true));
        assert!(!default_switch_succeeded(true, false));
        assert!(!default_switch_succeeded(false, true));
        assert!(!default_switch_succeeded(false, false));
    }

    #[test]
    fn consent_store_entry_active_only_when_started_and_not_stopped() {
        assert!(!is_consent_store_entry_active(0, 0));
        assert!(is_consent_store_entry_active(12345, 0));
        assert!(!is_consent_store_entry_active(12345, 12346));
    }

    #[test]
    fn parse_consent_store_non_packaged_strips_path_and_exe() {
        let parsed = parse_consent_store_app_name(
            "C:#Users#name#AppData#Local#Discord#app-1.0#Discord.exe",
            true,
        );
        assert_eq!(parsed.as_deref(), Some("Discord"));
    }

    #[test]
    fn parse_consent_store_uwp_strips_publisher_and_microsoft_prefix() {
        let parsed =
            parse_consent_store_app_name("Microsoft.WindowsSoundRecorder_8wekyb3d8bbwe", false);
        assert_eq!(parsed.as_deref(), Some("WindowsSoundRecorder"));
    }

    #[test]
    fn parse_consent_store_handles_empty_and_malformed_inputs() {
        assert_eq!(parse_consent_store_app_name("", true), None);
        assert_eq!(parse_consent_store_app_name("   ", false), None);
        assert_eq!(parse_consent_store_app_name("C:#Users#name#.exe", true), None);
        assert_eq!(parse_consent_store_app_name("_8wekyb3d8bbwe", false), None);
        assert_eq!(parse_consent_store_app_name("Microsoft._8wekyb3d8bbwe", false), None);
        assert_eq!(parse_consent_store_app_name("C:#Apps#ChalzDock.exe", true), None);
        // UTF-8 multibyte safety (no char-boundary panic) and backslash path stripping
        assert_eq!(
            parse_consent_store_app_name("C:\\Users\\alice\\AppData\\Local\\音声録音.exe", true),
            Some("音声録音".to_string())
        );
        assert_eq!(
            parse_consent_store_app_name("音声アプリ_8wekyb3d8bbwe", false),
            Some("音声アプリ".to_string())
        );
        assert_eq!(parse_consent_store_app_name("C:", true), None);
        assert_eq!(parse_consent_store_app_name("C:\\Users\\alice\\evil", false), None);
    }
}
