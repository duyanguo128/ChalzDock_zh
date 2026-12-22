use crate::shell::icons::{extract_icon, RawIcon};
use crate::shell::windows::launch_target;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use windows::core::{w, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    REG_BINARY, REG_DWORD, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_OPERATION, PROCESS_VM_READ,
};
use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, SendMessageTimeoutW, SetForegroundWindow, ShowWindow, SMTO_ABORTIFHUNG,
    SMTO_BLOCK, SW_RESTORE,
};

#[derive(Clone)]
pub struct TrayAppItem {
    pub id: String,
    pub name: String,
    pub exe_path: String,
    pub icon_png: Option<Vec<u8>>,
    pub icon_raw: Option<RawIcon>,
}

struct RegCandidate {
    exe_path: String,
    file_name_lower: String,
    tooltip: String,
    snapshot_png: Option<Vec<u8>>,
    is_promoted: bool,
}

const TB_GETBUTTON: u32 = 0x0417;
const TB_BUTTONCOUNT: u32 = 0x0418;
const TBSTATE_HIDDEN: u8 = 0x08;
const MAX_TRAY_TOOLBAR_BUTTONS: usize = 128;
const ICON_STREAMS_HEADER_SIZE: usize = 20;
const ICON_STREAMS_ENTRY_SIZE: usize = 1640;
const ICON_STREAMS_PATH_BYTES: usize = 528;
const ICON_STREAMS_TOOLTIP_OFFSET: usize = 532;
const ICON_STREAMS_TOOLTIP_BYTES: usize = 512;

#[repr(C)]
#[derive(Clone, Copy)]
struct TbButton {
    i_bitmap: i32,
    id_command: i32,
    fs_state: u8,
    fs_style: u8,
    #[cfg(target_pointer_width = "64")]
    b_reserved: [u8; 6],
    #[cfg(target_pointer_width = "32")]
    b_reserved: [u8; 2],
    dw_data: usize,
    i_string: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TrayData {
    hwnd: usize,
    u_id: u32,
    u_callback_message: u32,
    reserved: [u32; 2],
    h_icon: usize,
}

struct ProcessGuard(HANDLE);

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct RemoteAllocGuard<'a> {
    process: &'a ProcessGuard,
    ptr: *mut c_void,
    timed_out: bool,
}

impl RemoteAllocGuard<'_> {
    fn disarm(&mut self) {
        self.timed_out = true;
    }
}

impl Drop for RemoteAllocGuard<'_> {
    fn drop(&mut self) {
        if !self.timed_out && !self.ptr.is_null() {
            unsafe {
                let _ = VirtualFreeEx(self.process.0, self.ptr, 0, MEM_RELEASE);
            }
        }
    }
}

/// Enumerates real running notification-area tray apps.
/// Uses Windows 11 `HKCU\Control Panel\NotifyIconSettings` when present, falling back on
/// Windows 10 to live `ToolbarWindow32` enumeration and then `TrayNotify\IconStreams`.
pub fn enumerate_running_tray_apps() -> Vec<TrayAppItem> {
    let win11_candidates = read_notify_icon_settings();
    if !win11_candidates.is_empty() {
        return candidates_to_tray_apps(win11_candidates);
    }

    let live_win10 = enumerate_win10_toolbar_tray_apps();
    if !live_win10.is_empty() {
        return live_win10;
    }

    let win10_candidates = read_win10_icon_streams();
    if win10_candidates.is_empty() {
        return Vec::new();
    }
    candidates_to_tray_apps(win10_candidates)
}

fn candidates_to_tray_apps(candidates: Vec<RegCandidate>) -> Vec<TrayAppItem> {
    let wanted_names: HashSet<String> = candidates
        .iter()
        .map(|c| c.file_name_lower.clone())
        .collect();
    let running_paths = running_process_paths(&wanted_names);
    if running_paths.is_empty() {
        return Vec::new();
    }

    let mut seen_paths = HashSet::new();
    let mut apps = Vec::new();

    for cand in candidates {
        let lower_path = cand.exe_path.to_ascii_lowercase();
        if !running_paths.contains(&lower_path) {
            continue;
        }
        if !seen_paths.insert(lower_path.clone()) {
            continue;
        }
        let name = if !cand.tooltip.is_empty() {
            cand.tooltip
        } else {
            Path::new(&cand.exe_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("App")
                .to_string()
        };
        let icon_raw = if cand.snapshot_png.is_none() {
            extract_icon(&cand.exe_path, 48)
        } else {
            None
        };
        apps.push(TrayAppItem {
            id: lower_path,
            name,
            exe_path: cand.exe_path,
            icon_png: cand.snapshot_png,
            icon_raw,
        });
    }

    apps.sort_by_key(|a| a.name.to_ascii_lowercase());
    apps
}

/// Focuses an existing window owned by the tray app's process, or launches its executable.
pub fn open_tray_app(exe_path: &str) {
    let target_lower = exe_path.to_ascii_lowercase();

    struct SearchCtx {
        target_lower: String,
        found: HWND,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut SearchCtx);
        if !ctx.found.0.is_null() {
            return BOOL(0);
        }
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return BOOL(1);
        }
        if let Some(path) = query_exe_for_pid(pid) {
            if path.eq_ignore_ascii_case(&ctx.target_lower) {
                ctx.found = hwnd;
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    let mut ctx = SearchCtx {
        target_lower,
        found: HWND::default(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut _ as isize));
        let found_hwnd = ctx.found;
        if !found_hwnd.0.is_null() {
            if IsIconic(found_hwnd).as_bool() {
                let _ = ShowWindow(found_hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(found_hwnd);
            return;
        }
    }

    launch_target(exe_path);
}

/// Force-stops every running process matching `exe_path` (handles multi-process apps like Discord/Spotify).
pub fn force_stop_tray_app(exe_path: &str) -> usize {
    let target_lower = exe_path.to_ascii_lowercase();
    let target_name = Path::new(&target_lower)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    if target_name.is_empty() {
        return 0;
    }

    let mut stopped = 0usize;
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return 0;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID > 4 && entry.th32ProcessID != std::process::id() {
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe_name =
                        String::from_utf16_lossy(&entry.szExeFile[..end]).to_ascii_lowercase();
                    let matches = if exe_name == target_name {
                        query_exe_for_pid(entry.th32ProcessID)
                            .map(|p| p.eq_ignore_ascii_case(&target_lower))
                            .unwrap_or(true)
                    } else {
                        false
                    };
                    if matches {
                        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, entry.th32ProcessID) {
                            if TerminateProcess(h, 1).is_ok() {
                                stopped += 1;
                            }
                            let _ = CloseHandle(h);
                        }
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    stopped
}

fn read_notify_icon_settings() -> Vec<RegCandidate> {
    let mut out = Vec::new();
    let mut folder_cache: HashMap<String, Option<String>> = HashMap::new();

    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Control Panel\NotifyIconSettings"),
            0,
            KEY_READ,
            &mut root,
        )
        .is_err()
        {
            return out;
        }

        let mut idx = 0u32;
        let mut name_buf = [0u16; 256];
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
            let sub_name = &name_buf[..name_len as usize];
            let mut sub_wide = Vec::with_capacity(sub_name.len() + 1);
            sub_wide.extend_from_slice(sub_name);
            sub_wide.push(0);

            let mut sub_key = HKEY::default();
            if RegOpenKeyExW(root, PCWSTR(sub_wide.as_ptr()), 0, KEY_READ, &mut sub_key).is_err() {
                continue;
            }

            if let Some(raw_path) = reg_read_string(sub_key, w!("ExecutablePath")) {
                if let Some(resolved) = resolve_known_folder_path(&raw_path, &mut folder_cache) {
                    let fname = Path::new(&resolved)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if !fname.is_empty() && !is_excluded_tray_exe(&fname) {
                        let raw_tip = reg_read_string(sub_key, w!("InitialTooltip"))
                            .unwrap_or_default();
                        let clean_tip = clean_tray_tooltip(&raw_tip);
                        let is_promoted = reg_read_dword(sub_key, w!("IsPromoted")) == Some(1);
                        let snapshot_png = reg_read_binary(sub_key, w!("IconSnapshot"))
                            .filter(|b| b.len() > 16);

                        out.push(RegCandidate {
                            exe_path: resolved,
                            file_name_lower: fname,
                            tooltip: clean_tip,
                            snapshot_png,
                            is_promoted,
                        });
                    }
                }
            }

            let _ = RegCloseKey(sub_key);
        }

        let _ = RegCloseKey(root);
    }

    out.sort_by_key(|a| std::cmp::Reverse(a.is_promoted));
    out
}

unsafe fn reg_read_string(hkey: HKEY, name: PCWSTR) -> Option<String> {
    let mut ty = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    if RegQueryValueExW(hkey, name, None, Some(&mut ty), None, Some(&mut size)).is_err()
        || ty != REG_SZ
        || size < 2
    {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    if RegQueryValueExW(
        hkey,
        name,
        None,
        Some(&mut ty),
        Some(buf.as_mut_ptr() as *mut u8),
        Some(&mut size),
    )
    .is_err()
    {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

unsafe fn reg_read_dword(hkey: HKEY, name: PCWSTR) -> Option<u32> {
    let mut ty = REG_VALUE_TYPE(0);
    let mut val = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    if RegQueryValueExW(
        hkey,
        name,
        None,
        Some(&mut ty),
        Some(&mut val as *mut u32 as *mut u8),
        Some(&mut size),
    )
    .is_ok()
        && ty == REG_DWORD
    {
        Some(val)
    } else {
        None
    }
}

unsafe fn reg_read_binary(hkey: HKEY, name: PCWSTR) -> Option<Vec<u8>> {
    reg_read_binary_with_limit(hkey, name, 256 * 1024)
}

unsafe fn reg_read_binary_with_limit(
    hkey: HKEY,
    name: PCWSTR,
    max_bytes: u32,
) -> Option<Vec<u8>> {
    let mut ty = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    if RegQueryValueExW(hkey, name, None, Some(&mut ty), None, Some(&mut size)).is_err()
        || ty != REG_BINARY
        || size == 0
        || size > max_bytes
    {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    if RegQueryValueExW(
        hkey,
        name,
        None,
        Some(&mut ty),
        Some(buf.as_mut_ptr()),
        Some(&mut size),
    )
    .is_ok()
    {
        Some(buf)
    } else {
        None
    }
}

fn resolve_known_folder_path(
    raw: &str,
    cache: &mut HashMap<String, Option<String>>,
) -> Option<String> {
    if !raw.starts_with('{') {
        return Some(raw.to_string());
    }
    let end = raw.find('}')?;
    let guid_str = &raw[1..end];
    let rel = raw[end + 1..].trim_start_matches(['\\', '/']);

    let base = cache
        .entry(guid_str.to_ascii_lowercase())
        .or_insert_with(|| {
            let guid = parse_guid(guid_str)?;
            unsafe {
                let pw = SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None).ok()?;
                let s = pw.to_string().ok();
                CoTaskMemFree(Some(pw.0 as *const c_void));
                s
            }
        })
        .clone()?;

    Some(format!("{}\\{}", base.trim_end_matches('\\'), rel))
}

fn parse_guid(s: &str) -> Option<GUID> {
    let clean: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if clean.len() != 32 {
        return None;
    }
    let u = u128::from_str_radix(&clean, 16).ok()?;
    Some(GUID::from_u128(u))
}

fn running_process_paths(wanted_names: &HashSet<String>) -> HashSet<String> {
    let mut paths = HashSet::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return paths;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe_name = String::from_utf16_lossy(&entry.szExeFile[..end]).to_ascii_lowercase();
                if entry.th32ProcessID != 0 && wanted_names.contains(&exe_name) {
                    if let Some(full) = query_exe_for_pid(entry.th32ProcessID) {
                        paths.insert(full.to_ascii_lowercase());
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    paths
}

fn query_exe_for_pid(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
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

fn is_excluded_tray_exe(file_name_lower: &str) -> bool {
    matches!(
        file_name_lower,
        "explorer.exe" | "chalzdock.exe" | "smoked-dock.exe" | "opentaskbar.exe"
    )
}

fn clean_tray_tooltip(raw: &str) -> String {
    let is_strip_char = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '\u{202a}' | '\u{202b}' | '\u{202c}' | '\u{202d}' | '\u{202e}' | '\u{200e}' | '\u{200f}'
            )
    };
    raw.trim_matches(is_strip_char)
        .lines()
        .next()
        .unwrap_or("")
        .trim_matches(is_strip_char)
        .to_string()
}

fn enumerate_win10_toolbar_tray_apps() -> Vec<TrayAppItem> {
    let mut toolbars = Vec::with_capacity(2);
    unsafe {
        if let Some(primary) = find_primary_tray_toolbar() {
            toolbars.push((primary, true));
        }
        if let Some(overflow) = find_overflow_tray_toolbar() {
            toolbars.push((overflow, false));
        }
    }
    if toolbars.is_empty() {
        return Vec::new();
    }

    let mut seen_paths = HashSet::new();
    let mut apps = Vec::new();

    for (toolbar_hwnd, skip_hidden) in toolbars {
        collect_toolbar_tray_apps(toolbar_hwnd, skip_hidden, &mut seen_paths, &mut apps);
    }

    apps.sort_by_key(|a| a.name.to_ascii_lowercase());
    apps
}

unsafe fn find_primary_tray_toolbar() -> Option<HWND> {
    let shell = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
    let tray_notify =
        FindWindowExW(shell, HWND::default(), w!("TrayNotifyWnd"), PCWSTR::null()).ok()?;
    let sys_pager =
        FindWindowExW(tray_notify, HWND::default(), w!("SysPager"), PCWSTR::null()).ok()?;
    FindWindowExW(
        sys_pager,
        HWND::default(),
        w!("ToolbarWindow32"),
        PCWSTR::null(),
    )
    .ok()
}

unsafe fn find_overflow_tray_toolbar() -> Option<HWND> {
    let overflow = FindWindowW(w!("NotifyIconOverflowWindow"), PCWSTR::null()).ok()?;
    FindWindowExW(
        overflow,
        HWND::default(),
        w!("ToolbarWindow32"),
        PCWSTR::null(),
    )
    .ok()
}

fn collect_toolbar_tray_apps(
    toolbar_hwnd: HWND,
    skip_hidden: bool,
    seen_paths: &mut HashSet<String>,
    apps: &mut Vec<TrayAppItem>,
) {
    unsafe {
        let mut explorer_pid = 0u32;
        GetWindowThreadProcessId(toolbar_hwnd, Some(&mut explorer_pid));
        if explorer_pid == 0 {
            return;
        }

        let mut count_raw = 0usize;
        let sent = SendMessageTimeoutW(
            toolbar_hwnd,
            TB_BUTTONCOUNT,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            150,
            Some(&mut count_raw),
        );
        if sent == LRESULT(0) || count_raw == 0 {
            return;
        }
        let count = count_raw.min(MAX_TRAY_TOOLBAR_BUTTONS);

        let Ok(proc_handle) = OpenProcess(
            PROCESS_VM_OPERATION | PROCESS_VM_READ,
            false,
            explorer_pid,
        ) else {
            return;
        };
        let proc_guard = ProcessGuard(proc_handle);

        let remote_ptr = VirtualAllocEx(
            proc_guard.0,
            None,
            std::mem::size_of::<TbButton>(),
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote_ptr.is_null() {
            return;
        }
        let mut remote_guard = RemoteAllocGuard {
            process: &proc_guard,
            ptr: remote_ptr,
            timed_out: false,
        };

        for idx in 0..count {
            let mut get_res = 0usize;
            let ok = SendMessageTimeoutW(
                toolbar_hwnd,
                TB_GETBUTTON,
                WPARAM(idx),
                LPARAM(remote_guard.ptr as isize),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                150,
                Some(&mut get_res),
            );
            if ok == LRESULT(0) || get_res == 0 {
                remote_guard.disarm();
                break;
            }

            let Some(btn) = read_remote_struct::<TbButton>(proc_guard.0, remote_guard.ptr) else {
                continue;
            };
            if skip_hidden && (btn.fs_state & TBSTATE_HIDDEN) != 0 {
                continue;
            }
            if btn.dw_data == 0 {
                continue;
            }

            let Some(tray_data) =
                read_remote_struct::<TrayData>(proc_guard.0, btn.dw_data as *const c_void)
            else {
                continue;
            };
            if tray_data.hwnd == 0 {
                continue;
            }

            let tray_hwnd = HWND(tray_data.hwnd as *mut c_void);
            if !IsWindow(tray_hwnd).as_bool() {
                continue;
            }

            let mut app_pid = 0u32;
            GetWindowThreadProcessId(tray_hwnd, Some(&mut app_pid));
            if app_pid == 0 {
                continue;
            }

            let Some(exe_path) = query_exe_for_pid(app_pid) else {
                continue;
            };
            let fname = Path::new(&exe_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if fname.is_empty() || is_excluded_tray_exe(&fname) {
                continue;
            }

            let lower_path = exe_path.to_ascii_lowercase();
            if !seen_paths.insert(lower_path.clone()) {
                continue;
            }

            let tooltip = if btn.i_string > 0xFFFF {
                read_remote_utf16_string(proc_guard.0, btn.i_string as *const c_void, 256)
                    .map(|s| clean_tray_tooltip(&s))
                    .unwrap_or_default()
            } else {
                String::new()
            };

            let name = if !tooltip.is_empty() {
                tooltip
            } else {
                Path::new(&exe_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("App")
                    .to_string()
            };

            let icon_raw = extract_icon(&exe_path, 48);
            apps.push(TrayAppItem {
                id: lower_path,
                name,
                exe_path,
                icon_png: None,
                icon_raw,
            });
        }
    }
}

unsafe fn read_remote_struct<T: Copy>(process: HANDLE, remote_ptr: *const c_void) -> Option<T> {
    if remote_ptr.is_null() {
        return None;
    }
    let size = std::mem::size_of::<T>();
    let mut buf = vec![0u8; size];
    let mut bytes_read = 0usize;
    if ReadProcessMemory(
        process,
        remote_ptr,
        buf.as_mut_ptr() as *mut c_void,
        size,
        Some(&mut bytes_read),
    )
    .is_err()
        || bytes_read != size
    {
        return None;
    }
    Some(std::ptr::read_unaligned(buf.as_ptr() as *const T))
}

unsafe fn read_remote_utf16_string(
    process: HANDLE,
    remote_ptr: *const c_void,
    max_chars: usize,
) -> Option<String> {
    if remote_ptr.is_null() || max_chars == 0 {
        return None;
    }
    let max_bytes = max_chars.min(256) * 2;
    let mut buf = [0u8; 512];
    let mut bytes_read = 0usize;
    if ReadProcessMemory(
        process,
        remote_ptr,
        buf.as_mut_ptr() as *mut c_void,
        max_bytes,
        Some(&mut bytes_read),
    )
    .is_err()
    {
        bytes_read = 0;
        let fallback_len = max_bytes.min(128);
        if ReadProcessMemory(
            process,
            remote_ptr,
            buf.as_mut_ptr() as *mut c_void,
            fallback_len,
            Some(&mut bytes_read),
        )
        .is_err()
        {
            return None;
        }
    }

    let even_len = (bytes_read & !1).min(buf.len());
    if even_len < 2 {
        return None;
    }
    let mut units = Vec::with_capacity(even_len / 2);
    for chunk in buf[..even_len].as_chunks::<2>().0 {
        let u = u16::from_le_bytes([chunk[0], chunk[1]]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    Some(String::from_utf16_lossy(&units))
}

fn read_win10_icon_streams() -> Vec<RegCandidate> {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\TrayNotify"),
            0,
            KEY_READ,
            &mut key,
        )
        .is_err()
        {
            return Vec::new();
        }
        let data = reg_read_binary_with_limit(key, w!("IconStreams"), 2 * 1024 * 1024);
        let _ = RegCloseKey(key);
        match data {
            Some(bytes) => parse_win10_icon_streams(&bytes),
            None => Vec::new(),
        }
    }
}

fn parse_win10_icon_streams(data: &[u8]) -> Vec<RegCandidate> {
    if data.len() < ICON_STREAMS_HEADER_SIZE + ICON_STREAMS_ENTRY_SIZE {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut folder_cache: HashMap<String, Option<String>> = HashMap::new();

    for entry in data[ICON_STREAMS_HEADER_SIZE..]
        .as_chunks::<ICON_STREAMS_ENTRY_SIZE>()
        .0
    {
        let raw_path = decode_rot13_utf16_bytes(&entry[..ICON_STREAMS_PATH_BYTES]);
        if raw_path.is_empty() {
            continue;
        }
        let Some(resolved) = resolve_known_folder_path(&raw_path, &mut folder_cache) else {
            continue;
        };
        let fname = Path::new(&resolved)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if fname.is_empty() || is_excluded_tray_exe(&fname) {
            continue;
        }

        let raw_tooltip = decode_rot13_utf16_bytes(
            &entry[ICON_STREAMS_TOOLTIP_OFFSET
                ..ICON_STREAMS_TOOLTIP_OFFSET + ICON_STREAMS_TOOLTIP_BYTES],
        );
        let tooltip = clean_tray_tooltip(&raw_tooltip);

        out.push(RegCandidate {
            exe_path: resolved,
            file_name_lower: fname,
            tooltip,
            snapshot_png: None,
            is_promoted: false,
        });
    }

    out
}

fn decode_rot13_utf16_bytes(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.as_chunks::<2>().0 {
        let unit = u16::from_le_bytes([chunk[0], chunk[1]]);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    rot13_decode_utf16(&units)
}

fn rot13_decode_utf16(units: &[u16]) -> String {
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    let decoded: Vec<u16> = units[..end]
        .iter()
        .map(|&c| {
            if (0x0041..=0x005A).contains(&c) {
                0x0041 + ((c - 0x0041 + 13) % 26)
            } else if (0x0061..=0x007A).contains(&c) {
                0x0061 + ((c - 0x0061 + 13) % 26)
            } else {
                c
            }
        })
        .collect();
    String::from_utf16_lossy(&decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rot13_encode_utf16(s: &str) -> Vec<u16> {
        s.encode_utf16()
            .map(|c| {
                if (0x0041..=0x005A).contains(&c) {
                    0x0041 + ((c - 0x0041 + 13) % 26)
                } else if (0x0061..=0x007A).contains(&c) {
                    0x0061 + ((c - 0x0061 + 13) % 26)
                } else {
                    c
                }
            })
            .collect()
    }

    #[test]
    fn rot13_decode_utf16_decodes_windows_paths_and_preserves_digits_and_symbols() {
        let plain = r"C:\Program Files (x86)\App123\My-App_v2.0.exe";
        let mut encoded = rot13_encode_utf16(plain);
        encoded.push(0);
        encoded.push(b'X' as u16);

        let decoded = rot13_decode_utf16(&encoded);
        assert_eq!(decoded, plain);
    }

    #[test]
    fn parse_win10_icon_streams_extracts_entries_and_handles_truncated_buffers() {
        assert!(parse_win10_icon_streams(&[]).is_empty());
        assert!(parse_win10_icon_streams(&[0u8; ICON_STREAMS_HEADER_SIZE + 100]).is_empty());

        let mut buf = vec![0u8; ICON_STREAMS_HEADER_SIZE + ICON_STREAMS_ENTRY_SIZE * 2 + 300];
        let app_path = r"C:\Apps\Discord\Discord.exe";
        let explorer_path = r"C:\Windows\explorer.exe";

        for (entry_idx, (path, tip)) in [
            (app_path, "\u{200e}Discord - 3 unread\nClick to open"),
            (explorer_path, "Windows Explorer"),
        ]
        .iter()
        .enumerate()
        {
            let offset = ICON_STREAMS_HEADER_SIZE + entry_idx * ICON_STREAMS_ENTRY_SIZE;
            let encoded = rot13_encode_utf16(path);
            for (i, unit) in encoded.iter().enumerate() {
                let bytes = unit.to_le_bytes();
                buf[offset + i * 2] = bytes[0];
                buf[offset + i * 2 + 1] = bytes[1];
            }
            let encoded_tip = rot13_encode_utf16(tip);
            for (i, unit) in encoded_tip.iter().enumerate() {
                let bytes = unit.to_le_bytes();
                let tip_off = offset + ICON_STREAMS_TOOLTIP_OFFSET + i * 2;
                buf[tip_off] = bytes[0];
                buf[tip_off + 1] = bytes[1];
            }
        }

        let parsed = parse_win10_icon_streams(&buf);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].exe_path, app_path);
        assert_eq!(parsed[0].file_name_lower, "discord.exe");
        assert_eq!(parsed[0].tooltip, "Discord - 3 unread");
    }

    #[test]
    fn clean_tray_tooltip_strips_bidi_markers_and_takes_first_line() {
        let raw = "  \u{202a}\u{200e}Discord - 3 unread\u{200f}\u{202c}\nClick to open\nMore details ";
        assert_eq!(clean_tray_tooltip(raw), "Discord - 3 unread");
        assert_eq!(clean_tray_tooltip("\u{200e}  \u{202c}"), "");
    }

    #[test]
    fn tbbutton_and_traydata_layouts_match_win64_abi() {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::size_of::<TbButton>(), 32);
            assert_eq!(std::mem::align_of::<TbButton>(), 8);
            assert_eq!(std::mem::offset_of!(TbButton, dw_data), 16);
            assert_eq!(std::mem::offset_of!(TbButton, i_string), 24);

            assert_eq!(std::mem::size_of::<TrayData>(), 32);
            assert_eq!(std::mem::align_of::<TrayData>(), 8);
            assert_eq!(std::mem::offset_of!(TrayData, hwnd), 0);
            assert_eq!(std::mem::offset_of!(TrayData, u_id), 8);
            assert_eq!(std::mem::offset_of!(TrayData, u_callback_message), 12);
        }
    }
}
