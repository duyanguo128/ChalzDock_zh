use std::collections::{HashMap, VecDeque};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE,
};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::Globalization::GetLocaleInfoW;
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::{
    GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    TerminateProcess,
};

const HISTORY_CAP: usize = 45;

#[derive(Debug, Clone)]
pub struct ProcessMemoryRow {
    pub name: String,
    pub mem_mb: u64,
    pub pids: Vec<u32>,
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
}

pub struct StatsMonitor {
    hour_format: crate::config::HourFormat,
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    pdh_query: isize,
    pdh_gpu: isize,
    pdh_primed: bool,
    last_gpu_pct: u32,
    cpu_hist: VecDeque<u32>,
    gpu_hist: VecDeque<u32>,
}

impl StatsMonitor {
    pub fn new(hour_format: crate::config::HourFormat) -> Self {
        let mut s = Self {
            hour_format,
            prev_idle: 0,
            prev_kernel: 0,
            prev_user: 0,
            pdh_query: 0,
            pdh_gpu: 0,
            pdh_primed: false,
            last_gpu_pct: 0,
            cpu_hist: VecDeque::with_capacity(HISTORY_CAP),
            gpu_hist: VecDeque::with_capacity(HISTORY_CAP),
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

    pub fn set_hour_format(&mut self, hour_format: crate::config::HourFormat) {
        self.hour_format = hour_format;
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
                let used =
                    mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys) as f64 / (1024.0 * 1024.0 * 1024.0);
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
            clock_text: format_local_clock(self.hour_format.resolve_24h(system_uses_24h())),
            cpu_history: self.cpu_hist.iter().copied().collect(),
            gpu_history: self.gpu_hist.iter().copied().collect(),
        }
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
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID > 4 {
                    if let Ok(h) =
                        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, entry.th32ProcessID)
                    {
                        let mut pmc = PROCESS_MEMORY_COUNTERS {
                            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                            ..Default::default()
                        };
                        if K32GetProcessMemoryInfo(
                            h,
                            &mut pmc,
                            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                        )
                        .as_bool()
                        {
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
                            if !clean.is_empty() && !clean.eq_ignore_ascii_case("Memory Compression")
                            {
                                let (bytes, pids) =
                                    totals.entry(clean).or_insert((0, Vec::new()));
                                *bytes += pmc.WorkingSetSize as u64;
                                pids.push(entry.th32ProcessID);
                            }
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

    let mut rows: Vec<ProcessMemoryRow> = totals
        .into_iter()
        .map(|(name, (bytes, pids))| ProcessMemoryRow {
            name,
            mem_mb: bytes / (1024 * 1024),
            pids,
        })
        .filter(|r| r.mem_mb > 0)
        .collect();

    rows.sort_by(|a, b| b.mem_mb.cmp(&a.mem_mb));
    rows.truncate(limit);
    rows
}

/// Terminates the given process IDs. Returns how many were closed successfully.
/// Skips protected/elevated processes gracefully rather than panicking.
pub fn terminate_processes(pids: &[u32]) -> usize {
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
    let secs = boot_uptime_secs().unwrap_or_else(|| unsafe { GetTickCount64() / 1000 });
    format_uptime_from_secs(secs)
}

fn format_uptime_from_secs(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    // 注意:i18n 中文模板的占位符必须与英文 key 一致({}d/{}h/{}m)。
    // 之前中文写成"已开机 {} 时 {} 分",代码找不到 "{}h"/"{}m" 就原样输出,
    // 于是界面上出现字面的 "{}时{}分"。这里按占位符逐个替换,并对结果做兜底校验。
    let filled = if days > 0 {
        tr!("Up {}d {}h {}m")
            .replace("{}d", &days.to_string())
            .replace("{}h", &hours.to_string())
            .replacen("{}m", &mins.to_string(), 1)
    } else if hours > 0 {
        tr!("Up {}h {}m")
            .replace("{}h", &hours.to_string())
            .replacen("{}m", &mins.to_string(), 1)
    } else {
        tr!("Up 0h {}m").replacen("{}m", &mins.to_string(), 1)
    };
    if filled.contains("{}") {
        // 模板占位符不匹配时直接输出数字,绝不再把 "{}" 暴露给用户。
        if days > 0 {
            format!("{}d {}h {}m", days, hours, mins)
        } else if hours > 0 {
            format!("{}h {}m", hours, mins)
        } else {
            format!("0h {}m", mins)
        }
    } else {
        filled
    }
}

/// Reads the authoritative Windows boot time (`Win32_OperatingSystem.LastBootUpTime`)
/// through WMI. The fallback `GetTickCount64` only measures OS wake/resume time on
/// modern Windows, so it can miss a real reboot or report a short uptime.
fn boot_uptime_secs() -> Option<u64> {
    unsafe { read_boot_time_secs() }
}

/// 系统启动时间(FILETIME,100 纳秒单位)。
///
/// 优先用 `NtQuerySystemInformation(SystemTimeOfDayInformation)` 的 `BootTime`:
/// 它把休眠/睡眠时间算进去,和任务管理器显示的"已开机"一致。
/// 拿不到时退回 `GetTickCount64` 换算。
unsafe fn boot_time_filetime() -> Option<u64> {
    #[link(name = "ntdll")]
    extern "system" {
        fn NtQuerySystemInformation(
            system_information_class: u32,
            system_information: *mut std::ffi::c_void,
            system_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }
    const SYSTEM_TIME_OF_DAY_INFORMATION: u32 = 3;

    #[repr(C)]
    struct SystemTimeOfDay {
        boot_time: i64,
        current_time: i64,
        // 不同 Windows 版本后面字段长度不一样,留足余量,只读前两个字段。
        _reserved: [u64; 6],
    }

    let mut info = SystemTimeOfDay {
        boot_time: 0,
        current_time: 0,
        _reserved: [0; 6],
    };
    let mut returned: u32 = 0;
    let status = NtQuerySystemInformation(
        SYSTEM_TIME_OF_DAY_INFORMATION,
        (&mut info as *mut SystemTimeOfDay).cast(),
        std::mem::size_of::<SystemTimeOfDay>() as u32,
        &mut returned,
    );
    (status == 0 && info.boot_time > 0).then_some(info.boot_time as u64)
}

unsafe fn read_boot_time_secs() -> Option<u64> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTickCount64() -> u64;
        fn GetSystemTimeAsFileTime(lpfiletime: *mut windows::Win32::Foundation::FILETIME);
    }
    let mut now_ft = FILETIME::default();
    GetSystemTimeAsFileTime(&mut now_ft);
    let now_u64 = ft_to_u64(now_ft);
    let boot_u64 = match boot_time_filetime() {
        Some(boot) => boot,
        // 注意单位:GetTickCount64 是毫秒,FILETIME 是 100 纳秒,必须先乘 10000 再相减。
        // 原来直接相减,等于只扣掉了几毫秒,所以"已开机"永远是 0 时 0 分。
        None => now_u64.saturating_sub(GetTickCount64().saturating_mul(10_000)),
    };
    Some(now_u64.saturating_sub(boot_u64) / 10_000_000)
}

/// Whether the OS regional settings use a 24-hour clock.
/// Reads `LOCALE_ITIME`; falls back to 24h if the call fails.
pub fn system_uses_24h() -> bool {
    const LOCALE_USER_DEFAULT: u32 = 0x0400;
    const LOCALE_ITIME: u32 = 0x0000002C;
    let mut buf = [0u16; 8];
    let len = unsafe {
        GetLocaleInfoW(LOCALE_USER_DEFAULT, LOCALE_ITIME, Some(&mut buf))
    };
    if len <= 0 {
        return true;
    }
    let s = String::from_utf16_lossy(&buf[..len as usize]);
    s.trim() == "1"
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptime_never_leaves_literal_placeholders() {
        // 3 小时 59 分:回归用户看到的 "{}时{}分" 问题。
        let s = format_uptime_from_secs(3 * 3600 + 59 * 60);
        assert!(!s.contains("{}"), "uptime leaked placeholder: {s}");
        assert!(s.contains('3') && s.contains('5') && s.contains('9'));

        // 不足 1 小时。
        let s = format_uptime_from_secs(8 * 60);
        assert!(!s.contains("{}"), "uptime leaked placeholder: {s}");
        assert!(s.contains('8'));

        // 带天。
        let s = format_uptime_from_secs(2 * 86400 + 3 * 3600 + 4 * 60);
        assert!(!s.contains("{}"), "uptime leaked placeholder: {s}");
        assert!(s.contains('2') && s.contains('3') && s.contains('4'));
    }
}
