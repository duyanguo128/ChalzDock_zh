use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

const IOCTL_CACHE_TTL: Duration = Duration::from_secs(60);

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
    last_ioctl_at: Option<Instant>,
}

impl PowerMonitor {
    pub fn new() -> Self {
        let cur = read_power_status().map(|(st, _)| st);
        Self {
            low_notified: cur.map(|s| s.percent <= 20 && !s.ac_online).unwrap_or(false),
            last: cur,
            cached_ioctl: None,
            last_ioctl_at: None,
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

    pub fn health(&mut self) -> BatteryHealth {
        let Some((status, life_secs)) = read_power_status() else {
            return BatteryHealth::default();
        };
        if !status.has_battery {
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
            self.cached_ioctl = query_battery_ioctl();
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
        }
    }
}

pub fn compute_health_pct(full_mwh: u32, design_mwh: u32) -> Option<u8> {
    if design_mwh == 0 || full_mwh == 0 {
        return None;
    }
    Some(((full_mwh as f64 / design_mwh as f64) * 100.0).round().clamp(1.0, 100.0) as u8)
}

fn read_power_status() -> Option<(BatteryStatus, Option<u32>)> {
    unsafe {
        let mut st = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut st).is_err() {
            return None;
        }
        // BatteryFlag == 128 means no system battery; 255 means unknown
        let has_battery = st.BatteryFlag != 128 && st.BatteryFlag != 255 && st.BatteryLifePercent <= 100;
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
const BATTERY_UNKNOWN_CAPACITY: u32 = 0xFFFF_FFFF;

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

fn query_battery_ioctl() -> Option<BatteryIoctlInfo> {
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
        detail_buf[0] = if cfg!(target_pointer_width = "64") { 8 } else { 6 };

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
        if ok_tag == 0
            || (bytes_returned as usize) < std::mem::size_of::<u32>()
            || tag == 0
        {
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
            if let Some(pack) = parse_battery_information(&info) {
                packs.push(pack);
            }
        }
    }

    aggregate_battery_packs(&packs)
}

#[cfg(test)]
mod tests {
    use super::*;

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
