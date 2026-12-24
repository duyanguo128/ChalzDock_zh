use crate::shell::icons::{extract_icon, extract_window_icon, RawIcon};
use crate::shell::taskbar::{is_window_cloaked, window_class_name};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::{Interface, BSTR, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HWND, LPARAM, WIN32_ERROR, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::PropertiesSystem::{
    IPropertyStore, SHGetPropertyStoreForWindow, PROPERTYKEY,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellExecuteW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetForegroundWindow, GetWindow, GetWindowLongPtrW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW,
    SetForegroundWindow, ShowWindow, SwitchToThisWindow, GWL_EXSTYLE, GW_OWNER, SW_MINIMIZE,
    SW_RESTORE, SW_SHOWNORMAL, WM_CLOSE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

#[derive(Clone)]
pub struct DockAppItem {
    pub id: String,
    pub name: String,
    pub launch_target: String,
    pub exe_path: String,
    pub package_family: Option<String>,
    pub is_pinned: bool,
    pub is_running: bool,
    pub is_active: bool,
    pub hwnds: Vec<HWND>,
    pub window_titles: Vec<(HWND, String)>,
    pub icon: Option<RawIcon>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PinnedRecord {
    id: String,
    name: String,
    launch_target: String,
    exe_path: String,
    package_family: Option<String>,
}

fn pinned_store_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("ChalzDock")
        .join("pinned.json")
}

fn save_pinned_records_atomic(path: &Path, records: &[PinnedRecord]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(records).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

pub fn save_pinned_apps(pinned: &[DockAppItem]) {
    let _ = try_save_pinned_apps(pinned);
}

pub fn try_save_pinned_apps(pinned: &[DockAppItem]) -> std::io::Result<()> {
    let records: Vec<PinnedRecord> = pinned
        .iter()
        .map(|p| PinnedRecord {
            id: p.id.clone(),
            name: p.name.clone(),
            launch_target: p.launch_target.clone(),
            exe_path: p.exe_path.clone(),
            package_family: p.package_family.clone(),
        })
        .collect();
    save_pinned_records_atomic(&pinned_store_path(), &records)
}

const FAILED_ICON_RETRY_COOLDOWN: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct CachedIcon {
    pub icon: Option<RawIcon>,
    retry_after: Option<Instant>,
}

impl CachedIcon {
    pub fn ready(icon: RawIcon) -> Self {
        Self {
            icon: Some(icon),
            retry_after: None,
        }
    }

    pub fn failed_at(now: Instant) -> Self {
        Self {
            icon: None,
            retry_after: Some(now + FAILED_ICON_RETRY_COOLDOWN),
        }
    }

    fn is_fresh_at(&self, now: Instant) -> bool {
        self.icon.is_some() || self.retry_after.is_some_and(|until| now < until)
    }
}

fn canonical_dock_target(item: &DockAppItem) -> String {
    let raw = if !item.launch_target.trim().is_empty() {
        item.launch_target.trim()
    } else if !item.exe_path.trim().is_empty() && !is_application_frame_host(&item.exe_path) {
        item.exe_path.trim()
    } else {
        ""
    };
    raw.trim_matches('"')
        .trim()
        .replace('/', "\\")
        .to_ascii_lowercase()
}

pub fn dock_pin_id_for(item: &DockAppItem) -> String {
    let target = canonical_dock_target(item);
    if !target.is_empty() {
        format!("pin:target:{target}")
    } else {
        format!("pin:name:{}", item.name.trim().to_ascii_lowercase())
    }
}

pub fn pin_app_in_memory(pinned: &mut Vec<DockAppItem>, item: &DockAppItem) -> bool {
    let target_key = canonical_dock_target(item);
    let pin_id = dock_pin_id_for(item);
    let already_pinned = pinned.iter().any(|p| {
        if p.id.eq_ignore_ascii_case(&pin_id) {
            return true;
        }
        let p_target = canonical_dock_target(p);
        if !target_key.is_empty() && !p_target.is_empty() {
            return p_target == target_key;
        }
        target_key.is_empty()
            && p_target.is_empty()
            && p.name.trim().eq_ignore_ascii_case(item.name.trim())
    });
    if already_pinned {
        return false;
    }
    let mut next = item.clone();
    next.id = pin_id;
    next.is_pinned = true;
    pinned.push(next);
    true
}

pub fn unpin_app_in_memory(pinned: &mut Vec<DockAppItem>, id: &str) -> bool {
    let before = pinned.len();
    pinned.retain(|p| p.id != id);
    pinned.len() != before
}

#[allow(dead_code)]
pub fn pin_app_to_dock(pinned: &mut Vec<DockAppItem>, item: &DockAppItem) {
    if pin_app_in_memory(pinned, item) {
        save_pinned_apps(pinned);
    }
}

#[allow(dead_code)]
pub fn unpin_app_from_dock(pinned: &mut Vec<DockAppItem>, id: &str) {
    if unpin_app_in_memory(pinned, id) {
        save_pinned_apps(pinned);
    }
}

pub fn reorder_pinned_in_memory(pinned: &mut Vec<DockAppItem>, id: &str, to_index: usize) -> bool {
    if pinned.is_empty() {
        return false;
    }
    let Some(from_idx) = pinned.iter().position(|p| p.id == id) else {
        return false;
    };
    let target = to_index.min(pinned.len() - 1);
    if target == from_idx {
        return false;
    }
    let item = pinned.remove(from_idx);
    pinned.insert(target, item);
    true
}

#[allow(dead_code)]
pub fn reorder_pinned_app(pinned: &mut Vec<DockAppItem>, id: &str, to_index: usize) -> bool {
    if !reorder_pinned_in_memory(pinned, id, to_index) {
        return false;
    }
    #[cfg(not(test))]
    save_pinned_apps(pinned);
    true
}

#[derive(Clone)]
pub struct RunningWindow {
    pub hwnd: HWND,
    pub title: String,
    pub exe_path: String,
    pub package_family: Option<String>,
    pub aumid: Option<String>,
    pub is_active: bool,
}

/// Extracts WindowsApps package family prefix (e.g. `SpotifyAB.SpotifyMusic_zpdnekdrzrea0`)
/// so Store apps like Spotify and ChatGPT never duplicate on the dock.
pub fn extract_package_family(path_or_aumid: &str) -> Option<String> {
    let lower = path_or_aumid.to_ascii_lowercase();
    if let Some(pos) = lower.find("windowsapps\\") {
        let rest = &path_or_aumid[pos + "windowsapps\\".len()..];
        let folder = rest.split(['\\', '/']).next().unwrap_or("");
        // Format: Name_Version_Arch_ResourceId_PublisherId -> Name_PublisherId
        let parts: Vec<&str> = folder.split('_').collect();
        if parts.len() >= 2 {
            return Some(format!("{}_{}", parts[0], parts[parts.len() - 1]).to_ascii_lowercase());
        }
    }
    if let Some(pos) = lower.find("appsfolder\\") {
        let rest = &path_or_aumid[pos + "appsfolder\\".len()..];
        if let Some(bang) = rest.find('!') {
            return Some(rest[..bang].to_ascii_lowercase());
        }
    }
    None
}

pub fn load_pinned_apps() -> Vec<DockAppItem> {
    load_pinned_apps_from(&pinned_store_path(), import_taskbar_pins)
}

fn load_pinned_apps_from(
    store: &Path,
    import: impl FnOnce() -> Vec<DockAppItem>,
) -> Vec<DockAppItem> {
    let records = std::fs::read_to_string(store)
        .and_then(|raw| serde_json::from_str::<Vec<PinnedRecord>>(&raw).map_err(io::Error::other));
    match records {
        Ok(records) => records
            .into_iter()
            .map(|record| {
                let icon = extract_icon(&record.launch_target, 64).or_else(|| {
                    (!record.exe_path.is_empty())
                        .then(|| extract_icon(&record.exe_path, 64))
                        .flatten()
                });
                DockAppItem {
                    id: record.id,
                    name: record.name,
                    launch_target: record.launch_target,
                    exe_path: record.exe_path,
                    package_family: record.package_family,
                    is_pinned: true,
                    is_running: false,
                    is_active: false,
                    hwnds: Vec::new(),
                    window_titles: Vec::new(),
                    icon,
                }
            })
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => import(),
        Err(error) => {
            eprintln!("Could not load pinned apps: {error}");
            Vec::new()
        }
    }
}

fn import_taskbar_pins() -> Vec<DockAppItem> {
    let pinned_dir = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Microsoft")
        .join("Internet Explorer")
        .join("Quick Launch")
        .join("User Pinned")
        .join("TaskBar");

    // Preferred curated display order matching your OpenTaskbar dock
    let preferred_order = [
        "brave",
        "file explorer",
        "antigravity",
        "chatgpt",
        "zeron",
        "cursor",
        "visual studio code",
        "terminal",
        "discord",
        "spotify",
    ];

    let mut items = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&pinned_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("lnk"))
                != Some(true)
            {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("App")
                .to_string();
            let path_str = path.to_string_lossy().to_string();
            let resolved = resolve_lnk_target(&path).unwrap_or_default();
            let family = extract_package_family(&resolved)
                .or_else(|| infer_known_family(&name));
            let icon = extract_icon(&path_str, 64)
                .or_else(|| if !resolved.is_empty() { extract_icon(&resolved, 64) } else { None });
            items.push(DockAppItem {
                id: format!("pin:{}", name.to_ascii_lowercase()),
                name,
                launch_target: path_str,
                exe_path: resolved.to_ascii_lowercase(),
                package_family: family,
                is_pinned: true,
                is_running: false,
                is_active: false,
                hwnds: Vec::new(),
                window_titles: Vec::new(),
                icon,
            });
        }
    }

    items.sort_by_key(|item| {
        let lower = item.name.to_ascii_lowercase();
        preferred_order
            .iter()
            .position(|k| lower.contains(k))
            .unwrap_or(99)
    });
    if !items.is_empty() {
        save_pinned_apps(&items);
    }
    items
}

fn infer_known_family(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    if lower.contains("spotify") {
        Some("spotifyab.spotifymusic_zpdnekdrzrea0".to_string())
    } else if lower.contains("chatgpt") || lower.contains("codex") {
        Some("openai.codex_2p2nqsd0c76g0".to_string())
    } else if lower.contains("terminal") {
        Some("microsoft.windowsterminal_8wekyb3d8bbwe".to_string())
    } else {
        None
    }
}

pub(crate) fn resolve_lnk_target_path(path: &Path) -> Option<String> {
    let _com = ComStaGuard::enter();
    resolve_lnk_target(path)
}

fn resolve_lnk_target(path: &Path) -> Option<String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let pf: IPersistFile = link.cast().ok()?;
        let wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        pf.Load(windows::core::PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
        let mut buf = [0u16; 520];
        let _ = link.GetPath(&mut buf, std::ptr::null_mut(), 0);
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        if len > 0 {
            Some(String::from_utf16_lossy(&buf[..len]))
        } else {
            None
        }
    }
}

pub fn enumerate_running_windows() -> Vec<RunningWindow> {
    struct Ctx {
        own_pid: u32,
        fg: HWND,
        out: Vec<RunningWindow>,
    }
    unsafe extern "system" fn proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        if !IsWindowVisible(hwnd).as_bool() || is_window_cloaked(hwnd) {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == ctx.own_pid {
            return BOOL(1);
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let app = (ex & WS_EX_APPWINDOW.0) != 0;
        let no_act = (ex & WS_EX_NOACTIVATE.0) != 0;
        let tool = (ex & WS_EX_TOOLWINDOW.0) != 0;
        let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
        let eligible = if owner.0.is_null() {
            (!no_act || app) && !tool
        } else {
            app
        };
        if !eligible {
            return BOOL(1);
        }
        let cls = window_class_name(hwnd);
        if matches!(
            cls.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "ApplicationFrameWindow"
        ) {
            // Allow ApplicationFrameWindow only if titled (real UWP window)
            if cls != "ApplicationFrameWindow" {
                return BOOL(1);
            }
        }
        let mut title_buf = [0u16; 256];
        let tlen = GetWindowTextW(hwnd, &mut title_buf);
        if tlen <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&title_buf[..tlen as usize]);
        let Some((exe_path, aumid)) = window_identity(hwnd, pid, &cls) else {
            return BOOL(1);
        };
        let family = aumid
            .as_deref()
            .and_then(|id| id.split_once('!'))
            .map(|(family, _)| family.to_ascii_lowercase())
            .or_else(|| extract_package_family(&exe_path));
        ctx.out.push(RunningWindow {
            hwnd,
            title,
            exe_path: exe_path.to_ascii_lowercase(),
            package_family: family,
            aumid,
            is_active: hwnd == ctx.fg,
        });
        BOOL(1)
    }

    let mut ctx = Ctx {
        own_pid: std::process::id(),
        fg: unsafe { GetForegroundWindow() },
        out: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(proc), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.out
}

pub(crate) fn is_application_frame_host(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|f| f.eq_ignore_ascii_case("applicationframehost.exe"))
}

fn query_process_image_path(handle: HANDLE) -> Option<String> {
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok();
    (ok && len > 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
}

fn find_hosted_uwp_child(frame_hwnd: HWND, frame_pid: u32) -> Option<(HWND, u32)> {
    struct ChildCtx {
        frame_pid: u32,
        core_window: Option<(HWND, u32)>,
        fallback: Option<(HWND, u32)>,
    }
    unsafe extern "system" fn child_proc(child: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut ChildCtx);
        let mut child_pid = 0u32;
        GetWindowThreadProcessId(child, Some(&mut child_pid));
        if child_pid == 0 || child_pid == ctx.frame_pid {
            return BOOL(1);
        }
        let cls = window_class_name(child);
        if cls == "Windows.UI.Core.CoreWindow" {
            ctx.core_window = Some((child, child_pid));
            return BOOL(0);
        }
        if ctx.fallback.is_none() {
            ctx.fallback = Some((child, child_pid));
        }
        BOOL(1)
    }

    let mut ctx = ChildCtx {
        frame_pid,
        core_window: None,
        fallback: None,
    };
    unsafe {
        let _ = EnumChildWindows(frame_hwnd, Some(child_proc), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.core_window.or(ctx.fallback)
}

fn window_identity(hwnd: HWND, pid: u32, window_class: &str) -> Option<(String, Option<String>)> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let exe = query_process_image_path(handle);
        let frame_aumid = window_aumid(hwnd);

        let identity = exe.map(|exe| {
            if window_class == "ApplicationFrameWindow" || is_application_frame_host(&exe) {
                if let Some((child_hwnd, child_pid)) = find_hosted_uwp_child(hwnd, pid) {
                    let child_aumid = window_aumid(child_hwnd);
                    if let Ok(child_handle) =
                        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, child_pid)
                    {
                        let child_exe = query_process_image_path(child_handle);
                        let child_proc_aumid = process_aumid(child_handle);
                        let _ = CloseHandle(child_handle);
                        let resolved_exe = child_exe.unwrap_or(exe);
                        let resolved_aumid = frame_aumid.or(child_aumid).or(child_proc_aumid);
                        return (resolved_exe, resolved_aumid);
                    }
                    return (exe, frame_aumid.or(child_aumid));
                }
                return (exe, frame_aumid);
            }

            let aumid = frame_aumid.or_else(|| process_aumid(handle));
            (exe, aumid)
        });
        let _ = CloseHandle(handle);
        identity
    }
}

fn window_aumid(hwnd: HWND) -> Option<String> {
    // PKEY_AppUserModel_ID.
    const APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
        pid: 5,
    };
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let value = store.GetValue(&APP_USER_MODEL_ID).ok()?;
        let id = BSTR::try_from(&value).ok()?.to_string();
        (!id.is_empty()).then_some(id)
    }
}

fn process_aumid(handle: HANDLE) -> Option<String> {
    // The Windows crate exposes this API under a feature outside this module's scope.
    #[link(name = "kernel32")]
    extern "system" {
        fn GetApplicationUserModelId(
            process: HANDLE,
            length: *mut u32,
            aumid: PWSTR,
        ) -> WIN32_ERROR;
    }

    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let status = unsafe { GetApplicationUserModelId(handle, &mut len, PWSTR(buf.as_mut_ptr())) };
    if status.is_err() {
        return None;
    }
    let end = buf.iter().position(|&unit| unit == 0).unwrap_or(buf.len());
    (end > 0).then(|| String::from_utf16_lossy(&buf[..end]))
}

pub(crate) fn apps_folder_id(target: &str) -> Option<&str> {
    let (prefix, id) = target.split_once(['\\', '/'])?;
    prefix.eq_ignore_ascii_case("shell:AppsFolder").then_some(id)
}

fn running_window_launch_target(win: &RunningWindow) -> String {
    if let Some(aumid) = win.aumid.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return format!("shell:AppsFolder\\{aumid}");
    }
    win.exe_path.clone()
}

fn running_window_icon_cache_key(win: &RunningWindow) -> String {
    if let Some(aumid) = win.aumid.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return format!("shell:AppsFolder\\{}", aumid.to_ascii_lowercase());
    }
    if let Some(family) = win
        .package_family
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return format!("family:{}", family.to_ascii_lowercase());
    }
    if is_application_frame_host(&win.exe_path) {
        let title_key = win.title.trim().to_ascii_lowercase();
        if !title_key.is_empty() {
            return format!("frame:{title_key}");
        }
        return format!("frame-hwnd:{:x}", win.hwnd.0 as usize);
    }
    win.exe_path.to_ascii_lowercase()
}

fn running_window_group_key(win: &RunningWindow) -> String {
    if let Some(id) = win.aumid.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return format!("aumid:{}", id.to_ascii_lowercase());
    }
    if let Some(family) = win
        .package_family
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return family.to_ascii_lowercase();
    }
    if is_application_frame_host(&win.exe_path) {
        let title_key = win.title.trim().to_ascii_lowercase();
        if !title_key.is_empty() {
            return format!("frame:{title_key}");
        }
        return format!("frame-hwnd:{:x}", win.hwnd.0 as usize);
    }
    win.exe_path.clone()
}

fn extract_running_window_icon(win: &RunningWindow, launch_target: &str) -> Option<RawIcon> {
    if win.aumid.as_deref().map(str::trim).is_some_and(|s| !s.is_empty()) {
        if let Some(icon) = extract_icon(launch_target, 64) {
            return Some(icon);
        }
    }
    if !win.exe_path.is_empty() && !is_application_frame_host(&win.exe_path) {
        if let Some(icon) = extract_icon(&win.exe_path, 64) {
            return Some(icon);
        }
    }
    if let Some(icon) = extract_window_icon(win.hwnd) {
        return Some(icon);
    }
    if !win.exe_path.is_empty() {
        return extract_icon(&win.exe_path, 64);
    }
    None
}

fn matching_pin_index(
    pinned: &[DockAppItem],
    window: &RunningWindow,
    win_file: &str,
) -> Option<usize> {
    let window_is_frame_host = is_application_frame_host(&window.exe_path)
        || win_file.eq_ignore_ascii_case("applicationframehost.exe");
    let mut best_score = 0;
    let mut best_index = None;
    for (index, pin) in pinned.iter().enumerate() {
        // Keep ties at the strongest identity level unassigned.
        let score = if let (Some(pin_id), Some(window_id)) =
            (apps_folder_id(&pin.launch_target), &window.aumid)
        {
            if !pin_id.eq_ignore_ascii_case(window_id) {
                continue;
            }
            5
        } else {
            let pin_is_frame_host = is_application_frame_host(&pin.exe_path);
            let exe = !window.exe_path.is_empty()
                && !window_is_frame_host
                && !pin_is_frame_host
                && pin.exe_path.eq_ignore_ascii_case(&window.exe_path);
            let family = pin
                .package_family
                .as_deref()
                .zip(window.package_family.as_deref())
                .is_some_and(|(pin, window)| pin.eq_ignore_ascii_case(window));
            match (exe, family) {
                (true, true) => 4,
                (true, false) => 3,
                (false, true) => 2,
                (false, false)
                    if !window_is_frame_host
                        && !pin_is_frame_host
                        && matches_running_app_fallback(pin, win_file) =>
                {
                    1
                }
                (false, false) => continue,
            }
        };
        match score.cmp(&best_score) {
            std::cmp::Ordering::Greater => {
                best_score = score;
                best_index = Some(index);
            }
            std::cmp::Ordering::Equal => best_index = None,
            std::cmp::Ordering::Less => {}
        }
    }
    best_index
}

fn matches_running_app_fallback(pin: &DockAppItem, win_file: &str) -> bool {
    if win_file.is_empty()
        || win_file.eq_ignore_ascii_case("applicationframehost.exe")
        || is_application_frame_host(&pin.exe_path)
    {
        return false;
    }
    let pin_file = Path::new(&pin.exe_path)
        .file_name()
        .and_then(|s| s.to_str());
    let name = pin.name.to_ascii_lowercase();
    pin_file.is_some_and(|file| file.eq_ignore_ascii_case(win_file))
        || (name.contains("discord") && win_file == "discord.exe")
        || (name.contains("spotify") && win_file.starts_with("spotify"))
        || (name.contains("file explorer") && win_file == "explorer.exe")
        || (name.contains("terminal") && win_file == "windowsterminal.exe")
        || (name.contains("chatgpt") && win_file == "chatgpt.exe")
}

fn get_or_extract_cached_icon<F>(
    icon_cache: &mut HashMap<String, CachedIcon>,
    cache_key: String,
    now: Instant,
    extract: F,
) -> Option<RawIcon>
where
    F: FnOnce() -> Option<RawIcon>,
{
    if let Some(entry) = icon_cache.get(&cache_key) {
        if entry.is_fresh_at(now) {
            return entry.icon.clone();
        }
    }
    let next = match extract() {
        Some(raw) => CachedIcon::ready(raw),
        None => CachedIcon::failed_at(now),
    };
    let out = next.icon.clone();
    icon_cache.insert(cache_key, next);
    out
}

/// Assigns running windows to uniquely matching pins and appends unmatched running apps.
pub fn merge_dock_items(
    pinned: &[DockAppItem],
    running: &[RunningWindow],
    icon_cache: &mut HashMap<String, CachedIcon>,
) -> Vec<DockAppItem> {
    let mut items: Vec<DockAppItem> = pinned.to_vec();
    for item in &mut items {
        item.is_running = false;
        item.is_active = false;
        item.hwnds.clear();
        item.window_titles.clear();
    }

    let mut unpinned: HashMap<String, DockAppItem> = HashMap::new();
    let mut unpinned_order: Vec<String> = Vec::new();

    for win in running {
        let win_file = Path::new(&win.exe_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        // Skip background helper hosts
        if matches!(
            win_file.as_str(),
            "textinputhost.exe" | "searchhost.exe" | "startmenuexperiencehost.exe" | "shellexperiencehost.exe"
        ) {
            continue;
        }

        if let Some(index) = matching_pin_index(&items, win, &win_file) {
            let pin = &mut items[index];
            pin.is_running = true;
            if win.is_active {
                pin.is_active = true;
            }
            pin.hwnds.push(win.hwnd);
            pin.window_titles.push((win.hwnd, win.title.clone()));
        } else {
            let key = running_window_group_key(win);
            if let Some(existing) = unpinned.get_mut(&key) {
                if win.is_active {
                    existing.is_active = true;
                }
                existing.hwnds.push(win.hwnd);
                existing.window_titles.push((win.hwnd, win.title.clone()));
            } else {
                let launch_target = running_window_launch_target(win);
                let cache_key = running_window_icon_cache_key(win);
                let icon = get_or_extract_cached_icon(icon_cache, cache_key, Instant::now(), || {
                    extract_running_window_icon(win, &launch_target)
                });
                let raw_stem = Path::new(&win.exe_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&win.title);
                let app_name = friendly_window_name(raw_stem, &win.title);
                unpinned_order.push(key.clone());
                unpinned.insert(
                    key.clone(),
                    DockAppItem {
                        id: format!("run:{}", key),
                        name: app_name,
                        launch_target,
                        exe_path: win.exe_path.clone(),
                        package_family: win.package_family.clone(),
                        is_pinned: false,
                        is_running: true,
                        is_active: win.is_active,
                        hwnds: vec![win.hwnd],
                        window_titles: vec![(win.hwnd, win.title.clone())],
                        icon,
                    },
                );
            }
        }
    }

    for k in unpinned_order {
        if let Some(item) = unpinned.remove(&k) {
            items.push(item);
        }
    }
    items
}

fn friendly_window_name(stem: &str, title: &str) -> String {
    match stem.to_ascii_lowercase().as_str() {
        "applicationframehost" => {
            let cleaned = title.trim();
            if cleaned.is_empty() {
                "App".to_string()
            } else {
                cleaned.to_string()
            }
        }
        "systemsettings" => "Settings".to_string(),
        "microsoft.media.player" => "Media Player".to_string(),
        "taskmgr" => "Task Manager".to_string(),
        "perfmon" => "Resource Monitor".to_string(),
        "notepad" => "Notepad".to_string(),
        "mspaint" => "Paint".to_string(),
        "calc" | "calculatorapp" => "Calculator".to_string(),
        "explorer" => "File Explorer".to_string(),
        "windowsterminal" => "Terminal".to_string(),
        "snippingtool" => "Snipping Tool".to_string(),
        "chrome" => "Google Chrome".to_string(),
        "msedge" => "Microsoft Edge".to_string(),
        "" => title.trim().to_string(),
        _ => {
            let mut chars = stem.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => title.trim().to_string(),
            }
        }
    }
}

pub fn activate_or_launch(item: &DockAppItem) {
    if let Some(&hwnd) = item.hwnds.first() {
        unsafe {
            let was_iconic = IsIconic(hwnd).as_bool();
            if item.is_active && !was_iconic {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
                return;
            }
            // SwitchToThisWindow reliably un-minimizes and activates across shell/non-activating dock clicks
            SwitchToThisWindow(hwnd, true);
            if was_iconic {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);

            // If UIPI blocked restoring or foregrounding an elevated single-instance window (e.g. Task Manager),
            // re-invoking its executable through Shell wakes & brings the existing elevated window cleanly to front.
            let is_single_instance_tool = item.exe_path.ends_with("taskmgr.exe")
                || item.exe_path.ends_with("perfmon.exe");
            let still_iconic = was_iconic && IsIconic(hwnd).as_bool();
            let uipi_blocked_fg = is_single_instance_tool && GetForegroundWindow() != hwnd;
            if (still_iconic || uipi_blocked_fg) && !item.launch_target.is_empty() {
                launch_target(&item.launch_target);
            }
        }
        return;
    }
    launch_target(&item.launch_target);
}

pub fn focus_window(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let was_iconic = IsIconic(hwnd).as_bool();
        SwitchToThisWindow(hwnd, true);
        if was_iconic {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn close_app_windows(item: &DockAppItem) {
    unsafe {
        for &hwnd in &item.hwnds {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn launch_target(target: &str) {
    if target.is_empty() {
        return;
    }
    let _ = Command::new("cmd")
        .args(["/c", "start", "", target])
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .spawn();
}

/// Resolved elevation launch descriptor preserving shortcut arguments and working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationTarget {
    pub file: PathBuf,
    pub arguments: Option<String>,
    pub working_dir: Option<PathBuf>,
}

struct ComStaGuard(bool);

impl ComStaGuard {
    fn enter() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LnkLaunchInfo {
    target_path: PathBuf,
    arguments: Option<String>,
    working_dir: Option<PathBuf>,
}

fn resolve_lnk_launch_info(path: &Path) -> Option<LnkLaunchInfo> {
    let _com = ComStaGuard::enter();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let pf: IPersistFile = link.cast().ok()?;
        let wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        pf.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;

        let mut path_buf = [0u16; 1024];
        link.GetPath(&mut path_buf, std::ptr::null_mut(), 0).ok()?;
        let path_len = path_buf.iter().position(|&c| c == 0).unwrap_or(0);
        if path_len == 0 {
            return None;
        }
        let target_str = String::from_utf16_lossy(&path_buf[..path_len]);
        let target_path = PathBuf::from(target_str.trim());
        if !target_path.is_absolute() {
            return None;
        }

        let mut args_buf = [0u16; 2048];
        let arguments = if link.GetArguments(&mut args_buf).is_ok() {
            let len = args_buf.iter().position(|&c| c == 0).unwrap_or(0);
            let s = String::from_utf16_lossy(&args_buf[..len]);
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        } else {
            None
        };

        let mut dir_buf = [0u16; 1024];
        let working_dir = if link.GetWorkingDirectory(&mut dir_buf).is_ok() {
            let len = dir_buf.iter().position(|&c| c == 0).unwrap_or(0);
            let s = String::from_utf16_lossy(&dir_buf[..len]);
            let trimmed = s.trim();
            let dir = PathBuf::from(trimmed);
            (!trimmed.is_empty() && dir.is_absolute() && dir.is_dir()).then_some(dir)
        } else {
            None
        };

        Some(LnkLaunchInfo {
            target_path,
            arguments,
            working_dir,
        })
    }
}

fn is_lnk_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
}

fn parse_absolute_existing_non_store_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("shell:")
        || lower.starts_with("ms-")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
    {
        return None;
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() && !is_windows_apps_path(&path) && path.exists() {
        Some(path)
    } else {
        None
    }
}

/// Returns true when a path resides inside the ACL-protected WindowsApps Store directory.
pub fn is_windows_apps_path(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    lower.contains(r"\windowsapps\")
}

/// Resolves a real on-disk file path to reveal in Explorer (`/select`) for a Dock item.
/// Separate from elevation: reveals the on-disk executable or shortcut target while rejecting
/// Store/UWP/URI targets and `WindowsApps` paths.
pub fn resolve_reveal_file_path(item: &DockAppItem) -> Option<PathBuf> {
    if item.package_family.is_some() {
        return None;
    }
    if let Some(exe) = parse_absolute_existing_non_store_path(&item.exe_path) {
        if exe.is_file() {
            return Some(exe);
        }
    }
    if let Some(target) = parse_absolute_existing_non_store_path(&item.launch_target) {
        if is_lnk_path(&target) {
            if let Some(info) = resolve_lnk_launch_info(&target) {
                if is_windows_apps_path(&info.target_path) {
                    return None;
                }
                if info.target_path.exists() {
                    return Some(info.target_path);
                }
            }
            return target.is_file().then_some(target);
        }
        return Some(target);
    }
    None
}

/// Returns true when `path` is a direct on-disk executable file that can safely be elevated
/// with Windows `"runas"`. Shortcuts (`.lnk`) must first be resolved via [`resolve_elevation_target`]
/// so target validity, arguments, and working directory are verified and preserved.
pub fn can_elevate_path(path: &Path) -> bool {
    if is_windows_apps_path(path) || !path.is_file() {
        return false;
    }
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("exe" | "bat" | "cmd" | "msc" | "msi")
    )
}

/// Resolves a verified elevation target for "Run as Administrator".
/// Prefers `launch_target` over `exe_path` so `.lnk` shortcuts (e.g. Electron/Discord
/// `Update.exe --processStart Discord.exe`) keep their arguments and working directory.
/// Returns `None` for Store/UWP/URI items, shortcuts pointing to unsupported/Store targets,
/// or non-executable files.
pub fn resolve_elevation_target(item: &DockAppItem) -> Option<ElevationTarget> {
    if item.package_family.is_some() {
        return None;
    }

    let raw_launch = item.launch_target.trim();
    if !raw_launch.is_empty() {
        let path = parse_absolute_existing_non_store_path(raw_launch)?;
        if is_lnk_path(&path) {
            let info = resolve_lnk_launch_info(&path)?;
            if !can_elevate_path(&info.target_path) {
                return None;
            }
            return Some(ElevationTarget {
                file: info.target_path,
                arguments: info.arguments,
                working_dir: info.working_dir,
            });
        }
        if !can_elevate_path(&path) {
            return None;
        }
        return Some(ElevationTarget {
            file: path,
            arguments: None,
            working_dir: None,
        });
    }

    let exe = parse_absolute_existing_non_store_path(&item.exe_path)?;
    if !can_elevate_path(&exe) {
        return None;
    }
    Some(ElevationTarget {
        file: exe,
        arguments: None,
        working_dir: None,
    })
}

/// Opens Windows File Explorer with the given file highlighted (`/select`).
pub fn open_file_location(path: &Path) -> bool {
    if !path.exists() {
        return false;
    }
    let s = path.to_string_lossy();
    if s.contains('"') || s.contains('\0') || s.contains('\n') || s.contains('\r') {
        return false;
    }
    Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{s}\""))
        .spawn()
        .is_ok()
}

/// Launches a verified desktop target with Windows native UAC elevation (`runas`),
/// preserving shortcut arguments and working directory with a single invocation (no retry).
pub fn run_as_administrator(target: &ElevationTarget) -> bool {
    if !can_elevate_path(&target.file) {
        return false;
    }
    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = target
        .file
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let params_buf: Option<Vec<u16>> = target.arguments.as_deref().map(|args| {
        args.encode_utf16().chain(std::iter::once(0)).collect()
    });
    let dir_buf: Option<Vec<u16>> = target
        .working_dir
        .as_deref()
        .filter(|d| d.is_dir())
        .map(|d| {
            d.as_os_str()
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect()
        });
    let params = params_buf
        .as_ref()
        .map_or(PCWSTR::null(), |b| PCWSTR(b.as_ptr()));
    let dir = dir_buf
        .as_ref()
        .map_or(PCWSTR::null(), |b| PCWSTR(b.as_ptr()));
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            params,
            dir,
            SW_SHOWNORMAL,
        )
    };
    (res.0 as isize) > 32
}

use std::os::windows::process::CommandExt;

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_lnk(
        lnk_path: &Path,
        target: &Path,
        args: Option<&str>,
        working_dir: Option<&Path>,
    ) {
        let _com = ComStaGuard::enter();
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let target_w: Vec<u16> = target
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            link.SetPath(PCWSTR(target_w.as_ptr())).unwrap();
            if let Some(a) = args {
                let args_w: Vec<u16> = a.encode_utf16().chain(std::iter::once(0)).collect();
                link.SetArguments(PCWSTR(args_w.as_ptr())).unwrap();
            }
            if let Some(d) = working_dir {
                let dir_w: Vec<u16> = d
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr())).unwrap();
            }
            let pf: IPersistFile = link.cast().unwrap();
            let lnk_w: Vec<u16> = lnk_path
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            pf.Save(PCWSTR(lnk_w.as_ptr()), true).unwrap();
        }
    }

    fn make_test_item(launch_target: String, exe_path: String, pkg: Option<String>) -> DockAppItem {
        DockAppItem {
            id: "test:app".into(),
            name: "Discord".into(),
            launch_target,
            exe_path,
            package_family: pkg,
            is_pinned: true,
            is_running: true,
            is_active: false,
            hwnds: Vec::new(),
            window_titles: Vec::new(),
            icon: None,
        }
    }

    #[test]
    fn elevation_prefers_lnk_preserving_args_and_workdir_and_separates_reveal() {
        let root = std::env::temp_dir().join(format!(
            "chalzdock_elev_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let work_dir = root.join("app-1.0");
        std::fs::create_dir_all(&work_dir).unwrap();

        let update_exe = root.join("Update.exe");
        std::fs::write(&update_exe, b"MZ").unwrap();
        let discord_lnk = root.join("Discord.lnk");
        create_test_lnk(
            &discord_lnk,
            &update_exe,
            Some("--processStart Discord.exe"),
            Some(&work_dir),
        );

        let item = make_test_item(
            discord_lnk.to_string_lossy().to_string(),
            update_exe.to_string_lossy().to_string(),
            None,
        );

        let elev = resolve_elevation_target(&item).expect("valid .lnk should resolve elevation");
        assert_eq!(
            std::fs::canonicalize(&elev.file).unwrap(),
            std::fs::canonicalize(&update_exe).unwrap()
        );
        assert_eq!(elev.arguments.as_deref(), Some("--processStart Discord.exe"));
        assert_eq!(
            elev.working_dir
                .as_ref()
                .map(|d| std::fs::canonicalize(d).unwrap()),
            Some(std::fs::canonicalize(&work_dir).unwrap())
        );

        let reveal = resolve_reveal_file_path(&item).expect("reveal should resolve on-disk exe");
        assert_eq!(reveal, update_exe);

        // Unsupported shortcut target (.txt) disables elevation while reveal remains available
        let readme = root.join("readme.txt");
        std::fs::write(&readme, b"hello").unwrap();
        let bad_lnk = root.join("Readme.lnk");
        create_test_lnk(&bad_lnk, &readme, None, None);
        let bad_item = make_test_item(
            bad_lnk.to_string_lossy().to_string(),
            update_exe.to_string_lossy().to_string(),
            None,
        );
        assert_eq!(resolve_elevation_target(&bad_item), None);
        assert_eq!(resolve_reveal_file_path(&bad_item), Some(update_exe.clone()));

        // Store / UWP & shell:AppsFolder items disable both reveal and elevation
        let store_item = make_test_item(
            r"shell:AppsFolder\SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify".into(),
            update_exe.to_string_lossy().to_string(),
            Some("spotifyab.spotifymusic_zpdnekdrzrea0".into()),
        );
        assert_eq!(resolve_elevation_target(&store_item), None);
        assert_eq!(resolve_reveal_file_path(&store_item), None);

        let uri_item = make_test_item(
            r"shell:AppsFolder\SomeApp!App".into(),
            update_exe.to_string_lossy().to_string(),
            None,
        );
        assert_eq!(resolve_elevation_target(&uri_item), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extracts_store_package_family_for_spotify_and_chatgpt() {
        let p = r"C:\Program Files\WindowsApps\SpotifyAB.SpotifyMusic_1.2.80.1_x64__zpdnekdrzrea0\Spotify.exe";
        assert_eq!(
            extract_package_family(p).as_deref(),
            Some("spotifyab.spotifymusic_zpdnekdrzrea0")
        );
        let c = r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1120.6357.0_x64__2p2nqsd0c76g0\app\ChatGPT.exe";
        assert_eq!(
            extract_package_family(c).as_deref(),
            Some("openai.codex_2p2nqsd0c76g0")
        );
    }

    fn dummy_pinned(id: &str) -> DockAppItem {
        DockAppItem {
            id: id.to_string(),
            name: id.to_string(),
            launch_target: String::new(),
            exe_path: String::new(),
            package_family: None,
            is_pinned: true,
            is_running: false,
            is_active: false,
            hwnds: Vec::new(),
            window_titles: Vec::new(),
            icon: None,
        }
    }

    fn test_window(exe: &str, family: Option<&str>, aumid: Option<&str>) -> RunningWindow {
        RunningWindow {
            hwnd: HWND::default(),
            title: "Test window".into(),
            exe_path: exe.into(),
            package_family: family.map(str::to_owned),
            aumid: aumid.map(str::to_owned),
            is_active: true,
        }
    }

    #[test]
    fn windows_with_a_shared_executable_get_a_separate_running_item() {
        let exe = r"C:\PowerShell\pwsh.exe";
        let mut first = dummy_pinned("pin:profile-a");
        first.exe_path = exe.into();
        let mut second = dummy_pinned("pin:profile-b");
        second.exe_path = exe.to_ascii_lowercase();
        let window = test_window(exe, None, None);
        let mut cache = HashMap::from([(exe.to_ascii_lowercase(), CachedIcon::failed_at(Instant::now()))]);

        let items = merge_dock_items(&[first, second], &[window], &mut cache);

        assert_eq!(items.len(), 3);
        assert!(items[..2].iter().all(|item| item.hwnds.is_empty()));
        assert!(!items[2].is_pinned);
        assert!(items[2].is_running);
    }

    #[test]
    fn exact_aumid_or_executable_disambiguates_pins_in_the_same_package() {
        let family = "Microsoft.Xbox_example";
        let exe = r"C:\Xbox\xbox.exe";
        let mut first = dummy_pinned("pin:xbox-home");
        first.launch_target = format!("shell:AppsFolder\\{family}!Home");
        first.package_family = Some(family.into());
        first.exe_path = exe.into();
        let mut second = dummy_pinned("pin:xbox-companion");
        second.launch_target = format!("shell:AppsFolder\\{family}!Companion");
        second.package_family = Some(family.into());
        let pins = [first, second];

        let identified = test_window(exe, Some(family), Some("microsoft.xbox_example!companion"));
        let exe_only = test_window(exe, Some(family), None);
        let family_only = test_window(r"C:\Xbox\host.exe", Some(family), None);
        let foreign = test_window(exe, Some(family), Some("microsoft.xbox_example!Different"));

        assert_eq!(matching_pin_index(&pins, &identified, "xbox.exe"), Some(1));
        assert_eq!(matching_pin_index(&pins, &exe_only, "xbox.exe"), Some(0));
        assert_eq!(matching_pin_index(&pins, &family_only, "host.exe"), None);
        assert_eq!(matching_pin_index(&pins, &foreign, "xbox.exe"), None);
    }

    #[test]
    fn reloading_empty_pins_keeps_the_dock_empty_and_imports_only_on_missing_store() {
        let store = std::env::temp_dir().join(format!(
            "chalzdock_empty_pins_test_{}.json", std::process::id()
        ));
        assert!(!store.exists());
        let imported = load_pinned_apps_from(&store, || vec![dummy_pinned("pin:default")]);
        assert_eq!(imported.len(), 1);

        save_pinned_records_atomic(&store, &[]).unwrap();
        let reloaded = load_pinned_apps_from(&store, || panic!("must keep the saved empty dock"));
        assert!(reloaded.is_empty());

        std::fs::write(&store, b"invalid-json").unwrap();
        let invalid = load_pinned_apps_from(&store, || panic!("must leave the saved store intact"));
        assert!(invalid.is_empty());
        assert_eq!(std::fs::read(&store).unwrap(), b"invalid-json");
        std::fs::remove_file(store).unwrap();
    }

    #[test]
    fn reorders_pinned_apps_left_right_noop_and_unknown() {
        let mut pinned = vec![
            dummy_pinned("pin:a"),
            dummy_pinned("pin:b"),
            dummy_pinned("pin:c"),
            dummy_pinned("pin:d"),
        ];

        // Move right (0 -> 2)
        assert!(reorder_pinned_app(&mut pinned, "pin:a", 2));
        let ids: Vec<&str> = pinned.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["pin:b", "pin:c", "pin:a", "pin:d"]);

        // Move left (3 -> 0)
        assert!(reorder_pinned_app(&mut pinned, "pin:d", 0));
        let ids: Vec<&str> = pinned.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["pin:d", "pin:b", "pin:c", "pin:a"]);

        // Clamp out-of-bounds target index to last slot
        assert!(reorder_pinned_app(&mut pinned, "pin:b", 99));
        let ids: Vec<&str> = pinned.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["pin:d", "pin:c", "pin:a", "pin:b"]);

        // No-op when moving to current index
        assert!(!reorder_pinned_app(&mut pinned, "pin:c", 1));
        let ids: Vec<&str> = pinned.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["pin:d", "pin:c", "pin:a", "pin:b"]);

        // Unknown id returns false without changing order
        assert!(!reorder_pinned_app(&mut pinned, "pin:missing", 0));
        let ids: Vec<&str> = pinned.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["pin:d", "pin:c", "pin:a", "pin:b"]);

        // Empty list returns false
        let mut empty: Vec<DockAppItem> = Vec::new();
        assert!(!reorder_pinned_app(&mut empty, "pin:a", 0));
    }

    #[test]
    fn save_pinned_records_atomic_overwrites_cleanly_and_preserves_target_on_rename_failure() {
        let base = std::env::temp_dir().join(format!(
            "chalzdock_atomic_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("create temp test dir");

        let file_path = base.join("pinned.json");
        let tmp_path = file_path.with_extension("json.tmp");
        let rec1 = vec![PinnedRecord {
            id: "pin:one".into(),
            name: "One".into(),
            launch_target: "one.exe".into(),
            exe_path: "one.exe".into(),
            package_family: None,
        }];
        let rec2 = vec![PinnedRecord {
            id: "pin:two".into(),
            name: "Two".into(),
            launch_target: "two.exe".into(),
            exe_path: "two.exe".into(),
            package_family: None,
        }];

        // Normal atomic write & overwrite
        save_pinned_records_atomic(&file_path, &rec1).expect("initial write");
        assert!(!tmp_path.exists());
        save_pinned_records_atomic(&file_path, &rec2).expect("atomic overwrite");
        assert!(!tmp_path.exists());
        let saved: Vec<PinnedRecord> =
            serde_json::from_str(&std::fs::read_to_string(&file_path).expect("read saved"))
                .expect("parse saved");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, "pin:two");

        // Failed rename (target is an existing directory): preserves target untouched & cleans up .tmp
        let dir_target = base.join("blocked.json");
        let dir_tmp = dir_target.with_extension("json.tmp");
        std::fs::create_dir_all(&dir_target).expect("create blocking dir");
        let sentinel = dir_target.join("keep.txt");
        std::fs::write(&sentinel, "precious").expect("write sentinel");

        assert!(save_pinned_records_atomic(&dir_target, &rec1).is_err());
        assert!(dir_target.is_dir(), "existing target must not be deleted");
        assert_eq!(
            std::fs::read_to_string(&sentinel).expect("sentinel preserved"),
            "precious"
        );
        assert!(!dir_tmp.exists(), ".tmp file must be cleaned up on failure");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn uwp_launch_target_and_cache_keys_prefer_apps_folder_and_stay_distinct() {
        let host_exe = r"c:\windows\system32\applicationframehost.exe";
        let settings_aumid = "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";
        let media_aumid = "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic";

        let settings = RunningWindow {
            hwnd: HWND(0x101 as *mut std::ffi::c_void),
            title: "Settings".into(),
            exe_path: host_exe.into(),
            package_family: Some("windows.immersivecontrolpanel_cw5n1h2txyewy".into()),
            aumid: Some(settings_aumid.into()),
            is_active: true,
        };
        let media = RunningWindow {
            hwnd: HWND(0x202 as *mut std::ffi::c_void),
            title: "Media Player".into(),
            exe_path: host_exe.into(),
            package_family: Some("microsoft.zunemusic_8wekyb3d8bbwe".into()),
            aumid: Some(media_aumid.into()),
            is_active: false,
        };

        assert_eq!(
            running_window_launch_target(&settings),
            format!("shell:AppsFolder\\{settings_aumid}")
        );
        assert_eq!(
            running_window_launch_target(&media),
            format!("shell:AppsFolder\\{media_aumid}")
        );

        let k_settings = running_window_icon_cache_key(&settings);
        let k_media = running_window_icon_cache_key(&media);
        assert_ne!(k_settings, k_media);
        assert!(k_settings.starts_with("shell:AppsFolder\\"));
        assert!(k_media.starts_with("shell:AppsFolder\\"));
        assert!(!k_settings.contains("applicationframehost"));
        assert!(!k_media.contains("applicationframehost"));

        // Pre-seed cache with distinct synthetic icons so merge_dock_items never hits Windows Shell
        let icon_settings = RawIcon {
            width: 1,
            height: 1,
            bgra: vec![10, 20, 30, 255],
        };
        let icon_media = RawIcon {
            width: 1,
            height: 1,
            bgra: vec![90, 80, 70, 255],
        };
        let mut cache = HashMap::from([
            (k_settings.clone(), CachedIcon::ready(icon_settings)),
            (k_media.clone(), CachedIcon::ready(icon_media)),
        ]);

        let merged = merge_dock_items(&[], &[settings, media], &mut cache);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "Settings");
        assert_eq!(merged[0].launch_target, format!("shell:AppsFolder\\{settings_aumid}"));
        assert_eq!(merged[0].icon.as_ref().unwrap().bgra, vec![10, 20, 30, 255]);
        assert_eq!(merged[1].name, "Media Player");
        assert_eq!(merged[1].launch_target, format!("shell:AppsFolder\\{media_aumid}"));
        assert_eq!(merged[1].icon.as_ref().unwrap().bgra, vec![90, 80, 70, 255]);

        // Even without AUMID/package_family, two ApplicationFrameHost windows stay distinct in cache & dock
        let raw_a = RunningWindow {
            hwnd: HWND(0x303 as *mut std::ffi::c_void),
            title: "Photos".into(),
            exe_path: host_exe.into(),
            package_family: None,
            aumid: None,
            is_active: false,
        };
        let raw_b = RunningWindow {
            hwnd: HWND(0x404 as *mut std::ffi::c_void),
            title: "Clock".into(),
            exe_path: host_exe.into(),
            package_family: None,
            aumid: None,
            is_active: false,
        };
        let ka = running_window_icon_cache_key(&raw_a);
        let kb = running_window_icon_cache_key(&raw_b);
        assert_ne!(ka, kb);
        assert!(!ka.contains("applicationframehost"));
        assert!(!kb.contains("applicationframehost"));
        let now = Instant::now();
        cache.insert(ka, CachedIcon::failed_at(now));
        cache.insert(kb, CachedIcon::failed_at(now));
        let merged_raw = merge_dock_items(&[], &[raw_a, raw_b], &mut cache);
        assert_eq!(merged_raw.len(), 2);
        assert_eq!(merged_raw[0].name, "Photos");
        assert_eq!(merged_raw[1].name, "Clock");
    }

    #[test]
    fn unresolved_application_frame_host_never_matches_pinned_app_by_exe_or_filename() {
        let host_exe = r"c:\windows\system32\applicationframehost.exe";
        let mut pinned_store_a = dummy_pinned("pin:settings");
        pinned_store_a.name = "Settings".into();
        pinned_store_a.launch_target =
            r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"
                .into();
        pinned_store_a.exe_path = host_exe.into();
        pinned_store_a.package_family = Some("windows.immersivecontrolpanel_cw5n1h2txyewy".into());

        let mut pinned_host = dummy_pinned("pin:legacy_uwp");
        pinned_host.name = "Legacy UWP".into();
        pinned_host.launch_target = host_exe.into();
        pinned_host.exe_path = host_exe.into();

        let unresolved = RunningWindow {
            hwnd: HWND(0x505 as *mut std::ffi::c_void),
            title: "Media Player".into(),
            exe_path: host_exe.into(),
            package_family: None,
            aumid: None,
            is_active: true,
        };

        let pins = [pinned_store_a, pinned_host];
        assert!(!matches_running_app_fallback(&pins[0], "applicationframehost.exe"));
        assert!(!matches_running_app_fallback(&pins[1], "applicationframehost.exe"));
        assert_eq!(matching_pin_index(&pins, &unresolved, "applicationframehost.exe"), None);

        let mut cache = HashMap::from([(
            running_window_icon_cache_key(&unresolved),
            CachedIcon::failed_at(Instant::now()),
        )]);
        let merged = merge_dock_items(&pins, &[unresolved], &mut cache);
        assert_eq!(merged.len(), 3);
        assert!(!merged[0].is_running);
        assert!(!merged[1].is_running);
        assert!(!merged[2].is_pinned);
        assert_eq!(merged[2].name, "Media Player");
    }

    #[test]
    fn failed_icon_cache_entries_retry_after_cooldown_while_ready_icons_stay_cached() {
        let mut cache: HashMap<String, CachedIcon> = HashMap::new();
        let key = "shell:AppsFolder\\microsoft.zunemusic_8wekyb3d8bbwe!microsoft.zunemusic".to_string();
        let t0 = Instant::now();
        let mut calls = 0usize;

        // First attempt fails -> cached with cooldown
        let r1 = get_or_extract_cached_icon(&mut cache, key.clone(), t0, || {
            calls += 1;
            None
        });
        assert!(r1.is_none());
        assert_eq!(calls, 1);

        // Within cooldown (< 2s) -> returns None without re-invoking extraction
        let r2 = get_or_extract_cached_icon(
            &mut cache,
            key.clone(),
            t0 + Duration::from_millis(500),
            || {
                calls += 1;
                Some(RawIcon {
                    width: 1,
                    height: 1,
                    bgra: vec![1, 2, 3, 255],
                })
            },
        );
        assert!(r2.is_none());
        assert_eq!(calls, 1);

        // After cooldown (>= 2s) -> retries and upgrades to permanent ready icon
        let r3 = get_or_extract_cached_icon(
            &mut cache,
            key.clone(),
            t0 + FAILED_ICON_RETRY_COOLDOWN,
            || {
                calls += 1;
                Some(RawIcon {
                    width: 1,
                    height: 1,
                    bgra: vec![42, 43, 44, 255],
                })
            },
        );
        assert_eq!(r3.as_ref().unwrap().bgra, vec![42, 43, 44, 255]);
        assert_eq!(calls, 2);

        // Well after cooldown -> ready icon stays cached permanently without re-extracting
        let r4 = get_or_extract_cached_icon(
            &mut cache,
            key,
            t0 + Duration::from_secs(3600),
            || {
                calls += 1;
                None
            },
        );
        assert_eq!(r4.as_ref().unwrap().bgra, vec![42, 43, 44, 255]);
        assert_eq!(calls, 2);
    }

    #[test]
    fn friendly_window_name_never_shows_application_frame_host() {
        assert_eq!(
            friendly_window_name("ApplicationFrameHost", "Settings"),
            "Settings"
        );
        assert_eq!(
            friendly_window_name("applicationframehost", "Media Player"),
            "Media Player"
        );
        assert_eq!(
            friendly_window_name("ApplicationFrameHost", "  Photos  "),
            "Photos"
        );
        assert_eq!(friendly_window_name("ApplicationFrameHost", "   "), "App");
        assert_eq!(friendly_window_name("SystemSettings", "Settings"), "Settings");
    }
}
