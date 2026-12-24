//! All display handles and blocking driver calls stay on the monitor worker.
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{BOOL, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAYCONFIG_PATH_ACTIVE,
    DISPLAY_DEVICEW, DISPLAY_DEVICE_ACTIVE, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EDD_GET_DEVICE_INTERFACE_NAME, MONITORINFOF_PRIMARY,
};

const DEBOUNCE: Duration = Duration::from_millis(120);
const SETTLE: Duration = Duration::from_millis(300);
const VCP_VOLUME: u8 = 0x62;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayTopology {
    Extend,
    Clone,
    InternalOnly,
    ExternalOnly,
}

impl DisplayTopology {
    pub const ALL: [Self; 4] = [
        Self::Extend,
        Self::Clone,
        Self::InternalOnly,
        Self::ExternalOnly,
    ];

    #[allow(
        dead_code,
        reason = "Keep full labels available when the popup uses abbreviated text"
    )]
    pub fn label(self) -> &'static str {
        match self {
            Self::Extend => "Extend",
            Self::Clone => "Duplicate",
            Self::InternalOnly => "PC Only",
            Self::ExternalOnly => "2nd Only",
        }
    }

    pub fn sdc_flag(self) -> SET_DISPLAY_CONFIG_FLAGS {
        match self {
            Self::Extend => SDC_TOPOLOGY_EXTEND,
            Self::Clone => SDC_TOPOLOGY_CLONE,
            Self::InternalOnly => SDC_TOPOLOGY_INTERNAL,
            Self::ExternalOnly => SDC_TOPOLOGY_EXTERNAL,
        }
    }
}

fn detect_topology_from_flags(flags: DISPLAYCONFIG_TOPOLOGY_ID) -> Option<DisplayTopology> {
    match flags {
        DISPLAYCONFIG_TOPOLOGY_EXTEND => Some(DisplayTopology::Extend),
        DISPLAYCONFIG_TOPOLOGY_CLONE => Some(DisplayTopology::Clone),
        DISPLAYCONFIG_TOPOLOGY_INTERNAL => Some(DisplayTopology::InternalOnly),
        DISPLAYCONFIG_TOPOLOGY_EXTERNAL => Some(DisplayTopology::ExternalOnly),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorSnapshot {
    pub id: String,
    pub name: String,
    pub is_primary: bool,
    pub is_internal: bool,
    pub ddc_supported: bool,
    pub brightness: Option<u8>,
    pub contrast: Option<u8>,
    pub speaker_volume: Option<u8>,
}

impl MonitorSnapshot {
    fn update_ddc_support(&mut self) {
        self.ddc_supported =
            self.brightness.is_some() || self.contrast.is_some() || self.speaker_volume.is_some();
    }
}

#[derive(Debug, Clone, Default)]
pub struct MonitorsState {
    pub monitors: Vec<MonitorSnapshot>,
    pub topology: Option<DisplayTopology>,
    pub scanning: bool,
    pub last_error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Brightness,
    Contrast,
    Volume,
}

impl Control {
    fn value(self, monitor: &mut MonitorSnapshot) -> &mut Option<u8> {
        match self {
            Self::Brightness => &mut monitor.brightness,
            Self::Contrast => &mut monitor.contrast,
            Self::Volume => &mut monitor.speaker_volume,
        }
    }
}

struct Write {
    id: String,
    control: Control,
    pct: u8,
    due: Instant,
}

#[derive(Default)]
struct Requests {
    refresh: bool,
    topology: Option<DisplayTopology>,
    internal: Option<u8>,
    pending: Vec<Write>,
    stop: bool,
}

impl Requests {
    fn enqueue(&mut self, id: &str, control: Control, pct: u8, now: Instant) {
        let due = now + DEBOUNCE;
        if let Some(write) = self
            .pending
            .iter_mut()
            .find(|w| w.id == id && w.control == control)
        {
            write.pct = pct;
            write.due = due;
        } else {
            self.pending.push(Write {
                id: id.to_owned(),
                control,
                pct,
                due,
            });
        }
    }

    fn next(&mut self, now: Instant) -> Work {
        if self.stop {
            return Work::Stop;
        }
        if self.refresh || self.topology.is_some() {
            self.refresh = false;
            return Work::Scan(self.topology.take());
        }
        match self.pending.iter().enumerate().min_by_key(|(_, w)| w.due) {
            Some((i, w)) if w.due <= now => Work::Apply(self.pending.swap_remove(i)),
            Some((_, w)) => Work::Wait(Some(w.due - now)),
            None => Work::Wait(None),
        }
    }
}

enum Work {
    Scan(Option<DisplayTopology>),
    Apply(Write),
    Wait(Option<Duration>),
    Stop,
}

// When both locks are needed take requests first. No I/O under either lock.
#[derive(Clone, Default)]
struct Shared {
    state: Arc<Mutex<MonitorsState>>,
    version: Arc<AtomicU64>,
    requests: Arc<Mutex<Requests>>,
}

impl Shared {
    // All callers hold the state lock until the new version is visible.
    fn changed(&self) {
        self.version.fetch_add(1, Ordering::Release);
    }

    fn record_topology_result(&self, code: i32) {
        let mut state = self.state.lock().unwrap();
        if code != 0 || state.last_error.is_some() {
            state.last_error = (code != 0).then(|| format!("Display mode failed (Win32 {code})"));
            self.changed();
        }
    }

    fn publish(&self, mut fresh: MonitorsState) {
        let mut requests = self.requests.lock().unwrap();
        for monitor in &mut fresh.monitors {
            if monitor.is_internal {
                monitor.brightness = requests.internal;
            }
        }
        // A drag can start while a slow DDC probe is still reading the old value.
        requests.pending.retain(|write| {
            let Some(monitor) = fresh
                .monitors
                .iter_mut()
                .find(|m| m.id == write.id && !m.is_internal)
            else {
                return false;
            };
            let Some(value) = write.control.value(monitor) else {
                return false;
            };
            *value = write.pct;
            true
        });
        fresh.scanning = requests.refresh || requests.topology.is_some();
        let mut state = self.state.lock().unwrap();
        // A scan describes the hardware, not the result of the last mode switch.
        fresh.last_error = state.last_error.take();
        *state = fresh;
        self.changed();
    }
}

pub struct MultiMonitorController {
    shared: Shared,
    wake: SyncSender<()>,
}

impl Default for MultiMonitorController {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiMonitorController {
    pub fn new() -> Self {
        let (wake, rx) = mpsc::sync_channel(1);
        let shared = Shared::default();
        let worker = shared.clone();
        let controller = Self { shared, wake };
        if thread::Builder::new()
            .name("display-monitors".into())
            .spawn(move || run_worker(worker, rx))
            .is_ok()
        {
            controller.refresh();
        } else {
            // Leave the empty snapshot usable if Windows cannot start a thread.
            controller.shared.requests.lock().unwrap().stop = true;
        }
        controller
    }

    pub fn version(&self) -> u64 {
        self.shared.version.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> MonitorsState {
        self.snapshot_with_version().1
    }

    pub fn snapshot_with_version(&self) -> (u64, MonitorsState) {
        let state = self.shared.state.lock().unwrap();
        (self.version(), state.clone())
    }

    pub fn refresh(&self) {
        self.request_scan(None);
    }

    pub fn set_topology(&self, topo: DisplayTopology) {
        self.request_scan(Some(topo));
    }

    fn request_scan(&self, topology: Option<DisplayTopology>) {
        let mut requests = self.shared.requests.lock().unwrap();
        if requests.stop {
            return;
        }
        requests.topology = topology.or(requests.topology);
        requests.refresh = true;
        let mut state = self.shared.state.lock().unwrap();
        let cleared_error = topology.is_none() && state.last_error.take().is_some();
        if !state.scanning || cleared_error {
            state.scanning = true;
            self.shared.changed();
        }
        self.notify();
    }

    fn notify(&self) {
        // A full channel already has a wake queued for the latest requests.
        let _ = self.wake.try_send(());
    }

    pub fn sync_internal_brightness(&self, pct: Option<u8>) {
        let pct = pct.map(|p| p.min(100));
        let mut requests = self.shared.requests.lock().unwrap();
        if requests.internal == pct {
            return;
        }
        requests.internal = pct;
        let mut state = self.shared.state.lock().unwrap();
        let mut changed = false;
        for monitor in &mut state.monitors {
            if monitor.is_internal && monitor.brightness != pct {
                monitor.brightness = pct;
                changed = true;
            }
        }
        if changed {
            self.shared.changed();
        }
    }

    /// External DDC/CI only. Route laptop writes through BrightnessController.
    pub fn set_brightness(&self, monitor_id: &str, pct: u8) {
        self.set(monitor_id, Control::Brightness, pct);
    }

    pub fn set_contrast(&self, monitor_id: &str, pct: u8) {
        self.set(monitor_id, Control::Contrast, pct);
    }

    pub fn set_speaker_volume(&self, monitor_id: &str, pct: u8) {
        self.set(monitor_id, Control::Volume, pct);
    }

    fn set(&self, id: &str, control: Control, pct: u8) {
        let mut requests = self.shared.requests.lock().unwrap();
        let mut state = self.shared.state.lock().unwrap();
        let Some(monitor) = state
            .monitors
            .iter_mut()
            .find(|m| m.id == id && !m.is_internal)
        else {
            return;
        };
        let Some(value) = control.value(monitor) else {
            return;
        };
        let pct = pct.min(100);
        if *value != pct {
            *value = pct;
            requests.enqueue(id, control, pct, Instant::now());
            self.shared.changed();
            self.notify();
        }
    }
}

impl Drop for MultiMonitorController {
    fn drop(&mut self) {
        // Never join a potentially stalled I²C call on the UI thread. Disconnecting
        // the sender wakes an idle worker; its local RAII guards close the handles.
        self.shared.requests.lock().unwrap().stop = true;
    }
}

fn run_worker(shared: Shared, rx: Receiver<()>) {
    let mut devices = Devices::default();
    loop {
        let work = shared.requests.lock().unwrap().next(Instant::now());
        match work {
            Work::Stop => break,
            Work::Wait(None) => {
                if rx.recv().is_err() {
                    break;
                }
            }
            Work::Wait(Some(delay)) => {
                if matches!(rx.recv_timeout(delay), Err(RecvTimeoutError::Disconnected)) {
                    break;
                }
            }
            Work::Apply(write) => {
                if !devices.apply(&write) {
                    // Reconcile a failed optimistic write with actual hardware.
                    shared.requests.lock().unwrap().refresh = true;
                }
            }
            Work::Scan(topology) => {
                devices = Devices::default();
                if let Some(topo) = topology {
                    // windows-rs supplies zero lengths for both null arrays.
                    let result =
                        unsafe { SetDisplayConfig(None, None, SDC_APPLY | topo.sdc_flag()) };
                    shared.record_topology_result(result);
                    if result == 0 {
                        thread::sleep(SETTLE);
                    }
                    // Fold WM_DISPLAYCHANGE during the switch into this scan.
                    let mut requests = shared.requests.lock().unwrap();
                    if requests.stop {
                        break;
                    }
                    requests.refresh = false;
                }
                let fresh = devices.scan();
                shared.publish(fresh);
            }
        }
    }
}

fn raw_to_percent(cur: u32, min: u32, max: u32) -> u8 {
    if max <= min {
        return 0;
    }
    let span = u64::from(max - min);
    let offset = u64::from(cur.clamp(min, max) - min);
    ((offset * 100 + span / 2) / span) as u8
}

fn percent_to_raw(pct: u8, min: u32, max: u32) -> u32 {
    let span = u64::from(max.saturating_sub(min));
    min + ((u64::from(pct.min(100)) * span + 50) / 100) as u32
}

fn is_internal_output_technology(tech: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> bool {
    matches!(
        tech,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED
    )
}

fn normalize_monitor_name(raw_friendly: &str, is_internal: bool, index: usize) -> String {
    let name = raw_friendly.split('\0').next().unwrap_or_default().trim();
    if !name.is_empty() {
        name.to_owned()
    } else if is_internal {
        "Built-in Display".into()
    } else {
        format!("Display {}", index + 1)
    }
}

fn wide_string(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn query_paths(
    flags: QUERY_DISPLAY_CONFIG_FLAGS,
) -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Option<DisplayTopology>)> {
    // A hot-plug can invalidate the buffer sizes between the two calls.
    for _ in 0..3 {
        let (mut paths_len, mut modes_len) = (0, 0);
        if unsafe { GetDisplayConfigBufferSizes(flags, &mut paths_len, &mut modes_len) }
            != ERROR_SUCCESS
        {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); paths_len as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); modes_len as usize];
        let mut topology = DISPLAYCONFIG_TOPOLOGY_ID::default();
        let result = unsafe {
            QueryDisplayConfig(
                flags,
                &mut paths_len,
                paths.as_mut_ptr(),
                &mut modes_len,
                modes.as_mut_ptr(),
                (flags == QDC_DATABASE_CURRENT).then_some(&mut topology),
            )
        };
        if result == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if result != ERROR_SUCCESS {
            return None;
        }
        paths.truncate(paths_len as usize);
        return Some((paths, detect_topology_from_flags(topology)));
    }
    None
}

#[derive(Default)]
struct Target {
    source: String,
    id: String,
    name: String,
    internal: bool,
}

impl Target {
    fn from_path(path: &DISPLAYCONFIG_PATH_INFO) -> Self {
        let source = path.sourceInfo;
        let target = path.targetInfo;
        let mut gdi = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: source.adapterId,
                id: source.id,
            },
            ..Default::default()
        };
        let mut device = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: target.adapterId,
                id: target.id,
            },
            ..Default::default()
        };
        let mut result = Self {
            internal: is_internal_output_technology(target.outputTechnology),
            ..Default::default()
        };
        // Each packet begins with the header and has the exact size declared above.
        if path.flags & DISPLAYCONFIG_PATH_ACTIVE != 0
            && unsafe { DisplayConfigGetDeviceInfo(std::ptr::addr_of_mut!(gdi).cast()) } == 0
        {
            result.source = wide_string(&gdi.viewGdiDeviceName);
        }
        if unsafe { DisplayConfigGetDeviceInfo(std::ptr::addr_of_mut!(device).cast()) } == 0 {
            result.id = wide_string(&device.monitorDevicePath);
            result.name = wide_string(&device.monitorFriendlyDeviceName);
            result.internal |= is_internal_output_technology(device.outputTechnology);
        }
        if result.id.is_empty() {
            result.id = format!(
                "target-{}-{}-{}",
                target.adapterId.HighPart, target.adapterId.LowPart, target.id
            );
        }
        result
    }

    fn snapshot(&self, index: usize, is_primary: bool) -> MonitorSnapshot {
        MonitorSnapshot {
            id: self.id.clone(),
            name: normalize_monitor_name(&self.name, self.internal, index),
            is_primary,
            is_internal: self.internal,
            ddc_supported: false,
            brightness: None,
            contrast: None,
            speaker_volume: None,
        }
    }
}

fn connected_paths(mut paths: Vec<DISPLAYCONFIG_PATH_INFO>) -> Vec<DISPLAYCONFIG_PATH_INFO> {
    // An inactive target can have a candidate path from every source. Keep
    // exactly one per adapter/target, preferring the currently active route.
    paths.sort_by_key(|p| p.flags & DISPLAYCONFIG_PATH_ACTIVE == 0);
    let mut seen = std::collections::HashSet::new();
    paths.retain(|p| {
        let t = p.targetInfo;
        (p.flags & DISPLAYCONFIG_PATH_ACTIVE != 0 || t.targetAvailable.as_bool())
            && seen.insert((t.adapterId.HighPart, t.adapterId.LowPart, t.id))
    });
    paths
}

fn display_targets() -> (Vec<Target>, Option<DisplayTopology>) {
    // Include connected but disabled panels, otherwise after "PC Only" the UI
    // would see only one screen and disable the switch back to Extend.
    let (paths, _) = query_paths(QDC_ALL_PATHS)
        .or_else(|| query_paths(QDC_ONLY_ACTIVE_PATHS))
        .unwrap_or_default();
    let paths = connected_paths(paths);
    let active_count = paths.partition_point(|p| p.flags & DISPLAYCONFIG_PATH_ACTIVE != 0);
    let topology = match &paths[..active_count] {
        [] => None,
        [single] => query_paths(QDC_DATABASE_CURRENT)
            .and_then(|(_, topo)| topo)
            .filter(|t| {
                matches!(
                    t,
                    DisplayTopology::InternalOnly | DisplayTopology::ExternalOnly
                )
            })
            .or(Some(
                if is_internal_output_technology(single.targetInfo.outputTechnology) {
                    DisplayTopology::InternalOnly
                } else {
                    DisplayTopology::ExternalOnly
                },
            )),
        [first, rest @ ..] => {
            let source = first.sourceInfo;
            Some(
                if rest.iter().all(|p| {
                    p.sourceInfo.adapterId == source.adapterId && p.sourceInfo.id == source.id
                }) {
                    DisplayTopology::Clone
                } else {
                    DisplayTopology::Extend
                },
            )
        }
    };
    (paths.iter().map(Target::from_path).collect(), topology)
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // EnumDisplayMonitors calls back synchronously on this worker.
    let monitors = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
    monitors.push(monitor);
    BOOL(1)
}

fn logical_monitors() -> Vec<HMONITOR> {
    let mut monitors = Vec::new();
    let data = LPARAM(std::ptr::addr_of_mut!(monitors) as isize);
    if !unsafe { EnumDisplayMonitors(None, None, Some(collect_monitor), data) }.as_bool() {
        monitors.clear();
    }
    monitors
}

// In Duplicate mode one GDI source can drive several targets. DisplayConfig
// lists paths by priority, so use the GDI monitor device order for the handles.
fn order_clones(source: &[u16; 32], targets: &mut [&Target]) -> bool {
    let mut order = Vec::new();
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        if !unsafe {
            EnumDisplayDevicesW(
                PCWSTR(source.as_ptr()),
                index,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        }
        .as_bool()
        {
            break;
        }
        if device.StateFlags & DISPLAY_DEVICE_ACTIVE != 0 {
            order.push(wide_string(&device.DeviceID));
        }
    }
    match_clone_order(&order, targets)
}

fn match_clone_order(order: &[String], targets: &mut [&Target]) -> bool {
    if order.len() != targets.len() {
        return false;
    }
    for (i, id) in order.iter().enumerate() {
        let Some(offset) = targets[i..]
            .iter()
            .position(|t| id.eq_ignore_ascii_case(&t.id))
        else {
            return false;
        };
        targets.swap(i, i + offset);
    }
    true
}

struct PhysicalMonitorsGuard {
    monitors: Vec<PHYSICAL_MONITOR>,
    destroy: unsafe fn(&[PHYSICAL_MONITOR]) -> windows::core::Result<()>,
}

impl PhysicalMonitorsGuard {
    fn open(monitor: HMONITOR) -> Option<Self> {
        let mut count = 0;
        unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count) }.ok()?;
        if count == 0 {
            return None;
        }
        // Install the guard before asking the driver to populate any handles.
        let mut guard = Self {
            monitors: vec![PHYSICAL_MONITOR::default(); count as usize],
            destroy: DestroyPhysicalMonitors,
        };
        unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, &mut guard.monitors) }.ok()?;
        Some(guard)
    }
}

impl Drop for PhysicalMonitorsGuard {
    fn drop(&mut self) {
        let _ = unsafe { (self.destroy)(&self.monitors) };
    }
}

struct Capability {
    id: String,
    control: Control,
    physical: usize,
    min: u32,
    max: u32,
}

struct Group {
    handles: PhysicalMonitorsGuard,
    capabilities: Vec<Capability>,
}

impl Group {
    fn probe(&mut self, physical: usize, monitor: &mut MonitorSnapshot) {
        let handle = self.handles.monitors[physical].hPhysicalMonitor;
        for control in [Control::Brightness, Control::Contrast, Control::Volume] {
            let (mut min, mut cur, mut max) = (0, 0, 0);
            let ok = unsafe {
                match control {
                    Control::Brightness => {
                        GetMonitorBrightness(handle, &mut min, &mut cur, &mut max)
                    }
                    Control::Contrast => GetMonitorContrast(handle, &mut min, &mut cur, &mut max),
                    Control::Volume => GetVCPFeatureAndVCPFeatureReply(
                        handle,
                        VCP_VOLUME,
                        None,
                        &mut cur,
                        Some(&mut max),
                    ),
                }
            };
            if ok != 0 && max > min {
                *control.value(monitor) = Some(raw_to_percent(cur, min, max));
                self.capabilities.push(Capability {
                    id: monitor.id.clone(),
                    control,
                    physical,
                    min,
                    max,
                });
            }
        }
        monitor.update_ddc_support();
    }
}

#[derive(Default)]
struct Devices(Vec<Group>);

impl Devices {
    fn apply(&self, write: &Write) -> bool {
        for group in &self.0 {
            if let Some(cap) = group
                .capabilities
                .iter()
                .find(|c| c.id == write.id && c.control == write.control)
            {
                let handle = group.handles.monitors[cap.physical].hPhysicalMonitor;
                let raw = percent_to_raw(write.pct, cap.min, cap.max);
                let result = unsafe {
                    match write.control {
                        Control::Brightness => SetMonitorBrightness(handle, raw),
                        Control::Contrast => SetMonitorContrast(handle, raw),
                        Control::Volume => SetVCPFeature(handle, VCP_VOLUME, raw),
                    }
                };
                return result != 0;
            }
        }
        false
    }

    fn scan(&mut self) -> MonitorsState {
        let (targets, topology) = display_targets();
        let mut monitors = Vec::new();
        for logical in logical_monitors() {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if !unsafe { GetMonitorInfoW(logical, std::ptr::addr_of_mut!(info).cast()) }.as_bool() {
                continue;
            }
            let primary = info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0;
            let source = wide_string(&info.szDevice);
            let mut matched: Vec<_> = targets
                .iter()
                .filter(|t| t.source.eq_ignore_ascii_case(&source))
                .collect();
            // Never substitute path priority for an unknown physical device order.
            let ambiguous = matched.len() > 1 && !order_clones(&info.szDevice, &mut matched);
            let mut group = if ambiguous || (matched.len() == 1 && matched[0].internal) {
                None
            } else {
                PhysicalMonitorsGuard::open(logical).map(|handles| Group {
                    handles,
                    capabilities: Vec::new(),
                })
            };
            let count = group.as_ref().map_or(0, |g| g.handles.monitors.len());
            let rows = if matched.is_empty() {
                count.max(1)
            } else {
                matched.len()
            };
            for i in 0..rows {
                let fallback = Target {
                    id: format!("{source}#{i}"),
                    ..Default::default()
                };
                let target = matched.get(i).copied().unwrap_or(&fallback);
                let mut snapshot = target.snapshot(monitors.len(), primary && i == 0);
                // Don't send writes to a guessed device if a clone group is incomplete.
                if !target.internal && (matched.is_empty() || count == matched.len()) {
                    if let Some(group) = &mut group {
                        group.probe(i, &mut snapshot);
                    }
                }
                monitors.push(snapshot);
            }
            if let Some(group) = group {
                self.0.push(group);
            }
        }
        for target in targets {
            if !monitors.iter().any(|m| m.id == target.id) {
                monitors.push(target.snapshot(monitors.len(), false));
            }
        }
        monitors.sort_by_key(|m| !m.is_primary);
        MonitorsState {
            monitors,
            topology,
            scanning: false,
            last_error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_batches_release_once_on_scan_replacement_and_early_exit() {
        static RELEASED: AtomicU64 = AtomicU64::new(0);
        fn batch(count: usize) -> PhysicalMonitorsGuard {
            PhysicalMonitorsGuard {
                monitors: vec![PHYSICAL_MONITOR::default(); count],
                destroy: |monitors| {
                    RELEASED.fetch_add(monitors.len() as u64, Ordering::Relaxed);
                    Ok(())
                },
            }
        }
        fn interrupted_scan() -> Option<PhysicalMonitorsGuard> {
            let _partial = batch(3);
            None
        }
        let mut devices = Devices(vec![Group {
            handles: batch(2),
            capabilities: vec![],
        }]);
        assert_eq!(devices.0.len(), 1);
        devices = Devices::default();
        assert!(devices.0.is_empty());
        assert_eq!(RELEASED.load(Ordering::Relaxed), 2);
        assert!(interrupted_scan().is_none());
        assert_eq!(RELEASED.load(Ordering::Relaxed), 5);
    }

    #[test]
    #[ignore = "read-only smoke test requires an interactive Windows display"]
    fn live_display_scan_and_worker_shutdown() {
        let controller = MultiMonitorController::new();
        let worker = Arc::downgrade(&controller.shared.requests);
        for _ in 0..2 {
            let deadline = Instant::now() + Duration::from_secs(30);
            while controller.snapshot().scanning {
                assert!(Instant::now() < deadline, "monitor worker timed out");
                thread::sleep(Duration::from_millis(10));
            }
            let state = controller.snapshot();
            assert!(state.monitors.iter().any(|m| m.is_primary));
            for monitor in &state.monitors {
                assert!(!monitor.name.is_empty() && !monitor.id.is_empty());
                println!(
                    "{} internal={} ddc={} topology={:?}",
                    monitor.name, monitor.is_internal, monitor.ddc_supported, state.topology
                );
            }
            controller.refresh();
        }
        drop(controller);
        let deadline = Instant::now() + Duration::from_secs(30);
        while worker.upgrade().is_some() {
            assert!(Instant::now() < deadline, "monitor worker did not exit");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn percentages_round_half_up_and_clamp_without_overflow() {
        assert_eq!(raw_to_percent(0, 20, 220), 0);
        assert_eq!(raw_to_percent(21, 20, 220), 1);
        assert_eq!(raw_to_percent(119, 20, 220), 50);
        assert_eq!(raw_to_percent(221, 20, 220), 100);
        assert_eq!(raw_to_percent(1, 0, 3), 33);
        assert_eq!(raw_to_percent(2, 0, 3), 67);
        assert_eq!(percent_to_raw(50, 10, 13), 12);
        assert_eq!(percent_to_raw(200, 20, 220), 220);
        assert_eq!(percent_to_raw(50, 0, u32::MAX), 1 << 31);
        for pct in 0..=100 {
            let raw = percent_to_raw(pct, 3, u32::MAX);
            assert_eq!(raw_to_percent(raw, 3, u32::MAX), pct);
        }
    }

    #[test]
    fn degenerate_ranges_have_no_travel() {
        for max in [0, 7] {
            assert_eq!(raw_to_percent(50, 7, max), 0);
            assert_eq!(percent_to_raw(100, 7, max), 7);
        }
    }

    #[test]
    fn projection_labels_and_flags_match_windows() {
        let expected = [
            ("Extend", DISPLAYCONFIG_TOPOLOGY_EXTEND, SDC_TOPOLOGY_EXTEND),
            (
                "Duplicate",
                DISPLAYCONFIG_TOPOLOGY_CLONE,
                SDC_TOPOLOGY_CLONE,
            ),
            (
                "PC Only",
                DISPLAYCONFIG_TOPOLOGY_INTERNAL,
                SDC_TOPOLOGY_INTERNAL,
            ),
            (
                "2nd Only",
                DISPLAYCONFIG_TOPOLOGY_EXTERNAL,
                SDC_TOPOLOGY_EXTERNAL,
            ),
        ];
        for (mode, (label, db, flag)) in DisplayTopology::ALL.into_iter().zip(expected) {
            assert_eq!(mode.label(), label);
            assert_eq!(mode.sdc_flag(), flag);
            assert_eq!(detect_topology_from_flags(db), Some(mode));
        }
        assert_eq!(
            detect_topology_from_flags(DISPLAYCONFIG_TOPOLOGY_ID(0)),
            None
        );
        assert_eq!(
            detect_topology_from_flags(DISPLAYCONFIG_TOPOLOGY_ID(3)),
            None
        );
    }

    #[test]
    fn names_trim_utf16_padding_and_number_external_fallbacks_from_one() {
        assert_eq!(
            normalize_monitor_name("  Écran 4K \r\n\0junk", false, 0),
            "Écran 4K"
        );
        assert_eq!(normalize_monitor_name(" \0", true, 1), "Built-in Display");
        assert_eq!(normalize_monitor_name("", false, 0), "Display 1");
        assert_eq!(normalize_monitor_name("  ", false, 2), "Display 3");
    }

    #[test]
    fn embedded_connectors_are_internal_panels() {
        for tech in [
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
        ] {
            assert!(is_internal_output_technology(tech));
        }
        for tech in [
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EXTERNAL,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_OTHER,
        ] {
            assert!(!is_internal_output_technology(tech));
        }
    }

    #[test]
    fn clone_mapping_uses_device_identity_and_rejects_ambiguous_orders() {
        let a = Target {
            id: "idA".into(),
            ..Target::default()
        };
        let b = Target {
            id: "idB".into(),
            ..Target::default()
        };
        let mut targets = [&a, &b];
        assert!(match_clone_order(
            &["IDB".into(), "ida".into()],
            &mut targets
        ));
        assert_eq!(targets[0].id, "idB");
        assert_eq!(targets[1].id, "idA");
        assert!(!match_clone_order(&["idA".into()], &mut targets));
        assert!(!match_clone_order(
            &["idA".into(), "idA".into()],
            &mut targets
        ));
        assert!(!match_clone_order(
            &["idA".into(), "idC".into()],
            &mut targets
        ));
    }

    #[test]
    fn connected_displays_keep_disabled_targets_and_prefer_active_routes() {
        let mut candidate = DISPLAYCONFIG_PATH_INFO::default();
        candidate.targetInfo.targetAvailable = BOOL(1);
        let mut active = candidate;
        active.flags = DISPLAYCONFIG_PATH_ACTIVE;
        active.sourceInfo.id = 3;
        let mut disabled = candidate;
        disabled.targetInfo.id = 1;
        let mut unplugged = candidate;
        unplugged.targetInfo.id = 2;
        unplugged.targetInfo.targetAvailable = BOOL(0);
        let paths = connected_paths(vec![candidate, disabled, unplugged, active, disabled]);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0].sourceInfo.id, 3);
        assert_eq!(paths[1].targetInfo.id, 1);
    }

    #[test]
    fn drag_debounce_is_independent_per_monitor_and_control() {
        let mut requests = Requests::default();
        let start = Instant::now();
        for (ms, id, control, value) in [
            (0, "A", Control::Brightness, 10),
            (5, "B", Control::Brightness, 24),
            (10, "A", Control::Contrast, 65),
            (35, "A", Control::Brightness, 40),
            (70, "A", Control::Brightness, 85),
        ] {
            requests.enqueue(id, control, value, start + Duration::from_millis(ms));
        }
        for (ms, id, control, value) in [
            (125, "B", Control::Brightness, 24),
            (130, "A", Control::Contrast, 65),
            (190, "A", Control::Brightness, 85),
        ] {
            let due = start + Duration::from_millis(ms);
            assert!(matches!(
                requests.next(due - Duration::from_millis(1)),
                Work::Wait(Some(_))
            ));
            let Work::Apply(write) = requests.next(due) else {
                panic!("missing due write")
            };
            assert_eq!(
                (write.id.as_str(), write.control, write.pct),
                (id, control, value)
            );
        }
        assert!(matches!(
            requests.next(start + Duration::from_secs(1)),
            Work::Wait(None)
        ));
    }

    fn fake_controller() -> MultiMonitorController {
        let (wake, _) = mpsc::sync_channel(1);
        MultiMonitorController {
            shared: Shared::default(),
            wake,
        }
    }

    fn sample_state() -> MonitorsState {
        let laptop = Target {
            id: "panel".into(),
            internal: true,
            ..Target::default()
        };
        let mut external = Target {
            id: "A".into(),
            ..Target::default()
        }
        .snapshot(1, false);
        external.brightness = Some(20);
        external.contrast = Some(60);
        external.ddc_supported = true;
        MonitorsState {
            monitors: vec![laptop.snapshot(0, true), external],
            topology: Some(DisplayTopology::Extend),
            scanning: false,
            last_error: None,
        }
    }

    #[test]
    fn speaker_only_display_counts_as_ddc_supported() {
        let mut monitor = Target::default().snapshot(0, false);
        monitor.update_ddc_support();
        assert!(!monitor.ddc_supported);
        monitor.speaker_volume = Some(0);
        monitor.update_ddc_support();
        assert!(monitor.ddc_supported);
        assert_eq!((monitor.brightness, monitor.contrast), (None, None));
    }

    #[test]
    fn projection_error_survives_rescan_until_success_or_explicit_refresh() {
        let controller = fake_controller();
        assert_eq!(controller.snapshot().last_error, None);
        controller.set_topology(DisplayTopology::Extend);
        let work = controller
            .shared
            .requests
            .lock()
            .unwrap()
            .next(Instant::now());
        assert!(matches!(work, Work::Scan(Some(DisplayTopology::Extend))));
        let before_failure = controller.version();
        controller.shared.record_topology_result(87);
        let (failed_version, failed) = controller.snapshot_with_version();
        assert!(failed_version > before_failure);
        assert!(failed.scanning);
        assert_eq!(
            failed.last_error.as_deref(),
            Some("Display mode failed (Win32 87)")
        );
        controller.shared.publish(sample_state());
        let rescanned = controller.snapshot();
        assert!(!rescanned.scanning);
        assert_eq!(rescanned.last_error, failed.last_error);

        controller.set_topology(DisplayTopology::Clone);
        assert_eq!(controller.snapshot().last_error, failed.last_error);
        let before_success = controller.version();
        controller.shared.record_topology_result(0);
        assert!(controller.version() > before_success);
        assert_eq!(controller.snapshot().last_error, None);

        controller.shared.record_topology_result(5);
        let before_refresh = controller.version();
        controller.refresh();
        assert!(controller.version() > before_refresh);
        assert_eq!(controller.snapshot().last_error, None);
        controller.shared.publish(sample_state());
        assert_eq!(controller.snapshot().last_error, None);
    }

    #[test]
    fn snapshot_versions_are_monotonic_and_match_concurrent_publications() {
        let controller = fake_controller();
        let (initial, empty) = controller.snapshot_with_version();
        assert_eq!(initial, 0);
        assert!(empty.monitors.is_empty());
        thread::scope(|scope| {
            let writer = scope.spawn(|| {
                for sequence in 1..=1000 {
                    let mut state = sample_state();
                    state.monitors[1].name = sequence.to_string();
                    controller.shared.publish(state);
                }
            });
            let mut previous = initial;
            for _ in 0..1000 {
                let (version, state) = controller.snapshot_with_version();
                assert!(version >= previous);
                if version == 0 {
                    assert!(state.monitors.is_empty());
                } else {
                    assert_eq!(state.monitors[1].name, version.to_string());
                }
                previous = version;
            }
            writer.join().unwrap();
        });
        let (version, state) = controller.snapshot_with_version();
        assert_eq!(version, 1000);
        assert_eq!(state.monitors[1].name, "1000");
    }

    #[test]
    fn internal_updates_survive_scans_and_only_visible_changes_bump_version() {
        let controller = fake_controller();
        controller.sync_internal_brightness(Some(40));
        assert_eq!(controller.version(), 0);
        controller.shared.publish(sample_state());
        assert_eq!(controller.snapshot().monitors[0].brightness, Some(40));
        let version = controller.version();
        controller.sync_internal_brightness(Some(40));
        assert_eq!(controller.version(), version);
        controller.sync_internal_brightness(Some(150));
        assert_eq!(controller.version(), version + 1);
        assert_eq!(controller.snapshot().monitors[0].brightness, Some(100));
        controller.sync_internal_brightness(None);
        let state = controller.snapshot();
        assert_eq!(state.monitors[0].brightness, None);
        assert_eq!(state.monitors[1].brightness, Some(20));
        assert!(controller
            .shared
            .requests
            .lock()
            .unwrap()
            .pending
            .is_empty());
    }

    #[test]
    fn optimistic_writes_survive_refresh_but_never_follow_a_removed_device() {
        let controller = fake_controller();
        controller.shared.publish(sample_state());
        let initial = controller.version();
        controller.set_brightness("gone", 21);
        controller.set_brightness("panel", 30);
        controller.set_speaker_volume("A", 60);
        assert_eq!(controller.version(), initial);
        controller.set_brightness("A", 85);
        controller.set_contrast("A", 150);
        assert_eq!(controller.snapshot().monitors[1].brightness, Some(85));
        assert_eq!(controller.version(), initial + 2);
        controller.shared.publish(sample_state());
        let external = &controller.snapshot().monitors[1];
        assert_eq!(external.brightness, Some(85));
        assert_eq!(external.contrast, Some(100));
        let mut swapped = sample_state();
        swapped.monitors[1].id = "B".into();
        controller.shared.publish(swapped);
        assert_eq!(controller.snapshot().monitors[1].brightness, Some(20));
        assert!(controller
            .shared
            .requests
            .lock()
            .unwrap()
            .pending
            .is_empty());
    }

    #[test]
    fn repeated_refreshes_fold_into_one_projection_scan() {
        let controller = fake_controller();
        controller.refresh();
        controller.set_topology(DisplayTopology::Clone);
        controller.refresh();
        assert!(controller.snapshot().scanning);
        let now = Instant::now();
        let mut requests = controller.shared.requests.lock().unwrap();
        assert!(matches!(
            requests.next(now),
            Work::Scan(Some(DisplayTopology::Clone))
        ));
        assert!(matches!(requests.next(now), Work::Wait(None)));
    }
}
