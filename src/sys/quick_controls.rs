use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::core::{s, w, Interface, RuntimeType, GUID, HSTRING, PCWSTR};
use windows::Devices::Bluetooth::BluetoothLEDevice;
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Foundation::Collections::IIterable;
use windows::Foundation::{AsyncStatus, IAsyncOperation, IPropertyValue};
use windows::Win32::Devices::Bluetooth::*;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, ERROR_NOT_FOUND, ERROR_NOT_SUPPORTED,
    ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, ERROR_TIMEOUT, ERROR_UNSUPPORTED_TYPE, HANDLE,
    WIN32_ERROR,
};
use windows::Win32::NetworkManagement::WiFi::*;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::WinRT::{
    RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiSecurity {
    Open,
    Wpa2Psk,
    Wpa3Sae,
    Enterprise,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetwork {
    pub interface_guid: [u8; 16],
    pub raw_ssid: Vec<u8>,
    pub profile_name: Option<String>,
    pub ssid: String,
    pub signal_pct: u8,
    pub secured: bool,
    pub security: WifiSecurity,
    pub connected: bool,
    pub has_profile: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BluetoothDevice {
    pub name: String,
    pub address: u64,
    pub connected: bool,
    pub remembered: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuickControlsSnapshot {
    pub version: u64,
    pub wifi_available: bool,
    pub wifi_on: bool,
    pub wifi_ssid: Option<String>,
    pub wifi_signal_pct: u8,
    pub wifi_networks: Vec<WifiNetwork>,
    pub wifi_scanning: bool,
    pub wifi_connecting_ssid: Option<String>,
    pub bt_available: bool,
    pub bt_on: bool,
    pub bt_connected_name: Option<String>,
    pub bt_devices: Vec<BluetoothDevice>,
    pub bt_busy_address: Option<u64>,
    pub energy_saver: bool,
    pub night_light: bool,
    pub night_light_available: bool,
    pub battery_pct: Option<u8>,
    pub battery_charging: bool,
    pub windows_update_pending: bool,
    pub status_note: Option<String>,
}

#[derive(Default)]
struct Shared {
    snapshot: RwLock<QuickControlsSnapshot>,
    refresh_queued: AtomicBool,
    scan_queued: AtomicBool,
    update_check_queued: AtomicBool,
}

impl Shared {
    fn publish(&self, mut next: QuickControlsSnapshot) {
        let mut current = self.snapshot.write().unwrap();
        next.version = current.version;
        if next != *current {
            next.version = next.version.wrapping_add(1);
            *current = next;
        }
    }

    fn publish_windows_update(&self, pending: bool) {
        let mut current = self.snapshot.write().unwrap();
        if current.windows_update_pending != pending {
            current.windows_update_pending = pending;
            current.version = current.version.wrapping_add(1);
        }
    }
}

enum Command {
    Refresh,
    Scan,
    Connect([u8; 16], Vec<u8>, Option<String>),
    ConnectWithPassword([u8; 16], Vec<u8>, WifiSecurity, WifiPassword),
    Disconnect([u8; 16], Vec<u8>),
    ToggleRadio(RadioKind),
    ToggleBluetoothDevice(u64, bool),
    NightLight,
    EnergySaver,
}

pub struct QuickControlsController {
    shared: Arc<Shared>,
    worker: OnceLock<Option<mpsc::Sender<Command>>>,
    update_worker: OnceLock<Option<mpsc::Sender<()>>>,
}

impl QuickControlsController {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared::default()),
            worker: OnceLock::new(),
            update_worker: OnceLock::new(),
        }
    }

    pub fn snapshot(&self) -> QuickControlsSnapshot {
        self.shared.snapshot.read().unwrap().clone()
    }

    pub fn version(&self) -> u64 {
        self.shared.snapshot.read().unwrap().version
    }

    pub fn request_refresh(&self) {
        if !self.shared.refresh_queued.swap(true, Ordering::Relaxed) && !self.send(Command::Refresh)
        {
            self.shared.refresh_queued.store(false, Ordering::Relaxed);
        }
    }

    /// Fast non-blocking Windows Update check on a dedicated worker so Start Menu
    /// never waits behind Wi-Fi or Bluetooth WinRT radio scans.
    pub fn request_windows_update_refresh(&self) {
        if self.shared.update_check_queued.swap(true, Ordering::Relaxed) {
            return;
        }
        let worker = self.update_worker.get_or_init(|| {
            let shared = Arc::clone(&self.shared);
            let (send, receive) = mpsc::channel();
            thread::Builder::new()
                .name("windows-update-check".into())
                .spawn(move || run_windows_update_worker(shared, receive))
                .ok()
                .map(|_| send)
        });
        if !worker.as_ref().is_some_and(|send| send.send(()).is_ok()) {
            self.shared
                .update_check_queued
                .store(false, Ordering::Relaxed);
        }
    }

    pub fn request_wifi_scan(&self) {
        if !self.shared.scan_queued.swap(true, Ordering::Relaxed) && !self.send(Command::Scan) {
            self.shared.scan_queued.store(false, Ordering::Relaxed);
        }
    }

    pub fn toggle_wifi(&self) {
        self.send(Command::ToggleRadio(RadioKind::WiFi));
    }

    pub fn connect_wifi(
        &self,
        interface_guid: [u8; 16],
        raw_ssid: Vec<u8>,
        profile_name: Option<String>,
    ) {
        self.send(Command::Connect(interface_guid, raw_ssid, profile_name));
    }

    pub fn disconnect_wifi(&self, interface_guid: [u8; 16], raw_ssid: Vec<u8>) {
        self.send(Command::Disconnect(interface_guid, raw_ssid));
    }

    pub fn connect_wifi_with_password(
        &self,
        interface_guid: [u8; 16],
        raw_ssid: Vec<u8>,
        security: WifiSecurity,
        password: String,
    ) {
        self.send(Command::ConnectWithPassword(
            interface_guid,
            raw_ssid,
            security,
            WifiPassword(password),
        ));
    }

    pub fn toggle_bluetooth(&self) {
        self.send(Command::ToggleRadio(RadioKind::Bluetooth));
    }

    pub fn toggle_bluetooth_device(&self, address: u64, currently_connected: bool) {
        self.send(Command::ToggleBluetoothDevice(address, currently_connected));
    }

    pub fn toggle_night_light(&self) {
        self.send(Command::NightLight);
    }

    pub fn toggle_energy_saver(&self) {
        self.send(Command::EnergySaver);
    }

    fn send(&self, command: Command) -> bool {
        let worker = self.worker.get_or_init(|| {
            let shared = Arc::clone(&self.shared);
            let (send, receive) = mpsc::channel();
            thread::Builder::new()
                .name("quick-controls".into())
                .spawn(move || run_worker(shared, receive))
                .ok()
                .map(|_| send)
        });
        if worker
            .as_ref()
            .is_some_and(|send| send.send(command).is_ok())
        {
            return true;
        }
        let mut state = self.snapshot();
        state.status_note = Some("Quick Controls background worker is unavailable.".into());
        self.shared.publish(state);
        false
    }
}

type ControlResult<T = ()> = Result<T, String>;
type PendingFallbackProfile = Option<(GUID, String, Vec<u8>)>;
const WIFI_STILL_CONNECTING: &str = "Still connecting…";

struct WinRt;

impl Drop for WinRt {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

fn run_windows_update_worker(shared: Arc<Shared>, receive: mpsc::Receiver<()>) {
    for () in receive {
        shared.update_check_queued.store(false, Ordering::Relaxed);
        let pending = is_windows_update_reboot_pending();
        shared.publish_windows_update(pending);
    }
}

fn run_worker(shared: Arc<Shared>, receive: mpsc::Receiver<Command>) {
    let winrt = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
        .ok()
        .map(|()| WinRt);
    let mut state = QuickControlsSnapshot::default();
    let mut command_note = None;
    let mut overlay = PowerOverlay::default();
    let mut disabled_audio_services = HashMap::new();
    let mut pending_fallback_profile = None;
    for command in receive {
        let result = match command {
            Command::Refresh => {
                shared.refresh_queued.store(false, Ordering::Relaxed);
                poll_fallback_profile(&mut pending_fallback_profile, None)
            }
            Command::Scan => {
                state.wifi_scanning = true;
                state.status_note = None;
                shared.publish(state.clone());
                Some(scan_wifi())
            }
            Command::Connect(interface, ssid, profile) => {
                state.wifi_connecting_ssid = Some(String::from_utf8_lossy(&ssid).into_owned());
                state.status_note = None;
                shared.publish(state.clone());
                Some(
                    poll_fallback_profile(&mut pending_fallback_profile, Some(interface))
                        .unwrap_or(Ok(()))
                        .and_then(|()| connect_saved_wifi(interface, &ssid, profile.as_deref())),
                )
            }
            Command::ConnectWithPassword(interface, ssid, security, password) => {
                state.wifi_connecting_ssid = Some(String::from_utf8_lossy(&ssid).into_owned());
                state.status_note = None;
                shared.publish(state.clone());
                Some(
                    poll_fallback_profile(&mut pending_fallback_profile, Some(interface))
                        .unwrap_or(Ok(()))
                        .and_then(|()| {
                            join_wifi(
                                interface,
                                &ssid,
                                security,
                                password,
                                &mut pending_fallback_profile,
                            )
                        }),
                )
            }
            Command::Disconnect(interface, ssid) => Some(disconnect_current_wifi(interface, &ssid)),
            Command::ToggleRadio(kind) => Some(toggle_radio(winrt.is_some(), kind)),
            Command::ToggleBluetoothDevice(address, connected) => {
                state.bt_busy_address = Some(address);
                state.status_note = None;
                shared.publish(state.clone());
                Some(change_bluetooth_services(
                    address,
                    connected,
                    &mut disabled_audio_services,
                ))
            }
            Command::NightLight => Some(change_night_light().map(|on| {
                state.night_light = on;
                state.night_light_available = true;
                state.status_note = None;
                shared.publish(state.clone());
            })),
            Command::EnergySaver => Some(overlay.toggle()),
        };
        if let Some(result) = result {
            command_note = result.err();
        }
        let refresh_note = read_snapshot(&mut state, winrt.is_some());
        state.status_note = command_note.clone().or(refresh_note);
        if state.wifi_scanning {
            shared.scan_queued.store(false, Ordering::Relaxed);
        }
        state.wifi_scanning = false;
        state.wifi_connecting_ssid = None;
        state.bt_busy_address = None;
        shared.publish(state.clone());
    }
}

fn await_operation<T: RuntimeType + 'static>(
    operation: IAsyncOperation<T>,
    deadline: Instant,
) -> windows::core::Result<T> {
    loop {
        if operation.Status()? != AsyncStatus::Started {
            return operation.GetResults();
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let _ = operation.Cancel();
            return Err(ERROR_TIMEOUT.to_hresult().into());
        }
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

fn radios(deadline: Instant) -> windows::core::Result<Vec<Radio>> {
    let list = await_operation(Radio::GetRadiosAsync()?, deadline)?;
    (0..list.Size()?).map(|index| list.GetAt(index)).collect()
}

fn toggle_radio(initialized: bool, kind: RadioKind) -> ControlResult {
    let (label, settings) = if kind == RadioKind::WiFi {
        ("Wi-Fi", w!("ms-settings:network-wifi"))
    } else {
        ("Bluetooth", w!("ms-settings:bluetooth"))
    };
    let result = (|| -> windows::core::Result<bool> {
        if !initialized {
            return Ok(false);
        }
        let deadline = Instant::now() + Duration::from_millis(2500);
        let radios: Vec<_> = radios(deadline)?
            .into_iter()
            .filter(|radio| radio.Kind().ok() == Some(kind))
            .collect();
        if radios.is_empty() {
            return Ok(false);
        }
        let desired = if radios
            .iter()
            .any(|radio| radio.State().ok() == Some(RadioState::On))
        {
            RadioState::Off
        } else {
            RadioState::On
        };
        for radio in &radios {
            if radio.State()? == desired {
                continue;
            }
            if Instant::now() >= deadline
                || await_operation(radio.SetStateAsync(desired)?, deadline)?
                    != RadioAccessStatus::Allowed
            {
                return Ok(false);
            }
        }
        Ok(wait_for(
            deadline.saturating_duration_since(Instant::now()),
            || {
                radios
                    .iter()
                    .all(|radio| radio.State().ok() == Some(desired))
            },
        ))
    })();
    if matches!(result, Ok(true)) {
        Ok(())
    } else {
        settings_fallback(
            settings,
            &format!("Windows could not change the {label} radio"),
        )
    }
}

fn read_snapshot(state: &mut QuickControlsSnapshot, winrt: bool) -> Option<String> {
    let radios = winrt
        .then(|| radios(Instant::now() + Duration::from_secs(2)))
        .and_then(Result::ok)
        .unwrap_or_default();
    state.wifi_available = false;
    state.wifi_on = false;
    state.bt_available = false;
    state.bt_on = false;
    for radio in radios {
        let on = radio.State().ok() == Some(RadioState::On);
        match radio.Kind().ok() {
            Some(RadioKind::WiFi) => {
                state.wifi_available = true;
                state.wifi_on |= on;
            }
            Some(RadioKind::Bluetooth) => {
                state.bt_available = true;
                state.bt_on |= on;
            }
            _ => {}
        }
    }

    let mut note = read_wifi_snapshot(state);
    state.bt_devices = if state.bt_on || !state.bt_available {
        match bluetooth_devices() {
            Ok(devices) => devices,
            Err(error) => {
                note.get_or_insert(error);
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    if winrt {
        match paired_ble_devices() {
            Ok(devices) => state.bt_devices.extend(devices),
            Err(error) if state.bt_available => {
                note.get_or_insert_with(|| {
                    format!("Could not list paired Bluetooth LE devices ({error}).")
                });
            }
            Err(_) => {}
        }
    }
    merge_bluetooth_devices(&mut state.bt_devices);
    if !state.bt_devices.is_empty() {
        state.bt_available = true;
        state.bt_on |= state.bt_devices.iter().any(|device| device.connected);
    }
    state.bt_connected_name = state
        .bt_devices
        .first()
        .filter(|device| device.connected)
        .map(|device| device.name.clone());

    let power = power_status();
    (state.battery_pct, state.battery_charging) =
        power.as_ref().map(battery_status).unwrap_or_default();
    state.energy_saver = configured_overlay().ok() == Some(BEST_POWER_EFFICIENCY);
    let night_light = RegistryKey::night_light(KEY_QUERY_VALUE)
        .and_then(|key| key.read())
        .ok()
        .and_then(|bytes| NightLightState::parse(&bytes));
    state.night_light_available = night_light.is_some_and(|value| value.usable);
    state.night_light = night_light.is_some_and(|value| value.on && value.usable);
    state.windows_update_pending = is_windows_update_reboot_pending();
    note
}

fn read_wifi_snapshot(state: &mut QuickControlsSnapshot) -> Option<String> {
    state.wifi_ssid = None;
    state.wifi_signal_pct = 0;
    state.wifi_networks.clear();
    let wlan = Wlan::open().ok()?;
    let interfaces = match wlan.interfaces() {
        Ok(interfaces) => interfaces,
        Err(code) => return Some(wifi_error("Read Wi-Fi adapters", code)),
    };
    state.wifi_available |= !interfaces.is_empty();
    let mut available = Vec::new();
    let mut note = None;
    for adapter in interfaces {
        let guid = adapter.InterfaceGuid;
        state.wifi_on |= wlan.radio_on(&guid) || adapter.isState == wlan_interface_state_connected;
        let has_connection = match wlan.networks(&guid) {
            Ok(networks) => {
                let has_connection = networks.iter().any(|entry| entry.network.connected);
                available.extend(networks.into_iter().map(|entry| entry.network));
                has_connection
            }
            Err(code) => {
                note = Some(wifi_error("Read Wi-Fi networks", code));
                false
            }
        };
        if adapter.isState == wlan_interface_state_connected && !has_connection {
            if let Some(connection) = wlan.connection(&guid) {
                let association = connection.wlanAssociationAttributes;
                if let Some(raw_ssid) = ssid_bytes(&association.dot11Ssid) {
                    let profile_name = wifi_profile_name(&connection.strProfileName);
                    available.push(WifiNetwork {
                        interface_guid: guid.to_u128().to_be_bytes(),
                        raw_ssid: raw_ssid.to_vec(),
                        ssid: String::from_utf8_lossy(raw_ssid).into_owned(),
                        has_profile: profile_name.is_some(),
                        profile_name,
                        signal_pct: association.wlanSignalQuality.min(100) as u8,
                        secured: connection.wlanSecurityAttributes.bSecurityEnabled.as_bool(),
                        security: wifi_security(
                            connection.wlanSecurityAttributes.dot11AuthAlgorithm,
                            connection.wlanSecurityAttributes.bSecurityEnabled.as_bool(),
                        ),
                        connected: true,
                    });
                }
            }
        }
    }
    state.wifi_networks = sorted_wifi_networks(available);
    if let Some(active) = state
        .wifi_networks
        .first()
        .filter(|network| network.connected)
    {
        state.wifi_ssid = Some(active.ssid.clone());
        state.wifi_signal_pct = active.signal_pct;
    }
    note
}

fn sorted_wifi_networks(mut networks: Vec<WifiNetwork>) -> Vec<WifiNetwork> {
    networks.retain(|network| visible_ssid(&network.raw_ssid));
    networks.sort_by(|a, b| {
        (
            Reverse(a.connected),
            Reverse(a.has_profile),
            Reverse(a.signal_pct),
            &a.ssid,
            a.interface_guid,
            &a.raw_ssid,
            &a.profile_name,
        )
            .cmp(&(
                Reverse(b.connected),
                Reverse(b.has_profile),
                Reverse(b.signal_pct),
                &b.ssid,
                b.interface_guid,
                &b.raw_ssid,
                &b.profile_name,
            ))
    });
    let mut seen = HashSet::new();
    networks.retain(|network| seen.insert((network.interface_guid, network.raw_ssid.clone())));
    networks
}

fn sort_bluetooth_devices(devices: &mut [BluetoothDevice]) {
    devices.sort_by(|a, b| {
        (Reverse(a.connected), &a.name, a.address).cmp(&(Reverse(b.connected), &b.name, b.address))
    });
}

struct Wlan(HANDLE);

impl Drop for Wlan {
    fn drop(&mut self) {
        unsafe { WlanCloseHandle(self.0, None) };
    }
}

struct WlanMemory<T>(*mut T);

impl<T> Drop for WlanMemory<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WlanFreeMemory(self.0.cast()) };
        }
    }
}

struct NetworkEntry {
    network: WifiNetwork,
    bss_type: DOT11_BSS_TYPE,
}

impl Wlan {
    fn open() -> Result<Self, u32> {
        let mut handle = HANDLE::default();
        wlan_ok(unsafe { WlanOpenHandle(2, None, &mut 0, &mut handle) })?;
        Ok(Self(handle))
    }

    fn interfaces(&self) -> Result<Vec<WLAN_INTERFACE_INFO>, u32> {
        let mut list = WlanMemory::<WLAN_INTERFACE_INFO_LIST>(null_mut());
        wlan_ok(unsafe { WlanEnumInterfaces(self.0, None, &mut list.0) })?;
        // The OS allocates dwNumberOfItems elements after this variable-length header.
        unsafe {
            let count = (*list.0).dwNumberOfItems as usize;
            let items = std::ptr::addr_of!((*list.0).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>();
            Ok(slice::from_raw_parts(items, count).to_vec())
        }
    }

    fn networks(&self, adapter: &GUID) -> Result<Vec<NetworkEntry>, u32> {
        let mut list = WlanMemory::<WLAN_AVAILABLE_NETWORK_LIST>(null_mut());
        wlan_ok(unsafe { WlanGetAvailableNetworkList(self.0, adapter, 0, None, &mut list.0) })?;
        // The list owns a trailing array of dwNumberOfItems entries.
        let entries = unsafe {
            let count = (*list.0).dwNumberOfItems as usize;
            let items = std::ptr::addr_of!((*list.0).Network).cast::<WLAN_AVAILABLE_NETWORK>();
            slice::from_raw_parts(items, count)
        };
        Ok(entries
            .iter()
            .filter_map(|entry| {
                let raw_ssid = ssid_bytes(&entry.dot11Ssid)?;
                let profile_name = if entry.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0 {
                    wifi_profile_name(&entry.strProfileName)
                } else {
                    None
                };
                Some(NetworkEntry {
                    network: WifiNetwork {
                        interface_guid: adapter.to_u128().to_be_bytes(),
                        raw_ssid: raw_ssid.to_vec(),
                        ssid: String::from_utf8_lossy(raw_ssid).into_owned(),
                        has_profile: profile_name.is_some(),
                        profile_name,
                        signal_pct: entry.wlanSignalQuality.min(100) as u8,
                        secured: entry.bSecurityEnabled.as_bool(),
                        security: wifi_security(
                            entry.dot11DefaultAuthAlgorithm,
                            entry.bSecurityEnabled.as_bool(),
                        ),
                        connected: entry.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                    },
                    bss_type: entry.dot11BssType,
                })
            })
            .collect())
    }

    fn query<T: Copy>(&self, adapter: &GUID, opcode: WLAN_INTF_OPCODE) -> Option<T> {
        let mut memory = WlanMemory::<c_void>(null_mut());
        let mut bytes = 0;
        wlan_ok(unsafe {
            WlanQueryInterface(
                self.0,
                adapter,
                opcode,
                None,
                &mut bytes,
                &mut memory.0,
                None,
            )
        })
        .ok()?;
        if memory.0.is_null() || (bytes as usize) < size_of::<T>() {
            return None;
        }
        // Each caller pairs the opcode with its documented output type.
        Some(unsafe { memory.0.cast::<T>().read_unaligned() })
    }

    fn connection(&self, adapter: &GUID) -> Option<WLAN_CONNECTION_ATTRIBUTES> {
        self.query(adapter, wlan_intf_opcode_current_connection)
    }

    fn radio_on(&self, adapter: &GUID) -> bool {
        self.query::<WLAN_RADIO_STATE>(adapter, wlan_intf_opcode_radio_state)
            .is_some_and(|state| {
                state
                    .PhyRadioState
                    .iter()
                    .take(state.dwNumberOfPhys as usize)
                    .any(|phy| {
                        phy.dot11SoftwareRadioState == dot11_radio_state_on
                            && phy.dot11HardwareRadioState == dot11_radio_state_on
                    })
            })
    }
}

fn wlan_ok(code: u32) -> Result<(), u32> {
    if code == 0 {
        Ok(())
    } else {
        Err(code)
    }
}

fn wifi_error(action: &str, code: u32) -> String {
    if code == ERROR_ACCESS_DENIED.0 {
        format!("{action} was denied. Check Windows Location and Wi-Fi permissions.")
    } else {
        format!("{action} failed (Windows error {code}).")
    }
}

fn visible_ssid(bytes: &[u8]) -> bool {
    bytes.iter().any(|&byte| byte != 0)
}

fn ssid_bytes(ssid: &DOT11_SSID) -> Option<&[u8]> {
    let bytes = ssid.ucSSID.get(..ssid.uSSIDLength as usize)?;
    visible_ssid(bytes).then_some(bytes)
}

fn wifi_profile_name(profile: &[u16]) -> Option<String> {
    let name = utf16_prefix(profile);
    if name.is_empty() || name.len() == profile.len() {
        return None;
    }
    String::from_utf16(name).ok()
}

type ScanEvent = (GUID, bool);

unsafe extern "system" fn scan_notification(data: *mut L2_NOTIFICATION_DATA, context: *mut c_void) {
    let Some(data) = data.as_ref() else { return };
    let complete = data.NotificationCode == wlan_notification_acm_scan_complete.0 as u32;
    if complete || data.NotificationCode == wlan_notification_acm_scan_fail.0 as u32 {
        let sender = &*context.cast::<mpsc::Sender<ScanEvent>>();
        let _ = sender.send((data.InterfaceGuid, complete));
    }
}

fn scan_wifi() -> ControlResult {
    // The WLAN client closes before the callback sender is dropped.
    let (send, receive) = mpsc::channel::<ScanEvent>();
    let wlan = Wlan::open().map_err(|code| wifi_error("Open Wi-Fi", code))?;
    let interfaces = wlan
        .interfaces()
        .map_err(|code| wifi_error("Read Wi-Fi adapters", code))?;
    if interfaces.is_empty() {
        return Err("No Wi-Fi adapter is available.".into());
    }
    wlan_ok(unsafe {
        WlanRegisterNotification(
            wlan.0,
            WLAN_NOTIFICATION_SOURCE_ACM,
            false,
            Some(scan_notification),
            Some((&send as *const mpsc::Sender<ScanEvent>).cast()),
            None,
            None,
        )
    })
    .map_err(|code| wifi_error("Subscribe to Wi-Fi scans", code))?;

    let mut pending = Vec::new();
    let mut failure = None;
    for adapter in interfaces {
        let guid = adapter.InterfaceGuid;
        match wlan_ok(unsafe { WlanScan(wlan.0, &guid, None, None, None) }) {
            Ok(()) => pending.push(guid),
            Err(code) => failure = Some(wifi_error("Scan Wi-Fi networks", code)),
        }
    }
    let deadline = Instant::now() + Duration::from_secs(4);
    while !pending.is_empty() {
        let Ok((guid, complete)) =
            receive.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        else {
            failure
                .get_or_insert_with(|| "A Wi-Fi scan timed out. Showing available results.".into());
            break;
        };
        if let Some(index) = pending.iter().position(|adapter| *adapter == guid) {
            pending.swap_remove(index);
            if !complete {
                failure
                    .get_or_insert_with(|| "A Wi-Fi adapter could not complete its scan.".into());
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

fn connect_saved_wifi(
    interface: [u8; 16],
    raw_ssid: &[u8],
    profile_name: Option<&str>,
) -> ControlResult {
    let mut ssid = DOT11_SSID::default();
    if !visible_ssid(raw_ssid) || raw_ssid.len() > ssid.ucSSID.len() {
        return Err("The selected Wi-Fi network has an invalid SSID.".into());
    }
    let Some(profile_name) = profile_name else {
        return settings_fallback(
            w!("ms-settings:network-wifi"),
            "This network has no saved Wi-Fi profile",
        );
    };

    let guid = GUID::from_u128(u128::from_be_bytes(interface));
    let wlan = Wlan::open().map_err(|code| wifi_error("Open Wi-Fi", code))?;
    let entry = wlan
        .networks(&guid)
        .map_err(|code| wifi_error("Find a saved Wi-Fi profile", code))?
        .into_iter()
        .find(|entry| {
            entry.network.raw_ssid == raw_ssid
                && entry.network.profile_name.as_deref() == Some(profile_name)
        })
        .ok_or("The selected Wi-Fi profile is no longer available on this adapter.")?;
    if entry.network.connected {
        return Ok(());
    }

    ssid.uSSIDLength = raw_ssid.len() as u32;
    ssid.ucSSID[..raw_ssid.len()].copy_from_slice(raw_ssid);
    let profile = HSTRING::from(profile_name);
    let parameters = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(profile.as_ptr()),
        pDot11Ssid: &mut ssid,
        dot11BssType: entry.bss_type,
        ..Default::default()
    };
    wlan_ok(unsafe { WlanConnect(wlan.0, &guid, &parameters, None) })
        .map_err(|code| wifi_error("Connect to Wi-Fi", code))?;
    if wait_for(Duration::from_secs(10), || {
        wlan.connection(&guid).is_some_and(|connection| {
            connection_matches_ssid(&connection, raw_ssid)
                && utf16_prefix(&connection.strProfileName) == profile.as_wide()
        })
    }) {
        Ok(())
    } else {
        Err(format!(
            "Windows has not confirmed a connection to {}.",
            entry.network.ssid
        ))
    }
}

fn connection_matches_ssid(connection: &WLAN_CONNECTION_ATTRIBUTES, raw_ssid: &[u8]) -> bool {
    connection.isState == wlan_interface_state_connected
        && ssid_bytes(&connection.wlanAssociationAttributes.dot11Ssid) == Some(raw_ssid)
}

fn wifi_security(auth: DOT11_AUTH_ALGORITHM, secured: bool) -> WifiSecurity {
    if !secured {
        return WifiSecurity::Open;
    }
    match auth {
        DOT11_AUTH_ALGO_RSNA_PSK => WifiSecurity::Wpa2Psk,
        DOT11_AUTH_ALGO_WPA3_SAE => WifiSecurity::Wpa3Sae,
        _ => WifiSecurity::Enterprise,
    }
}

struct WifiPassword(String);

impl Drop for WifiPassword {
    fn drop(&mut self) {
        // Zero bytes are valid UTF-8 and volatile writes prevent dead-store elimination.
        wipe(unsafe { self.0.as_bytes_mut() });
    }
}

fn wipe<T: Copy + Default>(buffer: &mut [T]) {
    for item in buffer {
        unsafe { std::ptr::write_volatile(item, T::default()) };
    }
}

fn xml_escape_into(xml: &mut String, value: &str) {
    for ch in value.chars() {
        match ch {
            '&' => xml.push_str("&amp;"),
            '<' => xml.push_str("&lt;"),
            '>' => xml.push_str("&gt;"),
            '"' => xml.push_str("&quot;"),
            '\'' => xml.push_str("&apos;"),
            '\r' => xml.push_str("&#13;"),
            _ => xml.push(ch),
        }
    }
}

fn build_wifi_profile_xml(
    raw_ssid: &[u8],
    security: WifiSecurity,
    password: &str,
) -> ControlResult<(String, WifiPassword)> {
    use std::fmt::Write as _;

    if raw_ssid.is_empty() || raw_ssid.len() > 32 {
        return Err("The selected Wi-Fi network has an invalid SSID.".into());
    }
    let (auth, encryption) = match security {
        WifiSecurity::Open => ("open", "none"),
        WifiSecurity::Wpa2Psk => ("WPA2PSK", "AES"),
        WifiSecurity::Wpa3Sae => ("WPA3SAE", "AES"),
        WifiSecurity::Enterprise => return Err("Enterprise Wi-Fi requires Windows Settings".into()),
    };
    let key_type = if security == WifiSecurity::Open {
        None
    } else if (8..=63).contains(&password.len())
        && password.bytes().all(|byte| (32..=126).contains(&byte))
    {
        Some("passPhrase")
    } else if security == WifiSecurity::Wpa2Psk
        && password.len() == 64
        && password.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        Some("networkKey")
    } else {
        return Err("Password must be 8–63 characters".into());
    };

    let mut hex = String::with_capacity(raw_ssid.len() * 2);
    for byte in raw_ssid {
        write!(hex, "{byte:02X}").unwrap();
    }
    let name = std::str::from_utf8(raw_ssid).ok().filter(|name| {
        name.chars()
            .all(|ch| matches!(ch, '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'))
    });
    let profile_name = name.map_or_else(|| format!("SSID {hex}"), String::from);
    let mut xml = WifiPassword(String::with_capacity(1024));
    let output = &mut xml.0;
    output.push_str(
        r#"<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>"#,
    );
    xml_escape_into(output, &profile_name);
    write!(output, "</name><SSIDConfig><SSID><hex>{hex}</hex>").unwrap();
    if let Some(name) = name {
        output.push_str("<name>");
        xml_escape_into(output, name);
        output.push_str("</name>");
    }
    write!(output, "</SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>manual</connectionMode><MSM><security><authEncryption><authentication>{auth}</authentication><encryption>{encryption}</encryption><useOneX>false</useOneX></authEncryption>").unwrap();
    if let Some(key_type) = key_type {
        // Reserve before copying the secret so later appends cannot leave a freed copy.
        output.reserve(160 + password.len() * 6);
        write!(
            output,
            "<sharedKey><keyType>{key_type}</keyType><protected>false</protected><keyMaterial>"
        )
        .unwrap();
        xml_escape_into(output, password);
        output.push_str("</keyMaterial></sharedKey>");
    }
    output.push_str("</security></MSM></WLANProfile>");
    Ok((profile_name, xml))
}

fn join_wifi(
    interface: [u8; 16],
    raw_ssid: &[u8],
    security: WifiSecurity,
    password: WifiPassword,
    pending_fallback_profile: &mut PendingFallbackProfile,
) -> ControlResult {
    if security == WifiSecurity::Enterprise {
        drop(password);
        shell_open(w!("ms-settings:network-wifi"));
        return Err("Enterprise Wi-Fi requires Windows Settings".into());
    }

    let (profile_name, xml) = build_wifi_profile_xml(raw_ssid, security, &password.0)?;
    drop(password);
    let guid = GUID::from_u128(u128::from_be_bytes(interface));
    let wlan = Wlan::open().map_err(|code| wifi_error("Open Wi-Fi", code))?;
    let mut wide_xml = Vec::with_capacity(xml.0.len() + 1);
    wide_xml.extend(xml.0.encode_utf16());
    wide_xml.push(0);
    drop(xml);
    let profile = HSTRING::from(profile_name);
    let result = join_wifi_profile(
        &wlan,
        &guid,
        raw_ssid,
        &profile,
        &wide_xml,
        pending_fallback_profile,
    );
    wipe(&mut wide_xml);
    result
}

fn join_wifi_profile(
    wlan: &Wlan,
    guid: &GUID,
    raw_ssid: &[u8],
    profile: &HSTRING,
    xml: &[u16],
    pending_fallback_profile: &mut PendingFallbackProfile,
) -> ControlResult {
    let saved_profile_exists = wlan
        .networks(guid)
        .map_err(|code| wifi_error("Find saved Wi-Fi profiles", code))?
        .iter()
        .any(|entry| entry.network.raw_ssid == raw_ssid && entry.network.has_profile);
    let mut parameters = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_temporary_profile,
        strProfile: PCWSTR(xml.as_ptr()),
        dot11BssType: dot11_BSS_type_infrastructure,
        ..Default::default()
    };
    let wait_for_connection = |mode| {
        wait_for(Duration::from_secs(4), || {
            wlan.connection(guid).is_some_and(|connection| {
                connection_matches_profile(&connection, raw_ssid, profile, mode)
            })
        })
    };
    let timeout = "Windows has not confirmed the Wi-Fi connection. Check the password and signal.";
    let result = WIN32_ERROR(unsafe { WlanConnect(wlan.0, guid, &parameters, None) });
    match result {
        code if code.0 == 0 => {
            if !wait_for_connection(wlan_connection_mode_temporary_profile) {
                return Err(timeout.into());
            }
            if !saved_profile_exists {
                create_wifi_profile(wlan, guid, xml)
                    .map_err(|error| format!("Connected to Wi-Fi. {error}"))?;
            }
            return Ok(());
        }
        ERROR_NOT_SUPPORTED | ERROR_INVALID_PARAMETER => {}
        code => return Err(wifi_error("Connect to Wi-Fi", code.0)),
    }

    // Some drivers reject temporary profiles. Only delete profiles created by this attempt.
    if pending_fallback_profile.is_some() {
        return Err("Another Wi-Fi connection is still pending.".into());
    }
    if saved_profile_exists || !create_wifi_profile(wlan, guid, xml)? {
        return Err(
            "A saved Wi-Fi profile already exists. Use the saved connection or Windows Settings."
                .into(),
        );
    }
    *pending_fallback_profile = Some((*guid, profile.to_string_lossy(), raw_ssid.to_vec()));
    parameters.wlanConnectionMode = wlan_connection_mode_profile;
    parameters.strProfile = PCWSTR(profile.as_ptr());
    let code = unsafe { WlanConnect(wlan.0, guid, &parameters, None) };
    if code == 0 && wait_for_connection(wlan_connection_mode_profile) {
        *pending_fallback_profile = None;
        return Ok(());
    }
    let state = wlan.query::<WLAN_INTERFACE_STATE>(guid, wlan_intf_opcode_interface_state);
    let cleanup = fallback_wifi_cleanup(state, code != 0);
    if cleanup == FallbackWifiCleanup::Pending {
        return Err(WIFI_STILL_CONNECTING.into());
    }
    let error = if code == 0 {
        timeout.into()
    } else {
        wifi_error("Connect to Wi-Fi", code)
    };
    if cleanup == FallbackWifiCleanup::Delete {
        if let Err(cleanup_error) = delete_fallback_profile(wlan, guid, profile) {
            return Err(format!("{error} {cleanup_error}"));
        }
        *pending_fallback_profile = None;
    }
    Err(error)
}

fn connection_matches_profile(
    connection: &WLAN_CONNECTION_ATTRIBUTES,
    ssid: &[u8],
    profile: &HSTRING,
    mode: WLAN_CONNECTION_MODE,
) -> bool {
    connection_matches_ssid(connection, ssid)
        && connection.wlanConnectionMode == mode
        && utf16_prefix(&connection.strProfileName) == profile.as_wide()
}

fn poll_fallback_profile(
    pending: &mut PendingFallbackProfile,
    adapter: Option<[u8; 16]>,
) -> Option<ControlResult> {
    let (guid, name, ssid) = pending.as_ref()?;
    if adapter.is_some_and(|adapter| guid.to_u128().to_be_bytes() != adapter) {
        return None;
    }
    let wlan = match Wlan::open() {
        Ok(wlan) => wlan,
        Err(code) => return Some(Err(wifi_error("Check pending Wi-Fi connection", code))),
    };
    let profile = HSTRING::from(name.as_str());
    let state = wlan.query::<WLAN_INTERFACE_STATE>(guid, wlan_intf_opcode_interface_state);
    let failed = if state == Some(wlan_interface_state_connected) {
        let Some(connection) = wlan.connection(guid) else {
            return Some(Err(WIFI_STILL_CONNECTING.into()));
        };
        if connection_matches_profile(&connection, ssid, &profile, wlan_connection_mode_profile) {
            *pending = None;
            return Some(Ok(()));
        }
        connection.isState == wlan_interface_state_connected
            && (!connection_matches_ssid(&connection, ssid)
                || utf16_prefix(&connection.strProfileName) != profile.as_wide())
    } else {
        fallback_wifi_cleanup(state, false) == FallbackWifiCleanup::Delete
    };
    if !failed {
        return Some(Err(WIFI_STILL_CONNECTING.into()));
    }
    if let Err(error) = delete_fallback_profile(&wlan, guid, &profile) {
        return Some(Err(format!("Wi-Fi authentication failed. {error}")));
    }
    *pending = None;
    Some(Err("Wi-Fi authentication failed".into()))
}

fn delete_fallback_profile(wlan: &Wlan, guid: &GUID, profile: &HSTRING) -> ControlResult {
    let code =
        WIN32_ERROR(unsafe { WlanDeleteProfile(wlan.0, guid, PCWSTR(profile.as_ptr()), None) });
    if code.0 == 0 || code == ERROR_NOT_FOUND {
        Ok(())
    } else {
        Err(wifi_error("Remove failed Wi-Fi profile", code.0))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum FallbackWifiCleanup {
    Pending,
    Delete,
    Keep,
}

fn fallback_wifi_cleanup(
    state: Option<WLAN_INTERFACE_STATE>,
    explicit_failure: bool,
) -> FallbackWifiCleanup {
    let pending = [
        Some(wlan_interface_state_authenticating),
        Some(wlan_interface_state_associating),
        Some(wlan_interface_state_discovering),
    ];
    if pending.contains(&state) {
        FallbackWifiCleanup::Pending
    } else if explicit_failure
        || state == Some(wlan_interface_state_disconnected)
        || state == Some(wlan_interface_state_ad_hoc_network_formed)
    {
        FallbackWifiCleanup::Delete
    } else {
        FallbackWifiCleanup::Keep
    }
}

// False means Windows already has a profile with this name.
fn create_wifi_profile(wlan: &Wlan, guid: &GUID, xml: &[u16]) -> ControlResult<bool> {
    let mut reason = 0;
    let code = WIN32_ERROR(unsafe {
        WlanSetProfile(
            wlan.0,
            guid,
            WLAN_PROFILE_USER,
            PCWSTR(xml.as_ptr()),
            PCWSTR::null(),
            false,
            None,
            &mut reason,
        )
    });
    match code {
        code if code.0 == 0 => Ok(true),
        ERROR_ALREADY_EXISTS => Ok(false),
        code => {
            let error = wifi_error("Save Wi-Fi profile", code.0);
            Err(if reason == 0 {
                error
            } else {
                format!("{error} WLAN reason 0x{reason:08X}.")
            })
        }
    }
}

fn disconnect_current_wifi(interface: [u8; 16], raw_ssid: &[u8]) -> ControlResult {
    let guid = GUID::from_u128(u128::from_be_bytes(interface));
    let wlan = Wlan::open().map_err(|code| wifi_error("Open Wi-Fi", code))?;
    if !wlan
        .connection(&guid)
        .is_some_and(|connection| connection_matches_ssid(&connection, raw_ssid))
    {
        return Ok(());
    }
    wlan_ok(unsafe { WlanDisconnect(wlan.0, &guid, None) })
        .map_err(|code| wifi_error("Disconnect Wi-Fi", code))?;
    if wait_for(Duration::from_secs(2), || {
        wlan.interfaces().is_ok_and(|adapters| {
            adapters
                .iter()
                .find(|adapter| adapter.InterfaceGuid == guid)
                .is_none_or(|adapter| adapter.isState == wlan_interface_state_disconnected)
        })
    }) {
        Ok(())
    } else {
        Err("Windows has not confirmed that the selected Wi-Fi adapter disconnected.".into())
    }
}

fn wait_for(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        thread::sleep(remaining.min(Duration::from_millis(200)));
    }
}

struct BluetoothSearch(HBLUETOOTH_DEVICE_FIND);

impl Drop for BluetoothSearch {
    fn drop(&mut self) {
        let _ = unsafe { BluetoothFindDeviceClose(self.0) };
    }
}

struct BluetoothRadioSearch(HBLUETOOTH_RADIO_FIND);

impl Drop for BluetoothRadioSearch {
    fn drop(&mut self) {
        let _ = unsafe { BluetoothFindRadioClose(self.0) };
    }
}

fn change_bluetooth_services(
    address: u64,
    disconnect: bool,
    disabled_audio_services: &mut HashMap<u64, Vec<GUID>>,
) -> ControlResult {
    let unavailable = "Device requires Windows Bluetooth Settings";
    let params = BLUETOOTH_FIND_RADIO_PARAMS {
        dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
    };
    let mut radio = HANDLE::default();
    let search = BluetoothRadioSearch(
        unsafe { BluetoothFindFirstRadio(&params, &mut radio) }.map_err(|_| unavailable)?,
    );
    loop {
        let mut info = BLUETOOTH_DEVICE_INFO {
            dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        info.Address.Anonymous.ullLong = address;
        let mut changed = false;
        if unsafe { BluetoothGetDeviceInfo(radio, &mut info) } == 0
            && (info.fAuthenticated.as_bool() || info.fRemembered.as_bool())
        {
            if disconnect {
                let disabled = disable_installed_audio_services(radio, &info);
                changed = !disabled.is_empty();
                if changed {
                    disabled_audio_services.insert(address, disabled);
                }
            } else {
                let enable = |service: &GUID| unsafe {
                    BluetoothSetServiceState(radio, &info, service, BLUETOOTH_SERVICE_ENABLE) == 0
                };
                if let Some(services) = disabled_audio_services.get_mut(&address) {
                    let count = services.len();
                    services.retain(|service| !enable(service));
                    changed = services.len() != count;
                    if services.is_empty() {
                        disabled_audio_services.remove(&address);
                    }
                } else {
                    changed = enable(&AUDIO_SINK_SERVICE);
                }
            }
        }
        let _ = unsafe { CloseHandle(radio) };
        if changed {
            thread::sleep(Duration::from_millis(600));
            return Ok(());
        }
        if unsafe { BluetoothFindNextRadio(search.0, &mut radio) }.is_err() {
            return Err(unavailable.into());
        }
    }
}

const AUDIO_SINK_SERVICE: GUID = GUID::from_u128(0x0000110b_0000_1000_8000_00805f9b34fb);

fn disable_installed_audio_services(radio: HANDLE, info: &BLUETOOTH_DEVICE_INFO) -> Vec<GUID> {
    const AUDIO_SERVICES: [GUID; 4] = [
        AUDIO_SINK_SERVICE,
        GUID::from_u128(0x0000111e_0000_1000_8000_00805f9b34fb),
        GUID::from_u128(0x00001108_0000_1000_8000_00805f9b34fb),
        GUID::from_u128(0x0000110e_0000_1000_8000_00805f9b34fb),
    ];
    let mut count = 0;
    let code = unsafe { BluetoothEnumerateInstalledServices(radio, info, &mut count, None) };
    if (code != 0 && code != ERROR_MORE_DATA.0) || count == 0 {
        return Vec::new();
    }
    let mut installed = vec![GUID::zeroed(); count as usize];
    let code = unsafe {
        BluetoothEnumerateInstalledServices(radio, info, &mut count, Some(installed.as_mut_ptr()))
    };
    if code != 0 {
        return Vec::new();
    }
    installed.truncate(count as usize);
    AUDIO_SERVICES
        .into_iter()
        .filter(|service| installed.contains(service))
        .filter(|service| unsafe {
            BluetoothSetServiceState(radio, info, service, BLUETOOTH_SERVICE_DISABLE) == 0
        })
        .collect()
}

fn bluetooth_devices() -> ControlResult<Vec<BluetoothDevice>> {
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: true.into(),
        fReturnRemembered: true.into(),
        fReturnConnected: true.into(),
        ..Default::default()
    };
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    let mut devices = Vec::new();
    let search = match unsafe { BluetoothFindFirstDevice(&params, &mut info) } {
        Ok(handle) => BluetoothSearch(handle),
        Err(error) if error.code() == ERROR_NO_MORE_ITEMS.to_hresult() => return Ok(devices),
        Err(error) => return Err(format!("Could not list Bluetooth devices ({error}).")),
    };
    loop {
        let address = unsafe { info.Address.Anonymous.ullLong } & 0xFFFF_FFFF_FFFF;
        let name = String::from_utf16_lossy(utf16_prefix(&info.szName));
        devices.push(BluetoothDevice {
            name,
            address,
            connected: info.fConnected.as_bool(),
            remembered: info.fRemembered.as_bool() || info.fAuthenticated.as_bool(),
        });
        match unsafe { BluetoothFindNextDevice(search.0, &mut info) } {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_NO_MORE_ITEMS.to_hresult() => break,
            Err(error) => {
                return Err(format!(
                    "Could not finish listing Bluetooth devices ({error})."
                ))
            }
        }
    }
    Ok(devices)
}

fn paired_ble_devices() -> windows::core::Result<Vec<BluetoothDevice>> {
    const ADDRESS: &str = "System.Devices.Aep.DeviceAddress";
    const CONNECTED: &str = "System.Devices.Aep.IsConnected";

    let selector = BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?;
    let address_key = HSTRING::from(ADDRESS);
    let connected_key = HSTRING::from(CONNECTED);
    let properties =
        IIterable::<HSTRING>::try_from(vec![address_key.clone(), connected_key.clone()])?;
    let operation = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        &selector,
        &properties,
        DeviceInformationKind::AssociationEndpoint,
    )?;
    let endpoints = await_operation(operation, Instant::now() + Duration::from_secs(2))?;
    let mut devices = Vec::new();
    for index in 0..endpoints.Size()? {
        let endpoint = endpoints.GetAt(index)?;
        let properties = endpoint.Properties()?;
        let Some(address) = properties
            .Lookup(&address_key)
            .and_then(|value| value.cast::<IPropertyValue>()?.GetString())
            .ok()
            .and_then(|value| parse_bluetooth_address(&value.to_string_lossy()))
        else {
            continue;
        };
        let connected = properties
            .Lookup(&connected_key)
            .and_then(|value| value.cast::<IPropertyValue>()?.GetBoolean())
            .unwrap_or(false);
        devices.push(BluetoothDevice {
            name: endpoint.Name()?.to_string_lossy(),
            address,
            connected,
            remembered: true,
        });
    }
    Ok(devices)
}

fn parse_bluetooth_address(value: &str) -> Option<u64> {
    let hex: String = value.chars().filter(|c| *c != ':' && *c != '-').collect();
    if hex.len() != 12 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(&hex, 16)
        .ok()
        .filter(|&address| address != 0)
}

fn merge_bluetooth_devices(devices: &mut Vec<BluetoothDevice>) {
    // Classic and BLE may both report a dual-mode device. A shared name alone
    // is insufficient because two separate devices can have the same name.
    let mut by_address = HashMap::<u64, BluetoothDevice>::new();
    for device in devices.drain(..) {
        by_address
            .entry(device.address)
            .and_modify(|known| {
                if known.name.is_empty() {
                    known.name.clone_from(&device.name);
                }
                known.connected |= device.connected;
                known.remembered |= device.remembered;
            })
            .or_insert(device);
    }
    devices.extend(by_address.into_values().map(|mut device| {
        if device.name.is_empty() {
            device.name = format!("{:012X}", device.address);
        }
        device
    }));
    sort_bluetooth_devices(devices);
}

fn utf16_prefix(value: &[u16]) -> &[u16] {
    &value[..value
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(value.len())]
}

const NIGHT_LIGHT_KEY: PCWSTR = w!(
    r"Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.bluelightreductionstate\windows.data.bluelightreduction.bluelightreductionstate"
);

struct RegistryKey(HKEY);

impl Drop for RegistryKey {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

const WINDOWS_UPDATE_REBOOT_KEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired";
const WINDOWS_UPDATE_KEY_ACCESS: REG_SAM_FLAGS = REG_SAM_FLAGS(KEY_READ.0 | KEY_WOW64_64KEY.0);

impl RegistryKey {
    fn night_light(access: REG_SAM_FLAGS) -> Result<Self, WIN32_ERROR> {
        let mut key = HKEY::default();
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, NIGHT_LIGHT_KEY, 0, access, &mut key) };
        if status.0 == 0 {
            Ok(Self(key))
        } else {
            Err(status)
        }
    }

    fn hklm_exists(subkey: &str) -> bool {
        let wide = HSTRING::from(subkey);
        let mut key = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(wide.as_ptr()),
                0,
                WINDOWS_UPDATE_KEY_ACCESS,
                &mut key,
            )
        };
        if status.0 == 0 {
            let _guard = Self(key);
            true
        } else {
            false
        }
    }

    fn read(&self) -> Result<Vec<u8>, WIN32_ERROR> {
        // Supported state records fit in 64 bytes even with both full-width varints.
        let mut buffer = [0u8; 64];
        let mut len = buffer.len() as u32;
        let status = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR::null(),
                w!("Data"),
                RRF_RT_REG_BINARY,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        if status.0 != 0 {
            return Err(status);
        }
        buffer
            .get(..len as usize)
            .map(<[u8]>::to_vec)
            .ok_or(ERROR_MORE_DATA)
    }
}

fn change_night_light() -> ControlResult<bool> {
    let fallback = || {
        settings_fallback(
            w!("ms-settings:nightlight"),
            "Night light data is unavailable",
        )
    };
    let (key, data) = match RegistryKey::night_light(KEY_QUERY_VALUE | KEY_SET_VALUE)
        .and_then(|key| key.read().map(|data| (key, data)))
    {
        Ok(record) => record,
        Err(
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_UNSUPPORTED_TYPE | ERROR_MORE_DATA,
        ) => {
            return fallback();
        }
        Err(code) => {
            return Err(format!(
                "Could not read Night light data (Windows error {}).",
                code.0
            ))
        }
    };
    let Some(state) = NightLightState::parse(&data) else {
        return fallback();
    };
    if !state.usable {
        return Err("Night light is unavailable on this device.".into());
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "Could not read the clock for Night light.")?;
    let Some((next, on)) = toggle_night_light_record(state, now) else {
        return fallback();
    };
    unsafe { RegSetValueExW(key.0, w!("Data"), 0, REG_BINARY, Some(&next)) }
        .ok()
        .map_err(|error| format!("Could not write Night light data ({error})."))?;
    Ok(on)
}

// The CloudStore state uses Bond CompactBinary v1. Only the known envelope and
// state field encodings are accepted. See win-nightlight-cli's nightlight-registry-format.md.
const ENVELOPE: &[u8] = &[0x43, 0x42, 1, 0, 0x0a, 2, 1, 0, 0x2a, 6];
const PAYLOAD_LIST: &[u8] = &[0x2a, 0x2b, 0x0e];
const BOND_HEADER: &[u8] = &[0x43, 0x42, 1, 0];
const RUNNING: &[u8] = &[0x10, 0];
const TRANSITION_CAUSE: &[u8] = &[0xd0, 10];
const TRANSITION_TIME: &[u8] = &[0xc6, 20];
const USABLE: &[u8] = &[0xc2, 30];
const MAX_NIGHT_LIGHT_TIMESTAMP: u64 = 253_402_300_799;
const FILETIME_EPOCH_OFFSET_SECONDS: u64 = 11_644_473_600;
const FILETIME_TICKS_PER_SECOND: u64 = 10_000_000;

#[derive(Debug, Clone, Copy)]
struct NightLightState {
    modified: u64,
    on: bool,
    usable: bool,
}

impl NightLightState {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let mut data = bytes.strip_prefix(ENVELOPE)?;
        let modified = read_varint(&mut data)?;
        if modified == 0 || modified > MAX_NIGHT_LIGHT_TIMESTAMP {
            return None;
        }
        data = data.strip_prefix(PAYLOAD_LIST)?;
        let len = usize::try_from(read_varint(&mut data)?).ok()?;
        if data.get(len..)? != [0, 0, 0] {
            return None;
        }
        let mut payload = data.get(..len)?.strip_prefix(BOND_HEADER)?;
        let on = consume(&mut payload, RUNNING);
        if consume(&mut payload, TRANSITION_CAUSE) && !matches!(read_varint(&mut payload)?, 0 | 2) {
            return None;
        }
        if consume(&mut payload, TRANSITION_TIME) {
            read_varint(&mut payload)?;
        }
        let usable = if consume(&mut payload, USABLE) {
            match payload.split_first()? {
                (0, rest) => {
                    payload = rest;
                    false
                }
                (1, rest) => {
                    payload = rest;
                    true
                }
                _ => return None,
            }
        } else {
            true
        };
        (payload == [0]).then_some(Self {
            modified,
            on,
            usable,
        })
    }
}

fn toggle_night_light_record(state: NightLightState, now: Duration) -> Option<(Vec<u8>, bool)> {
    if !state.usable {
        return None;
    }
    let timestamp = state.modified.checked_add(2)?.max(now.as_secs());
    if timestamp > MAX_NIGHT_LIGHT_TIMESTAMP {
        return None;
    }
    let filetime = now
        .as_secs()
        .checked_add(FILETIME_EPOCH_OFFSET_SECONDS)?
        .checked_mul(FILETIME_TICKS_PER_SECOND)?
        .checked_add(u64::from(now.subsec_nanos() / 100))?;

    let on = !state.on;
    let mut payload = Vec::with_capacity(24);
    payload.extend_from_slice(BOND_HEADER);
    if on {
        payload.extend_from_slice(RUNNING);
    }
    // Bond zig-zag encodes the manual transition cause (signed 1) as 2.
    payload.extend_from_slice(TRANSITION_CAUSE);
    payload.push(2);
    payload.extend_from_slice(TRANSITION_TIME);
    write_varint(&mut payload, filetime);
    payload.push(0);

    let mut next = Vec::with_capacity(ENVELOPE.len() + PAYLOAD_LIST.len() + payload.len() + 14);
    next.extend_from_slice(ENVELOPE);
    write_varint(&mut next, timestamp);
    next.extend_from_slice(PAYLOAD_LIST);
    write_varint(&mut next, payload.len() as u64);
    next.extend_from_slice(&payload);
    next.extend_from_slice(&[0, 0, 0]);
    Some((next, on))
}

fn write_varint(bytes: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        bytes.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
}

fn consume(bytes: &mut &[u8], prefix: &[u8]) -> bool {
    if let Some(rest) = bytes.strip_prefix(prefix) {
        *bytes = rest;
        true
    } else {
        false
    }
}

fn read_varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..=63).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return (shift == 0 || byte != 0).then_some(value);
        }
    }
    None
}

fn power_status() -> Option<SYSTEM_POWER_STATUS> {
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    Some(status)
}

const BEST_POWER_EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const BALANCED_OVERLAY: GUID = GUID::zeroed();

type GetOverlay = unsafe extern "system" fn(*mut GUID) -> u32;
type SetActiveOverlay = unsafe extern "system" fn(*const GUID) -> u32;

struct OverlayApi {
    get_actual: Option<GetOverlay>,
    get_effective: Option<GetOverlay>,
    set: Option<SetActiveOverlay>,
}

fn overlay_api() -> &'static OverlayApi {
    static API: OnceLock<OverlayApi> = OnceLock::new();
    API.get_or_init(|| {
        // Keep the system DLL loaded for the lifetime of the cached function pointers.
        let module =
            unsafe { LoadLibraryExW(w!("powrprof.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) };
        let address = |name| {
            module
                .as_ref()
                .ok()
                .and_then(|&module| unsafe { GetProcAddress(module, name) })
        };
        OverlayApi {
            get_actual: address(s!("PowerGetActualOverlayScheme"))
                .map(|function| unsafe { std::mem::transmute::<_, GetOverlay>(function) }),
            get_effective: address(s!("PowerGetEffectiveOverlayScheme"))
                .map(|function| unsafe { std::mem::transmute::<_, GetOverlay>(function) }),
            set: address(s!("PowerSetActiveOverlayScheme"))
                .map(|function| unsafe { std::mem::transmute::<_, SetActiveOverlay>(function) }),
        }
    })
}

fn configured_overlay() -> ControlResult<GUID> {
    let api = overlay_api();
    read_overlay(api.get_actual).or_else(|_| read_overlay(api.get_effective))
}

fn read_overlay(get: Option<GetOverlay>) -> ControlResult<GUID> {
    let get = get.ok_or("Windows Power Mode is unavailable.")?;
    let mut scheme = BALANCED_OVERLAY;
    let code = unsafe { get(&mut scheme) };
    if code == 0 {
        Ok(scheme)
    } else {
        Err(format!(
            "Could not read Windows Power Mode (Windows error {code})."
        ))
    }
}

#[derive(Default)]
struct PowerOverlay {
    previous: Option<GUID>,
}

impl PowerOverlay {
    fn toggle(&mut self) -> ControlResult {
        let current = configured_overlay()?;
        let set = overlay_api()
            .set
            .ok_or("Windows Power Mode is unavailable.")?;
        self.apply(current, |scheme| unsafe { set(scheme) })
            .or_else(|code| {
                settings_fallback(
                    w!("ms-settings:batterysaver"),
                    &format!("Could not change Windows Power Mode (Windows error {code})"),
                )
            })
    }

    fn apply(&mut self, current: GUID, set: impl FnOnce(&GUID) -> u32) -> Result<(), u32> {
        let enabling = current != BEST_POWER_EFFICIENCY;
        let desired = if enabling {
            BEST_POWER_EFFICIENCY
        } else {
            self.previous.unwrap_or(BALANCED_OVERLAY)
        };
        let code = set(&desired);
        if code != 0 {
            return Err(code);
        }
        self.previous = enabling.then_some(current);
        Ok(())
    }
}

fn battery_status(status: &SYSTEM_POWER_STATUS) -> (Option<u8>, bool) {
    let flags = status.BatteryFlag;
    let percent = (status.BatteryLifePercent <= 100 && (flags == 255 || flags & 128 == 0))
        .then_some(status.BatteryLifePercent);
    let charging = flags != 255 && flags & 128 == 0 && flags & 8 != 0;
    (percent, charging)
}

fn shell_open(uri: PCWSTR) -> bool {
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            uri,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    }
    .0 as isize
        > 32
}

fn settings_fallback<T>(uri: PCWSTR, reason: &str) -> ControlResult<T> {
    let note = if shell_open(uri) {
        "Opened Windows Settings."
    } else {
        "Could not open Windows Settings."
    };
    Err(format!("{reason}. {note}"))
}

fn open_settings(uri: &'static str) {
    let _ = thread::Builder::new()
        .name("quick-controls-settings".into())
        .spawn(move || {
            let _winrt = unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }
                .ok()
                .map(|()| WinRt);
            shell_open(PCWSTR(HSTRING::from(uri).as_ptr()));
        });
}

pub fn open_accessibility_settings() {
    open_settings("ms-settings:easeofaccess");
}

pub fn open_windows_settings() {
    open_settings("ms-settings:");
}

pub fn open_windows_update() {
    open_settings("ms-settings:windowsupdate");
}

fn is_reboot_key_present<F: FnOnce(&str) -> bool>(key_exists: F) -> bool {
    key_exists(WINDOWS_UPDATE_REBOOT_KEY)
}

/// Checks strictly the authoritative Windows Update reboot-required HKLM key (`64-bit` view).
pub fn is_windows_update_reboot_pending() -> bool {
    is_reboot_key_present(RegistryKey::hklm_exists)
}

pub fn open_battery_settings() {
    open_settings("ms-settings:batterysaver");
}

pub fn open_wifi_settings() {
    open_settings("ms-settings:network-wifi");
}

pub fn open_bluetooth_settings() {
    open_settings("ms-settings:bluetooth");
}

pub fn trigger_live_captions() {
    let _ = thread::Builder::new()
        .name("quick-controls-captions".into())
        .spawn(|| {
            let _winrt = unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }
                .ok()
                .map(|()| WinRt);
            if let Some(executable) = live_captions_executable() {
                let path = HSTRING::from(executable.as_os_str());
                if shell_open(PCWSTR(path.as_ptr())) {
                    return;
                }
            }
            shell_open(w!("ms-settings:easeofaccess-closedcaptioning"));
        });
}

fn live_captions_executable() -> Option<PathBuf> {
    let mut directory = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut directory)) } as usize;
    if len == 0 || len >= directory.len() {
        return None;
    }
    let executable = PathBuf::from(OsString::from_wide(&directory[..len])).join("LiveCaptions.exe");
    executable.is_file().then_some(executable)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Captured OFF record with a manual cause and a nine-byte FILETIME.
    const NIGHT_LIGHT_OFF: &[u8] = &[
        0x43, 0x42, 1, 0, 0x0a, 2, 1, 0, 0x2a, 6, 0xc1, 0x98, 0x99, 0xfb, 5, 0x2a, 0x2b, 0x0e,
        0x13, 0x43, 0x42, 1, 0, 0xd0, 0x0a, 2, 0xc6, 0x14, 0xf9, 0x9f, 0xbe, 0xbb, 0x8d, 0xe2,
        0xf0, 0xec, 1, 0, 0, 0, 0,
    ];

    #[test]
    fn night_light_reads_on_and_off_records() {
        let off = NightLightState::parse(NIGHT_LIGHT_OFF).unwrap();
        assert!(!off.on);
        assert!(off.usable);

        let mut on_record = NIGHT_LIGHT_OFF.to_vec();
        on_record.splice(23..23, [0x10, 0]);
        on_record[18] += 2;
        let on = NightLightState::parse(&on_record).unwrap();
        assert!(on.on);
        assert!(on.usable);
    }

    #[test]
    fn night_light_rejects_truncation_and_unrecognized_fields() {
        for end in 0..NIGHT_LIGHT_OFF.len() {
            assert!(NightLightState::parse(&NIGHT_LIGHT_OFF[..end]).is_none());
        }
        for (index, value) in [
            (0, 0),
            (10, 0),
            (14, 0),
            (18, 255),
            (23, 0xd1),
            (25, 4),
            (36, 0),
        ] {
            let mut malformed = NIGHT_LIGHT_OFF.to_vec();
            malformed[index] = value;
            assert!(NightLightState::parse(&malformed).is_none(), "byte {index}");
        }
        let mut extra = NIGHT_LIGHT_OFF.to_vec();
        extra.push(0);
        assert!(NightLightState::parse(&extra).is_none());
        assert!(read_varint(&mut [0xff; 10].as_slice()).is_none());
        assert!(read_varint(&mut [0x80, 0].as_slice()).is_none());
    }

    #[test]
    fn night_light_reads_but_refuses_to_toggle_unusable_state() {
        let mut bytes = NIGHT_LIGHT_OFF.to_vec();
        bytes.splice(37..37, [0xc2, 30, 0]);
        bytes[18] += 3;
        let state = NightLightState::parse(&bytes).unwrap();
        assert!(!state.usable);
        assert!(!state.on);
        assert!(toggle_night_light_record(state, Duration::ZERO).is_none());
    }

    #[test]
    fn wifi_deduplicates_and_ranks_connected_profile_signal_and_name() {
        let network = |ssid: &str, signal_pct, connected, has_profile: bool| WifiNetwork {
            ssid: ssid.into(),
            interface_guid: [0; 16],
            raw_ssid: ssid.as_bytes().to_vec(),
            profile_name: has_profile.then(|| ssid.into()),
            signal_pct,
            connected,
            has_profile,
            secured: false,
            security: WifiSecurity::Open,
        };
        let connected = network("Active", 10, true, false);
        let saved = network("Saved", 15, false, true);
        let stronger = network("Strong", 70, false, false);
        let tied = network("Tie", 70, false, false);
        let results = sorted_wifi_networks(vec![
            tied.clone(),
            network("Active", 100, false, true),
            stronger.clone(),
            network("Saved", 99, false, false),
            connected.clone(),
            saved.clone(),
            network("", 100, true, true),
            network("Strong", 5, false, false),
            network("Active", 2, true, false),
        ]);
        assert_eq!(results, [connected, saved, stronger, tied]);
    }

    #[test]
    fn ssid_uses_the_reported_length_and_rejects_hidden_entries() {
        let mut ssid = DOT11_SSID {
            uSSIDLength: 0,
            ucSSID: [0; 32],
        };
        assert_eq!(ssid_bytes(&ssid), None);
        ssid.uSSIDLength = 33;
        assert_eq!(ssid_bytes(&ssid), None);
        ssid.uSSIDLength = 4;
        assert_eq!(ssid_bytes(&ssid), None);
        ssid.ucSSID[..5].copy_from_slice(b"HomeX");
        assert_eq!(ssid_bytes(&ssid), Some(b"Home".as_slice()));
    }

    #[test]
    fn disconnect_revalidation_requires_connected_state_and_exact_ssid_bytes() {
        let mut connection = WLAN_CONNECTION_ATTRIBUTES {
            isState: wlan_interface_state_connected,
            ..Default::default()
        };
        let ssid = &mut connection.wlanAssociationAttributes.dot11Ssid;
        ssid.uSSIDLength = 1;
        ssid.ucSSID[0] = 0xfe;

        assert!(connection_matches_ssid(&connection, &[0xfe]));
        assert!(!connection_matches_ssid(&connection, &[0xff]));
        assert!(!connection_matches_ssid(&connection, &[0xfe, 0]));
        connection.isState = wlan_interface_state_disconnected;
        assert!(!connection_matches_ssid(&connection, &[0xfe]));
    }

    #[test]
    fn fallback_confirmation_requires_matching_ssid_profile_and_mode() {
        let profile = HSTRING::from("Home");
        let mode = wlan_connection_mode_profile;
        let mut connection = WLAN_CONNECTION_ATTRIBUTES {
            isState: wlan_interface_state_connected,
            wlanConnectionMode: mode,
            ..Default::default()
        };
        connection.strProfileName[..4].copy_from_slice(profile.as_wide());
        connection.wlanAssociationAttributes.dot11Ssid.uSSIDLength = 1;
        connection.wlanAssociationAttributes.dot11Ssid.ucSSID[0] = 0xfe;

        assert!(connection_matches_profile(
            &connection,
            &[0xfe],
            &profile,
            mode
        ));
        assert!(!connection_matches_profile(
            &connection,
            &[0xff],
            &profile,
            mode
        ));
        assert!(!connection_matches_profile(
            &connection,
            &[0xfe],
            &HSTRING::from("Other"),
            mode
        ));
        connection.wlanConnectionMode = wlan_connection_mode_temporary_profile;
        assert!(!connection_matches_profile(
            &connection,
            &[0xfe],
            &profile,
            mode
        ));
    }

    #[test]
    fn wifi_keeps_same_named_networks_with_distinct_adapter_or_raw_ssid() {
        let network = |interface_guid, byte, signal_pct| WifiNetwork {
            interface_guid,
            raw_ssid: vec![byte],
            ssid: String::from_utf8_lossy(&[byte]).into_owned(),
            signal_pct,
            profile_name: None,
            has_profile: false,
            secured: false,
            security: WifiSecurity::Open,
            connected: false,
        };
        let first = network([1; 16], 0xfe, 90);
        let second = network([2; 16], 0xfe, 80);
        let third = network([1; 16], 0xff, 70);
        assert_eq!(first.ssid, third.ssid);
        assert_eq!(
            sorted_wifi_networks(vec![
                third.clone(),
                second.clone(),
                network([1; 16], 0xfe, 20),
                first.clone(),
            ]),
            [first, second, third],
        );
    }

    #[test]
    fn bluetooth_sorts_connected_then_by_name() {
        let device = |name: &str, address, connected| BluetoothDevice {
            name: name.into(),
            address,
            connected,
            remembered: true,
        };
        let mut devices = vec![
            device("Alpha", 1, false),
            device("Zeta", 2, true),
            device("Beta", 3, true),
            device("Omega", 4, false),
        ];
        sort_bluetooth_devices(&mut devices);
        assert_eq!(
            devices
                .iter()
                .map(|device| device.address)
                .collect::<Vec<_>>(),
            [3, 2, 1, 4]
        );
    }

    #[test]
    fn bluetooth_merges_transport_records_without_collapsing_shared_names() {
        let address = parse_bluetooth_address("12:34:56:78:9a:bc").unwrap();
        assert_eq!(parse_bluetooth_address("123456789ABC"), Some(address));
        assert_eq!(parse_bluetooth_address("not an address"), None);
        let mut devices = vec![
            BluetoothDevice {
                name: String::new(),
                address,
                connected: false,
                remembered: false,
            },
            BluetoothDevice {
                name: "Headset".into(),
                address,
                connected: true,
                remembered: true,
            },
            BluetoothDevice {
                name: "Headset".into(),
                address: 2,
                connected: false,
                remembered: true,
            },
        ];
        merge_bluetooth_devices(&mut devices);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].name, "Headset");
        assert!(devices[0].connected && devices[0].remembered);
        assert_eq!(devices[1].address, 2);
    }

    #[test]
    fn battery_percentage_and_charging_follow_windows_sentinels() {
        let battery = |percent, flags| {
            battery_status(&SYSTEM_POWER_STATUS {
                BatteryLifePercent: percent,
                BatteryFlag: flags,
                ..Default::default()
            })
        };
        assert_eq!(battery(100, 1), (Some(100), false));
        assert_eq!(battery(52, 9), (Some(52), true));
        assert_eq!(battery(0, 4), (Some(0), false));
        assert_eq!(battery(255, 128), (None, false));
        assert_eq!(battery(255, 255), (None, false));
        assert_eq!(battery(101, 0), (None, false));
        assert_eq!(battery(70, 255), (Some(70), false));
        assert_eq!(battery(255, 8), (None, true));
    }

    #[test]
    fn controller_is_lazy_and_only_versions_changed_snapshots() {
        let controller = QuickControlsController::new();
        assert!(controller.worker.get().is_none());
        assert_eq!(controller.snapshot(), QuickControlsSnapshot::default());
        assert_eq!(controller.version(), 0);

        controller.shared.publish(QuickControlsSnapshot::default());
        assert_eq!(controller.version(), 0);
        let next = QuickControlsSnapshot {
            wifi_scanning: true,
            ..Default::default()
        };
        controller.shared.publish(next.clone());
        controller.shared.publish(next);
        let snapshot = controller.snapshot();
        assert_eq!(snapshot.version, 1);
        assert!(snapshot.wifi_scanning);
        assert!(controller.worker.get().is_none());
    }

    const CHALZ_NIGHT_LIGHT_ON: &[u8] = &[
        0x43, 0x42, 0x01, 0x00, 0x0a, 0x02, 0x01, 0x00, 0x2a, 0x06, 0x90, 0xf0, 0xc6, 0xd7, 0x06,
        0x2a, 0x2b, 0x0e, 0x15, 0x43, 0x42, 0x01, 0x00, 0x10, 0x00, 0xd0, 0x0a, 0x02, 0xc6, 0x14,
        0x9f, 0xa6, 0x9e, 0xc1, 0xb3, 0x88, 0xdc, 0xee, 0x01, 0x00, 0x00, 0x00, 0x00,
    ];

    #[test]
    fn night_light_toggles_captured_record_and_increments_timestamp() {
        let now = Duration::from_millis(1_794_226_192_123);
        let state = NightLightState::parse(CHALZ_NIGHT_LIGHT_ON).unwrap();
        let (off, off_state) = toggle_night_light_record(state, now).unwrap();
        assert!(!off_state);
        assert_eq!(off.len(), 41);
        assert_eq!(off[18], 0x13);
        assert_eq!(&off[19..28], &[0x43, 0x42, 1, 0, 0xd0, 10, 2, 0xc6, 20]);
        let mut transition = &off[28..];
        assert_eq!(read_varint(&mut transition), Some(134_386_997_921_230_000));
        assert_eq!(transition, &[0, 0, 0, 0]);
        let parsed = NightLightState::parse(&off).unwrap();
        assert!(!parsed.on);
        assert_eq!(parsed.modified, 1_794_226_194);

        let (on, on_state) = toggle_night_light_record(parsed, now).unwrap();
        assert!(on_state);
        assert_eq!(on.len(), 43);
        assert_eq!(on[18], 0x15);
        assert_eq!(&on[23..25], RUNNING);
        assert_eq!(&on[25..], &off[23..]);
        let parsed = NightLightState::parse(&on).unwrap();
        assert!(parsed.on);
        assert_eq!(parsed.modified, 1_794_226_196);
    }

    #[test]
    fn night_light_rejects_corrupted_markers_in_captured_record() {
        for index in [0, 15, 18, 19, 23, 24, 25, 28, 41] {
            let mut malformed = CHALZ_NIGHT_LIGHT_ON.to_vec();
            malformed[index] = 0xff;
            assert!(NightLightState::parse(&malformed).is_none(), "byte {index}");
        }
    }

    #[test]
    fn night_light_handles_timestamp_carry_without_moving_payload_fields() {
        for (before, after) in [(0x7e, 0x80), (0x7f, 0x81)] {
            let mut record = CHALZ_NIGHT_LIGHT_ON.to_vec();
            record.splice(10..15, [before]);
            let state = NightLightState::parse(&record).unwrap();
            let (off, _) = toggle_night_light_record(state, Duration::ZERO).unwrap();
            assert_eq!(&off[10..12], &[after, 1]);
            assert_eq!(&off[12..15], PAYLOAD_LIST);
            assert_eq!(&off[15..21], &[0x13, 0x43, 0x42, 1, 0, 0xd0]);
            assert!(!NightLightState::parse(&off).unwrap().on);
        }
    }

    #[test]
    fn night_light_uses_current_unix_time_and_rejects_timestamp_overflow() {
        let mut record = CHALZ_NIGHT_LIGHT_ON.to_vec();
        let now = Duration::from_secs(1_800_000_000);
        let state = NightLightState::parse(&record).unwrap();
        let (off, _) = toggle_night_light_record(state, now).unwrap();
        assert_eq!(
            NightLightState::parse(&off).unwrap().modified,
            now.as_secs()
        );

        let mut timestamp = Vec::new();
        write_varint(&mut timestamp, MAX_NIGHT_LIGHT_TIMESTAMP);
        record.splice(10..15, timestamp);
        let state = NightLightState::parse(&record).unwrap();
        assert!(toggle_night_light_record(state, now).is_none());
    }

    #[test]
    fn wifi_fallback_keeps_pending_profiles_even_after_an_explicit_error() {
        for state in [
            wlan_interface_state_authenticating,
            wlan_interface_state_associating,
            wlan_interface_state_discovering,
        ] {
            for explicit_failure in [false, true] {
                assert_eq!(
                    fallback_wifi_cleanup(Some(state), explicit_failure),
                    FallbackWifiCleanup::Pending
                );
            }
        }
    }

    #[test]
    fn wifi_fallback_deletes_only_after_terminal_state_or_explicit_failure() {
        for state in [
            wlan_interface_state_disconnected,
            wlan_interface_state_ad_hoc_network_formed,
        ] {
            assert_eq!(
                fallback_wifi_cleanup(Some(state), false),
                FallbackWifiCleanup::Delete
            );
        }
        for state in [
            None,
            Some(wlan_interface_state_disconnecting),
            Some(wlan_interface_state_connected),
        ] {
            assert_eq!(
                fallback_wifi_cleanup(state, false),
                FallbackWifiCleanup::Keep
            );
        }
        assert_eq!(
            fallback_wifi_cleanup(None, true),
            FallbackWifiCleanup::Delete
        );
    }

    #[test]
    fn wifi_profile_escapes_xml_and_encodes_cjk_ssid() {
        let (name, xml) =
            build_wifi_profile_xml(b"A&<>\"'B", WifiSecurity::Wpa2Psk, "pw&<>\"'!").unwrap();
        assert_eq!(name, "A&<>\"'B");
        assert!(xml.0.contains("<name>A&amp;&lt;&gt;&quot;&apos;B</name>"));
        assert!(xml
            .0
            .contains("<keyMaterial>pw&amp;&lt;&gt;&quot;&apos;!</keyMaterial>"));
        assert!(xml.0.contains("<authentication>WPA2PSK</authentication>"));

        let (name, xml) = build_wifi_profile_xml(
            "这不是免费的_5".as_bytes(),
            WifiSecurity::Wpa3Sae,
            "longpassword",
        )
        .unwrap();
        assert_eq!(name, "这不是免费的_5");
        assert!(xml
            .0
            .contains("<hex>E8BF99E4B88DE698AFE5858DE8B4B9E79A845F35</hex>"));
        assert!(xml.0.contains("<authentication>WPA3SAE</authentication>"));
        assert!(xml.0.contains("<keyType>passPhrase</keyType>"));
    }

    #[test]
    fn wifi_open_profile_accepts_raw_ssid_and_omits_shared_key() {
        let (_, xml) = build_wifi_profile_xml(&[0xfe, 0xff], WifiSecurity::Open, "").unwrap();
        assert!(xml.0.contains("<SSID><hex>FEFF</hex></SSID>"));
        assert!(xml
            .0
            .contains("<authentication>open</authentication><encryption>none</encryption>"));
        assert!(!xml.0.contains("sharedKey"));
    }

    #[test]
    fn wifi_profile_validates_passphrase_and_raw_psk() {
        let raw_key = "a".repeat(64);
        let (_, xml) = build_wifi_profile_xml(b"WiFi", WifiSecurity::Wpa2Psk, &raw_key).unwrap();
        assert!(xml.0.contains("<keyType>networkKey</keyType>"));
        assert!(build_wifi_profile_xml(b"WiFi", WifiSecurity::Wpa3Sae, &raw_key).is_err());
        for invalid in ["1234567", "éééééééé", "1234567\0", &"z".repeat(64)] {
            assert!(matches!(
                build_wifi_profile_xml(b"WiFi", WifiSecurity::Wpa2Psk, invalid),
                Err(note) if note == "Password must be 8–63 characters"
            ));
        }
        for valid in ["12345678", &"z".repeat(63)] {
            assert!(build_wifi_profile_xml(b"WiFi", WifiSecurity::Wpa2Psk, valid).is_ok());
        }
    }

    #[test]
    fn power_overlay_restores_previous_or_balanced_and_keeps_state_on_failure() {
        let performance = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);
        let mut overlays = PowerOverlay::default();
        overlays
            .apply(BEST_POWER_EFFICIENCY, |scheme| {
                assert_eq!(*scheme, BALANCED_OVERLAY);
                0
            })
            .unwrap();
        assert_eq!(overlays.apply(performance, |_| 5), Err(5));
        assert_eq!(overlays.previous, None);
        overlays
            .apply(performance, |scheme| {
                assert_eq!(*scheme, BEST_POWER_EFFICIENCY);
                0
            })
            .unwrap();
        assert_eq!(overlays.apply(BEST_POWER_EFFICIENCY, |_| 5), Err(5));
        assert_eq!(overlays.previous, Some(performance));
        overlays
            .apply(BEST_POWER_EFFICIENCY, |scheme| {
                assert_eq!(*scheme, performance);
                0
            })
            .unwrap();
        assert_eq!(overlays.previous, None);
    }

    #[test]
    fn windows_update_reboot_check_uses_strictly_authoritative_hklm_key_and_64bit_view() {
        assert!(!QuickControlsSnapshot::default().windows_update_pending);
        assert_ne!(WINDOWS_UPDATE_KEY_ACCESS.0 & KEY_READ.0, 0);
        assert_ne!(WINDOWS_UPDATE_KEY_ACCESS.0 & KEY_WOW64_64KEY.0, 0);

        let mut checked = Vec::new();
        assert!(!is_reboot_key_present(|key| {
            checked.push(key.to_string());
            false
        }));
        assert_eq!(
            checked,
            vec![r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired"]
        );
        assert!(is_reboot_key_present(|key| key.ends_with("RebootRequired")));
        assert!(!is_reboot_key_present(|key| {
            key.contains("Component Based Servicing") || key.contains("PendingFileRenameOperations")
        }));

        let controller = QuickControlsController::new();
        controller.shared.publish_windows_update(false);
        assert_eq!(controller.version(), 0);
        controller.shared.publish_windows_update(true);
        assert_eq!(controller.version(), 1);
        assert!(controller.snapshot().windows_update_pending);
        controller.shared.publish_windows_update(true);
        assert_eq!(controller.version(), 1);
        assert!(controller.worker.get().is_none());
        assert!(controller.update_worker.get().is_none());
    }
}
