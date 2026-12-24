use super::calendar;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::{c_void, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::{ffi::OsStringExt, process::CommandExt};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{Owned, GUID};
use windows::Win32::Devices::DeviceAndDriverInstallation as setup;
use windows::Win32::Devices::Properties::{
    DEVPKEY_DeviceContainer_IsConnected, DEVPKEY_Device_BusReportedDeviceDesc,
    DEVPKEY_Device_ClassGuid, DEVPKEY_Device_ContainerId, DEVPKEY_Device_DevNodeStatus,
    DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_EnumeratorName, DEVPKEY_Device_FriendlyName,
    DEVPKEY_Device_HardwareIds, DEVPKEY_Device_Parent, DEVPROPKEY, DEVPROPTYPE,
    DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING,
    DEVPROP_TYPE_STRING_LIST, DEVPROP_TYPE_UINT32,
};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Power::{
    BatteryDeviceName, BatteryManufactureName, GetSystemPowerStatus,
    BATTERY_QUERY_INFORMATION_LEVEL, BATTERY_STATUS, BATTERY_UNKNOWN_CAPACITY,
    BATTERY_UNKNOWN_RATE, BATTERY_UNKNOWN_VOLTAGE, BATTERY_WAIT_STATUS, IOCTL_BATTERY_QUERY_STATUS,
    SYSTEM_POWER_STATUS,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

const IOCTL_CACHE_TTL: Duration = Duration::from_secs(60);
const DEVICE_CACHE_TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStatus {
    pub has_battery: bool,
    pub percent: u8,
    pub ac_online: bool,
    pub charging: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BatteryHealth {
    pub has_battery: bool,
    pub percent: u8,
    pub ac_online: bool,
    pub charging: bool,
    pub design_capacity_mwh: u32,
    pub full_charge_mwh: u32,
    pub capacity_is_relative: bool,
    pub packs_partial: bool,
    pub health_pct: Option<u8>,
    pub cycle_count: Option<u32>,
    pub life_secs: Option<u32>,
    /// Signed milliwatts. Negative means discharging.
    pub rate_mw: Option<i32>,
    /// First available pack voltage. Voltages across packs are not additive.
    pub voltage_mv: Option<u32>,
    /// Sum across all system packs, only when every pack reports absolute units.
    pub current_capacity_mwh: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatteryDetails {
    pub device_name: Option<String>,
    pub manufacturer: Option<String>,
    pub chemistry: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryDeviceKind {
    Headphones,
    Mouse,
    Keyboard,
    Gamepad,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedBatteryDevice {
    pub name: String,
    pub percent: u8,
    pub kind: BatteryDeviceKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeripheralTransport {
    Usb,
    Wireless,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedPeripheral {
    pub name: String,
    pub kind: BatteryDeviceKind,
    pub transport: PeripheralTransport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerEvent {
    PluggedIn(u8),
    Unplugged(u8),
    LowBattery(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BatteryIoctlInfo {
    design_capacity_mwh: u32,
    full_charge_mwh: u32,
    capacity_is_relative: bool,
    packs_partial: bool,
    cycle_count: Option<u32>,
}

pub struct PowerMonitor {
    last: Option<BatteryStatus>,
    low_notified: bool,
    cached_ioctl: Option<BatteryIoctlInfo>,
    cached_details: Option<BatteryDetails>,
    last_ioctl_at: Option<Instant>,
    rate_sources: Vec<RateSource>,
    device_cache: Option<(Instant, Vec<ConnectedBatteryDevice>)>,
    peripheral_cache: Option<(Instant, Vec<ConnectedPeripheral>)>,
}

impl PowerMonitor {
    pub fn new() -> Self {
        let cur = read_power_status().map(|(st, _)| st);
        Self {
            low_notified: cur
                .map(|s| s.percent <= 20 && !s.ac_online)
                .unwrap_or(false),
            last: cur,
            cached_ioctl: None,
            cached_details: None,
            last_ioctl_at: None,
            rate_sources: Vec::new(),
            device_cache: None,
            peripheral_cache: None,
        }
    }

    pub fn poll(&mut self) -> Option<PowerEvent> {
        let (cur, _) = read_power_status()?;
        if !cur.has_battery {
            self.last = Some(cur);
            return None;
        }
        let mut ev = None;
        if let Some(prev) = self.last {
            if cur.ac_online && !prev.ac_online {
                self.low_notified = false;
                ev = Some(PowerEvent::PluggedIn(cur.percent));
            } else if !cur.ac_online && prev.ac_online {
                ev = Some(PowerEvent::Unplugged(cur.percent));
            } else if !cur.ac_online && cur.percent <= 20 && !self.low_notified {
                self.low_notified = true;
                ev = Some(PowerEvent::LowBattery(cur.percent));
            } else if cur.percent > 25 {
                self.low_notified = false;
            }
        }
        self.last = Some(cur);
        ev
    }

    /// Basic polls never query live status or request device strings.
    pub fn health(&mut self) -> BatteryHealth {
        let Some((status, life_secs)) = read_power_status() else {
            self.cached_details = None;
            self.last_ioctl_at = None;
            return BatteryHealth::default();
        };
        if !status.has_battery {
            self.cached_details = None;
            self.last_ioctl_at = None;
            return BatteryHealth {
                has_battery: false,
                ac_online: status.ac_online,
                ..Default::default()
            };
        }

        let needs_refresh = self
            .last_ioctl_at
            .map(|t| t.elapsed() >= IOCTL_CACHE_TTL)
            .unwrap_or(true);
        if needs_refresh {
            self.rate_sources.clear();
            self.cached_details = None;
            self.cached_ioctl = query_battery_ioctl(&mut self.rate_sources);
            self.last_ioctl_at = Some(Instant::now());
        }

        let (
            design_capacity_mwh,
            full_charge_mwh,
            capacity_is_relative,
            packs_partial,
            cycle_count,
        ) = match self.cached_ioctl {
            Some(info) => (
                info.design_capacity_mwh,
                info.full_charge_mwh,
                info.capacity_is_relative,
                info.packs_partial,
                info.cycle_count,
            ),
            None => (0, 0, false, false, None),
        };

        BatteryHealth {
            has_battery: true,
            percent: status.percent,
            ac_online: status.ac_online,
            charging: status.charging,
            design_capacity_mwh,
            full_charge_mwh,
            capacity_is_relative,
            packs_partial,
            health_pct: compute_health_pct(full_charge_mwh, design_capacity_mwh),
            cycle_count,
            life_secs,
            rate_mw: None,
            voltage_mv: None,
            current_capacity_mwh: None,
        }
    }

    /// Worker only. A driver can block even when the status timeout is zero.
    pub fn health_with_rate(&mut self) -> BatteryHealth {
        let mut health = self.health();
        if health.has_battery && !self.rate_sources.is_empty() {
            let readings = self.rate_sources.iter().map(|source| {
                (
                    source.relative,
                    source.read_status(&mut self.cached_details),
                )
            });
            apply_live_status(&mut health, readings);
        }
        health
    }

    /// Reads the last worker cache only, without opening a device.
    pub fn details(&self) -> BatteryDetails {
        self.cached_details.clone().unwrap_or_default()
    }

    /// Worker only. Cache empty scans too, including on desktops without a pack.
    pub fn connected_devices(&mut self) -> Vec<ConnectedBatteryDevice> {
        if let Some((at, devices)) = &self.device_cache {
            if at.elapsed() < DEVICE_CACHE_TTL {
                return devices.clone();
            }
        }
        let devices = query_connected_batteries();
        // A refreshed battery list can change which peripherals should be hidden.
        self.peripheral_cache = None;
        self.device_cache = Some((Instant::now(), devices.clone()));
        devices
    }

    /// Worker only, after connected_devices(). Cache empty scans as well.
    pub fn connected_peripherals(&mut self) -> Vec<ConnectedPeripheral> {
        if let Some((at, peripherals)) = &self.peripheral_cache {
            if at.elapsed() < DEVICE_CACHE_TTL {
                return peripherals.clone();
            }
        }
        let exclude = self
            .device_cache
            .as_ref()
            .map_or(&[][..], |(_, devices)| devices.as_slice());
        let peripherals = query_connected_peripherals(exclude);
        self.peripheral_cache = Some((Instant::now(), peripherals.clone()));
        peripherals
    }
}

const BT_NAME_SUFFIXES: &[&str] = &[
    " Hands-Free AG Audio",
    " Hands-Free AG",
    " Hands-Free",
    " Avrcp Transport",
    " Stereo",
];

fn classify_battery_device_kind(raw_name: &str) -> BatteryDeviceKind {
    let lower = raw_name.to_lowercase();
    let contains = |terms: &[&str]| terms.iter().any(|term| lower.contains(term));
    if contains(&[
        "hands-free",
        "headset",
        "avrcp",
        "hfp",
        "stereo",
        "headphone",
        "earbud",
        "airpod",
        "buds",
        "wh-",
        "wf-",
        "audio",
        "speaker",
    ]) {
        BatteryDeviceKind::Headphones
    } else if contains(&["mouse", "trackpad", "mx master", "mx anywhere", "logi lift"]) {
        BatteryDeviceKind::Mouse
    } else if contains(&["keyboard", "keychron", "k380", "mx keys", "hhkb"]) {
        BatteryDeviceKind::Keyboard
    } else if contains(&[
        "controller",
        "xbox",
        "dualsense",
        "dualshock",
        "gamepad",
        "joy-con",
    ]) {
        BatteryDeviceKind::Gamepad
    } else {
        BatteryDeviceKind::Other
    }
}

fn clean_bluetooth_device_name(raw: &str) -> &str {
    let mut name = raw.trim();
    loop {
        let mut stripped = false;
        for suffix in BT_NAME_SUFFIXES {
            let end = name.len().saturating_sub(suffix.len());
            if name
                .get(end..)
                .is_some_and(|s| s.eq_ignore_ascii_case(suffix))
            {
                name = name[..end].trim_end();
                stripped = true;
            }
        }
        if !stripped {
            break;
        }
    }
    name
}

fn device_list(readings: impl IntoIterator<Item = (String, u8)>) -> Vec<ConnectedBatteryDevice> {
    let mut unique = BTreeMap::new();
    for (raw_name, percent) in readings {
        // Classify the raw PnP name before stripping profile suffixes like "Hands-Free AG".
        let kind = classify_battery_device_kind(raw_name.trim());
        let name = clean_bluetooth_device_name(&raw_name);
        if !name.is_empty() && percent <= 100 {
            unique
                .entry(name.to_lowercase())
                .or_insert_with(|| ConnectedBatteryDevice {
                    kind,
                    name: name.to_owned(),
                    percent,
                });
        }
    }
    unique.into_values().take(4).collect()
}

const fn guid_to_bytes(guid: GUID) -> [u8; 16] {
    let d1 = guid.data1.to_le_bytes();
    let d2 = guid.data2.to_le_bytes();
    let d3 = guid.data3.to_le_bytes();
    [
        d1[0],
        d1[1],
        d1[2],
        d1[3],
        d2[0],
        d2[1],
        d3[0],
        d3[1],
        guid.data4[0],
        guid.data4[1],
        guid.data4[2],
        guid.data4[3],
        guid.data4[4],
        guid.data4[5],
        guid.data4[6],
        guid.data4[7],
    ]
}

const ZERO_GUID: [u8; 16] = [0u8; 16];
// GUID_DEVCLASS_BLUETOOTH: {E0CBF06C-CD8B-4647-BB8A-263B43F0F974}
const GUID_DEVCLASS_BLUETOOTH: [u8; 16] =
    guid_to_bytes(GUID::from_u128(0xe0cbf06c_cd8b_4647_bb8a_263b43f0f974));

const BLUETOOTH_BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
    pid: 2,
};
const BLUETOOTH_CONNECTED: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29),
    pid: 15,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct PnpBatteryNode {
    started: bool,
    enumerator: Option<String>,
    class_guid: Option<[u8; 16]>,
    container_id: Option<[u8; 16]>,
    explicitly_connected: bool,
    battery_percent: Option<u8>,
    name: Option<String>,
}

fn is_bluetooth_pnp_node(enumerator: Option<&str>, class_guid: Option<[u8; 16]>) -> bool {
    if enumerator.is_some_and(|e| {
        let e = e.trim();
        e.eq_ignore_ascii_case("BTHENUM")
            || e.eq_ignore_ascii_case("BTH")
            || e.eq_ignore_ascii_case("BTHLE")
            || e.eq_ignore_ascii_case("BTHLEDevice")
    }) {
        return true;
    }
    class_guid == Some(GUID_DEVCLASS_BLUETOOTH)
}

fn resolve_connected_batteries(nodes: &[PnpBatteryNode]) -> Vec<ConnectedBatteryDevice> {
    // Pass 1: Collect non-zero ContainerIds from started Bluetooth PnP nodes that
    // report an active connection (e.g. classic BTHENUM\DEV_* sibling of Hands-Free AG).
    let mut connected_containers: HashSet<[u8; 16]> = HashSet::new();
    for node in nodes {
        if node.started
            && node.explicitly_connected
            && is_bluetooth_pnp_node(node.enumerator.as_deref(), node.class_guid)
        {
            if let Some(cid) = node.container_id.filter(|id| *id != ZERO_GUID) {
                connected_containers.insert(cid);
            }
        }
    }

    // Pass 2: Admit started nodes with BLUETOOTH_BATTERY if connected directly
    // (single-node BLE, strictly Bluetooth + non-zero ContainerId when present)
    // or sharing a connected Bluetooth ContainerId (multi-node HFP).
    let readings = nodes.iter().filter_map(|node| {
        if !node.started {
            return None;
        }
        let percent = node.battery_percent.filter(|&p| p <= 100)?;
        let connected_directly = node.explicitly_connected
            && is_bluetooth_pnp_node(node.enumerator.as_deref(), node.class_guid)
            && node.container_id != Some(ZERO_GUID);
        let connected_via_container = node
            .container_id
            .filter(|id| *id != ZERO_GUID)
            .is_some_and(|cid| connected_containers.contains(&cid));
        if !connected_directly && !connected_via_container {
            return None;
        }
        let name = node.name.clone()?;
        Some((name, percent))
    });
    device_list(readings)
}

fn device_property<'a>(
    set: setup::HDEVINFO,
    node: &setup::SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
    buf: &'a mut [u8],
) -> Option<(DEVPROPTYPE, &'a [u8])> {
    let mut ty = DEVPROPTYPE::default();
    let mut len = 0;
    unsafe {
        setup::SetupDiGetDevicePropertyW(set, node, key, &mut ty, Some(buf), Some(&mut len), 0)
    }
    .ok()?;
    Some((ty, buf.get(..len as usize)?))
}

fn device_string_property(
    set: setup::HDEVINFO,
    node: &setup::SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<String> {
    let mut buf = [0u8; 1024];
    let (DEVPROP_TYPE_STRING, bytes) = device_property(set, node, key, &mut buf)? else {
        return None;
    };
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let words: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    battery_string(&words)
}

fn device_guid_property(
    set: setup::HDEVINFO,
    node: &setup::SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<[u8; 16]> {
    let mut buf = [0u8; 16];
    let (DEVPROP_TYPE_GUID, bytes) = device_property(set, node, key, &mut buf)? else {
        return None;
    };
    bytes.try_into().ok()
}

// Present, started devnodes can outlive their Bluetooth connection. Require
// at least one positive Boolean and reject conflicting or malformed evidence.
fn explicitly_connected(
    bluetooth: Option<(DEVPROPTYPE, &[u8])>,
    container: Option<(DEVPROPTYPE, &[u8])>,
) -> bool {
    let mut confirmed = false;
    for property in [bluetooth, container].into_iter().flatten() {
        match property {
            (DEVPROP_TYPE_BOOLEAN, [value]) if *value != 0 => confirmed = true,
            _ => return false,
        }
    }
    confirmed
}

fn device_started(set: setup::HDEVINFO, node: &setup::SP_DEVINFO_DATA) -> bool {
    let mut buf = [0u8; 4];
    let Some((DEVPROP_TYPE_UINT32, [_, _, _, _])) =
        device_property(set, node, &DEVPKEY_Device_DevNodeStatus, &mut buf)
    else {
        return false;
    };
    u32::from_le_bytes(buf) & (setup::DN_STARTED.0 | setup::DN_HAS_PROBLEM.0) == setup::DN_STARTED.0
}

fn inspect_pnp_battery_node(
    set: setup::HDEVINFO,
    node: &setup::SP_DEVINFO_DATA,
) -> Option<PnpBatteryNode> {
    let started = device_started(set, node);
    if !started {
        return None;
    }

    let mut buf = [0u8; 4];
    let battery_percent = match device_property(set, node, &BLUETOOTH_BATTERY, &mut buf) {
        Some((DEVPROP_TYPE_BYTE, &[percent @ 0..=100])) => Some(percent),
        _ => None,
    };

    let mut bt_buf = [0u8; 4];
    let mut container_buf = [0u8; 4];
    let is_connected = explicitly_connected(
        device_property(set, node, &BLUETOOTH_CONNECTED, &mut bt_buf),
        device_property(
            set,
            node,
            &DEVPKEY_DeviceContainer_IsConnected,
            &mut container_buf,
        ),
    );

    if battery_percent.is_none() && !is_connected {
        return None;
    }

    let container_id = device_guid_property(set, node, &DEVPKEY_Device_ContainerId);
    let (enumerator, class_guid) = if is_connected {
        (
            device_string_property(set, node, &DEVPKEY_Device_EnumeratorName),
            device_guid_property(set, node, &DEVPKEY_Device_ClassGuid),
        )
    } else {
        (None, None)
    };
    let name = if battery_percent.is_some() {
        [&DEVPKEY_Device_FriendlyName, &DEVPKEY_Device_DeviceDesc]
            .into_iter()
            .find_map(|key| device_string_property(set, node, key))
    } else {
        None
    };

    Some(PnpBatteryNode {
        started,
        enumerator,
        class_guid,
        container_id,
        explicitly_connected: is_connected,
        battery_percent,
        name,
    })
}

fn present_device_set() -> Option<Owned<setup::HDEVINFO>> {
    let flags = setup::DIGCF_PRESENT | setup::DIGCF_ALLCLASSES;
    let set = unsafe { setup::SetupDiGetClassDevsW(None, None, None, flags) }.ok()?;
    // Owned<HDEVINFO> destroys the list on every return path.
    Some(unsafe { Owned::new(set) })
}

fn device_nodes(set: &Owned<setup::HDEVINFO>) -> impl Iterator<Item = setup::SP_DEVINFO_DATA> + '_ {
    (0..).map_while(|index| {
        let mut node = setup::SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<setup::SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        unsafe { setup::SetupDiEnumDeviceInfo(**set, index, &mut node) }.ok()?;
        Some(node)
    })
}

fn query_connected_batteries() -> Vec<ConnectedBatteryDevice> {
    let Some(set) = present_device_set() else {
        return Vec::new();
    };
    let nodes: Vec<PnpBatteryNode> = device_nodes(&set)
        .filter_map(|node| inspect_pnp_battery_node(*set, &node))
        .collect();
    resolve_connected_batteries(&nodes)
}

#[derive(Clone, Copy, Default)]
struct InputClassFlags {
    has_mouse: bool,
    has_keyboard: bool,
    has_gamepad: bool,
}

// Built-in devices (including some USB inputs) can share the PC's container.
const SYSTEM_CONTAINER_ID: [u8; 16] =
    guid_to_bytes(GUID::from_u128(0x00000000_0000_0000_ffff_ffffffffffff));

fn is_gamepad_hardware_id(id: &str) -> bool {
    // Generic Desktop usage page, joystick (4) or game pad (5).
    id.eq_ignore_ascii_case("HID_DEVICE_SYSTEM_GAME")
        || id.eq_ignore_ascii_case("HID_DEVICE_UP:0001_U:0004")
        || id.eq_ignore_ascii_case("HID_DEVICE_UP:0001_U:0005")
}

fn hid_gamepad(set: setup::HDEVINFO, node: &setup::SP_DEVINFO_DATA) -> bool {
    let mut buf = [0u8; 2048];
    let Some((DEVPROP_TYPE_STRING_LIST, bytes)) =
        device_property(set, node, &DEVPKEY_Device_HardwareIds, &mut buf)
    else {
        return false;
    };
    let (pairs, remainder) = bytes.as_chunks::<2>();
    let words: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    remainder.is_empty()
        && String::from_utf16(&words).is_ok_and(|ids| ids.split('\0').any(is_gamepad_hardware_id))
}

fn record_input_class(
    containers: &mut HashMap<[u8; 16], InputClassFlags>,
    id: [u8; 16],
    class: GUID,
    instance: &str,
    parent: &str,
    gamepad: bool,
) {
    // The HID prefix excludes e.g. SYNA ClickPads. Check the transport too,
    // since virtual HID drivers can also advertise a vendor ID.
    if matches!(id, ZERO_GUID | SYSTEM_CONTAINER_ID)
        || !instance
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case(r"HID\VID_"))
        || !parent
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case(r"USB\VID_"))
    {
        return;
    }
    match class {
        setup::GUID_DEVCLASS_MOUSE => containers.entry(id).or_default().has_mouse = true,
        setup::GUID_DEVCLASS_KEYBOARD => containers.entry(id).or_default().has_keyboard = true,
        setup::GUID_DEVCLASS_HIDCLASS if gamepad => {
            containers.entry(id).or_default().has_gamepad = true;
        }
        _ => {}
    }
}

fn peripheral_kind(lower: &str, flags: InputClassFlags) -> BatteryDeviceKind {
    let contains = |terms: &[&str]| terms.iter().any(|term| lower.contains(term));
    if contains(&[
        "mouse",
        "trackpad",
        "x11",
        "viper",
        "deathadder",
        "g pro",
        "superlight",
        "basilisk",
        "logi lift",
        "mx master",
    ]) {
        BatteryDeviceKind::Mouse
    } else if contains(&[
        "keyboard", "keychron", "tk68", "rk61", "wooting", "k380", "mx keys", "hhkb",
    ]) {
        BatteryDeviceKind::Keyboard
    } else if contains(&["controller", "xbox", "dualsense", "gamepad"]) {
        BatteryDeviceKind::Gamepad
    } else if flags.has_mouse && !flags.has_keyboard {
        BatteryDeviceKind::Mouse
    } else if flags.has_keyboard && !flags.has_mouse {
        BatteryDeviceKind::Keyboard
    } else if flags.has_gamepad {
        BatteryDeviceKind::Gamepad
    } else {
        BatteryDeviceKind::Other
    }
}

fn peripheral_transport(lower: &str) -> PeripheralTransport {
    if [
        "2.4g",
        "wireless",
        "receiver",
        "dongle",
        "lightspeed",
        "bolt",
        "unifying",
    ]
    .iter()
    .any(|term| lower.contains(term))
    {
        PeripheralTransport::Wireless
    } else {
        PeripheralTransport::Usb
    }
}

const GENERIC_INPUT_NAMES: &[&str] = &[
    "USB Composite Device",
    "USB Input Device",
    "HID-compliant mouse",
    "HID Keyboard Device",
    "HID-compliant device",
    "HID-compliant consumer control device",
    "HID-compliant system controller",
    "HID-compliant vendor-defined device",
    "HID-compliant game controller",
];

fn resolve_connected_peripherals(
    input_containers: &HashMap<[u8; 16], InputClassFlags>,
    names: impl IntoIterator<Item = ([u8; 16], [Option<String>; 3])>,
    exclude_names: &[ConnectedBatteryDevice],
) -> Vec<ConnectedPeripheral> {
    // Rank bus, friendly and device names across the whole container. A USB
    // parent's bus name must win even if a HID sibling was enumerated first.
    let mut best = BTreeMap::new();
    for (id, names) in names {
        for (rank, name) in names.into_iter().enumerate() {
            let Some(name) = name else { continue };
            let name = name.trim();
            if name.is_empty()
                || GENERIC_INPUT_NAMES
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(name))
            {
                continue;
            }
            let candidate = (rank, name.to_owned());
            if best.get(&id).is_none_or(|prev| &candidate < prev) {
                best.insert(id, candidate);
            }
            break;
        }
    }
    let excluded: HashSet<_> = exclude_names
        .iter()
        .map(|d| d.name.trim().to_lowercase())
        .collect();
    let mut unique = BTreeMap::new();
    for (id, (_, name)) in best {
        let Some(&flags) = input_containers.get(&id) else {
            continue;
        };
        let lower = name.to_lowercase();
        if !excluded.contains(&lower) {
            unique
                .entry(lower)
                .or_insert_with_key(|key| ConnectedPeripheral {
                    name,
                    kind: peripheral_kind(key, flags),
                    transport: peripheral_transport(key),
                });
        }
    }
    unique.into_values().take(6).collect()
}

fn query_connected_peripherals(
    exclude_names: &[ConnectedBatteryDevice],
) -> Vec<ConnectedPeripheral> {
    let Some(set) = present_device_set() else {
        return Vec::new();
    };
    // Keep the started siblings for pass two, including non-input USB parents.
    let mut input_containers = HashMap::new();
    let mut nodes = Vec::new();
    for node in device_nodes(&set) {
        if !device_started(*set, &node) {
            continue;
        }
        let Some(id) = device_guid_property(*set, &node, &DEVPKEY_Device_ContainerId) else {
            continue;
        };
        nodes.push((id, node));
        let class = node.ClassGuid;
        if !matches!(
            class,
            setup::GUID_DEVCLASS_KEYBOARD
                | setup::GUID_DEVCLASS_MOUSE
                | setup::GUID_DEVCLASS_HIDCLASS
        ) {
            continue;
        }
        let mut buf = [0u16; setup::MAX_DEVICE_ID_LEN as usize];
        if unsafe { setup::SetupDiGetDeviceInstanceIdW(*set, &node, Some(&mut buf), None) }.is_err()
        {
            continue;
        }
        let Some(instance) = battery_string(&buf) else {
            continue;
        };
        let Some(parent) = device_string_property(*set, &node, &DEVPKEY_Device_Parent) else {
            continue;
        };
        record_input_class(
            &mut input_containers,
            id,
            class,
            &instance,
            &parent,
            class == setup::GUID_DEVCLASS_HIDCLASS && hid_gamepad(*set, &node),
        );
    }

    let names = nodes
        .iter()
        .filter(|(id, _)| input_containers.contains_key(id))
        .map(|(id, node)| {
            let names = [
                &DEVPKEY_Device_BusReportedDeviceDesc,
                &DEVPKEY_Device_FriendlyName,
                &DEVPKEY_Device_DeviceDesc,
            ]
            .map(|key| device_string_property(*set, node, key));
            (*id, names)
        });
    resolve_connected_peripherals(&input_containers, names, exclude_names)
}

fn apply_live_status(
    health: &mut BatteryHealth,
    readings: impl Iterator<Item = (bool, Option<BATTERY_STATUS>)>,
) {
    let mut rate = Some(0i32);
    let mut capacity = (!health.capacity_is_relative).then_some(0u32);
    for (relative, status) in readings {
        if let Some(st) = status {
            if !matches!(st.Voltage, 0 | BATTERY_UNKNOWN_VOLTAGE) {
                health.voltage_mv.get_or_insert(st.Voltage);
            }
        }
        // A missing or relative pack invalidates both totals. Keep reading
        // other packs so voltage remains available independently.
        let Some(absolute) = status.filter(|_| !relative) else {
            rate = None;
            capacity = None;
            continue;
        };
        rate = rate.and_then(|sum| sum.checked_add(signed_rate(absolute.Rate)?));
        capacity = capacity
            .filter(|_| absolute.Capacity != BATTERY_UNKNOWN_CAPACITY)
            .and_then(|sum| sum.checked_add(absolute.Capacity));
    }
    health.rate_mw = rate;
    health.current_capacity_mwh = capacity;
}

pub fn compute_health_pct(full_mwh: u32, design_mwh: u32) -> Option<u8> {
    if design_mwh == 0 || full_mwh == 0 {
        return None;
    }
    Some(
        ((full_mwh as f64 / design_mwh as f64) * 100.0)
            .round()
            .clamp(1.0, 100.0) as u8,
    )
}

fn read_power_status() -> Option<(BatteryStatus, Option<u32>)> {
    unsafe {
        let mut st = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut st).is_err() {
            return None;
        }
        // BatteryFlag == 128 means no system battery; 255 means unknown
        let has_battery =
            st.BatteryFlag != 128 && st.BatteryFlag != 255 && st.BatteryLifePercent <= 100;
        let ac_online = st.ACLineStatus == 1;
        let charging = (st.BatteryFlag & 8) != 0;
        let life_secs = if has_battery && st.BatteryLifeTime != u32::MAX {
            Some(st.BatteryLifeTime)
        } else {
            None
        };
        Some((
            BatteryStatus {
                has_battery,
                percent: st.BatteryLifePercent.min(100),
                ac_online,
                charging,
            },
            life_secs,
        ))
    }
}

const DIGCF_PRESENT: u32 = 0x0000_0002;
const DIGCF_DEVICEINTERFACE: u32 = 0x0000_0010;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const OPEN_EXISTING: u32 = 3;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;
const IOCTL_BATTERY_QUERY_TAG: u32 = 0x0029_4040;
const IOCTL_BATTERY_QUERY_INFORMATION: u32 = 0x0029_4044;
const BATTERY_INFORMATION_LEVEL: u32 = 0;
const BATTERY_SYSTEM_BATTERY: u32 = 0x8000_0000;
const BATTERY_CAPACITY_RELATIVE: u32 = 0x4000_0000;
const BATTERY_IS_SHORT_TERM: u32 = 0x2000_0000;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

// GUID_DEVCLASS_BATTERY: {72631e54-78a4-11d0-bcf7-00aa00b7b32a}
const GUID_DEVCLASS_BATTERY: Guid = Guid {
    data1: 0x7263_1e54,
    data2: 0x78a4,
    data3: 0x11d0,
    data4: [0xbc, 0xf7, 0x00, 0xaa, 0x00, 0xb7, 0xb3, 0x2a],
};

#[repr(C)]
struct SpDeviceInterfaceData {
    cb_size: u32,
    interface_class_guid: Guid,
    flags: u32,
    reserved: usize,
}

#[repr(C)]
struct BatteryQueryInformation {
    battery_tag: u32,
    information_level: u32,
    at_rate: i32,
}

#[repr(C)]
#[derive(Default)]
struct BatteryInformation {
    capabilities: u32,
    technology: u8,
    reserved: [u8; 3],
    chemistry: [u8; 4],
    designed_capacity: u32,
    full_charged_capacity: u32,
    default_alert1: u32,
    default_alert2: u32,
    critical_bias: u32,
    cycle_count: u32,
}

#[link(name = "setupapi")]
extern "system" {
    fn SetupDiGetClassDevsW(
        class_guid: *const Guid,
        enumerator: *const u16,
        hwnd_parent: *mut c_void,
        flags: u32,
    ) -> *mut c_void;

    fn SetupDiEnumDeviceInterfaces(
        device_info_set: *mut c_void,
        device_info_data: *mut c_void,
        interface_class_guid: *const Guid,
        member_index: u32,
        device_interface_data: *mut SpDeviceInterfaceData,
    ) -> i32;

    fn SetupDiGetDeviceInterfaceDetailW(
        device_info_set: *mut c_void,
        device_interface_data: *const SpDeviceInterfaceData,
        device_interface_detail_data: *mut c_void,
        device_interface_detail_data_size: u32,
        required_size: *mut u32,
        device_info_data: *mut c_void,
    ) -> i32;

    fn SetupDiDestroyDeviceInfoList(device_info_set: *mut c_void) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateFileW(
        file_name: *const u16,
        desired_access: u32,
        share_mode: u32,
        security_attributes: *mut c_void,
        creation_disposition: u32,
        flags_and_attributes: u32,
        template_file: *mut c_void,
    ) -> *mut c_void;

    fn DeviceIoControl(
        device: *mut c_void,
        io_control_code: u32,
        in_buffer: *const c_void,
        in_buffer_size: u32,
        out_buffer: *mut c_void,
        out_buffer_size: u32,
        bytes_returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;

    fn CloseHandle(object: *mut c_void) -> i32;
}

struct DevInfoGuard(*mut c_void);
impl Drop for DevInfoGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != (-1isize as *mut c_void) {
            unsafe {
                SetupDiDestroyDeviceInfoList(self.0);
            }
        }
    }
}

struct HandleGuard(*mut c_void);
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != (-1isize as *mut c_void) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn parse_battery_information(info: &BatteryInformation) -> Option<BatteryIoctlInfo> {
    if (info.capabilities & BATTERY_SYSTEM_BATTERY) == 0 {
        return None;
    }
    if (info.capabilities & BATTERY_IS_SHORT_TERM) != 0 {
        return None;
    }
    if info.designed_capacity == BATTERY_UNKNOWN_CAPACITY
        || info.full_charged_capacity == BATTERY_UNKNOWN_CAPACITY
    {
        return None;
    }
    if info.designed_capacity == 0 && info.full_charged_capacity == 0 {
        return None;
    }
    Some(BatteryIoctlInfo {
        design_capacity_mwh: info.designed_capacity,
        full_charge_mwh: info.full_charged_capacity,
        capacity_is_relative: (info.capabilities & BATTERY_CAPACITY_RELATIVE) != 0,
        packs_partial: false,
        cycle_count: (info.cycle_count > 0).then_some(info.cycle_count),
    })
}

fn aggregate_battery_packs(packs: &[BatteryIoctlInfo]) -> Option<BatteryIoctlInfo> {
    let mut design_sum: u32 = 0;
    let mut full_sum: u32 = 0;
    let mut max_cycles: Option<u32> = None;
    let mut valid_abs_count = 0usize;
    let mut valid_rel_packs: Vec<BatteryIoctlInfo> = Vec::new();

    for pack in packs {
        // Require a complete capacity pair so an incomplete pack never skews another valid pack
        if pack.design_capacity_mwh == 0 || pack.full_charge_mwh == 0 {
            continue;
        }
        if pack.capacity_is_relative {
            valid_rel_packs.push(*pack);
        } else {
            design_sum = design_sum.saturating_add(pack.design_capacity_mwh);
            full_sum = full_sum.saturating_add(pack.full_charge_mwh);
            if let Some(c) = pack.cycle_count {
                max_cycles = Some(max_cycles.map_or(c, |prev| prev.max(c)));
            }
            valid_abs_count += 1;
        }
    }

    if valid_abs_count > 0 {
        return Some(BatteryIoctlInfo {
            design_capacity_mwh: design_sum,
            full_charge_mwh: full_sum,
            capacity_is_relative: false,
            packs_partial: !valid_rel_packs.is_empty(),
            cycle_count: max_cycles,
        });
    }

    valid_rel_packs.first().copied().map(|mut first| {
        first.packs_partial = valid_rel_packs.len() > 1;
        first
    })
}

fn chemistry_label(raw: [u8; 4]) -> Option<String> {
    let code = std::str::from_utf8(&raw).ok()?.trim_matches([' ', '\0']);
    if code.is_empty() || !code.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return None;
    }
    let label = match code.to_ascii_uppercase().as_str() {
        "LION" | "LI-I" => "Li-ion",
        "LIPO" | "LIP" => "Li-Poly",
        "NIMH" => "NiMH",
        "NICD" => "NiCd",
        "PBAC" => "Lead-acid",
        _ => code,
    };
    Some(label.to_owned())
}

fn battery_string(buf: &[u16]) -> Option<String> {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let value = String::from_utf16(&buf[..end]).ok()?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn query_battery_string(
    handle: &HandleGuard,
    tag: u32,
    level: BATTERY_QUERY_INFORMATION_LEVEL,
) -> Option<String> {
    // Only the two friendly display strings may be requested.
    if level != BatteryDeviceName && level != BatteryManufactureName {
        return None;
    }
    let query = BatteryQueryInformation {
        battery_tag: tag,
        information_level: level.0 as u32,
        at_rate: 0,
    };
    let mut buf = [0u16; 512];
    let mut returned = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_BATTERY_QUERY_INFORMATION,
            std::ptr::from_ref(&query).cast(),
            std::mem::size_of_val(&query) as u32,
            buf.as_mut_ptr().cast(),
            std::mem::size_of_val(&buf) as u32,
            &mut returned,
            null_mut(),
        )
    };
    if ok == 0 || !returned.is_multiple_of(2) {
        return None;
    }
    battery_string(buf.get(..returned as usize / 2)?)
}

// Reuse the path, tag and chemistry from the capacity query for 60 seconds.
struct RateSource {
    path: Vec<u16>,
    tag: u32,
    relative: bool,
    chemistry: [u8; 4],
}

impl RateSource {
    fn read_status(&self, details: &mut Option<BatteryDetails>) -> Option<BATTERY_STATUS> {
        let handle = unsafe {
            CreateFileW(
                self.path.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null_mut(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if handle.is_null() || handle == -1isize as *mut c_void {
            return None;
        }
        let guard = HandleGuard(handle);
        // Keep all three display fields from the same pack. Fill lazily so
        // basic polls never issue the two extra information queries.
        details.get_or_insert_with(|| BatteryDetails {
            device_name: query_battery_string(&guard, self.tag, BatteryDeviceName),
            manufacturer: query_battery_string(&guard, self.tag, BatteryManufactureName),
            chemistry: chemistry_label(self.chemistry),
        });
        let wait = BATTERY_WAIT_STATUS {
            BatteryTag: self.tag,
            ..Default::default()
        };
        let mut status = BATTERY_STATUS::default();
        let mut returned = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_BATTERY_QUERY_STATUS,
                std::ptr::from_ref(&wait).cast(),
                std::mem::size_of_val(&wait) as u32,
                std::ptr::from_mut(&mut status).cast(),
                std::mem::size_of_val(&status) as u32,
                &mut returned,
                null_mut(),
            )
        };
        if ok == 0 || (returned as usize) < std::mem::size_of_val(&status) {
            return None;
        }
        Some(status)
    }
}

fn signed_rate(rate: i32) -> Option<i32> {
    (rate != BATTERY_UNKNOWN_RATE as i32).then_some(rate)
}

fn query_battery_ioctl(rate_sources: &mut Vec<RateSource>) -> Option<BatteryIoctlInfo> {
    let invalid = -1isize as *mut c_void;
    let dev_info = unsafe {
        SetupDiGetClassDevsW(
            &GUID_DEVCLASS_BATTERY,
            null(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    };
    if dev_info.is_null() || dev_info == invalid {
        return None;
    }
    let _dev_guard = DevInfoGuard(dev_info);

    let mut packs = Vec::new();
    for index in 0..8u32 {
        let mut if_data = SpDeviceInterfaceData {
            cb_size: std::mem::size_of::<SpDeviceInterfaceData>() as u32,
            interface_class_guid: Guid {
                data1: 0,
                data2: 0,
                data3: 0,
                data4: [0; 8],
            },
            flags: 0,
            reserved: 0,
        };

        let ok = unsafe {
            SetupDiEnumDeviceInterfaces(
                dev_info,
                null_mut(),
                &GUID_DEVCLASS_BATTERY,
                index,
                &mut if_data,
            )
        };
        if ok == 0 {
            break;
        }

        let mut required_size: u32 = 0;
        unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &if_data,
                null_mut(),
                0,
                &mut required_size,
                null_mut(),
            );
        }
        // SP_DEVICE_INTERFACE_DETAIL_DATA_W has a 4-byte cbSize + UTF-16 DevicePath.
        if !(8..=65536).contains(&required_size) {
            continue;
        }

        let word_count = (required_size as usize).div_ceil(4);
        let mut detail_buf = vec![0u32; word_count];
        detail_buf[0] = if cfg!(target_pointer_width = "64") {
            8
        } else {
            6
        };

        let ok_detail = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &if_data,
                detail_buf.as_mut_ptr() as *mut c_void,
                required_size,
                &mut required_size,
                null_mut(),
            )
        };
        if ok_detail == 0 {
            continue;
        }

        // DevicePath begins at byte offset 4 and is null-terminated UTF-16.
        let path_ptr = unsafe { (detail_buf.as_ptr() as *const u8).add(4) as *const u16 };
        let handle = unsafe {
            CreateFileW(
                path_ptr,
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null_mut(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if handle.is_null() || handle == invalid {
            continue;
        }
        let _handle_guard = HandleGuard(handle);

        let wait: u32 = 0;
        let mut tag: u32 = 0;
        let mut bytes_returned: u32 = 0;
        let ok_tag = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_BATTERY_QUERY_TAG,
                &wait as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
                &mut tag as *mut u32 as *mut c_void,
                std::mem::size_of::<u32>() as u32,
                &mut bytes_returned,
                null_mut(),
            )
        };
        if ok_tag == 0 || (bytes_returned as usize) < std::mem::size_of::<u32>() || tag == 0 {
            continue;
        }

        let query = BatteryQueryInformation {
            battery_tag: tag,
            information_level: BATTERY_INFORMATION_LEVEL,
            at_rate: 0,
        };
        let mut info = BatteryInformation::default();
        bytes_returned = 0;
        let ok_info = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_BATTERY_QUERY_INFORMATION,
                &query as *const BatteryQueryInformation as *const c_void,
                std::mem::size_of::<BatteryQueryInformation>() as u32,
                &mut info as *mut BatteryInformation as *mut c_void,
                std::mem::size_of::<BatteryInformation>() as u32,
                &mut bytes_returned,
                null_mut(),
            )
        };
        if ok_info != 0 && (bytes_returned as usize) >= std::mem::size_of::<BatteryInformation>() {
            if info.capabilities & (BATTERY_SYSTEM_BATTERY | BATTERY_IS_SHORT_TERM)
                == BATTERY_SYSTEM_BATTERY
            {
                let len = (detail_buf.len() * 4 - 4) / 2;
                let path = unsafe { std::slice::from_raw_parts(path_ptr, len) };
                if let Some(end) = path.iter().position(|&c| c == 0) {
                    rate_sources.push(RateSource {
                        path: path[..=end].to_vec(),
                        tag,
                        relative: info.capabilities & BATTERY_CAPACITY_RELATIVE != 0,
                        chemistry: info.chemistry,
                    });
                }
            }
            if let Some(pack) = parse_battery_information(&info) {
                packs.push(pack);
            }
        }
    }

    aggregate_battery_packs(&packs)
}

const DAY_SECS: i64 = 86_400;
const WEEK_SECS: i64 = 7 * DAY_SECS;
// calendar::day counts days from 1601-01-01, Unix from 1970-01-01.
const UNIX_EPOCH_DAY: i64 = 134_774;
const HISTORY_LIMIT: usize = 2_500;
const MAX_HISTORY_FILE_BYTES: u64 = 512 * 1024;
const MAX_HISTORY_LOAD_SAMPLES: usize = 10_000;
const HISTORY_FLUSH_INTERVAL: Duration = Duration::from_secs(300);
const MAX_REPORT_BYTES: u64 = 1024 * 1024;
const REPORT_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatteryHistoryPoint {
    pub unix_ts: i64,
    pub x_norm: f32,
    pub percent: u8,
    pub charging: bool,
    #[serde(default)]
    pub ac_online: bool,
    pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BatteryHistory7d {
    pub day_labels: [String; 7],
    pub points: Vec<BatteryHistoryPoint>,
    pub sample_count: usize,
}

// Persist only the measurements. Labels and graph positions depend on the
// current local date and UTC offset and are rebuilt for each detailed poll.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PersistedSample {
    unix_ts: i64,
    percent: u8,
    charging: bool,
    #[serde(default)]
    pub ac_online: bool,
}

fn report_timestamp(value: &str) -> Option<i64> {
    let utc = value
        .strip_suffix('Z')
        .or_else(|| value.strip_suffix("+00:00"))?;
    let whole = match utc.split_once('.') {
        Some((time, fraction))
            if !fraction.is_empty() && fraction.bytes().all(|b| b.is_ascii_digit()) =>
        {
            time
        }
        Some(_) => return None,
        None => utc,
    };
    if whole.len() != 19
        || !whole.is_ascii()
        || &whole[4..5] != "-"
        || &whole[7..8] != "-"
        || &whole[10..11] != "T"
        || &whole[13..14] != ":"
        || &whole[16..17] != ":"
    {
        return None;
    }
    let number = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse().ok())
            .flatten()
    };
    let time = SYSTEMTIME {
        wYear: number(&whole[..4])?,
        wMonth: number(&whole[5..7])?,
        wDay: number(&whole[8..10])?,
        wHour: number(&whole[11..13])?,
        wMinute: number(&whole[14..16])?,
        wSecond: number(&whole[17..19])?,
        ..Default::default()
    };
    // SystemTimeToFileTime validates the calendar date and time without a local offset.
    let days = i64::from(calendar::day(&time)?) - UNIX_EPOCH_DAY;
    Some(
        days * DAY_SECS
            + i64::from(time.wHour) * 3600
            + i64::from(time.wMinute) * 60
            + i64::from(time.wSecond),
    )
}

// Powercfg emits self-closing UsageEntry elements. Do not deserialize the
// report or retain any text outside the four numeric/time attributes.
fn usage_entry(mut attrs: &str) -> Option<(i64, bool, u32, u32)> {
    let (mut timestamp, mut ac, mut charge, mut full) = (None, None, None, None);
    while !attrs.trim_start().is_empty() {
        let (name, rest) = attrs.split_once('=')?;
        let rest = rest.trim_start().strip_prefix('"')?;
        let (value, rest) = rest.split_once('"')?;
        attrs = rest;
        match name.trim() {
            "Timestamp" => timestamp = report_timestamp(value),
            "Ac" => {
                ac = match value {
                    "1" => Some(true),
                    "0" => Some(false),
                    _ => None,
                }
            }
            "ChargeCapacity" => charge = value.parse().ok(),
            "FullChargeCapacity" => full = value.parse().ok(),
            _ => {}
        }
    }
    Some((timestamp?, ac?, charge?, full.filter(|&n| n > 0)?))
}

fn parse_battery_report_xml(xml: &str, now_unix: i64) -> Vec<PersistedSample> {
    let Some((usage, _)) = xml
        .split_once("<RecentUsage>")
        .and_then(|(_, rest)| rest.split_once("</RecentUsage>"))
    else {
        return Vec::new();
    };
    let window = now_unix.saturating_sub(WEEK_SECS)..=now_unix;
    let mut readings = Vec::new();
    let mut rest = usage.trim_start();
    while let Some(attrs) = rest
        .strip_prefix("<UsageEntry")
        .filter(|s| s.starts_with(char::is_whitespace))
    {
        let Some((attrs, tail)) = attrs.split_once("/>") else {
            break;
        };
        if let Some(entry) = usage_entry(attrs).filter(|r| window.contains(&r.0)) {
            readings.push(entry);
        }
        rest = tail.trim_start();
    }
    readings.sort_by_key(|r| r.0);
    readings.dedup_by_key(|r| r.0);
    let mut previous_ac_charge = None;
    readings
        .into_iter()
        .map(|(unix_ts, ac_online, charge, full)| {
            let charging =
                ac_online && previous_ac_charge.is_some_and(|previous| charge > previous);
            previous_ac_charge = ac_online.then_some(charge);
            let full = u64::from(full);
            let percent = ((u64::from(charge) * 100 + full / 2) / full).min(100) as u8;
            PersistedSample {
                unix_ts,
                percent,
                charging,
                ac_online,
            }
        })
        .collect()
}

struct ReportFile(PathBuf);

impl ReportFile {
    fn create() -> Option<Self> {
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).ok()?;
        let path = std::env::temp_dir().join(format!(
            "chalz-battery-{:032x}.xml",
            u128::from_le_bytes(nonce)
        ));
        File::create_new(&path).ok()?;
        Some(Self(path))
    }

    fn read(&self) -> Option<String> {
        let mut file = File::open(&self.0).ok()?;
        let len = file.metadata().ok()?.len();
        if len > MAX_REPORT_BYTES {
            return None;
        }
        let mut buf = Vec::with_capacity(len as usize);
        (&mut file)
            .take(MAX_REPORT_BYTES)
            .read_to_end(&mut buf)
            .ok()?;
        if file.metadata().ok()?.len() > MAX_REPORT_BYTES {
            return None;
        }
        String::from_utf8(buf).ok()
    }
}

impl Drop for ReportFile {
    fn drop(&mut self) {
        // A scanner may briefly hold the newly written report open.
        for attempt in 0..=3 {
            match std::fs::remove_file(&self.0) {
                Ok(()) => return,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return,
                Err(_) if attempt < 3 => thread::sleep(Duration::from_millis(10)),
                Err(_) => return,
            }
        }
    }
}

struct ReportTask {
    cancel: mpsc::Sender<()>,
    result: mpsc::Receiver<Vec<PersistedSample>>,
}

fn windows_battery_report(cancel: mpsc::Receiver<()>) -> Option<String> {
    let mut directory = [0; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut directory)) } as usize;
    if len == 0 || len >= directory.len() {
        return None;
    }
    let system32_powercfg_path =
        PathBuf::from(OsString::from_wide(&directory[..len])).join("powercfg.exe");
    let report = ReportFile::create()?;
    let deadline = Instant::now() + REPORT_TIMEOUT;
    let mut child = Command::new(system32_powercfg_path)
        .args(["/batteryreport", "/xml", "/duration", "7", "/output"])
        .arg(&report.0)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if !wait_for_report(&mut child, deadline, &cancel) {
        return None;
    }
    report.read()
}

fn wait_for_report(child: &mut Child, deadline: Instant, cancel: &mpsc::Receiver<()>) -> bool {
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Err(_) => break,
            Ok(None) => {}
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !matches!(
            cancel.recv_timeout(remaining.min(Duration::from_millis(25))),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
    // A cancellation, timeout or wait error must not leave powercfg writing the temp file.
    if child.kill().is_ok() {
        let _ = child.wait();
    } else {
        let _ = child.try_wait();
    }
    false
}

pub struct BatteryHistoryStore {
    path: Option<PathBuf>,
    samples: VecDeque<PersistedSample>,
    dirty: bool,
    last_flush_attempt: Option<Instant>,
    report_attempted: bool,
    report: Option<ReportTask>,
}

impl BatteryHistoryStore {
    pub fn load_default() -> Self {
        let path = std::env::var_os("LOCALAPPDATA").map(|root| {
            PathBuf::from(root)
                .join("ChalzDock")
                .join("battery_history.json")
        });
        let now = super::weather::now_unix_secs() as i64;
        let mut store = Self::load(path, now);
        // Only the stats worker's one-time initialization loads the default store.
        store.seed_from_windows_battery_report(now);
        store
    }

    pub fn load(path: Option<PathBuf>, now_unix: i64) -> Self {
        let mut samples = path
            .as_ref()
            .and_then(|p| File::open(p).ok())
            .and_then(|file| {
                // Probe one byte past the limit, even if the file grows during the read.
                let mut data = Vec::new();
                file.take(MAX_HISTORY_FILE_BYTES + 1)
                    .read_to_end(&mut data)
                    .ok()?;
                if data.len() as u64 > MAX_HISTORY_FILE_BYTES {
                    return None;
                }
                serde_json::from_slice::<VecDeque<PersistedSample>>(&data).ok()
            })
            .filter(|samples| samples.len() <= MAX_HISTORY_LOAD_SAMPLES)
            .unwrap_or_default();
        let len = samples.len();
        samples.retain(|s| s.percent <= 100);
        samples.make_contiguous().sort_by_key(|s| s.unix_ts);
        let mut store = Self {
            path,
            dirty: samples.len() != len,
            samples,
            last_flush_attempt: None,
            report_attempted: false,
            report: None,
        };
        store.prune(now_unix);
        store
    }

    fn seed_from_windows_battery_report(&mut self, now_unix: i64) {
        self.start_report(now_unix, windows_battery_report);
    }

    pub(super) fn start_report(
        &mut self,
        now_unix: i64,
        import: impl FnOnce(mpsc::Receiver<()>) -> Option<String> + Send + 'static,
    ) {
        if self.samples.len() >= 2 || self.report_attempted {
            return;
        }
        self.report_attempted = true;
        let (cancel, cancelled) = mpsc::channel();
        let (send, result) = mpsc::channel();
        if thread::Builder::new()
            .name("battery-report".into())
            .spawn(move || {
                let samples = import(cancelled)
                    .map(|xml| parse_battery_report_xml(&xml, now_unix))
                    .unwrap_or_default();
                let _ = send.send(samples);
            })
            .is_ok()
        {
            self.report = Some(ReportTask { cancel, result });
        }
    }

    pub(super) fn report_pending(&self) -> bool {
        self.report.is_some()
    }

    pub(super) fn cancel_report(&self) {
        if let Some(task) = &self.report {
            let _ = task.cancel.send(());
        }
    }

    pub(super) fn finish_report(&mut self, now_unix: i64, shutdown: bool) {
        let Some(task) = &self.report else { return };
        let result = if shutdown {
            // The importer owns the child and temp guard. If cleanup is slow
            // it can finish independently after the worker drops the receiver.
            task.result.recv_timeout(Duration::from_millis(40)).ok()
        } else {
            match task.result.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                result => result.ok(),
            }
        };
        self.report = None;
        if let Some(mut samples) = result {
            // Prefer the live battery flags over estimates for the same second.
            samples.retain(|sample| {
                self.samples
                    .binary_search_by_key(&sample.unix_ts, |s| s.unix_ts)
                    .is_err()
            });
            if !samples.is_empty() {
                self.samples.extend(samples);
                self.samples.make_contiguous().sort_by_key(|s| s.unix_ts);
                self.prune(now_unix);
                self.dirty = true;
                let _ = self.flush();
            }
        }
    }

    pub(super) fn prune(&mut self, now_unix: i64) {
        let cutoff = now_unix.saturating_sub(WEEK_SECS);
        // A clock correction must not suppress new samples behind a future one.
        while self.samples.back().is_some_and(|s| s.unix_ts > now_unix) {
            self.samples.pop_back();
            self.dirty = true;
        }
        while self.samples.len() > HISTORY_LIMIT
            || self.samples.front().is_some_and(|s| s.unix_ts < cutoff)
        {
            self.samples.pop_front();
            self.dirty = true;
        }
    }

    /// The worker calls this only for a present battery with a known level.
    pub fn record(&mut self, unix_ts: i64, percent: u8, charging: bool, ac_online: bool) {
        self.prune(unix_ts);
        let percent = percent.min(100);
        if self.samples.back().is_some_and(|last| {
            unix_ts.saturating_sub(last.unix_ts) < 300
                && percent.abs_diff(last.percent) < 2
                && charging == last.charging
                && ac_online == last.ac_online
        }) {
            return;
        }
        if self.samples.len() == HISTORY_LIMIT {
            self.samples.pop_front();
        }
        self.samples.push_back(PersistedSample {
            unix_ts,
            percent,
            charging,
            ac_online,
        });
        self.dirty = true;
        if self.samples.len() == 1 || self.last_flush_attempt.is_none() {
            let _ = self.flush();
        }
    }

    pub(super) fn flush_if_due(&mut self, now_unix: i64) {
        if self
            .last_flush_attempt
            .is_none_or(|at| at.elapsed() >= HISTORY_FLUSH_INTERVAL)
        {
            self.prune(now_unix);
            // A failed write stays dirty for the next interval or shutdown.
            let _ = self.flush();
        }
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if self.dirty {
            self.last_flush_attempt = Some(Instant::now());
            super::stats::write_json_atomic(self.path.as_deref(), &self.samples)?;
            self.dirty = false;
        }
        Ok(())
    }

    pub fn snapshot_7d(&self, now_unix: i64, utc_offset_secs: i64) -> BatteryHistory7d {
        let first_day = (now_unix + utc_offset_secs).div_euclid(DAY_SECS) - 6;
        let start = first_day * DAY_SECS - utc_offset_secs;
        let day_labels = std::array::from_fn(|index| {
            if index == 6 {
                return "Today".to_owned();
            }
            let date = calendar::date((UNIX_EPOCH_DAY + first_day + index as i64) as i32);
            let month = &calendar::MONTHS[date.wMonth as usize - 1][..3];
            format!("{month} {:02}", date.wDay)
        });
        let mut points = Vec::with_capacity(self.samples.len());
        for sample in &self.samples {
            let elapsed = sample.unix_ts.saturating_sub(start);
            if !(0..WEEK_SECS).contains(&elapsed) {
                continue;
            }
            let day = &day_labels[(elapsed / DAY_SECS) as usize];
            let hour = elapsed % DAY_SECS / 3600;
            let minute = elapsed / 60 % 60;
            let am_pm = if hour < 12 { "AM" } else { "PM" };
            let hour12 = (hour + 11) % 12 + 1;
            points.push(BatteryHistoryPoint {
                unix_ts: sample.unix_ts,
                x_norm: elapsed as f32 / WEEK_SECS as f32,
                percent: sample.percent,
                charging: sample.charging,
                ac_online: sample.ac_online,
                label: format!("{day} {hour12}:{minute:02} {am_pm}"),
            });
        }
        BatteryHistory7d {
            day_labels,
            sample_count: points.len(),
            points,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn peripherals_live_probe() {
        let started = Instant::now();
        let devices = query_connected_peripherals(&[]);
        println!(
            "query_connected_peripherals(&[]) = {devices:?} ({:?})",
            started.elapsed()
        );
    }

    fn input_containers(classes: &[(u8, GUID)]) -> HashMap<[u8; 16], InputClassFlags> {
        let mut inputs = HashMap::new();
        for &(id, class) in classes {
            record_input_class(
                &mut inputs,
                [id; 16],
                class,
                r"HID\VID_1234&PID_5678",
                r"USB\VID_1234&PID_5678",
                class == setup::GUID_DEVCLASS_HIDCLASS,
            );
        }
        inputs
    }

    #[test]
    fn peripherals_prefer_bus_names_across_composite_input_siblings() {
        let inputs = input_containers(&[
            (1, setup::GUID_DEVCLASS_KEYBOARD),
            (1, setup::GUID_DEVCLASS_MOUSE),
            (2, setup::GUID_DEVCLASS_MOUSE),
            (2, setup::GUID_DEVCLASS_KEYBOARD),
            (3, setup::GUID_DEVCLASS_KEYBOARD),
            (3, setup::GUID_DEVCLASS_MOUSE),
        ]);
        let names = [
            ([1; 16], [None, Some("Macro keys".into()), None]),
            ([2; 16], [None, None, Some("HID Keyboard Device".into())]),
            ([3; 16], [Some("2.4G Wireless Device".into()), None, None]),
            (
                [1; 16],
                [Some("TK68".into()), Some("HID input".into()), None],
            ),
            ([2; 16], [Some("X11 Mouse".into()), None, None]),
            ([4; 16], [Some("USB Camera".into()), None, None]),
        ];
        let devices = resolve_connected_peripherals(&inputs, names.clone(), &[]);
        assert_eq!(
            devices,
            [
                ConnectedPeripheral {
                    name: "2.4G Wireless Device".into(),
                    kind: BatteryDeviceKind::Other,
                    transport: PeripheralTransport::Wireless,
                },
                ConnectedPeripheral {
                    name: "TK68".into(),
                    kind: BatteryDeviceKind::Keyboard,
                    transport: PeripheralTransport::Usb,
                },
                ConnectedPeripheral {
                    name: "X11 Mouse".into(),
                    kind: BatteryDeviceKind::Mouse,
                    transport: PeripheralTransport::Usb,
                },
            ]
        );
        assert_eq!(
            resolve_connected_peripherals(&inputs, names.into_iter().rev(), &[]),
            devices
        );
    }

    #[test]
    fn peripherals_reject_internal_virtual_non_input_and_zero_container_nodes() {
        let mut inputs = HashMap::new();
        for instance in [
            r"HID\SYNA3064&COL01",
            r"HID\ELAN0001",
            r"HID\MSFT0001",
            r"ACPI\PNP0303",
            r"PS2\KBD",
            r"I2C\TOUCHPAD",
        ] {
            record_input_class(
                &mut inputs,
                [1; 16],
                setup::GUID_DEVCLASS_MOUSE,
                instance,
                r"USB\VID_1234",
                false,
            );
        }
        record_input_class(
            &mut inputs,
            [2; 16],
            setup::GUID_DEVCLASS_MOUSE,
            r"HID\VID_1234",
            r"ROOT\VIRTUAL",
            false,
        );
        record_input_class(
            &mut inputs,
            [3; 16],
            setup::GUID_DEVCLASS_HIDCLASS,
            r"HID\VID_1234",
            r"USB\VID_1234",
            false,
        );
        record_input_class(
            &mut inputs,
            SYSTEM_CONTAINER_ID,
            setup::GUID_DEVCLASS_KEYBOARD,
            r"HID\VID_1234",
            r"USB\VID_1234",
            false,
        );
        assert!(inputs.is_empty());
        assert!(input_containers(&[(0, setup::GUID_DEVCLASS_KEYBOARD)]).is_empty());
        let names = [([1; 16], [None, Some("Synaptics HID ClickPad".into()), None])];
        assert!(resolve_connected_peripherals(&inputs, names, &[]).is_empty());
    }

    #[test]
    fn peripherals_skip_generic_names_and_fall_back_to_input_classes() {
        let inputs = input_containers(&[
            (1, setup::GUID_DEVCLASS_MOUSE),
            (2, setup::GUID_DEVCLASS_KEYBOARD),
            (3, setup::GUID_DEVCLASS_HIDCLASS),
        ]);
        for name in GENERIC_INPUT_NAMES {
            let names = [([1; 16], [Some(name.to_uppercase()), None, None])];
            assert!(resolve_connected_peripherals(&inputs, names, &[]).is_empty());
        }
        let names = [
            (
                [1; 16],
                [
                    Some("USB Input Device".into()),
                    Some(" A ".into()),
                    Some("Z".into()),
                ],
            ),
            (
                [2; 16],
                [None, Some("HID Keyboard Device".into()), Some("B".into())],
            ),
            ([3; 16], [Some("C".into()), None, None]),
        ];
        let devices = resolve_connected_peripherals(&inputs, names, &[]);
        assert_eq!(
            devices
                .iter()
                .map(|d| (d.name.as_str(), d.kind))
                .collect::<Vec<_>>(),
            [
                ("A", BatteryDeviceKind::Mouse),
                ("B", BatteryDeviceKind::Keyboard),
                ("C", BatteryDeviceKind::Gamepad),
            ]
        );
        assert!(is_gamepad_hardware_id("HID_DEVICE_UP:0001_U:0004"));
        assert!(is_gamepad_hardware_id("hid_device_up:0001_u:0005"));
        assert!(!is_gamepad_hardware_id("HID_DEVICE_UP:000D_U:0005"));
        assert!(!is_gamepad_hardware_id("HID_DEVICE_SYSTEM_CONTROL"));
    }

    #[test]
    fn peripherals_deduplicate_and_exclude_battery_names_before_sorting_and_capping() {
        let names = ["G", "f", "E", "D", "c", "B", "A", "a", " A Battery "];
        let classes: Vec<_> = (1..=9)
            .map(|id| (id, setup::GUID_DEVCLASS_KEYBOARD))
            .collect();
        let inputs = input_containers(&classes);
        let rows = (1..=9)
            .zip(names)
            .map(|(id, name)| ([id; 16], [Some(name.into()), None, None]));
        let excluded = device_list([("a battery".into(), 72)]);
        let devices = resolve_connected_peripherals(&inputs, rows.clone(), &excluded);
        assert_eq!(
            devices.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["A", "B", "c", "D", "E", "f"]
        );
        let remaining = resolve_connected_peripherals(&inputs, rows.skip(6), &excluded);
        assert_eq!(remaining, devices[..1]);
    }

    #[test]
    fn bluetooth_live_probe() {
        let started = Instant::now();
        let devices = query_connected_batteries();
        println!("query_connected_batteries() = {devices:?} ({:?})", started.elapsed());
    }

    #[test]
    fn bluetooth_profiles_classify_before_display_name_cleanup() {
        for suffix in ["Hands-Free AG Audio", "Hands-Free AG", "Hands-Free", "Avrcp Transport", "Stereo"] {
            let devices = device_list([(format!("  Max5c {suffix}  "), 30)]);
            assert_eq!(devices[0].name, "Max5c", "{suffix}");
            assert_eq!(devices[0].kind, BatteryDeviceKind::Headphones, "{suffix}");
        }
    }

    #[test]
    fn container_id_correlation_admits_connected_ugreen_and_rejects_disconnected_erazer_and_spoofs() {
        let ugreen_cid = [0x11u8; 16];
        let erazer_cid = [0x22u8; 16];
        let spoof_cid = [0x33u8; 16];
        let ble_cid = [0x44u8; 16];
        let audio_endpoint_class =
            guid_to_bytes(GUID::from_u128(0xc166523c_fe0c_4a94_a586_f1a80cfbbf3e));

        let nodes = vec![
            // Connected UGREEN BTHENUM\DEV_* sibling (BLUETOOTH_CONNECTED = true)
            PnpBatteryNode {
                started: true,
                enumerator: Some("BTHENUM".into()),
                class_guid: Some(GUID_DEVCLASS_BLUETOOTH),
                container_id: Some(ugreen_cid),
                explicitly_connected: true,
                battery_percent: None,
                name: Some("UGREEN HiTune Max5c".into()),
            },
            // UGREEN Hands-Free AG sibling (BLUETOOTH_BATTERY = 30, BLUETOOTH_CONNECTED = false)
            PnpBatteryNode {
                started: true,
                enumerator: Some("BTHENUM".into()),
                class_guid: None,
                container_id: Some(ugreen_cid),
                explicitly_connected: false,
                battery_percent: Some(30),
                name: Some("UGREEN HiTune Max5c Hands-Free AG".into()),
            },
            // Disconnected ERAZER BTHENUM\DEV_* sibling (BLUETOOTH_CONNECTED = false)
            PnpBatteryNode {
                started: true,
                enumerator: Some("BTHENUM".into()),
                class_guid: Some(GUID_DEVCLASS_BLUETOOTH),
                container_id: Some(erazer_cid),
                explicitly_connected: false,
                battery_percent: None,
                name: Some("ERAZER XF22".into()),
            },
            // Disconnected ERAZER stale Hands-Free AG (BLUETOOTH_BATTERY = 50)
            PnpBatteryNode {
                started: true,
                enumerator: Some("BTHENUM".into()),
                class_guid: None,
                container_id: Some(erazer_cid),
                explicitly_connected: false,
                battery_percent: Some(50),
                name: Some("ERAZER XF22 Hands-Free AG".into()),
            },
            // Non-Bluetooth SWD\MMDEVAPI audio endpoint cannot populate connected_containers
            PnpBatteryNode {
                started: true,
                enumerator: Some("SWD".into()),
                class_guid: Some(audio_endpoint_class),
                container_id: Some(spoof_cid),
                explicitly_connected: true,
                battery_percent: None,
                name: Some("Headset Audio Endpoint".into()),
            },
            PnpBatteryNode {
                started: true,
                enumerator: Some("BTHENUM".into()),
                class_guid: None,
                container_id: Some(spoof_cid),
                explicitly_connected: false,
                battery_percent: Some(77),
                name: Some("Spoofed Headset Hands-Free AG".into()),
            },
            // Zero GUID never correlates across nodes
            PnpBatteryNode {
                started: true,
                enumerator: Some("BTHENUM".into()),
                class_guid: Some(GUID_DEVCLASS_BLUETOOTH),
                container_id: Some(ZERO_GUID),
                explicitly_connected: true,
                battery_percent: None,
                name: Some("Zero GUID Radio".into()),
            },
            PnpBatteryNode {
                started: true,
                enumerator: Some("BTHENUM".into()),
                class_guid: None,
                container_id: Some(ZERO_GUID),
                explicitly_connected: false,
                battery_percent: Some(88),
                name: Some("Zero GUID Orphan Hands-Free AG".into()),
            },
            // Single-node BLE device directly reporting connected + battery
            PnpBatteryNode {
                started: true,
                enumerator: Some("BTHLEDevice".into()),
                class_guid: None,
                container_id: Some(ble_cid),
                explicitly_connected: true,
                battery_percent: Some(92),
                name: Some("MX Master 3S".into()),
            },
        ];

        let devices = resolve_connected_batteries(&nodes);
        assert_eq!(
            devices,
            vec![
                ConnectedBatteryDevice {
                    name: "MX Master 3S".into(),
                    percent: 92,
                    kind: BatteryDeviceKind::Mouse,
                },
                ConnectedBatteryDevice {
                    name: "UGREEN HiTune Max5c".into(),
                    percent: 30,
                    kind: BatteryDeviceKind::Headphones,
                },
            ]
        );
    }

    #[test]
    fn bluetooth_requires_explicit_positive_connection_evidence() {
        let yes = Some((DEVPROP_TYPE_BOOLEAN, &[0xff][..]));
        let no = Some((DEVPROP_TYPE_BOOLEAN, &[0][..]));
        assert!(!explicitly_connected(None, None));
        assert!(!explicitly_connected(no, None));
        assert!(!explicitly_connected(None, no));
        assert!(!explicitly_connected(yes, no));
        assert!(!explicitly_connected(no, yes));
        assert!(!explicitly_connected(
            Some((DEVPROP_TYPE_BOOLEAN, &[])),
            None
        ));
        assert!(!explicitly_connected(Some((DEVPROP_TYPE_BYTE, &[1])), None));
        assert!(!explicitly_connected(
            Some((DEVPROP_TYPE_UINT32, &[1, 0, 0, 0])),
            None
        ));
        assert!(explicitly_connected(yes, None));
        assert!(explicitly_connected(None, yes));
        assert!(explicitly_connected(
            Some((DEVPROP_TYPE_BOOLEAN, &[1])),
            yes
        ));
    }

    #[test]
    fn battery_report_orders_real_usage_entries_and_requires_rising_charge_on_ac() {
        let xml = r#"<BatteryReport>
            <UsageEntry Timestamp="2026-12-20T19:28:13Z" Ac="1" ChargeCapacity="1" FullChargeCapacity="8"/>
            <RecentUsage>
                <UsageEntry
                    Timestamp="2026-12-20T19:28:14Z"
                    State="Active"
                    Ac="1"
                    ChargeCapacity="3000"
                    FullChargeCapacity="8000" />
                <UsageEntry Timestamp="2026-12-20T19:28:16Z" Ac="1" ChargeCapacity="3001" FullChargeCapacity="8000"/>
                <UsageEntry Timestamp="2026-12-20T19:28:15.100Z" Ac="1" ChargeCapacity="3001" FullChargeCapacity="8000"/>
                <UsageEntry Ac="0" ChargeCapacity="3002" FullChargeCapacity="8000" Timestamp="2026-12-20T19:28:17Z"/>
                <UsageEntry Timestamp="2026-12-20T19:28:18Z" Ac="1" ChargeCapacity="4000" FullChargeCapacity="8000"/>
                <UsageEntry Timestamp="2026-12-20T19:28:19Z" Ac="1" ChargeCapacity="4294967295" FullChargeCapacity="8000"/>
            </RecentUsage>
            <UsageEntry Timestamp="2026-12-20T19:28:20Z" Ac="0" ChargeCapacity="0" FullChargeCapacity="8"/>
        </BatteryReport>"#;
        let first = 1_797_794_894;
        let samples = parse_battery_report_xml(xml, first + 6);
        let readings: Vec<_> = samples
            .iter()
            .map(|s| (s.unix_ts - first, s.percent, s.ac_online, s.charging))
            .collect();
        assert_eq!(
            readings,
            [
                (0, 38, true, false),
                (1, 38, true, true),
                (2, 38, true, false),
                (3, 38, false, false),
                (4, 50, true, false),
                (5, 100, true, true),
            ]
        );
    }

    #[test]
    fn battery_report_rejects_invalid_incomplete_and_out_of_window_data() {
        let xml = r#"<RecentUsage>
            <UsageEntry Timestamp="2026-12-13T19:28:13Z" Ac="1" ChargeCapacity="4" FullChargeCapacity="10"/>
            <UsageEntry Timestamp="2026-12-13T19:28:14Z" Ac="0" ChargeCapacity="0" FullChargeCapacity="10"/>
            <UsageEntry Timestamp="2026-12-20T19:28:15Z" Ac="1" ChargeCapacity="6" FullChargeCapacity="10"/>
            <UsageEntry Timestamp="2026-12-20T19:28:14Z" Ac="1" ChargeCapacity="9" FullChargeCapacity="0"/>
            <UsageEntry Timestamp="2026-12-20T19:28:14Z" Ac="2" ChargeCapacity="9" FullChargeCapacity="10"/>
            <UsageEntry Timestamp="2026-12-20T19:28:14Z" Ac="1" FullChargeCapacity="10"/>
            <UsageEntry Timestamp="2026-12-20T19:28:14Z" Ac="1" ChargeCapacity="-100" FullChargeCapacity="10"/>
            <UsageEntry Timestamp="2026-12-20T19:28:14" Ac="1" ChargeCapacity="9" FullChargeCapacity="10"/>
        </RecentUsage>"#;
        let now = 1_797_794_894;
        assert_eq!(
            parse_battery_report_xml(xml, now),
            [PersistedSample {
                unix_ts: now - WEEK_SECS,
                percent: 0,
                charging: false,
                ac_online: false,
            }]
        );
        assert!(parse_battery_report_xml(&xml.replace("</RecentUsage>", ""), now).is_empty());
        assert!(parse_battery_report_xml("<RecentUsage/>", now).is_empty());
        assert_eq!(report_timestamp("2026-02-29T00:00:00Z"), None);
        assert_eq!(report_timestamp("2026-12-20T19:28:14+00:00"), Some(now));
    }

    #[test]
    fn report_file_bounds_the_read_and_cleans_up_on_error() {
        let report = ReportFile::create().unwrap();
        let path = report.0.clone();
        fs::write(&path, vec![b' '; MAX_REPORT_BYTES as usize]).unwrap();
        assert_eq!(report.read().unwrap().len(), MAX_REPORT_BYTES as usize);
        fs::write(&path, vec![b' '; MAX_REPORT_BYTES as usize + 1]).unwrap();
        assert!(report.read().is_none());
        drop(report);
        assert!(!path.exists());
    }

    #[test]
    fn report_timeout_and_shutdown_kill_and_reap_the_child() {
        // Run just this test in a child as a stand-in for a hung powercfg.
        const CHILD: &str = "CHALZ_BATTERY_REPORT_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            thread::sleep(Duration::from_secs(10));
            return;
        }
        for shutdown in [false, true] {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "sys::power::tests::report_timeout_and_shutdown_kill_and_reap_the_child",
                ])
                .env(CHILD, "1")
                .creation_flags(CREATE_NO_WINDOW.0)
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let (cancel, rx) = mpsc::channel();
            let timeout = if shutdown {
                cancel.send(()).unwrap();
                REPORT_TIMEOUT
            } else {
                Duration::from_millis(20)
            };
            let start = Instant::now();
            assert!(!wait_for_report(&mut child, start + timeout, &rx));
            assert!(!child.try_wait().unwrap().unwrap().success());
            assert!(start.elapsed() < Duration::from_secs(2));
        }
    }

    #[test]
    fn report_merge_preserves_live_samples_caps_and_flushes_immediately() {
        let path = history_path();
        let now = 2 * WEEK_SECS;
        let mut store = BatteryHistoryStore::load(Some(path.clone()), now);
        store.record(now - 1, 73, false, true);
        let (cancel, _rx) = mpsc::channel();
        let (send, result) = mpsc::channel();
        store.report = Some(ReportTask { cancel, result });
        send.send(
            (now - HISTORY_LIMIT as i64 - 2..=now + 1)
                .rev()
                .map(|unix_ts| PersistedSample {
                    unix_ts,
                    percent: 30,
                    charging: false,
                    ac_online: false,
                })
                .collect(),
        )
        .unwrap();
        store.finish_report(now, false);
        assert!(!store.report_pending());
        assert!(!store.dirty);
        let restored = BatteryHistoryStore::load(Some(path.clone()), now);
        assert_eq!(restored.samples.len(), HISTORY_LIMIT);
        assert_eq!(
            restored.samples.front().unwrap().unix_ts,
            now - HISTORY_LIMIT as i64 + 1
        );
        assert_eq!(restored.samples.back().unwrap().unix_ts, now);
        assert_eq!(restored.samples[HISTORY_LIMIT - 2].percent, 73);
        assert!(restored.samples[HISTORY_LIMIT - 2].ac_online);
        store.seed_from_windows_battery_report(now);
        assert!(!store.report_pending());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn battery_history_defaults_legacy_ac_and_records_plug_changes_without_charging() {
        let path = history_path();
        fs::write(&path, br#"[{"unix_ts":0,"percent":80,"charging":false}]"#).unwrap();
        let mut store = BatteryHistoryStore::load(Some(path.clone()), 0);
        store.record(1, 80, false, true);
        store.record(2, 80, false, false);
        let points = store.snapshot_7d(2, 0).points;
        assert_eq!(
            points.iter().map(|p| p.ac_online).collect::<Vec<_>>(),
            [false, true, false]
        );
        let legacy: BatteryHistoryPoint = serde_json::from_str(
            r#"{"unix_ts":0,"percent":80,"charging":false,"x_norm":0.0,"label":"old"}"#,
        )
        .unwrap();
        assert!(!legacy.ac_online);
        assert_eq!(
            BatteryHistoryStore::load(Some(path.clone()), 2)
                .samples
                .len(),
            2
        );
        assert!(store.dirty);
        store.last_flush_attempt = Some(Instant::now() - HISTORY_FLUSH_INTERVAL);
        store.flush_if_due(2);
        assert_eq!(
            BatteryHistoryStore::load(Some(path.clone()), 2).samples,
            store.samples
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn classifies_bluetooth_battery_names_and_keeps_the_first_valid_reading() {
        use BatteryDeviceKind::*;
        for (names, expected) in [
            (
                "Headphones|Earbud|AirPods Pro|Buds|Headset|WH-1000|WF-1000|Audio|Speaker",
                Headphones,
            ),
            (
                "Mouse|Magic Trackpad|MX Master 3|MX Anywhere|Logi Lift",
                Mouse,
            ),
            ("Keyboard|Keychron K2|K380|MX Keys|HHKB", Keyboard),
            (
                "Controller|Xbox|DualSense|DualShock|Gamepad|Joy-Con|Pro Controller",
                Gamepad,
            ),
            ("Stylus", Other),
        ] {
            for name in names.split('|') {
                assert_eq!(classify_battery_device_kind(name), expected, "{name}");
            }
        }
        let devices = device_list(
            [
                ("  Buds Hands-Free AG Audio  ", 75),
                ("buds Avrcp Transport", 20),
                ("Mouse", 100),
                ("Xbox", 88),
                ("Keychron", 0),
                ("AirPods", 101),
                ("  ", 12),
                ("AirPods", 49),
            ]
            .map(|(name, pct)| (name.to_owned(), pct)),
        );
        assert_eq!(
            devices
                .into_iter()
                .map(|d| (d.name, d.percent, d.kind))
                .collect::<Vec<_>>(),
            [
                ("AirPods".to_owned(), 49, Headphones),
                ("Buds".to_owned(), 75, Headphones),
                ("Keychron".to_owned(), 0, Keyboard),
                ("Mouse".to_owned(), 100, Mouse),
            ]
        );
    }

    #[test]
    fn stats_lightweight_health_omits_live_readings_even_after_a_worker_poll() {
        let mut monitor = PowerMonitor::new();
        let check = |health: BatteryHealth| {
            assert_eq!(health.rate_mw, None);
            assert_eq!(health.voltage_mv, None);
            assert_eq!(health.current_capacity_mwh, None);
        };
        check(monitor.health());
        let _ = monitor.health_with_rate();
        check(monitor.health());
    }

    #[test]
    fn battery_details_trim_utf16_and_normalize_printable_chemistry() {
        let name: Vec<_> = "  パック A  \0junk".encode_utf16().collect();
        assert_eq!(battery_string(&name).as_deref(), Some("パック A"));
        assert_eq!(battery_string(&[32, 0]), None);
        assert_eq!(battery_string(&[0xd800]), None);
        for (raw, label) in [
            (*b"LION", "Li-ion"),
            (*b"Li-I", "Li-ion"),
            (*b"LIPO", "Li-Poly"),
            (*b"LIP\0", "Li-Poly"),
            (*b"LIP ", "Li-Poly"),
            (*b"NIMH", "NiMH"),
            (*b"NICD", "NiCd"),
            (*b"PBAC", "Lead-acid"),
            (*b" Ab ", "Ab"),
        ] {
            assert_eq!(chemistry_label(raw).as_deref(), Some(label));
        }
        for invalid in [*b"    ", [0; 4], *b"A\x01BC", *b"AB\xffD"] {
            assert_eq!(chemistry_label(invalid), None);
        }
    }

    #[test]
    fn live_status_sums_only_complete_absolute_packs_and_keeps_voltage_independent() {
        let first = BATTERY_STATUS {
            Voltage: 11_500,
            Capacity: 28_000,
            Rate: -7_000,
            ..Default::default()
        };
        let second = BATTERY_STATUS {
            Voltage: 12_100,
            Capacity: 17_500,
            Rate: -1_000,
            ..Default::default()
        };
        let sample = |readings: &[(bool, Option<BATTERY_STATUS>)]| {
            let mut health = BatteryHealth::default();
            apply_live_status(&mut health, readings.iter().copied());
            health
        };
        let both = sample(&[(false, Some(first)), (false, Some(second))]);
        assert_eq!(both.rate_mw, Some(-8_000));
        assert_eq!(both.current_capacity_mwh, Some(45_500));
        assert_eq!(both.voltage_mv, Some(11_500));
        for invalid in [(false, None), (true, Some(first))] {
            let mixed = sample(&[invalid, (false, Some(second))]);
            assert_eq!(mixed.current_capacity_mwh, None);
            assert_eq!(mixed.rate_mw, None);
            assert!(mixed.voltage_mv.is_some());
        }
        let empty = sample(&[(false, Some(BATTERY_STATUS::default()))]);
        assert_eq!(empty.current_capacity_mwh, Some(0));
        assert_eq!(empty.voltage_mv, None);
        let unknown = BATTERY_STATUS {
            Voltage: BATTERY_UNKNOWN_VOLTAGE,
            Capacity: BATTERY_UNKNOWN_CAPACITY,
            ..first
        };
        let one = sample(&[(false, Some(unknown))]);
        assert_eq!(one.current_capacity_mwh, None);
        assert_eq!(one.voltage_mv, None);
        assert_eq!(one.rate_mw, Some(-7_000));
        let missing_rate = BATTERY_STATUS {
            Rate: BATTERY_UNKNOWN_RATE as i32,
            ..first
        };
        let one = sample(&[(false, Some(missing_rate))]);
        assert_eq!(one.current_capacity_mwh, Some(28_000));
        assert_eq!(one.rate_mw, None);
    }

    #[test]
    fn battery_history_deduplicates_against_the_last_recorded_sample() {
        let mut store = BatteryHistoryStore::load(None, 0);
        store.record(0, 255, false, false);
        store.record(299, 99, false, false);
        store.record(300, 99, false, false);
        store.record(301, 97, false, false);
        store.record(302, 97, true, true);
        store.record(303, 98, true, true);
        let points = store.snapshot_7d(303, 0).points;
        let values: Vec<_> = points
            .iter()
            .map(|p| (p.unix_ts, p.percent, p.charging))
            .collect();
        assert_eq!(
            values,
            [
                (0, 100, false),
                (300, 99, false),
                (301, 97, false),
                (302, 97, true)
            ]
        );
    }

    #[test]
    fn battery_history_prunes_even_on_skipped_samples_and_caps_frequent_changes() {
        let mut store = BatteryHistoryStore::load(None, 0);
        store.record(0, 50, false, false);
        store.record(WEEK_SECS, 50, false, false);
        assert_eq!(store.samples.len(), 2);
        store.record(WEEK_SECS + 1, 50, false, false);
        assert_eq!(store.samples.len(), 1);
        for i in 1..=2_510 {
            store.record(WEEK_SECS + i, 50, i % 2 != 0, true);
        }
        assert_eq!(store.samples.len(), 2_500);
        assert_eq!(store.samples.front().unwrap().unix_ts, WEEK_SECS + 11);
    }

    #[test]
    fn battery_history_uses_seven_local_days_and_half_open_graph_bounds() {
        let start = 1_797_264_000; // Dec 15, 2026 at 00:00 UTC+8
        let offset = 8 * 3_600;
        let now = 1_797_790_500;
        let mut store = BatteryHistoryStore::load(None, now);
        store.record(start - 1, 12, true, true);
        store.record(start, 15, true, true);
        store.record(start + WEEK_SECS / 2, 50, true, true);
        store.record(1_797_669_000, 90, false, false);
        store.record(now, 80, false, false);
        let history = store.snapshot_7d(now, offset);
        assert_eq!(
            history.day_labels,
            ["Dec 15", "Dec 16", "Dec 17", "Dec 18", "Dec 19", "Dec 20", "Today"]
        );
        assert_eq!(history.sample_count, 4);
        assert_eq!(history.points[0].x_norm, 0.0);
        assert_eq!(history.points[0].label, "Dec 15 12:00 AM");
        assert_eq!(history.points[1].x_norm, 0.5);
        assert_eq!(history.points[1].label, "Dec 18 12:00 PM");
        assert_eq!(history.points[2].label, "Dec 19 4:30 PM");
        assert_eq!(history.points[3].label, "Today 2:15 AM");
        store.record(start + WEEK_SECS - 1, 60, false, false);
        store.record(start + WEEK_SECS, 58, false, false);
        let history = store.snapshot_7d(now, offset);
        assert_eq!(history.sample_count, 5);
        assert_eq!(history.points.last().unwrap().label, "Today 11:59 PM");
        assert!(history
            .points
            .iter()
            .all(|p| (0.0..1.0).contains(&p.x_norm)));
        let west = store.snapshot_7d(now, -5 * 3_600);
        assert_eq!(west.day_labels[0], "Dec 14");
        assert_eq!(west.points.last().unwrap().label, "Today 1:15 PM");
    }

    fn history_path() -> PathBuf {
        let mut nonce = [0u8; 8];
        getrandom::getrandom(&mut nonce).unwrap();
        std::env::temp_dir().join(format!("chalz-battery-{}.json", u64::from_le_bytes(nonce)))
    }

    #[test]
    fn battery_history_rejects_oversized_files_even_with_valid_json() {
        let path = history_path();
        let mut bytes = br#"[{"unix_ts":1,"percent":42,"charging":false}]"#.to_vec();
        bytes.resize(MAX_HISTORY_FILE_BYTES as usize, b' ');
        fs::write(&path, &bytes).unwrap();
        let at_limit = BatteryHistoryStore::load(Some(path.clone()), 1);
        assert_eq!(at_limit.samples.len(), 1);

        bytes.push(b' ');
        fs::write(&path, &bytes).unwrap();
        let oversized = BatteryHistoryStore::load(Some(path.clone()), 1);
        assert!(oversized.samples.is_empty());
        assert!(!oversized.dirty);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn battery_history_rejects_excess_samples_before_sorting_and_caps_accepted_history() {
        let path = history_path();
        let now = MAX_HISTORY_LOAD_SAMPLES as i64;
        // Legacy records fit the byte cap even at the separate sample limit.
        let mut samples: Vec<_> = (0..now)
            .rev()
            .map(
                |unix_ts| serde_json::json!({"unix_ts": unix_ts, "percent": 42, "charging": false}),
            )
            .collect();
        fs::write(&path, serde_json::to_vec(&samples).unwrap()).unwrap();
        let accepted = BatteryHistoryStore::load(Some(path.clone()), now);
        assert_eq!(accepted.samples.len(), HISTORY_LIMIT);
        assert_eq!(
            accepted.samples.front().unwrap().unix_ts,
            now - HISTORY_LIMIT as i64
        );
        assert_eq!(accepted.samples.back().unwrap().unix_ts, now - 1);

        samples.push(serde_json::json!({"unix_ts": now, "percent": 41, "charging": false}));
        let bytes = serde_json::to_vec(&samples).unwrap();
        assert!((bytes.len() as u64) < MAX_HISTORY_FILE_BYTES);
        fs::write(&path, bytes).unwrap();
        let rejected = BatteryHistoryStore::load(Some(path.clone()), now);
        assert!(rejected.samples.is_empty());
        assert!(!rejected.dirty);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn battery_history_persists_only_measurements_and_retries_failed_atomic_writes() {
        let path = history_path();
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut store = BatteryHistoryStore::load(Some(path.clone()), 0);
        store.flush().unwrap();
        assert!(!path.exists());
        store.record(100, 33, true, true);
        let saved = fs::read(&path).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&saved).unwrap(),
            serde_json::json!([{"unix_ts": 100, "percent": 33, "charging": true, "ac_online": true}])
        );
        assert!(!tmp.exists());
        fs::write(&tmp, b"busy").unwrap();
        store.flush().unwrap(); // A clean store does not touch the busy temp file.
        store.record(101, 34, false, false);
        assert!(store.flush().is_err());
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert_eq!(fs::read(&tmp).unwrap(), b"busy");
        fs::remove_file(&tmp).unwrap();
        store.flush().unwrap();
        assert!(!tmp.exists());
        let restored = BatteryHistoryStore::load(Some(path.clone()), 101);
        assert_eq!(restored.snapshot_7d(101, 0), store.snapshot_7d(101, 0));
        let mut expired = BatteryHistoryStore::load(Some(path.clone()), 102 + WEEK_SECS);
        expired.flush().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"[]");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn battery_rate_keeps_charge_and_discharge_signs_and_omits_unknown() {
        assert_eq!(signed_rate(i32::MIN), None);
        assert_eq!(signed_rate(-8500), Some(-8500));
        assert_eq!(signed_rate(0), Some(0));
        assert_eq!(signed_rate(14200), Some(14200));
    }

    #[test]
    fn compute_health_pct_handles_normal_full_clamped_and_zero() {
        assert_eq!(compute_health_pct(18_411, 48_017), Some(38));
        assert_eq!(compute_health_pct(48_017, 48_017), Some(100));
        assert_eq!(compute_health_pct(52_000, 48_017), Some(100));
        assert_eq!(compute_health_pct(100, 48_017), Some(1));
        assert_eq!(compute_health_pct(18_411, 0), None);
        assert_eq!(compute_health_pct(0, 48_017), None);
    }

    #[test]
    fn battery_ioctl_capability_filtering_and_pack_aggregation() {
        // Standard system battery accepted
        let sys_bat = BatteryInformation {
            capabilities: BATTERY_SYSTEM_BATTERY,
            designed_capacity: 50_000,
            full_charged_capacity: 42_000,
            cycle_count: 120,
            ..Default::default()
        };
        let parsed = parse_battery_information(&sys_bat).expect("system battery accepted");
        assert_eq!(parsed.design_capacity_mwh, 50_000);
        assert_eq!(parsed.full_charge_mwh, 42_000);
        assert!(!parsed.capacity_is_relative);
        assert_eq!(parsed.cycle_count, Some(120));

        // Non-system battery rejected
        let non_sys = BatteryInformation {
            capabilities: 0,
            designed_capacity: 50_000,
            full_charged_capacity: 42_000,
            ..Default::default()
        };
        assert_eq!(parse_battery_information(&non_sys), None);

        // Short-term UPS battery rejected
        let ups = BatteryInformation {
            capabilities: BATTERY_SYSTEM_BATTERY | BATTERY_IS_SHORT_TERM,
            designed_capacity: 50_000,
            full_charged_capacity: 42_000,
            ..Default::default()
        };
        assert_eq!(parse_battery_information(&ups), None);

        // BATTERY_UNKNOWN_CAPACITY rejected
        let unknown = BatteryInformation {
            capabilities: BATTERY_SYSTEM_BATTERY,
            designed_capacity: BATTERY_UNKNOWN_CAPACITY,
            full_charged_capacity: 42_000,
            ..Default::default()
        };
        assert_eq!(parse_battery_information(&unknown), None);

        // Relative capacity units flagged
        let rel = BatteryInformation {
            capabilities: BATTERY_SYSTEM_BATTERY | BATTERY_CAPACITY_RELATIVE,
            designed_capacity: 100,
            full_charged_capacity: 85,
            cycle_count: 0,
            ..Default::default()
        };
        let parsed_rel = parse_battery_information(&rel).expect("relative battery accepted");
        assert!(parsed_rel.capacity_is_relative);
        assert_eq!(parsed_rel.cycle_count, None);

        // Aggregation sums compatible non-relative packs, skips incomplete pairs, and flags mixed units
        let incomplete = BatteryIoctlInfo {
            design_capacity_mwh: 30_000,
            full_charge_mwh: 0,
            capacity_is_relative: false,
            packs_partial: false,
            cycle_count: Some(999),
        };
        let pack2 = BatteryIoctlInfo {
            design_capacity_mwh: 24_000,
            full_charge_mwh: 20_000,
            capacity_is_relative: false,
            packs_partial: false,
            cycle_count: Some(200),
        };
        // Clean dual absolute packs + skipped incomplete pack -> NOT partial
        let agg_clean =
            aggregate_battery_packs(&[parsed, incomplete, pack2]).expect("clean aggregated");
        assert!(!agg_clean.capacity_is_relative);
        assert!(!agg_clean.packs_partial);
        assert_eq!(agg_clean.design_capacity_mwh, 74_000);
        assert_eq!(agg_clean.full_charge_mwh, 62_000);
        assert_eq!(agg_clean.cycle_count, Some(200));

        // Mixed relative + absolute packs -> packs_partial == true
        let agg_mixed =
            aggregate_battery_packs(&[parsed_rel, parsed, pack2]).expect("mixed aggregated");
        assert!(!agg_mixed.capacity_is_relative);
        assert!(agg_mixed.packs_partial);
        assert_eq!(agg_mixed.design_capacity_mwh, 74_000);
        assert_eq!(agg_mixed.full_charge_mwh, 62_000);

        // Single relative pack -> not partial; multiple relative packs -> packs_partial == true
        let rel_only = aggregate_battery_packs(&[parsed_rel]).expect("relative fallback");
        assert!(rel_only.capacity_is_relative);
        assert!(!rel_only.packs_partial);
        let rel_multi =
            aggregate_battery_packs(&[parsed_rel, parsed_rel]).expect("multi relative fallback");
        assert!(rel_multi.capacity_is_relative);
        assert!(rel_multi.packs_partial);
    }
}
