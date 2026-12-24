use super::power::{
    BatteryDetails, BatteryHealth, BatteryHistory7d, BatteryHistoryStore, ConnectedBatteryDevice,
    ConnectedPeripheral, PowerMonitor,
};
use super::weather::now_unix_secs;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::core::HSTRING;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL,
};
use windows::Win32::NetworkManagement::Ndis::{IfOperStatusUp, TUNNEL_TYPE_NONE};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE,
};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::SystemServices::{
    TIME_ZONE_ID_DAYLIGHT, TIME_ZONE_ID_STANDARD, TIME_ZONE_ID_UNKNOWN,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::Time::{
    GetTimeZoneInformation, SystemTimeToFileTime, TIME_ZONE_INFORMATION,
};

const HISTORY_CAP: usize = 45;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessMemoryRow {
    pub name: String,
    pub mem_mb: u64,
    pub pids: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct ProcessCpuRow {
    pub name: String,
    pub cpu_pct: f32,
    pub mem_mb: u64,
}

#[derive(Debug, Clone, Default)]
pub struct PeakHoursHeatmap {
    /// Oldest first, today last. Each slot is mean sampled CPU load (0–100).
    pub day_labels: [String; 7],
    pub slots: [[f32; 6]; 7],
    pub peak_window_label: String,
    pub avg_load_pct: f32,
}

#[derive(Debug, Clone, Default)]
pub struct SystemSnapshot {
    pub cpu_pct: u32,
    pub ram_pct: u32,
    pub gpu_pct: u32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub uptime_text: String,
    pub clock_text: String,
    pub cpu_history: Vec<u32>,
    pub gpu_history: Vec<u32>,
    pub cpu_cores: u32,
    /// Bytes per second, received and sent respectively.
    pub net_down_bps: u64,
    pub net_up_bps: u64,
    /// Combined decimal kilobytes per second.
    pub net_history_kbps: Vec<u32>,
    pub disk_free_gb: f32,
    pub disk_total_gb: f32,
    pub disk_used_pct: u8,
    pub disk_history: Vec<u32>,
    pub ram_history: Vec<u32>,
    pub top_cpu_apps: Vec<ProcessCpuRow>,
    /// Last requested memory ranking, retained across lightweight samples.
    pub top_memory_apps: Vec<ProcessMemoryRow>,
    /// Present only on a sample that explicitly requested battery telemetry.
    pub battery_health: Option<BatteryHealth>,
    /// Only detailed battery samples build the local seven-day chart.
    pub battery_details: Option<BatteryDetails>,
    pub battery_history: Option<BatteryHistory7d>,
    /// Empty unless the worker received a detailed battery request.
    pub connected_batteries: Vec<ConnectedBatteryDevice>,
    /// Present only when peripheral enumeration ran without mid-flight cancellation.
    pub connected_peripherals: Option<Vec<ConnectedPeripheral>>,
    pub peak_hours: PeakHoursHeatmap,
}

const SAMPLE: u8 = 1;
const POLL_GPU: u8 = 1 << 1;
const SAMPLE_HEAVY: u8 = 1 << 2;
const FLUSH: u8 = 1 << 3;
const SHUTDOWN: u8 = 1 << 4;
const SAMPLE_TOP_MEM: u8 = 1 << 5;
const SAMPLE_BATTERY_RATE: u8 = 1 << 6;
const SAMPLE_BATTERY_BASIC: u8 = 1 << 7;

#[derive(Default)]
struct WorkerState {
    pending: AtomicU8,
    detailed_battery_allowed: AtomicBool,
    published: Mutex<(SystemSnapshot, u64)>,
}

/// Sampling, persistence and PDH teardown all belong to the worker. The UI
/// only queues flags or reads a completed snapshot.
pub struct StatsWorker {
    state: Arc<WorkerState>,
    wake: mpsc::SyncSender<()>,
    finished: mpsc::Receiver<()>,
}

impl StatsWorker {
    pub fn new() -> Self {
        Self::start(
            StatsMonitor::new,
            BatteryHistoryStore::load_default,
            PowerMonitor::health_with_rate,
            PowerMonitor::connected_devices,
            PowerMonitor::connected_peripherals,
        )
    }

    fn start(
        create_monitor: impl FnOnce() -> StatsMonitor + Send + 'static,
        load_history: impl FnOnce() -> BatteryHistoryStore + Send + 'static,
        mut health_with_rate: impl FnMut(&mut PowerMonitor) -> BatteryHealth + Send + 'static,
        mut connected_devices: impl FnMut(&mut PowerMonitor) -> Vec<ConnectedBatteryDevice>
            + Send
            + 'static,
        mut connected_peripherals: impl FnMut(&mut PowerMonitor) -> Vec<ConnectedPeripheral>
            + Send
            + 'static,
    ) -> Self {
        let state = Arc::new(WorkerState::default());
        let shared = Arc::clone(&state);
        let (wake, requests) = mpsc::sync_channel(1);
        let (done, finished) = mpsc::channel();
        let worker = Self {
            state,
            wake,
            finished,
        };
        let spawned = thread::Builder::new()
            .name("system-stats".into())
            .spawn(move || {
                let mut monitor = create_monitor();
                let mut power = PowerMonitor::new();
                let mut battery_history = load_history();
                loop {
                    // Check completion only during the one-off import. A slow
                    // powercfg must never hold up sampling or the shutdown signal.
                    if battery_history.report_pending() {
                        if matches!(
                            requests.recv_timeout(Duration::from_millis(50)),
                            Err(mpsc::RecvTimeoutError::Disconnected)
                        ) {
                            break;
                        }
                    } else if requests.recv().is_err() {
                        break;
                    }
                    let flags = shared.pending.swap(0, Ordering::AcqRel);
                    if flags & SHUTDOWN != 0 {
                        break;
                    }
                    battery_history.finish_report(now_unix_secs() as i64, false);
                    if flags & SAMPLE != 0 {
                        let poll_gpu = flags & POLL_GPU != 0;
                        let mut sample = if flags & SAMPLE_HEAVY != 0 {
                            monitor.sample_extended(poll_gpu, true)
                        } else {
                            monitor.sample(poll_gpu)
                        };
                        let refresh_memory = flags & SAMPLE_TOP_MEM != 0;
                        if refresh_memory {
                            sample.top_memory_apps = sample_top_processes(5);
                        }
                        // Closing the view can cancel a request after pending.swap().
                        let detailed = flags & SAMPLE_BATTERY_RATE != 0
                            && shared.detailed_battery_allowed.load(Ordering::Acquire);
                        if detailed || flags & SAMPLE_BATTERY_BASIC != 0 {
                            let health = if detailed {
                                health_with_rate(&mut power)
                            } else {
                                power.health()
                            };
                            let now_unix = now_unix_secs() as i64;
                            if health.has_battery {
                                battery_history.record(
                                    now_unix,
                                    health.percent,
                                    health.charging,
                                    health.ac_online,
                                );
                            }
                            sample.battery_health = Some(health);
                            if detailed && shared.detailed_battery_allowed.load(Ordering::Acquire) {
                                sample.connected_batteries = connected_devices(&mut power);
                                // The view may have closed during Bluetooth enumeration.
                                if shared.detailed_battery_allowed.load(Ordering::Acquire) {
                                    sample.connected_peripherals =
                                        Some(connected_peripherals(&mut power));
                                }
                                sample.battery_details = Some(power.details());
                                sample.battery_history = Some(
                                    battery_history.snapshot_7d(now_unix, local_utc_offset_secs()),
                                );
                            }
                        }
                        // No native queries under the publication lock. Move the
                        // last ranking forward without reallocating on Dock polls.
                        let mut published = shared.published.lock().unwrap();
                        if !refresh_memory {
                            sample.top_memory_apps =
                                std::mem::take(&mut published.0.top_memory_apps);
                        }
                        *published = (sample, published.1.wrapping_add(1));
                    }
                    if flags & FLUSH != 0 {
                        // A failed write stays dirty for the next flush or shutdown.
                        let _ = monitor.flush_peaks();
                        battery_history.prune(now_unix_secs() as i64);
                        let _ = battery_history.flush();
                    } else {
                        battery_history.flush_if_due(now_unix_secs() as i64);
                    }
                }
                // Cancel first so child cleanup overlaps the higher-priority writes.
                battery_history.cancel_report();
                let _ = monitor.flush_peaks();
                battery_history.prune(now_unix_secs() as i64);
                let _ = battery_history.flush();
                battery_history.finish_report(now_unix_secs() as i64, true);
                drop(monitor);
                let _ = done.send(());
            });
        if spawned.is_ok() {
            worker.request_sample(true, false);
        } else {
            // Keep the initial empty snapshot available if thread creation fails.
            worker.state.pending.store(SHUTDOWN, Ordering::Release);
        }
        worker
    }

    fn signal(&self, flags: u8) {
        if flags & SHUTDOWN != 0 {
            self.state
                .detailed_battery_allowed
                .store(false, Ordering::Release);
        }
        self.state.pending.fetch_or(flags, Ordering::AcqRel);
        let _ = self.wake.try_send(());
    }

    /// Use heavy sampling only while Stats or System Monitor is visible.
    pub fn request_sample(&self, poll_gpu: bool, sample_heavy: bool) {
        self.request_sample_with(poll_gpu, sample_heavy, false, false);
    }

    /// Request a lightweight off-thread battery refresh (`PowerMonitor::health()`,
    /// without live discharge-rate IOCTLs) for ordinary Dock updates.
    pub fn request_battery_basic(&self) {
        self.signal(SAMPLE | SAMPLE_BATTERY_BASIC);
    }

    /// Cancel queued detail requests and skip any native reads not yet started.
    pub fn cancel_battery_rate_request(&self) {
        self.state
            .detailed_battery_allowed
            .store(false, Ordering::Release);
        self.state
            .pending
            .fetch_and(!SAMPLE_BATTERY_RATE, Ordering::AcqRel);
    }

    /// Request memory rankings only for the Monitor tab. Battery rate is
    /// independent so the Island can request it without a memory ranking.
    pub fn request_sample_with(
        &self,
        poll_gpu: bool,
        sample_heavy: bool,
        sample_top_mem: bool,
        sample_battery_rate: bool,
    ) {
        let mut flags = SAMPLE;
        if poll_gpu {
            flags |= POLL_GPU;
        }
        if sample_heavy {
            flags |= SAMPLE_HEAVY;
        }
        if sample_top_mem {
            flags |= SAMPLE_TOP_MEM;
        }
        if sample_battery_rate {
            self.state
                .detailed_battery_allowed
                .store(true, Ordering::Release);
            flags |= SAMPLE_BATTERY_RATE;
        }
        self.signal(flags);
    }

    #[allow(dead_code)]
    pub fn request_flush_peaks(&self) {
        self.signal(FLUSH);
    }

    /// Prioritize shutdown over queued polls. An in-flight sample and its
    /// final flush may finish asynchronously after the caller's deadline.
    pub fn shutdown_and_flush(&self, timeout: Duration) {
        self.signal(SHUTDOWN);
        let _ = self.finished.recv_timeout(timeout);
    }

    pub fn snapshot_with_version(&self) -> (SystemSnapshot, u64) {
        self.state.published.lock().unwrap().clone()
    }

    pub fn version(&self) -> u64 {
        self.state.published.lock().unwrap().1
    }
}

impl Drop for StatsWorker {
    fn drop(&mut self) {
        self.signal(SHUTDOWN);
    }
}

pub struct StatsMonitor {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    pdh_query: isize,
    pdh_gpu: isize,
    pdh_primed: bool,
    last_gpu_pct: u32,
    cpu_hist: VecDeque<u32>,
    gpu_hist: VecDeque<u32>,
    extended: Option<Box<ExtendedState>>,
}

impl StatsMonitor {
    pub fn new() -> Self {
        let mut s = Self {
            prev_idle: 0,
            prev_kernel: 0,
            prev_user: 0,
            pdh_query: 0,
            pdh_gpu: 0,
            pdh_primed: false,
            last_gpu_pct: 0,
            cpu_hist: VecDeque::with_capacity(HISTORY_CAP),
            gpu_hist: VecDeque::with_capacity(HISTORY_CAP),
            extended: None,
        };
        let (i, k, u) = read_cpu_times();
        s.prev_idle = i;
        s.prev_kernel = k;
        s.prev_user = u;
        s.init_pdh_gpu();
        s
    }

    fn init_pdh_gpu(&mut self) {
        unsafe {
            let mut query: isize = 0;
            if PdhOpenQueryW(None, 0, &mut query) == 0 {
                let mut counter: isize = 0;
                if PdhAddEnglishCounterW(
                    query,
                    w!(r"\GPU Engine(*engtype_3D)\Utilization Percentage"),
                    0,
                    &mut counter,
                ) == 0
                {
                    let _ = PdhCollectQueryData(query);
                    self.pdh_query = query;
                    self.pdh_gpu = counter;
                } else {
                    let _ = PdhCloseQuery(query);
                }
            }
        }
    }

    pub fn sample(&mut self, poll_gpu: bool) -> SystemSnapshot {
        let (idle, kernel, user) = read_cpu_times();
        let d_idle = idle.saturating_sub(self.prev_idle);
        let d_total = kernel
            .saturating_sub(self.prev_kernel)
            .saturating_add(user.saturating_sub(self.prev_user));
        self.prev_idle = idle;
        self.prev_kernel = kernel;
        self.prev_user = user;
        let cpu_pct = if d_total > 0 {
            (((d_total.saturating_sub(d_idle)) as f64 / d_total as f64) * 100.0)
                .round()
                .clamp(0.0, 100.0) as u32
        } else {
            0
        };

        let (ram_pct, ram_used_gb, ram_total_gb) = unsafe {
            let mut mem = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut mem).is_ok() {
                let total = mem.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0);
                let used = mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys) as f64
                    / (1024.0 * 1024.0 * 1024.0);
                (mem.dwMemoryLoad, used as f32, total as f32)
            } else {
                (0, 0.0, 0.0)
            }
        };

        let gpu_pct = if poll_gpu {
            let v = self.sample_gpu();
            self.last_gpu_pct = v;
            v
        } else {
            self.last_gpu_pct
        };
        push_hist(&mut self.cpu_hist, cpu_pct);
        push_hist(&mut self.gpu_hist, gpu_pct);

        SystemSnapshot {
            cpu_pct,
            ram_pct,
            gpu_pct,
            ram_used_gb,
            ram_total_gb,
            uptime_text: format_uptime(),
            clock_text: format_local_clock(effective_uses_24h()),
            cpu_history: self.cpu_hist.iter().copied().collect(),
            gpu_history: self.gpu_hist.iter().copied().collect(),
            ..Default::default()
        }
    }

    /// Call instead of sample on the telemetry worker while a stats view is visible.
    pub fn sample_extended(&mut self, poll_gpu: bool, sample_heavy: bool) -> SystemSnapshot {
        let mut snap = self.sample(poll_gpu);
        let state = self
            .extended
            .get_or_insert_with(|| Box::new(ExtendedState::new()));
        snap.cpu_cores = state.cores;
        let now = Instant::now();
        let counters = network_counters();
        if let (Some((last, previous)), Some(current)) = (&state.network, &counters) {
            (snap.net_down_bps, snap.net_up_bps) =
                network_rates(previous, current, now.duration_since(*last));
        }
        state.network = counters.map(|c| (now, c));
        let kbps = snap.net_down_bps.saturating_add(snap.net_up_bps) / 1000;
        (snap.disk_free_gb, snap.disk_total_gb, snap.disk_used_pct) = disk_usage();
        push_hist(&mut state.net_hist, kbps.min(u32::MAX as u64) as u32);
        push_hist(&mut state.disk_hist, snap.disk_used_pct.into());
        push_hist(&mut state.ram_hist, snap.ram_pct);
        snap.net_history_kbps = state.net_hist.iter().copied().collect();
        snap.disk_history = state.disk_hist.iter().copied().collect();
        snap.ram_history = state.ram_hist.iter().copied().collect();
        if sample_heavy {
            state.processes.sample(now, state.cores);
        }
        snap.top_cpu_apps = state.processes.rows.clone();
        if let Some((day, hour)) = local_day_hour() {
            snap.peak_hours = state.peaks.record(day, hour, snap.cpu_pct);
            if state.peaks.last_attempt.elapsed() >= Duration::from_secs(300) {
                // Keep dirty samples on transient failures and retry at the next interval.
                let _ = state.peaks.flush();
            }
        }
        snap
    }

    pub fn flush_peaks(&mut self) -> io::Result<()> {
        if let Some(state) = self.extended.as_mut() {
            state.peaks.flush()?;
        }
        Ok(())
    }

    fn sample_gpu(&mut self) -> u32 {
        if self.pdh_query == 0 || self.pdh_gpu == 0 {
            return 0;
        }
        unsafe {
            if PdhCollectQueryData(self.pdh_query) != 0 {
                return 0;
            }
            if !self.pdh_primed {
                self.pdh_primed = true;
                return 0;
            }
            let mut val = PDH_FMT_COUNTERVALUE::default();
            if PdhGetFormattedCounterValue(self.pdh_gpu, PDH_FMT_DOUBLE, None, &mut val) == 0 {
                val.Anonymous.doubleValue.round().clamp(0.0, 100.0) as u32
            } else {
                0
            }
        }
    }
}

impl Drop for StatsMonitor {
    fn drop(&mut self) {
        let _ = self.flush_peaks();
        if self.pdh_query != 0 {
            unsafe {
                let _ = PdhCloseQuery(self.pdh_query);
            }
        }
    }
}

fn push_hist(buf: &mut VecDeque<u32>, v: u32) {
    if buf.len() >= HISTORY_CAP {
        buf.pop_front();
    }
    buf.push_back(v);
}

/// Samples the top N memory-consuming applications (grouped by executable name, like Task Manager).
/// Called ONLY while the System Monitor popup is open so idle overhead stays 0%.
pub fn sample_top_processes(limit: usize) -> Vec<ProcessMemoryRow> {
    let mut totals: HashMap<String, (u64, Vec<u32>)> = HashMap::new();
    visit_processes(|pid, _, name, bytes| {
        let entry = totals.entry(name).or_default();
        entry.0 += bytes;
        entry.1.push(pid);
    });
    let mut rows: Vec<ProcessMemoryRow> = totals
        .into_iter()
        .map(|(name, (bytes, pids))| ProcessMemoryRow {
            name,
            mem_mb: bytes / (1024 * 1024),
            pids,
        })
        .filter(|r| r.mem_mb > 0)
        .collect();

    rows.sort_by_key(|row| std::cmp::Reverse(row.mem_mb));
    rows.truncate(limit);
    rows
}

/// Terminates all PIDs belonging to a process row; returns the number succeeded.
pub fn terminate_processes(pids: &[u32]) -> usize {
    use windows::Win32::System::Threading::{TerminateProcess, PROCESS_TERMINATE};
    let mut closed = 0;
    unsafe {
        for &pid in pids {
            let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) else {
                continue;
            };
            if TerminateProcess(h, 1).is_ok() {
                closed += 1;
            }
            let _ = CloseHandle(h);
        }
    }
    closed
}

fn visit_processes(mut visit: impl FnMut(u32, HANDLE, String, u64)) {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID > 4 {
                    if let Ok(h) = OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION,
                        false,
                        entry.th32ProcessID,
                    ) {
                        let mut pmc = PROCESS_MEMORY_COUNTERS {
                            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                            ..Default::default()
                        };
                        let _ = K32GetProcessMemoryInfo(
                            h,
                            &mut pmc,
                            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                        );
                        let end = entry
                            .szExeFile
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(entry.szExeFile.len());
                        let raw = String::from_utf16_lossy(&entry.szExeFile[..end]);
                        let clean = raw
                            .strip_suffix(".exe")
                            .or_else(|| raw.strip_suffix(".EXE"))
                            .unwrap_or(&raw)
                            .to_string();
                        if !clean.is_empty() && !clean.eq_ignore_ascii_case("Memory Compression") {
                            visit(entry.th32ProcessID, h, clean, pmc.WorkingSetSize as u64);
                        }
                        let _ = CloseHandle(h);
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
}

fn read_cpu_times() -> (u64, u64, u64) {
    unsafe {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
            (ft_to_u64(idle), ft_to_u64(kernel), ft_to_u64(user))
        } else {
            (0, 0, 0)
        }
    }
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn format_uptime() -> String {
    let secs = unsafe { GetTickCount64() } / 1000;
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("Up {}d {}h {}m", days, hours, mins)
    } else if hours > 0 {
        format!("Up {}h {}m", hours, mins)
    } else {
        format!("Up {}m", mins)
    }
}

static HOUR_FORMAT_OVERRIDE: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(0);

pub fn set_hour_format(fmt: crate::config::HourFormat) {
    use std::sync::atomic::Ordering;
    let code = match fmt {
        crate::config::HourFormat::Auto => 0,
        crate::config::HourFormat::H24 => 1,
        crate::config::HourFormat::H12 => 2,
    };
    HOUR_FORMAT_OVERRIDE.store(code, Ordering::Release);
}

pub fn effective_uses_24h() -> bool {
    use std::sync::atomic::Ordering;
    match HOUR_FORMAT_OVERRIDE.load(Ordering::Acquire) {
        1 => true,
        2 => false,
        _ => system_uses_24h(),
    }
}

pub fn system_uses_24h() -> bool {
    use windows::Win32::Globalization::{GetLocaleInfoW, LOCALE_ITIME, LOCALE_USER_DEFAULT};
    let mut buf = [0u16; 4];
    let len = unsafe {
        GetLocaleInfoW(
            LOCALE_USER_DEFAULT,
            LOCALE_ITIME,
            Some(&mut buf),
        )
    };
    len > 0 && buf[0] == b'1' as u16
}

pub fn format_local_clock(use_24h: bool) -> String {
    let st = unsafe { GetLocalTime() };
    if use_24h {
        return format!("{:02}:{:02}", st.wHour, st.wMinute);
    }
    let ampm = if st.wHour >= 12 { "PM" } else { "AM" };
    let h12 = match st.wHour % 12 {
        0 => 12,
        h => h,
    };
    format!("{:02}:{:02} {}", h12, st.wMinute, ampm)
}

struct ExtendedState {
    cores: u32,
    network: Option<(Instant, Counters)>,
    net_hist: VecDeque<u32>,
    ram_hist: VecDeque<u32>,
    disk_hist: VecDeque<u32>,
    processes: CpuSamples,
    peaks: PeakStore,
}

impl ExtendedState {
    fn new() -> Self {
        let path = std::env::var_os("LOCALAPPDATA").map(|root| {
            PathBuf::from(root)
                .join("ChalzDock")
                .join("stats_peaks.json")
        });
        Self::with_peaks(PeakStore::load(path))
    }

    fn with_peaks(peaks: PeakStore) -> Self {
        let mut info = SYSTEM_INFO::default();
        unsafe { GetSystemInfo(&mut info) };
        Self {
            cores: info.dwNumberOfProcessors.max(1),
            network: None,
            net_hist: VecDeque::with_capacity(HISTORY_CAP),
            ram_hist: VecDeque::with_capacity(HISTORY_CAP),
            disk_hist: VecDeque::with_capacity(HISTORY_CAP),
            processes: CpuSamples::default(),
            peaks,
        }
    }
}

// Diff by interface LUID so reconnecting an adapter cannot inject its lifetime total.
type Counters = HashMap<u64, (u64, u64)>;

fn network_counters() -> Option<Counters> {
    unsafe {
        let mut table = std::ptr::null_mut();
        GetIfTable2(&mut table).ok().ok()?;
        if table.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts(
            std::ptr::addr_of!((*table).Table)
                .cast::<windows::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        );
        let mut counters = Counters::new();
        for row in rows {
            // Bit 0 is HardwareInterface. Exclude virtual bridges and VPNs.
            if row.OperStatus == IfOperStatusUp
                && row.InterfaceAndOperStatusFlags._bitfield & 1 != 0
                && !matches!(row.Type, IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL)
                && row.TunnelType == TUNNEL_TYPE_NONE
            {
                counters.insert(row.InterfaceLuid.Value, (row.InOctets, row.OutOctets));
            }
        }
        FreeMibTable(table.cast());
        Some(counters)
    }
}

fn network_rates(previous: &Counters, current: &Counters, elapsed: Duration) -> (u64, u64) {
    if elapsed.is_zero() {
        return (0, 0);
    }
    let (mut down, mut up) = (0u64, 0u64);
    for (id, &(rx, tx)) in current {
        if let Some(&(old_rx, old_tx)) = previous.get(id) {
            down = down.saturating_add(rx.saturating_sub(old_rx));
            up = up.saturating_add(tx.saturating_sub(old_tx));
        }
    }
    let rate = |bytes: u64| (bytes as f64 / elapsed.as_secs_f64()).round() as u64;
    (rate(down), rate(up))
}

fn disk_usage() -> (f32, f32, u8) {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let root = HSTRING::from(format!("{drive}\\"));
    let (mut free, mut total) = (0, 0);
    if unsafe { GetDiskFreeSpaceExW(&root, Some(&mut free), Some(&mut total), None) }.is_err()
        || total == 0
    {
        return (0.0, 0.0, 0);
    }
    let gb = |bytes: u64| bytes as f32 / 1_073_741_824.0;
    let used = (total.saturating_sub(free) as f64 * 100.0 / total as f64).round() as u8;
    (gb(free), gb(total), used)
}

#[derive(Default)]
struct CpuSamples {
    last: Option<Instant>,
    // Creation time disambiguates a reused PID.
    ticks: HashMap<(u32, u64), u64>,
    rows: Vec<ProcessCpuRow>,
}

impl CpuSamples {
    fn sample(&mut self, now: Instant, cores: u32) {
        let elapsed = self
            .last
            .replace(now)
            .map(|t| now.duration_since(t))
            .unwrap_or_default();
        let mut next = HashMap::new();
        let mut totals = HashMap::<String, (u64, u64)>::new();
        visit_processes(|pid, handle, name, memory| {
            let mut created = FILETIME::default();
            let mut exit = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            if unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) }
                .is_err()
            {
                return;
            }
            let id = (pid, ft_to_u64(created));
            let ticks = ft_to_u64(kernel).saturating_add(ft_to_u64(user));
            next.insert(id, ticks);
            let (busy, bytes) = totals.entry(name).or_default();
            *bytes += memory;
            if let Some(&last) = self.ticks.get(&id) {
                *busy = busy.saturating_add(ticks.saturating_sub(last));
            }
        });
        self.ticks = next;
        self.rows = totals
            .into_iter()
            .filter(|(_, (ticks, _))| *ticks > 0)
            .map(|(name, (ticks, bytes))| ProcessCpuRow {
                name,
                cpu_pct: process_load(ticks, elapsed, cores),
                mem_mb: bytes / (1024 * 1024),
            })
            .collect();
        self.rows
            .sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct).then(a.name.cmp(&b.name)));
        self.rows.truncate(5);
    }
}

fn process_load(ticks: u64, elapsed: Duration, cores: u32) -> f32 {
    if elapsed.is_zero() || cores == 0 {
        return 0.0;
    }
    // GetProcessTimes counts 100 ns intervals across all logical processors.
    (ticks as f64 * 100.0 / (10_000_000.0 * elapsed.as_secs_f64() * cores as f64)).min(100.0) as f32
}

// Encode local calendar dates as whole days from Monday 1601-01-01, without a
// timezone conversion. A DST transition must not stretch or skip a heatmap row.
fn local_day_hour() -> Option<(u64, u16)> {
    let local = unsafe { GetLocalTime() };
    let mut ft = FILETIME::default();
    unsafe { SystemTimeToFileTime(&local, &mut ft) }.ok()?;
    Some((ft_to_u64(ft) / 864_000_000_000, local.wHour))
}

fn local_utc_offset_secs() -> i64 {
    let mut zone = TIME_ZONE_INFORMATION::default();
    let adjustment = match unsafe { GetTimeZoneInformation(&mut zone) } {
        TIME_ZONE_ID_DAYLIGHT => zone.DaylightBias,
        TIME_ZONE_ID_STANDARD => zone.StandardBias,
        TIME_ZONE_ID_UNKNOWN => 0,
        _ => return 0,
    };
    // Windows bias is the number of minutes added to local time to get UTC.
    -60 * (i64::from(zone.Bias) + i64::from(adjustment))
}

#[derive(Default, Copy, Clone, Serialize, Deserialize)]
struct Bucket {
    total: u64,
    samples: u64,
}

impl Bucket {
    fn mean(self) -> f32 {
        (self.total as f32 / self.samples.max(1) as f32).min(100.0)
    }
}

struct PeakStore {
    path: Option<PathBuf>,
    days: BTreeMap<u64, [Bucket; 6]>,
    last_attempt: Instant,
    dirty: bool,
}

impl PeakStore {
    fn load(path: Option<PathBuf>) -> Self {
        let days = path
            .as_ref()
            .and_then(|p| fs::read(p).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        Self {
            path,
            days,
            last_attempt: Instant::now(),
            dirty: false,
        }
    }

    fn record(&mut self, day: u64, hour: u16, load: u32) -> PeakHoursHeatmap {
        let start = day.saturating_sub(6);
        self.days.retain(|d, _| (start..=day).contains(d));
        let slot = &mut self.days.entry(day).or_default()[usize::from(hour / 4)];
        slot.total = slot.total.saturating_add(load.min(100) as u64);
        slot.samples = slot.samples.saturating_add(1);
        self.dirty = true;

        const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        let mut map = PeakHoursHeatmap::default();
        let mut overall = Bucket::default();
        let mut peak = -1.0;
        for (i, label) in map.day_labels.iter_mut().enumerate() {
            let d = start + i as u64;
            *label = DAYS[(d % 7) as usize].into();
            let Some(row) = self.days.get(&d) else {
                continue;
            };
            for (j, bucket) in row.iter().enumerate() {
                if bucket.samples == 0 {
                    continue;
                }
                overall.total = overall.total.saturating_add(bucket.total);
                overall.samples = overall.samples.saturating_add(bucket.samples);
                let mean = bucket.mean();
                map.slots[i][j] = mean;
                if mean > peak {
                    peak = mean;
                    map.peak_window_label = format!("{label} {:02}:00–{:02}:00", j * 4, j * 4 + 4);
                }
            }
        }
        map.avg_load_pct = overall.mean();
        map
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        self.last_attempt = Instant::now();
        write_json_atomic(self.path.as_deref(), &self.days)?;
        self.dirty = false;
        Ok(())
    }
}

pub(super) fn write_json_atomic(path: Option<&Path>, value: &impl Serialize) -> io::Result<()> {
    let path = path.ok_or_else(|| io::Error::other("LOCALAPPDATA is unavailable"))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec(value)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let written = file.write_all(&data).and_then(|_| file.sync_all());
    drop(file);
    // Retry sharing violations only after a complete, synced write.
    let result = written.and_then(|_| {
        for _ in 0..5 {
            if fs::rename(&tmp, path).is_ok() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(10));
        }
        fs::rename(&tmp, path)
    });
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_history() -> BatteryHistoryStore {
        BatteryHistoryStore::load(None, 0)
    }

    fn seeded_history(path: PathBuf) -> BatteryHistoryStore {
        let now = now_unix_secs() as i64;
        let mut store = BatteryHistoryStore::load(Some(path), now);
        // Exercise persistence even when the machine has no physical pack.
        store.record(now - 600, 47, true, true);
        store
    }

    #[test]
    fn stats_worker_cancels_queued_battery_rate_and_preserves_basic_poll() {
        let (release, gate) = mpsc::channel();
        let worker = StatsWorker::start(
            move || {
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
                StatsMonitor::new()
            },
            empty_history,
            PowerMonitor::health_with_rate,
            |_| panic!("a cancelled rate request must not query Bluetooth"),
            |_| panic!("a cancelled rate request must not query peripherals"),
        );
        worker.request_battery_basic();
        worker.request_sample_with(false, false, false, true);
        worker.request_flush_peaks();
        let queued = worker.state.pending.load(Ordering::Acquire);
        assert_eq!(
            queued,
            SAMPLE | POLL_GPU | SAMPLE_BATTERY_BASIC | SAMPLE_BATTERY_RATE | FLUSH
        );
        worker.cancel_battery_rate_request();
        assert_eq!(
            worker.state.pending.load(Ordering::Acquire),
            queued & !SAMPLE_BATTERY_RATE
        );

        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while worker.version() == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let (snapshot, version) = worker.snapshot_with_version();
        assert_eq!(version, 1);
        assert!(snapshot.battery_health.is_some());
        assert!(snapshot.battery_details.is_none());
        assert!(snapshot.battery_history.is_none());
        assert!(snapshot.connected_batteries.is_empty());
        assert!(snapshot.connected_peripherals.is_none());
        worker.shutdown_and_flush(Duration::from_secs(2));
    }

    #[test]
    fn stats_worker_cancels_consumed_request_before_bluetooth_enumeration() {
        let (entered, started) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let (queried, calls) = mpsc::channel();
        let worker = StatsWorker::start(
            StatsMonitor::new,
            empty_history,
            move |_| {
                entered.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
                BatteryHealth::default()
            },
            move |_| {
                queried.send(()).unwrap();
                Vec::new()
            },
            |_| Vec::new(),
        );
        worker.request_sample_with(false, false, false, true);
        started.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(
            worker.state.pending.load(Ordering::Acquire) & SAMPLE_BATTERY_RATE,
            0
        );
        let previous = worker.version();
        worker.cancel_battery_rate_request();
        resume.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while worker.version() == previous && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let (snapshot, version) = worker.snapshot_with_version();
        assert_eq!(version, previous + 1);
        assert!(calls.try_recv().is_err());
        assert!(snapshot.connected_batteries.is_empty());
        assert!(snapshot.connected_peripherals.is_none());
        assert!(snapshot.battery_details.is_none() && snapshot.battery_history.is_none());

        // Opening the view again explicitly permits the next detailed poll.
        worker.request_sample_with(false, false, false, true);
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        resume.send(()).unwrap();
        calls.recv_timeout(Duration::from_secs(5)).unwrap();
        worker.shutdown_and_flush(Duration::from_secs(2));
    }

    #[test]
    fn stats_worker_skips_peripherals_when_cancelled_during_bluetooth_scan() {
        let (entered, started) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let worker = StatsWorker::start(
            StatsMonitor::new,
            empty_history,
            |_| BatteryHealth::default(),
            move |_| {
                entered.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
                Vec::new()
            },
            |_| panic!("cancelled during Bluetooth enumeration"),
        );
        worker.request_sample_with(false, false, false, true);
        started.recv_timeout(Duration::from_secs(10)).unwrap();
        let previous = worker.version();
        worker.cancel_battery_rate_request();
        resume.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while worker.version() == previous && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let (snapshot, version) = worker.snapshot_with_version();
        assert_eq!(version, previous + 1);
        assert!(snapshot.connected_peripherals.is_none());
        worker.shutdown_and_flush(Duration::from_secs(2));
    }

    #[test]
    fn stats_worker_flushes_both_stores_while_a_cancelled_importer_is_blocked() {
        let mut nonce = [0u8; 8];
        getrandom::getrandom(&mut nonce).unwrap();
        let path =
            std::env::temp_dir().join(format!("shutdown-peaks-{}.json", u64::from_le_bytes(nonce)));
        let history_path = path.with_extension("battery.json");
        let worker_peaks = path.clone();
        let worker_history = history_path.clone();
        let (cancelled, acknowledged) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (exited, finished) = mpsc::channel();
        let worker = StatsWorker::start(
            move || {
                let mut monitor = StatsMonitor::new();
                let mut peaks = PeakStore::load(Some(worker_peaks));
                peaks.record(700, 2, 42);
                monitor.extended = Some(Box::new(ExtendedState::with_peaks(peaks)));
                monitor
            },
            move || {
                let mut store = seeded_history(worker_history);
                let now = now_unix_secs() as i64;
                store.start_report(now, move |cancel| {
                    cancel.recv_timeout(Duration::from_secs(10)).unwrap();
                    cancelled.send(()).unwrap();
                    // Model an OS call still unwinding after cancellation.
                    let _ = gate.recv_timeout(Duration::from_secs(5));
                    let _ = exited.send(());
                    None
                });
                store.record(now - 300, 53, false, true);
                store
            },
            PowerMonitor::health_with_rate,
            |_| Vec::new(),
            |_| Vec::new(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while worker.version() == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(worker.version(), 1);
        let persisted = || {
            let now = now_unix_secs() as i64;
            BatteryHistoryStore::load(Some(history_path.clone()), now).snapshot_7d(now, 0)
        };
        assert_eq!(persisted().sample_count, 1);
        assert!(!path.exists());

        let start = Instant::now();
        worker.shutdown_and_flush(Duration::from_millis(250));
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(200),
            "shutdown took {elapsed:?}"
        );
        acknowledged.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(finished.try_recv().is_err());
        assert_eq!(PeakStore::load(Some(path.clone())).days[&700][0].total, 42);
        assert_eq!(persisted().points[1].percent, 53);
        release.send(()).unwrap();
        finished.recv_timeout(Duration::from_secs(1)).unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_file(history_path).unwrap();
    }

    #[test]
    fn stats_worker_coalesces_requests_and_flushes_its_last_sample_on_shutdown() {
        let mut nonce = [0u8; 8];
        getrandom::getrandom(&mut nonce).unwrap();
        let path =
            std::env::temp_dir().join(format!("worker-peaks-{}.json", u64::from_le_bytes(nonce)));
        let worker_path = path.clone();
        let history_path = path.with_extension("battery.json");
        let worker_history_path = history_path.clone();
        let caller = thread::current().id();
        let (release, gate) = mpsc::channel();
        let worker = StatsWorker::start(
            move || {
                assert_ne!(thread::current().id(), caller);
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
                let mut monitor = StatsMonitor::new();
                let state = ExtendedState::with_peaks(PeakStore::load(Some(worker_path)));
                monitor.extended = Some(Box::new(state));
                monitor
            },
            move || seeded_history(worker_history_path),
            PowerMonitor::health_with_rate,
            |_| Vec::new(),
            |_| Vec::new(),
        );
        worker.request_sample_with(false, true, true, false);
        worker.request_sample_with(true, false, false, true);
        for _ in 0..1000 {
            worker.request_sample(false, false);
        }
        assert_eq!(worker.version(), 0);
        assert_eq!(
            worker.state.pending.load(Ordering::Acquire),
            SAMPLE | POLL_GPU | SAMPLE_HEAVY | SAMPLE_TOP_MEM | SAMPLE_BATTERY_RATE
        );
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while worker.version() == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let (snapshot, version) = worker.snapshot_with_version();
        assert_eq!(version, 1);
        assert_eq!(snapshot.cpu_history.len(), 1);
        assert!(snapshot.cpu_cores > 0);
        let health = snapshot.battery_health.unwrap();
        assert!(snapshot.battery_details.is_some());
        let history = snapshot.battery_history.unwrap();
        assert_eq!(history.sample_count, 1 + usize::from(health.has_battery));
        assert_eq!(history.points[0].percent, 47);
        if health.has_battery {
            assert_eq!(history.points[1].percent, health.percent);
            assert_eq!(history.points[1].charging, health.charging);
            assert_eq!(history.points[1].ac_online, health.ac_online);
        }
        assert!(!snapshot.top_memory_apps.is_empty());
        assert!(!path.exists());
        assert!(history_path.exists()); // First sample is durable before shutdown.
        worker.shutdown_and_flush(Duration::from_secs(10));
        assert_eq!(worker.version(), version);
        let peaks = PeakStore::load(Some(path.clone()));
        assert_eq!(peaks.days.len(), 1);
        let now = now_unix_secs() as i64;
        let restored = BatteryHistoryStore::load(Some(history_path.clone()), now);
        assert_eq!(restored.snapshot_7d(now, local_utc_offset_secs()), history);
        fs::remove_file(history_path).unwrap();
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn stats_worker_flushes_battery_history_on_explicit_flush_and_drop() {
        for explicit in [true, false] {
            let mut nonce = [0u8; 8];
            getrandom::getrandom(&mut nonce).unwrap();
            let path = std::env::temp_dir()
                .join(format!("worker-battery-{}.json", u64::from_le_bytes(nonce)));
            let worker_path = path.clone();
            let worker = StatsWorker::start(
                StatsMonitor::new,
                move || {
                    let mut store = seeded_history(worker_path);
                    store.record(now_unix_secs() as i64 - 300, 53, false, true);
                    store
                },
                PowerMonitor::health_with_rate,
                |_| Vec::new(),
                |_| Vec::new(),
            );
            if explicit {
                worker.request_flush_peaks();
            } else {
                drop(worker);
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            let now = now_unix_secs() as i64;
            let history = loop {
                let store = BatteryHistoryStore::load(Some(path.clone()), now);
                let history = store.snapshot_7d(now, 0);
                if history.sample_count == 2 || Instant::now() >= deadline {
                    break history;
                }
                thread::sleep(Duration::from_millis(5));
            };
            assert_eq!(history.sample_count, 2);
            assert_eq!(history.points[0].percent, 47);
            assert!(history.points[0].charging);
            assert_eq!(history.points[1].percent, 53);
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn stats_worker_only_refreshes_memory_and_battery_on_request() {
        let (queried, calls) = mpsc::channel();
        let device = ConnectedBatteryDevice {
            name: "MX Keys".to_owned(),
            percent: 67,
            kind: super::super::power::BatteryDeviceKind::Keyboard,
        };
        let reading = device.clone();
        let peripheral = ConnectedPeripheral {
            name: "X11 Mouse".into(),
            kind: super::super::power::BatteryDeviceKind::Mouse,
            transport: super::super::power::PeripheralTransport::Usb,
        };
        let input = peripheral.clone();
        let peripheral_queried = queried.clone();
        let worker = StatsWorker::start(
            StatsMonitor::new,
            empty_history,
            PowerMonitor::health_with_rate,
            move |_| {
                queried.send(thread::current().id()).unwrap();
                vec![reading.clone()]
            },
            move |_| {
                peripheral_queried.send(thread::current().id()).unwrap();
                vec![input.clone()]
            },
        );
        let next = |version| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while worker.version() == version && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            let (snap, current) = worker.snapshot_with_version();
            assert_eq!(current, version + 1);
            snap
        };
        let initial = next(0);
        assert!(initial.top_memory_apps.is_empty());
        assert!(initial.battery_health.is_none());
        assert!(initial.battery_details.is_none() && initial.battery_history.is_none());
        assert!(initial.connected_batteries.is_empty());
        assert!(initial.connected_peripherals.is_none());
        assert!(calls.try_recv().is_err());

        worker.request_sample_with(false, false, false, true);
        let battery = next(1);
        assert!(battery.top_memory_apps.is_empty());
        assert!(battery.battery_details.is_some());
        assert_eq!(battery.connected_batteries, [device]);
        assert_eq!(battery.connected_peripherals.as_deref(), Some(&[peripheral][..]));
        let worker_id = calls.try_recv().unwrap();
        assert_ne!(worker_id, thread::current().id());
        assert_eq!(calls.try_recv().unwrap(), worker_id);
        assert_eq!(
            battery.battery_history.unwrap().sample_count,
            usize::from(battery.battery_health.unwrap().has_battery)
        );

        worker.request_battery_basic();
        let basic = next(2);
        let health = basic.battery_health.unwrap();
        assert!(health.rate_mw.is_none());
        assert!(health.voltage_mv.is_none() && health.current_capacity_mwh.is_none());
        assert!(basic.battery_details.is_none() && basic.battery_history.is_none());
        assert!(basic.connected_batteries.is_empty());
        assert!(basic.connected_peripherals.is_none());

        worker.request_sample_with(false, false, true, false);
        let memory = next(3);
        assert!((1..=5).contains(&memory.top_memory_apps.len()));
        assert!(memory.battery_health.is_none());
        assert!(memory.connected_batteries.is_empty());
        assert!(memory.connected_peripherals.is_none());

        worker.request_sample(false, false);
        let light = next(4);
        assert_eq!(light.top_memory_apps, memory.top_memory_apps);
        assert!(light.battery_health.is_none());
        assert!(light.connected_batteries.is_empty());
        assert!(light.connected_peripherals.is_none());
        assert!(calls.try_recv().is_err());
        worker.shutdown_and_flush(Duration::from_secs(2));
    }

    #[test]
    fn stats_worker_shutdown_is_bounded_even_during_startup() {
        let (release, gate) = mpsc::channel();
        let worker = StatsWorker::start(
            move || {
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
                StatsMonitor::new()
            },
            empty_history,
            PowerMonitor::health_with_rate,
            |_| Vec::new(),
            |_| Vec::new(),
        );
        worker.request_flush_peaks();
        let start = Instant::now();
        worker.shutdown_and_flush(Duration::from_millis(20));
        assert!(start.elapsed() < Duration::from_secs(1));
        release.send(()).unwrap();
        worker
            .finished
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert_eq!(worker.version(), 0);
    }

    #[test]
    fn native_sampler_gates_process_polling_and_keeps_histories_in_step() {
        let mut monitor = StatsMonitor::new();
        // Keep the real sampler off the user's local data file.
        let state = ExtendedState::with_peaks(PeakStore::load(None));
        monitor.extended = Some(Box::new(state));
        let snap = monitor.sample_extended(false, false);
        assert!(snap.cpu_cores > 0);
        assert!(snap.top_cpu_apps.is_empty());
        assert!(monitor.extended.as_ref().unwrap().processes.last.is_none());
        assert_eq!(snap.net_down_bps, 0);
        let first = monitor.sample_extended(false, true);
        assert!(first.top_cpu_apps.is_empty());
        assert!(monitor.extended.as_ref().unwrap().processes.last.is_some());
        let second = monitor.sample_extended(false, true);
        assert!(second.top_cpu_apps.len() <= 5);
        assert!(second.disk_free_gb <= second.disk_total_gb);
        assert!(second.disk_used_pct <= 100);
        assert_eq!(second.ram_history.len(), 3);
        assert_eq!(second.net_history_kbps.len(), 3);
        assert_eq!(second.disk_history.len(), 3);
        assert_eq!(second.cpu_history.len(), 3);
        assert_eq!(second.gpu_history.len(), 3);
        assert!(!second.peak_hours.day_labels[6].is_empty());
        assert!(monitor.extended.as_ref().unwrap().peaks.dirty);
    }

    #[test]
    fn byte_rates_ignore_new_removed_and_reset_adapters() {
        let a = Counters::from([(1, (100, 500)), (2, (90, 80)), (3, (100, 100))]);
        let b = Counters::from([(1, (300, 10)), (2, (190, 100)), (4, (9000, 9000))]);
        assert_eq!(network_rates(&a, &b, Duration::from_millis(500)), (600, 40));
        assert_eq!(network_rates(&a, &b, Duration::ZERO), (0, 0));
    }

    #[test]
    fn process_time_normalizes_by_elapsed_and_logical_processors() {
        assert_eq!(process_load(20_000_000, Duration::from_secs(2), 4), 25.0);
        assert_eq!(process_load(50_000_000, Duration::from_secs(1), 2), 100.0);
        assert_eq!(process_load(1, Duration::ZERO, 2), 0.0);
    }

    #[test]
    fn peak_hours_keep_seven_local_days_and_persist_weighted_samples() {
        let mut nonce = [0u8; 8];
        getrandom::getrandom(&mut nonce).unwrap();
        let path =
            std::env::temp_dir().join(format!("chalz-peaks-{}.json", u64::from_le_bytes(nonce)));
        let mut store = PeakStore::load(Some(path.clone()));
        store.record(700, 23, 100);
        store.record(701, 3, 20);
        store.flush().unwrap();
        store.record(701, 0, 40);
        store.flush().unwrap();
        let mut restored = PeakStore::load(Some(path.clone()));
        let map = restored.record(707, 4, 90);
        assert_eq!(map.slots[0][0], 30.0);
        assert_eq!(map.slots[6][1], 90.0);
        assert_eq!(map.avg_load_pct, 50.0);
        assert_eq!(map.peak_window_label, "Mon 04:00–08:00");
        assert!(!restored.days.contains_key(&700));
        fs::remove_file(path).unwrap();
    }
}
