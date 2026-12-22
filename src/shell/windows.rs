use crate::shell::icons::{extract_icon, RawIcon};
use crate::shell::taskbar::{is_window_cloaked, window_class_name};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::{Interface, BSTR, GUID, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HWND, LPARAM, WIN32_ERROR, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::PropertiesSystem::{
    IPropertyStore, SHGetPropertyStoreForWindow, PROPERTYKEY,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow,
    ShowWindow, SwitchToThisWindow, GWL_EXSTYLE, GW_OWNER, SW_MINIMIZE, SW_RESTORE, WM_CLOSE,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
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

pub fn pin_app_to_dock(pinned: &mut Vec<DockAppItem>, item: &DockAppItem) {
    let pin_id = format!("pin:{}", item.name.to_ascii_lowercase());
    if pinned.iter().any(|p| p.id == pin_id || (!p.exe_path.is_empty() && p.exe_path == item.exe_path)) {
        return;
    }
    let mut next = item.clone();
    next.id = pin_id;
    next.is_pinned = true;
    pinned.push(next);
    save_pinned_apps(pinned);
}

pub fn unpin_app_from_dock(pinned: &mut Vec<DockAppItem>, id: &str) {
    let before = pinned.len();
    pinned.retain(|p| p.id != id);
    if pinned.len() != before {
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
        let Some((exe_path, aumid)) = window_identity(hwnd, pid) else {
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

fn window_identity(hwnd: HWND, pid: u32) -> Option<(String, Option<String>)> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let identity = (ok && len > 0).then(|| {
            let exe = String::from_utf16_lossy(&buf[..len as usize]);
            let aumid = window_aumid(hwnd).or_else(|| {
                extract_package_family(&exe)?;
                process_aumid(handle)
            });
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

fn apps_folder_id(target: &str) -> Option<&str> {
    let (prefix, id) = target.split_once(['\\', '/'])?;
    prefix.eq_ignore_ascii_case("shell:AppsFolder").then_some(id)
}

fn matching_pin_index(
    pinned: &[DockAppItem],
    window: &RunningWindow,
    win_file: &str,
) -> Option<usize> {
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
            let exe =
                !window.exe_path.is_empty() && pin.exe_path.eq_ignore_ascii_case(&window.exe_path);
            let family = pin
                .package_family
                .as_deref()
                .zip(window.package_family.as_deref())
                .is_some_and(|(pin, window)| pin.eq_ignore_ascii_case(window));
            match (exe, family) {
                (true, true) => 4,
                (true, false) => 3,
                (false, true) => 2,
                (false, false) if matches_running_app_fallback(pin, win_file) => 1,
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
    if win_file.is_empty() {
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

/// Assigns running windows to uniquely matching pins and appends unmatched running apps.
pub fn merge_dock_items(
    pinned: &[DockAppItem],
    running: &[RunningWindow],
    icon_cache: &mut HashMap<String, Option<RawIcon>>,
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
            let key = win
                .aumid
                .as_ref()
                .map(|id| format!("aumid:{}", id.to_ascii_lowercase()))
                .or_else(|| win.package_family.clone())
                .unwrap_or_else(|| win.exe_path.clone());
            if let Some(existing) = unpinned.get_mut(&key) {
                if win.is_active {
                    existing.is_active = true;
                }
                existing.hwnds.push(win.hwnd);
                existing.window_titles.push((win.hwnd, win.title.clone()));
            } else {
                let icon = icon_cache
                    .entry(win.exe_path.clone())
                    .or_insert_with(|| extract_icon(&win.exe_path, 64))
                    .clone();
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
                        launch_target: win.exe_path.clone(),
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
        "taskmgr" => crate::tr!("Task Manager").to_string(),
        "perfmon" => crate::tr!("Resource Monitor").to_string(),
        "notepad" => crate::tr!("Notepad").to_string(),
        "mspaint" => crate::tr!("Paint").to_string(),
        "calc" | "calculatorapp" => crate::tr!("Calculator").to_string(),
        "explorer" => crate::tr!("File Explorer").to_string(),
        "windowsterminal" => crate::tr!("Terminal").to_string(),
        "snippingtool" => crate::tr!("Snipping Tool").to_string(),
        "chrome" => crate::tr!("Google Chrome").to_string(),
        "msedge" => crate::tr!("Microsoft Edge").to_string(),
        "" => title.to_string(),
        _ => {
            let mut chars = stem.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => title.to_string(),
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

use std::os::windows::process::CommandExt;

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut cache = HashMap::from([(exe.to_owned(), None)]);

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
}
